//! Turns an address into a page that can be shown and used.

use crate::bridge::{Mail, Mailbox, Wish};
use crate::internal;
use crate::net::{Failure, Net, Parts, Reply, Scripts, USER_AGENT, is_html, is_web, same_site};
use crate::settings::Store;
use crate::shelf::Shelves;
use crate::shields;
use blitz_dom::{
    BaseDocument, DocGuard, DocGuardMut, Document, DocumentConfig, FontContext, LocalName,
    Namespace, NodeId, QualName, StyleThreading, UserAgentStylesheet,
};
use blitz_html::HtmlProvider;
use blitz_traits::events::{UiEvent, UiEventData};
use blitz_traits::navigation::{NavigationOptions, NavigationProvider, NavigationTarget};
use blitz_traits::net::{Body, Method, Request, Url};
use blitz_traits::shell::{ClipboardError, ShellProvider, Viewport};
use blitz_vibey_script::ScriptDocument;
use dioxus_native::SubDocumentAttr;
use dioxus_native::winit::cursor::CursorIcon;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::task::Context;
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
    include_str!("web/kinds.js"),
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
/// Pages run in Crust's own window, so a script that never ends has to be cut off.
const MOST_LOOPS: u64 = 50_000_000;
/// How deeply calls can nest, about the same as in Chrome. All of them together need
/// up to 21 MB of the stack, which `build.rs` and `worker.rs` make big enough.
const MOST_CALLS: usize = 10_000;
/// How many values those calls can keep on the script engine's own stack.
const MOST_VALUES: usize = 1 << 20;
/// What one site may save, in bytes.
const MOST_SAVED: usize = 10_000_000;
/// How much a page may allocate before it collects its garbage when it has nothing to do.
const IDLE_GARBAGE: usize = 1 << 20;

/// How long after a click or a key a page may open another tab.
const CLICK_LASTS: Duration = Duration::from_secs(3);

/// What a page asks the window to do.
pub enum Order {
    Open {
        from: Url,
        options: NavigationOptions,
        /// Take the place of this page, instead of coming after it.
        replace: bool,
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

    pub fn take_hides(&self, tab: u64) -> Vec<String> {
        let mut map = self.pending_hide.lock().expect("no panics while held");
        map.remove(&tab).unwrap_or_default()
    }
}

/// Takes orders from the page in a tab to the window.
#[derive(Clone)]
pub struct Orders(pub UnboundedSender<(u64, Order)>);

/// What a page needs from the window around it.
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

/// What a page may do with the window: everything but running it.
struct PageShell {
    window: Arc<dyn ShellProvider>,
    /// The round in which it last asked for a new picture.
    asked: AtomicU64,
}

/// Counts how often the window has looked at what it was asked for.
static ROUND: AtomicU64 = AtomicU64::new(1);

/// Lets pages ask for a new picture again.
pub fn new_round() {
    ROUND.fetch_add(1, Ordering::SeqCst);
}

impl ShellProvider for PageShell {
    fn request_redraw(&self) {
        // Scripts change pages thousands of times in a row. The first time is enough.
        let round = ROUND.load(Ordering::SeqCst);
        if self.asked.swap(round, Ordering::SeqCst) != round {
            self.window.request_redraw();
        }
    }

    fn set_cursor(&self, icon: Option<CursorIcon>) {
        self.window.set_cursor(icon);
    }

    fn set_ime_enabled(&self, is_enabled: bool) {
        self.window.set_ime_enabled(is_enabled);
    }

    fn set_ime_cursor_area(&self, x: f32, y: f32, width: f32, height: f32) {
        self.window.set_ime_cursor_area(x, y, width, height);
    }

    fn request_clipboard_text(&self) -> Result<(), ClipboardError> {
        self.window.request_clipboard_text()
    }

    fn set_clipboard_text(&self, text: String) -> Result<(), ClipboardError> {
        self.window.set_clipboard_text(text)
    }
}

/// Follows links. It knows its own page, so a page can't pass for another one.
struct Links {
    orders: Orders,
    tab: u64,
    page: Url,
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
            },
        ));
    }
}

pub struct Loaded {
    pub document: SubDocumentAttr,
    pub title: String,
    pub icon: Option<Url>,
    pub url: Url,
    /// False if this is Crust explaining why the page couldn't be opened.
    pub worked: bool,
}

