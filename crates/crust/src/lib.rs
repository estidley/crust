//! Crust, the browser. Built as a library that the sandboxed launcher loads.
#![cfg(windows)]

mod app;
mod cdm;
mod defaults;
mod filter;
mod memory;
mod os;
mod pages;
mod profile;
mod relaunch;
mod renderer;
mod shields_ext;
mod ui;
mod urls;

use cef::{args::Args, *};
use std::ffi::c_void;

/// The icon the packaging step adds to crust.exe.
const ICON_ID: i32 = 1;

const LOAD_LIBRARY_SEARCH_DEFAULT_DIRS: u32 = 0x0000_1000;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn SetDllDirectoryW(path_name: *const u16) -> i32;
    fn SetDefaultDllDirectories(directory_flags: u32) -> i32;
}

/// Removes the current working directory from the Windows DLL search order so
/// launching Crust from Downloads or opening a local file cannot hijack DLLs.
fn harden_dll_search_order() {
    let empty = [0u16];
    unsafe {
        let _ = SetDllDirectoryW(empty.as_ptr());
        let _ = SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_DEFAULT_DIRS);
    }
}

/// Called by the launcher in the browser process and in every child process.
///
/// # Safety
/// Only the CEF launcher may call this, with the sandbox it created.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn RunWinMain(
    instance: sys::HINSTANCE,
    _command_line: *const u16,
    _show: i32,
    sandbox: *mut u8,
    _version: *mut c_void,
) -> i32 {
    harden_dll_search_order();
    let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);
    let args = Args::from(MainArgs { instance });
    let mut app = app::CrustApp::new();

    // Child processes do their work here and return their exit code.
    let code = execute_process(Some(args.as_main_args()), Some(&mut app), sandbox);
    if code >= 0 {
        return code;
    }

    if let Some(code) = os::handle_cli() {
        return code;
    }
    os::ensure_registered_for_normal_launch();

    let Some(profile) = profile::folder() else {
        return 1;
    };
    profile::prepare(&profile);
    // Warm up Shields filter lists off the UI thread in parallel with CEF init.
    let _ = std::thread::Builder::new()
        .name("crust-shields-init".into())
        .spawn(filter::prepare);
    let profile = CefString::from(profile.to_string_lossy().as_ref());
    let settings = Settings {
        root_cache_path: profile.clone(),
        cache_path: profile,
        chrome_app_icon_id: ICON_ID,
        ..Default::default()
    };
    let started = initialize(
        Some(args.as_main_args()),
        Some(&settings),
        Some(&mut app),
        sandbox,
    );
    if started != 1 {
        // Usually means Crust is already open, and that window took over.
        return get_exit_code();
    }
    memory::start_monitor();
    run_message_loop();
    memory::stop_monitor();
    let restart = relaunch::requested();
    app::release();
    shutdown();
    if restart {
        relaunch::spawn();
    }
    0
}
