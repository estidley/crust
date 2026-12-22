//! Internal `crust:` pages (`crust:settings`, `crust:extensions`, `crust:downloads`,
//! `crust:history`, `crust:bookmarks`, `crust:task-manager`, and `crust:action`).

use crate::address::{
    ACTION, BOOKMARKS, DOWNLOADS, EXTENSIONS, HISTORY, NEW_TAB, SETTINGS, TASK_MANAGER,
};
use crate::settings::{
    self, AutofillEntry, CookiePolicy, ExtensionRecord, FontSize, PasswordEntry, Profile,
    ReleaseStatus, SearchEngine, ShortcutTrigger, StartupMode, Store, ThemePalette, VERSION,
};
use crate::shelf::{Entry, Shelves};
use crate::shields::{AdBlockLevel, CookieBlockLevel, Shields};
use base64::prelude::{BASE64_STANDARD, Engine as _};
use blitz_traits::net::Url;
use std::collections::HashMap;
use std::sync::LazyLock;

const HOME: &str = include_str!("home.html");
/// The slice of toast, as an address that images can use.
pub static LOGO: LazyLock<String> =
    LazyLock::new(|| picture(include_bytes!("../../assets/brand/crust-64.png")));
static BIG_LOGO: LazyLock<String> =
    LazyLock::new(|| picture(include_bytes!("../../assets/brand/crust-180.png")));
const HOME_BOOKMARKS: usize = 8;

fn picture(png: &[u8]) -> String {
    format!("data:image/png;base64,{}", BASE64_STANDARD.encode(png))
}

/// Per-launch cryptographic CSRF token protecting all `crust:action` mutations.
static ACTION_CSRF: LazyLock<String> = LazyLock::new(|| {
    let mut bytes = [0u8; 16];
    let _ = getrandom::fill(&mut bytes);
    let mut out = String::with_capacity(32);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
});

fn csrf_token() -> &'static str {
    &ACTION_CSRF
}

