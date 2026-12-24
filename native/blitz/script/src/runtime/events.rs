//! Event dispatch, window listeners, and uncaught exception reporting.

use blitz_dom::NodeId;
use blitz_traits::events::{DomEvent, EventState};
use boa_engine::object::JsObject;
use boa_engine::{Context, JsError, JsResult, JsString, JsValue, js_string};

use super::ScriptRuntime;
use crate::dom::event::{EventRef, create_event, create_event_for_dom_event};
use crate::dom::node::listener_options;
use crate::dom::{dom_ctx, js_str, node_wrapper};
use crate::state::{DomCtx, Listener, ListenerMap};

/// Report an unhandled JavaScript error: record it in the runtime state for the
/// embedder to collect via
/// [`ScriptDocument::take_js_errors`](crate::ScriptDocument::take_js_errors),
/// then fire an `error` event at the window (the HTML "report an exception"
/// steps) so that `window.onerror` / `addEventListener("error")` handlers
/// observe it.
pub(super) fn report_js_error(ctx: &DomCtx, context: &mut Context, what: &str, error: &JsError) {
    #[cfg(feature = "tracing")]
    tracing::error!("Uncaught JS error in {what}: {error}");
    let already_dispatching = {
        let mut state = ctx.state.borrow_mut();
        state.record_error(format!("Uncaught JS error in {what}: {error}"));
        std::mem::replace(&mut state.dispatching_error_event, true)
    };
    if already_dispatching {
        return;
    }
    dispatch_error_event(ctx, context, error);
    ctx.state.borrow_mut().dispatching_error_event = false;
}

/// Fire an `ErrorEvent`-shaped `error` event at the window for an uncaught
/// exception. Exceptions thrown by the handlers themselves are recorded (via
/// [`report_js_error`]) but do not fire further `error` events.
fn dispatch_error_event(ctx: &DomCtx, context: &mut Context, error: &JsError) {
    let listeners: Vec<Listener> = {
        let mut state = ctx.state.borrow_mut();
        match state.window_listeners.get_mut("error") {
            Some(listeners) => {
                let cloned = listeners.clone();
                listeners.retain(|l| !l.once);
                cloned
            }
            None => Vec::new(),
        }
    };
    let onerror = context
        .global_object()
        .get(js_string!("onerror"), context)
        .ok()
        .and_then(|handler| handler.as_object().filter(|h| h.is_callable()));
    if listeners.is_empty() && onerror.is_none() {
        return;
    }

    let global: JsValue = context.global_object().into();
    let event_obj = create_event(ctx, "error", false, true, &global, context);
    crate::dom::define_value(&event_obj, "currentTarget", global.clone(), context);
    let error_value = error
        .clone()
        .into_opaque(context)
        .unwrap_or_else(|_| js_str(&error.to_string()));
    let message = error_value
        .as_object()
        .and_then(|obj| obj.get(js_string!("message"), context).ok())
        .filter(|message| message.is_string())
        .unwrap_or_else(|| js_str(&error.to_string()));
    crate::dom::define_value(&event_obj, "message", message.clone(), context);
    crate::dom::define_value(&event_obj, "filename", js_str(""), context);
    crate::dom::define_value(&event_obj, "lineno", JsValue::from(0), context);
    crate::dom::define_value(&event_obj, "colno", JsValue::from(0), context);
    crate::dom::define_value(&event_obj, "error", error_value.clone(), context);

    for listener in listeners {
        if let Err(error) = listener
            .callback
            .call(&global, &[event_obj.clone().into()], context)
        {
            report_js_error(ctx, context, "error event listener", &error);
        }
    }
    // `window.onerror(message, source, lineno, colno, error)`
    if let Some(handler) = onerror {
        let args = [
            message,
            js_str(""),
            JsValue::from(0),
            JsValue::from(0),
            error_value,
        ];
        if let Err(error) = handler.call(&global, &args, context) {
            report_js_error(ctx, context, "error event listener", &error);
        }
    }
}

