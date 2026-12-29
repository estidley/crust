//! Runtime construction, script evaluation, and microtask execution.
//!
//! API installation lives in `bootstrap`; event dispatch, timers, module
//! loading, and window/CSS/fetch bindings have separate implementations.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use web_time::Instant;

use blitz_dom::BaseDocument;
use boa_engine::object::builtins::{AlignedVec, JsArrayBuffer, JsUint8Array};
use boa_engine::{
    Context, Finalize, JsResult, JsString, JsValue, NativeFunction, Source, Trace, js_string,
};
use boa_runtime::Console;
use boa_runtime::console::{ConsoleState, Logger};
use url::Url;

use crate::fetch::ScriptFetcher;
use crate::state::{DomCtx, ReadyState};
use crate::timers::Timer;
use bootstrap::{BOOTSTRAP_JS, GEOMETRY_JS, GEOMETRY_LATER_JS};
use events::report_js_error;
use modules::BlitzModuleLoader;

mod bootstrap;
mod css;
mod events;
mod fetch;
mod modules;
mod timers;
pub(crate) use timers::frame_interval;
pub use timers::set_frame_interval;
mod window;

/// Console logger which routes all console output to the `log` crate at
/// `debug` level (target `js_console`), keeping stdout/stderr clean.
#[derive(Debug, Trace, Finalize)]
struct LogCrateLogger;

impl Logger for LogCrateLogger {
    fn log(&self, msg: String, _state: &ConsoleState, _context: &mut Context) -> JsResult<()> {
        log::debug!(target: "js_console", "{msg}");
        Ok(())
    }

    fn info(&self, msg: String, state: &ConsoleState, context: &mut Context) -> JsResult<()> {
        self.log(msg, state, context)
    }

    fn warn(&self, msg: String, state: &ConsoleState, context: &mut Context) -> JsResult<()> {
        self.log(msg, state, context)
    }

    fn error(&self, msg: String, state: &ConsoleState, context: &mut Context) -> JsResult<()> {
        self.log(msg, state, context)
    }
}

pub(crate) struct ScriptRuntime {
    pub context: Context,
    pub ctx: DomCtx,
    module_loader: Rc<BlitzModuleLoader>,
    /// Timers that are due and didn't fit into the last slice of time.
    late: VecDeque<Timer>,
    pub slice: Option<Slice>,
    /// What the document's number of changes was when the elements with an `id` got their globals.
    named_at: Option<u64>,
}

/// How long scripts may run before something else has its turn. A script that has begun runs to its
/// end.
#[derive(Clone)]
pub struct Slice {
    pub until: Instant,
    /// Whether somebody waits for an answer, so that scripts should make way at once.
    pub hurry: Arc<AtomicBool>,
    /// Whether scripts have to wait altogether. Events still reach them.
    pub is_paused: bool,
}

impl Slice {
    pub fn is_over(&self) -> bool {
        self.is_paused || self.hurry.load(Ordering::Relaxed) || Instant::now() >= self.until
    }
}

/// Makes the geometry interfaces, the first time a script asks for one.
fn load_geometry(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    context.eval(Source::from_bytes(GEOMETRY_JS))?;
    Ok(JsValue::undefined())
}

