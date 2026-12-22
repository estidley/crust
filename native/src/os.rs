//! Windows per-user default browser registration and sign-in startup support.
//!
//! Uses only `HKEY_CURRENT_USER`, so neither setting requires administrator
//! privileges.

use std::env;
use std::ffi::{OsStr, c_void};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr;

const PROG_ID: &str = "CrustHTML";
const APP_NAME: &str = "Crust";
const APP_DESC: &str = "A fast, light web browser for Windows";
const START_MENU_KEY: &str = r"Software\Clients\StartMenuInternet\Crust";
const CAPABILITIES_KEY: &str = r"Software\Clients\StartMenuInternet\Crust\Capabilities";
const REGISTERED_APPS_KEY: &str = r"Software\RegisteredApplications";
const CLASSES_PROG_ID_KEY: &str = r"Software\Classes\CrustHTML";
const HTTPS_USER_CHOICE_KEY: &str =
    r"Software\Microsoft\Windows\Shell\Associations\UrlAssociations\https\UserChoice";

const URL_ASSOCIATIONS: &[&str] = &["http", "https"];
const FILE_ASSOCIATIONS: &[&str] = &[".htm", ".html", ".shtml", ".xht", ".xhtml", ".svg", ".webp"];

type Hkey = *mut c_void;
type Lstatus = i32;

const HKEY_CURRENT_USER: Hkey = 0x8000_0001usize as Hkey;
const KEY_READ: u32 = 0x0002_0019;
const KEY_WRITE: u32 = 0x0002_0006;
const REG_SZ: u32 = 1;
const ERROR_SUCCESS: Lstatus = 0;
const SHCNE_ASSOCCHANGED: i32 = 0x0800_0000;
const SHCNF_IDLIST: u32 = 0x0000;

#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegCreateKeyExW(
        hkey: Hkey,
        sub_key: *const u16,
        reserved: u32,
        class: *const u16,
        options: u32,
        sam_desired: u32,
        security_attributes: *const c_void,
        result: *mut Hkey,
        disposition: *mut u32,
    ) -> Lstatus;
    fn RegOpenKeyExW(
        hkey: Hkey,
        sub_key: *const u16,
        options: u32,
        sam_desired: u32,
        result: *mut Hkey,
    ) -> Lstatus;
    fn RegSetValueExW(
        hkey: Hkey,
        value_name: *const u16,
        reserved: u32,
        value_type: u32,
        data: *const u8,
        data_len: u32,
    ) -> Lstatus;
    fn RegQueryValueExW(
        hkey: Hkey,
        value_name: *const u16,
        reserved: *mut u32,
        value_type: *mut u32,
        data: *mut u8,
        data_len: *mut u32,
    ) -> Lstatus;
    fn RegCloseKey(hkey: Hkey) -> Lstatus;
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn SHChangeNotify(event_id: i32, flags: u32, item1: *const c_void, item2: *const c_void);
}

/// Tells Windows about the installed Crust, so that people can make it their browser. Copies that
/// run from elsewhere, to try them, leave Windows alone.
pub fn register_if_installed() {
    let own_profile = env::args().any(|arg| arg.starts_with("--user-data-dir"));
    let (Ok(exe), Some(local)) = (env::current_exe(), env::var_os("LOCALAPPDATA")) else {
        return;
    };
    if own_profile || !exe.starts_with(Path::new(&local).join("Programs")) {
        return;
    }
    let launch_cmd = format!("\"{}\"", exe.to_string_lossy());
    let known = query_sz(&format!(r"{START_MENU_KEY}\shell\open\command"), "");
    let listed = query_sz(REGISTERED_APPS_KEY, APP_NAME);
    let is = |found: Option<String>, wanted: &str| {
        found.is_some_and(|found| found.eq_ignore_ascii_case(wanted))
    };
    if !is(known, &launch_cmd) || !is(listed, CAPABILITIES_KEY) {
        // Without it, Crust just can't be chosen in Windows' settings.
        let _ = register_default_browser(&exe);
    }
}

