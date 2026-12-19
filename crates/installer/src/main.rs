//! Chrome-style Windows GUI installer, updater & uninstaller for Crust (`CrustSetup.exe`).
//!
//! Default behavior (double-click):
//! 1. Opens a clean, toast-branded installer window (dark/light aware).
//! 2. Installs or updates the bundled Crust browser in `%LOCALAPPDATA%\Crust\Application`.
//! 3. Saves a lightweight updater/uninstaller stub (`setup.exe`) and sets AppContainer ACLs.
//! 4. Creates Desktop and Start Menu shortcuts with the official Crust toast icon.
//! 5. Registers Crust in Windows Installed Apps and Default Apps (`--register-default-browser`).
//! 6. Launches Crust automatically and closes the installer.
//!
//! Supported flags:
//!   --install-dir <PATH>     Override installation directory
//!   --shortcuts-dir <PATH>   Write test shortcuts into a custom folder instead of Desktop/Start Menu
//!   --no-shortcuts           Skip creating Desktop / Start Menu shortcuts
//!   --no-register            Skip Uninstall and Default Browser registry entries
//!   --no-launch              Do not launch Crust after installing
//!   --silent                 Run headlessly with no GUI window or dialogs
//!   --update                 Check GitHub Releases, verify SHA-256, and update Crust in place
//!   --check-update           Check GitHub Releases for a newer version without installing
//!   --force                  With --update, reinstall even if already on the latest version
//!   --update-repo <O/R>      Override GitHub Releases repo (default: estidley/crust)
//!   --uninstall              Uninstall Crust from the install directory
//!   --remove-user-data       With --uninstall, also remove `%LOCALAPPDATA%\Crust\User Data`

#![cfg_attr(not(test), windows_subsystem = "windows")]

mod archive;
mod updater;
mod windows_shell;

use std::cell::RefCell;
use std::env;
use std::fs;
use std::io;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::Mutex;
use std::thread;
use windows_shell::{apply_dark_titlebar, prefers_dark_mode, wide};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, DT_LEFT, DT_SINGLELINE, DT_VCENTER, DeleteObject,
    DrawTextW, EndPaint, FillRect, InvalidateRect, PAINTSTRUCT, RoundRect, SelectObject, SetBkMode,
    SetTextColor, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const WINDOW_CLASS: &str = "CrustInstallerWindow";
const WM_PROGRESS: u32 = WM_APP + 1;
const WM_DONE: u32 = WM_APP + 2;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const TOAST_PNG_128: &[u8] = include_bytes!("../../../assets/brand/crust/128.png");

#[derive(Clone, Debug)]
struct Options {
    install_dir: PathBuf,
    shortcuts_dir: Option<PathBuf>,
    create_shortcuts: bool,
    register_windows: bool,
    launch_after: bool,
    silent: bool,
    uninstall: bool,
    remove_user_data: bool,
    update: bool,
    check_update: bool,
    force_update: bool,
    update_repo: String,
}

impl Options {
    fn parse() -> Result<Self, String> {
        let mut args = env::args().skip(1);
        let mut install_dir = None;
        let mut shortcuts_dir = None;
        let mut create_shortcuts = true;
        let mut register_windows = true;
        let mut launch_after = true;
        let mut silent = false;
        let mut uninstall = false;
        let mut remove_user_data = false;
        let mut update = false;
        let mut check_update = false;
        let mut force_update = false;
        let mut update_repo = updater::DEFAULT_UPDATE_REPO.to_owned();

        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--install-dir" => {
                    let val = args.next().ok_or("--install-dir requires a path")?;
                    install_dir = Some(PathBuf::from(val));
                }
                "--shortcuts-dir" => {
                    let val = args.next().ok_or("--shortcuts-dir requires a path")?;
                    shortcuts_dir = Some(PathBuf::from(val));
                }
                "--update-repo" => {
                    let val = args.next().ok_or("--update-repo requires owner/repo")?;
                    update_repo = val;
                }
                "--no-shortcuts" => create_shortcuts = false,
                "--no-register" => register_windows = false,
                "--no-launch" => launch_after = false,
                "--silent" => silent = true,
                "--uninstall" => uninstall = true,
                "--remove-user-data" => remove_user_data = true,
                "--update" => update = true,
                "--check-update" => check_update = true,
                "--force" => force_update = true,
                other => {
                    if let Some(val) = other.strip_prefix("--install-dir=") {
                        install_dir = Some(PathBuf::from(val));
                    } else if let Some(val) = other.strip_prefix("--shortcuts-dir=") {
                        shortcuts_dir = Some(PathBuf::from(val));
                    } else if let Some(val) = other.strip_prefix("--update-repo=") {
                        update_repo = val.to_owned();
                    }
                }
            }
        }

        let install_dir = match install_dir {
            Some(dir) => dir,
            None if uninstall || update || check_update => env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(Path::to_path_buf))
                .or_else(windows_shell::default_install_dir)
                .ok_or("Could not determine Crust installation folder.")?,
            None => windows_shell::default_install_dir()
                .ok_or("LOCALAPPDATA is not set; pass --install-dir <PATH>.")?,
        };

        updater::validate_repo(&update_repo)?;

        Ok(Self {
            install_dir,
            shortcuts_dir,
            create_shortcuts,
            register_windows,
            launch_after: launch_after && !silent,
            silent,
            uninstall,
            remove_user_data,
            update,
            check_update,
            force_update,
            update_repo,
        })
    }
}

