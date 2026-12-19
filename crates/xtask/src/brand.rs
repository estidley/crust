//! Puts Crust's name and toast in the places Chromium shows its own, and takes
//! the AI page out of Settings.
//!
//! The numbers belong to the CEF version in `crates/crust/Cargo.toml`. If an
//! update moves them, the size check stops the build, so the wrong image can't
//! be replaced unnoticed.

use crate::pak::Pak;
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use std::io::{Read, Write};

/// The company name and copyright lines, which credit Chromium's authors.
const CREDITS: [u16; 2] = [956, 957];

macro_rules! toast {
    ($size:literal) => {
        (
            $size,
            include_bytes!(concat!("../../../assets/brand/crust/", $size, ".png")).as_slice(),
        )
    };
}
const TOAST: [(u32, &[u8]); 6] = [
    toast!(16),
    toast!(24),
    toast!(32),
    toast!(64),
    toast!(128),
    toast!(256),
];
const TOAST_SVG: &[u8] = include_bytes!("../../../assets/brand/crust.svg");

/// Exact inner `<path>` elements of `assets/brand/crust.svg` wrapped as a
/// `<cr-iconset>` entry (`viewBox="0 0 64 64"`) to replace `<g id="chrome-product">`.
const CHROME_PRODUCT_TOAST_G: &str = concat!(
    r##"<g id="chrome-product" viewBox="0 0 64 64">"##,
    r##"<path fill="#914322" stroke="#352219" stroke-width="2.5" stroke-linejoin="round" d="M10 49 16 24C11 16 20 6 30 6c6 0 9 2 11 5 9-3 17 1 19 8 2 6-1 13-6 16l-7 23c-.7 2-2 3-5 2L11 54c-2-.5-3-2-1-5Z"/>"##,
    r##"<path fill="#C86E31" stroke="#352219" stroke-width="2.5" stroke-linejoin="round" d="M6 47l7-23C8 17 17 6 27 5c6-.5 10 2 13 5 8-4 16 0 18 6 2 6-2 12-7 15l-7 24c-.4 1.4-1.7 2-3 1.7L8 51c-2-.4-2.7-1.8-2-4Z"/>"##,
    r##"<path fill="#FFD88C" d="m10 46 7-23c-4-5 3-13 11-14 5-.6 9 2 11 5 7-4 13-2 15 3 2 5-2 10-6 12l-7 24-30-5c-1-.2-1.4-.9-1-2Z"/>"##,
    r##"<path fill="#EFA14A" d="M14 43c10-4 11-10 19-13 6-2 12-3 16-10 1 5-4 9-9 11-7 3-8 7-13 10-4 2-9 2-13 2Z"/>"##,
    r##"<path fill="#EFA14A" opacity=".65" d="M19 17c3-4 9-6 14-4-5 .6-7 4-14 4Zm13 31c2-3 6-4 9-4l-2 6Z"/>"##,
    r##"</g>"##,
);

const WORDMARK_LOGO_1X: &[u8] = include_bytes!("../../../assets/brand/wordmark/logo_1x.png");
const WORDMARK_LOGO_2X: &[u8] = include_bytes!("../../../assets/brand/wordmark/logo_2x.png");
const WORDMARK_LOGO_WHITE_1X: &[u8] =
    include_bytes!("../../../assets/brand/wordmark/logo_white_1x.png");
const WORDMARK_LOGO_WHITE_2X: &[u8] =
    include_bytes!("../../../assets/brand/wordmark/logo_white_2x.png");
const WORDMARK_NAME22_1X: &[u8] = include_bytes!("../../../assets/brand/wordmark/name22_1x.png");
const WORDMARK_NAME22_2X: &[u8] = include_bytes!("../../../assets/brand/wordmark/name22_2x.png");
const WORDMARK_NAME22_WHITE_1X: &[u8] =
    include_bytes!("../../../assets/brand/wordmark/name22_white_1x.png");
const WORDMARK_NAME22_WHITE_2X: &[u8] =
    include_bytes!("../../../assets/brand/wordmark/name22_white_2x.png");

