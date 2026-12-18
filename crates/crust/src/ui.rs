//! The toast toolbar button with its blocked-count badge, and the Shields
//! pop-down. Chromium draws its own toolbar in the Chrome runtime, so the
//! button is a small owned window that floats over the toolbar next to the
//! right end of the address bar, and the pop-down is a frameless window that
//! shows crust://shields/panel.

use crate::app;
use crate::filter::SHIELDS;
use crate::pages;
use cef::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicIsize, Ordering};
use url::Url;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreatePen, CreateSolidBrush, DT_CENTER, DT_SINGLELINE, DT_VCENTER,
    DeleteObject, DrawTextW, EndPaint, FillRect, GetStockObject, HOLLOW_BRUSH, InvalidateRect,
    PAINTSTRUCT, PS_SOLID, RoundRect, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const BUTTON_CLASS: &str = "CrustShieldsButton";
const PANEL_CLASS: &str = "CrustShieldsPanel";
const TIMER_ID: usize = 1;

/// The tab whose button was clicked last, used to match a new panel to its tab.
static OPEN_PANEL_TAB: AtomicIsize = AtomicIsize::new(-1);

struct TabUi {
    browser: Browser,
    button: HWND,
    panel: HWND,
    panel_browser: Option<Browser>,
}

thread_local! {
    static UI: RefCell<HashMap<i32, TabUi>> = RefCell::new(HashMap::new());
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn top_window(browser: &Browser) -> HWND {
    let Some(host) = browser.host() else {
        return std::ptr::null_mut();
    };
    let handle = host.window_handle().0 as HWND;
    if handle.is_null() {
        return handle;
    }
    let root = unsafe { GetAncestor(handle, GA_ROOT) };
    if root.is_null() { handle } else { root }
}

fn scale(window: HWND, value: i32) -> i32 {
    let dpi = unsafe { GetDpiForWindow(window) } as i32;
    if dpi <= 0 { value } else { value * dpi / 96 }
}

pub fn start() {
    unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        for (name, proc) in [
            (BUTTON_CLASS, Some(button_proc as _)),
            (PANEL_CLASS, Some(panel_proc as _)),
        ] {
            let name = wide(name);
            let class = WNDCLASSW {
                lpfnWndProc: proc,
                hInstance: instance,
                lpszClassName: name.as_ptr(),
                hCursor: LoadCursorW(std::ptr::null_mut(), IDC_HAND),
                ..std::mem::zeroed()
            };
            RegisterClassW(&class);
        }
    }
}

pub fn close_all() {
    let windows: Vec<(HWND, HWND)> =
        UI.with_borrow(|all| all.values().map(|ui| (ui.button, ui.panel)).collect());
    for (button, panel) in windows {
        unsafe {
            if !panel.is_null() {
                DestroyWindow(panel);
            }
            if !button.is_null() {
                DestroyWindow(button);
            }
        }
    }
    UI.with_borrow_mut(|all| all.clear());
}

pub fn tab_created(browser: &Browser) {
    let id = browser.identifier();
    let owner = top_window(browser);
    let button = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            wide(BUTTON_CLASS).as_ptr(),
            wide("Crust Shields").as_ptr(),
            WS_POPUP,
            0,
            0,
            10,
            10,
            owner,
            std::ptr::null_mut(),
            GetModuleHandleW(std::ptr::null()),
            std::ptr::null(),
        )
    };
    if button.is_null() {
        return;
    }
    unsafe {
        SetWindowLongPtrW(button, GWLP_USERDATA, id as isize);
        SetTimer(button, TIMER_ID, 250, None);
    }
    UI.with_borrow_mut(|all| {
        all.insert(
            id,
            TabUi {
                browser: browser.clone(),
                button,
                panel: std::ptr::null_mut(),
                panel_browser: None,
            },
        );
    });
    place_button(id);
}

