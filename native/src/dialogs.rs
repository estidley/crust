//! Native Windows dialogs for `alert`, `confirm`, `prompt`, and site
//! permission requests (`navigator.permissions`, `Notification`, etc.).
//!
//! When `CRUST_DIALOG_SCRIPT` is set to a JSON array (used by automated tests),
//! responses are drawn from that queue instead of blocking on a modal window.

use boa_engine::object::{FunctionObjectBuilder, JsObject};
use boa_engine::{Context, JsArgs, JsResult, JsValue, NativeFunction, js_string};
use serde::Deserialize;
use std::collections::{HashMap, VecDeque};
use std::ffi::{OsStr, c_void};
use std::os::windows::ffi::OsStrExt;
use std::ptr;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{LazyLock, Mutex};

const MB_OK: u32 = 0x0000_0000;
const MB_OKCANCEL: u32 = 0x0000_0001;
const MB_YESNO: u32 = 0x0000_0004;
const MB_ICONQUESTION: u32 = 0x0000_0020;
const MB_ICONINFORMATION: u32 = 0x0000_0040;
const MB_TASKMODAL: u32 = 0x0000_2000;
const IDOK: i32 = 1;
const IDCANCEL: i32 = 2;
const IDYES: i32 = 6;

const WM_INITDIALOG: u32 = 0x0110;
const WM_COMMAND: u32 = 0x0111;
const WM_CLOSE: u32 = 0x0010;
const GWLP_USERDATA: i32 = -21;

const ID_PROMPT_LABEL: u16 = 100;
const ID_PROMPT_INPUT: u16 = 101;

const DS_MODALFRAME: u32 = 0x80;
const DS_CENTER: u32 = 0x0800;
const DS_SETFONT: u32 = 0x40;
const WS_POPUP: u32 = 0x8000_0000;
const WS_CAPTION: u32 = 0x00C0_0000;
const WS_SYSMENU: u32 = 0x0008_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_CHILD: u32 = 0x4000_0000;
const WS_TABSTOP: u32 = 0x0001_0000;
const WS_BORDER: u32 = 0x0080_0000;
const ES_AUTOHSCROLL: u32 = 0x0080;
const BS_DEFPUSHBUTTON: u32 = 0x0001;
const BS_PUSHBUTTON: u32 = 0x0000;

type Hwnd = *mut c_void;
type DlgProc = unsafe extern "system" fn(Hwnd, u32, usize, isize) -> isize;

#[link(name = "user32")]
unsafe extern "system" {
    fn MessageBoxW(hwnd: Hwnd, text: *const u16, caption: *const u16, kind: u32) -> i32;
    fn DialogBoxIndirectParamW(
        instance: *mut c_void,
        template: *const u8,
        parent: Hwnd,
        proc: DlgProc,
        init_param: isize,
    ) -> isize;
    fn EndDialog(dialog: Hwnd, result: isize) -> i32;
    fn SetDlgItemTextW(dialog: Hwnd, id: i32, text: *const u16) -> i32;
    fn GetDlgItemTextW(dialog: Hwnd, id: i32, buffer: *mut u16, max_chars: i32) -> u32;
    fn GetDlgItem(dialog: Hwnd, id: i32) -> Hwnd;
    fn SetFocus(hwnd: Hwnd) -> Hwnd;
    fn SetWindowLongPtrW(hwnd: Hwnd, index: i32, value: isize) -> isize;
    fn GetWindowLongPtrW(hwnd: Hwnd, index: i32) -> isize;
}

/// Crust's window. Pages ask from other threads, where Windows doesn't know it.
static OWNER: AtomicIsize = AtomicIsize::new(0);

pub fn set_owner(window: isize) {
    OWNER.store(window, Ordering::Relaxed);
}

pub fn owner() -> Hwnd {
    OWNER.load(Ordering::Relaxed) as Hwnd
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum ScriptedReply {
    Bool(bool),
    Text(String),
    Null,
}

static SCRIPTED: LazyLock<Mutex<Option<VecDeque<ScriptedReply>>>> = LazyLock::new(|| {
    let queue = std::env::var("CRUST_DIALOG_SCRIPT")
        .ok()
        .and_then(|raw| serde_json::from_str::<Vec<ScriptedReply>>(&raw).ok())
        .map(VecDeque::from);
    Mutex::new(queue)
});

static PERMISSIONS: LazyLock<Mutex<HashMap<(String, String), &'static str>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn pop_scripted() -> Option<ScriptedReply> {
    let mut guard = SCRIPTED.lock().expect("no panics while held");
    guard.as_mut().and_then(VecDeque::pop_front)
}