/// Where each file has square Chromium logos, and how large each is.
const LOGOS: [(&str, &[(u16, u32)]); 3] = [
    (
        "chrome_100_percent.pak",
        &[(697, 16), (15304, 32), (15306, 16), (41302, 16)],
    ),
    (
        "chrome_200_percent.pak",
        &[(697, 32), (15304, 64), (15306, 32), (41302, 32)],
    ),
    (
        "resources.pak",
        &[
            (15150, 64),
            (15151, 128),
            (15152, 256),
            (15187, 16),
            (15188, 24),
        ],
    ),
];

type Wordmark = (u16, u32, u32, &'static [u8]);

/// Wide Chromium wordmark PNGs (`IDR_PRODUCT_LOGO*`, `IDR_PRODUCT_LOGO_NAME_22*`)
/// replaced with Crust toast + "Crust" wordmarks at identical pixel dimensions.
const WORDMARKS: [(&str, &[Wordmark]); 2] = [
    (
        "chrome_100_percent.pak",
        &[
            (15310, 97, 22, WORDMARK_NAME22_1X),
            (15311, 97, 22, WORDMARK_NAME22_WHITE_1X),
            (41300, 171, 32, WORDMARK_LOGO_1X),
            (41301, 171, 32, WORDMARK_LOGO_WHITE_1X),
        ],
    ),
    (
        "chrome_200_percent.pak",
        &[
            (15310, 194, 44, WORDMARK_NAME22_2X),
            (15311, 194, 44, WORDMARK_NAME22_WHITE_2X),
            (41300, 342, 64, WORDMARK_LOGO_2X),
            (41301, 342, 64, WORDMARK_LOGO_WHITE_2X),
        ],
    ),
];

/// Standalone SVG product logos in `resources.pak` (all gzipped in Chromium 146):
/// - 15154: `IDR_PRODUCT_LOGO_SVG` (About Crust, profile picker, onboarding)
/// - 15155: `IDR_PRODUCT_LOGO_ANIMATION_SVG`
/// - 52272: `IDR_WEBUI_IMAGES_CHROME_LOGO_DARK_SVG` (Settings/WebUI header logo)
/// - 52664: `IDR_SEARCHBOX_ICONS_CHROME_PRODUCT_CR23_SVG`
/// - 52665: `IDR_SEARCHBOX_ICONS_CHROME_PRODUCT_CR23_OLD_SVG`
const SVG_LOGOS: [u16; 5] = [15154, 15155, 52272, 52664, 52665];

/// The code behind Settings, in `resources.pak`, and its check for the AI page.
const SETTINGS_CODE: u16 = 22387;
const SHOW_AI: &str = r#"loadTimeData.getBoolean("showAiPage")"#;

/// Replaces Chromium, Google Chrome, and Chrome browser self-references in one
/// language's locale `.pak` text while preserving URLs, HTML attributes,
/// external third-party names (`Chrome Web Store`, `ChromeOS`, `Chromebook`,
/// `Chromecast`, `Chrome Root Store`), and Chromium open-source credits.
pub fn rename(pak: &mut Pak) {
    for (id, text) in &mut pak.items {
        if !CREDITS.contains(id)
            && let Ok(old) = std::str::from_utf8(text)
            && (old.contains("Chromium") || old.contains("Chrome") || old.contains("chrome"))
        {
            let updated = renamed(old);
            if updated != old {
                *text = updated.into_bytes();
            }
        }
    }
}

fn is_word_or_url_before(before: &str) -> bool {
    let mut chars = before.chars().rev();
    let Some(prev) = chars.next() else {
        return false;
    };
    // Allow Chromium message placeholders like `$1Chromium` or `$1Chrome`.
    if prev.is_ascii_digit() && chars.next() == Some('$') {
        return false;
    }
    prev.is_ascii_alphanumeric() || matches!(prev, '_' | '-' | '.' | '/' | ':' | '@')
}

fn is_word_or_url_after(after: &str) -> bool {
    let mut chars = after.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if first.is_ascii_alphanumeric() || matches!(first, '_' | '-' | '/') {
        return true;
    }
    if after.starts_with("://") {
        return true;
    }
    if first == '.' && chars.next().is_some_and(|c| c.is_ascii_alphanumeric()) {
        return true;
    }
    false
}

fn starts_with_ignore_ascii_case(haystack: &str, prefix: &str) -> bool {
    haystack
        .get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

fn is_preserved_chrome_suffix(after: &str) -> bool {
    [
        " OS",
        " Web Store",
        " Webstore",
        " Root Store",
        " Root Program",
    ]
    .iter()
    .any(|suffix| starts_with_ignore_ascii_case(after, suffix))
}

fn is_preserved_chromium_suffix(prev: Option<char>, after: &str) -> bool {
    (prev == Some('>') && after.starts_with("</a>"))
        || [" OS", " Authors", " open source", "</a> open source"]
            .iter()
            .any(|suffix| after.starts_with(suffix))
}

fn renamed(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;
    let mut in_tag = false;
    let mut prev: Option<char> = None;

    while i < text.len() {
        let rest = &text[i..];
        if in_tag {
            let ch = rest.chars().next().unwrap();
            if ch == '>' {
                in_tag = false;
            }
            out.push(ch);
            prev = Some(ch);
            i += ch.len_utf8();
            continue;
        }
        if rest.starts_with('<') {
            in_tag = true;
            out.push('<');
            prev = Some('<');
            i += 1;
            continue;
        }

        if !is_word_or_url_before(&text[..i]) {
            if let Some(after) = rest.strip_prefix("Google Chrome")
                && !is_word_or_url_after(after)
                && !is_preserved_chrome_suffix(after)
            {
                out.push_str("Crust");
                prev = Some('t');
                i += "Google Chrome".len();
                continue;
            }
            if let Some(after) = rest.strip_prefix("google chrome")
                && !is_word_or_url_after(after)
                && !is_preserved_chrome_suffix(after)
            {
                out.push_str("crust");
                prev = Some('t');
                i += "google chrome".len();
                continue;
            }
            if let Some(after) = rest.strip_prefix("Chromium")
                && !is_word_or_url_after(after)
                && !is_preserved_chromium_suffix(prev, after)
            {
                out.push_str("Crust");
                prev = Some('t');
                i += "Chromium".len();
                continue;
            }
            if let Some(after) = rest.strip_prefix("Chrome")
                && !is_word_or_url_after(after)
                && !is_preserved_chrome_suffix(after)
            {
                out.push_str("Crust");
                prev = Some('t');
                i += "Chrome".len();
                continue;
            }
            if let Some(after) = rest.strip_prefix("chrome")
                && !is_word_or_url_after(after)
                && !is_preserved_chrome_suffix(after)
            {
                out.push_str("crust");
                prev = Some('t');
                i += "chrome".len();
                continue;
            }
        }

        let ch = rest.chars().next().unwrap();
        out.push(ch);
        prev = Some(ch);
        i += ch.len_utf8();
    }
    out
}

/// Exact hardcoded user-visible UI labels embedded inside gzipped WebUI HTML/JS
/// files in `resources.pak` (outside the `.pak` locale tables).
const WEBUI_TEXT_REPLACEMENTS: &[(&str, &str)] = &[
    ("<title>Chrome URLs</title>", "<title>Crust URLs</title>"),
    ("<h2>List of Chrome URLs</h2>", "<h2>List of Crust URLs</h2>"),
    ("<h2>Chrome Native UI:</h2>", "<h2>Crust Native UI:</h2>"),
    (
        "Accessibility features in Chrome",
        "Accessibility features in Crust",
    ),
    (
        "internal representation of accessibility in\n    Chrome.",
        "internal representation of accessibility in\n    Crust.",
    ),
    (
        "<title>Inspect with Chrome Developer Tools</title>",
        "<title>Inspect with Crust Developer Tools</title>",
    ),
    (
        "network activity from all of Chrome,",
        "network activity from all of Crust,",
    ),
    ("\"Chrome Version: \"", "\"Crust Version: \""),
];

/// Rebrands hardcoded user-visible Chrome headings/titles inside gzipped WebUI
/// bundles in `resources.pak` without altering JS APIs or URLs.
pub fn rename_webui_resources(pak: &mut Pak) -> Result<(), String> {
    for raw in pak.items.values_mut() {
        if !raw.starts_with(&[0x1f, 0x8b]) {
            continue;
        }
        let mut text = String::new();
        if GzDecoder::new(raw.as_slice())
            .read_to_string(&mut text)
            .is_err()
        {
            continue;
        }
        if !WEBUI_TEXT_REPLACEMENTS
            .iter()
            .any(|(needle, _)| text.contains(needle))
        {
            continue;
        }
        let mut updated = text.clone();
        for (needle, replacement) in WEBUI_TEXT_REPLACEMENTS {
            if updated.contains(needle) {
                updated = updated.replace(needle, replacement);
            }
        }
        if updated != text {
            *raw = gzip_bytes(updated.as_bytes())?;
        }
    }
    Ok(())
}

/// Replaces Chromium's logo in one of the image files.
pub fn replace_logos(file: &str, pak: &mut Pak) -> Result<(), String> {
    let logos = LOGOS.iter().find(|(name, _)| *name == file);
    for &(id, size) in logos.map_or(&[][..], |(_, logos)| logos) {
        let image = pak
            .items
            .get_mut(&id)
            .filter(|old| png_size(old) == Some((size, size)));
        let toast = TOAST.iter().find(|(toast, _)| *toast == size);
        let (Some(image), Some((_, toast))) = (image, toast) else {
            return Err(format!(
                "{file} has no {size}px logo at {id}; did CEF change?"
            ));
        };
        *image = toast.to_vec();
    }
    let wordmarks = WORDMARKS.iter().find(|(name, _)| *name == file);
    for &(id, w, h, replacement) in wordmarks.map_or(&[][..], |(_, list)| list) {
        let image = pak
            .items
            .get_mut(&id)
            .filter(|old| png_size(old) == Some((w, h)));
        let Some(image) = image else {
            return Err(format!(
                "{file} has no {w}x{h} wordmark at {id}; did CEF change?"
            ));
        };
        *image = replacement.to_vec();
    }
    if file == "resources.pak" {
        let gzipped_svg = gzip_bytes(TOAST_SVG)?;
        for id in SVG_LOGOS {
            let slot = pak
                .items
                .get_mut(&id)
                .ok_or_else(|| format!("resources.pak SVG logo {id} has moved; did CEF change?"))?;
            let is_gz = slot.starts_with(&[0x1f, 0x8b]);
            *slot = if is_gz {
                gzipped_svg.clone()
            } else {
                TOAST_SVG.to_vec()
            };
        }
        replace_embedded_chrome_product_icons(pak)?;
    }
    Ok(())
}

fn gzip_bytes(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut packer = GzEncoder::new(Vec::new(), Compression::best());
    packer
        .write_all(data)
        .and_then(|()| packer.finish())
        .map_err(|error| error.to_string())
}

/// Replaces every `<g id="chrome-product" ...>...</g>` icon definition across
/// gzipped WebUI JS/HTML bundles in `resources.pak` (Settings sidebar "About
/// Crust", Bookmarks, History, Downloads, Extensions, Password Manager, New
/// Tab, Profile Picker, Side Panel, Tab Search, etc.) with Crust's toast SVG.
fn replace_embedded_chrome_product_icons(pak: &mut Pak) -> Result<(), String> {
    let mut replaced_bundles = 0usize;
    for raw in pak.items.values_mut() {
        // Only touch gzipped text WebUI resources (never raw V8 binary code caches).
        if !raw.starts_with(&[0x1f, 0x8b]) {
            continue;
        }
        let mut text = String::new();
        if GzDecoder::new(raw.as_slice())
            .read_to_string(&mut text)
            .is_err()
        {
            continue;
        }
        if !text.contains(r#"<g id="chrome-product""#) {
            continue;
        }
        let updated = replace_chrome_product_groups(&text);
        if updated != text {
            *raw = gzip_bytes(updated.as_bytes())?;
            replaced_bundles += 1;
        }
    }
    if replaced_bundles == 0 {
        return Err("no WebUI <g id=\"chrome-product\"> icons found; did CEF change?".to_owned());
    }
    Ok(())
}

fn replace_chrome_product_groups(input: &str) -> String {
    const NEEDLE: &str = r#"<g id="chrome-product""#;
    const END_TAG: &str = "</g>";
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find(NEEDLE) {
        out.push_str(&rest[..start]);
        let after_start = &rest[start..];
        let Some(end) = after_start.find(END_TAG) else {
            out.push_str(after_start);
            return out;
        };
        out.push_str(CHROME_PRODUCT_TOAST_G);
        rest = &after_start[end + END_TAG.len()..];
    }
    out.push_str(rest);
    out
}

/// Removes the AI page, and every link to it, from Settings.
pub fn remove_ai_settings(pak: &mut Pak) -> Result<(), String> {
    let moved = || "the settings page code has moved; did CEF change?".to_owned();
    let packed = pak.items.get_mut(&SETTINGS_CODE).ok_or_else(moved)?;
    let mut code = String::new();
    GzDecoder::new(packed.as_slice())
        .read_to_string(&mut code)
        .map_err(|_| moved())?;
    if !code.contains(SHOW_AI) {
        return Err(moved());
    }
    let mut packer = GzEncoder::new(Vec::new(), Compression::best());
    packer
        .write_all(code.replace(SHOW_AI, "false").as_bytes())
        .and_then(|()| packer.finish())
        .map(|new| *packed = new)
        .map_err(|error| error.to_string())
}

fn png_size(image: &[u8]) -> Option<(u32, u32)> {
    let side = |at| Some(u32::from_be_bytes(image.get(at..at + 4)?.try_into().ok()?));
    image.starts_with(b"\x89PNG").then_some(())?;
    Some((side(16)?, side(20)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renames_the_browser_but_keeps_credits() {
        assert_eq!(renamed("$1 - Chromium"), "$1 - Crust");
        assert_eq!(
            renamed("Chromium is made possible by the <a>Chromium</a> open source project"),
            "Crust is made possible by the <a>Chromium</a> open source project"
        );
        assert_eq!(
            renamed("Chrome is made possible by the Chromium open source project"),
            "Crust is made possible by the Chromium open source project"
        );
        assert_eq!(renamed("The Chromium Authors"), "The Chromium Authors");
        assert_eq!(
            renamed("<a href='$1'>sign in to Chromium</a>"),
            "<a href='$1'>sign in to Crust</a>"
        );
        assert_eq!(renamed("About Chrome"), "About Crust");
        assert_eq!(renamed("Customize Chrome."), "Customize Crust.");
        assert_eq!(renamed("Chrome Colors"), "Crust Colors");
        assert_eq!(renamed("Chrome Panels"), "Crust Panels");
        assert_eq!(renamed("Chrome's strongest security"), "Crust's strongest security");
        assert_eq!(
            renamed("Google Chrome is trying to fill your password on $1."),
            "Crust is trying to fill your password on $1."
        );
        assert_eq!(
            renamed("manage chrome settings, google chrome history"),
            "manage crust settings, crust history"
        );
        // Preserves URLs, HTML tags/attributes, and external third-party brands
        assert_eq!(
            renamed("Find extensions in <a href=\"https://chrome.google.com/webstore\" id=\"chromeWebstoreLink\">Chrome Web Store</a>"),
            "Find extensions in <a href=\"https://chrome.google.com/webstore\" id=\"chromeWebstoreLink\">Chrome Web Store</a>"
        );
        assert_eq!(
            renamed("Visit <strong>chrome://extensions</strong> and ChromeOS on your Chromebook or Chromecast"),
            "Visit <strong>chrome://extensions</strong> and ChromeOS on your Chromebook or Chromecast"
        );
        assert_eq!(
            renamed("This file may be dangerous$1Chromium can check it"),
            "This file may be dangerous$1Crust can check it"
        );
        assert_eq!(renamed("Chrome Root Store"), "Chrome Root Store");
    }

    #[test]
    fn toast_images_are_the_size_they_claim() {
        for (size, image) in TOAST {
            assert_eq!(png_size(image), Some((size, size)));
        }
        for (_, list) in WORDMARKS {
            for &(_, w, h, image) in list {
                assert_eq!(png_size(image), Some((w, h)));
            }
        }
    }

    #[test]
    fn replaces_chrome_product_groups_in_webui_iconsets() {
        let sample = r#"<cr-iconset><g id="other"><path d="M0 0"/></g><g id="chrome-product" viewBox="0 0 16 16"><path d="M1 1"/></g><g id="chrome-product"><path d="M2 2"/></g></cr-iconset>"#;
        let out = replace_chrome_product_groups(sample);
        assert!(out.contains(r#"<g id="other"><path d="M0 0"/></g>"#));
        assert!(!out.contains(r#"<path d="M1 1"/>"#));
        assert!(!out.contains(r#"<path d="M2 2"/>"#));
        assert_eq!(out.matches(CHROME_PRODUCT_TOAST_G).count(), 2);
    }
}
