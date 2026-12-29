//! Native helpers for shadow trees. The classes that scripts see are built on
//! top of these in JavaScript, which takes `__blitz_shadow` away from the page.

use std::collections::HashMap;

use blitz_dom::node::NodeFlags;
use blitz_dom::{BaseDocument, Node, NodeId};
use boa_engine::object::ObjectInitializer;
use boa_engine::object::builtins::JsArray;
use boa_engine::property::Attribute;
use boa_engine::{Context, JsNativeError, JsResult, JsString, JsValue, NativeFunction, js_string};

use super::event::EventRef;
use crate::state::NodeKinds;
use super::{NativeFnPtr, dom_ctx, node_id_of_value, node_or_null, node_wrapper};

pub(crate) fn register(context: &mut Context) {
    let functions: &[(&str, usize, NativeFnPtr)] = &[
        ("attach", 2, attach),
        ("slotOf", 1, slot_of),
        ("assigned", 1, assigned),
        ("assign", 2, assign),
        ("changes", 0, changes),
        ("define", 1, define),
        ("components", 2, components),
        ("watch", 1, watch),
        ("watched", 1, watched),
        ("sheet", 1, sheet),
        ("adopt", 2, adopt),
        ("origin", 1, origin),
        ("kinds", 1, kinds),
        ("madeBase", 0, made_base),
        ("makesElements", 1, makes_elements),
        ("runsScripts", 1, runs_scripts),
    ];
    let mut object = ObjectInitializer::new(context);
    for (name, length, body) in functions {
        object.function(
            NativeFunction::from_fn_ptr(*body),
            JsString::from(*name),
            *length,
        );
    }
    let object = object.build();
    context
        .register_global_property(js_string!("__blitz_shadow"), object, Attribute::all())
        .expect("failed to register the shadow tree functions");
}

/// Keeps the function that runs scripts put into the page. The tree methods
/// call it with the nodes they put in, when one of them is a script or holds one.
fn runs_scripts(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let runner = args
        .first()
        .and_then(JsValue::as_object)
        .filter(|object| object.is_callable());
    let ctx = dom_ctx(context)?;
    ctx.state.borrow_mut().script_runner = runner;
    Ok(JsValue::undefined())
}

fn node_arg(args: &[JsValue], index: usize) -> JsResult<NodeId> {
    let id = args.get(index).and_then(node_id_of_value);
    id.ok_or_else(|| {
        JsNativeError::typ()
            .with_message("expected a DOM node")
            .into()
    })
}

fn node_list(args: &[JsValue], index: usize, context: &mut Context) -> JsResult<Vec<NodeId>> {
    let Some(list) = args.get(index).and_then(JsValue::as_object) else {
        return Ok(Vec::new());
    };
    let list = JsArray::from_object(list.clone())?;
    let mut nodes = Vec::new();
    for index in 0..list.length(context)? {
        nodes.extend(node_id_of_value(&list.get(index, context)?));
    }
    Ok(nodes)
}

fn wrap_all(nodes: Vec<NodeId>, context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let wrap = |id: NodeId| JsValue::from(node_wrapper(&ctx, id, context));
    let nodes: Vec<JsValue> = nodes.into_iter().map(wrap).collect();
    Ok(JsArray::from_iter(nodes, context).into())
}

/// What `read` finds at a node.
fn ask<T: Default>(
    args: &[JsValue],
    context: &mut Context,
    read: impl FnOnce(&Node) -> T,
) -> JsResult<T> {
    let node_id = node_arg(args, 0)?;
    let ctx = dom_ctx(context)?;
    let doc = ctx.doc.borrow();
    let doc: &BaseDocument = &doc;
    Ok(doc.get_node(node_id).map(read).unwrap_or_default())
}

fn attach(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let host_id = node_arg(args, 0)?;
    let manual = args.get(1).is_some_and(JsValue::to_boolean);
    let ctx = dom_ctx(context)?;
    let root_id = ctx.doc.borrow_mut().attach_shadow(host_id, manual);
    Ok(node_or_null(&ctx, Some(root_id), context))
}

fn slot_of(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let slot_id = ask(args, context, Node::assigned_slot)?;
    let ctx = dom_ctx(context)?;
    Ok(node_or_null(&ctx, slot_id, context))
}

fn assigned(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let nodes = ask(args, context, |slot| slot.assigned_nodes().to_vec())?;
    wrap_all(nodes, context)
}

fn assign(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let slot_id = node_arg(args, 0)?;
    let nodes = node_list(args, 1, context)?;
    let ctx = dom_ctx(context)?;
    ctx.doc.borrow_mut().assign_to_slot(slot_id, &nodes);
    Ok(JsValue::undefined())
}

fn changes(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let slots = ctx.doc.borrow_mut().take_changed_slots();
    wrap_all(slots, context)
}

/// The target of an event from the page itself, as those next to it see it.
fn origin(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let event = args.first().and_then(JsValue::as_object);
    let event = event
        .as_ref()
        .and_then(|event| event.downcast_ref::<EventRef>());
    let node_id = event.and_then(|event| event.origin.get());
    let ctx = dom_ctx(context)?;
    Ok(node_or_null(&ctx, node_id, context))
}

