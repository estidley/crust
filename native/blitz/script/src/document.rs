//! [`ScriptDocument`]: a [`Document`] implementation with JavaScript support

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::task::{Context as TaskContext, Waker};
use std::time::Duration;

use blitz_dom::{BaseDocument, DocGuard, DocGuardMut, Document, DocumentConfig, EventDriver};
use blitz_html::{DocumentHtmlParser, HtmlProvider};
use blitz_traits::events::{DomEvent, UiEvent};
use blitz_traits::time::Timestamp;
use url::Url;
use web_time::Instant;

use crate::event_handler::ScriptEventHandler;
use crate::fetch::{DefaultScriptFetcher, FetchError, ScriptFetcher, document_may_load};
use crate::runtime::{ScriptRuntime, Slice, frame_interval};

/// A `<script>` element found in the document
struct PendingScript {
    src: Option<String>,
    inline_text: String,
    /// What the [`ScriptFetcher`] calls a script without an address.
    name: Url,
    is_module: bool,
    /// Browsers don't show anything of a page before these have run.
    is_in_head: bool,
    turn: Turn,
}

/// When a script gets to run.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Turn {
    /// In order, and the page waits for it.
    Blocking,
    /// In order, after everything that blocks. This is for `defer` and modules.
    Deferred,
    /// `async`: whenever it's there.
    Any,
}

/// The scripts that came with the page and haven't run yet.
struct Startup {
    blocking: VecDeque<PendingScript>,
    deferred: VecDeque<PendingScript>,
    any_time: Vec<PendingScript>,
    /// Whether pages have heard that all of the document is there.
    is_interactive: bool,
    is_loaded: bool,
}

/// What [`ScriptDocument::run_next_script`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptStep {
    /// Something ran. There may be more.
    Ran,
    /// The next script isn't there yet.
    Waits,
    /// All scripts have run, and the page knows that it's loaded.
    Done,
}

/// A script that the document names.
#[derive(Debug, Clone)]
pub struct ExternalScript {
    pub url: Url,
    pub is_module: bool,
}

/// A [`Document`] which executes the JavaScript contained in the document's
/// `<script>` tags, exposing DOM APIs backed by `blitz-dom` to the scripts.
///
/// Construct with [`ScriptDocument::from_html`], then call
/// [`execute_scripts`](ScriptDocument::execute_scripts) (this also happens
/// automatically on the first [`poll`](Document::poll)). UI events pushed via
/// [`handle_ui_event`](Document::handle_ui_event) are dispatched to JavaScript
/// event listeners before Blitz's default actions run.
pub struct ScriptDocument {
    inner: Rc<RefCell<BaseDocument>>,
    runtime: ScriptRuntime,
    base_url: Option<Url>,
    /// Shared with the module loader registered on the Boa context
    fetcher: Rc<RefCell<Box<dyn ScriptFetcher>>>,
    scripts_executed: bool,
    startup: Option<Startup>,

    // Timer wakeups: a background thread which wakes the event loop (via the
    // `Waker` passed to `poll`) when the next JS timer is due.
    waker: Arc<Mutex<Option<Waker>>>,
    timer_thread: Option<Sender<Instant>>,
    timer_thread_enabled: bool,
}

impl ScriptDocument {
    /// Parse HTML into a [`ScriptDocument`], without sniffing for XML/XHTML.
    ///
    /// Note: this does *not* execute any scripts yet. Call
    /// [`execute_scripts`](Self::execute_scripts) to do so (or rely on the
    /// first `poll` doing it automatically).
    pub fn from_html(html: &str, config: DocumentConfig) -> Self {
        Self::parse_with(html, config, DocumentHtmlParser::parse_into_mutator)
    }

    /// Parse HTML or XML (XHTML) into a [`ScriptDocument`], sniffing the content to
    /// decide between HTML and XML parsing.
    ///
    /// Note: this does *not* execute any scripts yet. Call
    /// [`execute_scripts`](Self::execute_scripts) to do so (or rely on the
    /// first `poll` doing it automatically).
    pub fn from_markup(markup: &str, config: DocumentConfig) -> Self {
        Self::parse_with(
            markup,
            config,
            DocumentHtmlParser::parse_markup_into_mutator,
        )
    }

