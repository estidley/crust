//! Connects the ad blocker to what pages load.

use crate::profile;
use cef::ResourceType;
use crust_blocker::Blocker;
use std::fs;
use std::sync::LazyLock;

/// A short list that ships with Crust, so the first start is already protected.
const STARTER_LIST: &str = include_str!("../lists/starter.txt");

static BLOCKER: LazyLock<Blocker> = LazyLock::new(|| {
    let mut lists = vec![STARTER_LIST.to_owned()];
    let folder = profile::folder().map(|profile| profile.join("Filter Lists"));
    if let Some(files) = folder.and_then(|folder| fs::read_dir(folder).ok()) {
        let texts = files
            .flatten()
            .map(|file| file.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "txt"))
            .filter_map(|path| fs::read_to_string(path).ok());
        lists.extend(texts);
    }
    Blocker::new(lists.iter().map(String::as_str))
});

/// Compiles the lists now, so the first page doesn't wait for them.
pub fn prepare() {
    LazyLock::force(&BLOCKER);
}

/// Whether `page` should be stopped from loading `url`.
pub fn blocks(url: &str, page: &str, kind: ResourceType) -> bool {
    is_web(url) && is_web(page) && BLOCKER.blocks(url, page, name(kind)).unwrap_or(false)
}

/// Script that hides the page's leftover ad boxes, if the lists name any.
pub fn hiding_script(page: &str) -> Option<String> {
    if !is_web(page) {
        return None;
    }
    let selectors = BLOCKER.hidden_elements(page);
    if selectors.is_empty() {
        return None;
    }
    // One rule each, so a selector Chromium doesn't know can't cancel the rest.
    let css: String = selectors
        .iter()
        .map(|selector| format!("{selector}{{display:none!important}}\n"))
        .collect();
    Some(format!(
        "{{const s=new CSSStyleSheet();s.replaceSync({css:?});document.adoptedStyleSheets.push(s)}}"
    ))
}

fn is_web(url: &str) -> bool {
    ["http://", "https://", "ws://", "wss://"]
        .iter()
        .any(|scheme| url.starts_with(scheme))
}

/// The filter lists' name for a kind of request.
fn name(kind: ResourceType) -> &'static str {
    match kind {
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
