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

/// Where each file has Chromium's logo, and how large it is there.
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
/// The logo at the top of pages such as Settings, in `resources.pak`.
const PAGE_LOGO: u16 = 52272;

/// The code behind Settings, in `resources.pak`, and its check for the AI page.
const SETTINGS_CODE: u16 = 22387;
const SHOW_AI: &str = r#"loadTimeData.getBoolean("showAiPage")"#;

/// Replaces Chromium's name in one language's text.
pub fn rename(pak: &mut Pak) {
    for (id, text) in &mut pak.items {
        if !CREDITS.contains(id)
            && let Ok(old) = std::str::from_utf8(text)
            && old.contains("Chromium")
        {
            *text = renamed(old).into_bytes();
        }
    }
}

fn renamed(text: &str) -> String {
    let mut parts = text.split("Chromium");
    let mut new = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        // Keep the link to the Chromium project, and the name of its OS.
        let keep = ["</a>", "OS", " OS", " Authors", " open source"]
            .iter()
            .any(|next| part.starts_with(next));
        new += if keep { "Chromium" } else { "Crust" };
        new += part;
    }
    new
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
    if file == "resources.pak" {
        let logo = pak.items.get_mut(&PAGE_LOGO);
        *logo.ok_or("the settings page logo has moved")? = TOAST_SVG.to_vec();
    }
    Ok(())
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
        assert_eq!(renamed("The Chromium Authors"), "The Chromium Authors");
        assert_eq!(renamed("About Chrome"), "About Chrome");
    }

    #[test]
    fn toast_images_are_the_size_they_claim() {
        for (size, image) in TOAST {
            assert_eq!(png_size(image), Some((size, size)));
        }
    }
}