    fn parse_with(
        content: &str,
        mut config: DocumentConfig,
        parse: impl for<'a, 'd> Fn(&'a mut blitz_dom::DocumentMutator<'d>, &str),
    ) -> Self {
        if config.html_parser_provider.is_none() {
            config.html_parser_provider = Some(Arc::new(HtmlProvider));
        }

        let mut doc = BaseDocument::new(config);
        let mut mutr = doc.mutate();
        parse(&mut mutr, content);
        drop(mutr);

        Self::from_base_document(doc)
    }

    /// Wrap an already-parsed [`BaseDocument`] in a [`ScriptDocument`] without
    /// reparsing the HTML.
    ///
    /// The base URL for resolving external script sources is taken from the
    /// document ([`BaseDocument::base_url`]).
    ///
    /// Note: for `innerHTML` support the document must have been created with
    /// an HTML parser provider (e.g. `blitz_html::HtmlProvider`) set in its
    /// [`DocumentConfig`].
    pub fn from_base_document(doc: BaseDocument) -> Self {
        // The default base url (set when `DocumentConfig.base_url` is `None`) is a
        // meaningless data url. Treat it as "no base url".
        let base_url = Some(doc.base_url().clone()).filter(|url| url.scheme() != "data");

        let inner = Rc::new(RefCell::new(doc));
        let fetcher: Rc<RefCell<Box<dyn ScriptFetcher>>> =
            Rc::new(RefCell::new(Box::new(DefaultScriptFetcher)));
        let runtime = ScriptRuntime::new(Rc::clone(&inner), base_url.as_ref(), Rc::clone(&fetcher));

        Self {
            inner,
            runtime,
            base_url,
            fetcher,
            scripts_executed: false,
            startup: None,
            waker: Arc::new(Mutex::new(None)),
            timer_thread: None,
            timer_thread_enabled: true,
        }
    }

    /// Disable the background timer thread which wakes the event loop (via the
    /// `Waker` passed to `poll`) when the next JS timer is due.
    ///
    /// Useful for embedders which drive timers manually by polling
    /// [`next_timer_deadline`](Self::next_timer_deadline) and calling
    /// [`poll`](Document::poll), and therefore don't need wakeups.
    pub fn without_timer_thread(mut self) -> Self {
        self.timer_thread_enabled = false;
        self
    }

    /// Switch the document's clock (which drives JS timer deadlines and
    /// `Date`) to virtual time: time stops at the document's current frame time
    /// and only advances via
    /// [`advance_clock_to`](Self::advance_clock_to).
    ///
    /// Intended for embedders which drive timers manually by polling
    /// [`next_timer_deadline`](Self::next_timer_deadline) and calling
    /// [`poll`](Document::poll): instead of sleeping until the
    /// next deadline they can jump the clock straight to it, preserving timer
    /// ordering without wall-clock waiting. Should be combined with
    /// [`without_timer_thread`](Self::without_timer_thread) (the timer thread
    /// sleeps in real time).
    pub fn with_virtual_time(self) -> Self {
        let now = self.inner().frame_time();
        self.runtime.ctx.state.borrow().clock.make_virtual(now);
        self
    }

    /// The current time according to the document's clock (virtual or real)
    pub fn clock_now(&self) -> Timestamp {
        self.runtime.ctx.state.borrow().clock.now()
    }

    /// Advance a virtual clock to `deadline` (never backwards). Does nothing
    /// unless [`with_virtual_time`](Self::with_virtual_time) was used.
    pub fn advance_clock_to(&mut self, deadline: Timestamp) {
        self.runtime.ctx.state.borrow().clock.advance_to(deadline);
    }