/// Registers Crust as a per-user Windows web browser for HTTP/HTTPS and web
/// document types so it appears in Windows Default Apps.
pub fn register_default_browser(exe: &Path) -> Result<(), Lstatus> {
    let exe_str = exe.to_string_lossy();
    let icon = format!("{exe_str},0");
    let open_cmd = format!("\"{exe_str}\" -- \"%1\"");
    let launch_cmd = format!("\"{exe_str}\"");

    // ProgID for web links and HTML files.
    set_sz(CLASSES_PROG_ID_KEY, None, "Crust HTML Document")?;
    set_sz(
        &format!(r"{CLASSES_PROG_ID_KEY}\Application"),
        Some("ApplicationName"),
        APP_NAME,
    )?;
    set_sz(
        &format!(r"{CLASSES_PROG_ID_KEY}\Application"),
        Some("ApplicationDescription"),
        APP_DESC,
    )?;
    set_sz(&format!(r"{CLASSES_PROG_ID_KEY}\DefaultIcon"), None, &icon)?;
    set_sz(
        &format!(r"{CLASSES_PROG_ID_KEY}\shell\open\command"),
        None,
        &open_cmd,
    )?;

    // StartMenuInternet browser registration + Capabilities.
    set_sz(START_MENU_KEY, None, APP_NAME)?;
    set_sz(&format!(r"{START_MENU_KEY}\DefaultIcon"), None, &icon)?;
    set_sz(
        &format!(r"{START_MENU_KEY}\shell\open\command"),
        None,
        &launch_cmd,
    )?;
    set_sz(CAPABILITIES_KEY, Some("ApplicationName"), APP_NAME)?;
    set_sz(CAPABILITIES_KEY, Some("ApplicationDescription"), APP_DESC)?;
    set_sz(CAPABILITIES_KEY, Some("ApplicationIcon"), &icon)?;

    let url_key = format!(r"{CAPABILITIES_KEY}\URLAssociations");
    for scheme in URL_ASSOCIATIONS {
        set_sz(&url_key, Some(scheme), PROG_ID)?;
    }
    let file_key = format!(r"{CAPABILITIES_KEY}\FileAssociations");
    for ext in FILE_ASSOCIATIONS {
        set_sz(&file_key, Some(ext), PROG_ID)?;
    }

    set_sz(REGISTERED_APPS_KEY, Some(APP_NAME), CAPABILITIES_KEY)?;
    notify_associations_changed();
    Ok(())
}

/// Reports whether Windows currently routes `https://` links to Crust.
pub fn is_default_browser() -> bool {
    query_sz(HTTPS_USER_CHOICE_KEY, "ProgId").is_some_and(|id| id.eq_ignore_ascii_case(PROG_ID))
}

fn wide(text: &str) -> Vec<u16> {
    OsStr::new(text).encode_wide().chain(Some(0)).collect()
}

fn set_sz(sub_key: &str, name: Option<&str>, value: &str) -> Result<(), Lstatus> {
    let sub_w = wide(sub_key);
    let mut key: Hkey = ptr::null_mut();
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            sub_w.as_ptr(),
            0,
            ptr::null(),
            0,
            KEY_WRITE,
            ptr::null(),
            &mut key,
            ptr::null_mut(),
        )
    };
    if status != ERROR_SUCCESS {
        return Err(status);
    }

    let name_w = name.map(wide);
    let name_ptr = name_w.as_ref().map_or(ptr::null(), |v| v.as_ptr());
    let val_w = wide(value);
    let byte_len = u32::try_from(val_w.len() * size_of::<u16>()).unwrap_or(u32::MAX);
    let set_status = unsafe {
        RegSetValueExW(
            key,
            name_ptr,
            0,
            REG_SZ,
            val_w.as_ptr().cast::<u8>(),
            byte_len,
        )
    };
    unsafe {
        RegCloseKey(key);
    }
    if set_status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(set_status)
    }
}

fn query_sz(sub_key: &str, name: &str) -> Option<String> {
    let sub_w = wide(sub_key);
    let mut key: Hkey = ptr::null_mut();
    let open = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, sub_w.as_ptr(), 0, KEY_READ, &mut key) };
    if open != ERROR_SUCCESS {
        return None;
    }

    let name_w = wide(name);
    let mut kind: u32 = 0;
    let mut bytes: u32 = 0;
    let probe = unsafe {
        RegQueryValueExW(
            key,
            name_w.as_ptr(),
            ptr::null_mut(),
            &mut kind,
            ptr::null_mut(),
            &mut bytes,
        )
    };
    if probe != ERROR_SUCCESS || kind != REG_SZ || bytes == 0 {
        unsafe {
            RegCloseKey(key);
        }
        return None;
    }

    let mut buf = vec![0u16; (bytes as usize).div_ceil(2)];
    let mut out_bytes = u32::try_from(buf.len() * size_of::<u16>()).unwrap_or(bytes);
    let read = unsafe {
        RegQueryValueExW(
            key,
            name_w.as_ptr(),
            ptr::null_mut(),
            &mut kind,
            buf.as_mut_ptr().cast::<u8>(),
            &mut out_bytes,
        )
    };
    unsafe {
        RegCloseKey(key);
    }
    if read != ERROR_SUCCESS {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..len]))
}

fn notify_associations_changed() {
    unsafe {
        SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, ptr::null(), ptr::null());
    }
}