struct SharedState {
    heading: String,
    status: String,
    percent: u32,
    result: Option<Result<(), String>>,
}

static STATE: Mutex<Option<SharedState>> = Mutex::new(None);

thread_local! {
    static TOAST_ICON: RefCell<HICON> = const { RefCell::new(std::ptr::null_mut()) };
}

fn set_state(hwnd: isize, heading: Option<&str>, status: &str, percent: u32) {
    if let Ok(mut guard) = STATE.lock()
        && let Some(state) = guard.as_mut()
    {
        if let Some(h) = heading {
            state.heading = h.to_owned();
        }
        state.status = status.to_owned();
        state.percent = percent.min(100);
    }
    if hwnd != 0 {
        unsafe { PostMessageW(hwnd as HWND, WM_PROGRESS, 0, 0) };
    }
}

fn finish_state(hwnd: isize, outcome: Result<(), String>) {
    if let Ok(mut guard) = STATE.lock()
        && let Some(state) = guard.as_mut()
    {
        state.result = Some(outcome);
    }
    if hwnd != 0 {
        unsafe { PostMessageW(hwnd as HWND, WM_DONE, 0, 0) };
    }
}

fn perform_install(opts: &Options, hwnd: isize) -> Result<(), String> {
    let exe = env::current_exe().map_err(|e| format!("Failed to locate installer: {e}"))?;
    let install_dir = &opts.install_dir;
    let crust_exe = install_dir.join("crust.exe");
    let setup_exe = install_dir.join("setup.exe");
    let is_upgrade = crust_exe.exists();
    let heading = if is_upgrade {
        "Updating Crust"
    } else {
        "Installing Crust"
    };
    let verb = if is_upgrade { "Updating" } else { "Installing" };

    set_state(
        hwnd,
        Some(heading),
        if is_upgrade {
            "Preparing update..."
        } else {
            "Preparing installation..."
        },
        4,
    );
    if is_upgrade {
        set_state(hwnd, None, "Closing running Crust windows...", 8);
        windows_shell::stop_running_crust(&crust_exe);
        thread::sleep(std::time::Duration::from_millis(350));
    }

    let mut last_pct = 8u32;
    let extracted_bytes = archive::extract_from_exe(&exe, install_dir, |done, total, _file| {
        let pct = done
            .saturating_mul(74)
            .checked_div(total)
            .map_or(50, |v| 10 + v as u32);
        if pct > last_pct {
            last_pct = pct;
            let show = pct.min(84);
            set_state(hwnd, None, &format!("{verb} Crust... ({show}%)"), show);
        }
    })
    .map_err(|e| format!("Could not extract Crust files: {e}"))?;

    set_state(hwnd, None, "Setting up uninstaller and permissions...", 87);
    if exe != setup_exe {
        archive::copy_uninstaller_stub(&exe, &setup_exe)
            .map_err(|e| format!("Could not write uninstaller: {e}"))?;
    }
    windows_shell::grant_appcontainer_read(install_dir);

    if opts.create_shortcuts {
        set_state(hwnd, None, "Creating shortcuts...", 91);
        create_all_shortcuts(opts, &crust_exe, install_dir)
            .map_err(|e| format!("Could not create shortcuts: {e}"))?;
    }

    if opts.register_windows {
        set_state(hwnd, None, "Registering Crust with Windows...", 95);
        windows_shell::register_uninstall_entry(
            install_dir,
            &crust_exe,
            &setup_exe,
            extracted_bytes,
        )
        .map_err(|e| format!("Could not register Crust in Installed Apps: {e}"))?;

        let _ = Command::new(&crust_exe)
            .arg("--register-default-browser")
            .creation_flags(CREATE_NO_WINDOW)
            .status();
        windows_shell::notify_shell();
    }

    if opts.launch_after {
        set_state(hwnd, None, "Launching Crust...", 100);
        let _ = Command::new(&crust_exe)
            .current_dir(install_dir)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        thread::sleep(std::time::Duration::from_millis(500));
    } else {
        set_state(hwnd, None, "Crust is installed.", 100);
    }

    Ok(())
}