/// Gives every kind of node a prototype of its own, including those that scripts already have.
fn kinds(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let Some(given) = args.first().and_then(JsValue::as_object) else {
        return Ok(JsValue::undefined());
    };
    let mut kinds = NodeKinds::default();
    for key in given.own_property_keys(context)? {
        let proto = given.get(key.clone(), context)?;
        if let Some(proto) = proto.as_object() {
            kinds.0.insert(key.to_string(), proto.clone());
        }
    }
    let ctx = dom_ctx(context)?;
    let doc = ctx.doc.borrow();
    let mut state = ctx.state.borrow_mut();
    for (node_id, wrapper) in &state.node_wrappers {
        let data = doc.get_node(*node_id).map(|node| &node.data);
        if let Some(proto) = data.and_then(|data| kinds.proto_of(data)) {
            wrapper.set_prototype(Some(proto.clone()));
        }
    }
    state.kinds = kinds;
    Ok(JsValue::undefined())
}

/// A script said what this custom element is, so `:defined` matches it.
fn define(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let node_id = node_arg(args, 0)?;
    let ctx = dom_ctx(context)?;
    let mut doc = ctx.doc.borrow_mut();
    if let Some(node) = doc.get_node_mut(node_id) {
        node.flags.insert(NodeFlags::IS_DEFINED);
        node.set_restyle_hint(
            style::invalidation::element::restyle_hints::RestyleHint::restyle_subtree(),
        );
    }
    Ok(JsValue::undefined())
}

/// Definitions often arrive in batches, most for names absent from this page.
/// Keep IDs only, so an old index cannot keep detached JS wrappers alive.
pub(crate) struct ComponentIndex {
    changes: u64,
    by_name: HashMap<Box<str>, Vec<NodeId>>,
}

/// Visit shadow children before light children, as required for upgrade order.
fn visit_elements(doc: &BaseDocument, start: NodeId, mut visit: impl FnMut(NodeId, &str)) {
    let mut next = vec![start];
    while let Some(node_id) = next.pop() {
        let Some(node) = doc.get_node(node_id) else {
            continue;
        };
        if let Some(el) = node.element_data() {
            visit(node_id, &el.name.local);
        }
        next.extend(node.dom_children().iter().rev());
        next.extend(node.shadow_root());
    }
}

impl ComponentIndex {
    fn build(doc: &BaseDocument) -> Self {
        let mut by_name: HashMap<Box<str>, Vec<NodeId>> = HashMap::new();
        visit_elements(doc, doc.root_node().id, |id, name| {
            if name.contains('-') {
                if let Some(ids) = by_name.get_mut(name) {
                    ids.push(id);
                } else {
                    by_name.insert(name.into(), vec![id]);
                }
            }
        });
        Self {
            changes: doc.changes(),
            by_name,
        }
    }
}

/// Named document queries come from customElements.define. Copies and subtree
/// upgrades still walk just their own nodes, even when detached.
fn components(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let start = node_arg(args, 0)?;
    let name = args.get(1).and_then(JsValue::as_string);
    let name = name.map(|name| name.to_std_string_escaped());
    let ctx = dom_ctx(context)?;
    let mut found = Vec::new();
    {
        let doc = ctx.doc.borrow();
        if let Some(name) = name.as_deref()
            && name.contains('-')
            && start == doc.root_node().id
        {
            let mut state = ctx.state.borrow_mut();
            let index = &mut state.components;
            if index.as_ref().is_none_or(|old| old.changes != doc.changes()) {
                *index = Some(Box::new(ComponentIndex::build(&doc)));
            }
            if let Some(ids) = index.as_ref().and_then(|index| index.by_name.get(name)) {
                found.extend_from_slice(ids);
            }
        } else {
            visit_elements(&doc, start, |id, own| {
                if name.as_deref().map_or_else(|| own.contains('-'), |wanted| own == wanted) {
                    found.push(id);
                }
            });
        }
    }
    wrap_all(found, context)
}

/// An observer wants to hear about changes at or below this node.
fn watch(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let node_id = node_arg(args, 0)?;
    let ctx = dom_ctx(context)?;
    if let Some(node) = ctx.doc.borrow_mut().get_node_mut(node_id) {
        node.flags.insert(NodeFlags::IS_WATCHED);
    }
    Ok(JsValue::undefined())
}

/// The nodes at and above this one that observers were given.
fn watched(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let node_id = node_arg(args, 0)?;
    let ctx = dom_ctx(context)?;
    let mut found = Vec::new();
    {
        let doc = ctx.doc.borrow();
        let mut next = Some(node_id);
        while let Some(node) = next.and_then(|node_id| doc.get_node(node_id)) {
            if node.flags.contains(NodeFlags::IS_WATCHED) {
                found.push(node.id);
            }
            next = node.dom_parent();
        }
    }
    wrap_all(found, context)
}

fn sheet(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let owner_id = node_arg(args, 0)?;
    let ctx = dom_ctx(context)?;
    ctx.doc.borrow_mut().make_adoptable(owner_id);
    Ok(JsValue::undefined())
}

fn adopt(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let root_id = args.first().and_then(node_id_of_value);
    let owners = node_list(args, 1, context)?;
    let ctx = dom_ctx(context)?;
    let mut doc = ctx.doc.borrow_mut();
    let root_id = root_id.filter(|&id| doc.get_node(id).is_some_and(Node::is_shadow_root));
    doc.adopt_sheets(root_id, owners);
    Ok(JsValue::undefined())
}

/// Whether `document.createElement` has made a `<base>`, which may change
/// what addresses on the page are relative to.
fn made_base(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let made = ctx.state.borrow().made_base;
    Ok(made.into())
}

/// Keeps the function that hears about each element `document.createElement`
/// makes, so that custom elements can start as soon as they are made.
fn makes_elements(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let maker = args
        .first()
        .and_then(JsValue::as_object)
        .filter(|object| object.is_callable());
    let ctx = dom_ctx(context)?;
    ctx.state.borrow_mut().element_maker = maker;
    Ok(JsValue::undefined())
}
