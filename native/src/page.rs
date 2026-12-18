//! Turns an address into a page that can be shown and used.

use crate::address::{BOOKMARKS, HISTORY, NEW_TAB};
use crate::bridge::{Mail, Mailbox, Wish};
use crate::net::{Failure, Net, Parts, Reply, Scripts, USER_AGENT, is_html, is_web};
use crate::shelf::{Entry, Shelves};
use blitz_dom::{
    DocGuard, DocGuardMut, Document, DocumentConfig, FontContext, StyleThreading,
    UserAgentStylesheet,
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
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::Context;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedSender;

/// Browser features the script engine doesn't have yet. One function around
/// them all, so pages can't reach what they share.
const WEB: &str = concat!(
    "(() => { \"use strict\";\n",
    include_str!("web/start.js"),
    include_str!("web/events.js"),
    include_str!("web/nodes.js"),
    include_str!("web/elements.js"),
    include_str!("web/shadow.js"),
    include_str!("web/requests.js"),
    include_str!("web/browser.js"),
    include_str!("web/crypto.js"),
    include_str!("web/wasm.js"),
    include_str!("web/worker.js"),
    include_str!("web/database.js"),
    include_str!("web/canvas.js"),
    include_str!("web/media.js"),
    "})();",
);
/// Pages run in Crust's own window, so a script that never ends has to be cut off.
const MOST_LOOPS: u64 = 50_000_000;
/// What one site may save, in bytes.
const MOST_SAVED: usize = 10_000_000;

/// How long after a click or a key a page may open another tab.
const CLICK_LASTS: Duration = Duration::from_secs(3);

const HOME: &str = include_str!("home.html");
const LOGO: &str = include_str!("../../assets/brand/crust.svg");
/// How many bookmarks fit nicely on the new tab page.
const HOME_BOOKMARKS: usize = 12;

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
}

/// Takes orders from the page in a tab to the window.
#[derive(Clone)]
pub struct Orders(pub UnboundedSender<(u64, Order)>);

/// What a page needs from the window around it.
pub struct Surroundings {
    pub net: Arc<Net>,
    pub shelves: Arc<Shelves>,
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
        let html = own_page(asked.as_str(), &around.shelves);
        return build(asked, &html, true, around).await;
    }
    match around.net.visit(request, from).await {
        Ok(reply) => build(reply.url.clone(), &as_html(&reply), true, around).await,
        Err(error) => build(asked.clone(), &problem(&asked, &error), false, around).await,
    }
}

async fn build(url: Url, html: &str, worked: bool, around: Surroundings) -> Loaded {
    let Surroundings {
        net,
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
    let mailbox = Mailbox::new();
    let parts = Parts {
        net: Arc::clone(&net),
        page: Some(url.clone()),
        postman: Some(mailbox.postman.clone()),
    };
    let shell: Arc<dyn ShellProvider> = Arc::new(PageShell {
        window: shell,
        asked: AtomicU64::new(0),
    });
    let config = DocumentConfig {
        viewport: Some(view),
        base_url: Some(url.to_string()),
        net_provider: Some(Arc::new(parts)),
        navigation_provider: Some(Arc::new(links)),
        shell_provider: Some(Arc::clone(&shell)),
        html_parser_provider: Some(Arc::new(HtmlProvider)),
        font_ctx: Some(fonts),
        ua_stylesheets: vec![
            UserAgentStylesheet::default_sheet(),
            UserAgentStylesheet::parse(include_str!("web/page.css")),
            UserAgentStylesheet::parse(&net.hiding_rules(&url)),
        ],
        style_threading: StyleThreading::Parallel,
        ..Default::default()
    };
    let script = ScriptDocument::from_markup(html, config);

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
    let mut ready = HashMap::new();
    for script in loading {
        ready.extend(script.await.ok().flatten());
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
    let about = json!({ "saved": serde_json::from_str::<Value>(&saved).unwrap_or_default(), "web": is_web(&url),
        "site": is_web(&url).then_some(&site), "album": mailbox.postman.album.0 });
    prepare(&mut script, &about, MOST_LOOPS);
    script.execute_scripts();

    let mut page = Page {
        script,
        shell,
        net,
        site,
        url: url.clone(),
        mailbox,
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
        icon: icon.and_then(|icon| url.join(&icon).ok()),
        url,
        worked,
        document: SubDocumentAttr::new(page),
    }
}

/// Adds what the script engine lacks. `about` tells `web/` where it runs.
pub fn prepare(script: &mut ScriptDocument, about: &Value, most_loops: u64) {
    script
        .runtime_limits_mut()
        .set_loop_iteration_limit(most_loops);
    script.eval(&format!(
        "globalThis.__crust = {{ ...{about}, agent: '{USER_AGENT}' }};\
         addEventListener('error', (event) => {{\
            if (globalThis.__crust) __crust.nativeEvent ??= Object.getPrototypeOf(event);\
         }});"
    ));
    // The engine only shows what its events are made of when something happens.
    script.eval("throw 'hello'");
    let _ = script.take_js_errors();
    script.eval(WEB);
}

/// Gives scripts what they were waiting for.
pub fn deliver(mailbox: &mut Mailbox, script: &mut ScriptDocument) -> bool {
    let mut any = false;
    while let Some(mail) = mailbox.next() {
        any = true;
        let message = match mail {
            Mail::Say(message) => message,
            Mail::Run { id, code } => {
                script.eval(&format!("__crust_deliver({{id:{id},starts:true}})"));
                script.eval(&code);
                json!({ "id": id, "ran": true })
            }
        };
        script.eval(&format!("__crust_deliver({message})"));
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
    site: String,
    url: Url,
    mailbox: Mailbox,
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
        self.keep_shell();
        blitz_dom::node::forget_unused_pixels();
        let ran = deliver(&mut self.mailbox, &mut self.script) | self.script.poll(context);
        if ran {
            self.after_scripts();
        }
        ran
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

fn own_page(address: &str, shelves: &Shelves) -> String {
    match address {
        NEW_TAB => {
            let bookmarks = shelves.bookmarks();
            let links = bookmarks.iter().take(HOME_BOOKMARKS).map(link);
            HOME.replace("{logo}", LOGO)
                .replace("{bookmarks}", &links.collect::<String>())
        }
        HISTORY => list("History", &shelves.visits()),
        BOOKMARKS => list("Bookmarks", &shelves.bookmarks()),
        _ => message("Crust has no page with that name", address),
    }
}

fn link(entry: &Entry) -> String {
    let name = match entry.title.trim() {
        "" => &entry.url,
        title => title,
    };
    format!("<a href='{}'>{}</a>", escape(&entry.url), escape(name))
}

fn list(title: &str, entries: &[Entry]) -> String {
    let rows = entries.iter().map(|entry| {
        let address = escape(&entry.url);
        format!("<p>{}<br><small>{address}</small></p>", link(entry))
    });
    let rows = rows.collect::<String>();
    let rows = if rows.is_empty() {
        "<p>Nothing here yet.</p>"
    } else {
        &rows
    };
    format!(
        "<title>{title}</title><style>a{{color:#FFD58B;text-decoration:none}}\
         small{{color:#B79A88}}p{{margin:0 0 14px;overflow:hidden;white-space:nowrap}}</style>\
         <body style='margin:0;padding:40px 12vw;background:#261C19;color:#FFF6E9;\
         font-family:Segoe UI,sans-serif'><h1 style='font-weight:600'>{title}</h1>{rows}"
    )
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
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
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
        let page = list("History", &[Entry { url, title }]);
        assert!(!page.contains("<script>") && !page.contains("?'>"));
    }
}