fn create_all_shortcuts(opts: &Options, crust_exe: &Path, install_dir: &Path) -> io::Result<()> {
    let desc = "Access the Internet";
    if let Some(custom) = &opts.shortcuts_dir {
        windows_shell::create_shortcut(&custom.join("Crust.lnk"), crust_exe, install_dir, desc)?;
        return Ok(());
    }
    if let Some(desktop) = windows_shell::desktop_dir() {
        windows_shell::create_shortcut(&desktop.join("Crust.lnk"), crust_exe, install_dir, desc)?;
    }
    if let Some(programs) = windows_shell::start_menu_programs_dir() {
        windows_shell::create_shortcut(&programs.join("Crust.lnk"), crust_exe, install_dir, desc)?;
    }
    Ok(())
}

fn remove_all_shortcuts(opts: &Options) {
    if let Some(custom) = &opts.shortcuts_dir {
        let _ = fs::remove_file(custom.join("Crust.lnk"));
        return;
    }
    if let Some(desktop) = windows_shell::desktop_dir() {
        let _ = fs::remove_file(desktop.join("Crust.lnk"));
    }
    if let Some(programs) = windows_shell::start_menu_programs_dir() {
        let _ = fs::remove_file(programs.join("Crust.lnk"));
    }
}

fn perform_uninstall(opts: &Options, hwnd: isize) -> Result<(), String> {
    let install_dir = &opts.install_dir;
    if install_dir.parent().is_none() || install_dir.as_os_str().is_empty() {
        return Err("Refusing to uninstall from a drive root directory.".to_owned());
    }
    let crust_exe = install_dir.join("crust.exe");
    let current_exe = env::current_exe().ok();

    set_state(hwnd, Some("Uninstalling Crust"), "Closing Crust...", 15);
    if crust_exe.exists() {
        windows_shell::stop_running_crust(&crust_exe);
        thread::sleep(std::time::Duration::from_millis(350));
    }

    if opts.register_windows {
        set_state(hwnd, None, "Removing Windows registration...", 35);
        if crust_exe.exists() {
            let _ = Command::new(&crust_exe)
                .arg("--unregister-default-browser")
                .creation_flags(CREATE_NO_WINDOW)
                .status();
        }
        let _ = windows_shell::unregister_uninstall_entry();
    }

    if opts.create_shortcuts {
        set_state(hwnd, None, "Removing shortcuts...", 55);
        remove_all_shortcuts(opts);
        windows_shell::notify_shell();
    }

    set_state(hwnd, None, "Removing Crust files...", 75);
    let mut self_inside_dir = false;
    if install_dir.exists()
        && let Ok(entries) = fs::read_dir(install_dir)
    {
        for entry in entries.flatten() {
            let path = entry.path();
            if current_exe.as_ref().is_some_and(|me| same_path(me, &path)) {
                self_inside_dir = true;
                continue;
            }
            if path.is_dir() {
                let _ = fs::remove_dir_all(&path);
            } else {
                let _ = fs::remove_file(&path);
            }
        }
    }

    if opts.remove_user_data
        && let Some(user_data) = windows_shell::default_user_data_dir()
    {
        set_state(hwnd, None, "Removing browsing data...", 90);
        let _ = fs::remove_dir_all(user_data);
    }

    if self_inside_dir {
        windows_shell::schedule_self_delete(install_dir);
    } else if install_dir.exists() {
        let _ = fs::remove_dir_all(install_dir);
    }

    set_state(hwnd, None, "Crust has been uninstalled.", 100);
    if !opts.silent {
        thread::sleep(std::time::Duration::from_millis(450));
    }
    Ok(())
}