pub async fn load(request: Request, from: Option<Url>, around: Surroundings) -> Loaded {
    let asked = request.url.clone();
    if asked.scheme() == "crust" {
        // Defense-in-depth: never let an external web/file origin navigate to internal `crust:` pages.
        if from.as_ref().is_some_and(|u| u.scheme() != "crust") {
            return build(
                asked,
                &message("Blocked", "Web pages cannot open internal Crust pages."),
                false,
                around,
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
        if reply.chrome_changed {
            let _ = around.orders.0.send((around.tab, Order::RefreshChrome));
        }
        let target_url = reply
            .canonical_url
            .and_then(|u| Url::parse(&u).ok())
            .unwrap_or(asked);
        return build(target_url, &reply.html, true, around).await;
    }
    match around.net.visit(request, from).await {
        Ok(reply) => build(reply.url.clone(), &as_html(&reply), true, around).await,
        Err(error) => build(asked.clone(), &problem(&asked, &error), false, around).await,
    }
}

async fn build(url: Url, html: &str, worked: bool, around: Surroundings) -> Loaded {
    let Surroundings {
        net,
        picker,
        fonts,
        view,
        shell,
        orders,
        tab,
        turn,
        ..
    } = around;
    let links = Links {
        orders: orders.clone(),
        tab,
        page: url.clone(),
    };
    let mailbox = Mailbox::new(fonts.clone());
    let parts = Parts::new(
        Arc::clone(&net),
        Some(url.clone()),
        Some(mailbox.postman.clone()),
    );
    let shell: Arc<dyn ShellProvider> = Arc::new(PageShell {
        window: shell,
        asked: AtomicU64::new(0),
    });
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
        shell_provider: Some(Arc::clone(&shell)),
        html_parser_provider: Some(Arc::new(HtmlProvider)),
        font_ctx: Some(fonts),
        ua_stylesheets,
        style_threading: StyleThreading::Parallel,
        ..Default::default()
    };
    let script = ScriptDocument::from_markup(html, config);

    let policy = net.shields.effective_for_url(&url);
    let block_scripts = is_web(&url) && policy.should_block_scripts();
    let mut ready = HashMap::new();
    if block_scripts {
        for address in script.external_script_urls() {
            if net
                .shields
                .check_request(&address, &url, "script", same_site(&url, &address))
                .is_some()
            {
                net.notify_blocked();
            }
        }
    } else {
        // All at once: the page's scripts have to run in order, but not load in order.
        let mut loading = Vec::new();
        for address in script.external_script_urls() {
            let (net, page) = (Arc::clone(&net), url.clone());
            loading.push(tokio::spawn(async move {
                let request = Request::get(address.clone());
                let reply = net.part(request, Some(page), "script").await;
                reply.ok().map(|reply| (address, reply.text()))
            }));
        }
        for script in loading {
            ready.extend(script.await.ok().flatten());
        }
    }

    let site = url.origin().ascii_serialization();
    let saved = net.saved_by(&site);
    let scripts = Scripts {
        net: Arc::clone(&net),
        page: url.clone(),
        ready: RefCell::new(ready),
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
    if !block_scripts {
        script.execute_scripts();
    }

    let mut page = Page {
        script,
        shell,
        net,
        picker,
        highlighted: None,
        site,
        url: url.clone(),
        mailbox,
        deliver_token,
        clicked: None,
        title: String::new(),
        orders,
        tab,
        turn,
    };
    page.title = page.current_title();
    page.grant_wishes();
    page.report_errors();
    let icon = page.inner().favicon_url();
    Loaded {
        title: page.title.clone(),
        // Some pages have an empty icon, so that browsers don't ask for one.
        icon: icon
            .and_then(|icon| url.join(&icon).ok())
            .filter(|icon| icon.scheme() != "data" || !icon.path().ends_with(',')),
        url,
        worked,
        document: SubDocumentAttr::new(page),
    }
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
/// private `deliver_token` so untrusted page scripts cannot forge messages.
pub fn deliver(mailbox: &mut Mailbox, script: &mut ScriptDocument, deliver_token: &str) -> bool {
    let mut any = false;
    let tok_js = json_for_js(&Value::String(deliver_token.to_owned()));
    while let Some(mail) = mailbox.next() {
        any = true;
        let message = match mail {
            Mail::Say(message) => message,
            Mail::Run { id, code } => {
                script.eval(&format!(
                    "__crust_deliver({tok_js},{{id:{id},starts:true}})"
                ));
                script.eval(&code);
                json!({ "id": id, "ran": true })
            }
        };
        let msg_js = json_for_js(&message);
        script.eval(&format!("__crust_deliver({tok_js},{msg_js})"));
    }
    any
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
struct Page {
    script: ScriptDocument,
    shell: Arc<dyn ShellProvider>,
    net: Arc<Net>,
    picker: Arc<Picker>,
    highlighted: Option<NodeId>,
    site: String,
    url: Url,
    mailbox: Mailbox,
    deliver_token: String,
    /// When someone last clicked or typed in the page.
    clicked: Option<Instant>,
    title: String,
    orders: Orders,
    tab: u64,
    turn: u64,
}

impl Page {
    fn current_title(&self) -> String {
        let document = self.inner();
        // Drawings have titles too, so any title won't do.
        let title = document.query_selector("head title").ok().flatten();
        let title = title.and_then(|id| document.get_node(id));
        let title = title.map(|node| node.text_content());
        let words = title.unwrap_or_default();
        words.split_whitespace().collect::<Vec<_>>().join(" ")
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
                    self.net.save_for(&self.site, text);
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
                }
            }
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
        // This only fails while Crust is closing.
        let _ = self.orders.0.send((self.tab, order));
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

    /// What puts the page in its tab gives it the window's own shell, which knows no rounds.
    fn keep_shell(&mut self) {
        let mut document = self.script.inner_mut();
        if !Arc::ptr_eq(&document.shell_provider, &self.shell) {
            document.set_shell_provider(Arc::clone(&self.shell));
        }
    }

    fn after_scripts(&mut self) {
        self.grant_wishes();
        self.report_errors();
        let title = self.current_title();
        if title != self.title {
            self.title.clone_from(&title);
            let turn = self.turn;
            let _ = self
                .orders
                .0
                .send((self.tab, Order::Rename { turn, title }));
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
                            let _ = self
                                .orders
                                .0
                                .send((self.tab, Order::PickerHover { selector, label }));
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
                        let _ = self.orders.0.send((
                            self.tab,
                            Order::PickerPicked {
                                host,
                                selector,
                                label,
                            },
                        ));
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
        self.keep_shell();
        blitz_dom::node::forget_unused_pixels();
        let ran = deliver(&mut self.mailbox, &mut self.script, &self.deliver_token)
            | self.script.poll(context);
        if ran {
            self.after_scripts();
        } else if !changed {
            // Without this, garbage left by page load stays until enough new allocations happen.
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
        ] {
            let answer = answer(code);
            assert!(answer.contains("true"), "{code}: {answer}");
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
}