fn verify_csrf(candidate: Option<&str>) -> bool {
    let Some(cand) = candidate else {
        return false;
    };
    let expected = ACTION_CSRF.as_bytes();
    let got = cand.as_bytes();
    if expected.len() != got.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in expected.iter().zip(got.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn safe_return_url(raw: Option<&String>) -> String {
    match raw.map(String::as_str) {
        Some(ret) if ret.starts_with("crust:") => ret.to_owned(),
        _ => SETTINGS.to_owned(),
    }
}

macro_rules! icon {
    ($name:literal) => {
        include_str!(concat!("../../assets/toolbar/", $name, ".svg"))
    };
}

/// Result of handling a `crust:` URL: rendered HTML plus whether browser chrome should refresh.
pub struct InternalReply {
    pub html: String,
    pub canonical_url: Option<String>,
    pub chrome_changed: bool,
}

/// Renders an internal `crust:` page or applies a `crust:action` mutation and renders the target page.
pub async fn handle(
    url: &Url,
    store: &Store,
    shelves: &Shelves,
    shields: &Shields,
    blocked: usize,
) -> InternalReply {
    let base = format!("crust:{}", url.path().trim_start_matches('/'));
    if base == ACTION {
        let params: HashMap<String, String> = url.query_pairs().into_owned().collect();
        if !verify_csrf(params.get("csrf").map(String::as_str)) {
            store.set_notice("Blocked unauthenticated action request.");
            let target_url = crate::address::own(SETTINGS);
            let html = render_page(&target_url, store, shelves, shields, blocked);
            return InternalReply {
                html,
                canonical_url: Some(SETTINGS.to_owned()),
                chrome_changed: false,
            };
        }
        let (target, changed) = apply_action(&params, store, shelves, shields).await;
        let target_url = Url::parse(&target)
            .ok()
            .filter(|u| u.scheme() == "crust")
            .unwrap_or_else(|| crate::address::own(SETTINGS));
        let html = render_page(&target_url, store, shelves, shields, blocked);
        return InternalReply {
            html,
            canonical_url: Some(target_url.to_string()),
            chrome_changed: changed,
        };
    }

    let html = render_page(url, store, shelves, shields, blocked);
    InternalReply {
        html,
        canonical_url: None,
        chrome_changed: false,
    }
}

async fn apply_action(
    params: &HashMap<String, String>,
    store: &Store,
    shelves: &Shelves,
    shields: &Shields,
) -> (String, bool) {
    let op = params.get("op").map(String::as_str).unwrap_or("");
    let ret = safe_return_url(params.get("ret"));
    let get = |k: &str| params.get(k).map(String::as_str).unwrap_or("").trim();
    let is_on = |k: &str| {
        params
            .get(k)
            .is_some_and(|v| v == "1" || v == "on" || v == "true")
    };

    let mut changed = true;
    match op {
        // ---- Profiles & Themes ----
        "profile_update" => {
            let name = get("name").to_owned();
            let avatar = get("avatar").to_owned();
            let theme = get("theme").to_owned();
            let custom = get("custom_color").to_owned();
            store.update_profiles(|p| {
                let active = p.active_mut();
                if !name.is_empty() {
                    active.name = name;
                }
                if !avatar.is_empty() {
                    active.avatar_id = avatar;
                }
                if !theme.is_empty() {
                    active.theme_id = theme;
                }
                if !custom.is_empty() {
                    active.custom_color = Some(custom);
                }
            });
            store.set_notice("Profile updated.");
        }
        "profile_theme" => {
            let theme = get("theme").to_owned();
            let custom = get("custom_color").to_owned();
            store.update_profiles(|p| {
                let active = p.active_mut();
                if !theme.is_empty() {
                    active.theme_id = theme;
                }
                if !custom.is_empty() {
                    active.custom_color = Some(custom);
                }
            });
        }
        "profile_avatar" => {
            let avatar = get("avatar").to_owned();
            if !avatar.is_empty() {
                store.update_profiles(|p| p.active_mut().avatar_id = avatar);
            }
        }
        "profile_switch" => {
            let id = get("id").to_owned();
            store.update_profiles(|p| {
                if p.profiles.iter().any(|x| x.id == id) {
                    p.active_id = id;
                }
            });
            store.set_notice("Switched local profile.");
        }
        "profile_create" => {
            let name = get("name");
            let name = if name.is_empty() { "New Profile" } else { name }.to_owned();
            let id = format!(
                "profile-{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(1)
            );
            store.update_profiles(|p| {
                p.profiles.push(Profile {
                    id: id.clone(),
                    name,
                    avatar_id: "compass".to_owned(),
                    theme_id: "cyan".to_owned(),
                    custom_color: None,
                });
                p.active_id = id;
            });
            store.set_notice("Created new local profile.");
        }
        "profile_delete" => {
            let id = get("id").to_owned();
            store.update_profiles(|p| {
                if p.profiles.len() > 1 {
                    p.profiles.retain(|x| x.id != id);
                }
            });
            store.set_notice("Removed local profile.");
        }
        "import_bookmarks" => {
            let raw = get("urls");
            let mut count = 0usize;
            for line in raw.lines() {
                let line = line.trim();
                if (line.starts_with("http://") || line.starts_with("https://"))
                    && !shelves.is_bookmarked(line)
                {
                    shelves.toggle_bookmark(line, line);
                    count += 1;
                }
            }
            store.set_notice(format!("Imported {count} bookmark(s)."));
        }

        // ---- Autofill & Passwords ----
        "password_add" => {
            let site = get("site").to_owned();
            let username = get("username").to_owned();
            let password = get("password").to_owned();
            if !site.is_empty() && !username.is_empty() {
                let id = format!(
                    "pw-{}",
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis())
                        .unwrap_or(1)
                );
                store.update_settings(|s| {
                    s.passwords.push(PasswordEntry {
                        id,
                        site,
                        username,
                        password,
                    });
                });
                store.set_notice("Saved local password entry.");
            }
        }
        "password_delete" => {
            let id = get("id").to_owned();
            store.update_settings(|s| s.passwords.retain(|p| p.id != id));
            store.set_notice("Removed password entry.");
        }
        "autofill_add" => {
            let label = get("label").to_owned();
            let value = get("value").to_owned();
            if !label.is_empty() && !value.is_empty() {
                let id = format!(
                    "af-{}",
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis())
                        .unwrap_or(1)
                );
                store.update_settings(|s| s.autofill.push(AutofillEntry { id, label, value }));
                store.set_notice("Saved autofill entry.");
            }
        }
        "autofill_delete" => {
            let id = get("id").to_owned();
            store.update_settings(|s| s.autofill.retain(|a| a.id != id));
        }
        "export_passwords_csv" => {
            changed = false;
            match store.export_passwords_csv() {
                Ok(path) => {
                    store.set_notice(format!("Exported passwords CSV to {}", path.display()))
                }
                Err(e) => store.set_notice(e),
            }
        }
        "export_passwords_json" => {
            changed = false;
            match store.export_passwords_json() {
                Ok(path) => {
                    store.set_notice(format!("Exported passwords JSON to {}", path.display()))
                }
                Err(e) => store.set_notice(e),
            }
        }

        // ---- Privacy & Security ----
        "privacy_save" => {
            let policy = match get("cookies") {
                "incognito" => CookiePolicy::BlockIncognito,
                "allow" => CookiePolicy::Allow,
                _ => CookiePolicy::BlockAll,
            };
            store.update_settings(|s| {
                s.privacy.third_party_cookies = policy;
                s.privacy.do_not_track = is_on("dnt");
                s.privacy.https_first = is_on("https_first");
                s.privacy.block_trackers = is_on("block_trackers");
            });
            store.set_notice("Privacy and security preferences saved.");
        }
        // ---- Crust Shields (Ad & Tracker Blocker) ----
        "shields_defaults_save" => {
            let ad_block = AdBlockLevel::parse(get("ad_block"));
            let cookie_block = CookieBlockLevel::parse(get("cookie_block"));
            shields.update(|sh| {
                sh.defaults.enabled = is_on("enabled");
                sh.defaults.ad_block = ad_block;
                sh.defaults.upgrade_https = is_on("upgrade_https");
                sh.defaults.block_scripts = is_on("block_scripts");
                sh.defaults.cookie_block = cookie_block;
                sh.defaults.block_fingerprinting = is_on("block_fingerprinting");
            });
            store.set_notice("Global Shields defaults saved.");
        }
        "shields_lists_save" => {
            shields.update(|sh| {
                sh.lists.starter = is_on("starter");
                sh.lists.trackers = is_on("trackers");
                sh.lists.annoyances = is_on("annoyances");
            });
            store.set_notice("Filter lists updated and recompiled.");
        }
        "shields_custom_save" => {
            let raw = params.get("rules").map(String::as_str).unwrap_or("");
            let rules: Vec<String> = raw
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(ToOwned::to_owned)
                .collect();
            let count = rules.len();
            shields.update(|sh| {
                sh.custom_filters = rules;
            });
            store.set_notice(format!("Saved {count} custom filter rule(s)."));
        }
        "shields_site_remove" => {
            let host = get("host").to_owned();
            if !host.is_empty() {
                shields.update(|sh| sh.remove_site_override(&host));
                store.set_notice(format!("Removed Shields override for {host}."));
            }
        }
        "shields_cosmetic_clear" => {
            let host = get("host").to_owned();
            if !host.is_empty() {
                shields.update(|sh| {
                    sh.clear_site_cosmetic_filters(&host);
                });
                store.set_notice(format!("Cleared blocked elements for {host}."));
            }
        }
        "clear_browsing_data" => {
            shelves.forget_visits();
            store.update_settings(|s| {
                s.downloads_log.clear();
                s.startup.last_session_urls.clear();
            });
            store.set_notice("Cleared browsing history and local download log.");
        }

        // ---- Performance ----
        "performance_save" => {
            let threads = get("worker_threads")
                .parse::<usize>()
                .unwrap_or_else(|_| settings::available_cores());
            store.update_settings(|s| {
                s.performance.memory_saver = is_on("memory_saver");
                s.performance.preload_pages = is_on("preload_pages");
                s.performance.worker_threads = threads;
            });
            store.set_notice("Performance settings saved.");
        }

        // ---- Appearance ----
        "appearance_save" => {
            let zoom = get("default_zoom").parse::<u16>().unwrap_or(100);
            let font = match get("font_size") {
                "Small" => FontSize::Small,
                "Large" => FontSize::Large,
                "VeryLarge" => FontSize::VeryLarge,
                _ => FontSize::Medium,
            };
            store.update_settings(|s| {
                s.appearance.show_bookmarks_bar = is_on("show_bookmarks_bar");
                s.appearance.show_home_button = is_on("show_home_button");
                s.appearance.vertical_tabs = is_on("vertical_tabs");
                s.appearance.default_zoom = zoom;
                s.appearance.font_size = font;
            });
            store.set_notice("Appearance settings saved.");
        }

        // ---- Search Engine ----
        "search_save" => {
            let engine = get("default_engine").to_owned();
            let trigger = match get("shortcut_trigger") {
                "Tab" => ShortcutTrigger::Tab,
                _ => ShortcutTrigger::SpaceOrTab,
            };
            store.update_settings(|s| {
                if s.search.engines.iter().any(|e| e.id == engine) {
                    s.search.default_engine_id = engine;
                }
                s.search.shortcut_trigger = trigger;
            });
            store.set_notice("Search engine settings saved.");
        }
        "search_add" => {
            let name = get("name").to_owned();
            let keyword = get("keyword").to_owned();
            let url_template = get("url_template").to_owned();
            let safe_template =
                url_template.starts_with("https://") || url_template.starts_with("http://");
            if !name.is_empty() && !keyword.is_empty() && safe_template {
                let id = format!(
                    "custom-{}",
                    keyword
                        .chars()
                        .filter(|c| c.is_ascii_alphanumeric())
                        .collect::<String>()
                        .to_ascii_lowercase()
                );
                store.update_settings(|s| {
                    s.search.engines.retain(|e| e.id != id);
                    s.search.engines.push(SearchEngine {
                        id,
                        name,
                        keyword,
                        url_template,
                        built_in: false,
                    });
                });
                store.set_notice("Added custom search engine.");
            } else {
                changed = false;
                store.set_notice("Search engine URL must start with https:// or http://.");
            }
        }
        "search_delete" => {
            let id = get("id").to_owned();
            store.update_settings(|s| {
                s.search.engines.retain(|e| e.built_in || e.id != id);
                if !s
                    .search
                    .engines
                    .iter()
                    .any(|e| e.id == s.search.default_engine_id)
                {
                    s.search.default_engine_id = "duckduckgo".to_owned();
                }
            });
            store.set_notice("Removed custom search engine.");
        }

        // ---- Default Browser ----
        "open_default_apps" => {
            changed = false;
            settings::open_windows_default_apps();
            store.set_notice("Opened Windows Default Apps settings.");
        }

        // ---- On Startup ----
        "startup_save" => {
            let mode = match get("mode") {
                "Continue" => StartupMode::Continue,
                "SpecificPages" => StartupMode::SpecificPages,
                _ => StartupMode::NewTab,
            };
            let pages: Vec<String> = get("specific_pages")
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(ToOwned::to_owned)
                .collect();
            let launch = is_on("launch_on_windows_startup");
            let reg_res = settings::apply_windows_startup(launch);
            store.update_settings(|s| {
                s.startup.mode = mode;
                s.startup.specific_pages = pages;
                s.startup.launch_on_windows_startup = launch;
            });
            match reg_res {
                Ok(()) => store.set_notice("Startup settings saved."),
                Err(e) => {
                    store.set_notice(format!("Startup settings saved (Windows Run key: {e})."))
                }
            }
        }

        // ---- Downloads ----
        "downloads_save" => {
            let location = get("location").to_owned();
            store.update_settings(|s| {
                if !location.is_empty() {
                    s.downloads.location = location;
                }
                s.downloads.ask_where_to_save = is_on("ask_where_to_save");
                s.downloads.show_when_done = is_on("show_when_done");
            });
            store.set_notice("Download settings saved.");
        }
        "downloads_clear" => {
            store.update_settings(|s| s.downloads_log.clear());
            store.set_notice("Cleared download history.");
        }

        // ---- Accessibility ----
        "accessibility_save" => {
            let min_font = get("min_font_size")
                .parse::<u8>()
                .unwrap_or(12)
                .clamp(8, 32);
            store.update_settings(|s| {
                s.accessibility.always_show_focus = is_on("always_show_focus");
                s.accessibility.high_contrast = is_on("high_contrast");
                s.accessibility.reduced_motion = is_on("reduced_motion");
                s.accessibility.min_font_size = min_font;
            });
            store.set_notice("Accessibility settings saved.");
        }

        // ---- System ----
        "system_save" => {
            store.update_settings(|s| {
                s.system.continue_background_apps = is_on("continue_background_apps");
                s.system.graphics_acceleration = is_on("graphics_acceleration");
                s.system.show_notifications = is_on("show_notifications");
            });
            store.set_notice("System settings saved.");
        }
        "open_proxy_settings" => {
            changed = false;
            settings::open_windows_proxy_settings();
            store.set_notice("Opened Windows proxy settings.");
        }

        // ---- Reset Settings ----
        "reset_settings" => {
            if is_on("confirm") {
                store.reset_settings();
            } else {
                changed = false;
                store.set_notice("Check the confirmation box before resetting settings.");
            }
        }

        // ---- Extensions ----
        "ext_toggle" => {
            let id = get("id").to_owned();
            store.update_settings(|s| {
                if let Some(ext) = s.extensions.iter_mut().find(|e| e.id == id) {
                    ext.enabled = !ext.enabled;
                }
            });
        }
        "ext_pin" => {
            let id = get("id").to_owned();
            store.update_settings(|s| {
                if let Some(ext) = s.extensions.iter_mut().find(|e| e.id == id) {
                    ext.pinned = !ext.pinned;
                }
            });
        }
        "ext_details_save" => {
            let id = get("id").to_owned();
            let shortcut = get("shortcut").to_owned();
            let site_access = get("site_access").to_owned();
            store.update_settings(|s| {
                if let Some(ext) = s.extensions.iter_mut().find(|e| e.id == id) {
                    ext.allow_incognito = is_on("allow_incognito");
                    ext.allow_file_urls = is_on("allow_file_urls");
                    if !site_access.is_empty() {
                        ext.site_access = site_access;
                    }
                    ext.shortcut = shortcut;
                }
            });
            store.set_notice("Extension settings saved.");
        }
        "ext_remove" => {
            let id = get("id").to_owned();
            store.update_settings(|s| s.extensions.retain(|e| e.id != id));
            store.set_notice("Extension removed.");
        }
        "ext_add" => {
            let name = get("name").to_owned();
            let description = get("description").to_owned();
            let shortcut = get("shortcut").to_owned();
            if !name.is_empty() {
                let id = format!(
                    "ext-{}",
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis())
                        .unwrap_or(1)
                );
                store.update_settings(|s| {
                    s.extensions.push(ExtensionRecord {
                        id,
                        name,
                        version: "1.0.0".to_owned(),
                        description,
                        enabled: true,
                        pinned: false,
                        allow_incognito: false,
                        allow_file_urls: false,
                        site_access: "On click".to_owned(),
                        shortcut,
                    });
                });
                store.set_notice("Added local extension.");
            }
        }

        // ---- About Crust / Updates ----
        "check_updates" => {
            changed = false;
            store.set_release_status(ReleaseStatus::Checking);
            let status = settings::check_github_release().await;
            store.set_release_status(status);
        }

        // ---- Bookmarks / History ----
        "bookmark_remove" => {
            let url = get("url").to_owned();
            if !url.is_empty() {
                shelves.toggle_bookmark(&url, "");
            }
        }
        _ => {
            changed = false;
        }
    }

    (ret, changed)
}

fn render_page(
    url: &Url,
    store: &Store,
    shelves: &Shelves,
    shields: &Shields,
    blocked: usize,
) -> String {
    let base = format!("crust:{}", url.path().trim_start_matches('/'));
    let theme = store.active_theme();
    match base.as_str() {
        NEW_TAB => {
            let bookmarks = shelves.bookmarks();
            let links = bookmarks.iter().take(HOME_BOOKMARKS).map(link);
            let engine = store.settings().search.default_engine();
            let action = engine
                .url_template
                .split('?')
                .next()
                .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
                .unwrap_or("https://html.duckduckgo.com/html/");
            HOME.replace("{logo}", &BIG_LOGO)
                .replace("{bookmarks}", &links.collect::<String>())
                .replace("https://html.duckduckgo.com/html/", &escape(action))
        }
        SETTINGS => render_settings(store, shelves, shields, &theme),
        EXTENSIONS => render_extensions(store, &theme),
        DOWNLOADS => render_downloads(store, &theme),
        HISTORY => render_history(shelves, &theme),
        BOOKMARKS => render_bookmarks(shelves, &theme),
        TASK_MANAGER => render_task_manager(store, blocked, &theme),
        _ => format!(
            "<title>Crust</title><body style='margin:0;padding:18vh 12vw;background:{};color:{};font-family:Segoe UI,sans-serif'>             <h1>Crust has no page with that name</h1><p>{}</p></body>",
            theme.strip,
            theme.text,
            escape(url.as_str())
        ),
    }
}