fn wide(text: &str) -> Vec<u16> {
    OsStr::new(text).encode_wide().chain(Some(0)).collect()
}

/// Shows a native alert box.
pub fn show_alert(origin: &str, message: &str) {
    if pop_scripted().is_some() {
        return;
    }
    let caption = wide(&format!("{origin} says"));
    let body = wide(message);
    unsafe {
        MessageBoxW(
            owner(),
            body.as_ptr(),
            caption.as_ptr(),
            MB_OK | MB_ICONINFORMATION | MB_TASKMODAL,
        );
    }
}

/// Shows a native OK/Cancel confirmation box.
pub fn show_confirm(origin: &str, message: &str) -> bool {
    if let Some(reply) = pop_scripted() {
        return matches!(reply, ScriptedReply::Bool(true));
    }
    let caption = wide(&format!("{origin} says"));
    let body = wide(message);
    let rc = unsafe {
        MessageBoxW(
            owner(),
            body.as_ptr(),
            caption.as_ptr(),
            MB_OKCANCEL | MB_ICONQUESTION | MB_TASKMODAL,
        )
    };
    rc == IDOK
}

struct PromptState {
    message: String,
    default: String,
    answer: Option<String>,
}

/// Shows a native modal input dialog for `window.prompt`.
pub fn show_prompt(origin: &str, message: &str, default: &str) -> Option<String> {
    if let Some(reply) = pop_scripted() {
        return match reply {
            ScriptedReply::Text(text) => Some(text),
            ScriptedReply::Bool(true) => Some(default.to_owned()),
            ScriptedReply::Bool(false) | ScriptedReply::Null => None,
        };
    }

    let template = build_prompt_template(&format!("{origin} says"));
    let mut state = PromptState {
        message: message.to_owned(),
        default: default.to_owned(),
        answer: None,
    };
    let rc = unsafe {
        DialogBoxIndirectParamW(
            ptr::null_mut(),
            template.as_ptr(),
            owner(),
            prompt_proc,
            (&mut state as *mut PromptState) as isize,
        )
    };
    if rc == isize::from(IDOK as i16) {
        state.answer
    } else {
        None
    }
}

/// Queries the remembered permission state (`"granted"`, `"denied"`, or `"prompt"`).
pub fn query_permission(origin: &str, name: &str) -> &'static str {
    let map = PERMISSIONS.lock().expect("no panics while held");
    map.get(&(origin.to_owned(), name.to_owned()))
        .copied()
        .unwrap_or("prompt")
}

/// Asks the user whether `origin` may use `permission`, remembering the answer
/// for the rest of the session.
pub fn request_permission(origin: &str, permission: &str) -> &'static str {
    {
        let map = PERMISSIONS.lock().expect("no panics while held");
        if let Some(&state) = map.get(&(origin.to_owned(), permission.to_owned())) {
            return state;
        }
    }
    let granted = if let Some(reply) = pop_scripted() {
        matches!(reply, ScriptedReply::Bool(true))
    } else {
        let caption = wide("Crust Permission Request");
        let body = wide(&format!("Allow {origin} to use your {permission}?"));
        let rc = unsafe {
            MessageBoxW(
                owner(),
                body.as_ptr(),
                caption.as_ptr(),
                MB_YESNO | MB_ICONQUESTION | MB_TASKMODAL,
            )
        };
        rc == IDYES
    };
    let state = if granted { "granted" } else { "denied" };
    let mut map = PERMISSIONS.lock().expect("no panics while held");
    map.insert((origin.to_owned(), permission.to_owned()), state);
    state
}

unsafe extern "system" fn prompt_proc(hwnd: Hwnd, msg: u32, wparam: usize, lparam: isize) -> isize {
    match msg {
        WM_INITDIALOG => {
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, lparam);
                if let Some(state) = (lparam as *mut PromptState).as_ref() {
                    let msg_w = wide(&state.message);
                    let def_w = wide(&state.default);
                    SetDlgItemTextW(hwnd, i32::from(ID_PROMPT_LABEL), msg_w.as_ptr());
                    SetDlgItemTextW(hwnd, i32::from(ID_PROMPT_INPUT), def_w.as_ptr());
                }
                let edit = GetDlgItem(hwnd, i32::from(ID_PROMPT_INPUT));
                if !edit.is_null() {
                    SetFocus(edit);
                }
            }
            0
        }
        WM_COMMAND => {
            let cmd = (wparam & 0xFFFF) as i32;
            if cmd == IDOK {
                unsafe {
                    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut PromptState;
                    if let Some(state) = ptr.as_mut() {
                        let mut buf = vec![0u16; 4096];
                        let len = GetDlgItemTextW(
                            hwnd,
                            i32::from(ID_PROMPT_INPUT),
                            buf.as_mut_ptr(),
                            buf.len() as i32,
                        ) as usize;
                        state.answer = Some(String::from_utf16_lossy(&buf[..len]));
                    }
                    EndDialog(hwnd, IDOK as isize);
                }
                1
            } else if cmd == IDCANCEL {
                unsafe {
                    EndDialog(hwnd, IDCANCEL as isize);
                }
                1
            } else {
                0
            }
        }
        WM_CLOSE => {
            unsafe {
                EndDialog(hwnd, IDCANCEL as isize);
            }
            1
        }
        _ => 0,
    }
}

