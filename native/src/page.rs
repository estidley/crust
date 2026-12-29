//! Turns an address into a page that can be shown and used.

use crate::bridge::{Mail, Mailbox, Wish};
use crate::internal;
use crate::net::{
    Arrivals, Code, Failure, Net, Parts, READ_APART, Reply, Scripts, USER_AGENT, is_html, is_web,
    same_site,
};
use crate::pane::PageShell;
use crate::pane::Remote;
use crate::settings::Store;
use crate::shelf::Shelves;
use crate::shields;
use blitz_dom::{
    BaseDocument, DocGuard, DocGuardMut, Document, DocumentConfig, FontContext, LocalName,
    Namespace, NodeId, QualName, StyleThreading, UserAgentStylesheet,
};
use blitz_html::HtmlProvider;
use blitz_traits::events::{MouseEventButton, UiEvent, UiEventData};
use blitz_traits::navigation::{NavigationOptions, NavigationProvider, NavigationTarget};
use blitz_traits::net::{Body, Method, Request, Url};
use blitz_traits::shell::{ShellProvider, Viewport};
use blitz_traits::time::Timestamp;
use blitz_vibey_script::{ExternalScript, ScriptDocument, ScriptStep, Slice};
use dioxus_native::SubDocumentAttr;
use dioxus_native::prelude::Modifiers;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::task::{Context, Waker};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedSender;

/// Browser features the script engine doesn't have yet. One function around
/// them all, so pages can't reach what they share. Heavy optional APIs
/// (`WebAssembly`, `crypto.subtle`, `indexedDB`, `canvas` / `WebGL`) load on first access via `lazy_apis.js`.
const WEB: &str = concat!(
    "(() => { \"use strict\";\n",
    include_str!("web/start.js"),
    include_str!("web/events.js"),
    include_str!("web/nodes.js"),
    include_str!("web/elements.js"),
    include_str!("web/shadow.js"),
    include_str!("web/requests.js"),
    include_str!("web/browser.js"),
    include_str!("web/worker.js"),
    include_str!("web/lazy_apis.js"),
    include_str!("web/media.js"),
    include_str!("web/source.js"),
    include_str!("web/eme.js"),
    include_str!("web/kinds.js"),
    include_str!("web/formats.js"),
    include_str!("web/animate.js"),
    include_str!("web/more.js"),
    "})();",
);

/// Slimmer shim for Web Workers: skips DOM, elements, shadow DOM, canvas, and
/// media shims that workers never use (~170 KB less JS parsed per worker).
const WORKER_WEB: &str = concat!(
    "(() => { \"use strict\";\n",
    include_str!("web/start.js"),
    include_str!("web/events.js"),
    include_str!("web/requests.js"),
    include_str!("web/worker_env.js"),
    include_str!("web/worker.js"),
    include_str!("web/lazy_apis.js"),
    "})();",
);
/// A script that never ends has to be cut off, so that its page can be used again.
const MOST_LOOPS: u64 = 50_000_000;
/// How deeply calls can nest, about the same as in Chrome. All of them together need
/// up to 21 MB of the stack, which `build.rs` and `worker.rs` make big enough.
const MOST_CALLS: usize = 10_000;
/// What has to be left of the stack for a call: layout and other work that it asks for.
const SPARE_STACK: usize = 8 << 20;
/// How many values those calls can keep on the script engine's own stack.
const MOST_VALUES: usize = 1 << 20;
/// What one site may save, in bytes.
const MOST_SAVED: usize = 10_000_000;
/// How much a page may allocate before it collects its garbage when it has nothing to do.
const IDLE_GARBAGE: usize = 1 << 20;
/// How long a page has to have nothing to do before that. Collecting means looking at everything
/// that is alive, and while a page loads, the gaps between two answers are shorter than that.
pub const QUIET: Duration = Duration::from_millis(300);
/// Some pages always have something to do. Their garbage can't wait for a quiet moment.
const LATEST: Duration = Duration::from_secs(10);

/// Busy pages and workers can run timers or receive video events forever.
/// Keep new scripts off the cleanup path while they are starting.
pub(crate) fn retire_old_scripts() {
    let freed = boa_engine::script::forget_overdue(LATEST, Duration::from_millis(1));
    if freed != 0 && std::env::var_os("CRUST_SCRIPT_CLEANUP").is_some() {
        eprintln!("retired {freed} old syntax trees");
    }
}

/// How long after a click or a key a page may open another tab.
const CLICK_LASTS: Duration = Duration::from_secs(3);

/// What a page asks the window to do.
pub enum Order {
    Open {
        from: Url,
        options: NavigationOptions,
        /// Take the place of this page, instead of coming after it.
        replace: bool,
        /// Open it in a tab that stays in the background.
        behind: bool,
    },
    Step(isize),
    /// The page shows something else now, without loading.
    Moved {
        turn: u64,
        url: Url,
        push: bool,
    },
    Rename {
        turn: u64,
        title: String,
    },
    PickerHover {
        selector: String,
        label: String,
    },
    PickerPicked {
        host: String,
        selector: String,
        label: String,
    },
    RefreshChrome,
    /// Somebody clicked with the right button.
    Menu(Box<Menu>),
    /// The page wants the whole window, or gives it back.
    Fullscreen(bool),
    /// How many places have the words that somebody looks for, and which of them they see now.
    Found {
        now: usize,
        all: usize,
    },
}

/// What a right click was on.
#[derive(Clone)]
pub struct Menu {
    /// In the window's pixels, from the page's corner.
    pub at: (f32, f32),
    pub page: Url,
    pub link: Option<Url>,
    pub image: Option<Url>,
    /// The selected text.
    pub text: Option<String>,
    pub editable: bool,
}

/// Shared state for the Shields "Block element" interactive picker.
#[derive(Default)]
pub struct Picker {
    active_tab: AtomicU64,
    pending_hide: Mutex<HashMap<u64, Vec<String>>>,
}

impl Picker {
    pub fn start(&self, tab: u64) {
        self.active_tab.store(tab, Ordering::SeqCst);
    }

    pub fn stop(&self) {
        self.active_tab.store(0, Ordering::SeqCst);
    }

    pub fn is_active(&self, tab: u64) -> bool {
        let active = self.active_tab.load(Ordering::SeqCst);
        active != 0 && active == tab
    }

    pub fn push_hide(&self, tab: u64, selector: String) {
        let mut map = self.pending_hide.lock().expect("no panics while held");
        map.entry(tab).or_default().push(selector);
    }

    pub fn has_hides(&self, tab: u64) -> bool {
        let map = self.pending_hide.lock().expect("no panics while held");
        map.contains_key(&tab)
    }

    pub fn take_hides(&self, tab: u64) -> Vec<String> {
        let mut map = self.pending_hide.lock().expect("no panics while held");
        map.remove(&tab).unwrap_or_default()
    }
}

/// Takes orders from the page in a tab to the window.
#[derive(Clone)]
pub struct Orders(pub UnboundedSender<(u64, Order)>);

/// What a page needs from the window around it.
#[derive(Clone)]
pub struct Surroundings {
    pub net: Arc<Net>,
    pub shelves: Arc<Shelves>,
    pub store: Arc<Store>,
    pub picker: Arc<Picker>,
    pub fonts: FontContext,
    pub view: Viewport,
    pub shell: Arc<dyn ShellProvider>,
    pub orders: Orders,
    pub tab: u64,
    pub turn: u64,
}

/// Follows links. It knows its own page, so a page can't pass for another one.
struct Links {
    orders: Orders,
    tab: u64,
    page: Url,
    behind: Arc<AtomicBool>,
}

impl NavigationProvider for Links {
    fn navigate_to(&self, options: NavigationOptions) {
        let from = self.page.clone();
        // This only fails while Crust is closing.
        let _ = self.orders.0.send((
            self.tab,
            Order::Open {
                from,
                options,
                replace: false,
                behind: self.behind.load(Ordering::Relaxed),
            },
        ));
    }
}

pub struct Loaded {
    pub remote: Remote,
    pub saving: bool,
    pub document: SubDocumentAttr,
    pub title: String,
    pub icon: Option<Url>,
    pub url: Url,
    /// False if this is Crust explaining why the page couldn't be opened.
    pub worked: bool,
}

/// What the window has to know about a new page.
pub struct Facts {
    /// It turned out to be a file to save, so the tab should go on as before.
    pub saving: bool,
    pub title: String,
    pub icon: Option<Url>,
    pub url: Url,
    pub worked: bool,
}

/// How a page comes about.
pub enum Start {
    Visit(Box<Request>, Option<Url>),
    /// The page at this address made Crust panic. This only says so.
    Crashed(Url),
}

impl Start {
    pub const fn url(&self) -> &Url {
        match self {
            Self::Visit(request, _) => &request.url,
            Self::Crashed(url) => url,
        }
    }
}

/// Makes a page. It can't leave the thread it's made on.
pub async fn open(start: Start, around: Surroundings, shell: Arc<PageShell>) -> (Page, Facts) {
    let (request, from) = match start {
        Start::Visit(request, from) => (*request, from),
        Start::Crashed(url) => {
            let text = message(
                "This page crashed",
                "Something on it was too much for Crust. Reload the page to try again.",
            );
            let (orders, tab, turn) = (around.orders.clone(), around.tab, around.turn);
            let (page, facts) = build(url, &text, false, around, shell).await;
            let title = facts.title.clone();
            let _ = orders.0.send((tab, Order::Rename { turn, title }));
            return (page, facts);
        }
    };
    let asked = request.url.clone();
    if asked.scheme() == "about" && asked.path() == "blank" && !asked.has_authority() {
        return build(
            asked,
            "<!doctype html><title></title><body></body>",
            true,
            around,
            shell,
        )
        .await;
    }
    if asked.scheme() == "crust" {
        // Defense-in-depth: never let an external web/file origin navigate to internal `crust:` pages.
        if from.as_ref().is_some_and(|u| u.scheme() != "crust") {
            return build(
                asked,
                &message("Blocked", "Web pages cannot open internal Crust pages."),
                false,
                around,
                shell,
            )
            .await;
        }
        let reply = internal::handle(
            &asked,
            &around.store,
            &around.shelves,
            &around.net.shields,
            around.net.stopped(),
        )
        .await;
        if reply.forget_sites {
            around.net.forget_sites();
        }
        if reply.chrome_changed {
            let _ = around.orders.0.send((around.tab, Order::RefreshChrome));
        }
        let target_url = reply
            .canonical_url
            .and_then(|u| Url::parse(&u).ok())
            .unwrap_or(asked);
        return build(target_url, &reply.html, true, around, shell).await;
    }
    match around.net.visit(request, from).await {
        Ok(reply) => {
            // Servers never hear of this part, so it isn't in what they answer.
            let mut url = reply.url.clone();
            if url.fragment().is_none() {
                url.set_fragment(asked.fragment());
            }
            build(url, &as_html(&reply), true, around, shell).await
        }
        Err(error) => {
            let (text, saving) = match error {
                Failure::Saving => {
                    let name = asked.path().rsplit('/').next().unwrap_or_default();
                    (message("Crust is saving this file", name), true)
                }
                error => (problem(&asked, &error), false),
            };
            let (page, mut facts) = build(asked, &text, false, around, shell).await;
            facts.saving = saving;
            (page, facts)
        }
    }
}

async fn build(
    url: Url,
    html: &str,
    worked: bool,
    around: Surroundings,
    shell: Arc<PageShell>,
) -> (Page, Facts) {
    let Surroundings {
        net,
        picker,
        fonts,
        view,
        orders,
        tab,
        turn,
        ..
    } = around;
    let behind = Arc::new(AtomicBool::new(false));
    let links = Links {
        orders: orders.clone(),
        tab,
        page: url.clone(),
        behind: Arc::clone(&behind),
    };
    let mailbox = Mailbox::new(fonts.clone());
    let parts = Parts::new(
        Arc::clone(&net),
        Some(url.clone()),
        Some(mailbox.postman.clone()),
    );
    static PAGE_CSS: LazyLock<UserAgentStylesheet> =
        LazyLock::new(|| UserAgentStylesheet::parse(include_str!("web/page.css")));
    let mut ua_stylesheets = vec![UserAgentStylesheet::default_sheet(), PAGE_CSS.clone()];
    let hiding = net.hiding_rules(&url);
    if !hiding.is_empty() {
        ua_stylesheets.push(UserAgentStylesheet::parse(&hiding));
    }
    let config = DocumentConfig {
        viewport: Some(view),
        base_url: Some(url.to_string()),
        net_provider: Some(Arc::new(parts)),
        navigation_provider: Some(Arc::new(links)),
        shell_provider: Some(shell),
        html_parser_provider: Some(Arc::new(HtmlProvider)),
        font_ctx: Some(fonts),
        ua_stylesheets,
        style_threading: StyleThreading::Parallel,
        ..Default::default()
    };
    let mut script = ScriptDocument::from_markup(html, config);

    let policy = net.shields.effective_for_url(&url);
    let block_scripts = is_web(&url) && policy.should_block_scripts();
    let (external, inline) = if block_scripts {
        script.skip_scripts();
        (script.external_scripts(), Vec::new())
    } else {
        script.begin_scripts_with_preloads(READ_APART)
    };
    let arrivals = Arc::new(Arrivals::default());
    for ExternalScript {
        url: address,
        is_module,
    } in external
    {
        if block_scripts {
            if net
                .shields
                .check_request(&address, &url, "script", same_site(&url, &address))
                .is_some()
            {
                net.notify_blocked();
            }
            continue;
        }
        if !arrivals.expect(&address) {
            continue;
        }
        let (net, page) = (Arc::clone(&net), url.clone());
        let (arrivals, postman) = (Arc::clone(&arrivals), mailbox.postman.clone());
        tokio::spawn(async move {
            let request = Request::get(address.clone());
            let known = net.sends_cookies(&page, &address);
            let reply = net.part(request, Some(page.clone()), "script").await;
            let text = reply.ok().map(|reply| reply.text());
            if let Some(text) = text.as_ref().filter(|_| !is_module) {
                net.ahead.needed(&net, &page, &address, known, text.len());
            }
            arrivals.arrive(address, text, is_module, move || postman.wake());
        });
    }

    // Some pages bring megabytes of data as a script. Reading it would keep the page waiting.
    for (name, text) in inline {
        if arrivals.expect(&name) {
            let postman = mailbox.postman.clone();
            Arc::clone(&arrivals).arrive(name, Some(text), false, move || postman.wake());
        }
    }

    let site = url.origin().ascii_serialization();
    let (saved, saved_since) = net.storage.saved_by(&site);
    let scripts = Scripts {
        net: Arc::clone(&net),
        page: url.clone(),
        ready: Arc::clone(&arrivals),
        current: RefCell::default(),
        names: module_names(&script, &url),
    };
    let mut script = script.with_fetcher(scripts);
    let fp_seed = farble_seed_for(&site);
    let fp_block = match crate::shields::host_key(&url) {
        Some(host) => {
            let explicit_fp = net
                .shields
                .settings()
                .site_overrides
                .get(&host)
                .and_then(|o| o.block_fingerprinting)
                == Some(true);
            policy.should_block_fingerprinting()
                && (!crate::shields::is_local_host(&host) || explicit_fp)
        }
        None => false,
    };
    let deliver_token = new_deliver_token();
    let about = json!({
        "saved": serde_json::from_str::<Value>(&saved).unwrap_or_default(),
        "web": is_web(&url),
        "site": is_web(&url).then_some(&site),
        "album": mailbox.postman.album.0,
        "fpBlock": fp_block,
        "fpSeed": fp_seed,
        "allowCookies": policy.should_allow_script_cookies(),
        "deliverToken": &deliver_token,
    });
    prepare(&mut script, &about, MOST_LOOPS);
    let layout_changed = Rc::new(Cell::new(false));
    script.inner_mut().layout_listener = Some(Box::new({
        let (layout_changed, postman) = (Rc::clone(&layout_changed), mailbox.postman.clone());
        move || {
            if !layout_changed.replace(true) {
                postman.wake();
            }
        }
    }));

    let mut page = Page {
        script,
        zoom: 1.0,
        behind,
        net,
        picker,
        highlighted: None,
        site,
        saved_since,
        url: url.clone(),
        mailbox,
        deliver_token,
        layout_changed,
        clicked: None,
        title: String::new(),
        orders,
        held: Some(Vec::new()),
        arrivals,
        is_starting: !block_scripts,
        busy_until: Some(Instant::now()),
        tidied: Instant::now(),
        tab,
        turn,
        slice: None,
    };
    page.title = page.current_title();
    page.grant_wishes();
    page.report_errors();
    let facts = Facts {
        saving: false,
        title: page.title.clone(),
        icon: page.icon(),
        url,
        worked,
    };
    (page, facts)
}