impl ScriptRuntime {
    /// Install the `<body onload="...">` attribute (if any) as the window's
    /// `load` event handler, per the HTML spec (event handler attributes on
    /// `<body>` apply to the window). Handlers assigned to `window.onload` by
    /// scripts take precedence.
    pub fn install_body_onload_attribute(&mut self) {
        let code: Option<String> = {
            let doc = self.ctx.doc.borrow();
            let mut stack = vec![doc.root_node().id];
            let mut code = None;
            while let Some(node_id) = stack.pop() {
                let Some(node) = doc.get_node(node_id) else {
                    continue;
                };
                if let Some(element) = node.element_data() {
                    if element.name.local == blitz_dom::local_name!("body") {
                        code = element
                            .attr(blitz_dom::local_name!("onload"))
                            .map(str::to_string);
                        break;
                    }
                }
                stack.extend(node.dom_children().iter().rev().copied());
            }
            code
        };
        let Some(code) = code else { return };

        // Don't override a handler assigned via `window.onload = ...`
        let already_set = self
            .context
            .global_object()
            .get(js_string!("onload"), &mut self.context)
            .ok()
            .and_then(|value| value.as_object())
            .is_some_and(|obj| obj.is_callable());
        if already_set {
            return;
        }

        let script = format!("window.onload = function (event) {{\n{code}\n}};");
        self.eval_internal(&script, "<body onload attribute>");
    }

    /// Dispatch a Blitz DOM event to JavaScript event listeners registered on
    /// the nodes in `chain` (which is ordered target-first).
    ///
    /// Returns `true` if any listener was invoked.
    pub fn dispatch_dom_event(
        &mut self,
        chain: &[NodeId],
        event: &DomEvent,
        event_state: &mut EventState,
    ) -> bool {
        let name = event.name().to_string();
        let any_called = self.dispatch_event_inner(
            chain,
            &name,
            event.bubbles,
            |ctx, target, context| create_event_for_dom_event(ctx, event, target, context),
            event_state,
        );

        if any_called {
            self.run_jobs("event microtasks");
        }

        any_called
    }

