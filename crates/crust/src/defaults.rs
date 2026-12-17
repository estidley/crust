//! Where Crust's behavior differs from Chromium's. Applied on every start.

use cef::*;

/// Chromium's own switches for its extras.
const FLAGS: &[(&str, bool)] = &[
    // Extensions that other programs registered for Chrome.
    ("extensions.block_external_extensions", true),
    // AI features.
    ("omnibox.show_ai_mode_omnibox_button", false),
    ("omnibox_everywhere.show_ai_mode", false),
    ("policy.built_in_ai_apis_enabled", false),
    ("policy.lens_desktop_ntp_search_enabled", false),
];

/// AI settings that take a level. For these, 1 means "not allowed".
const NOT_ALLOWED: &[&str] = &[
    "browser.gemini_settings",
    "lens.policy.lens_overlay_settings",
    "omnibox.ai_mode_settings",
    "omnibox.third_party_ai_chat_settings",
];

/// AI settings where 1 still allows some use, and 2 means "not allowed".
const DISABLED: &[&str] = &[
    "autofill.personal_context.find_and_fill_with_gemini_settings",
    "devtools.gen_ai_settings",
    "optimization_guide.model_execution.compose_enterprise_policy_allowed",
];

pub fn apply(profile: &RequestContext) {
    for &(name, on) in FLAGS {
        set(profile, name, |value| value.set_bool(on.into()));
    }
    for name in NOT_ALLOWED {
        set(profile, name, |value| value.set_int(1));
    }
    for name in DISABLED {
        set(profile, name, |value| value.set_int(2));
    }
}

fn set(profile: &RequestContext, name: &str, fill: impl FnOnce(&Value) -> i32) {
    let Some(mut value) = value_create() else {
        return;
    };
    fill(&value);
    // Chromium refuses the change without somewhere to write an error, and the
    // bindings turn an empty string into nothing, so this one starts with text.
    let mut error = CefString::from("unknown error");
    let set = profile.set_preference(
        Some(&CefString::from(name)),
        Some(&mut value),
        Some(&mut error),
    );
    debug_assert_eq!(set, 1, "{name}: {error}");
}
