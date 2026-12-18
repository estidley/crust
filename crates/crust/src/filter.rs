//! Connects Crust Shields to what pages load.

use crate::profile;
use cef::ResourceType;
use crust_blocker::shields::{Shields, https_version, same_site};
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
pub fn hiding_script(page: &str) -> Option<String> {
    let page = Url::parse(page).ok()?;
    let css = SHIELDS.hiding_rules(&page);
    if css.is_empty() {
        return None;
    }
    // One rule each, so a selector Chromium doesn't know can't cancel the rest.
    Some(format!(
        "{{const s=new CSSStyleSheet();s.replaceSync({css:?});document.adoptedStyleSheets.push(s)}}"
    ))
}

/// The HTTPS address to load instead of this HTTP one, if this site's Shields say so.
pub fn upgrade_target(url: &str, site: &str) -> Option<String> {
    let parsed = Url::parse(url).ok()?;
    let site_url = Url::parse(site).ok()?;
    let policy = SHIELDS.effective_for_url(&site_url);
    policy
        .should_upgrade_https(&parsed)
        .then(|| https_version(url))
        .flatten()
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