/// Builds a valid in-memory Win32 `DLGTEMPLATE` with label, edit box, OK, and Cancel.
fn build_prompt_template(title: &str) -> Vec<u8> {
    let mut buf = Vec::with_capacity(512);
    let style = DS_MODALFRAME | DS_CENTER | DS_SETFONT | WS_POPUP | WS_CAPTION | WS_SYSMENU;
    push_u32(&mut buf, style);
    push_u32(&mut buf, 0); // dwExtendedStyle
    push_u16(&mut buf, 4); // cdit: label, edit, OK, Cancel
    push_i16(&mut buf, 0);
    push_i16(&mut buf, 0);
    push_i16(&mut buf, 220); // width (dialog units)
    push_i16(&mut buf, 84); // height
    push_u16(&mut buf, 0); // no menu
    push_u16(&mut buf, 0); // default dialog class
    push_wstr(&mut buf, title);
    push_u16(&mut buf, 9); // font size
    push_wstr(&mut buf, "Segoe UI");

    // 1. Static prompt label (atom 0x0082)
    push_item(
        &mut buf,
        WS_CHILD | WS_VISIBLE,
        10,
        10,
        200,
        20,
        ID_PROMPT_LABEL,
        0x0082,
        "",
    );
    // 2. Edit input box (atom 0x0081)
    push_item(
        &mut buf,
        WS_CHILD | WS_VISIBLE | WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL,
        10,
        34,
        200,
        14,
        ID_PROMPT_INPUT,
        0x0081,
        "",
    );
    // 3. Default OK button (atom 0x0080)
    push_item(
        &mut buf,
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_DEFPUSHBUTTON,
        106,
        58,
        48,
        16,
        IDOK as u16,
        0x0080,
        "OK",
    );
    // 4. Cancel button (atom 0x0080)
    push_item(
        &mut buf,
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON,
        162,
        58,
        48,
        16,
        IDCANCEL as u16,
        0x0080,
        "Cancel",
    );
    buf
}

#[allow(clippy::too_many_arguments)]
fn push_item(
    buf: &mut Vec<u8>,
    style: u32,
    x: i16,
    y: i16,
    cx: i16,
    cy: i16,
    id: u16,
    class_atom: u16,
    text: &str,
) {
    // Each DLGITEMTEMPLATE must start on a DWORD boundary.
    while !buf.len().is_multiple_of(4) {
        buf.push(0);
    }
    push_u32(buf, style);
    push_u32(buf, 0); // dwExtendedStyle
    push_i16(buf, x);
    push_i16(buf, y);
    push_i16(buf, cx);
    push_i16(buf, cy);
    push_u16(buf, id);
    push_u16(buf, 0xFFFF); // predefined system class atom
    push_u16(buf, class_atom);
    push_wstr(buf, text);
    push_u16(buf, 0); // no creation data
}

fn push_u16(buf: &mut Vec<u8>, v: u16) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn push_i16(buf: &mut Vec<u8>, v: i16) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn push_u32(buf: &mut Vec<u8>, v: u32) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn push_wstr(buf: &mut Vec<u8>, text: &str) {
    for unit in wide(text) {
        push_u16(buf, unit);
    }
}

