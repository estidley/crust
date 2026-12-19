//! Native Windows shell, shortcut, registry, ACL, and dark-mode integration for CrustSetup.

use std::ffi::{OsStr, OsString, c_void};
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr;
use windows_sys::Win32::Foundation::HWND;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const HKEY_CURRENT_USER: *mut c_void = 0x8000_0001usize as *mut c_void;
const KEY_READ: u32 = 0x0002_0019;
const KEY_WRITE: u32 = 0x0002_0006;
const REG_SZ: u32 = 1;
const REG_DWORD: u32 = 4;
const ERROR_SUCCESS: i32 = 0;
const ERROR_FILE_NOT_FOUND: i32 = 2;
const SHCNE_ASSOCCHANGED: i32 = 0x0800_0000;
const SHCNF_IDLIST: u32 = 0x0000;
const CLSCTX_INPROC_SERVER: u32 = 1;
const COINIT_APARTMENTTHREADED: u32 = 2;
const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;

const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Crust";
const PERSONALIZE_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";

#[repr(C)]
#[derive(Clone, Copy)]
struct Guid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

const FOLDERID_DESKTOP: Guid = Guid {
    data1: 0xB4BF_CC3A,
    data2: 0xDB2C,
    data3: 0x424C,
    data4: [0xB0, 0x29, 0x7F, 0xE9, 0x9A, 0x87, 0xC6, 0x41],
};
const FOLDERID_PROGRAMS: Guid = Guid {
    data1: 0xA77F_5D77,
    data2: 0x2E2B,
    data3: 0x44C3,
    data4: [0xA6, 0xA2, 0xAB, 0xA6, 0x01, 0x05, 0x4A, 0x51],
};
const CLSID_SHELL_LINK: Guid = Guid {
    data1: 0x0002_1401,
    data2: 0x0000,
    data3: 0x0000,
    data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
};
const IID_ISHELL_LINK_W: Guid = Guid {
    data1: 0x0002_14F9,
    data2: 0x0000,
    data3: 0x0000,
    data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
};
const IID_IPERSIST_FILE: Guid = Guid {
    data1: 0x0000_010B,
    data2: 0x0000,
    data3: 0x0000,
    data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
};

#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegCreateKeyExW(
        hkey: *mut c_void,
        sub_key: *const u16,
        reserved: u32,
        class: *const u16,
        options: u32,
        sam_desired: u32,
        security_attributes: *const c_void,
        result: *mut *mut c_void,
        disposition: *mut u32,
    ) -> i32;
    fn RegOpenKeyExW(
        hkey: *mut c_void,
        sub_key: *const u16,
        options: u32,
        sam_desired: u32,
        result: *mut *mut c_void,
    ) -> i32;
    fn RegSetValueExW(
        hkey: *mut c_void,
        value_name: *const u16,
        reserved: u32,
        value_type: u32,
        data: *const u8,
        data_len: u32,
    ) -> i32;
    fn RegQueryValueExW(
        hkey: *mut c_void,
        value_name: *const u16,
        reserved: *mut u32,
        value_type: *mut u32,
        data: *mut u8,
        data_len: *mut u32,
    ) -> i32;
    fn RegDeleteTreeW(hkey: *mut c_void, sub_key: *const u16) -> i32;
    fn RegCloseKey(hkey: *mut c_void) -> i32;
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn SHGetKnownFolderPath(
        rfid: *const Guid,
        flags: u32,
        token: *mut c_void,
        out_path: *mut *mut u16,
    ) -> i32;
    fn SHChangeNotify(event_id: i32, flags: u32, item1: *const c_void, item2: *const c_void);
}

#[link(name = "ole32")]
unsafe extern "system" {
    fn CoInitializeEx(reserved: *mut c_void, coinit: u32) -> i32;
    fn CoUninitialize();
    fn CoCreateInstance(
        rclsid: *const Guid,
        outer: *mut c_void,
        cls_context: u32,
        riid: *const Guid,
        ppv: *mut *mut c_void,
    ) -> i32;
    fn CoTaskMemFree(pv: *mut c_void);
}