    /// Dispatch an event named `name` along `chain`, using `make_event` to lazily
    /// construct the JS event object. Returns `true` if any listener was invoked.
    fn dispatch_event_inner(
        &mut self,
        chain: &[NodeId],
        name: &str,
        bubbles: bool,
        make_event: impl FnOnce(&DomCtx, &JsValue, &mut Context) -> JsObject,
        event_state: &mut EventState,
    ) -> bool {
        let ctx = self.ctx.clone();
        let context = &mut self.context;
        let on_name = JsString::from(format!("on{name}"));

        // What happens to a control concerns only the tree that it is in.
        let composed = !matches!(
            name,
            "change"
                | "select"
                | "submit"
                | "reset"
                | "toggle"
                | "load"
                | "error"
                | "scroll"
                | "scrollend"
        );
        // Everything from the target to the document, each with the target as seen from there.
        // Events that don't bubble also pass all of it on their way in.
        let (path, reaches_window) = {
            let doc = ctx.doc.borrow();
            let root = doc.root_node().id;
            let chain = doc.node_chain(chain[0]);
            let (mut path, stays_inside) = if doc.has_shadow_roots() {
                doc.event_path(&chain, composed)
            } else {
                let aim = chain[0];
                (chain.into_iter().map(|id| (id, aim)).collect(), false)
            };
            let last = path[path.len() - 1].0;
            let connected = last == root
                || (!stays_inside && doc.get_node(last).is_some_and(|n| n.parent == Some(root)));
            if connected && last != root {
                path.push((root, path[path.len() - 1].1));
            }
            (path, connected && name != "load")
        };

        // Fast path: nobody listens, so there is no need for an event
        let window = context.global_object();
        let someone_listens = {
            let state = ctx.state.borrow();
            let registered = |map: Option<&ListenerMap>| {
                map.and_then(|map| map.get(name))
                    .is_some_and(|listeners| !listeners.is_empty())
            };
            (reaches_window && registered(Some(&state.window_listeners)))
                || path
                    .iter()
                    .any(|(node_id, _)| registered(state.node_listeners.get(node_id)))
        };
        if !someone_listens {
            // `on<event>` handlers can only exist on nodes that scripts have touched
            let mut touched: Vec<JsObject> = {
                let state = ctx.state.borrow();
                path.iter()
                    .filter(|(node_id, aim)| bubbles || node_id == aim)
                    .filter_map(|(node_id, _)| state.node_wrappers.get(node_id).cloned())
                    .collect()
            };
            if reaches_window && bubbles {
                touched.push(window.clone());
            }
            if !touched
                .iter()
                .any(|object| own_handler(object, &on_name, context).is_some())
            {
                return false;
            }
        }

        let target: JsValue = node_wrapper(&ctx, path[0].0, context).into();
        let event_obj = make_event(&ctx, &target, context);
        crate::dom::define_value(&event_obj, "composed", composed.into(), context);
        if let Some(event) = event_obj.downcast_ref::<EventRef>() {
            event.origin.set(Some(path[0].0));
        }

        // `window.event`: the event being dispatched is readable from the global
        // object for the duration of the dispatch, for listeners written against
        // the old IE-style API (`window.event.keyCode`) rather than the argument.
        let previous_event = window
            .get(JsString::from("event"), context)
            .unwrap_or(JsValue::undefined());
        crate::dom::define_value(&window, "event", event_obj.clone().into(), context);
        let event_ref = |event_obj: &JsObject, f: &dyn Fn(&EventRef) -> bool| -> bool {
            event_obj
                .downcast_ref::<EventRef>()
                .map(|event| f(&event))
                .unwrap_or(false)
        };

        // Inwards for the listeners that asked for it, then outwards for the others.
        // `None` is the window.
        let places = path.len() + usize::from(reaches_window);
        let inwards = (0..places).rev().map(|index| (index, true));
        let outwards = (0..places).map(|index| (index, false));
        let mut any_called = false;
        let mut aimed_at = Some(path[0].0);
        for (index, capture) in inwards.chain(outwards) {
            let place = path.get(index).copied();
            let is_target = place.is_some_and(|(node_id, aim)| node_id == aim);
            if !capture && !bubbles && !is_target {
                continue;
            }
            let place_id = place.map(|(node_id, _)| node_id);
            let listeners: Vec<Listener> = listeners_at(&ctx, place_id, name, |listeners| {
                let wanted = |listener: &&Listener| listener.capture == capture;
                listeners.iter().filter(wanted).cloned().collect()
            });
            let object = match place_id {
                Some(node_id) => ctx.state.borrow().node_wrappers.get(&node_id).cloned(),
                None => Some(window.clone()),
            };
            let handler = (!capture)
                .then(|| own_handler(object.as_ref()?, &on_name, context))
                .flatten();
            if listeners.is_empty() && handler.is_none() {
                continue;
            }

            let current: JsValue = match place_id {
                Some(node_id) => node_wrapper(&ctx, node_id, context).into(),
                None => window.clone().into(),
            };
            let aim = place.map_or(path[path.len() - 1].1, |(_, aim)| aim);
            if aimed_at != Some(aim) {
                aimed_at = Some(aim);
                let aim: JsValue = node_wrapper(&ctx, aim, context).into();
                crate::dom::define_value(&event_obj, "target", aim, context);
            }
            let phase = match (is_target, capture) {
                (true, _) => 2,
                (false, true) => 1,
                (false, false) => 3,
            };
            crate::dom::define_value(&event_obj, "currentTarget", current.clone(), context);
            crate::dom::define_value(&event_obj, "eventPhase", phase.into(), context);

            for listener in &listeners {
                // An earlier listener may have taken this one away.
                let still_there = listeners_at(&ctx, place_id, name, |listeners| {
                    let found = listeners.iter().position(|other| {
                        other.capture == capture
                            && JsObject::equals(&other.callback, &listener.callback)
                    });
                    if let Some(found) = found.filter(|_| listener.once) {
                        listeners.remove(found);
                    }
                    found.is_some()
                });
                if !still_there {
                    continue;
                }
                any_called = true;
                let event = [event_obj.clone().into()];
                if let Err(error) = listener.callback.call(&current, &event, context) {
                    report_js_error(&ctx, context, "event listener", &error);
                }
                // No script is running around this one, so its promises go on right away.
                if let Err(error) = context.run_promise_jobs() {
                    report_js_error(&ctx, context, "event microtasks", &error);
                }
                if event_ref(&event_obj, &|event| event.stopped_immediate.get()) {
                    break;
                }
            }
            if let Some(handler) = handler
                && !event_ref(&event_obj, &|event| event.stopped_immediate.get())
            {
                any_called = true;
                match handler.call(&current, &[event_obj.clone().into()], context) {
                    // `return false` is how these handlers stop what would happen next.
                    Ok(answer) if answer.as_boolean() == Some(false) => {
                        let _ = event_obj
                            .get(js_string!("preventDefault"), context)
                            .ok()
                            .and_then(|stop| stop.as_object())
                            .map(|stop| stop.call(&event_obj.clone().into(), &[], context));
                    }
                    Ok(_) => {}
                    Err(error) => report_js_error(&ctx, context, "event listener", &error),
                }
                if let Err(error) = context.run_promise_jobs() {
                    report_js_error(&ctx, context, "event microtasks", &error);
                }
            }

            if event_ref(&event_obj, &|event| event.stopped.get()) {
                break;
            }
        }

        crate::dom::define_value(&event_obj, "currentTarget", JsValue::null(), context);
        crate::dom::define_value(&event_obj, "eventPhase", 0.into(), context);
        crate::dom::define_value(&window, "event", previous_event, context);

        // Feed `preventDefault` / `stopPropagation` back into Blitz
        if event_ref(&event_obj, &|event| event.prevented.get()) {
            event_state.prevent_default();
        }
        if event_ref(&event_obj, &|event| event.stopped.get()) {
            event_state.stop_propagation();
        }
        if any_called {
            event_state.request_redraw();
        }

        any_called
    }

