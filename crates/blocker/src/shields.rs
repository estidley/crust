//! Brave Shields-style ad, tracker, script, cookie, HTTPS, and fingerprinting
//! protection powered locally by `crust-blocker` (`adblock-rust`).

use crate::Blocker;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use url::Url;

pub const STARTER_LIST: &str = include_str!("../../../crates/crust/lists/starter.txt");
pub const TRACKERS_LIST: &str = include_str!("../../../crates/crust/lists/trackers.txt");
pub const ANNOYANCES_LIST: &str = include_str!("../../../crates/crust/lists/annoyances.txt");
pub const AGGRESSIVE_LIST: &str = include_str!("../../../crates/crust/lists/aggressive.txt");

/// Maximum number of individual blocked request entries kept per tab for display.
pub const MAX_LOGGED_ITEMS: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AdBlockLevel {
    Aggressive,
    Standard,
    Disabled,
}

impl AdBlockLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Aggressive => "aggressive",
            Self::Standard => "standard",
            Self::Disabled => "disabled",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Aggressive => "Aggressive",
            Self::Standard => "Standard",
            Self::Disabled => "Disabled",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "aggressive" => Self::Aggressive,
            "disabled" | "off" => Self::Disabled,
            _ => Self::Standard,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CookieBlockLevel {
    CrossSite,
    All,
    AllowAll,
}

impl CookieBlockLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CrossSite => "cross_site",
            Self::All => "all",
            Self::AllowAll => "allow_all",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::CrossSite => "Block cross-site",
            Self::All => "Block all",
            Self::AllowAll => "Allow all",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "all" | "block_all" => Self::All,
            "allow" | "allow_all" => Self::AllowAll,
            _ => Self::CrossSite,
        }
    }
}

/// Global privacy-first defaults for Crust Shields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShieldDefaults {
    pub enabled: bool,
    pub ad_block: AdBlockLevel,
    pub upgrade_https: bool,
    pub block_scripts: bool,
    pub cookie_block: CookieBlockLevel,
    pub block_fingerprinting: bool,
}

impl Default for ShieldDefaults {
    fn default() -> Self {
        Self {
            enabled: true,
            ad_block: AdBlockLevel::Standard,
            upgrade_https: true,
            block_scripts: false,
            cookie_block: CookieBlockLevel::CrossSite,
            block_fingerprinting: true,
        }
    }
}

/// Per-site overrides for Crust Shields. `None` inherits the global default.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SiteShieldOverride {
    pub enabled: Option<bool>,
    pub ad_block: Option<AdBlockLevel>,
    pub upgrade_https: Option<bool>,
    pub block_scripts: Option<bool>,
    pub cookie_block: Option<CookieBlockLevel>,
    pub block_fingerprinting: Option<bool>,
}

impl SiteShieldOverride {
    pub fn is_empty(&self) -> bool {
        self.enabled.is_none()
            && self.ad_block.is_none()
            && self.upgrade_https.is_none()
            && self.block_scripts.is_none()
            && self.cookie_block.is_none()
            && self.block_fingerprinting.is_none()
    }
}

/// Built-in local filter lists that can be toggled in Global Shields settings.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FilterListConfig {
    pub starter: bool,
    pub trackers: bool,
    pub annoyances: bool,
}

impl Default for FilterListConfig {
    fn default() -> Self {
        Self {
            starter: true,
            trackers: true,
            annoyances: true,
        }
    }
}

/// Persisted Shields configuration (global defaults, filter lists, per-site exceptions,
/// global custom filters, and per-site element-picker cosmetic filters).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShieldsSettings {
    pub defaults: ShieldDefaults,
    pub lists: FilterListConfig,
    pub site_overrides: BTreeMap<String, SiteShieldOverride>,
    pub custom_filters: Vec<String>,
    pub site_cosmetic_filters: BTreeMap<String, Vec<String>>,
}