fn base_css(t: &ThemePalette) -> String {
    format!(
        r##"
        * {{ box-sizing: border-box; }}
        body {{ margin: 0; background: {strip}; color: {text}; font: 14px/1.5 "Segoe UI", sans-serif; }}
        a {{ color: {accent}; text-decoration: none; }}
        a:hover {{ text-decoration: underline; }}
        .shell {{ display: flex; min-height: 100vh; }}
        .sidebar {{ width: 250px; flex: 0 0 250px; padding: 18px 12px; background: {surface}; border-right: 1px solid {border}; position: sticky; top: 0; height: 100vh; overflow-y: auto; }}
        .sidebar h1 {{ margin: 0 12px 14px; font-size: 18px; font-weight: 600; display: flex; align-items: center; gap: 8px; }}
        .sidebar h1 .brand-ic {{ width: 24px; height: 24px; flex: 0 0 24px; display: inline-flex; }}
        .sidebar h1 .brand-ic img {{ width: 24px; height: 24px; display: block; }}
        .nav a {{ display: flex; align-items: center; gap: 8px; padding: 8px 12px; border-radius: 8px; color: {text}; font-size: 13px; margin-bottom: 2px; }}
        .nav a .ic {{ width: 16px; height: 16px; flex: 0 0 16px; display: inline-flex; align-items: center; justify-content: center; }}
        .nav a .ic svg, .nav a .ic img {{ width: 16px; height: 16px; display: block; }}
        .nav a:hover {{ background: {toolbar}; text-decoration: none; }}
        .section h2 .ic {{ width: 18px; height: 18px; display: inline-flex; vertical-align: -3px; margin-right: 7px; }}
        .section h2 .ic svg, .section h2 .ic img {{ width: 18px; height: 18px; display: block; }}
        .main {{ flex: 1 1 auto; padding: 20px 36px 64px; max-width: 920px; }}
        .topbar {{ display: flex; align-items: center; gap: 12px; margin-bottom: 20px; }}
        .searchbox {{ width: 100%; max-width: 560px; height: 38px; padding: 0 16px; border-radius: 19px; border: 1px solid {border}; background: {surface}; color: {text}; font: 14px "Segoe UI", sans-serif; }}
        .searchbox:focus {{ outline: none; border-color: {accent}; }}
        .notice {{ padding: 10px 14px; margin-bottom: 16px; border-radius: 8px; background: {toolbar}; border-left: 4px solid {accent}; color: {text}; }}
        .section {{ margin-bottom: 28px; }}
        .section h2 {{ margin: 0 0 10px; font-size: 17px; font-weight: 600; color: {text}; }}
        .card {{ background: {surface}; border: 1px solid {border}; border-radius: 10px; padding: 16px 18px; margin-bottom: 12px; }}
        .row {{ display: flex; align-items: center; justify-content: space-between; gap: 14px; padding: 9px 0; border-bottom: 1px solid {border}; }}
        .row:last-child {{ border-bottom: none; }}
        .muted {{ color: {muted}; font-size: 12px; }}
        input[type=text], input[type=password], input[type=number], select, textarea {{
            background: {strip}; color: {text}; border: 1px solid {border}; border-radius: 6px; padding: 6px 10px; font: 13px "Segoe UI", sans-serif;
        }}
        textarea {{ width: 100%; min-height: 70px; }}
        .btn {{ display: inline-block; padding: 7px 14px; border-radius: 7px; border: 1px solid {border}; background: {toolbar}; color: {text}; font: 13px "Segoe UI", sans-serif; cursor: pointer; }}
        .btn:hover {{ border-color: {accent}; text-decoration: none; }}
        .btn.primary {{ background: {accent}; color: #161210; border-color: {accent}; font-weight: 600; }}
        .btn.danger {{ background: #6b2424; border-color: #a13c3c; color: #fff; }}
        .swatches {{ display: flex; flex-wrap: wrap; gap: 10px; margin: 10px 0; }}
        .swatch {{ display: inline-flex; flex-direction: column; align-items: center; gap: 4px; padding: 6px; border-radius: 8px; border: 1px solid {border}; width: 78px; text-align: center; font-size: 11px; color: {text}; }}
        .swatch.active {{ border: 2px solid {accent}; }}
        .tri {{ display: flex; width: 48px; height: 22px; border-radius: 11px; overflow: hidden; border: 1px solid rgba(255,255,255,0.2); }}
        .tri span {{ flex: 1 1 0; height: 100%; }}
        .avatars {{ display: flex; flex-wrap: wrap; gap: 10px; margin: 10px 0; }}
        .av {{ display: inline-flex; flex-direction: column; align-items: center; gap: 4px; padding: 6px; border-radius: 10px; border: 1px solid {border}; width: 76px; font-size: 11px; color: {text}; }}
        .av.active {{ border: 2px solid {accent}; }}
        .av svg {{ width: 42px; height: 42px; border-radius: 50%; }}
        .pill {{ display: inline-block; padding: 2px 8px; border-radius: 10px; background: {toolbar}; color: {accent}; font-size: 11px; }}
        .inline-form {{ display: flex; flex-wrap: wrap; gap: 8px; align-items: center; margin-top: 8px; }}
        details summary {{ cursor: pointer; color: {accent}; font-weight: 500; }}
        .grid2 {{ display: grid; grid-template-columns: 1fr 1fr; gap: 10px; }}
        "##,
        strip = t.strip,
        surface = t.surface,
        toolbar = t.toolbar,
        border = t.border,
        accent = t.accent,
        text = t.text,
        muted = t.muted,
    )
}

fn checked(v: bool) -> &'static str {
    if v { "checked" } else { "" }
}

fn selected(v: bool) -> &'static str {
    if v { "selected" } else { "" }
}

fn render_settings(
    store: &Store,
    _shelves: &Shelves,
    shields: &Shields,
    theme: &ThemePalette,
) -> String {
    let s = store.settings();
    let sh = shields.settings();
    let csrf = csrf_token();
    let mut shields_exceptions = String::new();
    for (host, ov) in &sh.site_overrides {
        let mut parts = Vec::new();
        if let Some(en) = ov.enabled {
            parts.push(if en {
                "Shields UP".to_owned()
            } else {
                "Shields DOWN".to_owned()
            });
        }
        if let Some(ab) = ov.ad_block {
            parts.push(format!("Ads: {}", ab.label()));
        }
        if let Some(https) = ov.upgrade_https {
            parts.push(format!("HTTPS: {}", if https { "On" } else { "Off" }));
        }
        if let Some(js) = ov.block_scripts {
            parts.push(format!(
                "Scripts: {}",
                if js { "Blocked" } else { "Allowed" }
            ));
        }
        if let Some(ck) = ov.cookie_block {
            parts.push(format!("Cookies: {}", ck.label()));
        }
        if let Some(fp) = ov.block_fingerprinting {
            parts.push(format!(
                "Fingerprinting: {}",
                if fp { "Blocked" } else { "Allowed" }
            ));
        }
        let summary = if parts.is_empty() {
            "Custom".to_owned()
        } else {
            parts.join(" · ")
        };
        shields_exceptions.push_str(&format!(
            "<div class='row'><div><strong>{}</strong><div class='muted'>{}</div></div>             <a class='btn danger' href='crust:action?op=shields_site_remove&host={}&ret=crust:settings%23shields&csrf={csrf}'>Remove</a></div>",
            escape(host),
            escape(&summary),
            settings::url_encode(host)
        ));
    }
    if shields_exceptions.is_empty() {
        shields_exceptions.push_str("<div class='muted'>No per-site Shields exceptions yet. Use the toast icon in the toolbar to customize any site.</div>");
    }

    let mut shields_cosmetic_rows = String::new();
    for (host, rules) in &sh.site_cosmetic_filters {
        if rules.is_empty() {
            continue;
        }
        let preview = rules.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
        shields_cosmetic_rows.push_str(&format!(
            "<div class='row'><div><strong>{}</strong> ({} rule{})<div class='muted'>{}</div></div>             <a class='btn danger' href='crust:action?op=shields_cosmetic_clear&host={}&ret=crust:settings%23shields&csrf={csrf}'>Clear</a></div>",
            escape(host),
            rules.len(),
            if rules.len() == 1 { "" } else { "s" },
            escape(&preview),
            settings::url_encode(host)
        ));
    }
    if shields_cosmetic_rows.is_empty() {
        shields_cosmetic_rows.push_str("<div class='muted'>No blocked page elements yet. Click the toast icon and choose Block element on any page.</div>");
    }
    let shields_custom_text = escape(&sh.custom_filters.join("\n"));
    let profiles = store.profiles();
    let active = profiles.active();
    let cores = settings::available_cores();
    let notice = store
        .take_notice()
        .map(|n| format!("<div class='notice'>{}</div>", escape(&n)))
        .unwrap_or_default();

    // Profile list
    let mut profile_rows = String::new();
    for p in &profiles.profiles {
        let is_active = p.id == active.id;
        let del = if profiles.profiles.len() > 1 {
            format!(
                " <a class='btn danger' href='crust:action?op=profile_delete&id={}&ret=crust:settings%23profiles&csrf={csrf}'>Remove</a>",
                settings::url_encode(&p.id)
            )
        } else {
            String::new()
        };
        let sw = if is_active {
            "<span class='pill'>Active</span>".to_owned()
        } else {
            format!(
                "<a class='btn' href='crust:action?op=profile_switch&id={}&ret=crust:settings%23profiles&csrf={csrf}'>Switch</a>",
                settings::url_encode(&p.id)
            )
        };
        profile_rows.push_str(&format!(
            "<div class='row'><div style='display:flex;align-items:center;gap:10px'>             <span style='width:32px;height:32px;display:inline-block'>{}</span>             <div><strong>{}</strong><div class='muted'>Local profile (no cloud sign-in)</div></div>             </div><div>{sw}{del}</div></div>",
            settings::avatar_svg(&p.avatar_id),
            escape(&p.name),
        ));
    }

    // 14 curated 3-tone color theme swatches
    let mut swatch_html = String::new();
    for t in settings::preset_themes() {
        let cls = if active.theme_id == t.id {
            "swatch active"
        } else {
            "swatch"
        };
        swatch_html.push_str(&format!(
            "<a class='{cls}' href='crust:action?op=profile_theme&theme={id}&ret=crust:settings%23profiles&csrf={csrf}'>             <span class='tri'><span style='background:{s}'></span><span style='background:{m}'></span><span style='background:{a}'></span></span>             <span>{name}</span></a>",
            id = t.id,
            s = t.strip,
            m = t.toolbar,
            a = t.accent,
            name = escape(t.name),
        ));
    }

    // 12 original generated SVG avatars
    let mut avatar_html = String::new();
    for av in settings::avatars() {
        let cls = if active.avatar_id == av.id {
            "av active"
        } else {
            "av"
        };
        avatar_html.push_str(&format!(
            "<a class='{cls}' href='crust:action?op=profile_avatar&avatar={id}&ret=crust:settings%23profiles&csrf={csrf}'>             {svg}<span>{name}</span></a>",
            id = av.id,
            svg = av.svg,
            name = escape(av.name),
        ));
    }

    // Passwords & Autofill
    let mut pw_rows = String::new();
    if s.passwords.is_empty() {
        pw_rows.push_str("<div class='muted'>No saved local passwords yet.</div>");
    } else {
        for pw in &s.passwords {
            pw_rows.push_str(&format!(
                "<div class='row'><div><strong>{}</strong> <span class='muted'>{}</span></div>                 <a class='btn danger' href='crust:action?op=password_delete&id={}&ret=crust:settings%23autofill&csrf={csrf}'>Delete</a></div>",
                escape(&pw.site),
                escape(&pw.username),
                settings::url_encode(&pw.id),
            ));
        }
    }

    let mut af_rows = String::new();
    for af in &s.autofill {
        af_rows.push_str(&format!(
            "<div class='row'><div><strong>{}</strong>: {}</div>             <a class='btn danger' href='crust:action?op=autofill_delete&id={}&ret=crust:settings%23autofill&csrf={csrf}'>Delete</a></div>",
            escape(&af.label),
            escape(&af.value),
            settings::url_encode(&af.id),
        ));
    }

    // Search engines options & table
    let mut engine_opts = String::new();
    let mut engine_rows = String::new();
    for eng in &s.search.engines {
        engine_opts.push_str(&format!(
            "<option value='{}' {}>{}</option>",
            escape(&eng.id),
            selected(eng.id == s.search.default_engine_id),
            escape(&eng.name),
        ));
        let remove = if eng.built_in {
            "<span class='pill'>Built-in</span>".to_owned()
        } else {
            format!(
                "<a class='btn danger' href='crust:action?op=search_delete&id={}&ret=crust:settings%23search&csrf={csrf}'>Delete</a>",
                settings::url_encode(&eng.id)
            )
        };
        engine_rows.push_str(&format!(
            "<div class='row'><div><strong>{}</strong> <span class='pill'>{}</span>             <div class='muted'>{}</div></div><div>{remove}</div></div>",
            escape(&eng.name),
            escape(&eng.keyword),
            escape(&eng.url_template),
        ));
    }

    // About / GitHub release status
    let release_html = match store.release_status() {
        ReleaseStatus::Unchecked => {
            "Click 'Check for updates' to compare against GitHub Releases.".to_owned()
        }
        ReleaseStatus::Checking => "Checking GitHub Releases…".to_owned(),
        ReleaseStatus::UpToDate { latest } => {
            format!(
                "Crust is up to date (v{VERSION}, latest release v{}).",
                escape(&latest)
            )
        }
        ReleaseStatus::UpdateAvailable { latest, url } => {
            let safe_url = if url.starts_with("https://github.com/") {
                url.as_str()
            } else {
                "https://github.com/estidley/crust/releases"
            };
            format!(
                "Update available: v{} (you have v{VERSION}). <a href='{}' target='_blank'>View release on GitHub</a>",
                escape(&latest),
                escape(safe_url)
            )
        }
        ReleaseStatus::NoReleasesYet => {
            format!("Running Crust v{VERSION}. No published GitHub releases yet.")
        }
        ReleaseStatus::Error(err) => format!("Could not check for updates: {}", escape(&err)),
    };

    let custom_hex = active.custom_color.as_deref().unwrap_or("#d87839");
    let specific_pages = s.startup.specific_pages.join(
        "
",
    );

    format!(
        r##"<!doctype html>
<title>Settings - Crust</title>
<style>{css}</style>
<div class="shell">
  <aside class="sidebar">
    <h1><span class="brand-ic">{logo}</span><span>Settings</span></h1>
    <nav class="nav">
      <a href="#profiles"><span class="ic">{ic_profile}</span>You and Crust</a>
      <a href="#autofill"><span class="ic">{ic_lock}</span>Autofill and passwords</a>
      <a href="#privacy"><span class="ic">{ic_clear}</span>Privacy and security</a>
      <a href="#shields"><span class="ic">{logo}</span>Shields (Ad blocker)</a>
      <a href="#performance"><span class="ic">{ic_settings}</span>Performance</a>
      <a href="#appearance"><span class="ic">{ic_home}</span>Appearance</a>
      <a href="#search"><span class="ic">{ic_search}</span>Search engine</a>
      <a href="#default-browser"><span class="ic">{ic_site_info}</span>Default browser</a>
      <a href="#startup"><span class="ic">{ic_tabs}</span>On startup</a>
      <a href="#languages"><span class="ic">{ic_site_info}</span>Languages</a>
      <a href="#downloads"><span class="ic">{ic_downloads}</span>Downloads</a>
      <a href="#accessibility"><span class="ic">{ic_zoom_in}</span>Accessibility</a>
      <a href="#system"><span class="ic">{ic_settings}</span>System</a>
      <a href="#reset"><span class="ic">{ic_reload}</span>Reset settings</a>
      <a href="crust:extensions"><span class="ic">{ic_extensions}</span>Extensions</a>
      <a href="#about"><span class="ic">{logo}</span>About Crust</a>
    </nav>
  </aside>
  <main class="main">
    <div class="topbar">
      <input id="settings-search" class="searchbox" type="text" placeholder="Search settings">
    </div>
    {notice}

    <!-- 1. You and Crust -->
    <section id="profiles" class="section" data-search="you and crust profile avatar theme color customize import bookmarks local">
      <h2>You and Crust</h2>
      <div class="card">
        <div class="row">
          <div style="display:flex;align-items:center;gap:12px">
            <span style="width:48px;height:48px;display:inline-block">{active_avatar}</span>
            <div>
              <strong>{active_name}</strong>
              <div class="muted">100% local profile — no sign-in, no sync, no cloud tracking</div>
            </div>
          </div>
          <span class="pill">Local Only</span>
        </div>
        <form method="GET" action="crust:action" class="inline-form">
          <input type="hidden" name="csrf" value="{csrf}">
          <input type="hidden" name="op" value="profile_update">
          <input type="hidden" name="ret" value="crust:settings#profiles">
          <label>Profile name: <input type="text" name="name" value="{active_name}"></label>
          <button class="btn primary" type="submit">Save name</button>
        </form>
      </div>

      <div class="card">
        <strong>Customize profile — 3-tone color themes</strong>
        <div class="muted">14 curated 3-tone themes plus custom hex color</div>
        <div class="swatches">{swatch_html}</div>
        <form method="GET" action="crust:action" class="inline-form">
          <input type="hidden" name="csrf" value="{csrf}">
          <input type="hidden" name="op" value="profile_theme">
          <input type="hidden" name="theme" value="custom">
          <input type="hidden" name="ret" value="crust:settings#profiles">
          <label>Custom hex color: <input type="text" name="custom_color" value="{custom_hex}" style="width:110px"></label>
          <button class="btn" type="submit">Apply custom theme</button>
        </form>
      </div>

      <div class="card">
        <strong>Choose an original avatar</strong>
        <div class="avatars">{avatar_html}</div>
      </div>

      <div class="card">
        <strong>Switch or create local profiles</strong>
        {profile_rows}
        <form method="GET" action="crust:action" class="inline-form">
          <input type="hidden" name="csrf" value="{csrf}">
          <input type="hidden" name="op" value="profile_create">
          <input type="hidden" name="ret" value="crust:settings#profiles">
          <input type="text" name="name" placeholder="New profile name">
          <button class="btn" type="submit">Add local profile</button>
        </form>
      </div>

      <div class="card">
        <strong>Import bookmarks and settings</strong>
        <div class="muted">Paste bookmark URLs (one per line) to import into Crust's local bookmarks.</div>
        <form method="GET" action="crust:action">
          <input type="hidden" name="csrf" value="{csrf}">
          <input type="hidden" name="op" value="import_bookmarks">
          <input type="hidden" name="ret" value="crust:settings#profiles">
          <textarea name="urls" placeholder="https://example.com&#10;https://rust-lang.org"></textarea>
          <div style="margin-top:8px"><button class="btn" type="submit">Import bookmarks</button></div>
        </form>
      </div>
    </section>

    <!-- 2. Autofill and passwords -->
    <section id="autofill" class="section" data-search="autofill passwords export csv json manager">
      <h2>Autofill and passwords</h2>
      <div class="card">
        <div class="row">
          <div><strong>Local Password Manager</strong><div class="muted">Stored locally in your profile folder. Export anytime.</div></div>
          <div>
            <a class="btn" href="crust:action?op=export_passwords_csv&ret=crust:settings%23autofill&csrf={csrf}">Export CSV</a>
            <a class="btn" href="crust:action?op=export_passwords_json&ret=crust:settings%23autofill&csrf={csrf}">Export JSON</a>
          </div>
        </div>
        {pw_rows}
        <form method="GET" action="crust:action" class="inline-form">
          <input type="hidden" name="csrf" value="{csrf}">
          <input type="hidden" name="op" value="password_add">
          <input type="hidden" name="ret" value="crust:settings#autofill">
          <input type="text" name="site" placeholder="https://site.example">
          <input type="text" name="username" placeholder="Username">
          <input type="password" name="password" placeholder="Password">
          <button class="btn primary" type="submit">Add password</button>
        </form>
      </div>
      <div class="card">
        <strong>Addresses &amp; local autofill</strong>
        {af_rows}
        <form method="GET" action="crust:action" class="inline-form">
          <input type="hidden" name="csrf" value="{csrf}">
          <input type="hidden" name="op" value="autofill_add">
          <input type="hidden" name="ret" value="crust:settings#autofill">
          <input type="text" name="label" placeholder="Label (e.g. City)">
          <input type="text" name="value" placeholder="Value">
          <button class="btn" type="submit">Add autofill item</button>
        </form>
      </div>
    </section>

    <!-- 3. Privacy and security -->
    <section id="privacy" class="section" data-search="privacy security delete browsing data cookies trackers https do not track site settings">
      <h2>Privacy and security</h2>
      <div class="card">
        <div class="row">
          <div><strong>Delete browsing data</strong><div class="muted">Clear history, download log, and saved session (Ctrl+Shift+Delete)</div></div>
          <a class="btn danger" href="crust:action?op=clear_browsing_data&ret=crust:settings%23privacy&csrf={csrf}">Delete data</a>
        </div>
        <form method="GET" action="crust:action">
          <input type="hidden" name="csrf" value="{csrf}">
          <input type="hidden" name="op" value="privacy_save">
          <input type="hidden" name="ret" value="crust:settings#privacy">
          <div class="row">
            <div><strong>Third-party cookies</strong><div class="muted">Privacy-first default blocks all third-party cookies</div></div>
            <select name="cookies">
              <option value="block_all" {c_all}>Block all third-party cookies</option>
              <option value="incognito" {c_inc}>Block in Incognito</option>
              <option value="allow" {c_allow}>Allow third-party cookies</option>
            </select>
          </div>
          <div class="row">
            <div><strong>Send a "Do Not Track" request</strong></div>
            <input type="checkbox" name="dnt" value="1" {dnt}>
          </div>
          <div class="row">
            <div><strong>HTTPS-First mode</strong><div class="muted">Upgrade connections to HTTPS whenever possible</div></div>
            <input type="checkbox" name="https_first" value="1" {https_first}>
          </div>
          <div class="row">
            <div><strong>Built-in ad &amp; tracker blocker</strong><div class="muted">Powered locally by adblock-rust</div></div>
            <input type="checkbox" name="block_trackers" value="1" {block_trackers}>
          </div>
          <div class="row">
            <div><strong>Site settings</strong><div class="muted">Camera, microphone, location, and notifications default to Ask / Block locally.</div></div>
            <span class="pill">Privacy-first</span>
          </div>
          <div style="margin-top:10px"><button class="btn primary" type="submit">Save privacy settings</button></div>
        </form>
      </div>
    </section>

    <!-- 3b. Shields (Ad & Tracker Blocker) -->
    <section id="shields" class="section" data-search="shields adblock ad blocker brave trackers filters cosmetic element picker https scripts cookies fingerprinting">
      <h2><span class="ic">{logo}</span>Shields (Ad &amp; tracker blocker)</h2>
      <div class="card">
        <h3>Global defaults</h3>
        <form method="GET" action="crust:action">
          <input type="hidden" name="csrf" value="{csrf}">
          <input type="hidden" name="op" value="shields_defaults_save">
          <input type="hidden" name="ret" value="crust:settings#shields">
          <div class="row">
            <div><strong>Enable Shields by default</strong><div class="muted">Powered locally by Brave's adblock-rust engine — zero phone-home</div></div>
            <input type="checkbox" name="enabled" value="1" {sh_enabled}>
          </div>
          <div class="row">
            <div><strong>Trackers &amp; ads blocking</strong><div class="muted">Aggressive blocks first-party ad/tracker patterns too</div></div>
            <select name="ad_block">
              <option value="aggressive" {sh_ad_agg}>Aggressive</option>
              <option value="standard" {sh_ad_std}>Standard</option>
              <option value="disabled" {sh_ad_off}>Disabled</option>
            </select>
          </div>
          <div class="row">
            <div><strong>Upgrade connections to HTTPS</strong><div class="muted">Attempts HTTPS first on web navigations and subresources</div></div>
            <input type="checkbox" name="upgrade_https" value="1" {sh_https}>
          </div>
          <div class="row">
            <div><strong>Block scripts by default</strong><div class="muted">Stops page JavaScript from loading or running</div></div>
            <input type="checkbox" name="block_scripts" value="1" {sh_scripts}>
          </div>
          <div class="row">
            <div><strong>Block cookies</strong><div class="muted">Privacy-first default blocks cross-site cookies</div></div>
            <select name="cookie_block">
              <option value="cross_site" {sh_ck_cross}>Block cross-site</option>
              <option value="all" {sh_ck_all}>Block all cookies</option>
              <option value="allow_all" {sh_ck_allow}>Allow all cookies</option>
            </select>
          </div>
          <div class="row">
            <div><strong>Block fingerprinting</strong><div class="muted">Enforces Canvas 2D readback farbling, 2ms timer coarsening, and standardized navigator/screen. AudioContext and font farbling are not yet enforced.</div></div>
            <input type="checkbox" name="block_fingerprinting" value="1" {sh_fp}>
          </div>
          <div style="margin-top:10px"><button class="btn primary" type="submit">Save Shields defaults</button></div>
        </form>
      </div>

      <div class="card">
        <h3>Filter lists</h3>
        <form method="GET" action="crust:action">
          <input type="hidden" name="csrf" value="{csrf}">
          <input type="hidden" name="op" value="shields_lists_save">
          <input type="hidden" name="ret" value="crust:settings#shields">
          <div class="row">
            <div><strong>Crust Starter Ads &amp; Trackers</strong><div class="muted">Bundled core ad network &amp; cosmetic rules</div></div>
            <input type="checkbox" name="starter" value="1" {sh_list_starter}>
          </div>
          <div class="row">
            <div><strong>Tracking &amp; Analytics Protection</strong><div class="muted">Bundled third-party analytics, telemetry, and pixel rules</div></div>
            <input type="checkbox" name="trackers" value="1" {sh_list_trackers}>
          </div>
          <div class="row">
            <div><strong>Cookie Notices &amp; Annoyances</strong><div class="muted">Hides common consent banners and overlay widgets locally</div></div>
            <input type="checkbox" name="annoyances" value="1" {sh_list_annoyances}>
          </div>
          <div class="muted" style="margin-top:6px">Drop additional Adblock Plus / uBlock Origin <code>.txt</code> lists into your profile's <code>Filter Lists</code> folder to load them automatically.</div>
          <div style="margin-top:10px"><button class="btn primary" type="submit">Save filter lists</button></div>
        </form>
      </div>

      <div class="card">
        <h3>Custom filters</h3>
        <div class="muted" style="margin-bottom:8px">One Adblock Plus / uBlock Origin rule per line (e.g. <code>||tracker.example^</code> or <code>example.com##.promo-banner</code>).</div>
        <form method="GET" action="crust:action">
          <input type="hidden" name="csrf" value="{csrf}">
          <input type="hidden" name="op" value="shields_custom_save">
          <input type="hidden" name="ret" value="crust:settings#shields">
          <textarea name="rules" rows="5" style="width:100%;font-family:Consolas,monospace;font-size:12px;background:var(--strip);color:var(--text);border:1px solid var(--border);border-radius:6px;padding:8px">{shields_custom_text}</textarea>
          <div style="margin-top:10px"><button class="btn primary" type="submit">Save custom filters</button></div>
        </form>
      </div>

      <div class="card">
        <h3>Per-site exceptions</h3>
        {shields_exceptions}
      </div>

      <div class="card">
        <h3>Blocked elements by site</h3>
        {shields_cosmetic_rows}
      </div>
    </section>

    <!-- 4. Performance -->
    <section id="performance" class="section" data-search="performance memory saver speed cores threads cpu worker">
      <h2>Performance</h2>
      <div class="card">
        <form method="GET" action="crust:action">
          <input type="hidden" name="csrf" value="{csrf}">
          <input type="hidden" name="op" value="performance_save">
          <input type="hidden" name="ret" value="crust:settings#performance">
          <div class="row">
            <div>
              <strong>Memory Saver</strong>
              <div class="muted">Frees memory from inactive tabs and idle Web Workers</div>
              <details style="margin-top:4px">
                <summary>Learn about Memory Saver</summary>
                <p class="muted">When enabled, Crust triggers garbage collection on idle Web Workers and trims unused buffers so active tabs and your system stay responsive.</p>
              </details>
            </div>
            <input type="checkbox" name="memory_saver" value="1" {mem_saver}>
          </div>
          <div class="row">
            <div><strong>Preload pages for faster browsing</strong><div class="muted">Off by default for privacy</div></div>
            <input type="checkbox" name="preload_pages" value="1" {preload}>
          </div>
          <div class="row">
            <div><strong>Multi-core worker concurrency</strong><div class="muted">Use up to {cores} CPU cores detected on this computer</div></div>
            <input type="number" name="worker_threads" min="1" max="{cores}" value="{worker_threads}" style="width:76px">
          </div>
          <div style="margin-top:10px"><button class="btn primary" type="submit">Save performance settings</button></div>
        </form>
      </div>
    </section>

    <!-- 5. Appearance -->
    <section id="appearance" class="section" data-search="appearance bookmarks bar favorites vertical tabs zoom font size theme">
      <h2>Appearance</h2>
      <div class="card">
        <div class="row">
          <div><strong>Theme</strong><div class="muted">Active theme: {theme_name}</div></div>
          <a class="btn" href="#profiles">Customize colors</a>
        </div>
        <form method="GET" action="crust:action">
          <input type="hidden" name="csrf" value="{csrf}">
          <input type="hidden" name="op" value="appearance_save">
          <input type="hidden" name="ret" value="crust:settings#appearance">
          <div class="row">
            <div><strong>Show bookmarks / favorites bar</strong><div class="muted">Shortcut: Ctrl+Shift+B</div></div>
            <input type="checkbox" name="show_bookmarks_bar" value="1" {show_bar}>
          </div>
          <div class="row">
            <div><strong>Show Home button</strong><div class="muted">Displays the Home icon on the toolbar</div></div>
            <input type="checkbox" name="show_home_button" value="1" {show_home}>
          </div>
          <div class="row">
            <div><strong>Show tabs vertically</strong><div class="muted">Move the tab strip to a left sidebar</div></div>
            <input type="checkbox" name="vertical_tabs" value="1" {vert_tabs}>
          </div>
          <div class="row">
            <div><strong>Default page zoom (%)</strong></div>
            <input type="number" name="default_zoom" min="50" max="200" step="10" value="{zoom}" style="width:82px">
          </div>
          <div class="row">
            <div><strong>Font size</strong></div>
            <select name="font_size">
              <option value="Small" {fs_s}>Small</option>
              <option value="Medium" {fs_m}>Medium</option>
              <option value="Large" {fs_l}>Large</option>
              <option value="VeryLarge" {fs_vl}>Very large</option>
            </select>
          </div>
          <div style="margin-top:10px"><button class="btn primary" type="submit">Save appearance</button></div>
        </form>
      </div>
    </section>

    <!-- 6. Search engine -->
    <section id="search" class="section" data-search="search engine google bing duckduckgo brave ecosia site search shortcut space tab">
      <h2>Search engine</h2>
      <div class="card">
        <form method="GET" action="crust:action">
          <input type="hidden" name="csrf" value="{csrf}">
          <input type="hidden" name="op" value="search_save">
          <input type="hidden" name="ret" value="crust:settings#search">
          <div class="row">
            <div><strong>Search engine used in the address bar</strong></div>
            <select name="default_engine">{engine_opts}</select>
          </div>
          <div class="row">
            <div><strong>Keyboard shortcut for search engines</strong><div class="muted">Type a keyword in the address bar, then press Space or Tab</div></div>
            <select name="shortcut_trigger">
              <option value="SpaceOrTab" {st_space}>Space or Tab</option>
              <option value="Tab" {st_tab}>Tab</option>
            </select>
          </div>
          <div style="margin-top:10px"><button class="btn primary" type="submit">Save search settings</button></div>
        </form>
      </div>
      <div class="card">
        <strong>Manage search engines and site search</strong>
        {engine_rows}
        <form method="GET" action="crust:action" class="inline-form">
          <input type="hidden" name="csrf" value="{csrf}">
          <input type="hidden" name="op" value="search_add">
          <input type="hidden" name="ret" value="crust:settings#search">
          <input type="text" name="name" placeholder="Name (e.g. Wikipedia)">
          <input type="text" name="keyword" placeholder="Shortcut (e.g. w)" style="width:120px">
          <input type="text" name="url_template" placeholder="https://en.wikipedia.org/wiki/Special:Search?search=%s" style="min-width:260px">
          <button class="btn" type="submit">Add engine</button>
        </form>
      </div>
    </section>

    <!-- 7. Default browser -->
    <section id="default-browser" class="section" data-search="default browser windows apps">
      <h2>Default browser</h2>
      <div class="card">
        <div class="row">
          <div><strong>Make Crust your default browser</strong><div class="muted">Opens Windows Default Apps so you can assign HTTP/HTTPS links to Crust</div></div>
          <a class="btn primary" href="crust:action?op=open_default_apps&ret=crust:settings%23default-browser&csrf={csrf}">Make default</a>
        </div>
      </div>
    </section>

    <!-- 8. On startup -->
    <section id="startup" class="section" data-search="on startup new tab continue specific pages launch windows starts">
      <h2>On startup</h2>
      <div class="card">
        <form method="GET" action="crust:action">
          <input type="hidden" name="csrf" value="{csrf}">
          <input type="hidden" name="op" value="startup_save">
          <input type="hidden" name="ret" value="crust:settings#startup">
          <div class="row"><label><input type="radio" name="mode" value="NewTab" {su_new}> Open the New Tab page</label></div>
          <div class="row"><label><input type="radio" name="mode" value="Continue" {su_cont}> Continue where you left off</label></div>
          <div class="row"><label><input type="radio" name="mode" value="SpecificPages" {su_spec}> Open a specific page or set of pages</label></div>
          <div style="margin:8px 0">
            <textarea name="specific_pages" placeholder="https://example.com (one URL per line)">{specific_pages}</textarea>
          </div>
          <div class="row">
            <div><strong>Launch Crust when Windows starts</strong><div class="muted">Registers Crust under HKCU\Software\Microsoft\Windows\CurrentVersion\Run</div></div>
            <input type="checkbox" name="launch_on_windows_startup" value="1" {su_win}>
          </div>
          <div style="margin-top:10px"><button class="btn primary" type="submit">Save startup settings</button></div>
        </form>
      </div>
    </section>

    <!-- 9. Languages -->
    <section id="languages" class="section" data-search="languages english">
      <h2>Languages</h2>
      <div class="card">
        <strong>English (United States)</strong>
        <p class="muted">Crust currently supports English only. No cloud translation services are enabled, so page text is never sent to external servers.</p>
      </div>
    </section>

    <!-- 10. Downloads -->
    <section id="downloads" class="section" data-search="downloads location folder ask where to save show when done">
      <h2>Downloads</h2>
      <div class="card">
        <form method="GET" action="crust:action">
          <input type="hidden" name="csrf" value="{csrf}">
          <input type="hidden" name="op" value="downloads_save">
          <input type="hidden" name="ret" value="crust:settings#downloads">
          <div class="row">
            <div><strong>Location</strong></div>
            <input type="text" name="location" value="{dl_loc}" style="min-width:320px">
          </div>
          <div class="row">
            <div><strong>Ask where to save each file before downloading</strong></div>
            <input type="checkbox" name="ask_where_to_save" value="1" {dl_ask}>
          </div>
          <div class="row">
            <div><strong>Show downloads when they're done</strong></div>
            <input type="checkbox" name="show_when_done" value="1" {dl_show}>
          </div>
          <div style="margin-top:10px"><button class="btn primary" type="submit">Save download settings</button></div>
        </form>
      </div>
    </section>

    <!-- 11. Accessibility -->
    <section id="accessibility" class="section" data-search="accessibility local focus high contrast reduced motion font">
      <h2>Accessibility</h2>
      <div class="card">
        <div class="muted" style="margin-bottom:8px">All accessibility options below run 100% locally. Cloud captions and cloud live-translate are intentionally omitted to protect your privacy.</div>
        <form method="GET" action="crust:action">
          <input type="hidden" name="csrf" value="{csrf}">
          <input type="hidden" name="op" value="accessibility_save">
          <input type="hidden" name="ret" value="crust:settings#accessibility">
          <div class="row">
            <div><strong>Always show keyboard focus outlines</strong></div>
            <input type="checkbox" name="always_show_focus" value="1" {a11y_focus}>
          </div>
          <div class="row">
            <div><strong>High contrast UI mode</strong></div>
            <input type="checkbox" name="high_contrast" value="1" {a11y_hc}>
          </div>
          <div class="row">
            <div><strong>Reduce UI animations and motion</strong></div>
            <input type="checkbox" name="reduced_motion" value="1" {a11y_rm}>
          </div>
          <div class="row">
            <div><strong>Minimum font size (px)</strong></div>
            <input type="number" name="min_font_size" min="8" max="32" value="{a11y_min}" style="width:76px">
          </div>
          <div style="margin-top:10px"><button class="btn primary" type="submit">Save accessibility</button></div>
        </form>
      </div>
    </section>

    <!-- 12. System -->
    <section id="system" class="section" data-search="system background apps graphics acceleration notifications proxy settings">
      <h2>System</h2>
      <div class="card">
        <form method="GET" action="crust:action">
          <input type="hidden" name="csrf" value="{csrf}">
          <input type="hidden" name="op" value="system_save">
          <input type="hidden" name="ret" value="crust:settings#system">
          <div class="row">
            <div><strong>Continue running background apps when Crust is closed</strong></div>
            <input type="checkbox" name="continue_background_apps" value="1" {sys_bg}>
          </div>
          <div class="row">
            <div><strong>Use graphics acceleration when available</strong></div>
            <input type="checkbox" name="graphics_acceleration" value="1" {sys_gpu}>
          </div>
          <div class="row">
            <div><strong>Show system notifications about Crust features and tips</strong></div>
            <input type="checkbox" name="show_notifications" value="1" {sys_notif}>
          </div>
          <div class="row">
            <div><strong>Open your computer's proxy settings</strong></div>
            <a class="btn" href="crust:action?op=open_proxy_settings&ret=crust:settings%23system&csrf={csrf}">Open proxy settings</a>
          </div>
          <div style="margin-top:10px"><button class="btn primary" type="submit">Save system settings</button></div>
        </form>
      </div>
    </section>

    <!-- 13. Reset settings -->
    <section id="reset" class="section" data-search="reset settings restore original defaults">
      <h2>Reset settings</h2>
      <div class="card">
        <form method="GET" action="crust:action">
          <input type="hidden" name="csrf" value="{csrf}">
          <input type="hidden" name="op" value="reset_settings">
          <input type="hidden" name="ret" value="crust:settings#reset">
          <div class="row">
            <div>
              <strong>Restore settings to their original defaults</strong>
              <div class="muted">Resets search engine, startup, appearance, privacy, downloads, and system settings. Local profiles and bookmarks are kept.</div>
              <label style="display:inline-block;margin-top:6px"><input type="checkbox" name="confirm" value="1"> I understand, restore defaults</label>
            </div>
            <button class="btn danger" type="submit">Reset settings</button>
          </div>
        </form>
      </div>
    </section>

    <!-- 14. About Crust -->
    <section id="about" class="section" data-search="about crust version update github release copyright report issue privacy">
      <h2>About Crust</h2>
      <div class="card">
        <div class="row">
          <div>
            <strong>Crust Browser (All-Rust Engine)</strong>
            <div class="muted">Version {VERSION}</div>
            <div style="margin-top:6px">{release_html}</div>
          </div>
          <a class="btn primary" href="crust:action?op=check_updates&ret=crust:settings%23about&csrf={csrf}">Check for updates</a>
        </div>
        <div class="row">
          <div><strong>Report an issue</strong><div class="muted">Open an issue on GitHub</div></div>
          <a class="btn" href="{issues_url}" target="_blank">Report an issue</a>
        </div>
        <div class="row">
          <div><strong>Privacy policy</strong><div class="muted">Crust sends zero telemetry, zero crash uploads, and zero browsing history to any server. Update checks only contact GitHub Releases when you click Check for updates.</div></div>
        </div>
        <div class="row">
          <div class="muted">Copyright © 2026 Crust Contributors. Built with Rust, Blitz, Boa, Stylo, and adblock-rust.</div>
        </div>
      </div>
    </section>
  </main>
</div>
<script>
const box = document.getElementById("settings-search");
const sections = Array.from(document.querySelectorAll("section.section"));
box.addEventListener("input", () => {{
  const q = box.value.trim().toLowerCase();
  for (const sec of sections) {{
    const hay = (sec.dataset.search + " " + sec.textContent).toLowerCase();
    sec.style.display = (!q || hay.includes(q)) ? "block" : "none";
  }}
}});
</script>
"##,
        css = base_css(theme),
        logo = format_args!("<img src='{}' alt=''>", *LOGO),
        ic_profile = icon!("profile"),
        ic_lock = icon!("lock"),
        ic_clear = icon!("clear-browsing-data"),
        ic_settings = icon!("settings"),
        ic_home = icon!("home"),
        ic_search = icon!("search"),
        ic_site_info = icon!("site-info"),
        ic_tabs = icon!("tabs"),
        ic_downloads = icon!("downloads"),
        ic_zoom_in = icon!("zoom-in"),
        ic_reload = icon!("reload"),
        ic_extensions = icon!("extensions"),
        notice = notice,
        active_avatar = settings::avatar_svg(&active.avatar_id),
        active_name = escape(&active.name),
        swatch_html = swatch_html,
        custom_hex = escape(custom_hex),
        avatar_html = avatar_html,
        profile_rows = profile_rows,
        pw_rows = pw_rows,
        af_rows = af_rows,
        sh_enabled = checked(sh.defaults.enabled),
        sh_ad_agg = selected(sh.defaults.ad_block == AdBlockLevel::Aggressive),
        sh_ad_std = selected(sh.defaults.ad_block == AdBlockLevel::Standard),
        sh_ad_off = selected(sh.defaults.ad_block == AdBlockLevel::Disabled),
        sh_https = checked(sh.defaults.upgrade_https),
        sh_scripts = checked(sh.defaults.block_scripts),
        sh_ck_cross = selected(sh.defaults.cookie_block == CookieBlockLevel::CrossSite),
        sh_ck_all = selected(sh.defaults.cookie_block == CookieBlockLevel::All),
        sh_ck_allow = selected(sh.defaults.cookie_block == CookieBlockLevel::AllowAll),
        sh_fp = checked(sh.defaults.block_fingerprinting),
        sh_list_starter = checked(sh.lists.starter),
        sh_list_trackers = checked(sh.lists.trackers),
        sh_list_annoyances = checked(sh.lists.annoyances),
        shields_custom_text = shields_custom_text,
        shields_exceptions = shields_exceptions,
        shields_cosmetic_rows = shields_cosmetic_rows,
        c_all = selected(s.privacy.third_party_cookies == CookiePolicy::BlockAll),
        c_inc = selected(s.privacy.third_party_cookies == CookiePolicy::BlockIncognito),
        c_allow = selected(s.privacy.third_party_cookies == CookiePolicy::Allow),
        dnt = checked(s.privacy.do_not_track),
        https_first = checked(s.privacy.https_first),
        block_trackers = checked(s.privacy.block_trackers),
        mem_saver = checked(s.performance.memory_saver),
        preload = checked(s.performance.preload_pages),
        cores = cores,
        worker_threads = s.performance.worker_threads,
        theme_name = escape(theme.name),
        show_bar = checked(s.appearance.show_bookmarks_bar),
        show_home = checked(s.appearance.show_home_button),
        vert_tabs = checked(s.appearance.vertical_tabs),
        zoom = s.appearance.default_zoom,
        fs_s = selected(s.appearance.font_size == FontSize::Small),
        fs_m = selected(s.appearance.font_size == FontSize::Medium),
        fs_l = selected(s.appearance.font_size == FontSize::Large),
        fs_vl = selected(s.appearance.font_size == FontSize::VeryLarge),
        engine_opts = engine_opts,
        st_space = selected(s.search.shortcut_trigger == ShortcutTrigger::SpaceOrTab),
        st_tab = selected(s.search.shortcut_trigger == ShortcutTrigger::Tab),
        engine_rows = engine_rows,
        su_new = checked(s.startup.mode == StartupMode::NewTab),
        su_cont = checked(s.startup.mode == StartupMode::Continue),
        su_spec = checked(s.startup.mode == StartupMode::SpecificPages),
        specific_pages = escape(&specific_pages),
        su_win = checked(s.startup.launch_on_windows_startup),
        dl_loc = escape(&s.downloads.location),
        dl_ask = checked(s.downloads.ask_where_to_save),
        dl_show = checked(s.downloads.show_when_done),
        a11y_focus = checked(s.accessibility.always_show_focus),
        a11y_hc = checked(s.accessibility.high_contrast),
        a11y_rm = checked(s.accessibility.reduced_motion),
        a11y_min = s.accessibility.min_font_size,
        sys_bg = checked(s.system.continue_background_apps),
        sys_gpu = checked(s.system.graphics_acceleration),
        sys_notif = checked(s.system.show_notifications),
        release_html = release_html,
        issues_url = settings::REPO_ISSUES_URL,
        csrf = csrf,
    )
}

fn render_extensions(store: &Store, theme: &ThemePalette) -> String {
    let csrf = csrf_token();
    let s = store.settings();
    let notice = store
        .take_notice()
        .map(|n| format!("<div class='notice'>{}</div>", escape(&n)))
        .unwrap_or_default();

    let mut cards = String::new();
    for ext in &s.extensions {
        let state_btn = if ext.enabled { "Disable" } else { "Enable" };
        let pin_btn = if ext.pinned {
            "Unpin"
        } else {
            "Pin to toolbar"
        };
        let badge = if ext.enabled { "Enabled" } else { "Disabled" };
        cards.push_str(&format!(
            r##"<div class="card">
              <div class="row">
                <div>
                  <strong>{name}</strong> <span class="pill">v{ver}</span> <span class="pill">{badge}</span>
                  <div class="muted">{desc}</div>
                </div>
                <div style="display:flex;gap:6px">
                  <a class="btn" href="crust:action?op=ext_pin&id={id_enc}&ret=crust:extensions&csrf={csrf}">{pin_btn}</a>
                  <a class="btn primary" href="crust:action?op=ext_toggle&id={id_enc}&ret=crust:extensions&csrf={csrf}">{state_btn}</a>
                  <a class="btn danger" href="crust:action?op=ext_remove&id={id_enc}&ret=crust:extensions&csrf={csrf}">Remove</a>
                </div>
              </div>
              <details style="margin-top:8px">
                <summary>Details &amp; Keyboard shortcuts</summary>
                <form method="GET" action="crust:action" style="margin-top:8px">
                  <input type="hidden" name="csrf" value="{csrf}">
                  <input type="hidden" name="op" value="ext_details_save">
                  <input type="hidden" name="id" value="{id}">
                  <input type="hidden" name="ret" value="crust:extensions">
                  <div class="row">
                    <span>Site access</span>
                    <select name="site_access">
                      <option value="On click" {sa_click}>On click</option>
                      <option value="On specific sites" {sa_spec}>On specific sites</option>
                      <option value="On all sites" {sa_all}>On all sites</option>
                    </select>
                  </div>
                  <div class="row">
                    <span>Allow in Incognito</span>
                    <input type="checkbox" name="allow_incognito" value="1" {inc}>
                  </div>
                  <div class="row">
                    <span>Allow access to file URLs</span>
                    <input type="checkbox" name="allow_file_urls" value="1" {file_u}>
                  </div>
                  <div class="row">
                    <span>Keyboard shortcut</span>
                    <input type="text" name="shortcut" value="{shortcut}" placeholder="e.g. Alt+Shift+E">
                  </div>
                  <div style="margin-top:8px"><button class="btn primary" type="submit">Save details</button></div>
                </form>
              </details>
            </div>"##,
            name = escape(&ext.name),
            ver = escape(&ext.version),
            badge = badge,
            desc = escape(&ext.description),
            id = escape(&ext.id),
            id_enc = settings::url_encode(&ext.id),
            pin_btn = pin_btn,
            state_btn = state_btn,
            sa_click = selected(ext.site_access == "On click"),
            sa_spec = selected(ext.site_access == "On specific sites"),
            sa_all = selected(ext.site_access == "On all sites"),
            inc = checked(ext.allow_incognito),
            file_u = checked(ext.allow_file_urls),
            shortcut = escape(&ext.shortcut),
            csrf = csrf,
        ));
    }

    format!(
        r##"<!doctype html>
<title>Extensions - Crust</title>
<style>{css}</style>
<div class="shell">
  <aside class="sidebar">
    <h1><span class="brand-ic">{logo}</span><span>Extensions</span></h1>
    <nav class="nav">
      <a href="crust:extensions"><span class="ic">{ic_extensions}</span>My extensions</a>
      <a href="#shortcuts"><span class="ic">{ic_settings}</span>Keyboard shortcuts</a>
      <a href="crust:settings"><span class="ic">{ic_back}</span>Back to Settings</a>
    </nav>
  </aside>
  <main class="main">
    {notice}
    <h2>Installed extensions</h2>
    {cards}
    <div id="shortcuts" class="card">
      <strong>Register a local extension</strong>
      <form method="GET" action="crust:action" class="inline-form">
        <input type="hidden" name="csrf" value="{csrf}">
        <input type="hidden" name="op" value="ext_add">
        <input type="hidden" name="ret" value="crust:extensions">
        <input type="text" name="name" placeholder="Extension name">
        <input type="text" name="description" placeholder="Description" style="min-width:220px">
        <input type="text" name="shortcut" placeholder="Shortcut (e.g. Alt+Shift+X)">
        <button class="btn primary" type="submit">Add extension</button>
      </form>
    </div>
  </main>
</div>"##,
        css = base_css(theme),
        logo = format_args!("<img src='{}' alt=''>", *LOGO),
        ic_extensions = icon!("extensions"),
        ic_settings = icon!("settings"),
        ic_back = icon!("back"),
        notice = notice,
        cards = cards,
        csrf = csrf,
    )
}

fn render_downloads(store: &Store, theme: &ThemePalette) -> String {
    let csrf = csrf_token();
    let s = store.settings();
    let mut rows = String::new();
    if s.downloads_log.is_empty() {
        rows.push_str("<p class='muted'>No downloads yet. Saved pages and exported files will appear here.</p>");
    } else {
        for dl in s.downloads_log.iter().rev() {
            rows.push_str(&format!(
                "<div class='row'><div><strong>{}</strong><div class='muted'>{}</div><div class='muted'>Saved to: {}</div></div></div>",
                escape(&dl.filename),
                escape(&dl.url),
                escape(&dl.saved_path),
            ));
        }
    }
    format!(
        r##"<!doctype html>
<title>Downloads - Crust</title>
<style>{css}</style>
<div style="max-width:860px;margin:0 auto;padding:32px 24px">
  <div class="row">
    <div><h1 style="margin:0">Downloads</h1><div class="muted">Download folder: {loc}</div></div>
    <div>
      <a class="btn" href="crust:settings#downloads">Download settings</a>
      <a class="btn danger" href="crust:action?op=downloads_clear&ret=crust:downloads&csrf={csrf}">Clear list</a>
    </div>
  </div>
  <div class="card" style="margin-top:16px">{rows}</div>
</div>"##,
        css = base_css(theme),
        loc = escape(&s.downloads.location),
        rows = rows,
        csrf = csrf,
    )
}

fn render_history(shelves: &Shelves, theme: &ThemePalette) -> String {
    let csrf = csrf_token();
    let visits = shelves.visits();
    let mut rows = String::new();
    if visits.is_empty() {
        rows.push_str("<p class='muted'>Your browsing history is empty.</p>");
    } else {
        for entry in &visits {
            rows.push_str(&format!(
                "<div class='row'><div>{}<div class='muted'>{}</div></div></div>",
                link(entry),
                escape(&entry.url),
            ));
        }
    }
    format!(
        r##"<!doctype html>
<title>History - Crust</title>
<style>{css}</style>
<div style="max-width:860px;margin:0 auto;padding:32px 24px">
  <div class="row">
    <h1 style="margin:0">History</h1>
    <a class="btn danger" href="crust:action?op=clear_browsing_data&ret=crust:history&csrf={csrf}">Delete browsing data</a>
  </div>
  <div class="card" style="margin-top:16px">{rows}</div>
</div>"##,
        css = base_css(theme),
        rows = rows,
        csrf = csrf,
    )
}

fn render_bookmarks(shelves: &Shelves, theme: &ThemePalette) -> String {
    let csrf = csrf_token();
    let items = shelves.bookmarks();
    let mut rows = String::new();
    if items.is_empty() {
        rows.push_str(
            "<p class='muted'>No bookmarks yet. Press Ctrl+D on any page to bookmark it.</p>",
        );
    } else {
        for entry in &items {
            rows.push_str(&format!(
                "<div class='row'><div>{}<div class='muted'>{}</div></div>                 <a class='btn danger' href='crust:action?op=bookmark_remove&url={}&ret=crust:bookmarks&csrf={csrf}'>Remove</a></div>",
                link(entry),
                escape(&entry.url),
                settings::url_encode(&entry.url),
            ));
        }
    }
    format!(
        r##"<!doctype html>
<title>Bookmarks - Crust</title>
<style>{css}</style>
<div style="max-width:860px;margin:0 auto;padding:32px 24px">
  <div class="row">
    <h1 style="margin:0">Bookmarks</h1>
    <a class="btn" href="crust:settings#appearance">Favorites bar settings</a>
  </div>
  <div class="card" style="margin-top:16px">{rows}</div>
</div>"##,
        css = base_css(theme),
        rows = rows,
    )
}

fn render_task_manager(store: &Store, blocked: usize, theme: &ThemePalette) -> String {
    let s = store.settings();
    let cores = settings::available_cores();
    let profile = store.active_profile();
    format!(
        r##"<!doctype html>
<title>Task Manager - Crust</title>
<style>{css}</style>
<div style="max-width:860px;margin:0 auto;padding:32px 24px">
  <h1>Crust Task Manager</h1>
  <div class="card">
    <div class="row"><strong>Browser Process (All-Rust)</strong><span class="pill">Active</span></div>
    <div class="row"><span>Active Profile</span><span>{profile}</span></div>
    <div class="row"><span>Worker Concurrency Limit</span><span>{workers} / {cores} CPU cores</span></div>
    <div class="row"><span>Memory Saver</span><span>{mem}</span></div>
    <div class="row"><span>Ads &amp; Trackers Blocked</span><span>{blocked}</span></div>
    <div class="row"><span>Installed Extensions</span><span>{ext_count}</span></div>
  </div>
</div>"##,
        css = base_css(theme),
        profile = escape(&profile.name),
        workers = s.performance.worker_threads,
        cores = cores,
        mem = if s.performance.memory_saver {
            "Enabled"
        } else {
            "Disabled"
        },
        blocked = blocked,
        ext_count = s.extensions.len(),
    )
}

fn link(entry: &Entry) -> String {
    let name = match entry.title.trim() {
        "" => &entry.url,
        title => title,
    };
    format!("<a href='{}'>{}</a>", escape(&entry.url), escape(name))
}

pub fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::address;

    #[test]
    fn internal_pages_and_actions_round_trip() {
        let dir = std::env::temp_dir().join(format!(
            "crust-internal-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(Some(&dir));
        let shelves = Shelves::open(Some(&dir));
        let shields = Shields::open(Some(&dir), None);
        let rt = tokio::runtime::Runtime::new().unwrap();

        rt.block_on(async {
            for page in [
                SETTINGS,
                EXTENSIONS,
                HISTORY,
                BOOKMARKS,
                DOWNLOADS,
                TASK_MANAGER,
                NEW_TAB,
            ] {
                let reply = handle(&address::own(page), &store, &shelves, &shields, 3).await;
                assert!(!reply.html.is_empty(), "{page} rendered empty HTML");
                assert!(!reply.chrome_changed);
            }

            let settings_html = handle(&address::own(SETTINGS), &store, &shelves, &shields, 5)
                .await
                .html;
            for heading in [
                "You and Crust",
                "Autofill and passwords",
                "Privacy and security",
                "Shields",
                "Performance",
                "Appearance",
                "Search engine",
                "Default browser",
                "On startup",
                "Languages",
                "Downloads",
                "Accessibility",
                "System",
                "Reset settings",
                "About Crust",
            ] {
                assert!(
                    settings_html.contains(heading),
                    "crust:settings missing section {heading}"
                );
            }

            let tok = csrf_token();
            let act = |q: &str| Url::parse(&format!("crust:action?csrf={tok}&{q}")).unwrap();

            // Unauthenticated action without CSRF token must be blocked with zero state change.
            let forged = handle(
                &Url::parse("crust:action?op=profile_create&name=Evil&ret=https://evil.example")
                    .unwrap(),
                &store,
                &shelves,
                &shields,
                0,
            )
            .await;
            assert!(!forged.chrome_changed);
            assert_eq!(forged.canonical_url.as_deref(), Some(SETTINGS));
            assert_ne!(store.active_profile().name, "Evil");

            // Non-crust `ret` redirect is clamped back to `crust:settings`.
            let clamped = handle(
                &act("op=profile_create&name=Work&ret=https://evil.example"),
                &store,
                &shelves,
                &shields,
                0,
            )
            .await;
            assert!(clamped.chrome_changed);
            assert_eq!(clamped.canonical_url.as_deref(), Some(SETTINGS));
            assert_eq!(store.active_profile().name, "Work");

            // Non-HTTP search engine templates (e.g. javascript:) are rejected.
            let bad_search = handle(
                &act("op=search_add&name=XSS&keyword=x&url_template=javascript:alert(1)&ret=crust:settings"),
                &store,
                &shelves,
                &shields,
                0,
            )
            .await;
            assert!(!bad_search.chrome_changed);
            assert!(!store.settings().search.engines.iter().any(|e| e.keyword == "x"));

            let _ = handle(
                &act("op=appearance_save&show_bookmarks_bar=1&vertical_tabs=1&default_zoom=125&font_size=Large&ret=crust:settings"),
                &store,
                &shelves,
                &shields,
                0,
            )
            .await;
            let app = store.settings().appearance;
            assert!(app.show_bookmarks_bar && app.vertical_tabs && app.default_zoom == 125);

            // Shields global defaults, custom filter rules, and per-site override cleanup
            let _ = handle(
                &act("op=shields_defaults_save&enabled=1&ad_block=aggressive&upgrade_https=1&cookie_block=all&block_fingerprinting=1&ret=crust:settings#shields"),
                &store,
                &shelves,
                &shields,
                0,
            )
            .await;
            let d = shields.settings().defaults;
            assert_eq!(d.ad_block, AdBlockLevel::Aggressive);
            assert_eq!(d.cookie_block, CookieBlockLevel::All);

            let _ = handle(
                &act("op=shields_custom_save&rules=%7C%7Cads.example%5E&ret=crust:settings#shields"),
                &store,
                &shelves,
                &shields,
                0,
            )
            .await;
            assert!(shields.settings().custom_filters.iter().any(|r| r == "||ads.example^"));

            shields.update(|sh| {
                sh.update_site("news.example", |o| o.enabled = Some(false));
                sh.add_site_cosmetic_filter("news.example", "#banner");
            });
            let _ = handle(
                &act("op=shields_site_remove&host=news.example&ret=crust:settings#shields"),
                &store,
                &shelves,
                &shields,
                0,
            )
            .await;
            let _ = handle(
                &act("op=shields_cosmetic_clear&host=news.example&ret=crust:settings#shields"),
                &store,
                &shelves,
                &shields,
                0,
            )
            .await;
            assert!(!shields.settings().site_overrides.contains_key("news.example"));
            assert!(shields.settings().site_cosmetic_filters_for("news.example").is_empty());

            let _ = handle(
                &act("op=ext_add&name=MyHelper&description=Local+test&shortcut=Alt+M&ret=crust:extensions"),
                &store,
                &shelves,
                &shields,
                0,
            )
            .await;
            let ext_id = store
                .settings()
                .extensions
                .iter()
                .find(|e| e.name == "MyHelper")
                .expect("added extension")
                .id
                .clone();
            let _ = handle(
                &act(&format!("op=ext_toggle&id={ext_id}&ret=crust:extensions")),
                &store,
                &shelves,
                &shields,
                0,
            )
            .await;
            let _ = handle(
                &act(&format!("op=ext_pin&id={ext_id}&ret=crust:extensions")),
                &store,
                &shelves,
                &shields,
                0,
            )
            .await;
            let ext = store
                .settings()
                .extensions
                .into_iter()
                .find(|e| e.id == ext_id)
                .unwrap();
            assert!(!ext.enabled && ext.pinned);

            // Reset without confirm keeps changes; with confirm resets defaults.
            let no_confirm = handle(
                &act("op=reset_settings&ret=crust:settings"),
                &store,
                &shelves,
                &shields,
                0,
            )
            .await;
            assert!(!no_confirm.chrome_changed);
            assert!(store.settings().appearance.vertical_tabs);

            let confirmed = handle(
                &act("op=reset_settings&confirm=1&ret=crust:settings"),
                &store,
                &shelves,
                &shields,
                0,
            )
            .await;
            assert!(confirmed.chrome_changed);
            assert!(!store.settings().appearance.vertical_tabs);

            // Every rendered crust:action link/form must carry the CSRF token.
            let fresh_settings = handle(&address::own(SETTINGS), &store, &shelves, &shields, 0)
                .await
                .html;
            assert!(fresh_settings.contains(&format!("name=\"csrf\" value=\"{tok}\"")));
            for seg in fresh_settings.split("href=").skip(1) {
                let q = seg.chars().next().unwrap_or('"');
                if let Some(val) = seg[1..].split(q).next()
                    && val.starts_with("crust:action?")
                {
                    assert!(val.contains(&format!("csrf={tok}")), "missing csrf in {val}");
                }
            }
        });

        assert!(dir.join("settings.json").is_file());
        assert!(dir.join("profiles.json").is_file());
        assert!(dir.join("shields.json").is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