    /// Override the [`ScriptFetcher`] used to load external (`src="..."`) scripts
    /// and ES module imports. The default fetcher supports `file:` and `data:` URLs.
    pub fn with_fetcher(self, fetcher: impl ScriptFetcher) -> Self {
        *self.fetcher.borrow_mut() = Box::new(fetcher);
        self
    }

    /// Runs all scripts of the document, in the order in which browsers do it. Does nothing if
    /// they have run before.
    pub fn execute_scripts(&mut self) {
        self.begin_scripts();
        while self.run_next_script(|_| true) != ScriptStep::Done {}
    }

    /// The document goes without its scripts.
    pub fn skip_scripts(&mut self) {
        self.scripts_executed = true;
    }

    /// Gets ready for [`Self::run_next_script`].
    pub fn begin_scripts(&mut self) {
        if self.scripts_executed {
            return;
        }
        self.queue_scripts(self.collect_scripts());
    }

    /// Discover preloads and queue their execution from the same document walk.
    /// Only large classic inline scripts need a separate copy for the parser thread.
    pub fn begin_scripts_with_preloads(
        &mut self,
        minimum: usize,
    ) -> (Vec<ExternalScript>, Vec<(Url, String)>) {
        if self.scripts_executed {
            return (Vec::new(), Vec::new());
        }
        let scripts = self.collect_scripts();
        let external = self.external_from(&scripts);
        let inline = scripts
            .iter()
            .filter(|s| s.src.is_none() && !s.is_module && s.inline_text.len() >= minimum)
            .map(|s| (s.name.clone(), s.inline_text.clone()))
            .collect();
        self.queue_scripts(scripts);
        (external, inline)
    }

    fn queue_scripts(&mut self, scripts: Vec<PendingScript>) {
        self.scripts_executed = true;
        let (mut blocking, mut deferred) = (VecDeque::new(), VecDeque::new());
        let mut any_time = Vec::new();
        for script in scripts {
            match script.turn {
                Turn::Blocking => blocking.push_back(script),
                Turn::Deferred => deferred.push_back(script),
                Turn::Any => any_time.push(script),
            }
        }
        self.startup = Some(Startup {
            blocking,
            deferred,
            any_time,
            is_interactive: false,
            is_loaded: false,
        });
    }

    /// Whether browsers would show the document by now, although not all scripts have run.
    pub fn may_be_shown(&self) -> bool {
        let startup = self.startup.as_ref();
        startup.is_none_or(|startup| !startup.blocking.iter().any(|script| script.is_in_head))
    }

    /// Runs the script whose turn it is, if `has_arrived` says that it's there.
    pub fn run_next_script(&mut self, has_arrived: impl Fn(&Url) -> bool) -> ScriptStep {
        let Some(mut startup) = self.startup.take() else {
            return ScriptStep::Done;
        };
        let is_there = |script: &PendingScript| {
            let url = match &script.src {
                Some(src) => self.resolve_script_url(src),
                None => Some(script.name.clone()),
            };
            url.is_none_or(|url| has_arrived(&url))
        };
        let next = if startup.blocking.front().is_some_and(is_there) {
            startup.blocking.pop_front()
        } else if let Some(at) = startup.any_time.iter().position(is_there) {
            Some(startup.any_time.remove(at))
        } else if !startup.blocking.is_empty() {
            self.startup = Some(startup);
            return ScriptStep::Waits;
        } else if !startup.is_interactive {
            startup.is_interactive = true;
            self.runtime
                .set_ready_state(crate::state::ReadyState::Interactive);
            None
        } else if startup.deferred.front().is_some_and(is_there) {
            startup.deferred.pop_front()
        } else if !startup.deferred.is_empty() {
            self.startup = Some(startup);
            return ScriptStep::Waits;
        } else if !startup.is_loaded {
            startup.is_loaded = true;
            self.startup = Some(startup);
            self.runtime.dispatch_document_event("DOMContentLoaded");
            self.after_step();
            return ScriptStep::Ran;
        } else if !startup.any_time.is_empty() {
            self.startup = Some(startup);
            return ScriptStep::Waits;
        } else {
            self.runtime
                .set_ready_state(crate::state::ReadyState::Complete);
            self.runtime.install_body_onload_attribute();
            self.runtime.dispatch_window_event("load");
            self.after_step();
            return ScriptStep::Done;
        };
        self.startup = Some(startup);
        if let Some(script) = next {
            self.run_script(script);
            self.after_step();
        }
        ScriptStep::Ran
    }

