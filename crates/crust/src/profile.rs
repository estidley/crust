//! Where Crust keeps bookmarks, history, settings and everything else it saves.

use std::path::{Path, PathBuf};
use std::{env, fs};

/// The profile folder: `--user-data-dir` if given, otherwise the usual place.
pub fn folder() -> Option<PathBuf> {
    let chosen = env::args().find_map(|arg| {
        arg.strip_prefix("--user-data-dir=")
            .map(|path| PathBuf::from(path.trim_matches('"')))
    });
    chosen
        .filter(|path| path.is_absolute())
        .or_else(|| Some(PathBuf::from(env::var_os("LOCALAPPDATA")?).join(r"Crust\User Data")))
}

/// Settings Chromium reads while it creates a profile, before Crust gets to
/// change any. This one keeps out extensions other programs added for Chrome.
const FIRST_SETTINGS: &str = r#"{"extensions":{"block_external_extensions":true}}"#;

/// Gives a brand new profile its first settings.
pub fn prepare(folder: &Path) {
    let folder = folder.join("Default");
    let settings = folder.join("Preferences");
    if !settings.exists() && fs::create_dir_all(&folder).is_ok() {
        // Without it Crust still works, so there is nothing to report.
        let _ = fs::write(settings, FIRST_SETTINGS);
    }
}