#[link(name = "dwmapi")]
unsafe extern "system" {
    fn DwmSetWindowAttribute(
        hwnd: HWND,
        attribute: u32,
        pv_attribute: *const c_void,
        cb_attribute: u32,
    ) -> i32;
}

pub fn wide(text: &str) -> Vec<u16> {
    OsStr::new(text).encode_wide().chain(Some(0)).collect()
}

pub fn wide_path(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

fn known_folder(id: &Guid) -> Option<PathBuf> {
    unsafe {
        let mut raw: *mut u16 = ptr::null_mut();
        if SHGetKnownFolderPath(id, 0, ptr::null_mut(), &mut raw) != 0 || raw.is_null() {
            return None;
        }
        let mut len = 0usize;
        while *raw.add(len) != 0 {
            len += 1;
        }
        let os = OsString::from_wide(std::slice::from_raw_parts(raw, len));
        CoTaskMemFree(raw as *mut c_void);
        Some(PathBuf::from(os))
    }
}

pub fn desktop_dir() -> Option<PathBuf> {
    known_folder(&FOLDERID_DESKTOP)
}

pub fn start_menu_programs_dir() -> Option<PathBuf> {
    known_folder(&FOLDERID_PROGRAMS)
}

pub fn default_install_dir() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(PathBuf::from(base).join("Crust").join("Application"))
}

pub fn default_user_data_dir() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(PathBuf::from(base).join("Crust").join("User Data"))
}

/// Whether Windows Apps dark mode is enabled.
pub fn prefers_dark_mode() -> bool {
    let sub_w = wide(PERSONALIZE_KEY);
    let val_w = wide("AppsUseLightTheme");
    let mut key: *mut c_void = ptr::null_mut();
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, sub_w.as_ptr(), 0, KEY_READ, &mut key) != ERROR_SUCCESS
        {
            return false;
        }
        let mut value: u32 = 1;
        let mut value_type: u32 = 0;
        let mut size: u32 = std::mem::size_of::<u32>() as u32;
        let rc = RegQueryValueExW(
            key,
            val_w.as_ptr(),
            ptr::null_mut(),
            &mut value_type,
            (&mut value as *mut u32).cast::<u8>(),
            &mut size,
        );
        RegCloseKey(key);
        rc == ERROR_SUCCESS && value_type == REG_DWORD && value == 0
    }
}

pub fn apply_dark_titlebar(hwnd: HWND, dark: bool) {
    let flag: i32 = i32::from(dark);
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&flag as *const i32).cast(),
            std::mem::size_of::<i32>() as u32,
        );
    }
}

/// Minimal COM vtable wrappers for `IShellLinkW` and `IPersistFile` (`ShObjIdl_core.h`).
#[repr(C)]
struct ComObject {
    vtable: *const *const c_void,
}

unsafe fn vtable_fn(obj: *mut c_void, index: usize) -> *const c_void {
    unsafe { *(*(obj as *const ComObject)).vtable.add(index) }
}