impl ScriptRuntime {
    pub fn new(
        doc: Rc<RefCell<BaseDocument>>,
        base_url: Option<&Url>,
        fetcher: Rc<RefCell<Box<dyn ScriptFetcher>>>,
    ) -> Self {
        let module_loader = Rc::new(BlitzModuleLoader::new(
            Rc::clone(&fetcher),
            base_url.cloned(),
        ));
        let ctx = DomCtx::new(doc);
        {
            let mut state = ctx.state.borrow_mut();
            state.base_url = base_url.cloned();
            state.fetcher = Some(fetcher);
        }
        // Share the runtime's clock with boa so that `Date` observes the same
        // (possibly virtual) time as timers
        let clock = ctx.state.borrow().clock.clone();
        let mut context = Context::builder()
            .module_loader(module_loader.clone())
            .clock(Rc::new(crate::clock::BoaClockAdapter::new(clock)))
            .build()
            .expect("failed to build JS context");
        context.set_compiler_thread(true);
        context.insert_data(ctx.clone());

        Console::register_with_logger(LogCrateLogger, &mut context)
            .expect("failed to register console");

        // Register boa_runtime's web-API extensions: atob/btoa, TextEncoder/
        // TextDecoder, structuredClone, queueMicrotask and URL.
        //
        // Deliberately NOT registered:
        // - TimeoutExtension: blitz-vibey-script has its own setTimeout/setInterval/
        //   requestAnimationFrame implementation integrated with the document's
        //   event loop and timer thread
        // - FetchExtension/AbortControllerExtension: fetch should go through
        //   the embedder's net provider, not an internal HTTP client
        boa_runtime::register_extensions(
            (
                boa_runtime::extensions::Base64Extension,
                boa_runtime::extensions::EncodingExtension,
                boa_runtime::extensions::StructuredCloneExtension,
                boa_runtime::extensions::MicrotaskExtension,
                boa_runtime::extensions::UrlExtension,
            ),
            None,
            &mut context,
        )
        .expect("failed to register boa_runtime extensions");

        crate::dom::init_protos(&ctx, &mut context);

        bootstrap::register_globals(&ctx, base_url, &mut context);
        context
            .register_global_callable(
                js_string!("__blitz_load_geometry"),
                0,
                NativeFunction::from_fn_ptr(load_geometry),
            )
            .expect("failed to register the geometry loader");

        let mut runtime = Self {
            context,
            ctx,
            module_loader,
            late: VecDeque::new(),
            slice: None,
            named_at: None,
        };

        // Install JavaScript APIs after the native bindings.
        runtime.eval_internal(BOOTSTRAP_JS, "<blitz-bootstrap>");
        runtime.eval_internal(GEOMETRY_LATER_JS, "<blitz-geometry>");

        runtime
    }

    /// Evaluate a script, logging (but not propagating) any uncaught errors,
    /// then drain the microtask queue.
    pub fn eval(&mut self, code: &str, description: &str) {
        self.eval_internal(code, description);
        self.run_jobs(description);
    }

    /// Runs a script that was already read, then drains the microtask queue.
    pub fn eval_parsed(&mut self, script: boa_engine::script::ParsedScript, description: &str) {
        let context = &mut self.context;
        let done = boa_engine::Script::from_parsed(script, context)
            .and_then(|script| script.evaluate(context));
        if let Err(error) = done {
            report_js_error(&self.ctx, &mut self.context, description, &error);
        }
        self.run_jobs(description);
    }

    /// Calls a global function, then drains the microtask queue. Unlike with [`Self::eval`],
    /// nothing has to be parsed.
    pub fn call(&mut self, name: &str, args: &[serde_json::Value]) {
        self.call_with_bytes(name, args, None);
    }

    pub fn call_with_bytes(
        &mut self,
        name: &str,
        args: &[serde_json::Value],
        bytes: Option<AlignedVec<u8>>,
    ) {
        if let Err(error) = self.call_internal(name, args, bytes) {
            report_js_error(&self.ctx, &mut self.context, name, &error);
        }
        self.run_jobs(name);
    }

    fn call_internal(
        &mut self,
        name: &str,
        args: &[serde_json::Value],
        bytes: Option<AlignedVec<u8>>,
    ) -> JsResult<()> {
        let context = &mut self.context;
        let function = context.global_object().get(JsString::from(name), context)?;
        let Some(function) = function.as_callable() else {
            return Ok(());
        };
        let args = args.iter().map(|arg| JsValue::from_json(arg, context));
        let mut args = args.collect::<JsResult<Vec<_>>>()?;
        if let Some(bytes) = bytes {
            let buffer = JsArrayBuffer::from_byte_block(bytes, context)?;
            args.push(JsUint8Array::from_array_buffer(buffer, context)?.into());
        }
        function.call(&JsValue::undefined(), &args, context)?;
        Ok(())
    }

    fn eval_internal(&mut self, code: &str, description: &str) {
        if let Err(error) = self.context.eval(Source::from_bytes(code)) {
            report_js_error(&self.ctx, &mut self.context, description, &error);
        }
    }

    /// Run pending promise jobs (microtasks)
    pub fn run_jobs(&mut self, description: &str) {
        if let Err(error) = self.context.run_jobs() {
            report_js_error(&self.ctx, &mut self.context, description, &error);
        }
    }

    /// Set the value exposed as `document.readyState`
    pub fn set_ready_state(&mut self, ready_state: ReadyState) {
        self.ctx.state.borrow_mut().ready_state = ready_state;
    }
}