    fn after_step(&mut self) {
        self.request_redraw();
        self.arm_timer_thread();
    }

    fn run_script(&mut self, script: PendingScript) {
        // HTML named element access: elements with ids are exposed as globals
        self.runtime.sync_named_element_globals();
        let (code, url) = match script.src {
            Some(src) => {
                let Some(url) = self.resolve_script_url(&src) else {
                    self.record_error(format!("could not resolve script URL {src:?}"));
                    return;
                };
                if !document_may_load(self.base_url.as_ref(), &url) {
                    self.record_error(format!(
                        "failed to fetch script {url}: {}",
                        FetchError::Forbidden(url.clone())
                    ));
                    return;
                }
                if !script.is_module {
                    let parsed = self.fetcher.borrow().parsed(&url);
                    if let Some(parsed) = parsed {
                        self.runtime.eval_parsed(parsed, url.as_str());
                        return;
                    }
                }
                let fetch_result = self.fetcher.borrow().fetch(&url);
                let code = match fetch_result {
                    Ok(code) => code,
                    Err(error) => {
                        self.record_error(format!("failed to fetch script {url}: {error}"));
                        return;
                    }
                };
                (code, Some(url))
            }
            None => {
                if !script.is_module {
                    let parsed = self.fetcher.borrow().parsed(&script.name);
                    if let Some(parsed) = parsed {
                        self.runtime.eval_parsed(parsed, "<inline script>");
                        return;
                    }
                }
                (script.inline_text, None)
            }
        };

        if script.is_module {
            // Inline modules resolve imports against the document base URL
            let module_url = url.or_else(|| self.base_url.clone());
            self.runtime.eval_module(&code, module_url.as_ref());
        } else {
            let description = url.as_ref().map_or("<inline script>", Url::as_str);
            self.runtime.eval(&code, description);
        }
    }

    /// The resolved URLs of the document's external (`<script src="...">`) scripts,
    /// in document order, omitting those the document may not load
    /// (see [`document_may_load`]).
    ///
    /// The [`ScriptFetcher`] API is synchronous, so embedders with asynchronous
    /// networking can use this to prefetch script sources before calling
    /// [`execute_scripts`](Self::execute_scripts), and then serve them from memory
    /// via a custom fetcher (see [`with_fetcher`](Self::with_fetcher)).
    pub fn external_script_urls(&self) -> Vec<Url> {
        let scripts = self.external_scripts().into_iter();
        scripts.map(|script| script.url).collect()
    }

    /// Like [`Self::external_script_urls`], with what kind of script each one is.
    pub fn external_scripts(&self) -> Vec<ExternalScript> {
        self.external_from(&self.collect_scripts())
    }

    fn external_from(&self, scripts: &[PendingScript]) -> Vec<ExternalScript> {
        let scripts = scripts.iter().filter_map(|script| {
            let url = self.resolve_script_url(script.src.as_deref()?)?;
            document_may_load(self.base_url.as_ref(), &url).then_some(ExternalScript {
                url,
                is_module: script.is_module,
            })
        });
        scripts.collect()
    }

    /// The classic scripts whose text is in the document, and the names under which the
    /// [`ScriptFetcher`] may have them parsed when it's their turn.
    pub fn inline_scripts(&self) -> Vec<(Url, String)> {
        let scripts = self.collect_scripts().into_iter();
        let scripts = scripts.filter(|script| script.src.is_none() && !script.is_module);
        scripts
            .map(|script| (script.name, script.inline_text))
            .collect()
    }

