//! Persisted local settings, profiles, 3-tone color themes, generated SVG avatars,
//! search engines, passwords/autofill, extensions, and Windows/GitHub integrations.

use blitz_traits::net::Url;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, MutexGuard};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const REPO_RELEASES_API: &str = "https://api.github.com/repos/estidley/crust/releases/latest";
pub const REPO_ISSUES_URL: &str = "https://github.com/estidley/crust/issues/new";

/// A 3-tone color theme (strip = darkest, toolbar = mid, accent = light/highlight)
/// plus derived UI surface and text colors.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemePalette {
    pub id: &'static str,
    pub name: &'static str,
    pub strip: String,
    pub toolbar: String,
    pub accent: String,
    pub surface: String,
    pub border: String,
    pub text: String,
    pub muted: String,
}

impl ThemePalette {
    fn preset(id: &'static str, name: &'static str, colors: [&str; 7]) -> Self {
        Self {
            id,
            name,
            strip: colors[0].to_owned(),
            toolbar: colors[1].to_owned(),
            accent: colors[2].to_owned(),
            surface: colors[3].to_owned(),
            border: colors[4].to_owned(),
            text: colors[5].to_owned(),
            muted: colors[6].to_owned(),
        }
    }
}

/// 14 curated 3-tone color themes (each grouping dark / mid / light tones of one family).
pub fn preset_themes() -> Vec<ThemePalette> {
    vec![
        ThemePalette::preset(
            "classic",
            "Classic Crust",
            [
                "#261c19", "#432b24", "#d87839", "#302019", "#5a3b30", "#fff6e9", "#c8ab98",
            ],
        ),
        ThemePalette::preset(
            "slate",
            "Slate",
            [
                "#1b1f26", "#2c3340", "#7c93b8", "#222730", "#414b5c", "#f3f6fb", "#a5b0c2",
            ],
        ),
        ThemePalette::preset(
            "cyan",
            "Ocean Cyan",
            [
                "#11242b", "#1c3d49", "#4cc9e0", "#162f38", "#2b5969", "#eefbfe", "#9bc7d1",
            ],
        ),
        ThemePalette::preset(
            "forest",
            "Forest",
            [
                "#14241b", "#203b2c", "#52b788", "#192e22", "#315742", "#effaf3", "#9cc2ab",
            ],
        ),
        ThemePalette::preset(
            "sage",
            "Sage",
            [
                "#1e2620", "#324036", "#8fb996", "#263129", "#495c4e", "#f3f8f4", "#a9baa9",
            ],
        ),
        ThemePalette::preset(
            "sunset",
            "Sunset",
            [
                "#2b1918", "#4c2a24", "#f2845c", "#38201d", "#6b3c33", "#fff4ef", "#d1a89b",
            ],
        ),
        ThemePalette::preset(
            "rose",
            "Rose Pink",
            [
                "#2b1620", "#4d2337", "#ec6ca3", "#381c2a", "#6e344f", "#fff2f8", "#d4a3b9",
            ],
        ),
        ThemePalette::preset(
            "salmon",
            "Salmon",
            [
                "#2c1d1c", "#4f3330", "#f4978e", "#3a2523", "#704a46", "#fff5f4", "#d6b0ac",
            ],
        ),
        ThemePalette::preset(
            "berry",
            "Berry",
            [
                "#241629", "#41244a", "#c77dff", "#2f1c36", "#5f366b", "#faf2ff", "#c4a5d6",
            ],
        ),
        ThemePalette::preset(
            "lavender",
            "Lavender",
            [
                "#1e1b2e", "#342e52", "#9d8df1", "#27233d", "#4c4475", "#f5f3ff", "#b3abd6",
            ],
        ),
        ThemePalette::preset(
            "amber",
            "Amber",
            [
                "#292014", "#47371e", "#f4b942", "#362a18", "#69522e", "#fff9ee", "#d1be99",
            ],
        ),
        ThemePalette::preset(
            "sand",
            "Sand",
            [
                "#26211a", "#42392c", "#d4b483", "#312b22", "#615442", "#fcf8f0", "#c4b6a1",
            ],
        ),
        ThemePalette::preset(
            "midnight",
            "Midnight",
            [
                "#121829", "#1e2a4a", "#5c8df6", "#172038", "#2f4170", "#eff4ff", "#9db0d9",
            ],
        ),
        ThemePalette::preset(
            "mint",
            "Mint",
            [
                "#132622", "#1f423b", "#4fd1b5", "#18332d", "#2e6157", "#eefcf9", "#9bc9bf",
            ],
        ),
    ]
}

/// Parses `#RRGGBB` and derives a harmonious 3-tone dark-chrome palette.
pub fn theme_from_hex(hex: &str) -> Option<ThemePalette> {
    let clean = hex.trim().trim_start_matches('#');
    if clean.len() != 6 || !clean.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let r = u8::from_str_radix(&clean[0..2], 16).ok()? as f32;
    let g = u8::from_str_radix(&clean[2..4], 16).ok()? as f32;
    let b = u8::from_str_radix(&clean[4..6], 16).ok()? as f32;

    let mix = |k: f32, lift: f32| -> String {
        let nr = (r * k + lift).clamp(0.0, 255.0).round() as u8;
        let ng = (g * k + lift).clamp(0.0, 255.0).round() as u8;
        let nb = (b * k + lift).clamp(0.0, 255.0).round() as u8;
        format!("#{nr:02x}{ng:02x}{nb:02x}")
    };

    Some(ThemePalette {
        id: "custom",
        name: "Custom",
        strip: mix(0.22, 10.0),
        surface: mix(0.29, 14.0),
        toolbar: mix(0.42, 18.0),
        border: mix(0.58, 24.0),
        accent: format!("#{}", clean.to_ascii_lowercase()),
        text: "#f7f7f7".to_owned(),
        muted: mix(0.35, 130.0),
    })
}