/// Creates a native Windows `.lnk` shortcut with the target executable and icon.
pub fn create_shortcut(
    lnk_path: &Path,
    target_exe: &Path,
    working_dir: &Path,
    description: &str,
) -> io::Result<()> {
    if let Some(parent) = lnk_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    unsafe {
        let hr_init = CoInitializeEx(ptr::null_mut(), COINIT_APARTMENTTHREADED);
        let should_uninit = hr_init >= 0;

        let result = (|| -> io::Result<()> {
            let mut shell_link: *mut c_void = ptr::null_mut();
            let hr = CoCreateInstance(
                &CLSID_SHELL_LINK,
                ptr::null_mut(),
                CLSCTX_INPROC_SERVER,
                &IID_ISHELL_LINK_W,
                &mut shell_link,
            );
            if hr < 0 || shell_link.is_null() {
                return Err(io::Error::other(format!(
                    "CoCreateInstance(ShellLink) failed: 0x{hr:08x}"
                )));
            }

            let release_link = |p: *mut c_void| {
                let f: extern "system" fn(*mut c_void) -> u32 =
                    std::mem::transmute(vtable_fn(p, 2));
                f(p);
            };

            let set_path: extern "system" fn(*mut c_void, *const u16) -> i32 =
                std::mem::transmute(vtable_fn(shell_link, 20));
            let set_desc: extern "system" fn(*mut c_void, *const u16) -> i32 =
                std::mem::transmute(vtable_fn(shell_link, 7));
            let set_dir: extern "system" fn(*mut c_void, *const u16) -> i32 =
                std::mem::transmute(vtable_fn(shell_link, 9));
            let set_icon: extern "system" fn(*mut c_void, *const u16, i32) -> i32 =
                std::mem::transmute(vtable_fn(shell_link, 17));
            let query_iface: extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> i32 =
                std::mem::transmute(vtable_fn(shell_link, 0));

            let target_w = wide_path(target_exe);
            let dir_w = wide_path(working_dir);
            let desc_w = wide(description);

            let hr1 = set_path(shell_link, target_w.as_ptr());
            let hr2 = set_dir(shell_link, dir_w.as_ptr());
            let hr3 = set_desc(shell_link, desc_w.as_ptr());
            let hr4 = set_icon(shell_link, target_w.as_ptr(), 0);
            if hr1 < 0 || hr2 < 0 || hr3 < 0 || hr4 < 0 {
                release_link(shell_link);
                return Err(io::Error::other("IShellLinkW property setup failed"));
            }

            let mut persist: *mut c_void = ptr::null_mut();
            let hr_qi = query_iface(shell_link, &IID_IPERSIST_FILE, &mut persist);
            if hr_qi < 0 || persist.is_null() {
                release_link(shell_link);
                return Err(io::Error::other(format!(
                    "QueryInterface(IPersistFile) failed: 0x{hr_qi:08x}"
                )));
            }

            let save: extern "system" fn(*mut c_void, *const u16, i32) -> i32 =
                std::mem::transmute(vtable_fn(persist, 6));
            let lnk_w = wide_path(lnk_path);
            let hr_save = save(persist, lnk_w.as_ptr(), 1);
            release_link(persist);
            release_link(shell_link);

            if hr_save < 0 {
                return Err(io::Error::other(format!(
                    "IPersistFile::Save failed: 0x{hr_save:08x}"
                )));
            }
            Ok(())
        })();

        if should_uninit {
            CoUninitialize();
        }
        result
    }
}

fn set_sz(sub_key: &str, name: &str, value: &str) -> io::Result<()> {
    let sub_w = wide(sub_key);
    let name_w = wide(name);
    let val_w = wide(value);
    let mut key: *mut c_void = ptr::null_mut();
    unsafe {
        let rc = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            sub_w.as_ptr(),
            0,
            ptr::null(),
            0,
            KEY_WRITE,
            ptr::null(),
            &mut key,
            ptr::null_mut(),
        );
        if rc != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(rc));
        }
        let bytes = std::slice::from_raw_parts(val_w.as_ptr().cast::<u8>(), val_w.len() * 2);
        let rc = RegSetValueExW(
            key,
            name_w.as_ptr(),
            0,
            REG_SZ,
            bytes.as_ptr(),
            bytes.len() as u32,
        );
        RegCloseKey(key);
        if rc != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(rc));
        }
    }
    Ok(())
}

fn set_dword(sub_key: &str, name: &str, value: u32) -> io::Result<()> {
    let sub_w = wide(sub_key);
    let name_w = wide(name);
    let mut key: *mut c_void = ptr::null_mut();
    unsafe {
        let rc = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            sub_w.as_ptr(),
            0,
            ptr::null(),
            0,
            KEY_WRITE,
            ptr::null(),
            &mut key,
            ptr::null_mut(),
        );
        if rc != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(rc));
        }
        let bytes = value.to_le_bytes();
        let rc = RegSetValueExW(
            key,
            name_w.as_ptr(),
            0,
            REG_DWORD,
            bytes.as_ptr(),
            bytes.len() as u32,
        );
        RegCloseKey(key);
        if rc != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(rc));
        }
    }
    Ok(())
}