    /// Resolve a script `src` attribute against the document's base URL
    fn resolve_script_url(&self, src: &str) -> Option<Url> {
        match &self.base_url {
            Some(base) => base.join(src).ok(),
            None => Url::parse(src).ok(),
        }
    }

    /// Evaluate arbitrary JavaScript code in the document's script context
    pub fn eval(&mut self, code: &str) {
        self.runtime.sync_named_element_globals();
        self.runtime.eval(code, "<eval>");
        self.request_redraw();
        self.arm_timer_thread();
    }

    /// Runs a script that was read before, maybe on another thread.
    pub fn eval_parsed(&mut self, script: crate::ParsedScript, description: &str) {
        self.runtime.sync_named_element_globals();
        self.runtime.eval_parsed(script, description);
        self.after_step();
    }

    /// Calls a global function with data. This is a lot faster than [`Self::eval`], above all
    /// for large data.
    pub fn call(&mut self, name: &str, args: &[serde_json::Value]) {
        self.runtime.call(name, args);
        self.request_redraw();
        self.arm_timer_thread();
    }

    /// Calls a global function with a final Uint8Array argument, transferring the byte block.
    pub fn call_with_bytes(
        &mut self,
        name: &str,
        args: &[serde_json::Value],
        bytes: boa_engine::object::builtins::AlignedVec<u8>,
    ) {
        self.runtime.call_with_bytes(name, args, Some(bytes));
        self.request_redraw();
        self.arm_timer_thread();
    }

    /// Drain messages sent from JavaScript via the global
    /// `__blitz_send_message(message)` native function.
    ///
    /// This provides a simple JS -> embedder communication channel (used, for
    /// example, by the WPT runner to collect testharness.js results).
    pub fn take_messages(&mut self) -> Vec<String> {
        std::mem::take(&mut self.runtime.ctx.state.borrow_mut().outbound_messages)
    }

    /// Drain uncaught JavaScript errors (from script loading/evaluation, event
    /// listeners, timer callbacks and promise jobs).
    ///
    /// Errors are captured rather than printed: it is up to the embedder to
    /// drain them and decide how to surface them (log, record as test
    /// failures, ...). At most 256 errors are retained between drains. When the
    /// `tracing` feature is enabled errors are additionally logged via
    /// `tracing::error!`.
    pub fn take_js_errors(&mut self) -> Vec<String> {
        std::mem::take(&mut self.runtime.ctx.state.borrow_mut().uncaught_errors)
    }

    /// Record an error for collection via [`take_js_errors`](Self::take_js_errors)
    fn record_error(&mut self, message: String) {
        #[cfg(feature = "tracing")]
        tracing::error!("blitz-vibey-script: {message}");
        self.runtime.ctx.state.borrow_mut().record_error(message);
    }

    /// Boa's runtime limits for this document's JavaScript: loop iterations,
    /// recursion depth and VM stack size.
    ///
    /// Embedders that run untrusted pages can bound a synchronous infinite
    /// loop such as `while (true) {}` with
    /// [`set_loop_iteration_limit`](boa_engine::vm::RuntimeLimits::set_loop_iteration_limit).
    /// Exceeding a limit throws an error that JavaScript cannot catch. The
    /// script stops, and the error is reported through
    /// [`take_js_errors`](Self::take_js_errors).
    pub fn runtime_limits_mut(&mut self) -> &mut boa_engine::vm::RuntimeLimits {
        self.runtime.context.runtime_limits_mut()
    }

    /// The deadline of the soonest pending JS timer (if any).
    ///
    /// Embedders which drive the document manually (rather than through an
    /// event loop `Waker`) can sleep until this deadline and then call
    /// [`poll`](Document::poll) to run due timers.
    pub fn next_timer_deadline(&self) -> Option<Timestamp> {
        self.runtime.next_timer_deadline()
    }

    /// Limits how long timers run in each [`poll`](Document::poll). The rest runs in the next one.
    pub fn set_slice(&mut self, slice: Option<Slice>) {
        self.runtime.slice = slice;
    }