pub fn resolve_theme(theme_id: &str, custom_color: Option<&str>) -> ThemePalette {
    if theme_id == "custom"
        && let Some(hex) = custom_color
        && let Some(palette) = theme_from_hex(hex)
    {
        return palette;
    }
    preset_themes()
        .into_iter()
        .find(|t| t.id == theme_id)
        .unwrap_or_else(|| preset_themes().remove(0))
}

/// An original, code-generated SVG avatar (never copied from Chrome).
pub struct AvatarSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub svg: &'static str,
}

pub fn avatars() -> &'static [AvatarSpec] {
    &[
        AvatarSpec {
            id: "dawn",
            name: "Mountain Dawn",
            svg: "<svg viewBox='0 0 64 64' xmlns='http://www.w3.org/2000/svg'><circle cx='32' cy='32' r='32' fill='#2a3b4c'/><circle cx='44' cy='20' r='9' fill='#f4b942'/><polygon points='6,54 26,22 44,54' fill='#52796f'/><polygon points='24,54 42,28 58,54' fill='#354f52'/></svg>",
        },
        AvatarSpec {
            id: "fox",
            name: "Origami Fox",
            svg: "<svg viewBox='0 0 64 64' xmlns='http://www.w3.org/2000/svg'><circle cx='32' cy='32' r='32' fill='#302019'/><polygon points='16,16 26,30 16,38' fill='#e07a3f'/><polygon points='48,16 38,30 48,38' fill='#e07a3f'/><polygon points='16,38 32,26 48,38 32,52' fill='#f2994a'/><polygon points='26,44 32,52 38,44' fill='#fff6e9'/><circle cx='25' cy='36' r='2.5' fill='#1a1412'/><circle cx='39' cy='36' r='2.5' fill='#1a1412'/></svg>",
        },
        AvatarSpec {
            id: "compass",
            name: "Compass",
            svg: "<svg viewBox='0 0 64 64' xmlns='http://www.w3.org/2000/svg'><circle cx='32' cy='32' r='32' fill='#162f38'/><circle cx='32' cy='32' r='21' fill='none' stroke='#4cc9e0' stroke-width='3'/><polygon points='32,14 38,32 32,36 26,32' fill='#f2845c'/><polygon points='32,50 38,32 32,28 26,32' fill='#eefbfe'/><circle cx='32' cy='32' r='3' fill='#162f38'/></svg>",
        },
        AvatarSpec {
            id: "saturn",
            name: "Ringed Planet",
            svg: "<svg viewBox='0 0 64 64' xmlns='http://www.w3.org/2000/svg'><circle cx='32' cy='32' r='32' fill='#1e1b2e'/><ellipse cx='32' cy='34' rx='26' ry='8' fill='none' stroke='#9d8df1' stroke-width='4' transform='rotate(-18 32 34)'/><circle cx='32' cy='32' r='13' fill='#f4b942'/><path d='M12,41 Q32,46 52,27' fill='none' stroke='#c77dff' stroke-width='3'/></svg>",
        },
        AvatarSpec {
            id: "pine",
            name: "Evergreen",
            svg: "<svg viewBox='0 0 64 64' xmlns='http://www.w3.org/2000/svg'><circle cx='32' cy='32' r='32' fill='#192e22'/><polygon points='32,11 18,31 46,31' fill='#74c69d'/><polygon points='32,22 15,43 49,43' fill='#52b788'/><rect x='29' y='43' width='6' height='11' rx='2' fill='#d4a373'/></svg>",
        },
        AvatarSpec {
            id: "wave",
            name: "Ocean Wave",
            svg: "<svg viewBox='0 0 64 64' xmlns='http://www.w3.org/2000/svg'><circle cx='32' cy='32' r='32' fill='#121829'/><circle cx='32' cy='24' r='11' fill='#ffd166'/><path d='M4,42 Q18,30 32,40 T60,38 L60,64 L4,64 Z' fill='#3a86ff'/><path d='M4,48 Q20,39 36,48 T60,46 L60,64 L4,64 Z' fill='#4cc9e0'/></svg>",
        },
        AvatarSpec {
            id: "crystal",
            name: "Prism Crystal",
            svg: "<svg viewBox='0 0 64 64' xmlns='http://www.w3.org/2000/svg'><circle cx='32' cy='32' r='32' fill='#241629'/><polygon points='32,10 48,30 32,54 16,30' fill='#c77dff'/><polygon points='32,10 48,30 32,34' fill='#e0aaff'/><polygon points='32,10 16,30 32,34' fill='#9d4edd'/></svg>",
        },
        AvatarSpec {
            id: "bird",
            name: "Paper Crane",
            svg: "<svg viewBox='0 0 64 64' xmlns='http://www.w3.org/2000/svg'><circle cx='32' cy='32' r='32' fill='#2b1620'/><polygon points='12,34 32,20 52,24 34,42' fill='#ec6ca3'/><polygon points='26,38 38,34 32,52' fill='#f9bec7'/><polygon points='46,23 56,20 50,27' fill='#ffd166'/></svg>",
        },
        AvatarSpec {
            id: "cactus",
            name: "Desert Bloom",
            svg: "<svg viewBox='0 0 64 64' xmlns='http://www.w3.org/2000/svg'><circle cx='32' cy='32' r='32' fill='#292014'/><rect x='27' y='18' width='10' height='34' rx='5' fill='#52b788'/><path d='M27,34 H20 V25' fill='none' stroke='#52b788' stroke-width='6' stroke-linecap='round' stroke-linejoin='round'/><path d='M37,38 H44 V28' fill='none' stroke='#52b788' stroke-width='6' stroke-linecap='round' stroke-linejoin='round'/><circle cx='32' cy='16' r='4' fill='#f4978e'/></svg>",
        },
        AvatarSpec {
            id: "lighthouse",
            name: "Lighthouse",
            svg: "<svg viewBox='0 0 64 64' xmlns='http://www.w3.org/2000/svg'><circle cx='32' cy='32' r='32' fill='#1b1f26'/><polygon points='32,22 58,14 58,30' fill='#f4b942' opacity='0.6'/><polygon points='26,52 29,24 35,24 38,52' fill='#f3f6fb'/><rect x='28' y='32' width='8' height='6' fill='#e63946'/><rect x='29' y='18' width='6' height='6' fill='#f4b942'/></svg>",
        },
        AvatarSpec {
            id: "koi",
            name: "Koi Pond",
            svg: "<svg viewBox='0 0 64 64' xmlns='http://www.w3.org/2000/svg'><circle cx='32' cy='32' r='32' fill='#132622'/><ellipse cx='34' cy='32' rx='15' ry='9' fill='#f2845c'/><polygon points='19,32 10,23 13,32 10,41' fill='#f4b942'/><circle cx='42' cy='30' r='2' fill='#1a1412'/><ellipse cx='32' cy='31' rx='5' ry='3' fill='#fff6e9'/></svg>",
        },
        AvatarSpec {
            id: "shield",
            name: "Privacy Shield",
            svg: "<svg viewBox='0 0 64 64' xmlns='http://www.w3.org/2000/svg'><circle cx='32' cy='32' r='32' fill='#1e2620'/><path d='M32,12 L48,19 V33 C48,43 41,50 32,54 C23,50 16,43 16,33 V19 Z' fill='#8fb996'/><path d='M32,17 L43,22 V33 C43,40 38,45 32,48 V17 Z' fill='#52b788'/></svg>",
        },
    ]
}

