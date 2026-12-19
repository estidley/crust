//! Crust's own pages, served on the crust:// scheme:
//! - crust://shields/panel?tab=N: the Shields pop-down for tab N
//! - crust://settings#shields: global Shields settings
//!
//! Actions sent by those pages, such as crust://shields/action?tab=N&op=...

use crate::app;
use crate::filter::SHIELDS;
use cef::wrapper::stream_resource_handler::StreamResourceHandler;
use cef::*;
use crust_blocker::shields::{
    AdBlockLevel, CookieBlockLevel, ShieldDefaults, cosmetic_filter_for, host_key,
    sanitize_selector,
};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex, PoisonError};
use url::Url;

static PANELS: LazyLock<Mutex<HashSet<i32>>> = LazyLock::new(Mutex::default);
/// Browser identifier of the panel, and the tab it belongs to.
static PANEL_TABS: LazyLock<Mutex<HashMap<i32, i32>>> = LazyLock::new(Mutex::default);
/// Pending element picks waiting to be confirmed in the panel: tab -> (host, selector).
static PENDING_PICKS: LazyLock<Mutex<HashMap<i32, (String, String)>>> =
    LazyLock::new(Mutex::default);

thread_local! {
    static PANEL_BROWSERS: RefCell<HashMap<i32, Browser>> = RefCell::new(HashMap::new());
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

static NEXT_PANEL: LazyLock<Mutex<Option<i32>>> = LazyLock::new(Mutex::default);

pub fn panel_created(browser: &Browser) {
    let id = browser.identifier();
    lock(&PANELS).insert(id);
    if let Some(tab) = lock(&NEXT_PANEL).take() {
        lock(&PANEL_TABS).insert(id, tab);
    }
    PANEL_BROWSERS.with_borrow_mut(|all| {
        all.insert(id, browser.clone());
    });
}

pub fn is_panel(browser: &Browser) -> bool {
    let id = browser.identifier();
    lock(&PANELS).contains(&id)
        || lock(&NEXT_PANEL).is_some() && !lock(&PANELS).contains(&id) && is_panel_url(browser)
}

fn is_panel_url(browser: &Browser) -> bool {
    browser
        .main_frame()
        .map(|frame| {
            CefString::from(&frame.url())
                .to_string()
                .starts_with("crust://shields/panel")
        })
        .unwrap_or(false)
}

pub fn closed(browser: &Browser) {
    let id = browser.identifier();
    lock(&PANELS).remove(&id);
    lock(&PANEL_TABS).remove(&id);
    PANEL_BROWSERS.with_borrow_mut(|all| {
        all.remove(&id);
    });
}

/// Reloads open panels so they show the latest counts and settings.
pub fn refresh_panels() {
    let browsers: Vec<Browser> = PANEL_BROWSERS.with_borrow(|all| all.values().cloned().collect());
    for browser in browsers {
        browser.reload_ignore_cache();
    }
}

pub fn set_pending_pick(tab: i32, host: String, selector: String) {
    lock(&PENDING_PICKS).insert(tab, (host, selector));
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

const TOAST_FRESH_SVG: &str = include_str!("../../../assets/brand/crust.svg");
const TOAST_TOASTED_SVG: &str = include_str!("../../../assets/brand/crust-toasted.svg");
const TOAST_BURNT_SVG: &str = include_str!("../../../assets/brand/crust-burnt.svg");
const ICON_LOCK: &str = include_str!("../../../assets/toolbar/lock.svg");
const ICON_CLEAR: &str = include_str!("../../../assets/toolbar/clear-browsing-data.svg");
const ICON_SETTINGS: &str = include_str!("../../../assets/toolbar/settings.svg");

const STYLE: &str = r#"
<style>
:root { color-scheme: light dark; --bg:#fff8f1; --card:#fff; --text:#2b2118; --muted:#7a6a5c; --accent:#d2691e; --line:#eadfD3; --strip:#f6ece2; }
@media (prefers-color-scheme: dark) { :root { --bg:#1f1a16; --card:#2a231e; --text:#f4ebe3; --muted:#b5a597; --accent:#f0a060; --line:#3b322b; --strip:#332b25; } }
* { box-sizing: border-box; }
html, body { overflow-x: hidden; } body { margin:0; font: 13px "Segoe UI", system-ui, sans-serif; background: var(--bg); color: var(--text); }
a { color: var(--accent); }
.panel { padding: 12px 14px 10px; max-width: 100vw; overflow-x: hidden; }
.head { display:flex; align-items:center; justify-content:space-between; gap:10px; }
.brand-row { display:flex; align-items:center; gap:10px; min-width:0; }
.toast-mark { width:28px; height:28px; flex:0 0 28px; display:inline-flex; align-items:center; justify-content:center; }
.toast-mark svg { width:28px; height:28px; display:block; }
.ic { width:15px; height:15px; display:inline-flex; align-items:center; justify-content:center; vertical-align:-2px; margin-right:5px; }
.ic svg { width:15px; height:15px; display:block; }
.host { font-weight:600; font-size:14px; overflow:hidden; text-overflow:ellipsis; white-space:nowrap; }
.sub { color: var(--muted); font-size:12px; }
.toggle { border:0; border-radius:999px; padding:6px 14px; font-weight:700; cursor:pointer; background: var(--strip); color: var(--muted); text-decoration:none; flex:0 0 auto; }
.toggle.up { background: var(--accent); color:#fff; }
.count { display:flex; flex-direction:column; align-items:flex-start; gap:6px; margin:12px 0 6px; padding:8px 10px; background: var(--card); border:1px solid var(--line); border-radius:10px; }
.num { font-size:22px; font-weight:700; }
.row { display:flex; flex-direction:column; align-items:flex-start; width:100%; gap:6px 10px; padding:8px 0; border-top:1px solid var(--line); }
.label { font-weight:600; }
.hint { color: var(--muted); font-size:11px; }
.seg { display:flex; flex-wrap:wrap; margin-top:4px; border:1px solid var(--line); border-radius:8px; overflow:hidden; }
.seg a { padding:4px 8px; text-decoration:none; color: var(--text); background: var(--card); }
.seg a.on { background: var(--accent); color:#fff; }
.sw { text-decoration:none; border-radius:999px; padding:3px 10px; background: var(--strip); color: var(--muted); font-weight:600; }
.sw.on { background: var(--accent); color:#fff; }
.btn { display:inline-flex; align-items:center; text-decoration:none; border:1px solid var(--line); border-radius:8px; padding:5px 10px; color: var(--text); background: var(--card); cursor:pointer; }
.btn.primary { background: var(--accent); color:#fff; border-color: var(--accent); }
.list { max-height:150px; overflow:auto; border:1px solid var(--line); border-radius:8px; background: var(--card); margin-bottom:6px; }
.item { padding:4px 8px; border-bottom:1px solid var(--line); }
.item .u { word-break:break-all; }
.off { opacity:.5; pointer-events:none; }
input[type=text], textarea, select { width:100%; font: inherit; background: var(--card); color: var(--text); border:1px solid var(--line); border-radius:6px; padding:5px; }
.settings { max-width: 860px; margin: 0 auto; padding: 24px; }
section { background: var(--card); border:1px solid var(--line); border-radius:12px; padding: 14px 18px; margin: 14px 0; }
h1 { font-size: 22px; display:flex; align-items:center; gap:10px; } h2 { font-size: 17px; margin-top: 0; }
</style>"#;

fn tab_param(url: &Url) -> Option<i32> {
    url.query_pairs()
        .find(|(k, _)| k == "tab")
        .and_then(|(_, v)| v.parse().ok())
}

fn param(url: &Url, name: &str) -> Option<String> {
    url.query_pairs()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.into_owned())
}

fn panel_html(tab: i32, details: bool) -> String {
    let Some(page) = app::tab_url_by_id(tab) else {
        return format!(
            "<html><head>{STYLE}</head><body><div class='panel'>This tab is closed.</div></body></html>"
        );
    };
    let parsed = Url::parse(&page).ok();
    let host = parsed.as_ref().and_then(host_key);
    let settings = SHIELDS.settings();
    let policy = parsed
        .as_ref()
        .map(|url| settings.effective_for_url(url))
        .unwrap_or_else(|| settings.effective_for(""));
    let is_site = host.is_some();
    let log = SHIELDS.log_for_tab(tab);
    let cosmetic = host
        .as_deref()
        .map(|h| settings.site_cosmetic_filters_for(h).len())
        .unwrap_or(0);
    let action = |op: &str, extra: &str| format!("crust://shields/action?tab={tab}&op={op}{extra}");
    let up = policy.enabled;
    let host_label = host.clone().unwrap_or_else(|| page.clone());
    let off = if is_site && up { "" } else { " off" };

    let seg = |level: AdBlockLevel, label: &str| {
        let on = if policy.ad_block == level {
            " class='on'"
        } else {
            ""
        };
        format!(
            "<a{on} href='{}'>{}</a>",
            action("ad", &format!("&v={}", level.as_str())),
            label
        )
    };
    let sw = |op: &str, on: bool| {
        format!(
            "<a class='sw{}' href='{}'>{}</a>",
            if on { " on" } else { "" },
            action(op, &format!("&v={}", if on { 0 } else { 1 })),
            if on { "On" } else { "Off" }
        )
    };
    let cookie = |level: CookieBlockLevel, label: &str| {
        let on = if policy.cookie_block == level {
            " class='on'"
        } else {
            ""
        };
        format!(
            "<a{on} href='{}'>{}</a>",
            action("cookies", &format!("&v={}", level.as_str())),
            label
        )
    };

    let mut list = String::new();
    if details && !log.items.is_empty() {
        list.push_str("<div class='list'>");
        for item in &log.items {
            list.push_str(&format!(
                "<div class='item'><div class='u'>{}</div><div class='sub'>{} · {}</div></div>",
                escape(&item.url),
                escape(&item.kind),
                item.reason.label()
            ));
        }
        if log.total > log.items.len() {
            list.push_str(&format!(
                "<div class='item sub'>{} more not shown</div>",
                log.total - log.items.len()
            ));
        }
        list.push_str("</div>");
    }

    let pending = lock(&PENDING_PICKS).get(&tab).cloned();
    let pick_form = match pending {
        Some((_, selector)) => format!(
            "<form class='row' action='crust://shields/action' method='get'>\
             <input type='hidden' name='tab' value='{tab}'><input type='hidden' name='op' value='pick_save'>\
             <input type='text' name='selector' value='{}' aria-label='Element selector'>\
             <button class='btn primary' type='submit'>Block</button>\
             <a class='btn' href='{}'>Cancel</a></form>",
            escape(&selector),
            action("pick_cancel", "")
        ),
        None => String::new(),
    };

    let toast_svg = if is_site && !up {
        TOAST_BURNT_SVG
    } else if log.total > 0 {
        TOAST_TOASTED_SVG
    } else {
        TOAST_FRESH_SVG
    };

    format!(
        r#"<!doctype html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>Crust Shields</title>{STYLE}</head><body><div class="panel">
<div class="head"><div class="brand-row"><span class="toast-mark">{toast_svg}</span><div style="min-width:0"><div class="host">{host}</div><div class="sub">{state}</div></div></div>
{toggle}</div>
<div class="count"><div><div class="num">{count}</div><div class="sub">Trackers, ads &amp; scripts blocked on this page</div></div>
{details_btn}</div>
{list}
<div class="{off}">
<div class="row"><div class="label">Trackers &amp; ads blocking</div><div class="seg">{agg}{std}{dis}</div></div>
<div class="row"><div><div class="label"><span class="ic">{ICON_LOCK}</span>Upgrade connections to HTTPS</div><div class="hint">Tries HTTPS first and falls back to HTTP if it fails. Skips localhost.</div></div>{https}</div>
<div class="row"><div><div class="label">Block scripts</div><div class="hint">Stops this site's scripts, including inline scripts.</div></div>{scripts}</div>
<div class="row"><div class="label">Block cookies</div><div class="seg">{c_cross}{c_all}{c_allow}</div></div>
<div class="row"><div><div class="label">Block fingerprinting</div><div class="hint">Canvas &amp; audio readback noise, 2 ms timer steps, standard navigator and screen (font enumeration unchanged).</div></div>{fp}</div>
</div>
{pick_form}
<div class="row"><a class="btn{site_off}" href="{pick}">Block element</a>
<a class="btn" href="{clear}"><span class="ic">{ICON_CLEAR}</span>Clear blocked elements ({cosmetic})</a></div>
<div class="row"><a href="crust://settings#shields" target="_blank"><span class="ic">{ICON_SETTINGS}</span>Global Shields settings</a><span class="sub">Alt+Shift+S</span></div>
</div></body></html>"#,
        host = escape(&host_label),
        state = if !is_site {
            "Shields apply to web pages"
        } else if up {
            "Shields are UP for this site"
        } else {
            "Shields are DOWN for this site"
        },
        toggle = if is_site {
            format!(
                "<a class='toggle{}' href='{}'>{}</a>",
                if up { " up" } else { "" },
                action("toggle", ""),
                if up { "UP" } else { "DOWN" }
            )
        } else {
            String::new()
        },
        count = log.total,
        details_btn = if log.total > 0 {
            format!(
                "<a class='btn' href='crust://shields/panel?tab={tab}{}'>{}</a>",
                if details { "" } else { "&details=1" },
                if details { "Hide list" } else { "Details" }
            )
        } else {
            String::new()
        },
        off = off.trim(),
        agg = seg(AdBlockLevel::Aggressive, "Aggressive"),
        std = seg(AdBlockLevel::Standard, "Standard"),
        dis = seg(AdBlockLevel::Disabled, "Disabled"),
        https = sw("https", policy.upgrade_https),
        scripts = sw("scripts", policy.block_scripts),
        c_cross = cookie(CookieBlockLevel::CrossSite, "Cross-site"),
        c_all = cookie(CookieBlockLevel::All, "Block all"),
        c_allow = cookie(CookieBlockLevel::AllowAll, "Allow all"),
        fp = sw("fingerprint", policy.block_fingerprinting),
        site_off = if is_site { "" } else { " off" },
        pick = action("pick", ""),
        clear = action("clear", ""),
    )
}

fn checked(on: bool) -> &'static str {
    if on { "checked" } else { "" }
}

fn settings_html(notice: Option<&str>) -> String {
    let s = SHIELDS.settings();
    let d = &s.defaults;
    let level = |value: AdBlockLevel, label: &str| {
        format!(
            "<option value='{}'{}>{}</option>",
            value.as_str(),
            if d.ad_block == value { " selected" } else { "" },
            label
        )
    };
    let cookie = |value: CookieBlockLevel, label: &str| {
        format!(
            "<option value='{}'{}>{}</option>",
            value.as_str(),
            if d.cookie_block == value {
                " selected"
            } else {
                ""
            },
            label
        )
    };
    let mut exceptions = String::new();
    for (host, o) in &s.site_overrides {
        let mut parts = Vec::new();
        if let Some(enabled) = o.enabled {
            parts.push(
                if enabled {
                    "Shields UP"
                } else {
                    "Shields DOWN"
                }
                .to_owned(),
            );
        }
        if let Some(level) = o.ad_block {
            parts.push(format!("Ads: {}", level.label()));
        }
        if let Some(v) = o.upgrade_https {
            parts.push(format!("HTTPS upgrade: {}", if v { "on" } else { "off" }));
        }
        if let Some(v) = o.block_scripts {
            parts.push(format!("Block scripts: {}", if v { "on" } else { "off" }));
        }
        if let Some(v) = o.cookie_block {
            parts.push(format!("Cookies: {}", v.label()));
        }
        if let Some(v) = o.block_fingerprinting {
            parts.push(format!(
                "Fingerprinting protection: {}",
                if v { "on" } else { "off" }
            ));
        }
        exceptions.push_str(&format!(
            "<div class='row'><div><strong>{}</strong><div class='sub'>{}</div></div><a class='btn' href='crust://shields/action?op=site_remove&host={}&from=settings'>Remove</a></div>",
            escape(host),
            escape(&parts.join(" · ")),
            escape(host)
        ));
    }
    if exceptions.is_empty() {
        exceptions.push_str("<div class='sub'>No per-site Shields exceptions yet. Use the toast icon in the toolbar to customize a site.</div>");
    }
    let mut cosmetic = String::new();
    for (host, rules) in &s.site_cosmetic_filters {
        cosmetic.push_str(&format!(
            "<div class='row'><div><strong>{}</strong> ({} rule{})<div class='sub'>{}</div></div><a class='btn' href='crust://shields/action?op=cosmetic_clear&host={}&from=settings'>Clear</a></div>",
            escape(host),
            rules.len(),
            if rules.len() == 1 { "" } else { "s" },
            escape(&rules.join(", ")),
            escape(host)
        ));
    }
    if cosmetic.is_empty() {
        cosmetic.push_str("<div class='sub'>No blocked page elements yet. Click the toast icon and choose Block element on any page.</div>");
    }
    format!(
        r#"<!doctype html><html><head><meta charset="utf-8"><title>Crust Settings · Shields</title>{STYLE}</head><body><div class="settings">
<h1><span class="toast-mark">{TOAST_FRESH_SVG}</span><span>Settings</span></h1>
{notice}
<section id="shields"><h2><span class="ic">{ICON_SETTINGS}</span>Shields (Ad &amp; tracker blocker)</h2>
<p class="sub">Powered locally by Brave's adblock-rust engine. Nothing is sent anywhere.</p>
<form action="crust://shields/action" method="get"><input type="hidden" name="op" value="defaults_save">
<div class="row"><div class="label">Enable Shields by default</div><input type="checkbox" name="enabled" value="1" {enabled}></div>
<div class="row"><div class="label">Trackers &amp; ads blocking</div><select name="ad_block">{l1}{l2}{l3}</select></div>
<div class="row"><div class="label">Upgrade connections to HTTPS</div><input type="checkbox" name="upgrade_https" value="1" {https}></div>
<div class="row"><div class="label">Block scripts</div><input type="checkbox" name="block_scripts" value="1" {scripts}></div>
<div class="row"><div class="label">Block cookies</div><select name="cookie_block">{k1}{k2}{k3}</select></div>
<div class="row"><div><div class="label">Block fingerprinting</div><div class="sub">Canvas &amp; audio readback noise, 2 ms timer steps, standard navigator and screen (font enumeration unchanged).</div></div><input type="checkbox" name="block_fingerprinting" value="1" {fp}></div>
<div class="row"><button class="btn primary" type="submit">Save Shields defaults</button></div></form>
</section>
<section><h2>Filter lists</h2>
<form action="crust://shields/action" method="get"><input type="hidden" name="op" value="lists_save">
<div class="row"><div class="label">Starter list (ads)</div><input type="checkbox" name="starter" value="1" {starter}></div>
<div class="row"><div class="label">Trackers and analytics</div><input type="checkbox" name="trackers" value="1" {trackers}></div>
<div class="row"><div class="label">Annoyances (cookie notices and similar)</div><input type="checkbox" name="annoyances" value="1" {annoyances}></div>
<div class="row"><div class="sub">Aggressive mode also uses the aggressive list. Text files in the profile's "Filter Lists" folder are always used.</div></div>
<div class="row"><button class="btn primary" type="submit">Save filter lists</button></div></form>
</section>
<section><h2>Custom filters</h2>
<form action="crust://shields/action" method="get"><input type="hidden" name="op" value="custom_save">
<textarea name="rules" rows="6" aria-label="Custom filters">{custom}</textarea>
<div class="row"><div class="sub">One Adblock Plus / uBlock Origin rule per line.</div><button class="btn primary" type="submit">Save custom filters</button></div></form>
</section>
<section><h2>Per-site exceptions</h2>{exceptions}</section>
<section><h2>Blocked elements</h2>{cosmetic}</section>
</div></body></html>"#,
        notice = notice
            .map(|n| format!("<p><strong>{}</strong></p>", escape(n)))
            .unwrap_or_default(),
        enabled = checked(d.enabled),
        l1 = level(AdBlockLevel::Aggressive, "Aggressive"),
        l2 = level(AdBlockLevel::Standard, "Standard"),
        l3 = level(AdBlockLevel::Disabled, "Disabled"),
        https = checked(d.upgrade_https),
        scripts = checked(d.block_scripts),
        k1 = cookie(CookieBlockLevel::CrossSite, "Cross-site (default)"),
        k2 = cookie(CookieBlockLevel::All, "Block all"),
        k3 = cookie(CookieBlockLevel::AllowAll, "Allow all"),
        fp = checked(d.block_fingerprinting),
        starter = checked(s.lists.starter),
        trackers = checked(s.lists.trackers),
        annoyances = checked(s.lists.annoyances),
        custom = escape(&s.custom_filters.join("\n")),
    )
}

/// Reads a POSTed form body.
fn post_body(request: &Request) -> String {
    let Some(data) = request.post_data() else {
        return String::new();
    };
    let mut elements = Vec::new();
    data.elements(Some(&mut elements));
    let mut bytes = Vec::new();
    for element in elements.into_iter().flatten() {
        let size = element.bytes_count();
        let mut buffer = vec![0u8; size];
        let read = element.bytes(size, buffer.as_mut_ptr());
        buffer.truncate(read);
        bytes.extend(buffer);
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn form_value(body: &str, name: &str) -> Option<String> {
    url::form_urlencoded::parse(body.as_bytes())
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.into_owned())
}

enum Reply {
    Html(String),
    Json(String),
    Redirect(String),
}

fn host_of_tab(tab: i32) -> Option<String> {
    let url = Url::parse(&app::tab_url_by_id(tab)?).ok()?;
    let host = host_key(&url)?;
    Some(host)
}

/// Resolves a CEF tab identifier from an explicit `tab=` parameter or by matching
/// the extension's active tab `url=` against open CEF tabs.
fn resolve_tab(explicit_tab: Option<i32>, url_hint: Option<&str>) -> Option<i32> {
    if let Some(tab) = explicit_tab
        && app::tab_url_by_id(tab).is_some()
    {
        return Some(tab);
    }
    let tabs = app::tabs();
    if let Some(wanted) = url_hint.filter(|u| !u.is_empty()) {
        if let Some((id, _)) = tabs.iter().find(|(_, u)| u == wanted) {
            return Some(*id);
        }
        if let Some(wanted_host) = Url::parse(wanted).ok().and_then(|u| host_key(&u))
            && let Some((id, _)) = tabs.iter().find(|(_, u)| {
                Url::parse(u).ok().and_then(|p| host_key(&p)) == Some(wanted_host.clone())
            })
        {
            return Some(*id);
        }
    }
    if tabs.len() == 1 {
        return Some(tabs[0].0);
    }
    tabs.iter().max_by_key(|(id, _)| *id).map(|(id, _)| *id)
}

fn badge_json(url: &Url) -> String {
    let url_hint = param(url, "url");
    let tab = resolve_tab(tab_param(url), url_hint.as_deref());
    let page = tab
        .and_then(app::tab_url_by_id)
        .or(url_hint)
        .unwrap_or_default();
    let parsed = Url::parse(&page).ok();
    let host = parsed.as_ref().and_then(host_key);
    let settings = SHIELDS.settings();
    let policy = parsed
        .as_ref()
        .map(|u| settings.effective_for_url(u))
        .unwrap_or_else(|| settings.effective_for(""));
    let count = tab.map(|id| SHIELDS.log_for_tab(id).total).unwrap_or(0);
    let pending_pick = tab
        .map(|id| lock(&PENDING_PICKS).contains_key(&id))
        .unwrap_or(false);
    serde_json::json!({
        "tab": tab.unwrap_or(-1),
        "is_site": host.is_some(),
        "up": policy.enabled,
        "count": count,
        "pending_pick": pending_pick,
    })
    .to_string()
}

fn state_json(explicit_tab: Option<i32>, url_hint: Option<&str>) -> String {
    let tab = resolve_tab(explicit_tab, url_hint);
    let page = tab
        .and_then(app::tab_url_by_id)
        .or_else(|| url_hint.map(str::to_owned))
        .unwrap_or_default();
    let parsed = Url::parse(&page).ok();
    let host = parsed.as_ref().and_then(host_key);
    let settings = SHIELDS.settings();
    let policy = parsed
        .as_ref()
        .map(|u| settings.effective_for_url(u))
        .unwrap_or_else(|| settings.effective_for(""));
    let log = tab.map(|id| SHIELDS.log_for_tab(id)).unwrap_or_default();
    let cosmetic = host
        .as_deref()
        .map(|h| settings.site_cosmetic_filters_for(h).len())
        .unwrap_or(0);
    let pending_pick = tab.and_then(|id| lock(&PENDING_PICKS).get(&id).map(|(_, s)| s.clone()));
    let items: Vec<_> = log
        .items
        .iter()
        .map(|item| {
            serde_json::json!({
                "url": item.url,
                "kind": item.kind,
                "reason": item.reason.label(),
            })
        })
        .collect();
    serde_json::json!({
        "tab": tab.unwrap_or(-1),
        "host": host.clone().unwrap_or_else(|| if page.is_empty() { "Crust".to_owned() } else { page.clone() }),
        "is_site": host.is_some(),
        "up": policy.enabled,
        "count": log.total,
        "items": items,
        "ad_block": policy.ad_block.as_str(),
        "upgrade_https": policy.upgrade_https,
        "block_scripts": policy.block_scripts,
        "cookie_block": policy.cookie_block.as_str(),
        "block_fingerprinting": policy.block_fingerprinting,
        "cosmetic": cosmetic,
        "pending_pick": pending_pick,
    })
    .to_string()
}

/// Handles a Shields JSON API request from the built-in pinned toolbar
/// extension (`shields_ext.rs`) over its authenticated loopback channel.
pub fn handle_extension_api(path_and_query: &str) -> (u16, String) {
    let synthetic = format!("crust://shields{path_and_query}");
    let Ok(url) = Url::parse(&synthetic) else {
        return (400, r#"{"error":"bad request"}"#.to_owned());
    };
    match url.path() {
        "/badge" => (200, badge_json(&url)),
        "/state" => {
            let url_hint = param(&url, "url");
            (200, state_json(tab_param(&url), url_hint.as_deref()))
        }
        "/action" => match action_from_url(&url, "") {
            Reply::Json(json) => (200, json),
            _ => (
                200,
                state_json(tab_param(&url), param(&url, "url").as_deref()),
            ),
        },
        _ => (404, r#"{"error":"not found"}"#.to_owned()),
    }
}

fn handle(url: &Url, request: &Request) -> Reply {
    let path = format!("{}{}", url.host_str().unwrap_or(""), url.path());
    match path.as_str() {
        "shields/panel" => {
            let tab = tab_param(url).unwrap_or(-1);
            let details = param(url, "details").is_some();
            Reply::Html(panel_html(tab, details))
        }
        "shields/badge" => Reply::Json(badge_json(url)),
        "shields/state" => {
            let url_hint = param(url, "url");
            Reply::Json(state_json(tab_param(url), url_hint.as_deref()))
        }
        "shields" | "shields/" | "shields/settings" | "settings" | "settings/" => {
            Reply::Html(settings_html(None))
        }
        "shields/action" => action_from_url(url, &post_body(request)),
        _ => Reply::Html("<html><body>Not found</body></html>".to_owned()),
    }
}

fn action_from_url(url: &Url, body: &str) -> Reply {
    let op = param(url, "op")
        .or_else(|| form_value(body, "op"))
        .unwrap_or_default();
    let tab = if tab_param(url).is_some() || param(url, "url").is_some() {
        resolve_tab(tab_param(url), param(url, "url").as_deref())
    } else {
        None
    };
    let ajax = param(url, "ajax").as_deref() == Some("1");
    let value = param(url, "v").unwrap_or_default();
    let from_settings = param(url, "from").as_deref() == Some("settings");
    let on = value == "1";
    let mut reload_tab = false;
    let mut start_picker = false;

    if let Some(tab) = tab
        && let Some(host) = host_of_tab(tab)
    {
        match op.as_str() {
            "toggle" => {
                let current = SHIELDS.effective_for_url(
                    &Url::parse(&app::tab_url_by_id(tab).unwrap_or_default())
                        .unwrap_or_else(|_| url.clone()),
                );
                let next = !current.enabled;
                SHIELDS.update(|s| s.update_site(&host, |o| o.enabled = Some(next)));
                reload_tab = true;
            }
            "ad" => {
                let level = AdBlockLevel::parse(&value);
                SHIELDS.update(|s| s.update_site(&host, |o| o.ad_block = Some(level)));
                reload_tab = true;
            }
            "https" => {
                SHIELDS.update(|s| s.update_site(&host, |o| o.upgrade_https = Some(on)));
                reload_tab = true;
            }
            "scripts" => {
                SHIELDS.update(|s| s.update_site(&host, |o| o.block_scripts = Some(on)));
                reload_tab = true;
            }
            "cookies" => {
                let level = CookieBlockLevel::parse(&value);
                SHIELDS.update(|s| s.update_site(&host, |o| o.cookie_block = Some(level)));
                reload_tab = true;
            }
            "fingerprint" => {
                SHIELDS.update(|s| s.update_site(&host, |o| o.block_fingerprinting = Some(on)));
                reload_tab = true;
            }
            "pick" => start_picker = true,
            "pick_save" => {
                if let Some(selector) = param(url, "selector").and_then(|s| sanitize_selector(&s)) {
                    SHIELDS.update(|s| {
                        s.add_site_cosmetic_filter(&host, &selector);
                    });
                }
                lock(&PENDING_PICKS).remove(&tab);
            }
            "pick_cancel" => {
                lock(&PENDING_PICKS).remove(&tab);
            }
            "clear" => {
                SHIELDS.update(|s| {
                    s.clear_site_cosmetic_filters(&host);
                });
                reload_tab = true;
            }
            _ => {}
        }
        if start_picker {
            app::on_ui(move || {
                let Some(browser) = app::browser_by_id(tab) else {
                    return;
                };
                if let Some(frame) = browser.main_frame() {
                    crate::renderer::send_pick(&frame);
                }
                crate::ui::close_panel();
            });
            return if ajax {
                Reply::Json(state_json(Some(tab), param(url, "url").as_deref()))
            } else {
                Reply::Html(String::new())
            };
        }
        if reload_tab {
            app::shields_changed_and_reload(tab);
        }
    }

    match op.as_str() {
        "defaults_save" => {
            let flag = |name: &str| param(url, name).is_some();
            SHIELDS.update(|s| {
                s.defaults = ShieldDefaults {
                    enabled: flag("enabled"),
                    ad_block: AdBlockLevel::parse(&param(url, "ad_block").unwrap_or_default()),
                    upgrade_https: flag("upgrade_https"),
                    block_scripts: flag("block_scripts"),
                    cookie_block: CookieBlockLevel::parse(
                        &param(url, "cookie_block").unwrap_or_default(),
                    ),
                    block_fingerprinting: flag("block_fingerprinting"),
                };
            });
        }
        "lists_save" => {
            let flag = |name: &str| param(url, name).is_some();
            SHIELDS.update(|s| {
                s.lists.starter = flag("starter");
                s.lists.trackers = flag("trackers");
                s.lists.annoyances = flag("annoyances");
            });
        }
        "custom_save" => {
            let rules = param(url, "rules")
                .or_else(|| form_value(body, "rules"))
                .unwrap_or_default();
            SHIELDS.update(|s| {
                s.custom_filters = rules
                    .lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .map(str::to_owned)
                    .collect();
            });
        }
        "site_remove" => {
            if let Some(host) = param(url, "host") {
                SHIELDS.update(|s| s.remove_site_override(&host));
            }
        }
        "cosmetic_clear" => {
            if let Some(host) = param(url, "host") {
                SHIELDS.update(|s| {
                    s.clear_site_cosmetic_filters(&host);
                });
            }
        }
        _ => {}
    }

    if !reload_tab {
        app::shields_changed();
    }
    if ajax {
        return Reply::Json(state_json(tab, param(url, "url").as_deref()));
    }
    if from_settings || tab.is_none() {
        return Reply::Redirect("crust://settings#shields".to_owned());
    }
    Reply::Redirect(format!("crust://shields/panel?tab={}", tab.unwrap_or(-1)))
}

/// Called when the picker reports a chosen element from a tab.
pub fn picked(browser: &Browser, message: &str) -> bool {
    let Some(json) = message.strip_prefix("crust-shields-pick:") else {
        return false;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(json) else {
        return true;
    };
    let host = value["host"].as_str().unwrap_or_default().to_owned();
    let selector = value["selector"].as_str().unwrap_or_default().to_owned();
    if cosmetic_filter_for(&host, &selector).is_none() {
        return true;
    }
    let tab = browser.identifier();
    set_pending_pick(tab, host, selector);
    crate::ui::show_panel_for(browser);
    true
}

wrap_scheme_handler_factory! {
    pub struct CrustScheme;

    impl SchemeHandlerFactory {
        fn create(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _scheme_name: Option<&CefString>,
            request: Option<&mut Request>,
        ) -> Option<ResourceHandler> {
            let request = request?;
            let raw = CefString::from(&request.url()).to_string();
            let url = Url::parse(&raw).ok()?;
            let (status, mime, body) = match handle(&url, request) {
                Reply::Html(html) => (200, "text/html", html),
                Reply::Json(json) => (200, "application/json", json),
                Reply::Redirect(to) => {
                    let safe_attr = escape(&to);
                    let safe_js = serde_json::to_string(&to).unwrap_or_else(|_| "\"crust://settings#shields\"".to_owned());
                    let html = format!(
                        "<!doctype html><html><head><meta charset=\"utf-8\">\
                         <meta http-equiv=\"refresh\" content=\"0;url={safe_attr}\">\
                         <script>location.replace({safe_js});</script></head><body></body></html>"
                    );
                    (200, "text/html", html)
                }
            };
            let mut bytes = body.into_bytes();
            let stream = if bytes.is_empty() {
                None
            } else {
                stream_reader_create_for_data(bytes.as_mut_ptr(), bytes.len())
            };
            let mut headers = CefStringMultimap::default();
            headers.append("Cache-Control", "no-store");
            Some(PageResource::new(
                status,
                mime.to_owned(),
                Some(headers),
                stream,
                bytes,
            ))
        }
    }
}

wrap_resource_handler! {
    struct PageResource {
        status: i32,
        mime: String,
        headers: Option<CefStringMultimap>,
        stream: Option<StreamReader>,
        // Keeps the bytes alive while the stream reads them.
        body: Vec<u8>,
    }

    impl ResourceHandler {
        fn open(
            &self,
            _request: Option<&mut Request>,
            handle_request: Option<&mut i32>,
            _callback: Option<&mut Callback>,
        ) -> i32 {
            if let Some(handle_request) = handle_request {
                *handle_request = 1;
            }
            1
        }

        fn response_headers(
            &self,
            response: Option<&mut Response>,
            response_length: Option<&mut i64>,
            _redirect_url: Option<&mut CefString>,
        ) {
            let Some(response) = response else { return };
            response.set_status(self.status);
            response.set_mime_type(Some(&CefString::from(self.mime.as_str())));
            if let Some(mut headers) = self.headers.clone() {
                response.set_header_map(Some(&mut headers));
            }
            if let Some(response_length) = response_length {
                *response_length = self.body.len() as i64;
            }
        }

        fn read(
            &self,
            data_out: *mut u8,
            bytes_to_read: i32,
            bytes_read: Option<&mut i32>,
            _callback: Option<&mut ResourceReadCallback>,
        ) -> i32 {
            let Some(bytes_read) = bytes_read else { return 0 };
            let Some(stream) = &self.stream else {
                *bytes_read = 0;
                return 0;
            };
            *bytes_read = 0;
            loop {
                let out = unsafe { data_out.add(*bytes_read as usize) };
                let read = stream.read(out, 1, (bytes_to_read - *bytes_read) as usize);
                *bytes_read += read as i32;
                if read == 0 || *bytes_read >= bytes_to_read {
                    break;
                }
            }
            (*bytes_read > 0).into()
        }
    }
}

#[allow(unused_imports)]
use StreamResourceHandler as _;