    /// Whether nobody can see the document. Then there are no frames, and timers take longer.
    pub fn set_hidden(&mut self, hidden: bool) {
        self.runtime.set_hidden(hidden);
        self.arm_timer_thread();
    }

    /// When the document next needs a frame (a [`poll`](Document::poll) and a style
    /// resolve) for something other than a timer, if it does: now if it has queued events
    /// to dispatch, and a frame interval from now if it is animating.
    pub fn next_frame_deadline(&self) -> Option<Timestamp> {
        let inner = self.inner.borrow();
        if inner.has_pending_events() {
            Some(self.clock_now())
        } else if inner.is_animating() {
            Some(self.clock_now() + frame_interval())
        } else {
            None
        }
    }

    /// When the document next has work to do: the sooner of
    /// [`next_timer_deadline`](Self::next_timer_deadline) and
    /// [`next_frame_deadline`](Self::next_frame_deadline).
    pub fn next_deadline(&self) -> Option<Timestamp> {
        match (self.next_timer_deadline(), self.next_frame_deadline()) {
            (Some(timer), Some(frame)) => Some(timer.min(frame)),
            (timer, frame) => timer.or(frame),
        }
    }

    /// Dispatch a synthetic DOM event (e.g. a click created with
    /// [`Node::synthetic_click_event`](blitz_dom::Node::synthetic_click_event))
    /// through the document's event driver. The event is exposed to JavaScript
    /// event listeners, and Blitz's default actions run unless prevented.
    pub fn dispatch_dom_event(&mut self, event: DomEvent) {
        let handler = ScriptEventHandler {
            runtime: &mut self.runtime,
        };
        let mut driver = EventDriver::new(&mut self.inner, handler);
        driver.handle_dom_event(event);

        self.request_redraw();
        self.arm_timer_thread();
    }

    /// Find `<script>` elements in document order
    fn collect_scripts(&self) -> Vec<PendingScript> {
        let doc = self.inner.borrow();
        let mut scripts = Vec::new();
        let mut is_in_head = true;
        let mut stack = vec![doc.root_node().id];

        while let Some(node_id) = stack.pop() {
            let Some(node) = doc.get_node(node_id) else {
                continue;
            };

            if let Some(element) = node.element_data() {
                is_in_head &= element.name.local != blitz_dom::local_name!("body");
                if element.name.local == blitz_dom::local_name!("script") {
                    // Skip non-JavaScript script types (e.g. JSON data blocks)
                    let script_type = element
                        .attr(blitz_dom::local_name!("type"))
                        .unwrap_or("")
                        .trim()
                        .to_ascii_lowercase();
                    let is_js = matches!(
                        script_type.as_str(),
                        "" | "text/javascript" | "application/javascript" | "module"
                    );
                    let is_module = script_type == "module";
                    let has = |name: &str| {
                        let mut names = element.attrs().iter();
                        names.any(|attr| &*attr.name.local == name)
                    };
                    // The ones with `nomodule` are for browsers from before 2018.
                    if is_js && (is_module || !has("nomodule")) {
                        let src = element.attr(blitz_dom::local_name!("src"));
                        let turn = match () {
                            () if has("async") && (is_module || src.is_some()) => Turn::Any,
                            () if is_module || (has("defer") && src.is_some()) => Turn::Deferred,
                            () => Turn::Blocking,
                        };
                        let name = Url::parse(&format!("about:inline-script-{node_id:?}"))
                            .expect("only letters and numbers are added");
                        scripts.push(PendingScript {
                            name,
                            src: src.map(str::to_string),
                            inline_text: if src.is_none() {
                                node.text_content()
                            } else {
                                String::new()
                            },
                            is_module,
                            is_in_head,
                            turn,
                        });
                    }
                    continue;
                }
            }

            stack.extend(node.dom_children().iter().rev().copied());
        }

        scripts
    }