pub fn tab_closed(browser: &Browser) {
    let id = browser.identifier();
    let ui = UI.with_borrow_mut(|all| all.remove(&id));
    if let Some(ui) = ui {
        unsafe {
            if !ui.panel.is_null() {
                DestroyWindow(ui.panel);
            }
            if !ui.button.is_null() {
                DestroyWindow(ui.button);
            }
        }
    }
}

/// Places the button over the toolbar, left of Chromium's own right-side buttons.
fn place_button(id: i32) {
    UI.with_borrow(|all| {
        let Some(ui) = all.get(&id) else { return };
        let owner = top_window(&ui.browser);
        if owner.is_null() {
            return;
        }
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        unsafe { GetWindowRect(owner, &mut rect) };
        let visible = unsafe { IsWindowVisible(owner) != 0 && IsIconic(owner) == 0 };
        let active = is_active_tab(id, owner);
        let size = scale(owner, 34);
        // Right-side Chrome buttons: menu, profile, and window controls.
        let right = rect.right - scale(owner, 190);
        let top = rect.top + scale(owner, 88);
        unsafe {
            if visible && active {
                SetWindowPos(
                    ui.button,
                    HWND_TOP,
                    right - size,
                    top,
                    size,
                    size,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            } else {
                ShowWindow(ui.button, SW_HIDE);
            }
        }
    });
}

/// Whether this tab is the one showing in its window. Chromium hides the
/// render widget of background tabs.
fn is_active_tab(id: i32, owner: HWND) -> bool {
    let Some(browser) = app::browser_by_id(id) else {
        return false;
    };
    let Some(host) = browser.host() else {
        return false;
    };
    let widget = host.window_handle().0 as HWND;
    if widget == owner {
        // Chrome runtime may report the top window; fall back to comparing titles.
        return true;
    }
    unsafe { IsWindowVisible(widget) != 0 }
}

pub fn refresh() {
    let ids: Vec<i32> = UI.with_borrow(|all| all.keys().copied().collect());
    for id in ids {
        UI.with_borrow(|all| {
            if let Some(ui) = all.get(&id) {
                unsafe { InvalidateRect(ui.button, std::ptr::null(), 1) };
            }
        });
        pages::refresh_panels();
        place_button(id);
    }
}

fn tab_for_window(window: HWND) -> i32 {
    unsafe { GetWindowLongPtrW(window, GWLP_USERDATA) as i32 }
}

fn paint_button(window: HWND) {
    let id = tab_for_window(window);
    let mut ps = PAINTSTRUCT::default();
    unsafe {
        let dc = BeginPaint(window, &mut ps);
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        GetClientRect(window, &mut rect);
        let dark = false;
        let background = CreateSolidBrush(if dark { 0x00352b24 } else { 0x00f3f3f3 });
        FillRect(dc, &rect, background);
        DeleteObject(background as _);

        let (count, down) = match app::browser_by_id(id) {
            Some(browser) => {
                let url = app::tab_url(&browser);
                let down = Url::parse(&url)
                    .ok()
                    .map(|u| !SHIELDS.effective_for_url(&u).enabled)
                    .unwrap_or(false);
                (SHIELDS.log_for_tab(id).total, down)
            }
            None => (0, false),
        };
        let color = if down { 0x00808080 } else { 0x001e69d2 };
        let pen = CreatePen(PS_SOLID, scale(window, 2).max(1), color);
        let old_pen = SelectObject(dc, pen as _);
        let old_brush = SelectObject(dc, GetStockObject(HOLLOW_BRUSH));
        let w = rect.right;
        let h = rect.bottom;
        // Toast: a rounded slice with a rounded top crust.
        RoundRect(
            dc,
            w * 22 / 100,
            h * 40 / 100,
            w * 72 / 100,
            h * 82 / 100,
            6,
            6,
        );
        RoundRect(
            dc,
            w * 16 / 100,
            h * 18 / 100,
            w * 78 / 100,
            h * 48 / 100,
            10,
            10,
        );
        RoundRect(
            dc,
            w * 38 / 100,
            h * 50 / 100,
            w * 58 / 100,
            h * 68 / 100,
            3,
            3,
        );
        SelectObject(dc, old_brush);
        SelectObject(dc, old_pen);
        DeleteObject(pen as _);

        if count > 0 {
            let text = if count > 99 {
                "99+".to_owned()
            } else {
                count.to_string()
            };
            let badge = CreateSolidBrush(0x001e69d2);
            let badge_rect = RECT {
                left: w * 52 / 100,
                top: 0,
                right: w,
                bottom: h * 46 / 100,
            };
            let old = SelectObject(dc, badge as _);
            RoundRect(
                dc,
                badge_rect.left,
                badge_rect.top,
                badge_rect.right,
                badge_rect.bottom,
                8,
                8,
            );
            SelectObject(dc, old);
            DeleteObject(badge as _);
            let font = CreateFontW(
                -scale(window, 10),
                0,
                0,
                0,
                600,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                wide("Segoe UI").as_ptr(),
            );
            let old_font = SelectObject(dc, font as _);
            SetBkMode(dc, TRANSPARENT as i32);
            SetTextColor(dc, 0x00ffffff);
            let mut text_w = wide(&text);
            let mut r = badge_rect;
            DrawTextW(
                dc,
                text_w.as_mut_ptr(),
                -1,
                &mut r,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
            SelectObject(dc, old_font);
            DeleteObject(font as _);
        }
        EndPaint(window, &ps);
    }
}

unsafe extern "system" fn button_proc(
    window: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_PAINT => {
            paint_button(window);
            0
        }
        WM_TIMER => {
            let id = tab_for_window(window);
            place_button(id);
            check_shortcut();
            0
        }
        WM_LBUTTONUP => {
            let id = tab_for_window(window);
            if let Some(browser) = app::browser_by_id(id) {
                toggle_panel(&browser);
            }
            0
        }
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        _ => unsafe { DefWindowProcW(window, msg, wparam, lparam) },
    }
}

unsafe extern "system" fn panel_proc(
    window: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_SIZE => {
            let id = tab_for_window(window);
            let child = unsafe { GetWindow(window, GW_CHILD) };
            if !child.is_null() {
                let mut rect = RECT {
                    left: 0,
                    top: 0,
                    right: 0,
                    bottom: 0,
                };
                unsafe {
                    GetClientRect(window, &mut rect);
                    MoveWindow(child, 0, 0, rect.right, rect.bottom, 1);
                }
            }
            let _ = id;
            0
        }
        WM_CLOSE => {
            unsafe { ShowWindow(window, SW_HIDE) };
            0
        }
        _ => unsafe { DefWindowProcW(window, msg, wparam, lparam) },
    }
}