fn perform_update(opts: &Options, hwnd: isize) -> Result<(), String> {
    set_state(
        hwnd,
        Some("Updating Crust"),
        "Checking GitHub Releases for updates...",
        10,
    );
    let release = updater::fetch_latest_release(&opts.update_repo)?;
    let has_newer = updater::is_newer_version(updater::CURRENT_VERSION, &release.tag);
    if opts.check_update {
        let msg = if has_newer {
            format!(
                "Update available: {} (installed: v{})",
                release.tag,
                updater::CURRENT_VERSION
            )
        } else {
            format!("Crust is up to date ({}).", release.tag)
        };
        set_state(hwnd, None, &msg, 100);
        if !opts.silent {
            thread::sleep(std::time::Duration::from_millis(900));
        }
        return Ok(());
    }
    if !has_newer && !opts.force_update {
        set_state(
            hwnd,
            None,
            &format!("Crust is already up to date ({}).", release.tag),
            100,
        );
        if !opts.silent {
            thread::sleep(std::time::Duration::from_millis(900));
        }
        return Ok(());
    }

    let downloaded = updater::download_and_verify(&release, |status, pct| {
        set_state(hwnd, None, status, pct);
    })?;

    set_state(hwnd, None, "Applying update...", 92);
    let mut cmd = Command::new(&downloaded);
    cmd.arg("--install-dir").arg(&opts.install_dir);
    if let Some(sdir) = &opts.shortcuts_dir {
        cmd.arg("--shortcuts-dir").arg(sdir);
    }
    if !opts.create_shortcuts {
        cmd.arg("--no-shortcuts");
    }
    if !opts.register_windows {
        cmd.arg("--no-register");
    }
    if !opts.launch_after {
        cmd.arg("--no-launch");
    }
    if opts.silent {
        cmd.arg("--silent");
    }
    let status = cmd
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(|e| format!("Failed to run downloaded updater: {e}"))?;
    let _ = fs::remove_file(&downloaded);
    if let Some(parent) = downloaded.parent() {
        let _ = fs::remove_dir_all(parent);
    }
    if !status.success() {
        return Err(format!("Downloaded updater exited with {status}"));
    }
    set_state(
        hwnd,
        None,
        &format!("Crust updated to {}.", release.tag),
        100,
    );
    Ok(())
}

fn same_path(a: &Path, b: &Path) -> bool {
    let a = fs::canonicalize(a).unwrap_or_else(|_| a.to_path_buf());
    let b = fs::canonicalize(b).unwrap_or_else(|_| b.to_path_buf());
    a.to_string_lossy()
        .eq_ignore_ascii_case(&b.to_string_lossy())
}

fn scale(hwnd: HWND, px: i32) -> i32 {
    let dpi = unsafe { GetDpiForWindow(hwnd) } as i32;
    if dpi <= 0 { px } else { px * dpi / 96 }
}