/// Resolved Shields configuration for a single site.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EffectiveShields {
    pub enabled: bool,
    pub ad_block: AdBlockLevel,
    pub upgrade_https: bool,
    pub block_scripts: bool,
    pub cookie_block: CookieBlockLevel,
    pub block_fingerprinting: bool,
}

impl EffectiveShields {
    pub fn should_block_ads(self) -> bool {
        self.enabled && self.ad_block != AdBlockLevel::Disabled
    }

    pub fn is_aggressive(self) -> bool {
        self.enabled && self.ad_block == AdBlockLevel::Aggressive
    }

    pub fn should_upgrade_https(self, url: &Url) -> bool {
        if !self.enabled || !self.upgrade_https || url.scheme() != "http" {
            return false;
        }
        let host = url.host_str().unwrap_or_default();
        !is_local_host(host)
    }

    pub fn should_block_scripts(self) -> bool {
        self.enabled && self.block_scripts
    }

    pub fn should_send_cookies(self, same_site: bool) -> bool {
        if !self.enabled {
            return true;
        }
        match self.cookie_block {
            CookieBlockLevel::CrossSite => same_site,
            CookieBlockLevel::All => false,
            CookieBlockLevel::AllowAll => true,
        }
    }

    pub fn should_allow_script_cookies(self) -> bool {
        !self.enabled || self.cookie_block != CookieBlockLevel::All
    }

    pub fn should_block_fingerprinting(self) -> bool {
        self.enabled && self.block_fingerprinting
    }
}

impl ShieldsSettings {
    pub fn effective_for(&self, host: &str) -> EffectiveShields {
        let d = &self.defaults;
        if self.site_overrides.is_empty() {
            return EffectiveShields {
                enabled: d.enabled,
                ad_block: d.ad_block,
                upgrade_https: d.upgrade_https,
                block_scripts: d.block_scripts,
                cookie_block: d.cookie_block,
                block_fingerprinting: d.block_fingerprinting,
            };
        }
        let key = normalize_host(host);
        let ov = self.site_overrides.get(&key);
        EffectiveShields {
            enabled: ov.and_then(|o| o.enabled).unwrap_or(d.enabled),
            ad_block: ov.and_then(|o| o.ad_block).unwrap_or(d.ad_block),
            upgrade_https: ov.and_then(|o| o.upgrade_https).unwrap_or(d.upgrade_https),
            block_scripts: ov.and_then(|o| o.block_scripts).unwrap_or(d.block_scripts),
            cookie_block: ov.and_then(|o| o.cookie_block).unwrap_or(d.cookie_block),
            block_fingerprinting: ov
                .and_then(|o| o.block_fingerprinting)
                .unwrap_or(d.block_fingerprinting),
        }
    }

    pub fn effective_for_url(&self, url: &Url) -> EffectiveShields {
        if !matches!(url.scheme(), "http" | "https") {
            return EffectiveShields {
                enabled: false,
                ad_block: AdBlockLevel::Disabled,
                upgrade_https: false,
                block_scripts: false,
                cookie_block: CookieBlockLevel::AllowAll,
                block_fingerprinting: false,
            };
        }
        let Some(host) = url.host_str() else {
            return EffectiveShields {
                enabled: false,
                ad_block: AdBlockLevel::Disabled,
                upgrade_https: false,
                block_scripts: false,
                cookie_block: CookieBlockLevel::AllowAll,
                block_fingerprinting: false,
            };
        };
        let trimmed = host.trim().trim_end_matches('.');
        if trimmed.is_empty() {
            return EffectiveShields {
                enabled: false,
                ad_block: AdBlockLevel::Disabled,
                upgrade_https: false,
                block_scripts: false,
                cookie_block: CookieBlockLevel::AllowAll,
                block_fingerprinting: false,
            };
        }
        self.effective_for(trimmed)
    }

