//! Where Crust's behavior differs from Chromium's. Applied on every start.
//!
//! Crust is private by default, so these turn off Chromium's background
//! services, reporting and the features that send what you do to Google. Local
//! features, such as spell checking and autofill from saved data, stay on.
//! `app.rs` adds the matching command-line switches, including `--no-pings`
//! for `<a ping>` links, whose setting can't be changed here.

use cef::*;

/// Chromium's own switches for its extras.
const FLAGS: &[(&str, bool)] = &[
    // Extensions that other programs registered for Chrome.
    ("extensions.block_external_extensions", true),
    // Google Safe Browsing, which checks the sites you visit, and files you
    // download, against Google's lists.
    ("safebrowsing.enabled", false),
    // Sending Safe Browsing reports to Google.
    ("safebrowsing.scout_reporting_enabled", false),
    // Suggestions from Google when a page fails to load. They send the address
    // that failed to Google.
    ("alternate_error_pages.enabled", false),
    // Search suggestions, which send what you type to the search engine before
    // you press Enter.
    ("search.suggest_enabled", false),
    // Google's spelling service, which would send typed text to Google. The
    // local spell checker stays on.
    ("spellcheck.use_spelling_service", false),
    // Letting sites ask whether you're ready to pay, which can be used to
    // recognize you.
    ("payments.can_make_payment_enabled", false),
    // Google's ad topics, ad auctions between sites, and ad measurement.
    ("privacy_sandbox.m1.topics_enabled", false),
    ("privacy_sandbox.m1.fledge_enabled", false),
    ("privacy_sandbox.m1.ad_measurement_enabled", false),
    // Sending "Do Not Track" with requests.
    ("enable_do_not_track", true),
    // Sending feedback to Google.
    ("feedback_allowed", false),
    // URL-keyed data collection ("Make searches and browsing better").
    ("url_keyed_anonymized_data_collection.enabled", false),
    // Looking for Cast devices on the local network.
    ("media_router.enable_media_router", false),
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

/// Chromium's choice for loading pages before you open them:
/// 0 always, 1 only on Wi-Fi, 2 never.
const NEVER_PRELOAD: (&str, i32) = ("net.network_prediction_options", 2);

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
    let (name, never) = NEVER_PRELOAD;
    set(profile, name, |value| value.set_int(never));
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