/// Registers Crust in Windows Settings -> Installed Apps / Add or Remove Programs.
pub fn register_uninstall_entry(
    install_dir: &Path,
    crust_exe: &Path,
    setup_exe: &Path,
    installed_bytes: u64,
) -> io::Result<()> {
    let exe_str = crust_exe.to_string_lossy();
    let setup_str = setup_exe.to_string_lossy();
    let dir_str = install_dir.to_string_lossy();
    let version = env!("CARGO_PKG_VERSION");

    set_sz(UNINSTALL_KEY, "DisplayName", "Crust")?;
    set_sz(UNINSTALL_KEY, "DisplayIcon", &format!("{exe_str},0"))?;
    set_sz(UNINSTALL_KEY, "DisplayVersion", version)?;
    set_sz(UNINSTALL_KEY, "Publisher", "Crust")?;
    set_sz(UNINSTALL_KEY, "InstallLocation", &dir_str)?;
    set_sz(
        UNINSTALL_KEY,
        "UninstallString",
        &format!("\"{setup_str}\" --uninstall"),
    )?;
    set_sz(
        UNINSTALL_KEY,
        "QuietUninstallString",
        &format!("\"{setup_str}\" --uninstall --silent"),
    )?;
    let kb = (installed_bytes / 1024).max(1).min(u32::MAX as u64) as u32;
    set_dword(UNINSTALL_KEY, "EstimatedSize", kb)?;
    set_dword(UNINSTALL_KEY, "NoModify", 1)?;
    set_dword(UNINSTALL_KEY, "NoRepair", 1)?;
    Ok(())
}

pub fn unregister_uninstall_entry() -> io::Result<()> {
    let sub_w = wide(UNINSTALL_KEY);
    let rc = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, sub_w.as_ptr()) };
    if rc == ERROR_SUCCESS || rc == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(rc))
    }
}

/// Grants Windows AppContainer / LPAC read+execute rights so hardware-secure DRM
/// (`MediaFoundationService` / PlayReady SL3000) works from per-user install folders.
pub fn grant_appcontainer_read(folder: &Path) {
    let _ = Command::new("icacls")
        .arg(folder)
        .args([
            "/grant",
            "*S-1-15-2-1:(OI)(CI)(RX)",
            "/grant",
            "*S-1-15-2-2:(OI)(CI)(RX)",
            "/T",
            "/Q",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .status();
}

/// Stops any running `crust.exe` inside `install_dir` so files can be updated or removed cleanly.
pub fn stop_running_crust(crust_exe: &Path) {
    let path_str = crust_exe.to_string_lossy().replace('\'', "''");
    let script = format!(
        "Get-CimInstance Win32_Process -Filter \"Name='crust.exe'\" | Where-Object {{ $_.ExecutablePath -eq '{path_str}' }} | ForEach-Object {{ Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }}"
    );
    let _ = Command::new("powershell")
        .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &script])
        .creation_flags(CREATE_NO_WINDOW)
        .status();
}

pub fn notify_shell() {
    unsafe {
        SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, ptr::null(), ptr::null());
    }
}

/// Schedules deletion of `install_dir` (and `setup.exe` itself) after this process exits.
pub fn schedule_self_delete(install_dir: &Path) {
    let dir_str = install_dir.to_string_lossy();
    let _ = Command::new("cmd")
        .current_dir(std::env::temp_dir())
        .raw_arg(format!(
            "/C ping 127.0.0.1 -n 3 >nul & rmdir /s /q \"{dir_str}\""
        ))
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_valid_windows_shortcut_with_com() {
        let dir = std::env::temp_dir().join(format!("crust-inst-lnk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let fake_exe = dir.join("crust.exe");
        std::fs::write(&fake_exe, b"MZ").unwrap();
        let lnk = dir.join("Crust.lnk");

        create_shortcut(&lnk, &fake_exe, &dir, "Access the Internet").unwrap();
        let bytes = std::fs::read(&lnk).unwrap();
        // Shell Link Binary File Format HeaderSize is always 0x0000004C.
        assert!(bytes.len() > 76);
        assert_eq!(&bytes[0..4], &[0x4C, 0x00, 0x00, 0x00]);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