    pub fn update_site(&mut self, host: &str, f: impl FnOnce(&mut SiteShieldOverride)) {
        let key = normalize_host(host);
        if key.is_empty() {
            return;
        }
        let entry = self.site_overrides.entry(key.clone()).or_default();
        f(entry);
        if entry.is_empty() {
            self.site_overrides.remove(&key);
        }
    }

    pub fn remove_site_override(&mut self, host: &str) {
        let key = normalize_host(host);
        self.site_overrides.remove(&key);
    }

    pub fn add_site_cosmetic_filter(&mut self, host: &str, selector: &str) -> Option<String> {
        let key = normalize_host(host);
        let rule = cosmetic_filter_for(&key, selector)?;
        let list = self.site_cosmetic_filters.entry(key).or_default();
        if !list.iter().any(|existing| existing == &rule) {
            list.push(rule.clone());
        }
        Some(rule)
    }

    pub fn clear_site_cosmetic_filters(&mut self, host: &str) -> usize {
        let key = normalize_host(host);
        self.site_cosmetic_filters
            .remove(&key)
            .map_or(0, |v| v.len())
    }

    pub fn site_cosmetic_filters_for(&self, host: &str) -> &[String] {
        let key = normalize_host(host);
        self.site_cosmetic_filters
            .get(&key)
            .map_or(&[], Vec::as_slice)
    }

    pub fn all_custom_rules(&self) -> String {
        let mut out = String::new();
        for line in &self.custom_filters {
            let trimmed = line.trim();
            if !trimmed.is_empty() {
                out.push_str(trimmed);
                out.push('\n');
            }
        }
        for rules in self.site_cosmetic_filters.values() {
            for rule in rules {
                let trimmed = rule.trim();
                if !trimmed.is_empty() {
                    out.push_str(trimmed);
                    out.push('\n');
                }
            }
        }
        out
    }
}

/// Why a request was stopped by Crust Shields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockReason {
    AdOrTracker,
    ScriptBlocked,
}

impl BlockReason {
    pub fn label(self) -> &'static str {
        match self {
            Self::AdOrTracker => "Ad / Tracker",
            Self::ScriptBlocked => "Script blocked",
        }
    }
}

/// One blocked request recorded for the current page in a tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockedItem {
    pub url: String,
    pub kind: String,
    pub reason: BlockReason,
}

/// Live per-tab blocked request counter and log.
#[derive(Clone, Debug, Default)]
pub struct TabShieldLog {
    pub total: usize,
    pub items: Vec<BlockedItem>,
}

impl TabShieldLog {
    pub fn record(&mut self, url: String, kind: &str, reason: BlockReason) {
        self.total += 1;
        if self.items.len() < MAX_LOGGED_ITEMS {
            self.items.push(BlockedItem {
                url,
                kind: kind.to_owned(),
                reason,
            });
        }
    }

    pub fn clear(&mut self) {
        self.total = 0;
        self.items.clear();
    }
}

/// Compiled Standard and lazy Aggressive `crust-blocker` engines built from
/// the active filter lists, optional `Filter Lists/*.txt` files, and user custom rules.
///
/// The Aggressive engine is compiled lazily on first Aggressive-mode request so
/// startup only pays to compile the Standard engine.
pub struct BlockerSet {
    standard: Blocker,
    aggressive_lists: Vec<String>,
    aggressive: std::sync::OnceLock<Blocker>,
}

