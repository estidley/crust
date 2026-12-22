//! Where the window was, so that it opens there again.

use dioxus_native::winit::dpi::{PhysicalPosition, PhysicalSize};
use dioxus_native::winit::window::{Window, WindowAttributes};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;
use std::sync::Mutex;
use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromRect};

const FILE: &str = "Window.json";
/// How far a second window is from the first, as in Chrome.
const STEP: i32 = 24;

static LAST: Mutex<Option<Place>> = Mutex::new(None);

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Place {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    maximized: bool,
}

impl Place {
    /// Whether enough of its top is on a screen to drag it somewhere else.
    fn is_reachable(self) -> bool {
        let top = RECT {
            left: self.x + 80,
            top: self.y,
            right: self.x + self.width as i32 - 80,
            bottom: self.y + 40,
        };
        // SAFETY: a plain question.
        self.width > 160
            && unsafe { !MonitorFromRect(&raw const top, MONITOR_DEFAULTTONULL).is_null() }
    }
}

/// Puts a new window where the last one was, or a bit further if that one is still `beside` it.
pub fn restore(looks: WindowAttributes, folder: Option<&Path>, beside: bool) -> WindowAttributes {
    let text = folder.and_then(|folder| fs::read(folder.join(FILE)).ok());
    let place = text.and_then(|text| serde_json::from_slice::<Place>(&text).ok());
    let Some(mut place) = place.filter(|place| place.is_reachable()) else {
        return looks;
    };
    if beside {
        place.x += STEP;
        place.y += STEP;
    }
    *LAST.lock().expect("no panics while held") = Some(place);
    looks
        .with_position(PhysicalPosition::new(place.x, place.y))
        .with_surface_size(PhysicalSize::new(place.width, place.height))
        .with_maximized(place.maximized)
}

/// Notes where the window is now.
pub fn note(window: &dyn Window) {
    if window.is_minimized().unwrap_or(false) || window.fullscreen().is_some() {
        return;
    }
    let mut last = LAST.lock().expect("no panics while held");
    let maximized = window.is_maximized();
    if maximized && let Some(last) = &mut *last {
        // Keeps the size to go back to.
        last.maximized = true;
        return;
    }
    let Ok(at) = window.outer_position() else {
        return;
    };
    let size = window.surface_size();
    if size.width > 0 && size.height > 0 {
        *last = Some(Place {
            x: at.x,
            y: at.y,
            width: size.width,
            height: size.height,
            maximized,
        });
    }
}

pub fn save(folder: Option<&Path>) {
    let last = *LAST.lock().expect("no panics while held");
    if let (Some(folder), Some(place)) = (folder, last)
        && let Ok(text) = serde_json::to_vec(&place)
    {
        // Without it, the window opens in the usual place.
        let _ = fs::write(folder.join(FILE), text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_open_only_where_people_can_reach_them() {
        let place = |x, y| Place {
            x,
            y,
            width: 1000,
            height: 700,
            maximized: false,
        };
        assert!(place(100, 100).is_reachable());
        assert!(!place(-90_000, 100).is_reachable());
        assert!(!place(100, 90_000).is_reachable());
    }
}
