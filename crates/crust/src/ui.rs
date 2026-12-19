//! Shields UI integration hooks.
//!
//! Crust renders its Shields toast button and pop-down bubble natively inside
//! Chromium's toolbar via the built-in pinned `Crust Shields` extension
//! (`shields_ext.rs`), directly to the right of the URL box with transparent
//! toolbar theming and zero floating overlay windows.

use crate::pages;
use cef::*;

pub fn start() {}

pub fn close_all() {}

pub fn tab_created(_browser: &Browser) {}

pub fn tab_closed(_browser: &Browser) {}

pub fn mark_active(_browser: &Browser) {}

pub fn refresh_buttons() {}

pub fn refresh() {
    pages::refresh_panels();
}

pub fn is_shields_shortcut(_event: &KeyEvent) -> bool {
    false
}

pub fn toggle_panel(_browser: &Browser) {}

pub fn close_panel() {}

pub fn show_panel_for(_browser: &Browser) {}
