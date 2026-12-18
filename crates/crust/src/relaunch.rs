//! Restarts Crust when Chromium asks for a relaunch, such as after changing
//! the graphics acceleration setting in `chrome://settings/system`.

use cef::*;
use std::env;
use std::ffi::OsString;
use std::process::{Command, Stdio};

/// Global preference Chromium sets to `true` when the user clicks "Relaunch",
/// and clears on the next start.
const WAS_RESTARTED: &str = "was.restarted";

/// Whether Chromium asked to restart when it closed.
/// Must be called on the UI thread before `cef::shutdown`.
pub fn requested() -> bool {
    preference_manager_get_global()
        .and_then(|prefs| prefs.preference(Some(&CefString::from(WAS_RESTARTED))))
        .is_some_and(|value| value.bool() != 0)
}

/// Starts a fresh copy of Crust after `cef::shutdown` has flushed settings and
/// released the profile lock.
pub fn spawn() {
    let Ok(exe) = env::current_exe() else {
        return;
    };
    let _ = Command::new(exe)
        .args(relaunch_args(env::args_os()))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

/// Keeps command-line switches (such as `--user-data-dir`) and drops initial
/// page addresses so a restart doesn't reopen old startup tabs.
pub fn relaunch_args(args: impl IntoIterator<Item = OsString>) -> Vec<OsString> {
    args.into_iter()
        .skip(1)
        .filter(|arg| {
            let bytes = arg.as_encoded_bytes();
            bytes.starts_with(b"-") && bytes != b"-" && bytes != b"--"
        })
        .collect()
}
