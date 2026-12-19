//! Maps `crust://` internal addresses to Chromium's built-in pages.
//!
//! Leaves `crust://shields` and `crust://settings#shields` unmapped so
//! `pages::CrustScheme` serves Crust's own Shields panel and settings pages.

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

/// Registers `crust://` as a standard, secure Chromium scheme (without
/// `CORS_ENABLED` or `FETCH_ENABLED`) so the address bar treats
/// `crust://settings`, `crust://shields`, `crust://gpu`, etc. as internal URLs
/// while cross-origin web `fetch()`/XHR access is blocked by Chromium in
/// addition to Crust's own request-initiator and CSRF guards.
pub fn register_scheme(registrar: &mut SchemeRegistrar) {
    let options = SchemeOptions::STANDARD.get_raw() | SchemeOptions::SECURE.get_raw();
    registrar.add_custom_scheme(Some(&CefString::from("crust")), options);
}

/// Trims a bare trailing slash before joining onto a subpage path so
/// `chrome://help/` and `chrome://help/#foo` become `chrome://settings/help`
/// and `chrome://settings/help#foo` without producing `help/` or `helpsub`.
fn clean_subpage_suffix(suffix: &str) -> &str {
    if suffix == "/" {
        ""
    } else if suffix.starts_with("/?") || suffix.starts_with("/#") {
        &suffix[1..]
    } else {
        suffix
    }
}

/// Resolves `crust://` URLs and missing `chrome://` shorthand aliases (such as
/// `chrome://help` -> `chrome://settings/help`) to their target `chrome://`
/// URL, or returns `None` for normal URLs and routes owned by `pages::CrustScheme`.
pub fn resolve(raw: &str) -> Option<String> {
    if let Some(rest) = raw
        .strip_prefix("chrome://")
        .or_else(|| raw.strip_prefix("CHROME://"))
    {
        let host_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let host_lower = rest[..host_end].to_ascii_lowercase();
        let suffix = clean_subpage_suffix(&rest[host_end..]);
        return match host_lower.as_str() {
            "crust-urls" => Some(format!(
            "chrome://chrome-urls{}",
            clean_subpage_suffix(suffix)
        )),
        "help" => Some(format!("chrome://settings/help{suffix}")),
            "performance" => Some(format!("chrome://settings/performance{suffix}")),
            "passwords" => Some(format!("chrome://password-manager/passwords{suffix}")),
            _ => None,
        };
    }

    let rest = raw
        .strip_prefix("crust://")
        .or_else(|| raw.strip_prefix("CRUST://"))?;
    let host_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let host = &rest[..host_end];
    let suffix = &rest[host_end..];
    let host_lower = host.to_ascii_lowercase();

    match host_lower.as_str() {
        "crust-urls" => Some(format!(
            "chrome://chrome-urls{}",
            clean_subpage_suffix(suffix)
        )),
        "help" => Some(format!(
            "chrome://settings/help{}",
            clean_subpage_suffix(suffix)
        )),
        "performance" => Some(format!(
            "chrome://settings/performance{}",
            clean_subpage_suffix(suffix)
        )),
        "passwords" => Some(format!(
            "chrome://password-manager/passwords{}",
            clean_subpage_suffix(suffix)
        )),
        "shields" => None,
        // Keep `crust://settings#shields` owned by Crust's Shields settings handler.
        "settings"
            if suffix.eq_ignore_ascii_case("#shields")
                || suffix.eq_ignore_ascii_case("/#shields") =>
        {
            None
        }
        other if CHROME_HOSTS.contains(&other) => Some(format!("chrome://{other}{suffix}")),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::resolve;

    #[test]
    fn resolves_help_and_shorthand_aliases() {
        assert_eq!(
            resolve("crust://crust-urls").as_deref(),
            Some("chrome://chrome-urls")
        );
        assert_eq!(
            resolve("chrome://help").as_deref(),
            Some("chrome://settings/help")
        );
        assert_eq!(
            resolve("chrome://help/").as_deref(),
            Some("chrome://settings/help")
        );
        assert_eq!(
            resolve("crust://help").as_deref(),
            Some("chrome://settings/help")
        );
        assert_eq!(
            resolve("crust://help/").as_deref(),
            Some("chrome://settings/help")
        );
        assert_eq!(
            resolve("chrome://passwords/").as_deref(),
            Some("chrome://password-manager/passwords")
        );
        assert_eq!(
            resolve("chrome://performance/").as_deref(),
            Some("chrome://settings/performance")
        );
        assert_eq!(resolve("chrome://settings/help"), None);
        assert_eq!(resolve("crust://settings#shields"), None);
        assert_eq!(resolve("crust://shields"), None);
    }
}
