//! Maps `crust://` internal addresses to Chromium's built-in pages.
//!
//! Leaves `crust://shields` unmapped so dedicated Crust internal handlers (such
//! as the Shields panel in PR #6) keep ownership of their routes.

use cef::*;

/// Built-in Chromium hosts reachable via `crust://<host>`.
const CHROME_HOSTS: &[&str] = &[
    "about",
    "accessibility",
    "bookmarks",
    "chrome-urls",
    "components",
    "crashes",
    "credits",
    "discards",
    "downloads",
    "extensions",
    "flags",
    "gpu",
    "histograms",
    "history",
    "inspect",
    "media-internals",
    "net-internals",
    "newtab",
    "password-manager",
    "policy",
    "print",
    "settings",
    "system",
    "terms",
    "version",
];

/// Registers `crust://` as a standard Chromium scheme so the address bar treats
/// `crust://settings`, `crust://gpu`, etc. as URLs rather than web searches.
pub fn register_scheme(registrar: &mut SchemeRegistrar) {
    let options = SchemeOptions::STANDARD.get_raw()
        | SchemeOptions::SECURE.get_raw()
        | SchemeOptions::CORS_ENABLED.get_raw();
    registrar.add_custom_scheme(Some(&CefString::from("crust")), options);
}

/// Resolves a `crust://` URL to its target `chrome://` URL, or returns `None`
/// for non-`crust://` URLs and routes reserved for Crust's own pages.
pub fn resolve(raw: &str) -> Option<String> {
    let rest = raw
        .strip_prefix("crust://")
        .or_else(|| raw.strip_prefix("CRUST://"))?;
    let host_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let host = &rest[..host_end];
    let suffix = &rest[host_end..];
    let host_lower = host.to_ascii_lowercase();

    match host_lower.as_str() {
        "performance" => Some(format!("chrome://settings/performance{suffix}")),
        "passwords" => Some(format!("chrome://password-manager/passwords{suffix}")),
        "shields" => None,
        // Keep `crust://settings#shields` available for dedicated Shields handlers.
        "settings"
            if suffix.eq_ignore_ascii_case("#shields") || suffix.starts_with("/#shields") =>
        {
            None
        }
        other if CHROME_HOSTS.contains(&other) => Some(format!("chrome://{other}{suffix}")),
        _ => None,
    }
}