/// Generates an unpredictable per-context 128-bit secret authenticating
/// host-to-JS `__crust_deliver` bridge deliveries so page scripts cannot spoof them.
pub fn new_deliver_token() -> String {
    let mut bytes = [0u8; 16];
    let _ = getrandom::fill(&mut bytes);
    let mut out = String::with_capacity(32);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Serializes JSON safely for embedding inside a JavaScript eval expression.
pub fn json_for_js(value: &Value) -> String {
    serde_json::to_string(value)
        .unwrap_or_else(|_| "null".to_owned())
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
        .replace("</", "<\\/")
}

/// Adds what the script engine lacks. `about` tells `web/` where it runs.
/// The lowest address on this thread's stack at which a script may still call something.
fn lowest_call() -> usize {
    let (mut low, mut high) = (0, 0);
    // SAFETY: both are places for one address.
    unsafe {
        windows_sys::Win32::System::Threading::GetCurrentThreadStackLimits(&mut low, &mut high);
    }
    low + SPARE_STACK.min((high - low) / 4)
}

pub fn prepare(script: &mut ScriptDocument, about: &Value, most_loops: u64) {
    prepare_with(script, about, most_loops, WEB);
}

/// Adds only the non-DOM web shim needed by a Web Worker.
pub fn prepare_worker(script: &mut ScriptDocument, about: &Value, most_loops: u64) {
    prepare_with(script, about, most_loops, WORKER_WEB);
}

fn prepare_with(script: &mut ScriptDocument, about: &Value, most_loops: u64, shim: &str) {
    let limits = script.runtime_limits_mut();
    limits.set_loop_iteration_limit(most_loops);
    limits.set_recursion_limit(MOST_CALLS);
    limits.set_stack_size_limit(MOST_VALUES);
    limits.set_lowest_stack_address(lowest_call());
    let about_js = json_for_js(about);
    script.eval(&format!(
        "globalThis.__crust = {{ ...{about_js}, agent: '{USER_AGENT}' }};\
         addEventListener('error', (event) => {{\
            if (globalThis.__crust) __crust.nativeEvent ??= Object.getPrototypeOf(event);\
         }});"
    ));
    // The engine only shows what its events are made of when something happens.
    script.eval("throw 'hello'");
    let _ = script.take_js_errors();
    script.eval(shim);
}

/// Gives scripts what they were waiting for, authenticated with the context's
/// private `deliver_token` so untrusted page scripts cannot forge messages. Stops when `slice` is
/// over, and leaves the rest for the next time.
pub fn deliver(
    mailbox: &mut Mailbox,
    script: &mut ScriptDocument,
    deliver_token: &str,
    slice: Option<&Slice>,
) -> bool {
    let mut any = false;
    let is_paused = slice.is_some_and(|slice| slice.is_paused);
    while !is_paused && !(any && slice.is_some_and(Slice::is_over)) {
        let Some(mail) = mailbox.next() else {
            break;
        };
        any = true;
        let message = match mail {
            Mail::Say(message) => message,
            Mail::Piece { id, bytes } => {
                let token = Value::String(deliver_token.to_owned());
                script.call_with_bytes("__crust_deliver", &[token, json!({ "id": id })], bytes);
                continue;
            }
            Mail::Run { id, code } => {
                say(script, deliver_token, json!({ "id": id, "starts": true }));
                match code {
                    Code::Text(code) => script.eval(&code),
                    Code::Parsed(code) => script.eval_parsed(*code, "<eval>"),
                }
                json!({ "id": id, "ran": true })
            }
        };
        say(script, deliver_token, message);
    }
    any
}

/// Gives a message to the code in `web/`.
fn say(script: &mut ScriptDocument, deliver_token: &str, message: Value) {
    let token = Value::String(deliver_token.to_owned());
    script.call("__crust_deliver", &[token, message]);
}

/// The short names a page gives to modules, in `<script type="importmap">`.
fn module_names(script: &ScriptDocument, page: &Url) -> HashMap<String, Url> {
    let document = script.inner();
    let map = document.query_selector("script[type=importmap]");
    let map = map.ok().flatten().and_then(|id| document.get_node(id));
    let map = map.map(|node| node.text_content()).unwrap_or_default();
    let map: Value = serde_json::from_str(&map).unwrap_or_default();
    let names = map["imports"].as_object().into_iter().flatten();
    let names = names.filter_map(|(name, to)| Some((name.clone(), page.join(to.as_str()?).ok()?)));
    names.collect()
}

/// A page with its scripts, and Crust listening to what they do.
/// How long after a click pages may do what people have to want.
const WANTED: Duration = Duration::from_secs(5);

pub struct Page {
    script: ScriptDocument,
    /// How much larger the page is shown than the window around it.
    pub zoom: f32,
    /// Whether links open in tabs in the background, because of how they were clicked.
    behind: Arc<AtomicBool>,
    net: Arc<Net>,
    picker: Arc<Picker>,
    highlighted: Option<NodeId>,
    site: String,
    /// For saving things in its name.
    saved_since: usize,
    url: Url,
    mailbox: Mailbox,
    deliver_token: String,
    /// Whether scripts that observe sizes and positions have to look again.
    layout_changed: Rc<Cell<bool>>,
    /// When someone last clicked or typed in the page.
    clicked: Option<Instant>,
    title: String,
    orders: Orders,
    /// Orders from before the page was in its tab.
    held: Option<Vec<Order>>,
    /// The scripts that came with it, as far as they are there.
    arrivals: Arc<Arrivals>,
    /// Some of them haven't run yet.
    is_starting: bool,
    /// When it did something last, until its garbage is collected.
    busy_until: Option<Instant>,
    /// When its garbage was collected last.
    tidied: Instant,
    tab: u64,
    turn: u64,
    slice: Option<Slice>,
}

impl Page {
    /// Goes to the place that the address names, as long as nothing else has scrolled the page since
    /// `before`. Says where the page is now.
    pub fn go_to_named_place(&mut self, before: f64) -> Option<f64> {
        let name = self.url.fragment().filter(|name| !name.is_empty())?;
        let mut document = self.script.inner_mut();
        if document.viewport_scroll().y != before {
            return None;
        }
        document.scroll_to_fragment(name);
        Some(document.viewport_scroll().y)
    }

    /// Limits how long scripts run in each `poll`.
    pub fn set_slice(&mut self, slice: Slice) {
        self.script.set_slice(Some(slice.clone()));
        self.slice = Some(slice);
    }

    /// The time on the page's own clock.
    pub fn now(&self) -> Timestamp {
        self.script.clock_now()
    }

    pub fn icon(&self) -> Option<Url> {
        let icon = self.inner().favicon_url()?;
        let icon = self.url.join(&icon).ok()?;
        // Some pages have an empty icon, so that browsers don't ask for one.
        (icon.scheme() != "data" || !icon.path().ends_with(',')).then_some(icon)
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    /// Whether it did something since its garbage was collected.
    pub fn has_garbage(&self) -> bool {
        self.busy_until.is_some()
    }

    pub fn finished_starting(&self) -> bool {
        !self.is_starting
    }

    /// Its scripts can arrive before it's polled for the first time.
    pub fn wake_with(&self, waker: &Waker) {
        self.mailbox.wake_with(waker);
    }

    /// Whether browsers would show the page by now, although not all of its scripts have run.
    pub fn may_be_shown(&self) -> bool {
        self.script.may_be_shown()
    }

    /// Runs the scripts that came with the page, as far as they are there. This stops when the
    /// slice is over, if there is something to show.
    pub fn run_first_scripts(&mut self) -> ScriptStep {
        if !self.is_starting {
            return ScriptStep::Done;
        }
        let mut any = false;
        let step = loop {
            let arrivals = &self.arrivals;
            let step = self.script.run_next_script(|url| !arrivals.is_loading(url));
            any |= step != ScriptStep::Waits;
            let is_over = self.slice.as_ref().is_some_and(Slice::is_over);
            if step != ScriptStep::Ran || (is_over && self.may_be_shown()) {
                break step;
            }
        };
        self.is_starting = step != ScriptStep::Done;
        if any {
            self.busy_until = Some(Instant::now());
            self.after_scripts();
            return ScriptStep::Ran;
        }
        step
    }

    /// The page is in its tab now, so its orders make sense to the window.
    pub fn attached(&mut self) {
        for order in self.held.take().into_iter().flatten() {
            self.send(order);
        }
    }

    fn say(&mut self, message: Value) {
        say(&mut self.script, &self.deliver_token, message);
    }

    /// The page has another size now.
    pub fn resized(&mut self) {
        self.say(json!({ "resized": true }));
    }

    /// Pages hear whether anybody can see them, and don't draw while nobody can.
    pub fn set_shown(&mut self, shown: bool) {
        self.script.set_hidden(!shown);
        self.say(json!({ "shown": shown }));
    }

    pub fn set_compact_video(&mut self, compact: bool) {
        self.say(json!({ "compactVideo": compact }));
    }

    fn send(&mut self, order: Order) {
        match &mut self.held {
            Some(held) => held.push(order),
            // This only fails while Crust is closing.
            None => drop(self.orders.0.send((self.tab, order))),
        }
    }

    fn current_title(&self) -> String {
        let document = self.inner();
        // Drawings have titles too, so any title won't do.
        let title = document.query_selector("head title").ok().flatten();
        let title = title.and_then(|id| document.get_node(id));
        let title = title.map(|node| node.text_content());
        let words = title.unwrap_or_default();
        words.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// Only right after a click or a key, so that pages can't take the window on their own.
    fn set_fullscreen(&mut self, on: bool) {
        let is_wanted = self.clicked.is_some_and(|at| at.elapsed() < WANTED);
        if on && !is_wanted {
            return self.tell_fullscreen(false, true);
        }
        let mark = on.then_some("crust-fullscreen");
        self.script.inner_mut().set_fullscreen(mark);
        self.send(Order::Fullscreen(on));
        self.tell_fullscreen(on, false);
    }

    /// Somebody left fullscreen without asking the page.
    pub fn leave_fullscreen(&mut self) {
        if self.script.inner().fullscreen.is_some() {
            self.script.inner_mut().set_fullscreen(None);
            self.tell_fullscreen(false, false);
        }
    }

    fn tell_fullscreen(&mut self, on: bool, refused: bool) {
        self.say(json!({ "full": on, "refused": refused }));
    }

    pub fn find(&mut self, words: &str, step: isize) {
        let (now, all) = {
            let mut document = self.script.inner_mut();
            document.find_words(words, step);
            (document.found.now, document.found.places.len())
        };
        self.send(Order::Found { now, all });
    }

    fn save_wanted_files(&mut self) {
        let files = std::mem::take(&mut self.script.inner_mut().wanted_files);
        for (url, name) in files {
            if url.scheme() == "blob" {
                // Only the page's scripts know what is in it.
                self.say(json!({ "keep": url.as_str(), "name": name }));
                self.grant_wishes();
            } else {
                let name = Some(name).filter(|name| !name.is_empty());
                self.net.save_file(url, self.url.clone(), name, false);
            }
        }
    }

    /// What a right click on something can be about.
    fn menu_for(&self, node: NodeId, x: f32, y: f32) -> Menu {
        let document = self.script.inner();
        let mut menu = Menu {
            at: (x * self.zoom, y * self.zoom),
            page: self.url.clone(),
            link: None,
            image: None,
            text: document.get_selected_text(),
            editable: false,
        };
        let mut next = Some(node);
        while let Some(node) = next.and_then(|id| document.get_node(id)) {
            next = node.parent;
            let Some(element) = node.element_data() else {
                continue;
            };
            let address = |name: &str| {
                let found = element
                    .attrs()
                    .iter()
                    .find(|attr| &*attr.name.local == name);
                self.url.join(&found?.value).ok()
            };
            match &*element.name.local {
                "a" if menu.link.is_none() => menu.link = address("href"),
                "img" if menu.image.is_none() => menu.image = address("src"),
                _ => {}
            }
            if let Some(input) = element.text_input_data() {
                menu.editable = true;
                menu.text = input.editor.selected_text().map(str::to_owned);
            }
        }
        menu.text = menu.text.filter(|text| !text.trim().is_empty());
        menu
    }

    /// Does what the page's scripts asked for.
    fn grant_wishes(&mut self) {
        for message in self.script.take_messages() {
            match serde_json::from_str(&message) {
                Ok(wish) => self.grant(wish),
                Err(error) => eprintln!("{}: a message Crust can't read: {error}", self.site),
            }
        }
    }

    fn grant(&mut self, wish: Wish) {
        let Some(wish) = self.mailbox.handle(&self.net, &self.url, wish) else {
            return;
        };
        let order = match wish {
            Wish::Store { items } => {
                // Written again, because it ends up inside a script of ours.
                let text = serde_json::to_string(&items).expect("text always fits in JSON");
                if text.len() <= MOST_SAVED {
                    let storage = &self.net.storage;
                    storage.save_for(&self.site, text, self.saved_since);
                }
                return;
            }
            Wish::Open {
                url,
                beside,
                replace,
                form,
            } => {
                let clicked = self.clicked.is_some_and(|at| at.elapsed() < CLICK_LASTS);
                if beside && !clicked {
                    // Nobody asked for this, so it's most likely an ad.
                    return;
                }
                let mut options = NavigationOptions::new(url, None, 0);
                if beside {
                    self.clicked = None;
                    options = options.with_target(NavigationTarget::Blank);
                }
                if let Some(form) = form {
                    options.content_type = Some("application/x-www-form-urlencoded".to_owned());
                    options = options
                        .with_method(Method::POST)
                        .with_document_resource(Body::Bytes(form.into()));
                }
                let from = self.url.clone();
                Order::Open {
                    from,
                    options,
                    replace,
                    behind: false,
                }
            }
            Wish::Keep { name, url } => {
                let name = if name.is_empty() {
                    "download".to_owned()
                } else {
                    name
                };
                self.net.save_file(url, self.url.clone(), Some(name), false);
                return;
            }
            Wish::Fullscreen { on } => return self.set_fullscreen(on),
            Wish::Step { by } => Order::Step(by),
            Wish::Moved { url, push } => {
                // Otherwise a page could pass for another site.
                if url.origin() != self.url.origin() {
                    return;
                }
                self.url = url.clone();
                let turn = self.turn;
                Order::Moved { turn, url, push }
            }
            _ => return,
        };
        self.send(order);
    }

    /// Script errors are normal on the web. They are shown only when asked for.
    fn report_errors(&mut self) {
        let errors = self.script.take_js_errors();
        if std::env::var_os("CRUST_SCRIPT_ERRORS").is_some() {
            for error in errors {
                eprintln!("{}: {error}", self.site);
            }
        }
    }

    /// Has scripts compare the sizes and positions they observe. Says whether they changed
    /// anything.
    fn report_layout(&mut self) -> bool {
        // It's set again if what scripts do now moves something.
        if !self.layout_changed.take() {
            return false;
        }
        let before = self.script.inner().changes();
        self.say(json!({ "layout": true }));
        self.script.inner().changes() != before
    }

    fn after_scripts(&mut self) {
        self.grant_wishes();
        self.save_wanted_files();
        self.report_errors();
        let title = self.current_title();
        if title != self.title {
            self.title.clone_from(&title);
            let turn = self.turn;
            self.send(Order::Rename { turn, title });
        }
    }
}

impl Document for Page {
    fn inner(&self) -> DocGuard<'_> {
        self.script.inner()
    }

    fn inner_mut(&mut self) -> DocGuardMut<'_> {
        self.script.inner_mut()
    }

    fn handle_ui_event(&mut self, event: UiEvent) {
        if let UiEventData::PointerDown(press) | UiEventData::PointerUp(press) = &event.data {
            let beside = press.mods.contains(Modifiers::CONTROL)
                || press.button == MouseEventButton::Auxiliary;
            let behind = beside && !press.mods.contains(Modifiers::SHIFT);
            self.behind.store(behind, Ordering::Relaxed);
        }
        if self.picker.is_active(self.tab) {
            match &event.data {
                UiEventData::PointerMove(ptr) => {
                    let hit = self
                        .script
                        .inner()
                        .hit(ptr.coords.page_x, ptr.coords.page_y)
                        .and_then(|h| nearest_element(&self.script.inner(), h.node_id));
                    if hit != self.highlighted {
                        if let Some(old) = self.highlighted.take() {
                            self.script
                                .inner_mut()
                                .mutate()
                                .clear_attribute(old, pick_attr());
                        }
                        if let Some(node_id) = hit {
                            self.script.inner_mut().mutate().set_attribute(
                                node_id,
                                pick_attr(),
                                "1",
                            );
                            self.highlighted = Some(node_id);
                            let (selector, label) =
                                selector_and_label(&self.script.inner(), node_id);
                            self.send(Order::PickerHover { selector, label });
                        }
                    }
                    return;
                }
                UiEventData::PointerDown(ptr) => {
                    let hit = self
                        .script
                        .inner()
                        .hit(ptr.coords.page_x, ptr.coords.page_y)
                        .and_then(|h| nearest_element(&self.script.inner(), h.node_id))
                        .or(self.highlighted);
                    if let Some(old) = self.highlighted.take() {
                        self.script
                            .inner_mut()
                            .mutate()
                            .clear_attribute(old, pick_attr());
                    }
                    self.picker.stop();
                    if let Some(node_id) = hit
                        && let Some(host) = shields::host_key(&self.url)
                    {
                        let (selector, label) = selector_and_label(&self.script.inner(), node_id);
                        self.send(Order::PickerPicked {
                            host,
                            selector,
                            label,
                        });
                    }
                    return;
                }
                UiEventData::PointerUp(_) => return,
                _ => {}
            }
        } else if let Some(old) = self.highlighted.take() {
            self.script
                .inner_mut()
                .mutate()
                .clear_attribute(old, pick_attr());
        }

        if matches!(
            event.data,
            UiEventData::PointerDown(_) | UiEventData::KeyDown(_)
        ) {
            self.clicked = Some(Instant::now());
        }
        self.script.handle_ui_event(event);
        self.after_scripts();
        let right_click = self.script.inner_mut().right_click.take();
        if let Some((node, x, y)) = right_click {
            let menu = self.menu_for(node, x, y);
            self.send(Order::Menu(Box::new(menu)));
        }
    }

    fn poll(&mut self, context: Option<Context>) -> bool {
        if let Some(context) = &context {
            self.mailbox.wake_with(context.waker());
        }
        let mut changed = false;
        if !self.picker.is_active(self.tab)
            && let Some(old) = self.highlighted.take()
        {
            self.script
                .inner_mut()
                .mutate()
                .clear_attribute(old, pick_attr());
            changed = true;
        }
        for selector in self.picker.take_hides(self.tab) {
            let css = format!("{selector}{{display:none!important}}");
            self.script
                .inner_mut()
                .add_user_agent_stylesheet(UserAgentStylesheet::parse(&css));
            changed = true;
        }
        blitz_dom::node::forget_unused_pixels();
        let ran = deliver(
            &mut self.mailbox,
            &mut self.script,
            &self.deliver_token,
            self.slice.as_ref(),
        ) | self.report_layout()
            | self.script.poll(context);
        if ran || changed {
            self.busy_until = Some(Instant::now());
        }
        if ran {
            self.after_scripts();
        }
        let is_quiet = self
            .busy_until
            .is_some_and(|until| until.elapsed() >= QUIET);
        if is_quiet {
            self.busy_until = None;
            boa_engine::script::forget_compiled();
        } else {
            retire_old_scripts();
        }
        if is_quiet || self.tidied.elapsed() >= LATEST {
            // Without this, garbage left by page load stays until enough new allocations happen.
            self.tidied = Instant::now();
            boa_gc::collect_when_idle(IDLE_GARBAGE);
        }
        ran || changed
    }
}

/// Pages come as HTML. Pictures and plain text get a simple page around them.
fn as_html(reply: &Reply) -> String {
    let kind = reply.kind.as_deref();
    let name = escape(reply.url.path().rsplit('/').next().unwrap_or_default());
    let is_text =
        |kind: &str| kind.starts_with("text/") || kind.contains("json") || kind.contains("xml");
    match kind {
        kind if is_html(kind) => reply.text(),
        Some(kind) if kind.starts_with("image/") => format!(
            "<title>{name}</title><body style='margin:0;background:#261C19;text-align:center'>\
             <img style='max-width:100%' src='{}'>",
            escape(reply.url.as_str())
        ),
        Some(kind) if is_text(kind) => format!(
            "<title>{name}</title><pre style='white-space:pre-wrap'>{}</pre>",
            escape(&reply.text())
        ),
        _ => message("Crust can't show this file yet", &name),
    }
}

fn problem(url: &Url, error: &Failure) -> String {
    let site = url.host_str().unwrap_or(url.as_str());
    message(&format!("Crust can't open {site}"), &error.to_string())
}

fn message(title: &str, detail: &str) -> String {
    let (title, detail) = (escape(title), escape(detail));
    format!(
        "<title>{title}</title><body style='margin:0;padding:18vh 12vw;background:#261C19;\
         color:#FFF6E9;font-family:Segoe UI,sans-serif'><h1 style='font-weight:600'>{title}</h1>\
         <p style='color:#FFE5CB'>{detail}</p>"
    )
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn farble_seed_for(site: &str) -> u32 {
    static SESSION: OnceLock<u32> = OnceLock::new();
    let session = *SESSION.get_or_init(|| {
        let mut bytes = [0u8; 4];
        let _ = getrandom::fill(&mut bytes);
        u32::from_le_bytes(bytes)
    });
    let mut hash = session ^ 0x811c_9dc5;
    for b in site.bytes() {
        hash ^= u32::from(b);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

fn pick_attr() -> QualName {
    QualName::new(
        None,
        Namespace::from(""),
        LocalName::from("data-crust-pick"),
    )
}

fn nearest_element(doc: &BaseDocument, start: NodeId) -> Option<NodeId> {
    let mut cur = Some(start);
    while let Some(id) = cur {
        let node = doc.get_node(id)?;
        if node.element_data().is_some() {
            return Some(id);
        }
        cur = node.parent;
    }
    None
}

struct ElementParts {
    tag: String,
    id: Option<String>,
    classes: Vec<String>,
    nth: Option<usize>,
}

fn element_parts(doc: &BaseDocument, id: NodeId) -> Option<ElementParts> {
    let node = doc.get_node(id)?;
    let el = node.element_data()?;
    let tag = el.name.local.to_ascii_lowercase().to_string();
    let id_attr = el.id.as_ref().map(|a| a.to_string());
    let classes: Vec<String> = el.classes.iter().map(|c| c.to_string()).collect();
    let nth = node.parent.and_then(|pid| {
        let parent = doc.get_node(pid)?;
        let mut count = 0usize;
        for &child_id in &parent.children {
            if let Some(c_el) = doc.get_node(child_id).and_then(|n| n.element_data())
                && c_el.name.local.eq_ignore_ascii_case(&el.name.local)
            {
                count += 1;
                if child_id == id {
                    return Some(count);
                }
            }
        }
        None
    });
    Some(ElementParts {
        tag,
        id: id_attr,
        classes,
        nth,
    })
}

fn selector_and_label(doc: &BaseDocument, id: NodeId) -> (String, String) {
    let Some(ElementParts {
        tag,
        id: id_attr,
        classes,
        nth,
    }) = element_parts(doc, id)
    else {
        return ("div".to_owned(), "<div>".to_owned());
    };
    let parent_sel = doc
        .get_node(id)
        .and_then(|n| n.parent)
        .and_then(|pid| element_parts(doc, pid))
        .map(|p| shields::build_selector(&p.tag, p.id.as_deref(), &p.classes, None, None));
    let selector = shields::build_selector(
        &tag,
        id_attr.as_deref(),
        &classes,
        nth,
        parent_sel.as_deref(),
    );
    let mut label = format!("<{tag}");
    if let Some(i) = &id_attr {
        label.push_str(&format!(" id=\"{i}\""));
    }
    if !classes.is_empty() {
        let joined = classes
            .iter()
            .take(2)
            .cloned()
            .collect::<Vec<_>>()
            .join(" ");
        label.push_str(&format!(" class=\"{joined}\""));
    }
    label.push('>');
    (selector, label)
}

#[cfg(test)]
mod tests {
    use super::*;
    use blitz_vibey_script::ParsedScript;

    #[test]
    fn addresses_cannot_add_markup_to_crusts_own_pages() {
        let page = message("<script>alert(1)</script>", "' onload='x");
        assert!(!page.contains("<script>") && !page.contains("' onload='x"));
        let url = "https://a.test/?'><script>".to_owned();
        let title = "<script>".to_owned();
        let page = message(&title, &url);
        assert!(!page.contains("<script>") && !page.contains("?'>"));
    }

    /// An empty page, set up like those that people open.
    fn empty_page() -> ScriptDocument {
        static TOOLS: std::sync::Once = std::sync::Once::new();
        TOOLS.call_once(crate::tools::give_to_pages);
        let config = DocumentConfig::default();
        let mut script = ScriptDocument::from_markup("<body></body>", config);
        let about = json!({ "saved": {}, "web": true, "deliverToken": "" });
        prepare(&mut script, &about, MOST_LOOPS);
        let errors = script.take_js_errors();
        assert!(errors.is_empty(), "{errors:?}");
        script
    }

    #[test]
    fn calls_can_nest_deeply() {
        let work = || {
            let mut script = empty_page();
            // Each level counts as four calls, because `map` is one too.
            script.eval("const deep = (n) => n && [n].map((n) => deep(n - 1))[0]; deep(2000);");
            script.eval("const f = () => f(); f();");
            let errors = script.take_js_errors();
            assert_eq!(errors.len(), 1, "{errors:?}");
            // It's an error like any other, so pages can go on after it.
            script.eval("try { f(); } catch (error) { throw error instanceof RangeError ? error.message : 'no'; }");
            let errors = script.take_js_errors();
            assert!(
                errors[0]
                    .to_string()
                    .contains("Maximum call stack size exceeded"),
                "{errors:?}"
            );
        };
        let thread = std::thread::Builder::new().stack_size(256 << 20);
        thread.spawn(work).unwrap().join().unwrap();
    }

    /// What a script on an empty page gives for `code`.
    fn answer(code: &str) -> String {
        let mut script = empty_page();
        script.eval(&format!("throw String({code})"));
        let errors = script.take_js_errors();
        assert_eq!(errors.len(), 1, "{errors:?}");
        errors[0].to_string()
    }

    /// Searches that nobody interferes with take short cuts. They have to find the same, and the
    /// same as V8, whose results give the sum below.
    #[test]
    fn regular_expressions_find_the_same_with_and_without_short_cuts() {
        let code = r##"(() => {
            const own = RegExp.prototype.exec;
            const patterns = ['a', 'b*', '(a)|(b)', '(?<first>a)(?<second>x)?', '^.', '$', '\\bw\\w+',
                '[^a-z]+', '(.)\\1', 'é', 'ü|a', '(?:)', 'k', '\\s*,\\s*', '(?<=a)b', '[À-ÿ]', '.'];
            const texts = ['', 'abab', 'banana, bandana , w\u00f6rter words', 'aa\nbb', 'é a ü', 'SKs',
                '\ud83d\ude0a a\ud83d', 'xaxbx', 'word'];
            const kinds = ['', 'g', 'y', 'gy', 'i', 'gi', 'u', 'gu', 'iu', 'giu', 'd', 'gd', 's', 'gm', 'v'];
            const news = ['', '-', '[$&]', '$1$2', "$`|$'", '$<first>', '$$', '\u00e9', '\u4e2d',
                (...all) => JSON.stringify(all)];
            const tell = (found) => found && JSON.stringify([[...found], Object.keys(found), found.index,
                found.input, found.groups, found.indices, found.indices && found.indices.groups]);
            const all = (make) => {
                const told = [];
                for (const pattern of patterns) for (const kind of kinds) for (const text of texts) {
                    const rx = make(pattern, kind);
                    for (let i = 0; i < 3; i += 1) told.push(tell(rx.exec(text)), rx.lastIndex, rx.test(text), rx.lastIndex);
                    told.push(rx.flags, JSON.stringify(text.match(rx)), rx.lastIndex, text.search(rx));
                    told.push(JSON.stringify([text.split(rx), text.split(rx, 2)]));
                    for (const by of news) told.push(text.replace(rx, by), rx.lastIndex);
                    if (kind.includes('g')) told.push([...text.matchAll(rx)].map(tell).join());
                }
                return told;
            };
            const short = all((pattern, kind) => new RegExp(pattern, kind));
            const long = all((pattern, kind) => {
                const rx = new RegExp(pattern, kind);
                rx.exec = function (text) { return own.call(this, text); };
                return rx;
            });
            const wrong = short.findIndex((one, i) => one !== long[i]);
            let sum = 0;
            for (const letter of JSON.stringify(short)) sum = Math.imul(sum, 31) + letter.codePointAt(0) | 0;
            return JSON.stringify([short.length === long.length, sum, wrong, short[wrong], long[wrong]]);
        })()"##;
        let told = answer(code);
        assert!(told.contains("[true,1635977842,-1,null,null]"), "{told}");

        let code = r#"(() => {
            const log = [];
            log.push('2026-12-24'.replace(/(\d+)-(\d+)-(\d+)/, '$3.$2.$1'), 'a-b-c'.replace(/-/g, '+'));
            log.push('aBc'.replace(/b/i, (found, at, text) => found + at + text), 'x'.replace(/y/, 'z'));
            log.push('a1b22'.match(/\d+/g).join(), 'abc'.match(/x/g), /(?<year>\d+)/.exec('in 2026').groups.year);
            log.push(/./gimsuy.flags, /./dv.flags, Object.keys(/a/.exec('a')).join());
            const sticky = /a/y; sticky.test('ba'); log.push(sticky.lastIndex);
            Object.defineProperty(RegExp.prototype, 'global', { get: () => true, configurable: true });
            log.push(/./.flags);
            const frozen = Object.freeze(/a/g);
            try { frozen.test('a'); log.push('fine'); } catch (error) { log.push(error.name); }
            class Few extends Array {}
            log.push(Few.from([1, 2]).map((x) => x) instanceof Few, [1, 2].map((x) => x) instanceof Few);
            Object.defineProperty(Array, Symbol.species, { get: () => Few, configurable: true });
            log.push([1, 2].filter((x) => x) instanceof Few);
            return log.join('|');
        })()"#;
        let expected = r#"24.12.2026|a+b+c|aB1aBcc|x|1,22||2026|gimsuy|dv|0,index,input,groups|0|g|TypeError|true|false|true"#;
        let told = answer(code);
        assert!(told.contains(expected), "{told}");
    }

    #[test]
    fn elements_only_have_the_members_of_their_kind() {
        for code in [
            "document.createElement('script') instanceof HTMLScriptElement",
            "document.createElement('x-y').constructor === HTMLElement",
            "'async' in document.createElement('script')",
            "!('async' in document.createElement('p'))",
            "Object.hasOwn(EventTarget.prototype, 'addEventListener')",
            "!Object.hasOwn(Node.prototype, 'addEventListener')",
            "document.createTextNode('') instanceof CharacterData",
            "document.createDocumentFragment() instanceof DocumentFragment",
            "document.body.hasAttributes() === false",
            "(document.body.id = 'b', document.body.attributes.getNamedItem('id').value) === 'b'",
            "Object.prototype.toString.call(document.createRange()) === '[object Range]'",
            "Object.prototype.toString.call([]) + navigator === '[object Array][object Navigator]'",
            "'onerror' in document.body && 'onbeforeunload' in window && !('onbeforeunload' in document)",
            "(document.body.ariaLabel = 'x', document.body.getAttribute('aria-label')) === 'x' && document.body.ariaBusy === null",
        ] {
            let answer = answer(code);
            assert!(answer.contains("true"), "{code}: {answer}");
        }
    }

    /// A page of 800 by 600 that has been laid out, and then ran `code`.
    fn page_with(markup: &str, code: &str) -> ScriptDocument {
        page_at(None, markup, code)
    }

    fn page_at(base_url: Option<String>, markup: &str, code: &str) -> ScriptDocument {
        static TOOLS: std::sync::Once = std::sync::Once::new();
        TOOLS.call_once(crate::tools::give_to_pages);
        let light = blitz_traits::shell::ColorScheme::Light;
        let config = DocumentConfig {
            base_url,
            viewport: Some(Viewport::new(800, 600, 1.0, light)),
            ..DocumentConfig::default()
        };
        let mut script = ScriptDocument::from_markup(markup, config);
        let about = json!({ "saved": {}, "web": true, "deliverToken": "x" });
        prepare(&mut script, &about, MOST_LOOPS);
        script.eval(code);
        script.inner_mut().resolve_at_frame_time();
        script
    }

    #[test]
    fn scripts_in_a_page_can_be_read_ahead() {
        use blitz_vibey_script::{FetchError, ParsedScript, ScriptFetcher};
        /// Has the second script ready, and says so by changing it a bit.
        struct Ready(RefCell<HashMap<Url, ParsedScript>>);
        impl ScriptFetcher for Ready {
            fn fetch(&self, url: &Url) -> Result<String, FetchError> {
                Err(FetchError::Forbidden(url.clone()))
            }
            fn parsed(&self, url: &Url) -> Option<ParsedScript> {
                self.0.borrow_mut().remove(url)
            }
        }
        let markup = "<script>var log = 'a'; let own = 1;</script>\
                      <script type=module>log += 'm';</script>\
                      <script>log += 'b' + own;</script><script>log += 'c';</script>";
        let mut script = ScriptDocument::from_markup(markup, DocumentConfig::default());
        let (external, texts) = script.begin_scripts_with_preloads(0);
        assert!(external.is_empty());
        assert_eq!(texts.len(), 3);
        let parsed = ParsedScript::parse("log += 'B' + own;").unwrap();
        let ready = HashMap::from([(texts[1].0.clone(), parsed)]);
        let mut script = script.with_fetcher(Ready(RefCell::new(ready)));
        script.begin_scripts();
        // It waits for the second script, like for one that is on its way.
        let is_there = |url: &Url| *url != texts[1].0;
        while script.run_next_script(is_there) == ScriptStep::Ran {}
        assert!(asked(&mut script, "log").contains("Uncaught JS error in <eval>: \"a\""));
        while script.run_next_script(|_| true) == ScriptStep::Ran {}
        assert!(asked(&mut script, "log").contains("\"aB1cm\""));
    }

    #[test]
    fn long_patterns_find_the_same_however_often_they_are_used() {
        let mut script = empty_page();
        script.eval(
            "const words = Array.from({ length: 300 }, (_, i) => 'w' + i * 7);\
             const make = () => new RegExp('&(?:(' + words.join('|') + ')|(#)([0-9]+)|);', 'gi');\
             const all = (rx, text) => [...text.matchAll(rx)].map((m) => [...m, m.index].join()).join('/');\
             const text = 'x &w7; &#12; &W2093; &w8; &;';\
             const one = make(), first = all(one, text);\
             const said = [first, all(one, text) === first, all(make(), text + ' '.repeat(3000)) === first];\
             try { new RegExp('('.repeat(300)); } catch (error) { said.push(error.name); }",
        );
        assert!(script.take_js_errors().is_empty());
        let said = asked(&mut script, "said.join(' ')");
        let wanted = "&w7;,w7,,,2/&#12;,,#,12,7/&W2093;,W2093,,,13/&;,,,,26 true true SyntaxError";
        assert!(said.contains(wanted), "{said}");
    }

    #[test]
    fn loop_conditions_keep_operands_and_skip_side_effects() {
        let result = answer(
            r#"(() => {
                const list = [0, -0, NaN, null, undefined, false, '', 0n, 1, -256, 0.5,
                    Infinity, true, 'yes', 1n, {}, Symbol(), document.all];
                const flags = new Uint8Array([0, 255, 1, 0]);
                let and = 0, or = 0, missing = 0, wrong = 0;
                for (let i = 0; i < 18000; i++) {
                    const value = list[i % 18];
                    const a = value && ++and;
                    const b = value || ++or;
                    if (!Object.is(i % 18 >= 8 && i % 18 < 17 ? b : a, value)) wrong++;
                    if (!flags[i % 4]) missing++;
                }
                return [and, or, missing, wrong].join();
            })()"#,
        );
        assert!(result.contains("9000,9000,9000,0"), "{result}");
    }

    #[test]
    fn loops_go_on_while_their_machine_code_is_written() {
        let mut script = empty_page();
        // What the loops work with changes while the code for them is on its way, and after.
        script.eval(
            "const sum = (list, from) => { let x = from; for (let i = 0; i < list.length; i++) x += list[i]; return x };\
             const whole = Array.from({ length: 5000 }, (_, i) => i), halves = whole.map((i) => i / 2);\
             const texts = ['a', 'b', 'c'], said = new Set();\
             const round = () => {\
                 const big = whole.map((i) => 2 ** 31 - i);\
                 let nested = 0, thrown = 0;\
                 for (let i = 0; i < 60; i++) for (let j = 0; j < 60; j++) nested += (i ^ j) % 7;\
                 for (let i = 0; i < 900; i++) { try { if (i % 3 == 0) throw i; } catch (n) { thrown += n; } }\
                 return [sum(whole, 0), sum(halves, 0), sum(texts, ''), sum(big, 0), sum([], 5), nested, thrown].join();\
             };\
             const end = performance.now() + 300;\
             for (let i = 0; i < 40 || performance.now() < end; i++) said.add(round());",
        );
        assert!(script.take_js_errors().is_empty());
        let nested: u32 = (0..60)
            .flat_map(|i| (0..60).map(move |j| (i ^ j) % 7))
            .sum();
        let wanted = format!(
            "1 12497500,6248750,abc,{},5,{nested},134550",
            (1_u64 << 31) * 5000 - 12_497_500
        );
        let told = asked(&mut script, "said.size + ' ' + [...said][0]");
        assert!(told.contains(&wanted), "{told}, not {wanted}");
    }

    fn asked(script: &mut ScriptDocument, code: &str) -> String {
        script.take_js_errors();
        script.eval(&format!("throw String({code})"));
        let said = script.take_js_errors().remove(0).to_string();
        said.lines().next().unwrap_or_default().to_owned()
    }

    #[test]
    fn scripts_put_into_the_page_run_without_wrappers() {
        let markup =
            "<div id='b'></div><template id='t'><script>log.push('template')</script></template>";
        let code = r#"
            var log = [];
            const b = document.getElementById('b');
            const script = (text) => Object.assign(document.createElement('script'), { textContent: "log.push('" + text + "')" });
            // Made in the same call that puts it in, so the method is looked up before the script exists.
            b.appendChild(script('appendChild'));
            b.insertBefore(script('insertBefore'), null);
            b.append(script('append'));
            b.prepend(script('prepend'));
            const holder = document.createElement('div');
            b.appendChild(holder);
            const old = document.createElement('i');
            holder.appendChild(old);
            holder.replaceChild(script('replaceChild'), old);
            const ref = document.createElement('u');
            b.appendChild(ref);
            ref.before(script('before'));
            ref.after(script('after'));
            holder.replaceChildren(script('replaceChildren'));
            ref.replaceWith(script('replaceWith'));
            const nested = document.createElement('div');
            nested.appendChild(script('nested'));
            b.appendChild(nested);
            const fragment = document.createDocumentFragment();
            fragment.appendChild(script('fragment'));
            b.appendChild(fragment);
            b.appendChild(document.getElementById('t').content.cloneNode(true));
            const fromHTML = document.createElement('div');
            fromHTML.innerHTML = "<script>log.push('innerHTML')</" + "script>";
            b.appendChild(fromHTML.firstChild);
            b.appendChild(document.createRange().createContextualFragment("<script>log.push('range')</" + "script>"));
            b.insertAdjacentHTML('beforeend', "<script>log.push('adjacent')</" + "script>");
            const ns = document.createElementNS('http://www.w3.org/1999/xhtml', 'script');
            ns.textContent = "log.push('ns')";
            b.appendChild(ns);
            // Put in somewhere that isn't in the page, a script waits until its parent is.
            const loose = document.createElement('div');
            loose.appendChild(script('loose'));
            b.appendChild(script('again'));"#;
        let mut page = page_with(markup, code);
        let log = asked(&mut page, "log.join(' ')");
        assert!(
            log.contains(
                "appendChild insertBefore append prepend replaceChild before after replaceChildren replaceWith nested fragment template innerHTML range adjacent ns again"
            ),
            "{log}"
        );
        // The ways of putting nodes in are the engine's own, without a wrapper around them.
        let native = asked(
            &mut page,
            "['appendChild', 'insertBefore', 'append'].every((name) => Object.getPrototypeOf(document)[name].toString().includes('[native code]'))",
        );
        assert!(native.contains("true"), "{native}");
    }

    #[test]
    fn scripts_put_in_run_once_and_only_once_in_the_page() {
        let markup = "<div id='b'></div><div id='host'></div>";
        let code = r#"
            var log = [];
            const b = document.getElementById('b');
            const script = (text, type) => {
                const s = Object.assign(document.createElement('script'), { textContent: "log.push('" + text + "')" });
                if (type) s.type = type;
                return s;
            };
            // Put in somewhere that isn't in the page, a script waits until its parent is.
            const loose = document.createElement('div');
            const waiting = script('loose');
            loose.appendChild(waiting);
            const waitedBefore = log.length;
            b.appendChild(loose);
            // A script that already ran doesn't run again when it moves.
            b.appendChild(waiting);
            loose.appendChild(waiting);
            b.appendChild(loose);
            // Types that aren't JavaScript don't run.
            b.appendChild(script('json', 'application/json'));
            b.appendChild(script('plain', 'text/javascript'));
            // A fragment with several nodes, put in by each way that takes several.
            const many = (...texts) => { const f = document.createDocumentFragment(); for (const t of texts) f.appendChild(script(t)); return f; };
            b.append(many('appendFragment1'), 'text', many('appendFragment2'));
            b.prepend(many('prependFragment'));
            b.replaceChildren(...b.childNodes, many('replaceChildrenFragment'));
            const ref = document.createElement('u');
            b.appendChild(ref);
            ref.after(many('afterFragment'));
            ref.before(many('beforeFragment'));
            ref.replaceWith(many('replaceWithFragment'));
            b.insertBefore(many('insertBeforeFragment'), b.firstChild);
            // Into a shadow tree that is in the page.
            const root = document.getElementById('host').attachShadow({ mode: 'open' });
            root.appendChild(script('shadow'));
            // Into a shadow tree that isn't in the page, then the host is.
            const strayHost = document.createElement('div');
            const strayRoot = strayHost.attachShadow({ mode: 'open' });
            strayRoot.appendChild(script('strayShadow'));
            const strayBefore = log.includes('strayShadow');
            b.appendChild(strayHost);
            window.result = JSON.stringify({ waitedBefore, strayBefore, log });"#;
        let mut page = page_with(markup, code);
        let result = asked(&mut page, "window.result");
        let result = result.replace("\\\"", "\"");
        assert!(result.contains("\"waitedBefore\":0"), "{result}");
        assert!(result.contains("\"strayBefore\":false"), "{result}");
        for name in [
            "loose",
            "plain",
            "appendFragment1",
            "appendFragment2",
            "prependFragment",
            "replaceChildrenFragment",
            "afterFragment",
            "beforeFragment",
            "replaceWithFragment",
            "insertBeforeFragment",
            "shadow",
        ] {
            assert_eq!(
                result.matches(&format!("\"{name}\"")).count(),
                1,
                "{name}: {result}"
            );
        }
        assert!(!result.contains("\"json\""), "{result}");
    }

    fn click(script: &mut ScriptDocument, x: f32, y: f32) {
        use blitz_traits::events::{BlitzPointerEvent, BlitzPointerId, PointerCoords};
        let pointer = BlitzPointerEvent {
            id: BlitzPointerId::MOUSE,
            is_primary: true,
            coords: PointerCoords {
                page_x: x,
                page_y: y,
                screen_x: x,
                screen_y: y,
                client_x: x,
                client_y: y,
            },
            mods: Default::default(),
            button: Default::default(),
            buttons: Default::default(),
            details: Default::default(),
            element: Default::default(),
            active_pointers: Default::default(),
        };
        for data in [
            UiEventData::PointerMove(pointer.clone()),
            UiEventData::PointerDown(pointer.clone()),
            UiEventData::PointerUp(pointer),
        ] {
            script.handle_ui_event(UiEvent::new(data, Default::default()));
        }
        script.inner_mut().resolve_at_frame_time();
    }

    #[test]
    fn calls_that_never_end_do_no_harm() {
        let work = || {
            let mut script = page_with("<body>", "");
            // Many times more than what fits on the stack, if anything stayed behind.
            script.eval("
                const wide = () => { throw 1 };
                const long = Array(1000).fill(1);
                for (let i = 0; i < 3000; i++) {
                    try { [1].map(() => wide(...long)) } catch {}
                    try { new Promise(...long) } catch {}
                }
                var said = [];
                document.addEventListener('again', () => document.dispatchEvent(new Event('again')));
                for (let i = 0; i < 3; i++) document.dispatchEvent(new Event('again'));
                const loop = () => loop();
                for (let i = 0; i < 3; i++) try { loop() } catch (error) { said.push(error.name) }");
            asked(&mut script, "said")
        };
        let thread = std::thread::Builder::new().stack_size(64 << 20);
        let said = thread.spawn(work).unwrap().join().unwrap();
        assert!(said.contains("RangeError,RangeError,RangeError"), "{said}");
    }

    #[test]
    fn links_can_save_what_the_page_made() {
        let markup = "<body style='margin:0'>
            <a id='l' style='display:block;height:100px' download='a b.txt'>l</a>";
        let code = "
            const url = URL.createObjectURL(new Blob(['hello'], { type: 'text/plain' }));
            const l = document.getElementById('l');
            l.href = url;
            l.addEventListener('click', () => URL.revokeObjectURL(url));";
        let mut script = page_with(markup, code);
        click(&mut script, 50.0, 50.0);
        let files = std::mem::take(&mut script.inner_mut().wanted_files);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].1, "a b.txt");
        let address = files[0].0.as_str();
        // `new URL` doesn't take the address of this empty page as a base.
        script.take_js_errors();
        script.eval(&format!(
            "__crust_deliver('x', {{ keep: '{address}', name: 'a b.txt' }})"
        ));
        let errors = script.take_js_errors();
        assert!(errors.is_empty(), "{errors:?}");
        let wishes: Vec<String> = script.take_messages();
        assert!(
            wishes.iter().any(|wish| wish.contains("aGVsbG8=")),
            "{wishes:?}"
        );
    }

    #[test]
    fn functions_from_wasm_are_called_after_their_number() {
        // Takes a function, has one of its own, and exports that one, which is number 1, as `f`.
        let code = "(() => {
            const bytes = '0061736d01000000010401600000020701016101620000\
                           0302010007050101660001 0a040102000b'.replace(' ', '');
            const module = new WebAssembly.Module(Uint8Array.fromHex?.(bytes)
                ?? Uint8Array.from(bytes.match(/../g), (byte) => parseInt(byte, 16)));
            return new WebAssembly.Instance(module, { a: { b() {} } }).exports.f.name;
        })()";
        let said = answer(code);
        assert!(said.contains("\"1\""), "{said}");
    }

    #[test]
    fn numbers_become_text() {
        let numbers = "[0, -0, 7, -7, 2147483647, -2147483648, 2147483648, 4294967295, 4294967296,
            9007199254740991, -9007199254740991, 1e21, 0.1, -1.5, 123456.789, NaN, -Infinity]";
        let said = answer(&format!(
            "{numbers}.map((n) => [n.toString(), `${{n}}`, n + '', n.toString(36)].join('/')).join(' ')"
        ));
        let wanted = "0/0/0/0 0/0/0/0 7/7/7/7 -7/-7/-7/-7 \
             2147483647/2147483647/2147483647/zik0zj \
             -2147483648/-2147483648/-2147483648/-zik0zk \
             2147483648/2147483648/2147483648/zik0zk \
             4294967295/4294967295/4294967295/1z141z3 \
             4294967296/4294967296/4294967296/1z141z4 \
             9007199254740991/9007199254740991/9007199254740991/2gosa7pa2gv \
             -9007199254740991/-9007199254740991/-9007199254740991/-2gosa7pa2gv ";
        assert!(said.contains(wanted), "{said}");
        for wanted in [
            "1e+21/1e+21/1e+21/",
            "0.1/0.1/0.1/",
            "-1.5/-1.5/-1.5/-1.i",
            "NaN/NaN/NaN/NaN",
        ] {
            assert!(said.contains(wanted), "{said}");
        }
    }

    #[test]
    fn sums_stay_right_once_they_are_compiled() {
        let code = "(() => {
            const values = ['a', 1, -5, 0.5, null, undefined, true, 'é', '😀', { valueOf: () => 7 }, [2]];
            const sum = (a, b) => a + b;
            const plain = (a, b) => (0, eval)('(a, b) => a + b')(a, b);
            let long = '', wrong = 0;
            for (let i = 0; i < 60000; i++) {
                const a = values[i % 11], b = values[(i * 7 + (i / 11 | 0)) % 11];
                const both = sum(a, b);
                if (i % 200 === 0 && !Object.is(both, plain(a, b))) wrong++;
                const before = long;
                long += i.toString(36) + i + i.toString();
                if (i % 5000 === 0 && !long.startsWith(before)) wrong++;
            }
            let same = 0;
            for (let i = 0, at = 0; i < 60000; i++) {
                const part = `${i.toString(36)}${i}${i}`;
                same += long.startsWith(part, at);
                at += part.length;
            }
            return [wrong, same].join();
        })()";
        let said = answer(code);
        assert!(said.contains("\"0,60000\""), "{said}");
    }

    /// What is filled with pure red: where, and how strong it is after all layers around it.
    fn reds(script: &mut ScriptDocument) -> Vec<(kurbo::Rect, f32)> {
        use anyrender::{Paint, recording::RenderCommand};
        use kurbo::Shape;

        let layers = blitz_paint::paint_layers(&mut script.inner_mut(), 800, 600, 0.0);
        let mut around = vec![(kurbo::Rect::new(0.0, 0.0, 800.0, 600.0), 1.0)];
        let mut found = Vec::new();
        for command in layers.parts.iter().flat_map(|(scene, _)| &scene.commands) {
            let (area, alpha) = around[around.len() - 1];
            let within = |transform: &kurbo::Affine, shape: &kurbo::BezPath| {
                area.intersect(transform.transform_rect_bbox(shape.bounding_box()))
            };
            match command {
                RenderCommand::PushLayer(layer) => {
                    around.push((within(&layer.transform, &layer.clip), alpha * layer.alpha));
                }
                RenderCommand::PushClipLayer(layer) => {
                    around.push((within(&layer.transform, &layer.clip), alpha));
                }
                RenderCommand::PopLayer => drop(around.pop()),
                RenderCommand::Fill(fill)
                    if matches!(&fill.brush, Paint::Solid(color)
                        if color.components == [1.0, 0.0, 0.0, 1.0]) =>
                {
                    let place = within(&fill.transform, &fill.shape);
                    if !place.is_zero_area() {
                        found.push((place, alpha));
                    }
                }
                _ => {}
            }
        }
        found
    }

    #[test]
    fn contents_are_painted_with_what_they_belong_to() {
        let mut wrong = Vec::new();
        // Each markup, what is seen of the red boxes in it, and what is hit in the middle of each.
        for (markup, expected) in [
            // Positioned against the page, but still in the transparent parent
            ("<div style='opacity: 0'><div class=r></div></div>", ""),
            (
                "<div style='opacity: .5'><div class=r></div></div>",
                "100 100 150 150 0.5",
            ),
            (
                "<div style='opacity: .5'><p style='margin: 0'><i><b class=r></b></i></div>",
                "100 100 150 150 0.5",
            ),
            (
                "<div style='opacity: .5; margin-left: 30px; overflow: hidden; height: 9px'>\
              <div class=r></div></div>",
                "100 100 150 150 0.5",
            ),
            (
                "<div style='opacity: 0'><div style='overflow: hidden'><div class=r></div></div></div>",
                "",
            ),
            (
                "<div style='overflow: hidden'><div style='opacity: 0'><div class=r></div></div></div>",
                "",
            ),
            // In the viewport
            (
                "<div style='position: relative; z-index: 1; top: 40px; width: 10px'>\
              <div class=r style='position: fixed'></div></div>",
                "100 100 150 150 1",
            ),
            (
                "<div style='overflow: hidden; position: relative; height: 20px'>\
              <div style='position: relative; z-index: 1'>\
              <div class=r style='position: fixed'></div></div></div>",
                "100 100 150 150 1",
            ),
            // What hangs out of a transparent box isn't cut off
            (
                "<div style='opacity: .5; position: relative; width: 9px; height: 9px'>\
              <div class=r></div></div>",
                "100 100 150 150 0.5",
            ),
            (
                "<div style='backdrop-filter: blur(4px); position: relative; height: 9px'>\
              <div class=r></div></div>",
                "100 100 150 150 1",
            ),
            // Hidden, and visible again
            (
                "<div style='visibility: hidden'><div class=r></div></div>",
                "",
            ),
            (
                "<div class=r style='visibility: hidden'><div class=r style='left: 9px'></div></div>",
                "",
            ),
            (
                "<div class=r style='visibility: hidden'>\
              <div class=r style='visibility: visible'></div></div>",
                "200 200 250 250 1",
            ),
            (
                "<p style='margin: 0; font: 20px/20px serif'>a <span style='background: red; \
              visibility: hidden'>word</span>",
                "",
            ),
        ] {
            let page = format!(
                "<!doctype html><style>body {{ margin: 0; height: 2000px; position: relative }}
                .r {{ position: absolute; left: 100px; top: 100px; width: 50px; height: 50px;
                      background: red; display: block }}</style><body>{markup}"
            );
            let mut script = page_with(&page, "");
            let seen = reds(&mut script);
            let list = |(place, alpha): &(kurbo::Rect, f32)| {
                let kurbo::Rect { x0, y0, x1, y1 } = place;
                format!("{x0} {y0} {x1} {y1} {alpha}")
            };
            let said = seen.iter().map(list).collect::<Vec<_>>().join(", ");
            if said != expected {
                wrong.push(format!("{said:?} and not {expected:?}: {markup}"));
            }
            for (place, _) in seen {
                let kurbo::Point { x, y } = place.center();
                let hit = format!("String(document.elementFromPoint({x}, {y}).className)");
                if !asked(&mut script, &hit).contains("\"r\"") {
                    wrong.push(format!("not hit at {x} {y}: {markup}"));
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    #[test]
    fn unseen_animations_are_noticed() {
        let unseen = |inside: &str| {
            let markup = format!(
                "<!doctype html><style>
                @keyframes turn {{ to {{ transform: rotate(360deg) }} }}
                @keyframes blink {{ 0%, 90% {{ opacity: 0 }} 91%, to {{ opacity: 1 }} }}
                @keyframes come {{ from {{ transform: translateX(-2000px) }} to {{ transform: none }} }}
                body {{ margin: 0; height: 3000px; position: relative }}
                .m {{ position: absolute; left: 100px; top: 100px; width: 50px; height: 50px;
                      background: red; animation: turn 1s linear infinite }}
                .on {{ position: absolute; left: 0; top: 0; width: 400px; height: 400px }}
                </style><body>{inside}"
            );
            let mut script = page_with(&markup, "");
            for _ in 0..3 {
                std::thread::sleep(Duration::from_millis(5));
                script.poll(None);
                script.inner_mut().resolve_at_frame_time();
            }
            let mut document = script.inner_mut();
            assert!(document.is_animating(), "{inside}");
            blitz_paint::paint_layers(&mut document, 800, 600, 600.0).moves_unseen
        };
        let mut wrong = Vec::new();
        for (expected, inside) in [
            (false, "<div class=m></div>"),
            (false, "<span class=m style='position: static'>text</span>"),
            // Out of view, also in the part that is painted for scrolling, or cut off
            (true, "<div class=m style='top: 900px'></div>"),
            (true, "<div class=m style='left: -300px'></div>"),
            (
                true,
                "<div class=on style='overflow: hidden; height: 60px'><div class=m></div></div>",
            ),
            (
                false,
                "<div class=on style='overflow: hidden; height: 101px'><div class=m></div></div>",
            ),
            // Hidden with what is around it
            (
                true,
                "<div style='visibility: hidden'><div class=m></div></div>",
            ),
            (true, "<div style='opacity: 0'><div class=m></div></div>"),
            (
                false,
                "<div style='visibility: hidden'><div class=m style='visibility: visible'></div></div>",
            ),
            (
                false,
                "<div style='visibility: hidden'><div class=m><p style='visibility: visible'>x</div></div>",
            ),
            (
                true,
                "<div style='visibility: hidden'><svg width=50 height=50><path class=m d='M0 0h9v9z'/></svg></div>",
            ),
            (
                false,
                "<svg width=50 height=50><path class=m d='M0 0h9v9z'/></svg>",
            ),
            // About to appear
            (false, "<div class=m style='animation-name: blink'></div>"),
            (false, "<div class=m style='animation-name: come'></div>"),
            (false, "<div class=m style='visibility: hidden'></div>"),
            // Covered
            (
                true,
                "<div class=m></div><div class=on style='background: #fff'></div>",
            ),
            (
                true,
                "<div class=m></div><div class=on style='background: #fff; border-radius: 20px'></div>",
            ),
            (
                true,
                "<div class=on style='overflow: hidden; border-radius: 9px'><div class=m></div><div class=on style='background: #fff'></div></div>",
            ),
            (
                false,
                "<div class=on style='background: #fff'></div><div class=m></div>",
            ),
            (
                false,
                "<div class=m></div><div class=on style='background: #fff; pointer-events: none; opacity: .9'></div>",
            ),
            (
                false,
                "<div class=m></div><div class=on style='background: #fffe'></div>",
            ),
            (
                false,
                "<div class=m></div><div class=on style='background: #fff; width: 120px'></div>",
            ),
            (
                false,
                "<div class=m></div><div class=on style='background: #fff; width: 152px; height: 152px; border-radius: 76px'></div>",
            ),
            (
                false,
                "<div class=m></div><div class=on style='background: #fff; clip-path: polygon(0 0, 100% 0, 100% 100%, 30% 28%, 0 100%)'></div>",
            ),
            (
                false,
                "<div class=m></div><div style='width: 120px; height: 400px; overflow: hidden; position: relative'><div class=on style='background: #fff'></div></div>",
            ),
            (
                false,
                "<div class=m></div><div class=on style='background: #fff'></div><div class=m style='top: 300px'></div>",
            ),
            // Something else goes on that scripts may wait for
            (
                false,
                "<div class=m style='top: 900px'></div><div class=m style='top: 900px; animation-iteration-count: 9'></div>",
            ),
            (
                false,
                "<div class=m style='top: 900px; animation-delay: 5s'></div>",
            ),
        ] {
            if unseen(inside) != expected {
                wrong.push(format!("not {expected}: {inside}"));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    #[test]
    fn remembered_properties_follow_every_change() {
        // Two families of objects go through the same changes. The code that reads one of them
        // remembers where it found something. The code for the other one is new each time.
        let code = r#"(() => {
            let seed = 7;
            const random = (most) => (seed = (seed * 48271) % 2147483647) % most;
            const family = () => {
                const levels = [Object.prototype];
                for (let i = 0; i < 5; i++) {
                    class Level {}
                    const made = i % 2 ? Level.prototype : {};
                    Object.setPrototypeOf(made, levels.at(-1));
                    levels.push(made);
                }
                // Objects with this many properties change in place.
                for (const level of [levels[1], levels[3]]) for (let i = 0; i < 1100; i++) level['many' + i] = i;
                const top = levels[1], said = [];
                Object.assign(top, { a: 1, x: 'x', f() { return 'f' + this.name; } });
                Object.defineProperty(top, 'y', { configurable: true, get() { return 'y' + this.name; }, set(v) { said.push(this.name + v); } });
                const children = [0, 1, 2].map((name) => Object.assign(Object.create(levels.at(-1)), { name }));
                return { levels: levels.slice(1), children, said };
            };
            const read = (o) => [o.x, o.y, typeof o.f === 'function' ? o.f() : o.f].join();
            const write = (o, v) => { o.y = v; };
            const fresh = (code) => (0, eval)(code + '//' + seed);
            const change = ({ levels, children }, kind, at, name, n) => {
                const level = at < 5 ? levels[at] : children[at - 5];
                const set = (about) => Object.defineProperty(level, name, { configurable: true, ...about });
                if (kind < 2) set({ value: n, writable: n % 3 > 0 });
                else if (kind < 4) delete level[name];
                else if (kind === 4) set({ get() { return n + '!' + this.name; } });
                else if (kind === 5) set({ get() { return n; }, set(v) { this['z' + n % 4] = v; } });
                else if (kind === 6) set({ value() { return n + 'f' + this.name; }, writable: true });
                else if (kind === 7) level['other' + n % 9] = n;
                else if (kind === 8) delete level['other' + n % 9];
                else if (kind === 9 && at > 0) Object.setPrototypeOf(level, at < 5 ? levels[n % at] : levels[n % 5]);
                else if (kind === 10 && at > 0) Object.setPrototypeOf(level, levels[Math.min(at, 5) - 1]);
            };
            const one = family(), two = family();
            for (let i = 0; i < 3000; i++) for (const child of one.children) read(child);
            for (let i = 0; i < 4000; i++) {
                const about = [random(11), random(8), ['a', 'x', 'y', 'f'][random(4)], random(1000)];
                change(one, ...about);
                change(two, ...about);
                for (let k = 0; k < 3; k++) {
                    const now = fresh('(o) => [o.x, o.y, typeof o.f === "function" ? o.f() : o.f].join()');
                    const put = fresh('(o, v) => { o.y = v; }');
                    for (let c = 0; c < 3; c++) {
                        write(one.children[c], i); put(two.children[c], i);
                        const [a, b] = [read(one.children[c]), now(two.children[c])];
                        if (a !== b) return `step ${i} ${about} child ${c}: ${a} instead of ${b}`;
                    }
                }
                const [a, b] = [one, two].map(({ said, children }) => JSON.stringify([said.splice(0), children.map((o) => Object.entries(o))]));
                if (a !== b) return `step ${i} ${about} wrote ${a} instead of ${b}`;
            }
            return 'all the same';
        })()"#;
        let said = answer(code);
        assert!(said.contains("\"all the same\""), "{said}");
    }

    #[test]
    fn promises_go_on_after_each_listener() {
        let markup = "<body style='margin:0'><div id=box style='height:100px'></div>";
        let code = "globalThis.log = [];
            const box = document.getElementById('box');
            const note = (name) => () => {
                log.push(name);
                Promise.resolve().then(() => log.push(name + ' later'));
            };
            box.addEventListener('click', note('one'));
            box.addEventListener('click', note('two'));
            box.onclick = note('three');
            document.body.addEventListener('click', note('four'));";
        let mut script = page_with(markup, code);
        click(&mut script, 50.0, 50.0);
        let said = asked(&mut script, "log.splice(0).join()");
        let wanted = "one,one later,two,two later,three,three later,four,four later";
        assert!(said.contains(wanted), "{said}");

        // The script that sends an event goes on before any promise does.
        let said = asked(&mut script, "(box.click(), log.splice(0).join())");
        assert!(said.contains("\"one,two,three,four\""), "{said}");
    }

    #[test]
    fn clicks_go_in_and_then_out() {
        let markup = "<body style='margin:0'>
            <button id='b' style='display:block;width:200px;height:200px'>b</button>
            <a id='l' style='display:block;height:100px' href='#gone' onclick='return false'>l</a>";
        let code = "
            var log = [];
            const [b, body] = [document.getElementById('b'), document.body];
            const note = (name, on, capture) => on.addEventListener('click', (event) =>
                log.push(name + (capture ? '>' : '<') + event.eventPhase), capture);
            for (const capture of [false, true]) {
                for (const [name, on] of Object.entries({ w: window, d: document, p: body, b })) note(name, on, capture);
            }
            document.onclick = () => log.push('on');
            const once = () => log.push('once');
            const again = () => b.addEventListener('click', once, { once: true });
            again();
            document.addEventListener('focus', (event) => log.push('focus ' + event.target.id), true);";
        let mut script = page_with(markup, code);
        let mut clicked = |y, before: &str| {
            script.eval(before);
            click(&mut script, 50.0, y);
            asked(&mut script, "log.splice(0).join(' ') + location.hash + '.'")
        };
        let said = clicked(50.0, "");
        assert!(
            said.contains("focus b w>1 d>1 p>1 b>2 b<2 once p<3 d<3 on w<3."),
            "{said}"
        );
        let said = clicked(50.0, "");
        assert!(
            said.contains("w>1 d>1 p>1 b>2 b<2 p<3 d<3 on w<3."),
            "{said}"
        );
        let said = clicked(50.0, "again()");
        assert!(said.contains("b<2 once p<3"), "{said}");
        let said = clicked(250.0, "");
        assert!(said.contains("d<3 on w<3."), "{said}");
    }

    #[test]
    fn empty_fields_say_so() {
        let markup = "<style>i { display: none } input:placeholder-shown + i { display: block }
            ::placeholder { color: #00f }</style><input id='f' placeholder='Search'><i id='i'>empty</i>";
        let mut script = page_with(
            markup,
            "var [f, i] = [document.getElementById('f'), document.getElementById('i')];",
        );
        let mut shown = |code: &str| {
            script.eval(code);
            script.inner_mut().resolve_at_frame_time();
            let said = asked(&mut script, "getComputedStyle(i).display");
            let doc = script.inner();
            let id = doc.query_selector("input").unwrap().unwrap();
            let field = doc.get_node(id).unwrap().element_data().unwrap();
            let field = field.text_input_data().unwrap();
            (
                said,
                field.shown_placeholder().map(|it| it.color.components.2),
            )
        };
        let (said, blue) = shown("");
        assert!(
            said.contains("block") && blue == Some(1.0),
            "{said} {blue:?}"
        );
        let (said, blue) = shown("f.value = 'x'");
        assert!(said.contains("none") && blue.is_none(), "{said}");
        let (said, blue) = shown("f.value = ''");
        assert!(said.contains("block") && blue.is_some(), "{said}");
        let (said, blue) = shown("f.placeholder = ''");
        assert!(said.contains("none") && blue.is_none(), "{said}");
    }

    #[test]
    fn hidden_pages_know_it() {
        let code = "document.said = []; document.addEventListener('visibilitychange', () => \
                    document.said.push(document.visibilityState, document.hidden))";
        let mut script = page_with("", code);
        for shown in [false, true] {
            script.eval(&format!("__crust_deliver('x', {{ shown: {shown} }})"));
        }
        let said = asked(&mut script, "document.said.join()");
        assert!(said.contains("hidden,true,visible,false"), "{said}");
    }

    #[test]
    fn hidden_pages_have_no_frames_and_slow_timers() {
        let code = "document.ran = []; const ran = (what) => () => document.ran.push(what); \
                    requestAnimationFrame(ran('frame')); setTimeout(ran('soon')); \
                    setTimeout(ran('later'), 5)";
        let mut script = page_with("", code);
        let wait = |script: &mut ScriptDocument| {
            std::thread::sleep(Duration::from_millis(40));
            script.poll(None);
            asked(script, "document.ran.join() + '.'")
        };
        script.set_hidden(true);
        let ran = wait(&mut script);
        assert!(ran.contains("\"soon,later."), "{ran}");
        script.eval("setTimeout(ran('second'), 5)");
        let ran = wait(&mut script);
        assert!(ran.contains("\"soon,later."), "{ran}");
        script.set_hidden(false);
        let ran = wait(&mut script);
        assert!(ran.contains("\"soon,later,frame,second."), "{ran}");
    }

    #[test]
    fn timers_can_cancel_others_that_are_due() {
        let code = "document.ran = 0; let other; setTimeout(() => clearTimeout(other), 1); \
                    other = setTimeout(() => document.ran++, 2)";
        let mut script = page_with("", code);
        std::thread::sleep(Duration::from_millis(10));
        script.poll(None);
        let ran = asked(&mut script, "document.ran");
        assert!(ran.contains("\"0\""), "{ran}");
    }

    #[test]
    fn scripts_can_animate() {
        let code = "
            var box = document.getElementById('box'), said = [];
            var look = () => getComputedStyle(box).opacity;
            var fade = box.animate([{ opacity: 0 }, { opacity: 1, transform: 'none' }], { duration: 1000, fill: 'both' });
            fade.onfinish = (event) => said.push('done at ' + event.currentTime);
            fade.finished.then((same) => said.push(same === fade));
            fade.pause();
            fade.currentTime = 250;
            said.push(fade.playState, box.getAnimations().length, fade.effect.getKeyframes().map((frame) => frame.computedOffset).join());
            said.push(look());
            fade.finish();
            said.push(look(), fade.playState);
            fade.cancel();
            said.push(look(), fade.playState, box.getAnimations().length, box.getAttribute('style'));
            var three = box.animate({ opacity: [0, 0.5, 1] }, { duration: 100, easing: 'ease-in' });
            three.pause();
            three.currentTime = 50;
            said.push(Number(look()).toFixed(2));
            var past = box.animate({ opacity: [0, 1] }, 0);
            said.push(past.playState, box.animate({ opacity: 0 }, 1000).playState);";
        let said = asked(
            &mut page_with("<p id='box' style='opacity: 0.5'>x</p>", code),
            "said.join('|')",
        );
        assert!(
            said.contains(
                "paused|1|0,1|0.25|1|finished|0.5|idle|0|opacity: 0.5|0.32|finished|running"
            ),
            "{said}"
        );
    }

    #[test]
    fn operators_group_as_the_language_says() {
        let code = "
            var said = [], wrong = (text) => { try { new Function(text); return 'fine'; } catch (error) { return error.name; } };
            said.push(1 + 2 * 3 - 4 / 2 % 3, 2 ** 3 ** 2, 1 | 6 & 3 ^ 5, 1 + 1 << 2 > 7 == true, 10 - 4 - 3, 8 / 4 / 2);
            said.push('a' in { a: 1 } === true, [] instanceof Array !== false, 1 < 2 < 3, -2 + -(3), typeof 1 + 2);
            class Box { #a = 1; static has(it) { return #a in it && #a in it == true; } }
            said.push(Box.has(new Box()), Box.has({}));
            for (var a = 1 + 1, b = ('x' in {}) ? 1 : 2; a < 3; a++) said.push(a, b);
            for (var name in { one: 1 } ) said.push(name);
            var { p = 1 } = {}, q; ({ q = 2 } = {}); var r = ({ s = 3 }) => s;
            said.push(p, q, r({}), ((a, b = 4) => a + b)(1), /a/g.test('a') / 1);
            said.push(wrong('({ a = 1 })'), wrong('function f() { return () => ({ a = 1 }); }'), wrong('function f() { super.x; }'), wrong('() => super()'));
            said.push(wrong('({ m() { super(); } })'), wrong('({ m() { super.x; } })'), wrong('class A { m() { this.#no; } }'), wrong('class A { #a; m() { return () => this.#a; } }'));
            said.push(wrong('a: a: 1'), wrong('break x'), wrong('a ?? b || c'), wrong('for (var x = 1 in {} ;;);'), wrong('nullx = truex = falsey = \\u0061b'));";
        let said = asked(&mut page_with("<p>x</p>", code), "said.join('|')");
        let right = "5|512|7|true|3|1|true|true|true|-5|number2|true|false|2|2|one|1|2|3|5|1\
            |SyntaxError|SyntaxError|SyntaxError|SyntaxError|SyntaxError|fine|SyntaxError|fine\
            |SyntaxError|SyntaxError|SyntaxError|SyntaxError|fine";
        assert!(said.contains(right), "{said}");
    }

    #[test]
    fn new_objects_can_change_their_class() {
        let code = "var Counted = class { static #made = 0; #number = Counted.#made++; get number() { return this.#number; } };";
        let said = asked(
            &mut page_with("<body>", code),
            "[new Counted, new Counted].map((it) => it.number).join()",
        );
        assert!(said.contains("0,1"), "{said}");
    }

    #[test]
    fn formatted_text_can_be_taken_apart() {
        let parts =
            "const say = (parts) => parts.map((part) => `${part.type}=${part.value}`).join('|');";
        for (code, expected) in [
            (
                "new Intl.NumberFormat('en').formatToParts(-12345.6)",
                "minusSign=-|integer=12|group=,|integer=345|decimal=.|fraction=6",
            ),
            (
                "new Intl.NumberFormat('de').formatToParts(1234567.5)",
                "integer=1|group=.|integer=234|group=.|integer=567|decimal=,|fraction=5",
            ),
            (
                "new Intl.NumberFormat('en', { style: 'percent' }).formatToParts(0.5)",
                "integer=50|percentSign=%",
            ),
            (
                "new Intl.DateTimeFormat('en-US', { timeZone: 'UTC', year: 'numeric', month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' }).formatToParts(new Date(Date.UTC(2026, 11, 2, 15, 4)))",
                "month=Dec|literal= |day=2|literal=, |year=2026|literal=, |hour=3|literal=:|minute=04",
            ),
            (
                "new Intl.RelativeTimeFormat('en').formatToParts(-3, 'days')",
                "integer=3|literal= days ago",
            ),
            (
                "new Intl.RelativeTimeFormat('en', { numeric: 'auto' }).formatToParts(1, 'day')",
                "literal=tomorrow",
            ),
        ] {
            let said = asked(&mut page_with("<body>", parts), &format!("say({code})"));
            assert!(said.contains(expected), "{code}: {said}");
        }
    }

    #[test]
    fn observers_hear_what_moved_and_from_where() {
        let markup = "<div id='a'><b id='x'></b><i id='y'></i></div><div id='c'>text</div>";
        let code = "
            var log = [];
            const [a, x, y, c] = ['a', 'x', 'y', 'c'].map((id) => document.getElementById(id));
            const name = (node) => node ? node.id || node.nodeName : '-';
            const write = (who) => (records) => { for (const r of records) log.push(who + (r.type === 'childList'
                ? ` ${name(r.target)} +${r.addedNodes.map(name)} -${r.removedNodes.map(name)} ${name(r.previousSibling)}|${name(r.nextSibling)}`
                : ` ${name(r.target)} ${r.type} ${r.attributeName} ${r.oldValue}`)); };
            new MutationObserver(write('all')).observe(document, { subtree: true, childList: true, attributeFilter: ['title'] });
            new MutationObserver(write('a')).observe(a, { childList: true });
            new MutationObserver(write('c')).observe(c, { subtree: true, attributeOldValue: true, characterDataOldValue: true });
            const gone = new MutationObserver(write('gone'));
            gone.observe(a, { childList: true });
            gone.disconnect();
            c.insertBefore(y, c.firstChild);
            const parts = document.createDocumentFragment();
            parts.append(document.createElement('u'), document.createElement('s'));
            a.appendChild(parts);
            y.setAttribute('title', '1');
            y.setAttribute('title', '2');
            c.lastChild.data = 'new';
            x.replaceWith('word');
            c.innerHTML = '<em></em>';
            a.remove();
            for (const wrong of [() => new MutationObserver(), () => gone.observe(a, {}), () => gone.observe({}, { childList: true })]) {
                try { wrong(); log.push('no error'); } catch (error) { log.push(error.name); }
            }";
        let log = asked(&mut page_with(markup, code), "log.join('; ')");
        for expected in [
            "TypeError; TypeError; TypeError; all a + -y x|-; all c +y - -|#text; all a +U,S - x|-; \
             all y attributes title null; all y attributes title null; all a +#text -x -|U; \
             all c +EM -y,#text -|-; all BODY + -a -|c; ",
            "a a + -y x|-; a a +U,S - x|-; a a +#text -x -|U; ",
            "c y attributes title null; c y attributes title 1; c #text characterData null text",
        ] {
            assert!(log.contains(expected), "{log}");
        }
        assert!(!log.contains("gone"), "{log}");
    }

    #[test]
    fn components_follow_shadow_order_and_document_edits() {
        let markup = "<body><div id='host'><x-item id='light'></x-item></div>\
                      <x-next id='gone'></x-next><x-item id='last'></x-item>";
        let code = "
            var log = [];
            const make = () => class extends HTMLElement {
                constructor() { super(); log.push(this.id); }
            };
            const root = document.getElementById('host').attachShadow({mode:'closed'});
            const item = document.createElement('x-item');
            item.id = 'shadow';
            root.appendChild(item);
            customElements.define('x-absent', make());
            customElements.define('x-item', make());
            customElements.define('x-another', make());
            document.getElementById('gone').remove();
            const next = document.createElement('x-next');
            next.id = 'added';
            document.body.appendChild(next);
            customElements.define('x-next', make());";
        let log = asked(&mut page_with(markup, code), "log.join('|')");
        assert!(
            log.contains("shadow|light|last|added") && !log.contains("gone"),
            "{log}"
        );
    }

    #[test]
    fn components_start_as_soon_as_they_are_copied() {
        let markup = "<body><template id='t'><x-a></x-a><p><x-b></x-b></p></template>";
        let code = "
            var log = [];
            const made = (name) => class extends HTMLElement {
                constructor() { super(); log.push(name); }
                connectedCallback() { log.push(name + ' in'); }
            };
            customElements.define('x-a', made('a'));
            customElements.define('x-b', made('b'));
            customElements.define('x-bad', class extends HTMLElement {
                constructor() { super(); throw new Error('no'); }
            });
            const step = (name, work) => { log.push('|'); const made = work(); log.push(name); return made; };
            const { content } = document.getElementById('t');
            step('import', () => document.importNode(content, true));
            const copy = step('template', () => content.cloneNode(true));
            step('own', () => document.createElement('x-a').cloneNode(true));
            step('page', () => document.body.append(copy));
            step('bad', () => document.body.append(document.createElement('x-bad'), 'text'));";
        let log = asked(&mut page_with(markup, code), "log.join(' ')");
        assert!(
            log.contains("| a b import | template | a a own | a a in b b in page | bad"),
            "{log}"
        );
    }

    #[test]
    fn created_elements_keep_their_kind_without_the_wrapper() {
        let markup = "<body><base id='b'><p id='p'>x</p>";
        let code = "
            var log = [];
            const kind = (e) => e.constructor.name;
            log.push(kind(document.createElement('span')), kind(document.createElement('SPAN')));
            log.push(kind(document.createElement('script')), 'async' in document.createElement('script'), 'async' in document.createElement('p'));
            log.push(kind(document.createElement('x-y')), kind(document.createElement('unknown')), kind(document.createElement('template')));
            const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
            const circle = document.createElementNS('http://www.w3.org/2000/svg', 'circle');
            log.push(kind(svg), kind(circle), svg.namespaceURI === circle.namespaceURI);
            log.push(kind(document.createElementNS('http://www.w3.org/1999/xhtml', 'div')));
            log.push(document.createElement('div') instanceof HTMLDivElement, document.createElement('Div').localName);
            let started = 0;
            customElements.define('x-made', class extends HTMLElement {
                constructor() { super(); started++; }
            });
            const made = document.createElement('x-made');
            log.push(started, made instanceof customElements.get('x-made'));
            const later = document.createElement('X-MADE');
            log.push(started, later.localName);
            const before = document.createElement('x-late');
            customElements.define('x-late', class extends HTMLElement { constructor() { super(); started += 10; } });
            log.push(started, before instanceof customElements.get('x-late'));
            const nsMade = document.createElementNS('http://www.w3.org/1999/xhtml', 'x-made');
            log.push(started, nsMade.localName);
            try { document.createElement(); log.push('no error'); } catch (error) { log.push(error.name); }
            log.push(document.createElement('base') instanceof HTMLBaseElement);
        ";
        let log = asked(&mut page_with(markup, code), "log.join('|')");
        let wanted = "HTMLSpanElement|HTMLSpanElement|HTMLScriptElement|true|false|HTMLElement|HTMLUnknownElement|HTMLTemplateElement|SVGSVGElement|SVGGraphicsElement|true|HTMLDivElement|true|div|1|true|2|x-made|2|false|2|x-made|no error|true";
        assert!(log.contains(wanted), "{log}");
    }

    #[test]
    fn a_base_made_by_script_still_changes_what_addresses_are_relative_to() {
        static TOOLS: std::sync::Once = std::sync::Once::new();
        TOOLS.call_once(crate::tools::give_to_pages);
        let light = blitz_traits::shell::ColorScheme::Light;
        // The page needs an address that can be a base, which about:blank isn't.
        let config = DocumentConfig {
            viewport: Some(Viewport::new(800, 600, 1.0, light)),
            base_url: Some("https://example.com/dir/page".into()),
            ..DocumentConfig::default()
        };
        let markup = "<head></head><body><img id='i' src='pic.png'>";
        let mut script = ScriptDocument::from_markup(markup, config);
        let about = json!({ "saved": {}, "web": true, "deliverToken": "x" });
        prepare(&mut script, &about, MOST_LOOPS);
        script.eval(
            "
            var log = [];
            const picture = document.getElementById('i');
            log.push(document.baseURI, picture.src);
            const base = document.createElement('base');
            base.setAttribute('href', 'https://example.com/other/');
            document.head.append(base);
            log.push(document.baseURI, picture.src);
            ",
        );
        assert!(script.take_js_errors().is_empty());
        let log = asked(&mut script, "log.join('|')");
        let wanted = "https://example.com/dir/page|https://example.com/dir/pic.png|https://example.com/other/|https://example.com/other/pic.png";
        assert!(log.contains(wanted), "{log}");
    }

    #[test]
    fn word_lists_and_tables_work_like_the_standards_say() {
        for code in [
            "(b.className = ' a  b a ', [...b.classList].join() + b.classList.length + b.classList[1] + b.classList[2]) === 'a,b2bundefined'",
            "(b.className = 'a b', b.classList.add('b', 'c'), b.className) === 'a b c'",
            "(b.className = 'a b', b.classList.remove('a', 'x'), b.className) === 'b'",
            "(b.className = 'a', [b.classList.toggle('a'), b.classList.toggle('a'), b.classList.toggle('a', true), b.classList.toggle('z', false), b.className].join()) === 'false,true,true,false,a'",
            "(b.className = 'a b c', [b.classList.replace('b', 'c'), b.classList.replace('x', 'y'), b.className].join()) === 'true,false,a c'",
            // It says that it isn't there, but it isn't `undefined` either.
            "[typeof document.all, !document.all, document.all == null, document.all === undefined, document.all === document.all].join() === 'undefined,true,true,false,true'",
            "document.all.length === document.querySelectorAll('*').length && document.all[0] === document.documentElement && [...document.all].includes(b)",
            "(b.id = 'here', [document.all.here === b, document.all.namedItem('here') === b, document.all.item('0') === document.all[0], document.all.nowhere].join()) === 'true,true,true,'",
            "document.all instanceof HTMLAllCollection && Object.prototype.toString.call(document.all) === '[object HTMLAllCollection]'",
            "b.classList === b.classList && b.classList instanceof DOMTokenList && String(b.classList) === b.className",
            "(() => { const meta = document.createElement('meta'); meta.content = 'x'; b.content = 5; return meta.outerHTML + b.content + document.createElement('template').content.nodeType + document.createElement('p').content; })() === '<meta content=\"x\">511undefined'",
            "[NaN, Infinity, -Infinity, 'x', 1234.5, 10n].map((number) => new Intl.NumberFormat('en').format(number)).join() + (-1 / 0).toLocaleString() === 'NaN,∞,-∞,NaN,1,234.5,10-∞'",
            "(() => { try { b.classList.add('a b'); } catch (error) { return error.name; } })() === 'InvalidCharacterError'",
            "(() => { try { b.classList.add(''); } catch (error) { return error.name; } })() === 'SyntaxError'",
            "(b.classList = 'q', b.setAttribute('class', 'r s'), b.classList.contains('q') + b.classList.value) === 'falser s'",
            "(() => { const t = document.createElement('table'); t.insertRow().insertCell().textContent = 1; t.createTHead().insertRow(); t.insertRow(0);
                t.createCaption(); t.rows[2].insertCell(0); return t.innerHTML; })() ===
                '<caption></caption><thead><tr></tr><tr></tr></thead><tbody><tr><td></td><td>1</td></tr></tbody>'",
            "(() => { const l = document.createElement('label'); l.innerHTML = '<input id=i>'; return l.control.id; })() === 'i'",
        ] {
            let answer = answer(&format!("(() => {{ const b = document.body; return {code}; }})()"));
            assert!(answer.contains("true"), "{code}: {answer}");
        }
    }

    /// Runs `code`, then frames and timers until nothing is left to do, and gives what `log` says.
    fn after_frames(markup: &str, steps: &[&str]) -> Vec<String> {
        static TOOLS: std::sync::Once = std::sync::Once::new();
        TOOLS.call_once(crate::tools::give_to_pages);
        let config = DocumentConfig {
            viewport: Some(Viewport::new(
                800,
                600,
                1.0,
                blitz_traits::shell::ColorScheme::Light,
            )),
            ..DocumentConfig::default()
        };
        let mut script = ScriptDocument::from_markup(markup, config);
        let about = json!({ "saved": {}, "web": true, "deliverToken": "x" });
        prepare(&mut script, &about, MOST_LOOPS);
        let told = Rc::new(Cell::new(false));
        script.inner_mut().layout_listener = Some(Box::new({
            let told = Rc::clone(&told);
            move || told.set(true)
        }));
        script.eval("var log = [];");
        let mut said = Vec::new();
        for step in steps {
            script.eval(step);
            for _ in 0..5 {
                std::thread::sleep(Duration::from_millis(5));
                script.poll(None);
                script.inner_mut().resolve_at_frame_time();
                if told.take() {
                    script.eval("__crust_deliver('x', { layout: true })");
                }
            }
            assert!(!told.get(), "looking has to end when nothing changes");
            script.eval("throw log.splice(0).join(' ')");
            let errors = script.take_js_errors();
            assert_eq!(errors.len(), 1, "{errors:?}");
            said.push(errors[0].to_string());
        }
        said
    }

    #[test]
    fn the_window_hears_when_the_page_scrolls() {
        let page = "<body style='margin:0'><div style='height:5000px'></div>";
        let said = after_frames(
            page,
            &[
                "addEventListener('scroll', (event) => log.push(event.target === document));
                 document.onscroll = () => log.push(scrollY); scrollTo(0, 300)",
                "scrollTo(0, 300)",
            ],
        );
        assert!(said[0].contains("\"300 true\""), "{said:?}");
        assert!(said[1].contains("\"\""), "{said:?}");
    }

    #[test]
    fn the_wheel_and_keys_scroll_pages() {
        use blitz_traits::events::{
            BlitzKeyEvent, BlitzWheelDelta, BlitzWheelEvent, BlitzWheelPhase, BlitzWheelSource,
            KeyState, PointerCoords, UiEvent, UiEventData,
        };
        use dioxus_native::prelude::{Code, Key, Location, Modifiers, NamedKey};
        let config = DocumentConfig {
            viewport: Some(Viewport::new(
                800,
                600,
                1.0,
                blitz_traits::shell::ColorScheme::Light,
            )),
            ..DocumentConfig::default()
        };
        let page = "<body style='margin:0'><textarea style='width:100px;height:50px'></textarea>\
                    <div style='height:5000px'></div>";
        let mut script = ScriptDocument::from_markup(page, config);
        script.eval("var log = []; addEventListener('wheel', (event) => log.push(event.deltaY))");
        script.inner_mut().resolve_at_frame_time();
        let mut now = script.clock_now();
        let mut act = |script: &mut ScriptDocument, data| {
            now += Duration::from_millis(20);
            script.handle_ui_event(UiEvent {
                data,
                timestamp: now,
            });
            script.poll(None);
            script.inner().viewport_scroll().y.round()
        };
        // The pointer hasn't moved before.
        let wheel = |lines: f64| {
            UiEventData::Wheel(BlitzWheelEvent {
                delta: BlitzWheelDelta::Lines(0.0, lines),
                phase: BlitzWheelPhase::Moved,
                source: BlitzWheelSource::Wheel,
                coords: PointerCoords {
                    page_x: 400.0,
                    page_y: 300.0,
                    client_x: 400.0,
                    client_y: 300.0,
                    screen_x: 400.0,
                    screen_y: 300.0,
                },
                buttons: Default::default(),
                mods: Modifiers::empty(),
                element: Default::default(),
            })
        };
        assert_eq!(act(&mut script, wheel(-3.0)), 100.0);
        assert_eq!(act(&mut script, wheel(-3.0)), 200.0);
        assert_eq!(act(&mut script, wheel(3.0)), 100.0);
        let key = |key: Key, code, modifiers| {
            UiEventData::KeyDown(BlitzKeyEvent {
                key,
                code,
                modifiers,
                location: Location::Standard,
                is_auto_repeating: false,
                is_composing: false,
                state: KeyState::Pressed,
                text: None,
            })
        };
        let none = Modifiers::empty();
        let named = |name, code| key(Key::Named(name), code, none);
        assert_eq!(
            act(&mut script, named(NamedKey::ArrowDown, Code::ArrowDown)),
            140.0
        );
        assert_eq!(
            act(&mut script, named(NamedKey::PageDown, Code::PageDown)),
            665.0
        );
        assert_eq!(act(&mut script, named(NamedKey::Home, Code::Home)), 0.0);
        let space = || Key::Character(" ".into());
        assert_eq!(act(&mut script, key(space(), Code::Space, none)), 525.0);
        assert_eq!(
            act(&mut script, key(space(), Code::Space, Modifiers::SHIFT)),
            0.0
        );
        let end = act(&mut script, named(NamedKey::End, Code::End));
        assert!(end > 4400.0, "{end}");
        act(&mut script, named(NamedKey::Home, Code::Home));
        // Whoever writes doesn't want to scroll.
        script.eval("document.querySelector('textarea').focus()");
        assert_eq!(
            act(&mut script, named(NamedKey::PageDown, Code::PageDown)),
            0.0
        );
        assert_eq!(act(&mut script, key(space(), Code::Space, none)), 0.0);
        // Pages can use the keys and the wheel for something else.
        script.eval(
            "document.activeElement.blur();
             addEventListener('keydown', (event) => event.preventDefault());
             addEventListener('wheel', (event) => event.preventDefault(), { passive: false })",
        );
        assert_eq!(
            act(&mut script, named(NamedKey::PageDown, Code::PageDown)),
            0.0
        );
        assert_eq!(act(&mut script, wheel(-3.0)), 0.0);
        let log = asked(&mut script, "log.map(Math.round).join(' ')");
        assert!(log.contains("\"100 100 -100 100\""), "{log}");
    }

    #[test]
    fn a_scrollbar_takes_its_space_from_the_page_and_not_from_the_window() {
        let config = DocumentConfig {
            viewport: Some(Viewport::new(
                800,
                600,
                1.0,
                blitz_traits::shell::ColorScheme::Light,
            )),
            ..DocumentConfig::default()
        };
        let page = "<style>@media (min-width: 800px) { p { color: red } }</style>\
                    <body style='margin:0'><p style='width:100vw'></p><div style='height:5000px'>";
        let mut script = ScriptDocument::from_markup(page, config);
        script.inner_mut().resolve_at_frame_time();
        assert!(script.inner().viewport_scrollbar().is_some());
        script.inner_mut().set_scrollbar_space(15);
        script.inner_mut().resolve_at_frame_time();
        let sizes = "[innerWidth, document.documentElement.clientWidth, \
                     document.querySelector('div').offsetWidth, \
                     document.querySelector('p').offsetWidth, \
                     getComputedStyle(document.querySelector('p')).color].join(' ')";
        let all = asked(&mut script, sizes);
        assert!(all.contains("\"800 785 785 800 rgb(255, 0, 0)\""), "{all}");
        for hides in [
            "html{overflow:hidden}",
            "body{overflow-y:hidden}",
            "html{scrollbar-width:none}",
        ] {
            script.eval(&format!(
                "document.querySelector('style').textContent = '{hides}'"
            ));
            script.inner_mut().resolve_at_frame_time();
            assert!(script.inner().viewport_scrollbar().is_none(), "{hides}");
        }
    }

    #[test]
    fn json_becomes_values() {
        let mut script = empty_page();
        script.eval(
            r#"var wrong = [];
            const is = (what, was, wanted) => Object.is(was, wanted) || wrong.push(`${what}: ${was}`);
            const why = (text) => { try { JSON.parse(text); return "read"; } catch (e) { return `${e.name}: ${e.message}`; } };
            for (const text of [
                '{"a":[1,-2,3.5,1e+21,true,false,null,"x"],"b":{"c":{}},"d":[]}',
                '{"1":"one","2":"two","name":"\u00fc \u4e2d \ud83d\ude00 \\"\\\\\\n","\u00fc":1}',
                "[123456789,1234567890,-999999999,2147483648,12345678901234567000,0.1,5e-324]",
                "[[],{},[{}]]", '"\u4e2d"', "7",
            ]) is(text, JSON.stringify(JSON.parse(text)), text);
            is("white space", JSON.parse(" \n\r\t[ 1 , { \"a\" : 2 } ] ")[1].a, 2);
            is("minus zero", JSON.parse("-0"), -0);
            is("escapes", JSON.parse('"\\u0041\\ud83d\\ude00\\/\\b\\f\\r\\t\\u00e9"'), "A\u{1F600}/\b\f\r\t\u00e9");
            is("half a pair", JSON.parse('"\\ud83d"').charCodeAt(0), 0xd83d);
            is("twice", JSON.parse('{"a":1,"a":2}').a, 2);
            const odd = JSON.parse('{"b":1,"a":2,"1":3,"__proto__":5}');
            is("names", Object.keys(odd).join(), "1,b,a,__proto__");
            is("prototype", Object.getPrototypeOf(odd), Object.prototype);
            odd.a = "x"; odd.more = 1; is("change", JSON.stringify(odd), '{"1":3,"b":1,"a":"x","__proto__":5,"more":1}');
            is("same names", JSON.parse('[{"xy":1},{"xy":2},{"yx":3}]').map((o) => o.xy ?? o.yx).join(), "1,2,3");
            is("grown", JSON.parse("[1,2]").concat(3).length, 3);
            is("deep", JSON.parse("[".repeat(1e5) + "]".repeat(1e5)).length, 1);
            is("reviver", JSON.parse("[1,2]", (k, v) => (k === "0" ? 5 : v))[0], 5);
            for (const text of ["", " ", "[1,]", '{"a":1,}', "{,}", "[,1]", "01", "1.", ".5", "+1", "-", "1e", "[1 2]", "tru",
                "truex", "'a'", "{a:1}", '{"a"}', '{"a":}', '"\\x"', '"\\u12g4"', '"\t"', '"a', "1 1", "\u00a01", "NaN", "[1]]", "]"])
                if (!why(text).startsWith("SyntaxError")) wrong.push(`${text} was ${why(text)}`);
            is("end", why("{"), "SyntaxError: Unexpected end of JSON input");
            is("nothing", why(undefined), 'SyntaxError: "undefined" is not valid JSON');
            is("page", why("<!DOCTYPE html><html></html>"), `SyntaxError: Unexpected token '<', "<!DOCTYPE "... is not valid JSON`);"#,
        );
        let said = asked(&mut script, "wrong.length ? wrong.join('; ') : 'all right'");
        assert!(said.contains("all right"), "{said}");
    }

    #[test]
    fn values_become_json() {
        let mut script = empty_page();
        script.eval(
            r#"var wrong = [];
            const is = (what, was, wanted) => Object.is(was, wanted) || wrong.push(`${what}: ${was}`);
            const all = { a: [1, -0, 1.5, NaN, null, undefined, () => 1, Symbol()], b: undefined, c() {}, 2: true, d: {}, e: [], f: "x" };
            const row = (a, b) => ({ a, b });
            const indexed = row(3, true);
            indexed[1] = "one";
            const changed = row(0, "old");
            changed.a = { toJSON() { changed.b = "new"; return 4; } };
            const getter = row(0, "before");
            Object.defineProperty(getter, "a", { get() { this.b = "after"; return 5; } });
            const rows = [row(1, "a"), row(undefined, Symbol()), indexed, changed, getter, row(-0, 1e-7)];
            is("records", JSON.stringify(rows),
                '[{"a":1,"b":"a"},{},{"1":"one","a":3,"b":true},{"a":4,"b":"new"},{"a":5,"b":"after"},{"a":0,"b":1e-7}]');
            is("numbers", JSON.stringify([-2147483648, 1e21, 5e-324, -Infinity]), '[-2147483648,1e+21,5e-324,null]');
            is("all", JSON.stringify(all), '{"2":true,"a":[1,0,1.5,null,null,null,null,null],"d":{},"e":[],"f":"x"}');
            is("indented", JSON.stringify({ a: [1, {}], b: { c: [] }, x: undefined }, null, 2),
                '{\n  "a": [\n    1,\n    {}\n  ],\n  "b": {\n    "c": []\n  }\n}');
            is("indented with", JSON.stringify([[1]], null, "\u4e2d"), "[\n\u4e2d[\n\u4e2d\u4e2d1\n\u4e2d]\n]");
            is("escapes", JSON.stringify('"\\/\b\f\n\r\t\0\x7f\u00e9'), '"\\"\\\\/\\b\\f\\n\\r\\t\\u0000\x7f\u00e9"');
            is("wide", JSON.stringify({ "\u00fc": "\u4e2d\n\ud83d\ude00\ud83d\udc00\ud83dx" }), '{"\u00fc":"\u4e2d\\n\ud83d\ude00\ud83d\udc00\\ud83dx"}');
            is("wide later", JSON.stringify(["\u00fc", "\u4e2d", "a"]), '["\u00fc","\u4e2d","a"]');
            is("nothing", JSON.stringify(undefined), undefined);
            is("a function", JSON.stringify(() => 1), undefined);
            is("boxed", JSON.stringify([new Number(3), new String("s"), new Boolean(false), Object(Symbol())]), '[3,"s",false,{}]');
            is("a date", JSON.stringify({ d: new Date(0) }), '{"d":"1970-01-01T00:00:00.000Z"}');
            const keys = [];
            JSON.stringify([{ toJSON(key) { keys.push(typeof key, key); } }]);
            is("keys", keys.join(), "string,0");
            is("replaced", JSON.stringify({ a: 1, b: [2, "x"] }, function (key, value) {
                return typeof value === "number" ? value + (this[key] === value ? 1 : 100) : value; }), '{"a":2,"b":[3,"x"]}');
            is("holder", JSON.stringify(1, function (key) { return Object.keys(this).length + JSON.stringify(key); }), '"1\\"\\""');
            is("chosen", JSON.stringify({ a: 1, b: { a: 2, c: 3 }, c: 4 }, ["b", "a", "a", 1]), '{"b":{"a":2},"a":1}');
            const twice = { x: 1 };
            is("twice", JSON.stringify([twice, twice]), '[{"x":1},{"x":1}]');
            const round = { a: [] }; round.a.push(round);
            for (const bad of [round, 1n, [Object(1n)]]) {
                try { wrong.push("wrote " + JSON.stringify(bad)); } catch (error) { is("kind", error.name, "TypeError"); }
            }"#,
        );
        let said = asked(&mut script, "wrong.length ? wrong.join('; ') : 'all right'");
        assert!(said.contains("all right"), "{said}");
    }

    #[test]
    fn first_scripts_run_in_the_order_of_browsers() {
        let markup = "<head><script>var log = [document.readyState]</script>\
            <script defer src='data:text/javascript,log.push(\"defer\",document.readyState)'></script>\
            <script nomodule>log.push('old')</script>\
            <script async src='data:text/javascript,log.push(\"async\")'></script>\
            <script src='data:text/javascript,log.push(\"head\")'></script></head>\
            <body><script defer>log.push('inline')</script><script type=module>log.push('module')</script>\
            <script>addEventListener('DOMContentLoaded', () => log.push('there'));\
                addEventListener('load', () => log.push('loaded', document.readyState))</script>\
            <script src='data:text/javascript,log.push(\"last\")'></script>";
        let run = |late: &'static str| {
            let mut script = page_with(markup, "");
            let (external, inline) = script.begin_scripts_with_preloads(60);
            assert_eq!(external.len(), 4);
            assert_eq!(inline.len(), 1);
            assert!(inline[0].1.contains("DOMContentLoaded"));
            assert!(!script.may_be_shown());
            let (mut waits, mut shown_after) = (0, None);
            loop {
                let is_late = |url: &Url| url.as_str().contains(late) && waits < 2;
                match script.run_next_script(|url| late.is_empty() || !is_late(url)) {
                    ScriptStep::Ran => {}
                    ScriptStep::Waits => waits += 1,
                    ScriptStep::Done => break,
                }
                if script.may_be_shown() && shown_after.is_none() {
                    shown_after = Some(asked(&mut script, "log.at(-1)"));
                }
            }
            let shown_after = shown_after.unwrap_or_default();
            (asked(&mut script, "log.join()"), waits, shown_after)
        };
        let ends = "there,loaded,complete";
        let (said, waits, shown) = run("");
        let usual = "loading,head,inline,last,async,defer,interactive,module";
        assert!(said.contains(&format!("{usual},{ends}")), "{said}");
        assert_eq!(waits, 0);
        assert!(shown.contains("head"), "{shown}");
        // A late script only holds up what has to wait for it.
        let (said, waits, _) = run("head");
        let usual = "loading,async,head,inline,last,defer,interactive,module";
        assert!(said.contains(&format!("{usual},{ends}")), "{said}");
        assert_eq!(waits, 2);
        let (said, waits, _) = run("async");
        let usual = "loading,head,inline,last,defer,interactive,module,there,async,loaded";
        assert!(said.contains(usual), "{said}");
        assert_eq!(waits, 2);
    }

    #[test]
    fn scripts_can_be_read_on_other_threads() {
        let code = "'use strict'; const own = { name: 'crust', list: [1, 2] };\
            class Kept { #part = 3; get part() { return this.#part } }\
            function later(a, b = own.list.length) { const { name } = own; return () => `${name} ${a} ${b}` }\
            let shared = 1; label: for (const x of own.list) { if (x === 2) break label; shared += x }\
            var tag = (parts, ...values) => parts.raw.join('|') + values;";
        let parsed = std::thread::spawn(move || ParsedScript::parse(code));
        let parsed = parsed.join().unwrap().expect("it has no mistakes");
        let mut script = page_with("<body></body>", "var before = 'before'; const taken = 1;");
        script.eval_parsed(parsed, "test");
        assert!(script.take_js_errors().is_empty());
        let said = asked(
            &mut script,
            "[later(5)(), new Kept().part, shared, tag`a${1}b`, before].join()",
        );
        assert!(said.contains("crust 5 2,3,2,a|b1,before"), "{said}");
        // Mistakes that only show together with other scripts.
        let again = ParsedScript::parse("let taken = 2;").expect("it has no mistakes of its own");
        script.eval_parsed(again, "test");
        let errors = script.take_js_errors();
        assert!(
            errors.len() == 1 && errors[0].contains("SyntaxError"),
            "{errors:?}"
        );
        assert!(asked(&mut script, "taken").contains('1'));
        assert!(ParsedScript::parse("let x = ;").is_none());
    }

    #[test]
    fn functions_left_out_of_a_script_get_the_same_code() {
        let code = r#"
            function plain(a, b = () => a) { var c = a; let d = () => { c++; return this }; return d }
            function* counts(n) { for (let i = 0; i < n; i++) yield () => i }
            async function waits(x) { await x; return async () => await x }
            async function* both() { yield* counts(2) }
            const named = function inner(n) { return n ? inner(n - 1) : arguments.length };
            const strict = function () { 'use strict'; return (() => this)() };
            (function (outer) {
                outer.one = function () { return outer };
                outer.two = (x) => x + shared;
                var shared = 1;
                { function hoisted() { return shared } }
                class Base { constructor() { this.make = () => new Base }
                    #secret() { return () => this.#secret } get part() { return () => this.#secret() }
                    static { this.kept = () => shared } field = () => this; static [`a${1}`]() { return 1 } }
                class Child extends Base { constructor() { super(); this.f = () => super.part }
                    part2() { return () => super.part } static make = function () { return new.target } }
                outer.object = { method() { return super.toString }, get x() { return shared },
                    ['y' + 1]: function () {}, async *z() {}, arrow: () => this, plain() { return () => 1 } };
                with (outer) { outer.inside = function () { return one } }
                outer.end = `${(() => 2)()} ${((n) => n).call(null, 3)}`;
            }).call(this, {});
            new (function () { this.made = () => new.target })();
            label: for (const x of [1]) { setTimeout(function () { return x }); continue label }
            try { throw 1 } catch ({ message = () => 1 }) { var e = () => message }
        "#;
        let (all, found) = boa_engine::bytecompiler::compare_left_out(code);
        assert!(all > 40 && found.is_empty(), "{all}: {found:#?}");
        // An `eval` sees the names around it.
        let code = "function f(a) { return eval('a') } const g = () => f; var o = { m(b) { return eval('b') } }";
        let (all, found) = boa_engine::bytecompiler::compare_left_out(code);
        assert!(all > 3 && found.is_empty(), "{all}: {found:#?}");
        for path in std::env::var("SCRIPTS")
            .iter()
            .flat_map(|paths| paths.split(';'))
        {
            let code = std::fs::read_to_string(path).unwrap();
            let (all, found) = boa_engine::bytecompiler::compare_left_out(&code);
            println!("{path}: {all} functions, {} differences", found.len());
            assert!(found.is_empty(), "{:#?}", &found[..found.len().min(20)]);
        }
    }

    /// Functions are compiled when they are first called, and have to find their lines again.
    #[test]
    fn errors_tell_the_lines_and_columns_of_functions() {
        let place = "function f() { return new Error('x').stack.trim().split('\\n')[0] }";
        let error = place.find("new").unwrap() + 1;
        for (before, line, column) in [
            ("", 1, 0),
            ("var a;\n\n  ", 3, 2),
            ("var a;\r\n\r\r\n", 4, 0),
            ("var a = '\u{f6}';\r/*\u{f6}\n*/ ", 3, 3),
            ("var a = '\u{4e2d}';\n/*\u{2028}\u{2029}*/ ", 4, 3),
            ("var a = '\u{1f60a}';\n'\u{1f60a}\u{1f60a}\u{4e2d}'; ", 2, 7),
        ] {
            let mut script = empty_page();
            script.eval(&format!("{before}{place}\nthrow f()"));
            let told = script.take_js_errors()[0].to_string();
            let place = format!(":{line}:{}", column + error);
            assert!(told.contains(&place), "{place} for {before:?}: {told}");
        }
    }

    #[test]
    fn buttons_that_ask_for_no_width_show_their_text() {
        let markup = "<body style='margin:0;font:16px Arial'><style>.shape { display: flex }\
            .button { display: flex; flex: 1 1 1e-9px; min-width: 0; padding: 0 16px; box-sizing: border-box;\
            white-space: nowrap } .text { overflow: hidden; text-overflow: ellipsis }</style>\
            <span id=plain>Join this</span><br>\
            <div id=one style='display:inline-block'><div class=shape><div class=button>\
                <div class=text id=text>Join this</div></div></div></div>\
            <div style='width:60px'><div id=tight style='display:inline-block'><div class=shape>\
                <div class=button><div class=text>Join this</div></div></div></div></div>\
            <div id=wide class=shape style='width:300px'><div class=button id=grown>Join</div></div>";
        let mut script = page_with(markup, "");
        let said = asked(
            &mut script,
            "((w) => [Math.abs(w('text') - w('plain')) < 1, Math.abs(w('one') - w('plain') - 32) < 1,\
                w('tight'), w('grown')].join())((id) => document.getElementById(id).getBoundingClientRect().width)",
        );
        assert!(said.contains("true,true,60,300"), "{said}");
    }

    #[test]
    fn animations_dont_make_pages_look_around_in_each_frame() {
        let calls = |style: &str, frames: u32| {
            let markup = format!(
                "<style>@keyframes turn {{ to {{ transform: rotate(1turn) }} }}\
                 @keyframes grow {{ to {{ width: 300px }} }}\
                 #it {{ width: 100px; height: 100px; animation: {style} }}</style><div id=it></div>"
            );
            let code = "new IntersectionObserver(() => {}).observe(it); new ResizeObserver(() => {}).observe(it)";
            let mut script = page_with(&markup, code);
            let told = Rc::new(Cell::new(0));
            script.inner_mut().layout_listener = Some(Box::new({
                let told = Rc::clone(&told);
                move || told.set(told.get() + 1)
            }));
            let begun = script.inner().frame_time();
            script
                .inner_mut()
                .resolve_frame(begun + Duration::from_millis(1));
            let layouts = script.inner().layouts();
            for frame in 1..=frames {
                let now = begun + Duration::from_millis(16) * frame;
                script.inner_mut().resolve_frame(now);
            }
            (told.get(), script.inner().layouts() - layouts)
        };
        // 960 ms of a spinner.
        let (turning, layouts) = calls("turn 1s linear infinite", 60);
        assert_eq!(layouts, 0);
        assert!((8..=12).contains(&turning), "{turning}");
        // Sizes are followed at once.
        let (growing, layouts) = calls("grow 1s linear infinite", 60);
        assert!(growing >= 58, "{growing}");
        assert!(layouts >= 58, "{layouts}");
        // It is over before the next look is due, but the last place counts.
        let (short, _) = calls("turn 50ms linear 1 forwards", 10);
        assert_eq!(short, 1);
    }

    /// Without a player, but the states and the order have to be right all the same.
    #[test]
    fn films_say_what_happens_in_order() {
        let steps = [
            "globalThis.v = document.createElement('video');\
                for (const n of ['abort', 'emptied', 'loadstart', 'error'])\
                    v.addEventListener(n, () => log.push(n + v.networkState));\
                log.push(v.networkState); v.src = 'data:video/mp4,';\
                log.push(v.networkState, v.readyState, v.paused, `(${v.currentSrc})`)",
            "log.push(v.error.code, v.currentSrc); v.load(); v.load();\
                log.push(v.networkState, v.error)",
            "v.removeAttribute('src'); v.load(); log.push(v.networkState)",
            "log.push(v.networkState, v.error, v.currentSrc)",
            "v.innerHTML = '<source src=\"data:video/mp4,1\">'; v.firstChild.addEventListener('error', () => log.push('source'))",
        ];
        let said = after_frames("", &steps);
        let expected = [
            "0 3 0 true () loadstart3 error3",
            "4 data:video/mp4, 3  emptied3 loadstart3 error3",
            "3 emptied3",
            "0  data:video/mp4,",
            "loadstart3 source",
        ];
        for (said, expected) in said.iter().zip(expected) {
            assert!(
                said.contains(&format!("\"{expected}\"")),
                "{expected}: {said}"
            );
        }
    }

    #[test]
    fn frames_in_a_page_dont_count_as_its_changes() {
        let markup = "<iframe srcdoc='<p>In a frame</p>'></iframe><div id=it>Watched</div>";
        let mut script = page_with(markup, "new IntersectionObserver(() => {}).observe(it)");
        let begun = script.inner().frame_time();
        for frame in 1..=3 {
            let now = begun + Duration::from_millis(16) * frame;
            script.inner_mut().resolve_frame(now);
        }
        assert!(
            asked(
                &mut script,
                "document.querySelector('iframe').contentDocument !== null"
            )
            .contains("true")
        );
        script
            .inner_mut()
            .resolve_frame(begun + Duration::from_millis(64));
        let before = script.inner().changes();
        script.inner_mut().poll_subdocuments(None);
        script.eval("it.getBoundingClientRect()");
        assert_eq!(script.inner().changes(), before);
    }

    #[test]
    fn busy_script_cleanup_keeps_callable_functions() {
        use boa_engine::script::{forget_compiled, forget_overdue};
        let mut script = empty_page();
        forget_compiled();
        script.eval("function retained(x) { return x + 7; }");
        script.eval("var another = (x) => retained(x) * 2;");
        assert_eq!(forget_overdue(LATEST, Duration::ZERO), 0);
        assert_eq!(forget_overdue(Duration::ZERO, Duration::ZERO), 1);
        assert_eq!(forget_overdue(Duration::ZERO, Duration::MAX), 1);
        assert_eq!(forget_overdue(Duration::ZERO, Duration::MAX), 0);
        let result = asked(&mut script, "another(14) + ' ' + retained.toString()");
        assert!(
            result.contains("42 function retained(x) { return x + 7; }"),
            "{result}"
        );
        forget_compiled();
        assert_eq!(forget_overdue(Duration::ZERO, Duration::MAX), 0);
    }

    #[test]
    fn streams_keep_binary_pieces_in_order() {
        use boa_engine::object::builtins::AlignedVec;
        let mut script = page_at(
            Some("https://example.org/".into()),
            "",
            r#"
            var result = [];
            fetch("https://example.org/file").then(async reply => {
                for await (const part of reply.body) result.push(part instanceof Uint8Array, part.join());
                result.push("done");
            }).catch(e => result.push(String(e)));
        "#,
        );
        let requests = script.take_messages();
        let id = requests
            .iter()
            .filter_map(|message| serde_json::from_str::<Value>(message).ok())
            .find(|request| request["do"] == "fetch")
            .and_then(|request| request["id"].as_u64())
            .unwrap_or_else(|| panic!("{requests:?} {}", asked(&mut script, "result.join(' ')")));
        say(
            &mut script,
            "x",
            json!({"id":id, "coming":true, "status":200, "url":"https://example.org/file", "headers":[]}),
        );
        for (token, part) in [
            ("x", &[0, 128, 255][..]),
            ("wrong", &[3][..]),
            ("x", &[195, 169][..]),
        ] {
            script.call_with_bytes(
                "__crust_deliver",
                &[json!(token), json!({"id":id})],
                AlignedVec::from_slice(64, part),
            );
        }
        say(&mut script, "x", json!({"id":id, "end":true}));
        let said = asked(&mut script, "result.join(' ')");
        assert!(said.contains("true 0,128,255 true 195,169 done"), "{said}");
    }

    #[test]
    fn streams_give_pieces_as_they_come() {
        let mut script = page_with(
            "",
            r#"
            var log = [];
            var note = (name) => (part) => log.push(name + ":" + (part?.message ?? (part?.done ? "done" : part?.value ?? part)));
            var give, pulls = 0, stopped;
            var stream = new ReadableStream({ start(controller) { give = controller; }, cancel(why) { stopped = why; } });
            var reader = stream.getReader();
            reader.read().then(note("a"));
            reader.read().then(note("b"));
            log.push(stream.locked, "waits");
            give.enqueue(1);
        "#,
        );
        script.eval("log.push('later'); give.enqueue(2); give.enqueue(3); give.close(); reader.read().then(note('c')); reader.read().then(note('d'))");
        script.eval("reader.closed.then(() => log.push('closed'))");
        let said = asked(&mut script, "log.join(' ')");
        assert!(
            said.contains("true waits a:1 later b:2 c:3 d:done closed"),
            "{said}"
        );
        script.eval(r#"
            log = [];
            var lazy = new ReadableStream({ pull(controller) { controller.enqueue(++pulls); if (pulls === 3) controller.close(); } }, { highWaterMark: 0 });
            var [one, two] = lazy.tee();
            (async () => {
                for await (const value of one) log.push("one" + value);
                for await (const value of two) log.push("two" + value);
                const reply = new Response(new ReadableStream({ start(c) { c.enqueue(new Uint8Array([72, 195])); c.enqueue(new Uint8Array([169, 33])); c.close(); } }));
                const copy = reply.clone();
                log.push(await reply.text(), reply.bodyUsed, copy.bodyUsed, (await copy.bytes()).length);
                const whole = new Response("text");
                log.push(whole.body === whole.body, whole.bodyUsed, (await whole.body.getReader().read()).value.length, whole.bodyUsed);
                await reply.text().catch(() => log.push("used"));
                const broken = new ReadableStream({ start(c) { c.error(new Error("broke")); } });
                await broken.getReader().read().catch(note("error"));
                const left = new ReadableStream({ cancel(why) { log.push("left " + why); } });
                await left.cancel("early");
            })().catch(note("wrong"));
        "#);
        let said = asked(&mut script, "log.join(' ')");
        assert!(said.contains("one1 one2 one3 two1 two2 two3 Hé! true false 4 true false 4 true used error:broke left early"), "{said}");
    }

    #[test]
    fn pages_hear_how_much_idle_time_is_left() {
        let said = after_frames(
            "<body></body>",
            &[
                "requestIdleCallback((idle) => { const first = idle.timeRemaining(); const end = performance.now() + 5;\
                    while (performance.now() < end); const then = idle.timeRemaining();\
                    log.push(first > 40 && first <= 50, then < first - 4, idle.didTimeout) })",
            ],
        );
        assert!(said[0].contains("true true false"), "{said:?}");
    }

    #[test]
    fn constructors_know_their_surroundings() {
        let mut script = empty_page();
        script.eval(
            r#"var wrong = [];
            const is = (what, was, wanted) => was === wanted || wrong.push(`${what}: ${was}`);
            const outer = "outer";
            class Plain { constructor(x) { this.x = x; let y = x + 1; this.y = y; } }
            is("plain", JSON.stringify(new Plain(1)), '{"x":1,"y":2}');
            class Empty {} is("empty", typeof new Empty(), "object");
            class Arrow { constructor(x) { this.get = () => [this.x, x, outer].join(); this.x = 9; } }
            is("arrow", new Arrow(2).get(), "9,2,outer");
            class Target { constructor() { this.same = new.target === Target; this.later = () => new.target; } }
            is("target", new Target().same && new Target().later() === Target, true);
            class Home { constructor() { this.text = super.toString(); } }
            is("super", new Home().text, "[object Object]");
            class Evil { constructor(a) { const b = 2; this.sum = eval("a + b"); this.me = eval("this") === this; } }
            is("eval", new Evil(1).sum + "" + new Evil(1).me, "3true");
            class Kid extends Plain { constructor() { super(3); this.z = this.y + 1; } }
            is("kid", JSON.stringify(new Kid()), '{"x":3,"y":4,"z":5}');
            class Quiet extends Plain {} is("quiet", new Quiet(6).y, 7);
            class Fields { a = outer; #b = () => this.a; constructor(c = this.#b()) { this.c = c; } }
            is("fields", new Fields().c, "outer");
            const Named = class Inner { constructor() { this.self = Inner; } };
            is("name", new Named().self === Named, true);
            class Back { constructor() { return { other: 1 }; } } is("returns", new Back().other, 1);
            class Shadow { constructor(outer) { { let outer = 5; this.f = () => outer; } this.o = outer; } }
            is("shadow", new Shadow(4).f() + new Shadow(4).o, 9);
            const list = []; for (let i = 0; i < 3; i++) list.push(new (class { constructor() { this.i = () => i; } })());
            is("loop", list.map((one) => one.i()).join(), "0,1,2");
            try { Plain(); } catch (error) { is("call", error.name, "TypeError"); }"#,
        );
        let said = asked(&mut script, "wrong.length ? wrong.join('; ') : 'all right'");
        assert!(said.contains("all right"), "{said}");
    }

    #[test]
    fn lists_are_gone_through_in_order() {
        let mut script = empty_page();
        script.eval(
            r#"var wrong = [];
            const is = (what, was, wanted) => was === wanted || wrong.push(`${what}: ${was}`);
            const all = (list) => { const out = []; for (const one of list) out.push(one); return out.join(); };
            is("array", all([1, , "x"]), "1,,x");
            is("entries", all(["a", "b"].entries()), "0,a,1,b");
            is("keys", all(["a", "b"].keys()), "0,1");
            is("typed", all(new Uint8Array([3, 4])), "3,4");
            is("map", all(new Map([[1, 2], [3, 4]])), "1,2,3,4");
            is("map values", all(new Map([[1, 2], [3, 4]]).values()), "2,4");
            is("set", all(new Set([5, 5, 6])), "5,6");
            is("set entries", all(new Set([5]).entries()), "5,5");
            is("text", all("a\ud83d\ude00"), "a,\ud83d\ude00");
            const grows = [1, 2]; let turns = 0;
            for (const one of grows) if (turns++ < 3) grows.push(one);
            is("grows", grows.join(), "1,2,1,2,1");
            const set = new Set([1, 2, 3]); const seen = [];
            for (const one of set) { seen.push(one); set.delete(2); if (one === 1) set.add(4); }
            is("changes", seen.join(), "1,3,4");
            const [a, , b = 7, ...rest] = [1, 2, undefined, 4, 5];
            is("taken apart", [a, b, rest].join(), "1,7,4,5");
            is("spread", [...[1, 2], ...new Set([3]), ..."ab"].join(), "1,2,3,a,b");
            is("most", Math.max(...[1, 9, 3]), 9);
            const iterator = [1, 2, 3][Symbol.iterator]();
            for (const one of iterator) break;
            is("goes on", all(iterator), "2,3");
            is("is over", JSON.stringify(iterator.next()), '{"done":true}');
            is("says", JSON.stringify([7][Symbol.iterator]().next()), '{"value":7,"done":false}');
            const own = [1, 2][Symbol.iterator](); own.next = () => ({ done: true });
            is("own next", all(own), "");
            const proto = Object.getPrototypeOf([][Symbol.iterator]()); const next = proto.next; let asked = 0;
            is("next", JSON.stringify(Object.getOwnPropertyDescriptor(proto, "next")) + next.name + next.length, '{"writable":true,"enumerable":false,"configurable":true}next0');
            proto.next = function () { asked++; return next.call(this); };
            is("changed next", all([1, 2]) + asked, "1,23");
            proto.next = next;
            function* more() { const back = yield* [1, 2]; yield back; }
            is("yield*", all(more()), "1,2,");
            const odd = []; Object.defineProperty(odd, 0, { get() { throw new Error("no"); } });
            try { for (const one of odd) wrong.push("read"); } catch (error) { is("throws", error.message, "no"); }
            try { next.call({}); } catch (error) { is("not one", error.name, "TypeError"); }"#,
        );
        let said = asked(&mut script, "wrong.length ? wrong.join('; ') : 'all right'");
        assert!(said.contains("all right"), "{said}");
    }

    #[test]
    fn bytes_and_text_become_each_other() {
        let mut script = empty_page();
        script.eval(
            r#"var said = "nothing";
            const is = (what, was, wanted) => { if (was !== wanted) throw `${what}: ${was}`; };
            (async () => {
                const all = Uint8Array.from({ length: 256 }, (_, at) => at);
                const back = new Uint8Array(await new Blob([all.subarray(1), all.buffer]).arrayBuffer());
                is("bytes", back.join(), [...all.subarray(1), ...all].join());
                is("plain", await new Response("abc").text(), "abc");
                const text = "\u00fc \u4e2d \ud83d\ude00";
                is("text", await new Response(text).text(), text);
                is("utf-8", (await new Response(text).bytes()).join(), "195,188,32,228,184,173,32,240,159,152,128");
                is("half a pair", await new Blob(["a\ud83d"]).text(), "a\ufffd");
                is("mark", await new Blob([new Uint8Array([0xef, 0xbb, 0xbf, 0x61])]).text(), "a");
                is("not utf-8", await new Blob([new Uint8Array([0x61, 0xff, 0x62])]).text(), "a\ufffdb");
                is("size", new Blob([text]).size, 11);
            })().then(() => { said = "all right"; }, (error) => { said = String(error); });"#,
        );
        let said = asked(&mut script, "said");
        assert!(said.contains("all right"), "{said}");
    }

    #[test]
    fn sticky_boxes_stay_in_view() {
        let config = DocumentConfig {
            viewport: Some(Viewport::new(
                800,
                600,
                1.0,
                blitz_traits::shell::ColorScheme::Light,
            )),
            ..DocumentConfig::default()
        };
        let page = "<body style='margin:0'><div style='height:100px'></div>\
                    <section style='height:1000px'>\
                    <header style='position:sticky;top:10px;height:50px'></header></section>\
                    <div id=box style='height:200px;overflow:auto'><div style='height:900px'>\
                    <p style='position:sticky;top:0;height:20px;margin:0'></p></div></div>\
                    <div style='height:3000px'></div>";
        let mut script = ScriptDocument::from_markup(page, config);
        script.inner_mut().resolve_at_frame_time();
        let mut top = |scroll: &str, of: &str| {
            script.eval(scroll);
            let top = format!("document.querySelector('{of}').getBoundingClientRect().top");
            let said = asked(&mut script, &top);
            said.split('"')
                .nth(1)
                .unwrap_or_default()
                .trim_end_matches('\\')
                .to_owned()
        };
        assert_eq!(top("", "header"), "100");
        assert_eq!(top("scrollTo(0, 60)", "header"), "40");
        assert_eq!(top("scrollTo(0, 500)", "header"), "10");
        // Its section ends at 1100 and takes it along.
        assert_eq!(top("scrollTo(0, 1080)", "header"), "-30");
        assert_eq!(top("scrollTo(0, 0)", "header"), "100");
        assert_eq!(top("box.scrollTop = 300", "p"), "1100");
        assert_eq!(top("scrollTo(0, 1000)", "p"), "100");
    }

    #[test]
    fn what_overflows_the_body_scrolls_with_the_page() {
        let config = || DocumentConfig {
            viewport: Some(Viewport::new(
                800,
                600,
                1.0,
                blitz_traits::shell::ColorScheme::Light,
            )),
            ..DocumentConfig::default()
        };
        // YouTube's pages are built like this.
        let page = "<style>body { margin: 0; overflow-y: scroll } \
                    div { position: absolute; top: 0; width: 100%; height: 3000px }</style>\
                    <body><p style='margin:0;height:50px'></p><div></div>";
        let mut script = ScriptDocument::from_markup(page, config());
        script.inner_mut().resolve_at_frame_time();
        assert_eq!(script.inner().viewport_scroll_room(), (0.0, 0.0, 2400.0));
        let sizes = "[document.documentElement.scrollHeight, \
                     getComputedStyle(document.body).overflowY, \
                     document.documentElement.offsetHeight].join(' ')";
        let all = asked(&mut script, sizes);
        assert!(all.contains("\"3000 scroll 50\""), "{all}");
        // Now the body has to take care of itself.
        script.eval("document.documentElement.style.overflow = 'auto'");
        script.inner_mut().resolve_at_frame_time();
        assert_eq!(script.inner().viewport_scroll_room().2, 2400.0);
        script
            .eval("document.body.style.position = 'relative'; document.body.style.height = '90px'");
        script.inner_mut().resolve_at_frame_time();
        assert_eq!(script.inner().viewport_scroll_room().2, 0.0);
        script.eval("document.body.scrollTop = 200; document.documentElement.style.overflow = ''");
        script.inner_mut().resolve_at_frame_time();
        assert_eq!(script.inner().viewport_scroll_room().2, 2400.0);

        // Margins still collapse through a body that hides what is too wide.
        let page = "<style>body { margin: 0; overflow-x: hidden } p { margin: 40px 0 }</style>\
                    <body><p>a</p>";
        let mut script = ScriptDocument::from_markup(page, config());
        script.inner_mut().resolve_at_frame_time();
        let top = asked(&mut script, "document.body.getBoundingClientRect().top");
        assert!(top.contains("\"40\""), "{top}");
    }

    #[test]
    fn scripts_make_way_after_their_slice() {
        let mut script = empty_page();
        for _ in 0..3 {
            script.poll(None);
        }
        script.eval("var ran = 0; for (let i = 0; i < 50; i++) setTimeout(() => ran++, 0)");
        std::thread::sleep(Duration::from_millis(5));
        let hurry = Arc::new(AtomicBool::new(true));
        let mut slice = Slice {
            until: Instant::now() + Duration::from_secs(60),
            hurry: Arc::clone(&hurry),
            is_paused: false,
        };
        let ran = |script: &mut ScriptDocument| asked(script, "ran");
        script.set_slice(Some(slice.clone()));
        assert!(script.poll(None));
        assert!(ran(&mut script).contains("\"1\""));
        slice.is_paused = true;
        script.set_slice(Some(slice.clone()));
        script.poll(None);
        assert!(ran(&mut script).contains("\"1\""));
        slice.is_paused = false;
        hurry.store(false, Ordering::SeqCst);
        script.set_slice(Some(slice));
        assert!(script.poll(None));
        assert!(ran(&mut script).contains("\"50\""));
    }

    #[test]
    fn observers_report_what_shows_and_what_changes_size() {
        let markup = "<style>body { margin: 0 } #s { height: 100px; overflow: auto }</style>
            <body><div id=a style='height: 200px; width: 100px'></div>
            <div id=s><div style='height: 300px'></div><div id=b style='height: 50px'></div></div>
            <div style='height: 1000px'></div><div id=c style='height: 100px'></div>
            <div id=h style='display: none'></div></body>";
        let said = after_frames(
            markup,
            &[
                // Everything is reported once, with what shows of it.
                "const get = (id) => document.getElementById(id);
                 const seen = (records) => { for (const one of records) log.push(one.target.id + ':' + one.isIntersecting + ':' + one.intersectionRatio); };
                 const watcher = new IntersectionObserver(seen, { threshold: [0, 0.5, 1] });
                 for (const id of 'abch') watcher.observe(get(id));",
                // Inside a box that scrolls, and of the page.
                "get('s').scrollTop = 1000; log.push(get('s').getBoundingClientRect().top)",
                "scrollTo(0, 100)",
                "scrollTo(0, 1e5)",
                // Not again when it's far away or gone.
                "watcher.unobserve(get('a')); scrollTo(0, 0)",
                "watcher.disconnect(); scrollTo(0, 1e5)",
                // A margin counts from further away.
                "scrollTo(0, 0); const far = new IntersectionObserver(seen, { rootMargin: '0px 0px 200% 0px' }); far.observe(get('c'))",
                "far.disconnect(); log.push(far.rootMargin, far.thresholds, 'intersectionRatio' in IntersectionObserverEntry.prototype)",
                "const sizes = new ResizeObserver((records) => { for (const { target, contentRect, borderBoxSize } of records) log.push(target.id + ':' + contentRect.width + 'x' + contentRect.height + ':' + borderBoxSize[0].blockSize); });
                 sizes.observe(get('a')); sizes.observe(get('h'))",
                "get('a').style.width = '150px'",
                "get('a').style.color = 'red'",
                "get('a').style.boxSizing = 'border-box'; get('a').style.padding = '10px'",
                "get('h').style = 'width: 7px; height: 8px'",
                "sizes.disconnect(); get('a').style.width = '1px'",
            ],
        );
        let expected = [
            "a:true:1 b:false:0 c:false:0 h:false:0",
            "200 b:true:1",
            "a:true:0.5",
            "a:false:0 b:false:0 c:true:1",
            "b:true:1 c:false:0",
            "",
            "c:true:1",
            "0px 0px 200% 0px 0 true",
            "a:100x200:200",
            "a:150x200:200",
            "",
            "a:130x180:200",
            "h:7x8:8",
            "",
        ];
        for (index, (said, expected)) in said.iter().zip(expected).enumerate() {
            // What was thrown is shown in quotes.
            assert_eq!(said.split('"').nth(1), Some(expected), "step {index}");
        }
    }

    /// Functions that are called on the spot are compiled with the code around them, and those
    /// inside them wait for their first call. Neither may change what a script does.
    #[test]
    fn scripts_come_to_the_same_however_they_are_compiled() {
        for code in [
            "(function (a) { return a + 1; })(1) === 2",
            "((a) => a * 2)(4) === 8",
            "(function () { return this.a; }).call({ a: 3 }) === 3",
            "(function (a, b) { return a - b; }).apply(null, [9, 4]) === 5",
            "(function () { var f = function (n) { return n ? n + f(n - 1) : 0; }; return f; })()(4) === 10",
            "(function named(n) { return n ? named(n - 1) + 1 : 0; })(5) === 5",
            "[1, 2].map(function (n) { return n * 3; })[1] === 6",
            "!function () { return false; }()",
            "typeof (function () { return function () {}; })().prototype === 'object'",
            "(function () { return 1; }).call.name === 'call'",
            "new (function () { this.a = 6; })().a === 6",
            "((n) => { var a = 1; { function b() { return a + n; } } return b(); })(2) === 3",
            // A class shows its text like any function does, also one in a function that waits
            "(class {}).toString() === 'class {}'",
            "(() => { class A { b() { return 1; } } return String(A); })() === 'class A { b() { return 1; } }'",
            "String(class extends Array { constructor() { super(); } }) === 'class extends Array { constructor() { super(); } }'",
            "(() => { const f = () => () => class  B {}; return f()().toString(); })() === 'class  B {}'",
            // What the optimizer changes
            "(function () { return !0 + !1 + (1 + 2 * 3); })() === 8",
            "(function (a) { return a / 2; })(5) === 2.5",
            "(function (a) { return a ** 2 / 2; })(4) === 8",
            "(function (a) { return void 0 === a ? 1 + 1 + '' : a; })() === '2'",
            "(function () { return (1, 2, 3) && (null ?? 4); })() === 4",
        ] {
            let answer = answer(code);
            assert!(answer.contains("true"), "{code}: {answer}");
        }
    }

    /// Styles and layout are only worked out again after a change, so every kind of change has to
    /// count as one. Each is made after a question that brings the page up to date.
    #[test]
    fn styles_and_sizes_follow_every_change() {
        let page = "const body = document.body; body.innerHTML = `<style id=s>.a { width: 10px; }
            .w { width: 20px } #h { display: none; } .r i { color: rgb(1, 2, 3) }</style>
            <div id=d class=a style='height: 5px'></div><div id=h><i id=i>x</i></div>`;
            const [s, d, h, i] = ['s', 'd', 'h', 'i'].map((id) => document.getElementById(id));
            const width = () => getComputedStyle(d).width + ' ' + d.offsetWidth;
            const color = () => getComputedStyle(i).color;
            const before = [width(), width(), color(), color()].join();";
        for (change, question, expected) in [
            ("", "before", "10px 10,10px 10,rgb(0, 0, 0),rgb(0, 0, 0)"),
            ("d.className = 'w'", "width()", "20px 20"),
            ("d.classList.add('w')", "width()", "20px 20"),
            ("d.style.width = '30px'", "width()", "30px 30"),
            (
                "d.setAttribute('style', 'width: 31px')",
                "width()",
                "31px 31",
            ),
            ("s.textContent = '.a { width: 40px }'", "width()", "40px 40"),
            (
                "s.sheet.insertRule('#d { width: 50px }', 0)",
                "width()",
                "50px 50",
            ),
            (
                "s.sheet.deleteRule(0)",
                "getComputedStyle(d).width !== '10px'",
                "true",
            ),
            ("s.remove()", "getComputedStyle(d).width !== '10px'", "true"),
            (
                "s.sheet.disabled = true",
                "getComputedStyle(d).width !== '10px'",
                "true",
            ),
            (
                "s.media = 'print'",
                "getComputedStyle(d).width !== '10px'",
                "true",
            ),
            ("d.id = 'h'", "d.offsetWidth", "0"),
            ("d.remove()", "getComputedStyle(d).width", ""),
            (
                "d.hidden = true; d.style.display = 'none'",
                "d.offsetHeight",
                "0",
            ),
            ("h.className = 'r'", "color()", "rgb(1, 2, 3)"),
            ("i.style.color = 'red'", "color()", "rgb(255, 0, 0)"),
            ("h.style.color = 'blue'", "color()", "rgb(0, 0, 255)"),
            ("h.style.display = 'block'", "i.offsetWidth > 0", "true"),
            (
                "d.append('some text'); d.style.width = 'fit-content'",
                "d.offsetWidth > 12",
                "true",
            ),
            (
                "const n = document.createElement('style');
                 n.textContent = 'div { width: 60px !important }'; document.head.append(n)",
                "width()",
                "60px 60",
            ),
            (
                "const n = new CSSStyleSheet(); n.replaceSync('.a { width: 70px !important }');
                 document.adoptedStyleSheets = [n]",
                "width()",
                "70px 70",
            ),
        ] {
            let answer = answer(&format!(
                "(() => {{ {page} {change}; return {question}; }})()"
            ));
            assert!(
                answer.contains(expected),
                "{change}: {answer}, not {expected}"
            );
        }
    }

    #[test]
    fn what_a_parent_hides_is_not_in_view() {
        let markup = "<div id=never style='display:none'><p id=a>A</p></div>\
                      <div id=once><section><p id=b>B</p></section></div>";
        let said = after_frames(
            markup,
            &[
                "var get = (id) => document.getElementById(id);
                 var watcher = new IntersectionObserver((all) => {
                     for (const one of all) log.push(one.target.id + ':' + one.isIntersecting);
                 });
                 watcher.observe(get('a')); watcher.observe(get('b'));",
                "get('once').style.display = 'none'",
                "log.push(get('a').getClientRects().length + get('b').getClientRects().length)",
                "get('never').style.display = 'block'",
                "get('once').style.display = 'block'",
            ],
        );
        let wanted = ["a:false b:true", "b:false", "0", "a:true", "b:true"];
        for (said, wanted) in said.iter().zip(wanted) {
            assert!(
                said.contains(&format!("\"{wanted}\"")),
                "{said}, not {wanted}"
            );
        }
    }

    #[test]
    fn observers_hear_about_changed_text() {
        let code = "(() => {
            const text = document.createTextNode('a');
            const observer = new MutationObserver(() => {});
            observer.observe(text, { characterData: true });
            text.data = 'b';
            return observer.takeRecords().length === 1;
        })()";
        assert!(answer(code).contains("true"));
    }

    #[test]
    fn arrows_inside_arrows_keep_the_this_of_the_method() {
        for body in [
            "[1].map(t => (() => this.y)())[0]",
            "(() => () => () => this.y)()()()",
            "[1].map(t => { const n = () => [this.y]; return n()[0]; })[0]",
            "[1].map((t, i, all, y = (() => this.y)()) => y)[0]",
        ] {
            for owner in [
                "new (class { y = 5; x(e) { return BODY; } })()",
                "new (class { #y = 5; get y() { return this.#y; } x(e) { return BODY; } })()",
                "({ y: 5, x(e) { return BODY; } })",
                "({ y: 5, x: function (e) { return BODY; } })",
            ] {
                let owner = owner.replace("BODY", body);
                let answer = answer(&format!(
                    "(function () {{ return {owner}.x(1); }}).call({{ y: 'outside' }})"
                ));
                assert!(answer.contains("\"5\""), "{owner}: {answer}");
            }
        }
    }

    #[test]
    fn every_link_hears_once_that_its_styles_are_here() {
        let news = crate::bridge::Postman::styles("https://example.com/a.css", true);
        let step = |name: &str| {
            format!(
                "{{ const link = document.createElement('link'); \
                 link.onload = () => log.push('{name}'); link.rel = 'stylesheet'; \
                 link.href = 'https://example.com/a.css'; document.head.appendChild(link); \
                 __crust_deliver('x', {news}); }}"
            )
        };
        let said = after_frames(
            "<head></head><body></body>",
            &[&step("first"), &step("second")],
        );
        assert!(said[0].contains("\"first\""), "{said:?}");
        assert!(said[1].contains("\"second\""), "{said:?}");
    }

    /// Adding text can lengthen a string in place, and short strings can reuse an allocation.
    /// Neither may change a string that something else still holds, or a sum that isn't text.
    #[test]
    fn adding_text_keeps_every_earlier_string_as_it_was() {
        let code = r#"(() => {
            const grow = (n, part) => { let s = ''; for (let i = 0; i < n; i++) s += part; return s; };
            const out = [];
            let a = grow(100, 'ab'); const b = a; a += 'c'; out.push(b.length, a.length);
            let c = grow(100, 'ab'); const o = { k: c }; const arr = [c]; c += 'd';
            out.push(o.k.length, arr[0].length, c.length);
            let d = grow(100, 'ab'); const f = ((x) => () => x)(d); d += 'e';
            out.push(f().length, d.length);
            let e = grow(100, 'ab'); const pre = e.slice(0, 10); const mid = e.slice(50, 60); e += 'f';
            out.push(pre, mid, e.length);
            let g = grow(100, 'ab'); g += g; out.push(g.length, g.slice(398));
            let h = grow(60, '\u00e9'); h += '\u4e2d'; h += 'x'; out.push(h.length, h.slice(59), h.charCodeAt(60));
            let k = grow(100, 'ab'); const k2 = k; k = k + '!'; out.push(k2.length, k.length);
            let m = grow(100, 'ab'); m += 42; m += ''; m += undefined; m += null; m += 1.5;
            out.push(m.slice(200));
            let n = ''; for (let i = 0; i < 300; i++) n = n + i.toString(36); out.push(n.length, n.split('a').length);
            let p = grow(100, 'ab'); p += 'z'; const q = p.slice(0); p += 'y'; out.push(q.length, p.length, q.slice(199));
            // Short strings made and dropped in turn reuse allocations, and each keeps its own text.
            const kept = [];
            for (let round = 0; round < 40; round++) {
                const made = [];
                for (let i = 0; i < 20; i++) made.push((round * 20 + i).toString(36) + 'x'.repeat(i % 12));
                if (round % 2 === 0) kept.push(...made);
            }
            out.push(kept.length, kept[5], kept[kept.length - 1], kept.every((s, j) => {
                const i = j % 20; const n = (Math.floor(j / 20) * 2 * 20 + i).toString(36);
                return s === n + 'x'.repeat(i % 12);
            }));
            // Sums that aren't two strings keep their usual rules.
            out.push(1 + 2, 'a' + 1, 1 + 'a', true + 'x', null + 'y', [1, 2] + 'z', ({}) + 'w');
            out.push(grow(3, 'ab') + grow(2, 'cd'), 'x' + 9007199254740993n);
            return out.join('|');
        })()"#;
        let expected = "200|201|200|200|201|200|201|ababababab|ababababab|201|400|ab|62|\u{e9}\u{4e2d}x|20013|200|201|\
                        42undefinednull1.5|564|10|201|202|bz|400|5xxxxx|lnxxxxxxx|true|\
                        3|a1|1a|truex|nully|1,2z|[object Object]w|abababcdcd|x9007199254740993";
        let told = answer(code);
        assert_eq!(told.split('"').nth(1), Some(expected), "{told}");
    }

    #[test]
    fn typed_array_sort_respects_view_bounds_and_numeric_order() {
        let result = answer(
            r#"(() => {
            for (const T of [Int8Array, Uint8Array, Uint8ClampedArray, Int16Array, Uint16Array,
                             Int32Array, Uint32Array, BigInt64Array, BigUint64Array, Float32Array, Float64Array]) {
                const big = T === BigInt64Array || T === BigUint64Array;
                const values = big ? [7n, 9007199254740993n, -1n, 0n, 9007199254740992n, 7n]
                                   : [7, 256, -1, 0, 15, 2, 7, 2147483648, -2147483648];
                const all = new T([values[0], ...values, values[0]]);
                const part = all.subarray(1, all.length - 1);
                const before = all.join();
                const expected = Array.from(part).sort((a,b) => a < b ? -1 : a > b ? 1 : 0).join();
                const copy = part.toSorted();
                if (copy.buffer === all.buffer || copy.join() !== expected || all.join() !== before)
                    return 'copy ' + T.name;
                if (part.sort(undefined) !== part || all.join() !== '7,' + expected + ',7')
                    return 'view ' + T.name;
                if (new T(0).sort().length !== 0) return 'empty ' + T.name;
            }
            for (const T of [Float32Array, Float64Array]) {
                const a = new T([NaN, 0, Infinity, -0, -3.25, NaN, -Infinity]);
                for (const b of [a.toSorted(), a.sort()]) {
                    if (b.join() !== '-Infinity,-3.25,0,0,Infinity,NaN,NaN' ||
                        !Object.is(b[2], -0) || !Object.is(b[3], 0)) return 'floats';
                }
            }
            const a = new Int32Array([2, 1, 3]);
            if (a.toSorted((a,b) => b-a).join() !== '3,2,1') return 'comparator';
            try { a.sort(() => { throw 42; }); return 'no throw'; }
            catch (e) { if (e !== 42 || a.join() !== '2,1,3') return 'throw'; }
            const buf = new ArrayBuffer(9, {maxByteLength: 16});
            const tail = new Uint16Array(buf, 2);
            tail.set([10, 2, 8]);
            new Uint8Array(buf)[8] = 123;
            if (tail.sort().join() !== '2,8,10' || new Uint8Array(buf)[8] !== 123) return 'tail';
            return 'ok';
        })()"#,
        );
        assert_eq!(result.split('"').nth(1), Some("ok"), "{result}");
    }

    #[test]
    fn compiled_fills_keep_their_operands() {
        let result = answer(
            r#"(() => {
                function fill(a,b) {
                    for (let i = 0; i < 60000; i++) a[i] = 1;
                    for (let i = 0; i < 60000; i++) b[i] = i ^ 12345;
                }
                const a = new Uint8Array(60000), b = new Int32Array(60000);
                fill(a,b);
                let bad = 0;
                for (let i = 0; i < 60000; i++) if (a[i] !== 1 || b[i] !== (i ^ 12345)) bad++;
                const one = {}, two = {};
                const list = [one, one, two, two, 0, -0, NaN, '', 0n, Symbol()];
                let previous;
                for (let i = 0; i < 10000; i++) {
                    const current = list[i % list.length];
                    if (i && !Object.is(previous, list[(i - 1) % list.length])) bad++;
                    previous = current;
                }
                return bad;
            })()"#,
        );
        assert_eq!(result.split('"').nth(1), Some("0"), "{result}");
    }

    #[test]
    fn integer_stores_switch_receivers_and_preserve_setters() {
        let result = answer(
            r#"(() => {
                'use strict';
                const bytes = new Uint8Array(4);
                const dense = [0, 0, 0, 0];
                let calls = 0, last = 0;
                const proxy = new Proxy({}, {
                    set(o, k, v) { calls++; last = v; o[k] = v; return true; }
                });
                const targets = [bytes, dense, proxy];
                for (let i = 0; i < 30000; i++) {
                    const target = targets[i % 3];
                    target[(i & 3) - 1] = i + 1;
                }
                if (calls !== 10000 || last !== 30000 || proxy[-1] !== 29997) return 'proxy';
                if (dense[-1] !== 29993 || dense[0] !== 29990 || dense[2] !== 29996) return 'dense';
                if (bytes[0] !== (29998 & 255) || bytes[2] !== (29992 & 255)) return 'bytes';
                const frozen = Object.freeze([0]);
                let stopped = -1;
                try {
                    for (let i = 0; i < 20000; i++) {
                        const target = i === 19000 ? frozen : bytes;
                        stopped = i;
                        target[0] = i;
                    }
                } catch (e) {
                    if (e instanceof TypeError && stopped === 19000) return 'ok';
                }
                return 'exception';
            })()"#,
        );
        assert_eq!(result.split('"').nth(1), Some("ok"), "{result}");
    }

    #[test]
    fn typed_array_loops_keep_numeric_conversions_and_bounds() {
        let result = answer(
            r#"(() => {
            const large = new DataView(new ArrayBuffer(4));
            large.setInt8(0, 1e20);
            large.setUint8(1, 1e20);
            large.setInt16(2, 1e20);
            if (large.getUint32(0) !== 0) return 'large integer';
            large.setUint16(0, 1e20);
            if (large.getUint16(0) !== 0) return 'large unsigned';
            const values = [-257, -1, 0, 255, 256, 65535, 65537, -2147483648, 2147483647,
                            4294967295, -1.75, 2.5, 3.5, 1e20, NaN, Infinity, -0];
            for (const T of [Int8Array, Uint8Array, Uint8ClampedArray, Int16Array, Uint16Array,
                             Int32Array, Uint32Array, Float32Array, Float64Array]) {
                const a = new T(values.length + 2);
                a.fill(42);
                const view = a.subarray(1, a.length - 1);
                for (let i = 0; i < 6000; i++) {
                    const k = i % values.length;
                    view[k] = values[k];
                    view[view.length] = 0;
                }
                if (a[0] !== 42 || a[a.length-1] !== 42) return 'guard ' + T.name;
                const data = new DataView(new ArrayBuffer(8));
                const kind = T.name.replace('Array', '');
                for (let k = 0; k < values.length; k++) {
                    let expected;
                    if (T === Uint8ClampedArray) {
                        expected = [0,0,0,255,255,255,255,0,255,255,0,2,4,255,0,255,0][k];
                    } else {
                        data['set'+kind](0, values[k]);
                        expected = data['get'+kind](0);
                    }
                    if (!Object.is(view[k], expected)) return T.name + ' at ' + k;
                }
            }
            const buf = new ArrayBuffer(12, {maxByteLength:32});
            const fixed = new Uint32Array(buf, 4, 2);
            const tracking = new Uint32Array(buf, 4);
            function write(view) {
                let count = 0;
                for (let i = 0; i < 1000; i++) {
                    const k = i & 1;
                    view[k] = -1;
                    if (view[k] === 4294967295) count++;
                }
                return count;
            }
            if (write(fixed) !== 1000) return 'initial';
            buf.resize(9);
            if (write(fixed) !== 0 || write(tracking) !== 500) return 'partial';
            buf.resize(16);
            if (write(fixed) !== 1000) return 'regrown';
            buf.transfer();
            if (write(tracking) !== 0) return 'detached';
            const shared = new SharedArrayBuffer(8);
            if (write(new Uint32Array(shared)) !== 1000 || new Int8Array(shared)[1] !== -1)
                return 'shared';
            const clamped = new Uint8ClampedArray(new Float64Array([-1.5, 2.5, 3.5, 256]));
            if (clamped.join() !== '0,2,4,255') return 'copy';
            let calls = 0;
            clamped[99] = {valueOf(){ calls++; return 9; }};
            if (calls !== 1) return 'conversion';
            try { new BigInt64Array(1)[0] = 1; return 'number accepted'; }
            catch (e) { if (!(e instanceof TypeError)) return 'wrong error'; }
            return 'ok';
        })()"#,
        );
        assert_eq!(result.split('"').nth(1), Some("ok"), "{result}");
    }

    /// Sorting has short cuts for the default order of plain values and for comparators that
    /// subtract one numeric property. They must give what the steps of the specification give:
    /// stable order, undefined last, holes last, and the same when a comparator or a conversion
    /// runs script, throws, or the array or its prototypes are unusual.
    #[test]
    fn sorting_keeps_the_rules_of_the_specification() {
        let code = r#"(() => {
const out = [];
const show = (a) => JSON.stringify(Array.from({length: a.length}, (_, i) => i in a ? a[i] : '<hole>'), (k, v) => typeof v === 'number' && v === 0 && 1 / v < 0 ? '-0' : (typeof v === 'number' && Number.isNaN(v) ? 'NaN' : v));
const order = (a) => a.map((o) => o.i).join(',');
const mk = (n, seed) => { const a = []; let x = seed; for (let i = 0; i < n; i++) { x = (x * 1103515245 + 12345) % 2147483648; a.push({x: x % 97, i: i}); } return a; };
let a = [10, 9, 1, 100, 2, 20, 3, -5, -50, 0.5, 0.25, 1e21, 1e-7, NaN, Infinity, -Infinity]; a.sort(); out.push(show(a));
a = [0, -0, 0, -0, 1, -1, -0]; a.sort(); out.push(a.map((x) => x === 0 ? (1 / x < 0 ? '-0' : '+0') : String(x)).join(','));
a = [3, undefined, 1, undefined, 2]; a.sort(); out.push(show(a));
a = [3, , 1, undefined, , 2]; a.sort(); out.push(show(a) + a.length + (4 in a) + (5 in a));
a = ['b', 2, '10', 1, 'a', true, null, false, 'B', '', 'undefined', 'null']; a.sort(); out.push(show(a));
a = []; for (let i = 0; i < 3000; i++) a.push(['b', 'a', 'c'][i % 3] + '#' + i); a.sort();
let ok = true; for (let j = 1; j < a.length; j++) { if (a[j][0] < a[j-1][0]) ok = false; if (a[j][0] === a[j-1][0] && +a[j].slice(2) < +a[j-1].slice(2)) ok = false; } out.push(ok);
a = []; for (let i = 0; i < 3000; i++) a.push({k: i % 5, i: i}); a.sort((p, q) => p.k - q.k);
ok = true; for (let j = 1; j < a.length; j++) { if (a[j].k < a[j-1].k || (a[j].k === a[j-1].k && a[j].i < a[j-1].i)) ok = false; } out.push(ok);
a = mk(3000, 1); a.sort((p, q) => q.x - p.x);
ok = true; for (let j = 1; j < a.length; j++) { if (a[j].x > a[j-1].x || (a[j].x === a[j-1].x && a[j].i < a[j-1].i)) ok = false; } out.push(ok);
let n = 0; a = [{toString() { n++; return 'c'; }}, {toString() { n++; return 'a'; }}, {toString() { n++; return 'b'; }}]; a.sort(); out.push(a.map(String).join('') + n);
a = [{valueOf() { return 3; }}, {valueOf() { return 1; }}, {valueOf() { return 2; }}]; a.sort(); out.push(a.map((o) => o.valueOf()).join(''));
a = [3, 1, 2]; const o = {toString() { a.push(9); return '0'; }}; a.push(o); a.sort(); out.push(show(a));
let calls = 0; Object.defineProperty(Array.prototype, 1, {get() { calls++; return 0; }, set(v) { calls += 100; Object.defineProperty(this, 1, {value: v, writable: true, configurable: true, enumerable: true}); }, configurable: true});
a = [3, 1, 2]; a.sort(); out.push(show(a) + calls); delete Array.prototype[1];
calls = 0; Object.defineProperty(Object.prototype, 0, {get() { calls++; return 'zz'; }, configurable: true});
a = [3, , 2]; a.sort(); out.push(show(a) + calls + a.length); delete Object.prototype[0];
let like = {0: 'b', 1: 'a', 2: 'c', length: 3}; Array.prototype.sort.call(like); out.push(like[0] + like[1] + like[2]);
like = {0: 3, 2: 1, length: 4}; Array.prototype.sort.call(like); out.push(show([like[0], like[1], like[2], like[3]]) + (1 in like) + (3 in like));
try { [Symbol('a'), 1].sort(); out.push('nothrown'); } catch (e) { out.push('thrown' + (e instanceof TypeError)); }
a = Object.freeze([3, 1, 2]); try { a.sort(); out.push('nothrown'); } catch (e) { out.push('thrown' + show(a)); }
a = Object.seal([3, 1, 2]); a.sort(); out.push(show(a));
a = [3, 1, 2]; Object.defineProperty(a, 0, {writable: false}); try { a.sort(); out.push('nothrown'); } catch (e) { out.push('thrown' + show(a)); }
a = [5, 3, 9]; a[100] = 1; a.sort(); out.push(Object.keys(a).join(',') + a.length + a[0] + a[1] + a[2] + a[3]);
a = mk(500, 2); for (let i = 0; i < 500; i += 7) delete a[i].x; a.sort((p, q) => p.x - q.x); out.push(order(a).length + ':' + a.map((o) => o.x).slice(0, 8).join(','));
a = mk(500, 2); for (let i = 0; i < 500; i += 7) a[i].x = NaN; a.sort((p, q) => p.x - q.x); out.push(order(a).slice(0, 60));
a = mk(500, 2); for (let i = 0; i < 500; i += 3) a[i].x = String(a[i].x); a.sort((p, q) => p.x - q.x); out.push(order(a).slice(0, 60));
a = mk(500, 2); const proto = {x: 5}; for (let i = 0; i < 500; i += 4) { const q = Object.create(proto); q.i = a[i].i; a[i] = q; } a.sort((p, q) => p.x - q.x); out.push(order(a).slice(0, 60));
a = mk(500, 2); for (let i = 0; i < 500; i += 4) { const v = a[i].x; const q = {i: a[i].i, _x: v}; Object.defineProperty(q, 'x', {get() { return this._x; }, enumerable: true}); a[i] = q; } a.sort((p, q) => p.x - q.x); out.push(order(a).slice(0, 60));
a = mk(500, 2); a.sort((p, q) => { p.x = p.x + 1; return p.x - q.x; }); out.push(order(a).slice(0, 60) + ':' + a.map((o) => o.x).slice(0, 8).join(','));
a = mk(300, 3); a[10] = undefined; try { a.sort((p, q) => p.x - q.x); out.push('nothrown'); } catch (e) { out.push('thrown' + order(a).slice(0, 40)); }
a = mk(300, 3); a[10] = null; try { a.sort((p, q) => p.x - q.x); out.push('nothrown'); } catch (e) { out.push('thrown'); }
a = mk(300, 3); a.length = 400; a.sort((p, q) => p.x - q.x); out.push(a.length + ':' + Object.keys(a).length + ':' + (399 in a));
a = mk(300, 4); Object.freeze(a); try { a.sort((p, q) => p.x - q.x); out.push('nothrown'); } catch (e) { out.push('thrown'); }
try { a = mk(300, 5); cnt = 0; a.sort((p, q) => { cnt++; if (cnt === 50) throw new RangeError('stop'); return p.x - q.x; }); out.push('nothrown'); } catch (e) { out.push(e.message + cnt + a.length); }
a = mk(300, 6); a.sort((p, q) => p.x - q.x); let s = 0; for (let i = 0; i < a.length; i++) s = (s * 31 + a[i].i) % 1000000007; out.push(s);
a = mk(300, 6); for (let i = 0; i < 300; i += 2) a[i].x = (i % 4 === 0) ? -0 : 0; a.sort((p, q) => p.x - q.x); s = 0; for (let i = 0; i < a.length; i++) s = (s * 31 + a[i].i) % 1000000007; out.push(s);
a = []; for (let i = 0; i < 2000; i++) a.push(String.fromCharCode(0x4e00 + (i * 7919) % 500) + (i % 13)); a.sort(); out.push(a[0] + a[1] + a[999] + a[1999]);
return out.join('|');
})()"#;
        let expected = r#"[-5,-50,null,0.25,0.5,1,10,100,1e+21,1e-7,2,20,3,9,null,"NaN"]|-1,+0,-0,+0,-0,-0,1|[1,2,3,null,null]|[1,2,3,null,"<hole>","<hole>"]6falsefalse|["",1,"10",2,"B","a","b",false,null,"null",true,"undefined"]|false|true|true|abc9|312|[{},1,2,3,9,9,9]|[1,2,3]0|[2,3,"<hole>"]13|abc|[1,3,null,null]truefalse|throwntrue|thrown[3,1,2]|[1,2,3]|thrown[3,1,2]|0,1,2,31011359|1889:,1,1,2,2,2,3,3|0,26,494,111,160,236,109,486,405,114,409,68,277,284,201,55,6|175,274,363,498,17,26,123,130,206,307,320,494,21,47,111,160,|175,274,363,498,17,26,123,130,206,307,494,21,47,111,385,413,|175,274,363,498,17,26,123,130,206,307,320,494,21,47,111,160,|26,385,387,17,21,206,307,306,8,109,111,123,125,130,114,14,16:5,6,7,8,9,10,10,10|nothrown|thrown|400:300:false|thrown|stop50300|864816942|569346072|一0一12仹6俳9"#;
        let told = answer(code);
        let inner = told.split_once(": \"").and_then(|(_, rest)| {
            rest.rsplit_once('"')
                .map(|(body, _)| body.lines().next().unwrap_or(body).replace("\\\"", "\""))
        });
        assert_eq!(inner.as_deref(), Some(expected), "{told}");
    }

    #[test]
    fn latin1_searches_keep_their_rules_when_texts_change() {
        // The engine remembers whether the last Latin-1 text was ASCII, so searching
        // different texts one after another must still read each one correctly.
        let code = r#"(() => {
            var out = [];
            var ascii = ''; for (var i = 0; i < 300; i++) ascii += 'id=' + i + ';';
            var re = /id=(\d+);/g;
            var count = 0, sum = 0, m;
            while ((m = re.exec(ascii)) !== null) { count++; sum += Number(m[1]); }
            out.push(count, sum, re.lastIndex);
            var latin = 'caf\u00e9 CAF\u00c9 caf\u00e9';
            out.push(latin.match(/caf\u00e9/g).length, latin.match(/CAF\u00c9/gi).length, latin.match(/caf\u00e9/gi).length);
            out.push(/\u00e9/i.test('\u00c9'), /\u00c9/.exec(latin).index, /[\u00e0-\u00ff]+/g.exec('ab\u00e9\u00e8cd').index);
            var wide = ascii + '\u0100';
            re.lastIndex = 0; count = 0;
            while (re.exec(wide) !== null) count++;
            out.push(count);
            re.lastIndex = 0; count = 0;
            while (re.exec(ascii) !== null) count++;
            out.push(count);
            var part = latin.slice(5);
            out.push(part, /caf/.exec(part).index, /^CAF/i.test(part));
            var same = ascii.slice(0);
            re.lastIndex = 0; count = 0;
            while (re.exec(same) !== null) count++;
            out.push(count);
            out.push('a\u00e9b'.replace(/\u00e9/, '-'), '\u00c9'.toLowerCase() === '\u00e9');
            var sticky = /id=1;/y; sticky.lastIndex = ascii.indexOf('id=1;');
            out.push(sticky.test(ascii), sticky.lastIndex);
            out.push(/\u{1f600}/u.test('x\ud83d\ude00'), /b.c/su.test('b\u00e9c'));
            return out.join('|');
        })()"#;
        let said = answer(code);
        let wanted = "300|44850|0|2|3|3|true|8|2|300|300|CAF\u{c9} caf\u{e9}|5|true|300|a-b|true|true|10|true|true";
        assert!(said.contains(wanted), "{said}, not {wanted}");
    }
}
