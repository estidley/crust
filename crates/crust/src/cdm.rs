//! Ensures the Widevine CDM component is downloaded on a fresh profile.
//!
//! Chromium registers Widevine via its component updater, whose first scheduled
//! poll waits several minutes on a new profile. Triggering a one-time
//! background update when Widevine is still at `0.0.0.0` makes protected video
//! ready within seconds of first launch without making extra startup requests
//! once it is installed.

use cef::*;

/// Chromium's Widevine Content Decryption Module component ID.
const WIDEVINE_ID: &str = "oimompecagnajdejgnnjijobebaeigek";
const MAX_ATTEMPTS: u8 = 5;
const RETRY_DELAY_MS: i64 = 1_000;

/// Schedules a check for the Widevine CDM component on the UI thread.
pub fn ensure_widevine() {
    post_delayed_task(
        ThreadId::UI,
        Some(&mut EnsureWidevineTask::new(0)),
        RETRY_DELAY_MS,
    );
}

fn try_bootstrap_widevine() -> bool {
    let Some(updater) = component_updater_get() else {
        return false;
    };
    let id = CefString::from(WIDEVINE_ID);
    let Some(component) = updater.component_by_id(Some(&id)) else {
        return false;
    };
    let version = CefString::from(&component.version()).to_string();
    if (version.is_empty() || version == "0.0.0.0") && component.state() == ComponentState::NEW {
        updater.update(Some(&id), ComponentUpdatePriority::BACKGROUND, None);
    }
    true
}

wrap_task! {
    struct EnsureWidevineTask {
        attempt: u8,
    }

    impl Task {
        fn execute(&self) {
            if !try_bootstrap_widevine() && self.attempt + 1 < MAX_ATTEMPTS {
                post_delayed_task(
                    ThreadId::UI,
                    Some(&mut EnsureWidevineTask::new(self.attempt + 1)),
                    RETRY_DELAY_MS,
                );
            }
        }
    }
}
