//! Connects Crust Shields to what pages load.

use crate::profile;
use cef::ResourceType;
use crust_blocker::shields::{Shields, same_site, same_site_urls};
use std::sync::LazyLock;
use url::Url;

/// All Shields state: settings from Shields.json, compiled filter lists, per-tab logs.
pub static SHIELDS: LazyLock<Shields> = LazyLock::new(|| {
    let folder = profile::folder();
    let lists = folder.as_ref().map(|profile| profile.join("Filter Lists"));
    Shields::open(folder.as_deref(), lists.as_deref())
});

/// Loads Shields now, so the first page doesn't wait for the filter lists.
pub fn prepare() {
    LazyLock::force(&SHIELDS);
}

pub fn is_web(url: &str) -> bool {
    ["http://", "https://", "ws://", "wss://"]
        .iter()
        .any(|scheme| url.starts_with(scheme))
}

/// Script that hides the page's leftover ad boxes and the elements picked on this site.
/// Deduplicated per document so `on_load_end` never injects a duplicate stylesheet.
pub fn hiding_script(page: &str) -> Option<String> {
    let page = Url::parse(page).ok()?;
    let css = SHIELDS.hiding_rules(&page);
    if css.is_empty() {
        return None;
    }
    // One rule each, so a selector Chromium doesn't know can't cancel the rest.
    Some(format!(
        "{{const c={css:?};if(window.__crustHideCss!==c){{window.__crustHideCss=c;const s=window.__crustHideSheet||(window.__crustHideSheet=new CSSStyleSheet());s.replaceSync(c);if(!document.adoptedStyleSheets.includes(s))document.adoptedStyleSheets.push(s);}}}}"
    ))
}

pub fn is_same_site_urls(a: &Url, b: &Url) -> bool {
    same_site_urls(a, b)
}

pub fn is_same_site(a: &str, b: &str) -> bool {
    same_site(a, b)
}

/// The filter lists' name for a kind of request.
pub fn name(kind: ResourceType) -> &'static str {
    match kind {
        ResourceType::MAIN_FRAME | ResourceType::NAVIGATION_PRELOAD_MAIN_FRAME => "document",
        ResourceType::SUB_FRAME => "sub_frame",
        ResourceType::STYLESHEET => "stylesheet",
        ResourceType::SCRIPT
        | ResourceType::WORKER
        | ResourceType::SHARED_WORKER
        | ResourceType::SERVICE_WORKER => "script",
        ResourceType::IMAGE | ResourceType::FAVICON => "image",
        ResourceType::FONT_RESOURCE => "font",
        ResourceType::OBJECT | ResourceType::PLUGIN_RESOURCE => "object",
        ResourceType::MEDIA => "media",
        ResourceType::XHR => "xmlhttprequest",
        ResourceType::PING => "ping",
        ResourceType::CSP_REPORT => "csp_report",
        _ => "other",
    }
}

#[allow(dead_code)]
pub fn is_script(kind: ResourceType) -> bool {
    matches!(
        kind,
        ResourceType::SCRIPT
            | ResourceType::WORKER
            | ResourceType::SHARED_WORKER
            | ResourceType::SERVICE_WORKER
    )
}
