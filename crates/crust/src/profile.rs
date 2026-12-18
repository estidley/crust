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

/// Profile settings Chromium reads while creating a new profile, before Crust
/// changes any preferences.
///
/// - Blocks silent third-party external extensions.
/// - Sets Crust's warm toast accent theme (`#D87839`, signed SkColor `-2590663`)
///   while preserving system light/dark mode and user customization.
/// - Pins Chromium's native Split View button on the toolbar.
const FIRST_SETTINGS: &str = concat!(
    r#"{"browser":{"pin_split_tab_button":true,"theme":{"color_variant2":1,"follows_system_colors":false,"user_color2":-2590663}},"#,
    r#""extensions":{"block_external_extensions":true,"theme":{"id":"user_color_theme_id"}}}"#,
);

/// Local State settings seeded once for a brand-new profile directory.
///
/// Enables Chromium's Memory Saver (`state = 2`, Balanced `aggressiveness = 1`),
/// tab freezing, and inactive tab discard rings out of the box while allowing
/// the user to change or disable them anytime in `chrome://settings/performance`.
const FIRST_LOCAL_STATE: &str = r#"{"performance_tuning":{"discard_ring_treatment":{"enabled":true},"high_efficiency_mode":{"aggressiveness":1,"state":2},"tab_freezing":{"enabled":true}}}"#;

/// Gives a brand new profile its first settings.
pub fn prepare(folder: &Path) {
    let local_state = folder.join("Local State");
    if !local_state.exists() && fs::create_dir_all(folder).is_ok() {
        let _ = fs::write(local_state, FIRST_LOCAL_STATE);
    }
    let default = folder.join("Default");
    let settings = default.join("Preferences");
    if !settings.exists() && fs::create_dir_all(&default).is_ok() {
        // Without it Crust still works, so there is nothing to report.
        let _ = fs::write(settings, FIRST_SETTINGS);
    }
}