impl BlockerSet {
    pub fn build(config: &ShieldsSettings, lists_dir: Option<&Path>) -> Self {
        let mut standard_lists: Vec<String> = Vec::new();
        if config.lists.starter {
            standard_lists.push(STARTER_LIST.to_owned());
        }
        if config.lists.trackers {
            standard_lists.push(TRACKERS_LIST.to_owned());
        }
        if config.lists.annoyances {
            standard_lists.push(ANNOYANCES_LIST.to_owned());
        }
        if let Some(files) = lists_dir.and_then(|folder| fs::read_dir(folder).ok()) {
            let texts = files
                .flatten()
                .map(|file| file.path())
                .filter(|path| path.extension().is_some_and(|ext| ext == "txt"))
                .filter_map(|path| fs::read_to_string(path).ok());
            standard_lists.extend(texts);
        }
        let custom = config.all_custom_rules();
        if !custom.is_empty() {
            standard_lists.push(custom);
        }

        let standard = Blocker::new(standard_lists.iter().map(String::as_str));

        let mut aggressive_lists = standard_lists;
        aggressive_lists.push(AGGRESSIVE_LIST.to_owned());

        Self {
            standard,
            aggressive_lists,
            aggressive: std::sync::OnceLock::new(),
        }
    }

    fn engine(&self, aggressive: bool) -> &Blocker {
        if aggressive {
            self.aggressive
                .get_or_init(|| Blocker::new(self.aggressive_lists.iter().map(String::as_str)))
        } else {
            &self.standard
        }
    }

    pub fn blocks(&self, url: &str, page: &str, kind: &str, aggressive: bool) -> bool {
        self.engine(aggressive)
            .blocks(url, page, kind)
            .unwrap_or(false)
    }

    pub fn hidden_elements(&self, page: &str, aggressive: bool) -> Vec<String> {
        self.engine(aggressive).hidden_elements(page)
    }
}

/// Normalizes a site hostname for consistent per-site override keys.
pub fn normalize_host(raw: &str) -> String {
    raw.trim().trim_end_matches('.').to_ascii_lowercase()
}

/// Extracts the normalized hostname for `http`/`https` URLs.
pub fn host_key(url: &Url) -> Option<String> {
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = url.host_str()?;
    let norm = normalize_host(host);
    (!norm.is_empty()).then_some(norm)
}

pub fn is_local_host(host: &str) -> bool {
    let h = normalize_host(host);
    h == "localhost" || h == "127.0.0.1" || h == "[::1]" || h == "::1" || h.ends_with(".localhost")
}

/// Sanitizes a CSS selector intended for a cosmetic filter rule.
pub fn sanitize_selector(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 256
        || trimmed.contains('\n')
        || trimmed.contains('\r')
        || trimmed.contains("##")
    {
        return None;
    }
    Some(trimmed.to_owned())
}

/// Formats a per-site Adblock/uBO cosmetic filter (`host##selector`).
pub fn cosmetic_filter_for(host: &str, selector: &str) -> Option<String> {
    let host = normalize_host(host);
    if host.is_empty() || host.contains(char::is_whitespace) || host.contains('#') {
        return None;
    }
    let selector = sanitize_selector(selector)?;
    Some(format!("{host}##{selector}"))
}

/// Builds a compact, stable CSS selector for a picked DOM element.
pub fn build_selector(
    tag: &str,
    id: Option<&str>,
    classes: &[String],
    nth_of_type: Option<usize>,
    parent_selector: Option<&str>,
) -> String {
    let tag = tag.trim().to_ascii_lowercase();
    let tag = if tag.is_empty() { "div" } else { tag.as_str() };

    if let Some(id) = id.map(str::trim).filter(|id| is_simple_css_ident(id)) {
        return format!("#{id}");
    }

    let valid_classes: Vec<&str> = classes
        .iter()
        .map(String::as_str)
        .filter(|c| is_simple_css_ident(c) && !c.starts_with("crust-"))
        .take(3)
        .collect();

    let mut own = tag.to_owned();
    if !valid_classes.is_empty() {
        for class in valid_classes {
            own.push('.');
            own.push_str(class);
        }
    } else if let Some(nth) = nth_of_type.filter(|&n| n > 0) {
        own.push_str(&format!(":nth-of-type({nth})"));
    }

    if let Some(parent) = parent_selector
        .map(str::trim)
        .filter(|p| !p.is_empty() && *p != "html" && *p != "body")
    {
        format!("{parent} > {own}")
    } else {
        own
    }
}