pub fn avatar_svg(id: &str) -> &'static str {
    avatars()
        .iter()
        .find(|a| a.id == id)
        .map(|a| a.svg)
        .unwrap_or_else(|| avatars()[0].svg)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub avatar_id: String,
    pub theme_id: String,
    pub custom_color: Option<String>,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            id: "default".to_owned(),
            name: "Local Profile".to_owned(),
            avatar_id: "fox".to_owned(),
            theme_id: "classic".to_owned(),
            custom_color: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProfilesData {
    pub active_id: String,
    pub profiles: Vec<Profile>,
}

impl Default for ProfilesData {
    fn default() -> Self {
        Self {
            active_id: "default".to_owned(),
            profiles: vec![Profile::default()],
        }
    }
}

impl ProfilesData {
    pub fn active(&self) -> &Profile {
        self.profiles
            .iter()
            .find(|p| p.id == self.active_id)
            .or_else(|| self.profiles.first())
            .expect("at least one profile exists")
    }

    pub fn active_mut(&mut self) -> &mut Profile {
        if !self.profiles.iter().any(|p| p.id == self.active_id) {
            if self.profiles.is_empty() {
                self.profiles.push(Profile::default());
            }
            self.active_id = self.profiles[0].id.clone();
        }
        let id = self.active_id.clone();
        self.profiles
            .iter_mut()
            .find(|p| p.id == id)
            .expect("active profile exists")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ShortcutTrigger {
    SpaceOrTab,
    Tab,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchEngine {
    pub id: String,
    pub name: String,
    pub keyword: String,
    pub url_template: String,
    #[serde(default)]
    pub built_in: bool,
}

impl SearchEngine {
    pub fn format_query(&self, query: &str) -> String {
        let encoded = url_encode(query);
        if self.url_template.contains("%s") {
            self.url_template.replace("%s", &encoded)
        } else {
            format!("{}{}", self.url_template, encoded)
        }
    }
}

pub fn default_search_engines() -> Vec<SearchEngine> {
    vec![
        SearchEngine {
            id: "duckduckgo".to_owned(),
            name: "DuckDuckGo".to_owned(),
            keyword: "ddg".to_owned(),
            url_template: "https://html.duckduckgo.com/html/?q=%s".to_owned(),
            built_in: true,
        },
        SearchEngine {
            id: "google".to_owned(),
            name: "Google".to_owned(),
            keyword: "g".to_owned(),
            url_template: "https://www.google.com/search?q=%s".to_owned(),
            built_in: true,
        },
        SearchEngine {
            id: "bing".to_owned(),
            name: "Microsoft Bing".to_owned(),
            keyword: "b".to_owned(),
            url_template: "https://www.bing.com/search?q=%s".to_owned(),
            built_in: true,
        },
        SearchEngine {
            id: "brave".to_owned(),
            name: "Brave Search".to_owned(),
            keyword: "br".to_owned(),
            url_template: "https://search.brave.com/search?q=%s".to_owned(),
            built_in: true,
        },
        SearchEngine {
            id: "ecosia".to_owned(),
            name: "Ecosia".to_owned(),
            keyword: "ec".to_owned(),
            url_template: "https://www.ecosia.org/search?q=%s".to_owned(),
            built_in: true,
        },
    ]
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchSettings {
    pub default_engine_id: String,
    pub shortcut_trigger: ShortcutTrigger,
    pub engines: Vec<SearchEngine>,
}

impl Default for SearchSettings {
    fn default() -> Self {
        Self {
            default_engine_id: "duckduckgo".to_owned(),
            shortcut_trigger: ShortcutTrigger::SpaceOrTab,
            engines: default_search_engines(),
        }
    }
}

impl SearchSettings {
    pub fn default_engine(&self) -> SearchEngine {
        self.engines
            .iter()
            .find(|e| e.id == self.default_engine_id)
            .or_else(|| self.engines.first())
            .cloned()
            .unwrap_or_else(|| default_search_engines().remove(0))
    }

    /// Resolves an address-bar query string, honoring keyword shortcuts
    /// (Space or Tab, or Tab-only) and falling back to the default search engine.
    pub fn search_url_for(&self, text: &str) -> String {
        let trimmed = text.trim();
        let split = match self.shortcut_trigger {
            ShortcutTrigger::SpaceOrTab => {
                trimmed.split_once('\t').or_else(|| trimmed.split_once(' '))
            }
            ShortcutTrigger::Tab => trimmed.split_once('\t'),
        };
        if let Some((kw, rest)) = split {
            let rest = rest.trim();
            if !rest.is_empty()
                && let Some(engine) = self
                    .engines
                    .iter()
                    .find(|e| e.keyword.eq_ignore_ascii_case(kw))
            {
                return engine.format_query(rest);
            }
        }
        self.default_engine().format_query(trimmed)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FontSize {
    Small,
    Medium,
    Large,
    VeryLarge,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceSettings {
    pub show_bookmarks_bar: bool,
    pub show_home_button: bool,
    pub vertical_tabs: bool,
    pub default_zoom: u16,
    pub font_size: FontSize,
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        Self {
            show_bookmarks_bar: true,
            show_home_button: false,
            vertical_tabs: false,
            default_zoom: 100,
            font_size: FontSize::Medium,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CookiePolicy {
    BlockAll,
    BlockIncognito,
    Allow,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PrivacySettings {
    pub third_party_cookies: CookiePolicy,
    pub do_not_track: bool,
    pub https_first: bool,
    pub block_trackers: bool,
}

impl Default for PrivacySettings {
    fn default() -> Self {
        Self {
            third_party_cookies: CookiePolicy::BlockAll,
            do_not_track: true,
            https_first: true,
            block_trackers: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PerformanceSettings {
    pub memory_saver: bool,
    pub preload_pages: bool,
    pub worker_threads: usize,
}

impl Default for PerformanceSettings {
    fn default() -> Self {
        let cores = available_cores();
        Self {
            memory_saver: true,
            preload_pages: false,
            worker_threads: (cores / 2).clamp(1, cores),
        }
    }
}

pub fn available_cores() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StartupMode {
    NewTab,
    Continue,
    SpecificPages,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StartupSettings {
    pub mode: StartupMode,
    pub specific_pages: Vec<String>,
    pub launch_on_windows_startup: bool,
    pub last_session_urls: Vec<String>,
}

impl Default for StartupSettings {
    fn default() -> Self {
        Self {
            mode: StartupMode::NewTab,
            specific_pages: Vec::new(),
            launch_on_windows_startup: false,
            last_session_urls: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DownloadSettings {
    pub location: String,
    pub ask_where_to_save: bool,
    pub show_when_done: bool,
}

impl Default for DownloadSettings {
    fn default() -> Self {
        Self {
            location: default_download_dir(),
            ask_where_to_save: false,
            show_when_done: true,
        }
    }
}

pub fn default_download_dir() -> String {
    if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        return PathBuf::from(home)
            .join("Downloads")
            .to_string_lossy()
            .into_owned();
    }
    std::env::temp_dir().to_string_lossy().into_owned()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AccessibilitySettings {
    pub always_show_focus: bool,
    pub high_contrast: bool,
    pub reduced_motion: bool,
    pub min_font_size: u8,
}

impl Default for AccessibilitySettings {
    fn default() -> Self {
        Self {
            always_show_focus: false,
            high_contrast: false,
            reduced_motion: false,
            min_font_size: 12,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SystemSettings {
    pub continue_background_apps: bool,
    pub graphics_acceleration: bool,
    pub show_notifications: bool,
}

impl Default for SystemSettings {
    fn default() -> Self {
        Self {
            continue_background_apps: false,
            graphics_acceleration: true,
            show_notifications: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PasswordEntry {
    pub id: String,
    pub site: String,
    pub username: String,
    #[serde(with = "sealed")]
    pub password: String,
}

/// Keeps a text in `settings.json` so that only this Windows account can read it.
pub mod sealed {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use serde::{Deserialize as _, Deserializer, Serializer, ser::Error as _};

    const MARK: &str = "dpapi:";

    fn parts(text: &str) -> Option<Vec<u8>> {
        STANDARD.decode(text.strip_prefix(MARK)?).ok()
    }

    pub fn serialize<S: Serializer>(text: &str, to: S) -> Result<S::Ok, S::Error> {
        // What this account couldn't open stays as it was, for the one that can.
        if parts(text).is_some() {
            return to.serialize_str(text);
        }
        let sealed = turn(text.as_bytes(), true)
            .ok_or_else(|| S::Error::custom("Windows couldn't encrypt a password"))?;
        to.serialize_str(&format!("{MARK}{}", STANDARD.encode(sealed)))
    }

    /// Reads texts from before they were encrypted, too.
    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<String, D::Error> {
        let text = String::deserialize(from)?;
        let open = parts(&text).and_then(|sealed| turn(&sealed, false));
        Ok(open
            .and_then(|open| String::from_utf8(open).ok())
            .unwrap_or(text))
    }

    #[cfg(target_os = "windows")]
    pub fn turn(data: &[u8], seal: bool) -> Option<Vec<u8>> {
        use std::ptr::{null, null_mut};
        use windows_sys::Win32::Foundation::LocalFree;
        use windows_sys::Win32::Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        };

        let quiet = CRYPTPROTECT_UI_FORBIDDEN;
        let from = CRYPT_INTEGER_BLOB {
            cbData: u32::try_from(data.len()).ok()?,
            pbData: data.as_ptr().cast_mut(),
        };
        let mut to = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: null_mut(),
        };
        // SAFETY: Windows only reads `from`, and `to` is its own memory of the
        // length it says, which is copied before it is given back.
        unsafe {
            let worked = if seal {
                CryptProtectData(&from, null(), null(), null(), null(), quiet, &mut to)
            } else {
                CryptUnprotectData(&from, null_mut(), null(), null(), null(), quiet, &mut to)
            };
            if worked == 0 {
                return None;
            }
            let turned = std::slice::from_raw_parts(to.pbData, to.cbData as usize).to_vec();
            LocalFree(to.pbData.cast());
            Some(turned)
        }
    }

    #[cfg(not(target_os = "windows"))]
    pub fn turn(_: &[u8], _: bool) -> Option<Vec<u8>> {
        None
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutofillEntry {
    pub id: String,
    pub label: String,
    pub value: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExtensionRecord {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub enabled: bool,
    pub pinned: bool,
    pub allow_incognito: bool,
    pub allow_file_urls: bool,
    pub site_access: String,
    pub shortcut: String,
}

impl Default for ExtensionRecord {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            version: "1.0.0".to_owned(),
            description: String::new(),
            enabled: true,
            pinned: false,
            allow_incognito: false,
            allow_file_urls: false,
            site_access: "On all sites".to_owned(),
            shortcut: String::new(),
        }
    }
}

pub fn default_extensions() -> Vec<ExtensionRecord> {
    vec![ExtensionRecord {
        id: "crust-shield".to_owned(),
        name: "Crust Ad & Tracker Shield".to_owned(),
        version: VERSION.to_owned(),
        description: "Built-in local Rust ad and tracker blocker powered by adblock-rust."
            .to_owned(),
        enabled: true,
        pinned: true,
        allow_incognito: true,
        allow_file_urls: false,
        site_access: "On all sites".to_owned(),
        shortcut: "Alt+Shift+S".to_owned(),
    }]
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadRecord {
    pub filename: String,
    pub url: String,
    pub saved_path: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub appearance: AppearanceSettings,
    pub search: SearchSettings,
    pub privacy: PrivacySettings,
    pub performance: PerformanceSettings,
    pub startup: StartupSettings,
    pub downloads: DownloadSettings,
    pub accessibility: AccessibilitySettings,
    pub system: SystemSettings,
    pub passwords: Vec<PasswordEntry>,
    pub autofill: Vec<AutofillEntry>,
    pub extensions: Vec<ExtensionRecord>,
    pub downloads_log: Vec<DownloadRecord>,
    pub window_name: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            appearance: AppearanceSettings::default(),
            search: SearchSettings::default(),
            privacy: PrivacySettings::default(),
            performance: PerformanceSettings::default(),
            startup: StartupSettings::default(),
            downloads: DownloadSettings::default(),
            accessibility: AccessibilitySettings::default(),
            system: SystemSettings::default(),
            passwords: Vec::new(),
            autofill: Vec::new(),
            extensions: default_extensions(),
            downloads_log: Vec::new(),
            window_name: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReleaseStatus {
    Unchecked,
    Checking,
    UpToDate { latest: String },
    UpdateAvailable { latest: String, url: String },
    NoReleasesYet,
    Error(String),
}

struct State {
    settings: Settings,
    profiles: ProfilesData,
    release: ReleaseStatus,
    notice: Option<String>,
}

/// Thread-safe persisted store for Crust's settings and local profiles.
pub struct Store {
    folder: Option<PathBuf>,
    state: Mutex<State>,
}

impl Store {
    pub fn open(folder: Option<&Path>) -> Self {
        let folder = folder.map(Path::to_path_buf);
        let settings: Settings = folder
            .as_ref()
            .and_then(|d| fs::read_to_string(d.join("settings.json")).ok())
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        let profiles: ProfilesData = folder
            .as_ref()
            .and_then(|d| fs::read_to_string(d.join("profiles.json")).ok())
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();

        let store = Self {
            folder,
            state: Mutex::new(State {
                settings,
                profiles,
                release: ReleaseStatus::Unchecked,
                notice: None,
            }),
        };
        // Older versions kept passwords as plain text. Writing them encrypts them.
        let settings = store.settings();
        if !settings.passwords.is_empty() {
            store.save_settings(&settings);
        }
        store
    }

    pub fn settings(&self) -> Settings {
        self.lock().settings.clone()
    }

    pub fn memory_saver(&self) -> bool {
        self.lock().settings.performance.memory_saver
    }

    pub fn profiles(&self) -> ProfilesData {
        self.lock().profiles.clone()
    }

    pub fn active_profile(&self) -> Profile {
        self.lock().profiles.active().clone()
    }

    pub fn active_theme(&self) -> ThemePalette {
        let guard = self.lock();
        let p = guard.profiles.active();
        resolve_theme(&p.theme_id, p.custom_color.as_deref())
    }

    pub fn release_status(&self) -> ReleaseStatus {
        self.lock().release.clone()
    }

    pub fn set_release_status(&self, status: ReleaseStatus) {
        self.lock().release = status;
    }

    pub fn take_notice(&self) -> Option<String> {
        self.lock().notice.take()
    }

    pub fn set_notice(&self, msg: impl Into<String>) {
        self.lock().notice = Some(msg.into());
    }

    pub fn update_settings(&self, f: impl FnOnce(&mut Settings)) {
        let mut guard = self.lock();
        f(&mut guard.settings);
        let cores = available_cores();
        guard.settings.performance.worker_threads =
            guard.settings.performance.worker_threads.clamp(1, cores);
        guard.settings.appearance.default_zoom =
            guard.settings.appearance.default_zoom.clamp(50, 200);
        self.save_settings(&guard.settings);
    }

    pub fn update_profiles(&self, f: impl FnOnce(&mut ProfilesData)) {
        let mut guard = self.lock();
        f(&mut guard.profiles);
        if guard.profiles.profiles.is_empty() {
            guard.profiles.profiles.push(Profile::default());
        }
        if !guard
            .profiles
            .profiles
            .iter()
            .any(|p| p.id == guard.profiles.active_id)
        {
            guard.profiles.active_id = guard.profiles.profiles[0].id.clone();
        }
        self.save_profiles(&guard.profiles);
    }

    /// Restores all settings to their original privacy-first defaults while keeping local profiles.
    pub fn reset_settings(&self) {
        let mut guard = self.lock();
        guard.settings = Settings::default();
        self.save_settings(&guard.settings);
        guard.notice = Some("Settings restored to original defaults.".to_owned());
    }

    /// Exports local passwords as CSV into the configured download folder.
    pub fn export_passwords_csv(&self) -> Result<PathBuf, String> {
        let settings = self.settings();
        let dir = PathBuf::from(&settings.downloads.location);
        fs::create_dir_all(&dir).map_err(|e| format!("Could not access folder: {e}"))?;
        let path = dir.join("crust-passwords.csv");
        let mut out = String::from(
            "site,username,password
",
        );
        for p in &settings.passwords {
            out.push_str(&format!(
                "{},{},{}
",
                csv_cell(&p.site),
                csv_cell(&p.username),
                csv_cell(&p.password)
            ));
        }
        atomic_write(&path, &out).map_err(|e| format!("Export failed: {e}"))?;
        Ok(path)
    }

    /// Exports local passwords and autofill entries as JSON into the configured download folder.
    pub fn export_passwords_json(&self) -> Result<PathBuf, String> {
        let settings = self.settings();
        let dir = PathBuf::from(&settings.downloads.location);
        fs::create_dir_all(&dir).map_err(|e| format!("Could not access folder: {e}"))?;
        let path = dir.join("crust-passwords.json");
        let passwords = settings.passwords.iter().map(|entry| {
            serde_json::json!({
                "site": entry.site,
                "username": entry.username,
                "password": entry.password,
            })
        });
        let payload = serde_json::json!({
            "passwords": passwords.collect::<Vec<_>>(),
            "autofill": settings.autofill,
        });
        let text = serde_json::to_string_pretty(&payload).map_err(|e| e.to_string())?;
        atomic_write(&path, &text).map_err(|e| format!("Export failed: {e}"))?;
        Ok(path)
    }

    fn save_settings(&self, settings: &Settings) {
        let Some(dir) = &self.folder else { return };
        if let Ok(text) = serde_json::to_string_pretty(settings) {
            let _ = atomic_write(&dir.join("settings.json"), &text);
        }
    }

    fn save_profiles(&self, profiles: &ProfilesData) {
        let Some(dir) = &self.folder else { return };
        if let Ok(text) = serde_json::to_string_pretty(profiles) {
            let _ = atomic_write(&dir.join("profiles.json"), &text);
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("no panics while held")
    }
}

fn atomic_write(path: &Path, text: &str) -> std::io::Result<()> {
    let tmp = path.with_extension("new");
    fs::write(&tmp, text)?;
    fs::rename(&tmp, path)
}

fn csv_cell(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_owned()
    }
}

pub fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            _ => {
                use std::fmt::Write;
                let _ = write!(out, "%{b:02X}");
            }
        }
    }
    out
}

#[cfg(target_os = "windows")]
fn system32_exe(rel: &str) -> PathBuf {
    std::env::var_os("SystemRoot")
        .map(|root| PathBuf::from(root).join("System32").join(rel))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows\System32").join(rel))
}

#[cfg(target_os = "windows")]
fn shell_open_uri(uri: &str) {
    use std::ffi::{OsStr, c_void};
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ShellExecuteW(
            hwnd: *mut c_void,
            operation: *const u16,
            file: *const u16,
            parameters: *const u16,
            directory: *const u16,
            show_cmd: i32,
        ) -> isize;
    }
    let wide = |s: &str| -> Vec<u16> { OsStr::new(s).encode_wide().chain(Some(0)).collect() };
    let verb = wide("open");
    let target = wide(uri);
    unsafe {
        let _ = ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            target.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
        );
    }
}

/// Wires "Launch Crust when Windows starts" to HKCU\Software\Microsoft\Windows\CurrentVersion\Run.
pub fn apply_windows_startup(enable: bool) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
        let reg = system32_exe("reg.exe");
        if enable {
            let exe = std::env::current_exe()
                .map_err(|e| e.to_string())?
                .to_string_lossy()
                .into_owned();
            let status = Command::new(reg)
                .args([
                    "add",
                    key,
                    "/v",
                    "Crust",
                    "/t",
                    "REG_SZ",
                    "/d",
                    &format!("\"{exe}\""),
                    "/f",
                ])
                .status()
                .map_err(|e| e.to_string())?;
            if !status.success() {
                return Err("Could not update Windows startup registry entry.".to_owned());
            }
        } else {
            let _ = Command::new(reg)
                .args(["delete", key, "/v", "Crust", "/f"])
                .status();
        }
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = enable;
        Ok(())
    }
}

/// Opens Windows system proxy settings (`ms-settings:network-proxy`).
pub fn open_windows_proxy_settings() {
    #[cfg(target_os = "windows")]
    shell_open_uri("ms-settings:network-proxy");
}

/// Opens an address such as `mailto:` with the program that Windows has for it.
pub fn open_with_its_program(address: &Url) {
    let plain =
        |byte: u8| byte.is_ascii_alphanumeric() || b"-._~:/?#[]@!$&()*+,;=%".contains(&byte);
    let mut text = String::new();
    for byte in address.as_str().bytes() {
        // The program gets it on its command line, where a quote could start something else.
        if plain(byte) {
            text.push(char::from(byte));
        } else {
            text.push_str(&format!("%{byte:02X}"));
        }
    }
    shell_open_uri(&text);
}

/// Opens Windows Default Apps settings (`ms-settings:defaultapps`).
pub fn open_windows_default_apps() {
    #[cfg(target_os = "windows")]
    shell_open_uri("ms-settings:defaultapps?registeredAppUser=Crust");
}

/// Checks GitHub Releases for the latest Crust version using pure-Rust TLS.
pub async fn check_github_release() -> ReleaseStatus {
    let client = match reqwest::Client::builder()
        .user_agent(format!("Crust/{VERSION}"))
        .timeout(std::time::Duration::from_secs(8))
        .build()
    {
        Ok(c) => c,
        Err(e) => return ReleaseStatus::Error(e.to_string()),
    };

    let resp = match client.get(REPO_RELEASES_API).send().await {
        Ok(r) => r,
        Err(e) => return ReleaseStatus::Error(format!("Could not reach GitHub: {e}")),
    };

    if resp.status().as_u16() == 404 {
        return ReleaseStatus::NoReleasesYet;
    }
    if !resp.status().is_success() {
        return ReleaseStatus::Error(format!("GitHub returned HTTP {}", resp.status().as_u16()));
    }

    let body = match resp.text().await {
        Ok(t) => t,
        Err(e) => return ReleaseStatus::Error(e.to_string()),
    };
    let json: serde_json::Value = match serde_json::from_str(&body) {
        Ok(v) => v,
        Err(e) => return ReleaseStatus::Error(e.to_string()),
    };
    let tag = json
        .get("tag_name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim_start_matches('v')
        .to_owned();
    let url = json
        .get("html_url")
        .and_then(|v| v.as_str())
        .unwrap_or("https://github.com/estidley/crust/releases")
        .to_owned();

    if tag.is_empty() {
        return ReleaseStatus::NoReleasesYet;
    }
    if is_newer_version(&tag, VERSION) {
        ReleaseStatus::UpdateAvailable { latest: tag, url }
    } else {
        ReleaseStatus::UpToDate { latest: tag }
    }
}

pub fn is_newer_version(candidate: &str, current: &str) -> bool {
    let parse = |s: &str| -> (u32, u32, u32) {
        let mut parts = s.trim_start_matches('v').split('.');
        let major = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
        let minor = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
        let patch = parts
            .next()
            .and_then(|p| p.split('-').next())
            .and_then(|p| p.parse().ok())
            .unwrap_or(0);
        (major, minor, patch)
    };
    parse(candidate) > parse(current)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_persist_and_reset_cleanly() {
        let dir = std::env::temp_dir().join(format!("crust-settings-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let store = Store::open(Some(&dir));
        store.update_settings(|s| {
            s.appearance.show_bookmarks_bar = false;
            s.appearance.vertical_tabs = true;
            s.appearance.default_zoom = 125;
            s.search.default_engine_id = "brave".to_owned();
            s.privacy.third_party_cookies = CookiePolicy::Allow;
            s.downloads.ask_where_to_save = true;
        });

        let reloaded = Store::open(Some(&dir));
        let s = reloaded.settings();
        assert!(!s.appearance.show_bookmarks_bar);
        assert!(s.appearance.vertical_tabs);
        assert_eq!(s.appearance.default_zoom, 125);
        assert_eq!(s.search.default_engine_id, "brave");
        assert_eq!(s.privacy.third_party_cookies, CookiePolicy::Allow);
        assert!(s.downloads.ask_where_to_save);

        reloaded.reset_settings();
        let after = Store::open(Some(&dir)).settings();
        assert_eq!(after, Settings::default());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn search_engine_shortcuts_and_custom_engines() {
        let mut search = SearchSettings::default();
        assert!(
            search
                .search_url_for("rust lang")
                .starts_with("https://html.duckduckgo.com/html/?q=rust+lang")
        );
        assert_eq!(
            search.search_url_for("g rust"),
            "https://www.google.com/search?q=rust"
        );
        assert_eq!(
            search.search_url_for("br privacy"),
            "https://search.brave.com/search?q=privacy"
        );
        assert_eq!(
            search.search_url_for("ec trees"),
            "https://www.ecosia.org/search?q=trees"
        );

        // Tab-only trigger ignores Space shortcuts
        search.shortcut_trigger = ShortcutTrigger::Tab;
        assert!(
            search
                .search_url_for("g rust")
                .starts_with("https://html.duckduckgo.com/html/?q=g+rust")
        );
        assert_eq!(
            search.search_url_for("g\trust"),
            "https://www.google.com/search?q=rust"
        );

        // Custom site search
        search.engines.push(SearchEngine {
            id: "crates".to_owned(),
            name: "crates.io".to_owned(),
            keyword: "cr".to_owned(),
            url_template: "https://crates.io/search?q=%s".to_owned(),
            built_in: false,
        });
        search.shortcut_trigger = ShortcutTrigger::SpaceOrTab;
        assert_eq!(
            search.search_url_for("cr serde"),
            "https://crates.io/search?q=serde"
        );
    }

    #[test]
    fn profiles_themes_and_avatars_persist() {
        let dir = std::env::temp_dir().join(format!("crust-profiles-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        assert!(preset_themes().len() >= 12);
        assert!(avatars().len() >= 10);
        let custom = theme_from_hex("#22aa88").expect("valid hex");
        assert_eq!(custom.accent, "#22aa88");

        let store = Store::open(Some(&dir));
        store.update_profiles(|p| {
            p.profiles.push(Profile {
                id: "work".to_owned(),
                name: "Work".to_owned(),
                avatar_id: "compass".to_owned(),
                theme_id: "custom".to_owned(),
                custom_color: Some("#3366ff".to_owned()),
            });
            p.active_id = "work".to_owned();
        });

        let reloaded = Store::open(Some(&dir));
        assert_eq!(reloaded.active_profile().name, "Work");
        assert_eq!(reloaded.active_profile().avatar_id, "compass");
        assert_eq!(reloaded.active_theme().accent, "#3366ff");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn exports_passwords_to_csv_and_json() {
        let dir = std::env::temp_dir().join(format!("crust-export-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let store = Store::open(Some(&dir));
        store.update_settings(|s| {
            s.downloads.location = dir.to_string_lossy().into_owned();
            s.passwords.push(PasswordEntry {
                id: "1".to_owned(),
                site: "https://example.com".to_owned(),
                username: "alice".to_owned(),
                password: "secret,1".to_owned(),
            });
        });

        let csv_path = store.export_passwords_csv().unwrap();
        let csv = fs::read_to_string(csv_path).unwrap();
        assert!(csv.contains("https://example.com,alice,\"secret,1\""));

        let json_path = store.export_passwords_json().unwrap();
        let json = fs::read_to_string(json_path).unwrap();
        assert!(json.contains("\"username\": \"alice\""));
        assert!(json.contains("\"password\": \"secret,1\""));

        // The settings themselves never hold it as it is, and open again.
        let file = dir.join("settings.json");
        let kept = fs::read_to_string(&file).unwrap();
        assert!(kept.contains("dpapi:") && !kept.contains("secret,1"));
        let again = Store::open(Some(&dir)).settings().passwords;
        assert_eq!(again[0].password, "secret,1");

        // Plain ones from older versions are encrypted when Crust starts.
        let from = kept.find("dpapi:").unwrap();
        let to = from + kept[from..].find('"').unwrap();
        fs::write(&file, format!("{}old one{}", &kept[..from], &kept[to..])).unwrap();
        let old = Store::open(Some(&dir)).settings().passwords;
        assert_eq!(old[0].password, "old one");
        assert!(!fs::read_to_string(&file).unwrap().contains("old one"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn compares_semver_versions() {
        assert!(is_newer_version("0.2.0", "0.1.0"));
        assert!(is_newer_version("v1.0.0", "0.9.9"));
        assert!(!is_newer_version("0.1.0", "0.1.0"));
        assert!(!is_newer_version("0.0.9", "0.1.0"));
    }
}