pub fn is_shields_shortcut(event: &KeyEvent) -> bool {
    let alt = event.modifiers & 8 != 0;
    let shift = event.modifiers & 2 != 0;
    let control = event.modifiers & 4 != 0;
    event.type_ == KeyEventType::RAWKEYDOWN
        && alt
        && shift
        && !control
        && event.windows_key_code == 'S' as i32
}

static mut SHORTCUT_DOWN: bool = false;

/// Polls Alt+Shift+S so the shortcut also works while the toolbar has focus.
fn check_shortcut() {
    let down = |key: i32| unsafe { GetAsyncKeyState(key) as u16 & 0x8000 != 0 };
    let pressed = down(0x12) && down(0x10) && down('S' as i32);
    unsafe {
        if pressed && !SHORTCUT_DOWN {
            let foreground = GetAncestor(GetForegroundWindow(), GA_ROOT);
            let id = UI.with_borrow(|all| {
                all.iter()
                    .find(|(id, ui)| {
                        top_window(&ui.browser) == foreground && is_active_tab(**id, foreground)
                    })
                    .map(|(id, _)| *id)
            });
            if let Some(id) = id
                && let Some(browser) = app::browser_by_id(id)
            {
                toggle_panel(&browser);
            }
        }
        SHORTCUT_DOWN = pressed;
    }
}