fn is_simple_css_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    let valid_first = first.is_ascii_alphabetic() || first == '_' || first == '-';
    valid_first && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') && s.len() <= 64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn privacy_first_defaults() {
        let s = ShieldsSettings::default();
        let eff = s.effective_for("example.com");
        assert!(eff.enabled);
        assert_eq!(eff.ad_block, AdBlockLevel::Standard);
        assert!(eff.upgrade_https);
        assert!(!eff.block_scripts);
        assert_eq!(eff.cookie_block, CookieBlockLevel::CrossSite);
        assert!(eff.block_fingerprinting);
    }

    #[test]
    fn per_site_overrides_persist_and_override_defaults() {
        let mut s = ShieldsSettings::default();
        s.update_site("News.Example.com.", |o| {
            o.enabled = Some(false);
            o.block_scripts = Some(true);
        });
        let eff = s.effective_for("news.example.com");
        assert!(!eff.enabled);
        assert!(!eff.should_block_ads());
        assert!(!eff.should_block_scripts());
        assert!(eff.should_send_cookies(false));

        // Round-trip through JSON
        let json = serde_json::to_string(&s).unwrap();
        let restored: ShieldsSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(restored, s);

        // Re-enabling shields activates per-site script block
        let mut restored = restored;
        restored.update_site("news.example.com", |o| o.enabled = Some(true));
        let eff2 = restored.effective_for("news.example.com");
        assert!(eff2.enabled);
        assert!(eff2.should_block_scripts());
    }

    #[test]
    fn policy_decisions_https_cookies_scripts() {
        let mut s = ShieldsSettings::default();
        let eff = s.effective_for("example.com");

        // HTTPS upgrade skips localhost and already-https
        assert!(eff.should_upgrade_https(&url("http://example.com/a")));
        assert!(!eff.should_upgrade_https(&url("https://example.com/a")));
        assert!(!eff.should_upgrade_https(&url("http://localhost:3000/")));
        assert!(!eff.should_upgrade_https(&url("http://127.0.0.1/")));

        // Cross-site cookies blocked by default, same-site allowed
        assert!(eff.should_send_cookies(true));
        assert!(!eff.should_send_cookies(false));
        assert!(eff.should_allow_script_cookies());

        // Block all cookies
        s.update_site("strict.example", |o| {
            o.cookie_block = Some(CookieBlockLevel::All);
            o.block_scripts = Some(true);
        });
        let strict = s.effective_for("strict.example");
        assert!(!strict.should_send_cookies(true));
        assert!(!strict.should_send_cookies(false));
        assert!(!strict.should_allow_script_cookies());
        assert!(strict.should_block_scripts());

        // Allow all cookies
        s.update_site("open.example", |o| {
            o.cookie_block = Some(CookieBlockLevel::AllowAll);
        });
        let open = s.effective_for("open.example");
        assert!(open.should_send_cookies(true));
        assert!(open.should_send_cookies(false));
    }

    #[test]
    fn element_picker_selector_and_cosmetic_filter_generation() {
        assert_eq!(
            build_selector("div", Some("promo-banner"), &["box".into()], None, None),
            "#promo-banner"
        );
        assert_eq!(
            build_selector(
                "aside",
                None,
                &[
                    "ad-box".into(),
                    "crust-picker-hover".into(),
                    "sticky".into()
                ],
                Some(2),
                Some("#sidebar")
            ),
            "#sidebar > aside.ad-box.sticky"
        );
        assert_eq!(
            build_selector("section", None, &[], Some(3), Some("main")),
            "main > section:nth-of-type(3)"
        );

        let rule = cosmetic_filter_for("News.Example.com", "#promo-banner").unwrap();
        assert_eq!(rule, "news.example.com###promo-banner");
        assert!(cosmetic_filter_for("example.com", "bad\nrule").is_none());
        assert!(cosmetic_filter_for("example.com", "").is_none());
    }

    #[test]
    fn cosmetic_filter_applied_by_blocker_engine() {
        let mut s = ShieldsSettings::default();
        let added = s
            .add_site_cosmetic_filter("site.example", ".annoying-overlay")
            .unwrap();
        assert_eq!(added, "site.example##.annoying-overlay");

        let blocker = BlockerSet::build(&s, None);
        let hidden = blocker.hidden_elements("https://site.example/article", false);
        assert!(hidden.iter().any(|sel| sel == ".annoying-overlay"));
        let other = blocker.hidden_elements("https://other.example/article", false);
        assert!(!other.iter().any(|sel| sel == ".annoying-overlay"));

        // Aggressive mode blocks first-party tracker host that Standard only blocks third-party
        assert!(!blocker.blocks(
            "https://doubleclick.net/ad.js",
            "https://doubleclick.net/",
            "script",
            false
        ));
        assert!(blocker.blocks(
            "https://doubleclick.net/ad.js",
            "https://doubleclick.net/",
            "script",
            true
        ));
    }

    #[test]
    fn tab_shield_log_tracks_counts_and_caps_items() {
        let mut log = TabShieldLog::default();
        for i in 0..(MAX_LOGGED_ITEMS + 25) {
            log.record(
                format!("https://ads.example/{i}.js"),
                "script",
                BlockReason::AdOrTracker,
            );
        }
        assert_eq!(log.total, MAX_LOGGED_ITEMS + 25);
        assert_eq!(log.items.len(), MAX_LOGGED_ITEMS);
        log.clear();
        assert_eq!(log.total, 0);
        assert!(log.items.is_empty());
    }
}

