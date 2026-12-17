//! Turns an address into a page that can be shown and used.

use crate::address::{BOOKMARKS, HISTORY, NEW_TAB};
use crate::net::{Failure, Net, Parts, Reply, Scripts, is_html, is_web};
use crate::shelf::{Entry, Shelves};
use blitz_dom::{
    DocGuard, DocGuardMut, Document, DocumentConfig, FontContext, StyleThreading,
    UserAgentStylesheet,
};
use blitz_html::HtmlProvider;
use blitz_traits::events::UiEvent;
use blitz_traits::navigation::{NavigationOptions, NavigationProvider};
use blitz_traits::net::{Request, Url};
use blitz_traits::shell::{ShellProvider, Viewport};
use blitz_vibey_script::ScriptDocument;
use dioxus_native::SubDocumentAttr;
use std::collections::HashMap;
use std::sync::Arc;
use std::task::Context;
use tokio::sync::mpsc::UnboundedSender;

/// Browser features the script engine doesn't have yet.
const WEB: &str = include_str!("web.js");
/// Pages run in Crust's own window, so a script that never ends has to be cut off.
const MOST_LOOPS: u64 = 50_000_000;
/// What one site may save, in bytes.
const MOST_SAVED: usize = 10_000_000;

const HOME: &str = include_str!("home.html");
const LOGO: &str = include_str!("../../assets/brand/crust.svg");
/// How many bookmarks fit nicely on the new tab page.
const HOME_BOOKMARKS: usize = 12;

/// What a page asks the window to do.
pub enum Order {
    Open {
        from: Url,
        options: NavigationOptions,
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
        let _ = self
            .orders
            .0
            .send((self.tab, Order::Open { from, options }));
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
    let parts = Parts {
        net: Arc::clone(&net),
        page: Some(url.clone()),
    };
    let config = DocumentConfig {
        viewport: Some(view),
        base_url: Some(url.to_string()),
        net_provider: Some(Arc::new(parts)),
        navigation_provider: Some(Arc::new(links)),
        shell_provider: Some(shell),
        html_parser_provider: Some(Arc::new(HtmlProvider)),
        font_ctx: Some(fonts),
        ua_stylesheets: vec![
            UserAgentStylesheet::default_sheet(),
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
        ready,
    };
    let mut script = script.with_fetcher(scripts);
    script
        .runtime_limits_mut()
        .set_loop_iteration_limit(MOST_LOOPS);
    script.eval(&format!(
        "globalThis.__crust={{saved:{saved},web:{}}};",
        is_web(&url)
    ));
    script.eval(WEB);
    script.execute_scripts();

    let mut page = Page {
        script,
        net,
        site,
        title: String::new(),
        orders,
        tab,
        turn,
    };
    page.title = page.current_title();
    page.keep_storage();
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

/// A page with its scripts, and Crust listening to what they do.
struct Page {
    script: ScriptDocument,
    net: Arc<Net>,
    site: String,
    title: String,
    orders: Orders,
    tab: u64,
    turn: u64,
}

impl Page {
    fn current_title(&self) -> String {
        let document = self.inner();
        let title = document.find_title_node().map(|node| node.text_content());
        let words = title.unwrap_or_default();
        words.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    fn keep_storage(&mut self) {
        let messages = self.script.take_messages();
        let newest = messages
            .iter()
            .rev()
            .find_map(|message| message.strip_prefix("storage:"))
            .filter(|text| text.len() <= MOST_SAVED);
        // Read and written again, because it ends up inside a script of ours.
        let items =
            newest.and_then(|text| serde_json::from_str::<HashMap<String, String>>(text).ok());
        if let Some(text) = items.and_then(|items| serde_json::to_string(&items).ok()) {
            self.net.save_for(&self.site, text);
        }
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

    fn after_scripts(&mut self) {
        self.keep_storage();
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
        self.script.handle_ui_event(event);
        self.after_scripts();
    }

    fn poll(&mut self, context: Option<Context>) -> bool {
        let ran = self.script.poll(context);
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