fn rgb(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

fn load_toast_hicon(size: i32) -> HICON {
    TOAST_ICON.with_borrow_mut(|slot| {
        if !slot.is_null() {
            return *slot;
        }
        let icon = unsafe {
            CreateIconFromResourceEx(
                TOAST_PNG_128.as_ptr(),
                TOAST_PNG_128.len() as u32,
                1,
                0x0003_0000,
                size,
                size,
                LR_DEFAULTCOLOR,
            )
        };
        *slot = icon;
        icon
    })
}

fn paint_window(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let (heading, status, percent) = STATE
        .lock()
        .ok()
        .and_then(|g| {
            g.as_ref()
                .map(|s| (s.heading.clone(), s.status.clone(), s.percent))
        })
        .unwrap_or_else(|| ("Installing Crust".to_owned(), String::new(), 0));

    unsafe {
        let dc = BeginPaint(hwnd, &mut ps);
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        GetClientRect(hwnd, &mut rect);

        let dark = prefers_dark_mode();
        let bg_color = if dark {
            rgb(0x26, 0x1c, 0x19)
        } else {
            rgb(0xff, 0xf8, 0xf1)
        };
        let fg_color = if dark {
            rgb(0xff, 0xf6, 0xe9)
        } else {
            rgb(0x2b, 0x21, 0x18)
        };
        let muted_color = if dark {
            rgb(0xc8, 0xab, 0x98)
        } else {
            rgb(0x7a, 0x6a, 0x5c)
        };
        let track_color = if dark {
            rgb(0x43, 0x2b, 0x24)
        } else {
            rgb(0xeb, 0xdd, 0xd0)
        };
        let accent_color = rgb(0xd8, 0x78, 0x39);

        let bg_brush = CreateSolidBrush(bg_color);
        FillRect(dc, &rect, bg_brush);
        DeleteObject(bg_brush as _);

        let pad = scale(hwnd, 28);
        let icon_sz = scale(hwnd, 80);
        let icon_y = (rect.bottom - icon_sz) / 2;
        let icon = load_toast_hicon(icon_sz);
        if !icon.is_null() {
            DrawIconEx(
                dc,
                pad,
                icon_y,
                icon,
                icon_sz,
                icon_sz,
                0,
                std::ptr::null_mut(),
                DI_NORMAL,
            );
        }

        let text_left = pad + icon_sz + scale(hwnd, 22);
        let text_right = rect.right - pad;
        SetBkMode(dc, TRANSPARENT as i32);

        // Heading
        let title_font = CreateFontW(
            -scale(hwnd, 20),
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
        let old_font = SelectObject(dc, title_font as _);
        SetTextColor(dc, fg_color);
        let mut r_head = RECT {
            left: text_left,
            top: scale(hwnd, 38),
            right: text_right,
            bottom: scale(hwnd, 68),
        };
        let mut head_w = wide(&heading);
        DrawTextW(
            dc,
            head_w.as_mut_ptr(),
            -1,
            &mut r_head,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
        SelectObject(dc, old_font);
        DeleteObject(title_font as _);

        // Status text
        let body_font = CreateFontW(
            -scale(hwnd, 13),
            0,
            0,
            0,
            400,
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
        let old_font = SelectObject(dc, body_font as _);
        SetTextColor(dc, muted_color);
        let mut r_status = RECT {
            left: text_left,
            top: scale(hwnd, 72),
            right: text_right,
            bottom: scale(hwnd, 96),
        };
        let mut status_w = wide(&status);
        DrawTextW(
            dc,
            status_w.as_mut_ptr(),
            -1,
            &mut r_status,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );

        // Progress bar track + fill
        let bar_top = scale(hwnd, 108);
        let bar_h = scale(hwnd, 10);
        let bar_w = (text_right - text_left).max(40);
        let radius = bar_h;

        let track_brush = CreateSolidBrush(track_color);
        let old_brush = SelectObject(dc, track_brush as _);
        let null_pen = windows_sys::Win32::Graphics::Gdi::GetStockObject(
            windows_sys::Win32::Graphics::Gdi::NULL_PEN,
        );
        let old_pen = SelectObject(dc, null_pen);
        RoundRect(
            dc,
            text_left,
            bar_top,
            text_left + bar_w,
            bar_top + bar_h,
            radius,
            radius,
        );

        let fill_w = ((bar_w as u64 * percent.min(100) as u64) / 100) as i32;
        if fill_w > 0 {
            let fill_brush = CreateSolidBrush(accent_color);
            SelectObject(dc, fill_brush as _);
            RoundRect(
                dc,
                text_left,
                bar_top,
                text_left + fill_w.max(bar_h),
                bar_top + bar_h,
                radius,
                radius,
            );
            SelectObject(dc, old_brush);
            DeleteObject(fill_brush as _);
        } else {
            SelectObject(dc, old_brush);
        }
        SelectObject(dc, old_pen);
        DeleteObject(track_brush as _);

        // Footer note
        let foot_font = CreateFontW(
            -scale(hwnd, 11),
            0,
            0,
            0,
            400,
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
        SelectObject(dc, foot_font as _);
        SetTextColor(dc, muted_color);
        let mut r_foot = RECT {
            left: text_left,
            top: scale(hwnd, 132),
            right: text_right,
            bottom: scale(hwnd, 154),
        };
        let mut foot_w = wide("A fast, light web browser for Windows");
        DrawTextW(
            dc,
            foot_w.as_mut_ptr(),
            -1,
            &mut r_foot,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
        SelectObject(dc, old_font);
        DeleteObject(body_font as _);
        DeleteObject(foot_font as _);

        EndPaint(hwnd, &ps);
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_PAINT => {
            paint_window(hwnd);
            0
        }
        WM_ERASEBKGND => 1,
        WM_PROGRESS => {
            unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
            0
        }
        WM_DONE => {
            let err = STATE.lock().ok().and_then(|g| {
                g.as_ref()
                    .and_then(|s| s.result.as_ref()?.as_ref().err().cloned())
            });
            if let Some(msg) = err {
                let title = wide("Crust Installer");
                let text = wide(&msg);
                unsafe { MessageBoxW(hwnd, text.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR) };
            }
            unsafe { DestroyWindow(hwnd) };
            0
        }
        WM_CLOSE => 0, // Wait for install/uninstall worker to complete cleanly.
        WM_DESTROY => {
            TOAST_ICON.with_borrow_mut(|slot| {
                if !slot.is_null() {
                    unsafe { DestroyIcon(*slot) };
                    *slot = std::ptr::null_mut();
                }
            });
            unsafe { PostQuitMessage(0) };
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn run_gui(opts: Options) -> ExitCode {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    if opts.uninstall {
        let title = wide("Uninstall Crust");
        let text = wide(
            "Do you want to uninstall Crust from this computer?\n\nYour bookmarks and profile data will be kept.",
        );
        let choice = unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                text.as_ptr(),
                title.as_ptr(),
                MB_YESNO | MB_ICONQUESTION,
            )
        };
        if choice != IDYES {
            return ExitCode::SUCCESS;
        }
    }

    let heading = if opts.uninstall {
        "Uninstalling Crust"
    } else {
        "Installing Crust"
    };
    if let Ok(mut guard) = STATE.lock() {
        *guard = Some(SharedState {
            heading: heading.to_owned(),
            status: "Starting...".to_owned(),
            percent: 2,
            result: None,
        });
    }

    let hwnd = unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        let class_name = wide(WINDOW_CLASS);
        let win_icon = LoadIconW(instance, std::ptr::without_provenance::<u16>(1));
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            hInstance: instance,
            hIcon: win_icon,
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            lpszClassName: class_name.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassW(&wc);

        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU;
        let screen_w = GetSystemMetrics(SM_CXSCREEN);
        let screen_h = GetSystemMetrics(SM_CYSCREEN);
        let width = 460;
        let height = 210;
        let x = ((screen_w - width) / 2).max(40);
        let y = ((screen_h - height) / 2).max(40);
        let title = wide(if opts.uninstall {
            "Crust Uninstaller"
        } else if opts.update || opts.check_update {
            "Crust Updater"
        } else {
            "Crust Installer"
        });
        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            title.as_ptr(),
            style,
            x,
            y,
            width,
            height,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            return ExitCode::FAILURE;
        }
        // Resize cleanly for window DPI.
        let scaled_w = scale(hwnd, width);
        let scaled_h = scale(hwnd, height);
        let sx = ((screen_w - scaled_w) / 2).max(40);
        let sy = ((screen_h - scaled_h) / 2).max(40);
        SetWindowPos(hwnd, std::ptr::null_mut(), sx, sy, scaled_w, scaled_h, 0);
        apply_dark_titlebar(hwnd, prefers_dark_mode());
        ShowWindow(hwnd, SW_SHOWNORMAL);
        hwnd
    };

    let hwnd_raw = hwnd as isize;
    let worker_opts = opts.clone();
    thread::spawn(move || {
        let outcome = if worker_opts.uninstall {
            perform_uninstall(&worker_opts, hwnd_raw)
        } else if worker_opts.update || worker_opts.check_update {
            perform_update(&worker_opts, hwnd_raw)
        } else {
            perform_install(&worker_opts, hwnd_raw)
        };
        finish_state(hwnd_raw, outcome);
    });

    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    let ok = STATE
        .lock()
        .ok()
        .and_then(|g| {
            g.as_ref()
                .and_then(|s| s.result.as_ref().map(Result::is_ok))
        })
        .unwrap_or(false);
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn main() -> ExitCode {
    windows_shell::harden_dll_search_order();
    let opts = match Options::parse() {
        Ok(opts) => opts,
        Err(err) => {
            let title = wide("Crust Installer");
            let text = wide(&err);
            unsafe {
                MessageBoxW(
                    std::ptr::null_mut(),
                    text.as_ptr(),
                    title.as_ptr(),
                    MB_OK | MB_ICONERROR,
                )
            };
            return ExitCode::FAILURE;
        }
    };

    if opts.silent {
        let res = if opts.uninstall {
            perform_uninstall(&opts, 0)
        } else if opts.update || opts.check_update {
            perform_update(&opts, 0)
        } else {
            perform_install(&opts, 0)
        };
        return match res {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::FAILURE,
        };
    }

    run_gui(opts)
}