    fn request_redraw(&self) {
        self.inner.borrow().shell_provider.request_redraw();
    }

    /// Ensure the timer thread is armed to wake the event loop when the next
    /// JS timer is due.
    fn arm_timer_thread(&mut self) {
        if !self.timer_thread_enabled {
            return;
        }
        let Some(deadline) = self.runtime.next_timer_deadline() else {
            return;
        };
        let deadline = Instant::now() + (deadline - self.clock_now());

        let sender = self.timer_thread.get_or_insert_with(|| {
            let (tx, rx) = channel::<Instant>();
            let waker = Arc::clone(&self.waker);
            std::thread::Builder::new()
                .name("blitz-vibey-script-timers".to_string())
                .spawn(move || timer_thread_main(rx, waker))
                .expect("failed to spawn timer thread");
            tx
        });

        // If the thread has exited (channel disconnected) drop the sender so a
        // new thread is spawned next time.
        if sender.send(deadline).is_err() {
            self.timer_thread = None;
        }
    }
}

/// How long before a deadline the timer thread starts to wait precisely.
const PRECISE: Duration = Duration::from_millis(32);

/// Background thread which wakes the event loop when JS timers are due
fn timer_thread_main(rx: Receiver<Instant>, waker: Arc<Mutex<Option<Waker>>>) {
    let mut deadline: Option<Instant> = None;

    loop {
        match deadline {
            None => match rx.recv() {
                Ok(new_deadline) => deadline = Some(new_deadline),
                Err(_) => return,
            },
            Some(current) => {
                let now = Instant::now();
                if current <= now {
                    if let Some(waker) = waker.lock().unwrap().as_ref() {
                        waker.wake_by_ref();
                    }
                    deadline = None;
                    continue;
                }
                // Waiting for messages can take several milliseconds longer than asked, which
                // is too much for animations. Sleeping doesn't, but is deaf.
                let left = current - now;
                if left < PRECISE {
                    std::thread::sleep(left.min(Duration::from_millis(1)));
                    deadline = Some(rx.try_iter().fold(current, Instant::min));
                    continue;
                }
                match rx.recv_timeout(left - PRECISE / 2) {
                    Ok(new_deadline) => deadline = Some(new_deadline.min(current)),
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        }
    }
}

impl Document for ScriptDocument {
    fn inner(&self) -> DocGuard<'_> {
        DocGuard::RefCell(self.inner.borrow())
    }

    fn inner_mut(&mut self) -> DocGuardMut<'_> {
        DocGuardMut::RefCell(self.inner.borrow_mut())
    }

    fn handle_ui_event(&mut self, event: UiEvent) {
        let handler = ScriptEventHandler {
            runtime: &mut self.runtime,
        };
        let mut driver = EventDriver::new(&mut self.inner, handler);
        driver.handle_ui_event(event);

        // JS may have mutated the DOM or scheduled timers
        self.request_redraw();
        self.arm_timer_thread();
    }

    fn poll(&mut self, task_context: Option<TaskContext>) -> bool {
        // Store the waker so the timer thread can wake the event loop
        if let Some(cx) = &task_context {
            let mut waker = self.waker.lock().unwrap();
            let stale = waker
                .as_ref()
                .map(|old| !old.will_wake(cx.waker()))
                .unwrap_or(true);
            if stale {
                *waker = Some(cx.waker().clone());
            }
        }

        // Execute scripts on first poll if they haven't been run explicitly
        let mut ran = false;
        if !self.scripts_executed {
            self.execute_scripts();
            ran = true;
        }

        ran |= self.runtime.run_due_timers();

        // Dispatch events queued on the document by scripts (e.g. focus events from
        // `element.focus()`) or by the embedder since it was last driven
        if self.inner.borrow().has_pending_events() {
            let handler = ScriptEventHandler {
                runtime: &mut self.runtime,
            };
            EventDriver::new(&mut self.inner, handler).flush_pending_events();
            ran = true;
        }

        self.arm_timer_thread();
        ran
    }
}