/// Live Shields state shared by the network layer, pages, the toolbar panel, and
/// `crust:settings`. Saves to `Shields.json` in the profile folder.
pub struct Shields {
    file: Option<std::path::PathBuf>,
    lists_dir: Option<std::path::PathBuf>,
    settings: std::sync::RwLock<ShieldsSettings>,
    blockers: std::sync::RwLock<std::sync::Arc<BlockerSet>>,
    logs: std::sync::Mutex<std::collections::HashMap<i32, TabShieldLog>>,
    total: std::sync::atomic::AtomicUsize,
}

impl Shields {
    pub fn open(folder: Option<&Path>, lists_dir: Option<&Path>) -> Self {
        let file = folder.map(|f| f.join("Shields.json"));
        let settings: ShieldsSettings = file
            .as_ref()
            .and_then(|f| fs::read_to_string(f).ok())
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        Self::with_settings(settings, file, lists_dir.map(Path::to_path_buf))
    }

    pub fn with_settings(
        settings: ShieldsSettings,
        file: Option<std::path::PathBuf>,
        lists_dir: Option<std::path::PathBuf>,
    ) -> Self {
        let blockers = BlockerSet::build(&settings, lists_dir.as_deref());
        Self {
            file,
            lists_dir,
            settings: std::sync::RwLock::new(settings),
            blockers: std::sync::RwLock::new(std::sync::Arc::new(blockers)),
            logs: std::sync::Mutex::default(),
            total: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    pub fn settings(&self) -> ShieldsSettings {
        self.settings.read().expect("no panics while held").clone()
    }

    pub fn effective_for_url(&self, url: &Url) -> EffectiveShields {
        self.settings
            .read()
            .expect("no panics while held")
            .effective_for_url(url)
    }

    /// Changes settings, saves them, and rebuilds the filter engines when rules changed.
    pub fn update(&self, f: impl FnOnce(&mut ShieldsSettings)) {
        let (snapshot, rebuild) = {
            let mut settings = self.settings.write().expect("no panics while held");
            let before_rules = (settings.lists.clone(), settings.all_custom_rules());
            f(&mut settings);
            let after_rules = (settings.lists.clone(), settings.all_custom_rules());
            (settings.clone(), before_rules != after_rules)
        };
        if rebuild {
            let fresh = BlockerSet::build(&snapshot, self.lists_dir.as_deref());
            *self.blockers.write().expect("no panics while held") = std::sync::Arc::new(fresh);
        }
        if let Some(file) = &self.file
            && let Ok(text) = serde_json::to_string_pretty(&snapshot)
        {
            let _ = fs::write(file, text);
        }
    }

    pub fn blockers(&self) -> std::sync::Arc<BlockerSet> {
        std::sync::Arc::clone(&self.blockers.read().expect("no panics while held"))
    }

    /// Decides whether `page` may load `url`, logging it for the page when stopped.
    pub fn check_request(
        &self,
        url: &Url,
        page: &Url,
        kind: &str,
        same_site: bool,
        tab: i32,
    ) -> Option<BlockReason> {
        let policy = self.effective_for_url(page);
        self.check_request_with_policy(policy, url, page, kind, same_site, tab)
    }

    /// Same as [`Self::check_request`], reusing an already-resolved [`EffectiveShields`] policy
    /// so hot network request callbacks avoid taking the settings lock twice.
    pub fn check_request_with_policy(
        &self,
        policy: EffectiveShields,
        url: &Url,
        page: &Url,
        kind: &str,
        same_site: bool,
        tab: i32,
    ) -> Option<BlockReason> {
        if !policy.enabled {
            return None;
        }
        let reason = if kind == "script" && policy.should_block_scripts() {
            Some(BlockReason::ScriptBlocked)
        } else if policy.should_block_ads() {
            let aggressive = policy.is_aggressive();
            // Standard mode leaves a site's own requests alone, like Brave's default.
            let consider = aggressive || !same_site;
            (consider
                && self
                    .blockers()
                    .blocks(url.as_str(), page.as_str(), kind, aggressive))
            .then_some(BlockReason::AdOrTracker)
        } else {
            None
        };
        if let Some(reason) = reason {
            self.record(tab, url.as_str(), kind, reason);
        }
        reason
    }

    /// CSS that hides leftover ads and elements the user picked on this page.
    pub fn hiding_rules(&self, page: &Url) -> String {
        let policy = self.effective_for_url(page);
        if !policy.should_block_ads() {
            return String::new();
        }
        self.blockers()
            .hidden_elements(page.as_str(), policy.is_aggressive())
            .iter()
            .map(|selector| format!("{selector}{{display:none!important}}\n"))
            .collect()
    }

    fn record(&self, tab: i32, url: &str, kind: &str, reason: BlockReason) {
        self.total
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut logs = self.logs.lock().expect("no panics while held");
        logs.entry(tab)
            .or_default()
            .record(url.to_owned(), kind, reason);
    }

    /// Records a request that Shields stopped in a tab for a reason other than the filter lists.
    pub fn record_block(&self, tab: i32, url: &str, kind: &str, reason: BlockReason) {
        self.record(tab, url, kind, reason);
    }

    /// Forgets what was blocked in a tab that is loading a new page.
    pub fn begin_tab_page(&self, tab: i32) {
        let mut logs = self.logs.lock().expect("no panics while held");
        logs.remove(&tab);
    }

    /// Forgets a tab that closed.
    pub fn forget_tab(&self, tab: i32) {
        self.begin_tab_page(tab);
    }

    /// What Shields stopped on the page now open in a tab.
    pub fn log_for_tab(&self, tab: i32) -> TabShieldLog {
        let logs = self.logs.lock().expect("no panics while held");
        logs.get(&tab).cloned().unwrap_or_default()
    }
    /// How many requests Shields have stopped since Crust started.
    pub fn total_blocked(&self) -> usize {
        self.total.load(std::sync::atomic::Ordering::Relaxed)
    }
}

fn registrable_site_key(url: &Url, host: &str) -> String {
    adblock::url_parser::parse_url(url.as_str())
        .map(|parsed| parsed.domain().to_ascii_lowercase())
        .filter(|domain| !domain.is_empty())
        .unwrap_or_else(|| host.to_ascii_lowercase())
}

/// Fast registrable-domain comparison on already-parsed URLs.
pub fn same_site_urls(a: &Url, b: &Url) -> bool {
    if !matches!(a.scheme(), "http" | "https" | "ws" | "wss")
        || !matches!(b.scheme(), "http" | "https" | "ws" | "wss")
    {
        return false;
    }
    let (Some(ha), Some(hb)) = (a.host_str(), b.host_str()) else {
        return false;
    };
    if ha.eq_ignore_ascii_case(hb) {
        return true;
    }
    registrable_site_key(a, ha) == registrable_site_key(b, hb)
}

pub fn same_site(a: &str, b: &str) -> bool {
    let (Ok(ua), Ok(ub)) = (Url::parse(a), Url::parse(b)) else {
        return false;
    };
    same_site_urls(&ua, &ub)
}

/// The HTTPS address an HTTP address upgrades to, keeping host, port, path and query.
pub fn https_version(raw: &str) -> Option<String> {
    let mut url = Url::parse(raw).ok()?;
    if url.scheme() != "http" {
        return None;
    }
    url.set_scheme("https").ok()?;
    Some(url.to_string())
}

/// The HTTP address an HTTPS address falls back to.
pub fn http_version(raw: &str) -> Option<String> {
    let mut url = Url::parse(raw).ok()?;
    if url.scheme() != "https" {
        return None;
    }
    url.set_scheme("http").ok()?;
    Some(url.to_string())
}
#[cfg(test)]
mod cef_tests {
    use super::*;

    #[test]
    fn same_site_uses_registrable_domains() {
        assert!(same_site(
            "https://news.example.com/a",
            "https://cdn.example.com/b"
        ));
        assert!(same_site("https://example.com/", "http://example.com/x"));
        assert!(!same_site("https://example.com/", "https://example.org/"));
        assert!(!same_site("https://a.co.uk/", "https://b.co.uk/"));
        assert!(same_site("https://www.a.co.uk/", "https://a.co.uk/"));
        assert!(!same_site("https://example.com/", "chrome://newtab/"));
    }

    #[test]
    fn https_upgrade_and_fallback_keep_the_rest() {
        assert_eq!(
            https_version("http://example.com:8080/a?b=1").as_deref(),
            Some("https://example.com:8080/a?b=1")
        );
        assert_eq!(https_version("https://example.com/"), None);
        assert_eq!(
            http_version("https://example.com/a").as_deref(),
            Some("http://example.com/a")
        );
    }

    #[test]
    fn settings_round_trip_through_shields_json() {
        let dir = std::env::temp_dir().join(format!("crust-shields-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let shields = Shields::open(Some(&dir), None);
        shields.update(|s| {
            s.update_site("news.example", |o| o.enabled = Some(false));
            s.defaults.cookie_block = CookieBlockLevel::All;
            s.custom_filters.push("||custom.example^".into());
            s.add_site_cosmetic_filter("shop.example", ".popup");
        });
        let again = Shields::open(Some(&dir), None);
        assert_eq!(again.settings(), shields.settings());
        assert!(
            !again
                .effective_for_url(&Url::parse("https://news.example/").unwrap())
                .enabled
        );
        assert!(dir.join("Shields.json").exists());
        // Test scratch folder only.
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn per_tab_logs_are_separate() {
        let shields = Shields::with_settings(ShieldsSettings::default(), None, None);
        let page = Url::parse("https://news.example/").unwrap();
        let ad = Url::parse("https://ads.example/a.js").unwrap();
        shields.record_block(7, ad.as_str(), "script", BlockReason::ScriptBlocked);
        assert_eq!(shields.log_for_tab(7).total, 1);
        assert_eq!(shields.log_for_tab(8).total, 0);
        shields.forget_tab(7);
        assert_eq!(shields.log_for_tab(7).total, 0);
        let _ = (page, ad);
    }
}