    /// Dispatch a simple event (e.g. `DOMContentLoaded`) targeting the document node
    pub fn dispatch_document_event(&mut self, name: &str) -> bool {
        let root_id = self.ctx.doc.borrow().root_node().id;
        let mut event_state = EventState::default();
        let ran = self.dispatch_event_inner(
            &[root_id],
            name,
            true,
            |ctx, target, context| create_event(ctx, name, true, false, target, context),
            &mut event_state,
        );
        if ran {
            self.run_jobs("event microtasks");
        }
        ran
    }

    /// Dispatch a simple event (e.g. `load`) targeting the window
    pub fn dispatch_window_event(&mut self, name: &str) -> bool {
        let ctx = self.ctx.clone();
        let context = &mut self.context;

        let listeners: Vec<Listener> = {
            let mut state = ctx.state.borrow_mut();
            match state.window_listeners.get_mut(name) {
                Some(listeners) => {
                    let cloned = listeners.clone();
                    listeners.retain(|l| !l.once);
                    cloned
                }
                None => Vec::new(),
            }
        };

        let global: JsValue = context.global_object().into();
        let event_obj = create_event(&ctx, name, false, false, &global, context);
        crate::dom::define_value(&event_obj, "currentTarget", global.clone(), context);

        let mut any_called = false;
        for listener in listeners {
            any_called = true;
            if let Err(error) =
                listener
                    .callback
                    .call(&global, &[event_obj.clone().into()], context)
            {
                report_js_error(&ctx, context, "event listener", &error);
            }
        }

        // `window.onload = ...` style handler
        let on_name = JsString::from(format!("on{name}"));
        if let Ok(handler) = context.global_object().get(on_name, context) {
            if let Some(handler) = handler.as_object() {
                if handler.is_callable() {
                    any_called = true;
                    if let Err(error) = handler.call(&global, &[event_obj.into()], context) {
                        report_js_error(&ctx, context, "event listener", &error);
                    }
                }
            }
        }

        if any_called {
            self.run_jobs("event microtasks");
        }
        any_called
    }
}

/// The `on<event>` handler of a node or the window.
fn own_handler(object: &JsObject, on_name: &JsString, context: &mut Context) -> Option<JsObject> {
    let handler = object.get(on_name.clone(), context).ok()?.as_object()?;
    handler.is_callable().then_some(handler)
}

/// Works on the list of listeners of a node, or of the window for `None`.
fn listeners_at<T: Default>(
    ctx: &DomCtx,
    node_id: Option<NodeId>,
    name: &str,
    work: impl FnOnce(&mut Vec<Listener>) -> T,
) -> T {
    let mut state = ctx.state.borrow_mut();
    let map = match node_id {
        Some(node_id) => state.node_listeners.get_mut(&node_id),
        None => Some(&mut state.window_listeners),
    };
    map.and_then(|map| map.get_mut(name))
        .map(work)
        .unwrap_or_default()
}

pub(super) fn window_add_event_listener(
    _: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let event_type =
        crate::dom::to_rust_string(args.first().unwrap_or(&JsValue::undefined()), context)?;
    let Some(callback) = args
        .get(1)
        .and_then(|value| value.as_object())
        .filter(|obj| obj.is_callable())
    else {
        return Ok(JsValue::undefined());
    };

    let (capture, once) = listener_options(args.get(2), context)?;

    let mut state = ctx.state.borrow_mut();
    let listeners = state.window_listeners.entry(event_type).or_default();
    if !listeners
        .iter()
        .any(|l| JsObject::equals(&l.callback, &callback) && l.capture == capture)
    {
        listeners.push(Listener {
            callback,
            capture,
            once,
        });
    }
    Ok(JsValue::undefined())
}

pub(super) fn window_remove_event_listener(
    _: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let event_type =
        crate::dom::to_rust_string(args.first().unwrap_or(&JsValue::undefined()), context)?;
    let Some(callback) = args.get(1).and_then(|value| value.as_object()) else {
        return Ok(JsValue::undefined());
    };
    let (capture, _) = listener_options(args.get(2), context)?;

    let mut state = ctx.state.borrow_mut();
    if let Some(listeners) = state.window_listeners.get_mut(&event_type) {
        listeners.retain(|l| !(JsObject::equals(&l.callback, &callback) && l.capture == capture));
    }
    Ok(JsValue::undefined())
}