pub fn toggle_panel(browser: &Browser) {
    let id = browser.identifier();
    let open = UI.with_borrow(|all| {
        all.get(&id)
            .map(|ui| !ui.panel.is_null() && unsafe { IsWindowVisible(ui.panel) != 0 })
            .unwrap_or(false)
    });
    if open {
        close_panel_for(id);
    } else {
        open_panel(browser);
    }
}

pub fn close_panel() {
    let ids: Vec<i32> = UI.with_borrow(|all| all.keys().copied().collect());
    for id in ids {
        close_panel_for(id);
    }
}

fn close_panel_for(id: i32) {
    UI.with_borrow(|all| {
        if let Some(ui) = all.get(&id)
            && !ui.panel.is_null()
        {
            unsafe { ShowWindow(ui.panel, SW_HIDE) };
        }
    });
}

pub fn show_panel_for(browser: &Browser) {
    open_panel(browser);
}

fn open_panel(browser: &Browser) {
    let id = browser.identifier();
    let owner = top_window(browser);
    if owner.is_null() {
        return;
    }
    let width = scale(owner, 520);
    let height = scale(owner, 680);
    let mut button_rect = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    let exists = UI.with_borrow(|all| {
        all.get(&id)
            .map(|ui| ui.button)
            .unwrap_or(std::ptr::null_mut())
    });
    if !exists.is_null() {
        unsafe { GetWindowRect(exists, &mut button_rect) };
    }
    let x = button_rect.right - width;
    let y = button_rect.bottom + scale(owner, 4);

    let panel = UI.with_borrow(|all| {
        all.get(&id)
            .map(|ui| ui.panel)
            .unwrap_or(std::ptr::null_mut())
    });
    let panel = if panel.is_null() {
        let created = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                wide(PANEL_CLASS).as_ptr(),
                wide("Crust Shields").as_ptr(),
                WS_POPUP | WS_BORDER | WS_CLIPCHILDREN,
                x,
                y,
                width,
                height,
                owner,
                std::ptr::null_mut(),
                GetModuleHandleW(std::ptr::null()),
                std::ptr::null(),
            )
        };
        if created.is_null() {
            return;
        }
        unsafe { SetWindowLongPtrW(created, GWLP_USERDATA, id as isize) };
        UI.with_borrow_mut(|all| {
            if let Some(ui) = all.get_mut(&id) {
                ui.panel = created;
            }
        });
        pages::expect_panel_for(id);
        OPEN_PANEL_TAB.store(id as isize, Ordering::Relaxed);
        let info = WindowInfo {
            runtime_style: RuntimeStyle::ALLOY,
            ..Default::default()
        }
        .set_as_child(
            sys::HWND(created as *mut _),
            &Rect {
                x: 0,
                y: 0,
                width,
                height,
            },
        );
        let url = format!("crust://shields/panel?tab={id}");
        let mut client = crate::panel_client::PanelClient::new();
        app::profile_ref(|profile| {
            browser_host_create_browser(
                Some(&info),
                Some(&mut client),
                Some(&CefString::from(url.as_str())),
                Some(&BrowserSettings::default()),
                app::extra_info().as_mut(),
                profile.as_mut(),
            );
        });
        created
    } else {
        if let Some(panel_browser) =
            UI.with_borrow(|all| all.get(&id).and_then(|ui| ui.panel_browser.clone()))
        {
            panel_browser.reload_ignore_cache();
        }
        panel
    };
    unsafe {
        SetWindowPos(panel, HWND_TOP, x, y, width, height, SWP_SHOWWINDOW);
        SetForegroundWindow(panel);
    }
}

pub fn panel_browser_created(browser: &Browser) {
    let tab = OPEN_PANEL_TAB.load(Ordering::Relaxed) as i32;
    UI.with_borrow_mut(|all| {
        if let Some(ui) = all.get_mut(&tab) {
            ui.panel_browser = Some(browser.clone());
        }
    });
}

#[allow(dead_code)]
fn unused(_: POINT) {}