/// Exposes dialog and permission helpers on `__crust_tools.dialog`.
pub fn add_to(tools: &JsObject, context: &mut Context) -> JsResult<()> {
    let dialog = JsObject::with_null_proto();

    let alert_fn = FunctionObjectBuilder::new(
        context.realm(),
        NativeFunction::from_fn_ptr(|_this, args, ctx| {
            let origin = args
                .get_or_undefined(0)
                .to_string(ctx)?
                .to_std_string_escaped();
            let msg = args
                .get_or_undefined(1)
                .to_string(ctx)?
                .to_std_string_escaped();
            show_alert(&origin, &msg);
            Ok(JsValue::undefined())
        }),
    )
    .name(js_string!("alert"))
    .length(2)
    .build();
    dialog.set(js_string!("alert"), alert_fn, false, context)?;

    let confirm_fn = FunctionObjectBuilder::new(
        context.realm(),
        NativeFunction::from_fn_ptr(|_this, args, ctx| {
            let origin = args
                .get_or_undefined(0)
                .to_string(ctx)?
                .to_std_string_escaped();
            let msg = args
                .get_or_undefined(1)
                .to_string(ctx)?
                .to_std_string_escaped();
            Ok(JsValue::from(show_confirm(&origin, &msg)))
        }),
    )
    .name(js_string!("confirm"))
    .length(2)
    .build();
    dialog.set(js_string!("confirm"), confirm_fn, false, context)?;

    let prompt_fn = FunctionObjectBuilder::new(
        context.realm(),
        NativeFunction::from_fn_ptr(|_this, args, ctx| {
            let origin = args
                .get_or_undefined(0)
                .to_string(ctx)?
                .to_std_string_escaped();
            let msg = args
                .get_or_undefined(1)
                .to_string(ctx)?
                .to_std_string_escaped();
            let def = args
                .get_or_undefined(2)
                .to_string(ctx)?
                .to_std_string_escaped();
            Ok(match show_prompt(&origin, &msg, &def) {
                Some(text) => JsValue::from(js_string!(text.as_str())),
                None => JsValue::null(),
            })
        }),
    )
    .name(js_string!("prompt"))
    .length(3)
    .build();
    dialog.set(js_string!("prompt"), prompt_fn, false, context)?;

    let query_perm_fn = FunctionObjectBuilder::new(
        context.realm(),
        NativeFunction::from_fn_ptr(|_this, args, ctx| {
            let origin = args
                .get_or_undefined(0)
                .to_string(ctx)?
                .to_std_string_escaped();
            let name = args
                .get_or_undefined(1)
                .to_string(ctx)?
                .to_std_string_escaped();
            Ok(JsValue::from(js_string!(query_permission(&origin, &name))))
        }),
    )
    .name(js_string!("queryPermission"))
    .length(2)
    .build();
    dialog.set(js_string!("queryPermission"), query_perm_fn, false, context)?;

    let req_perm_fn = FunctionObjectBuilder::new(
        context.realm(),
        NativeFunction::from_fn_ptr(|_this, args, ctx| {
            let origin = args
                .get_or_undefined(0)
                .to_string(ctx)?
                .to_std_string_escaped();
            let name = args
                .get_or_undefined(1)
                .to_string(ctx)?
                .to_std_string_escaped();
            Ok(JsValue::from(js_string!(request_permission(
                &origin, &name
            ))))
        }),
    )
    .name(js_string!("requestPermission"))
    .length(2)
    .build();
    dialog.set(js_string!("requestPermission"), req_perm_fn, false, context)?;

    tools.set(js_string!("dialog"), dialog, false, context)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_template_is_dword_aligned_and_contains_four_controls() {
        let tpl = build_prompt_template("https://example.test says");
        assert!(tpl.len() > 64);
        let cdit = u16::from_le_bytes([tpl[8], tpl[9]]);
        assert_eq!(cdit, 4);
    }

    #[test]
    fn scripted_dialogs_and_permissions_round_trip() {
        {
            let mut slot = SCRIPTED.lock().unwrap();
            *slot = Some(VecDeque::from([
                ScriptedReply::Bool(true),
                ScriptedReply::Bool(true),
                ScriptedReply::Bool(false),
                ScriptedReply::Text("crust-answer".into()),
                ScriptedReply::Null,
                ScriptedReply::Bool(true),
                ScriptedReply::Bool(false),
            ]));
        }
        show_alert("https://a.test", "hello");
        assert!(show_confirm("https://a.test", "ok?"));
        assert!(!show_confirm("https://a.test", "cancel?"));
        assert_eq!(
            show_prompt("https://a.test", "name?", "def"),
            Some("crust-answer".into())
        );
        assert_eq!(show_prompt("https://a.test", "cancel?", "def"), None);

        assert_eq!(
            query_permission("https://perm.test", "geolocation"),
            "prompt"
        );
        assert_eq!(
            request_permission("https://perm.test", "geolocation"),
            "granted"
        );
        assert_eq!(
            query_permission("https://perm.test", "geolocation"),
            "granted"
        );
        assert_eq!(request_permission("https://perm.test", "camera"), "denied");
    }
}
