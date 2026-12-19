//! Built-in pinned Chrome MV3 extension that renders the Crust Shields toast
//! button natively inside Chromium's toolbar (directly to the right of the URL
//! box, with no floating overlay window or background box) and opens Chrome's
//! native toolbar bubble when clicked or via `Alt+Shift+S`.
//!
//! Communicates with Crust's in-process Shields engine over an ephemeral
//! loopback-only (`127.0.0.1:0`) HTTP bridge authenticated by a per-launch
//! random 128-bit token stored in the non-web-accessible `config.json`.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::Duration;

/// Deterministic 32-char Chrome extension ID derived from `EXT_PUBLIC_KEY`.
pub const EXT_ID: &str = "kmcenknephakmmelhejgkeahggkfmifg";

/// Public RSA-2048 SPKI key so Chrome assigns `EXT_ID` regardless of install path.
const EXT_PUBLIC_KEY: &str = "MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAsf7WYIP6i6PSJLDKP3+q8gBcwxrzUmAm3E2mJcyTDqc5tvFEeRL3Jxqyxy9NMQdxtmeL36NszN4a99kNwkXjuZfJ9FQtsgmd9jBpAIrzm5qv5dWg9hHSJpoGTMH6iSemKLgSQQvc4/QNyX+O99DQ9GRTJ8CuTCj1W64RvYgjdl492VoMIkeFYgr/nKgPwWnQViCxRYkKogHfLvO1Xozcg6avMqBz1YegFcF88x9kJO2NSUccQQbM9XIY0YM1XFoCqoG3kX35wGSrCMRrFMxkCc7cGGc/j+gjS1YWq6ykDL+TdcOALxQROmzslbf1VwiBnN64DOXNONaLqGj/3zfkAQIDAQAB";

/// Bump whenever embedded extension files change so existing profiles refresh.
const EXT_REV: &str = "5";

const MAX_HEADER_BYTES: usize = 8 * 1024;
const MAX_HEADER_LINES: usize = 64;
const MAX_CONCURRENT_BRIDGE_CLIENTS: usize = 16;

const ICON_16: &[u8] = include_bytes!("../../../assets/brand/crust/16.png");
const ICON_24: &[u8] = include_bytes!("../../../assets/brand/crust/24.png");
const ICON_32: &[u8] = include_bytes!("../../../assets/brand/crust/32.png");
const ICON_64: &[u8] = include_bytes!("../../../assets/brand/crust/64.png");
const ICON_128: &[u8] = include_bytes!("../../../assets/brand/crust/128.png");
const TOAST_FRESH_SVG: &str = include_str!("../../../assets/brand/crust.svg");
const TOAST_TOASTED_SVG: &str = include_str!("../../../assets/brand/crust-toasted.svg");
const TOAST_BURNT_SVG: &str = include_str!("../../../assets/brand/crust-burnt.svg");
const ICON_LOCK_SVG: &str = include_str!("../../../assets/toolbar/lock.svg");
const ICON_CLEAR_SVG: &str = include_str!("../../../assets/toolbar/clear-browsing-data.svg");
const ICON_SETTINGS_SVG: &str = include_str!("../../../assets/toolbar/settings.svg");

#[link(name = "bcrypt")]
unsafe extern "system" {
    fn BCryptGenRandom(
        h_algorithm: *mut std::ffi::c_void,
        pb_buffer: *mut u8,
        cb_buffer: u32,
        dw_flags: u32,
    ) -> i32;
}

struct BridgeInfo {
    port: u16,
    token: String,
    origin_prefix: String,
}

static EXT_DIR: OnceLock<PathBuf> = OnceLock::new();
static BRIDGE: OnceLock<BridgeInfo> = OnceLock::new();

pub fn prepared_dir() -> Option<&'static Path> {
    EXT_DIR.get().map(PathBuf::as_path)
}

pub fn is_bridge_url(url: &str) -> bool {
    BRIDGE
        .get()
        .is_some_and(|b| url.starts_with(&b.origin_prefix))
}

/// Constant-time byte comparison to prevent timing side-channels on secrets.
pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub(crate) fn random_token() -> String {
    let mut bytes = [0u8; 16];
    // BCRYPT_USE_SYSTEM_PREFERRED_RNG = 0x00000002
    let rc = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            bytes.as_mut_ptr(),
            bytes.len() as u32,
            2,
        )
    };
    if rc != 0 {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        bytes = now.to_le_bytes();
    }
    let mut out = String::with_capacity(32);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn ensure_bridge() -> Option<&'static BridgeInfo> {
    if let Some(info) = BRIDGE.get() {
        return Some(info);
    }
    let listener = TcpListener::bind("127.0.0.1:0").ok()?;
    let port = listener.local_addr().ok()?.port();
    let token = random_token();
    let origin_prefix = format!("http://127.0.0.1:{port}/");
    let expected_token: Arc<str> = Arc::from(token.as_str());
    let expected_host: Arc<str> = Arc::from(format!("127.0.0.1:{port}"));
    let active_clients = Arc::new(AtomicUsize::new(0));

    thread::Builder::new()
        .name("crust-shields-bridge".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                if active_clients.fetch_add(1, Ordering::AcqRel) >= MAX_CONCURRENT_BRIDGE_CLIENTS {
                    active_clients.fetch_sub(1, Ordering::AcqRel);
                    drop(stream);
                    continue;
                }
                let tok = Arc::clone(&expected_token);
                let host = Arc::clone(&expected_host);
                let counter = Arc::clone(&active_clients);
                let spawned = thread::Builder::new()
                    .name("crust-bridge-req".into())
                    .spawn(move || {
                        handle_connection(stream, &tok, &host);
                        counter.fetch_sub(1, Ordering::AcqRel);
                    });
                if spawned.is_err() {
                    active_clients.fetch_sub(1, Ordering::AcqRel);
                }
            }
        })
        .ok()?;

    let _ = BRIDGE.set(BridgeInfo {
        port,
        token,
        origin_prefix,
    });
    BRIDGE.get()
}

fn validate_bridge_request(
    method: &str,
    host: &str,
    origin: &str,
    header_token: &str,
    expected_host: &str,
    expected_token: &str,
) -> bool {
    let allowed_origin = format!("chrome-extension://{EXT_ID}");
    let host_ok = host.eq_ignore_ascii_case(expected_host);
    let origin_ok = origin.is_empty() || origin.eq_ignore_ascii_case(&allowed_origin);
    let token_ok =
        !header_token.is_empty() && constant_time_eq(header_token.as_bytes(), expected_token.as_bytes());
    method == "GET" && host_ok && origin_ok && token_ok
}

fn handle_connection(mut stream: TcpStream, expected_token: &str, expected_host: &str) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));

    let Ok(cloned) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(cloned.take(MAX_HEADER_BYTES as u64));
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).unwrap_or(0) == 0 || !request_line.ends_with('\n') {
        return;
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("");

    let mut header_token = String::new();
    let mut origin = String::new();
    let mut host = String::new();
    let mut lines = 0usize;
    loop {
        if lines >= MAX_HEADER_LINES {
            let _ = stream.write_all(
                b"HTTP/1.1 431 Request Header Fields Too Large\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
            return;
        }
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                lines += 1;
                let trimmed = line.trim_end_matches(['\r', '\n']);
                if trimmed.is_empty() {
                    break;
                }
                if let Some((k, v)) = trimmed.split_once(':') {
                    let k = k.trim();
                    let v = v.trim();
                    if k.eq_ignore_ascii_case("X-Crust-Token") {
                        header_token = v.to_owned();
                    } else if k.eq_ignore_ascii_case("Origin") {
                        origin = v.to_owned();
                    } else if k.eq_ignore_ascii_case("Host") {
                        host = v.to_owned();
                    }
                }
            }
        }
    }

    let allowed_origin = format!("chrome-extension://{EXT_ID}");
    if method == "OPTIONS" {
        if host.eq_ignore_ascii_case(expected_host) && origin.eq_ignore_ascii_case(&allowed_origin) {
            let resp = format!(
                "HTTP/1.1 204 No Content\r\n\
                 Access-Control-Allow-Origin: {allowed_origin}\r\n\
                 Access-Control-Allow-Methods: GET, OPTIONS\r\n\
                 Access-Control-Allow-Headers: X-Crust-Token\r\n\
                 Vary: Origin\r\n\
                 Content-Length: 0\r\n\
                 Connection: close\r\n\r\n"
            );
            let _ = stream.write_all(resp.as_bytes());
        } else {
            let _ = stream.write_all(
                b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
        }
        return;
    }

    let (status, body) = if !validate_bridge_request(
        method,
        &host,
        &origin,
        &header_token,
        expected_host,
        expected_token,
    ) {
        (403u16, r#"{"error":"forbidden"}"#.to_owned())
    } else {
        crate::pages::handle_extension_api(target)
    };
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        _ => "Not Found",
    };
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\n\
         Content-Type: application/json; charset=utf-8\r\n\
         Cache-Control: no-store\r\n\
         X-Content-Type-Options: nosniff\r\n\
         Vary: Origin\r\n\
         Access-Control-Allow-Origin: {allowed_origin}\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.write_all(body.as_bytes());
}

/// Materializes the built-in Crust Shields extension inside `<profile>/CrustShieldsExt`
/// and writes the ephemeral loopback port + secret token to `config.json`.
pub fn prepare(profile_dir: &Path) -> Option<PathBuf> {
    let bridge = ensure_bridge()?;
    let dir = profile_dir.join("CrustShieldsExt");
    let rev_file = dir.join(".rev");
    let up_to_date = fs::read_to_string(&rev_file)
        .ok()
        .is_some_and(|s| s.trim() == EXT_REV)
        && dir.join("manifest.json").is_file();

    if !up_to_date {
        let icons_dir = dir.join("icons");
        fs::create_dir_all(&icons_dir).ok()?;

        let manifest = format!(
            r#"{{
  "manifest_version": 3,
  "name": "Crust Shields",
  "version": "0.1.0",
  "description": "Built-in ad, tracker, and fingerprinting protection for Crust.",
  "key": "{EXT_PUBLIC_KEY}",
  "permissions": ["tabs"],
  "host_permissions": ["http://127.0.0.1/*"],
  "icons": {{
    "16": "icons/fresh-16.png",
    "24": "icons/fresh-24.png",
    "32": "icons/fresh-32.png",
    "64": "icons/fresh-64.png",
    "128": "icons/fresh-128.png"
  }},
  "action": {{
    "default_title": "Crust Shields",
    "default_icon": {{
      "16": "icons/fresh-16.png",
      "24": "icons/fresh-24.png",
      "32": "icons/fresh-32.png",
      "64": "icons/fresh-64.png"
    }},
    "default_popup": "popup.html"
  }},
  "commands": {{
    "_execute_action": {{
      "suggested_key": {{
        "default": "Alt+Shift+S"
      }},
      "description": "Open Crust Shields"
    }}
  }},
  "background": {{
    "service_worker": "background.js"
  }}
}}"#
        );

        fs::write(dir.join("manifest.json"), manifest).ok()?;
        fs::write(dir.join("background.js"), BACKGROUND_JS).ok()?;
        fs::write(dir.join("popup.html"), POPUP_HTML).ok()?;
        fs::write(dir.join("popup.js"), popup_js()).ok()?;

        fs::write(icons_dir.join("fresh-16.png"), ICON_16).ok()?;
        fs::write(icons_dir.join("fresh-24.png"), ICON_24).ok()?;
        fs::write(icons_dir.join("fresh-32.png"), ICON_32).ok()?;
        fs::write(icons_dir.join("fresh-64.png"), ICON_64).ok()?;
        fs::write(icons_dir.join("fresh-128.png"), ICON_128).ok()?;

        fs::write(&rev_file, EXT_REV).ok()?;
    }

    let cfg = serde_json::json!({
        "port": bridge.port,
        "token": bridge.token,
    })
    .to_string();
    fs::write(dir.join("config.json"), cfg).ok()?;

    let _ = EXT_DIR.set(dir.clone());
    Some(dir)
}

const BACKGROUND_JS: &str = r##"const BADGE_BG = "#D87839";
const BADGE_FG = "#FFFFFF";
const iconCache = {};
const tabVisualCache = new Map();
let cfgPromise = null;

function getConfig() {
  if (!cfgPromise) {
    cfgPromise = fetch(chrome.runtime.getURL("config.json"), { cache: "no-store" }).then((r) => r.json());
  }
  return cfgPromise;
}

async function apiGet(pathAndQuery) {
  const { port, token } = await getConfig();
  const resp = await fetch(`http://127.0.0.1:${port}${pathAndQuery}`, {
    cache: "no-store",
    headers: { "X-Crust-Token": token }
  });
  if (!resp.ok) throw new Error("HTTP " + resp.status);
  return resp.json();
}

async function gradedIcon(state) {
  if (state === "fresh") return null;
  if (iconCache[state]) return iconCache[state];
  try {
    const resp = await fetch(chrome.runtime.getURL("icons/fresh-32.png"));
    const blob = await resp.blob();
    const bmp = await createImageBitmap(blob);
    const canvas = new OffscreenCanvas(32, 32);
    const ctx = canvas.getContext("2d");
    ctx.drawImage(bmp, 0, 0, 32, 32);
    const img = ctx.getImageData(0, 0, 32, 32);
    const d = img.data;
    for (let i = 0; i < d.length; i += 4) {
      if (d[i + 3] === 0) continue;
      const r = d[i], g = d[i + 1], b = d[i + 2];
      if (state === "toasted") {
        d[i] = Math.round(r * 0.92);
        d[i + 1] = Math.round(g * 0.78);
        d[i + 2] = Math.round(b * 0.58);
      } else {
        const luma = 0.299 * r + 0.587 * g + 0.114 * b;
        d[i] = Math.round((r * 0.35 + luma * 0.65) * 0.68);
        d[i + 1] = Math.round((g * 0.30 + luma * 0.70) * 0.62);
        d[i + 2] = Math.round((b * 0.25 + luma * 0.75) * 0.58);
      }
    }
    iconCache[state] = { 32: img };
    return iconCache[state];
  } catch {
    return null;
  }
}

async function syncTab(tab) {
  if (!tab || typeof tab.id !== "number") return;
  const url = tab.url || "";
  try {
    const data = await apiGet("/badge?url=" + encodeURIComponent(url));
    const count = Number(data.count || 0);
    const up = data.up !== false;
    const isSite = Boolean(data.is_site);
    const text = count > 99 ? "99+" : count > 0 ? String(count) : "";

    const state = isSite && !up ? "burnt" : count > 0 ? "toasted" : "fresh";
    const bg = up ? BADGE_BG : "#7a6a5c";
    const visualKey = `${state}|${text}|${bg}`;
    if (tabVisualCache.get(tab.id) !== visualKey) {
      tabVisualCache.set(tab.id, visualKey);
      await chrome.action.setBadgeBackgroundColor({ tabId: tab.id, color: bg });
      if (chrome.action.setBadgeTextColor) {
        await chrome.action.setBadgeTextColor({ tabId: tab.id, color: BADGE_FG });
      }
      await chrome.action.setBadgeText({ tabId: tab.id, text });

      if (state === "fresh") {
        await chrome.action.setIcon({
          tabId: tab.id,
          path: { 16: "icons/fresh-16.png", 24: "icons/fresh-24.png", 32: "icons/fresh-32.png" }
        });
      } else {
        const imageData = await gradedIcon(state);
        if (imageData) {
          await chrome.action.setIcon({ tabId: tab.id, imageData });
        }
      }
    }

    if (data.pending_pick && chrome.action.openPopup) {
      chrome.action.openPopup().catch(() => {});
    }
  } catch {
    // Ignore transient errors while browser starts or closes.
  }
}

async function syncActive() {
  try {
    const tabs = await chrome.tabs.query({ active: true, lastFocusedWindow: true });
    if (tabs[0]) await syncTab(tabs[0]);
  } catch {}
}

chrome.tabs.onRemoved.addListener((tabId) => {
  tabVisualCache.delete(tabId);
});

chrome.tabs.onActivated.addListener(({ tabId }) => {
  chrome.tabs.get(tabId, (tab) => {
    if (!chrome.runtime.lastError && tab) syncTab(tab);
  });
});

chrome.tabs.onUpdated.addListener((_tabId, info, tab) => {
  if (info.status === "loading" || info.status === "complete" || info.url) {
    syncTab(tab);
    if (info.status === "complete") {
      setTimeout(() => syncTab(tab), 650);
      setTimeout(() => syncTab(tab), 1800);
    }
  }
});

chrome.windows.onFocusChanged.addListener((winId) => {
  if (winId !== chrome.windows.WINDOW_ID_NONE) syncActive();
});

chrome.runtime.onMessage.addListener((msg, _sender, sendResponse) => {
  if (msg && msg.type === "refresh") {
    syncActive().then(() => sendResponse({ ok: true }));
    return true;
  }
});

chrome.runtime.onStartup.addListener(syncActive);
chrome.runtime.onInstalled.addListener(syncActive);
syncActive();
"##;

const POPUP_HTML: &str = r##"<!doctype html>
<html>
<head>
<meta charset="utf-8">
<title>Crust Shields</title>
<style>
:root { color-scheme: light dark; --bg:#fff8f1; --card:#fff; --text:#2b2118; --muted:#7a6a5c; --accent:#d87839; --line:#eadfd3; --strip:#f6ece2; }
@media (prefers-color-scheme: dark) { :root { --bg:#1f1a16; --card:#2a231e; --text:#f4ebe3; --muted:#b5a597; --accent:#f0a060; --line:#3b322b; --strip:#332b25; } }
* { box-sizing: border-box; }
html, body { margin: 0; padding: 0; width: 356px; overflow-x: hidden; font: 13px "Segoe UI", system-ui, sans-serif; background: var(--bg); color: var(--text); }
a { color: var(--accent); text-decoration: none; }
a:hover { text-decoration: underline; }
.panel { padding: 12px 14px 10px; }
.head { display: flex; align-items: center; justify-content: space-between; gap: 10px; }
.brand-row { display: flex; align-items: center; gap: 10px; min-width: 0; }
.toast-mark { width: 28px; height: 28px; flex: 0 0 28px; display: inline-flex; align-items: center; justify-content: center; }
.toast-mark svg { width: 28px; height: 28px; display: block; }
.ic { width: 15px; height: 15px; display: inline-flex; align-items: center; justify-content: center; vertical-align: -2px; margin-right: 5px; }
.ic svg { width: 15px; height: 15px; display: block; }
.host { font-weight: 600; font-size: 14px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; max-width: 210px; }
.sub { color: var(--muted); font-size: 12px; }
.toggle { border: 0; border-radius: 999px; padding: 6px 14px; font-weight: 700; cursor: pointer; background: var(--strip); color: var(--muted); flex: 0 0 auto; font-size: 12px; }
.toggle.up { background: var(--accent); color: #fff; }
.count { display: flex; align-items: center; justify-content: space-between; gap: 8px; margin: 12px 0 6px; padding: 8px 10px; background: var(--card); border: 1px solid var(--line); border-radius: 10px; }
.num { font-size: 22px; font-weight: 700; line-height: 1.1; }
.row { display: flex; align-items: center; justify-content: space-between; gap: 10px; padding: 8px 0; border-top: 1px solid var(--line); }
.row.col { flex-direction: column; align-items: flex-start; gap: 6px; }
.label { font-weight: 600; }
.hint { color: var(--muted); font-size: 11px; margin-top: 2px; }
.seg { display: flex; width: 100%; border: 1px solid var(--line); border-radius: 8px; overflow: hidden; }
.seg button { flex: 1; border: 0; border-right: 1px solid var(--line); padding: 5px 6px; background: var(--card); color: var(--text); font: inherit; font-size: 12px; cursor: pointer; }
.seg button:last-child { border-right: 0; }
.seg button.on { background: var(--accent); color: #fff; font-weight: 600; }
.sw { border: 0; border-radius: 999px; padding: 4px 12px; background: var(--strip); color: var(--muted); font: inherit; font-size: 12px; font-weight: 600; cursor: pointer; flex: 0 0 auto; }
.sw.on { background: var(--accent); color: #fff; }
.btn { display: inline-flex; align-items: center; border: 1px solid var(--line); border-radius: 8px; padding: 5px 10px; color: var(--text); background: var(--card); font: inherit; font-size: 12px; cursor: pointer; }
.btn.primary { background: var(--accent); color: #fff; border-color: var(--accent); font-weight: 600; }
.actions { display: flex; gap: 8px; flex-wrap: wrap; }
.list { max-height: 140px; overflow: auto; border: 1px solid var(--line); border-radius: 8px; background: var(--card); margin-bottom: 6px; }
.item { padding: 4px 8px; border-bottom: 1px solid var(--line); font-size: 11px; }
.item:last-child { border-bottom: 0; }
.item .u { word-break: break-all; }
.off { opacity: 0.45; pointer-events: none; }
.pick-box { display: flex; gap: 6px; width: 100%; }
.pick-box input { flex: 1; font: inherit; background: var(--card); color: var(--text); border: 1px solid var(--line); border-radius: 6px; padding: 4px 8px; }
</style>
</head>
<body>
<div id="root" class="panel"><div class="sub">Loading Crust Shields…</div></div>
<script src="popup.js"></script>
</body>
</html>
"##;

fn popup_js() -> String {
    let fresh = serde_json::to_string(TOAST_FRESH_SVG).unwrap_or_else(|_| "\"\"".to_owned());
    let toasted = serde_json::to_string(TOAST_TOASTED_SVG).unwrap_or_else(|_| "\"\"".to_owned());
    let burnt = serde_json::to_string(TOAST_BURNT_SVG).unwrap_or_else(|_| "\"\"".to_owned());
    let lock = serde_json::to_string(ICON_LOCK_SVG).unwrap_or_else(|_| "\"\"".to_owned());
    let clear = serde_json::to_string(ICON_CLEAR_SVG).unwrap_or_else(|_| "\"\"".to_owned());
    let settings = serde_json::to_string(ICON_SETTINGS_SVG).unwrap_or_else(|_| "\"\"".to_owned());

    format!(
        r##"const SVG_FRESH = {fresh};
const SVG_TOASTED = {toasted};
const SVG_BURNT = {burnt};
const SVG_LOCK = {lock};
const SVG_CLEAR = {clear};
const SVG_SETTINGS = {settings};

let showDetails = false;
let activeUrl = "";
let state = null;
let cfg = null;

function esc(s) {{
  return String(s ?? "")
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}}

async function getConfig() {{
  if (!cfg) {{
    const r = await fetch(chrome.runtime.getURL("config.json"), {{ cache: "no-store" }});
    cfg = await r.json();
  }}
  return cfg;
}}

async function apiGet(pathAndQuery) {{
  const {{ port, token }} = await getConfig();
  const resp = await fetch(`http://127.0.0.1:${{port}}${{pathAndQuery}}`, {{
    cache: "no-store",
    headers: {{ "X-Crust-Token": token }}
  }});
  if (!resp.ok) throw new Error("HTTP " + resp.status);
  return resp.json();
}}

async function fetchState() {{
  state = await apiGet("/state?url=" + encodeURIComponent(activeUrl));
  render();
}}

async function sendAction(params) {{
  if (!state) return;
  const qs = new URLSearchParams({{ tab: String(state.tab), ajax: "1", url: activeUrl, ...params }});
  const next = await apiGet("/action?" + qs.toString());
  if (params.op === "pick") {{
    window.close();
    return;
  }}
  state = next;
  chrome.runtime.sendMessage({{ type: "refresh" }}).catch(() => {{}});
  render();
}}

function render() {{
  const root = document.getElementById("root");
  if (!state) return;
  const isSite = Boolean(state.is_site);
  const up = Boolean(state.up);
  const count = Number(state.count || 0);
  const toastSvg = isSite && !up ? SVG_BURNT : count > 0 ? SVG_TOASTED : SVG_FRESH;
  const sub = !isSite ? "Shields apply to web pages" : up ? "Shields are UP for this site" : "Shields are DOWN for this site";
  const offCls = isSite && up ? "" : " off";

  const segBtn = (op, val, label, cur) =>
    `<button data-op="${{op}}" data-v="${{val}}" class="${{cur === val ? "on" : ""}}">${{label}}</button>`;
  const swBtn = (op, on) =>
    `<button data-op="${{op}}" data-v="${{on ? "0" : "1"}}" class="sw${{on ? " on" : ""}}">${{on ? "On" : "Off"}}</button>`;

  let listHtml = "";
  if (showDetails && Array.isArray(state.items) && state.items.length > 0) {{
    listHtml = `<div class="list">` + state.items.map((it) =>
      `<div class="item"><div class="u">${{esc(it.url)}}</div><div class="sub">${{esc(it.kind)}} · ${{esc(it.reason)}}</div></div>`
    ).join("") + (count > state.items.length ? `<div class="item sub">${{count - state.items.length}} more not shown</div>` : "") + `</div>`;
  }}

  let pickHtml = "";
  if (state.pending_pick) {{
    pickHtml = `<div class="row col"><div class="label">Block selected element</div><div class="pick-box">
      <input id="pickSel" type="text" value="${{esc(state.pending_pick)}}" aria-label="Element selector">
      <button id="pickSave" class="btn primary">Block</button>
      <button id="pickCancel" class="btn">Cancel</button>
    </div></div>`;
  }}

  root.innerHTML = `
    <div class="head">
      <div class="brand-row">
        <span class="toast-mark">${{toastSvg}}</span>
        <div style="min-width:0">
          <div class="host">${{esc(state.host || "Crust")}}</div>
          <div class="sub">${{sub}}</div>
        </div>
      </div>
      ${{isSite ? `<button data-op="toggle" data-v="" class="toggle${{up ? " up" : ""}}">${{up ? "UP" : "DOWN"}}</button>` : ""}}
    </div>
    <div class="count">
      <div>
        <div class="num">${{count}}</div>
        <div class="sub">Trackers, ads &amp; scripts blocked on this page</div>
      </div>
      ${{count > 0 ? `<button id="detailsBtn" class="btn">${{showDetails ? "Hide list" : "Details"}}</button>` : ""}}
    </div>
    ${{listHtml}}
    <div class="${{offCls}}">
      <div class="row col">
        <div class="label">Trackers &amp; ads blocking</div>
        <div class="seg">
          ${{segBtn("ad", "aggressive", "Aggressive", state.ad_block)}}
          ${{segBtn("ad", "standard", "Standard", state.ad_block)}}
          ${{segBtn("ad", "disabled", "Disabled", state.ad_block)}}
        </div>
      </div>
      <div class="row">
        <div>
          <div class="label"><span class="ic">${{SVG_LOCK}}</span>Upgrade connections to HTTPS</div>
          <div class="hint">Tries HTTPS first and falls back to HTTP. Skips localhost.</div>
        </div>
        ${{swBtn("https", state.upgrade_https)}}
      </div>
      <div class="row">
        <div>
          <div class="label">Block scripts</div>
          <div class="hint">Stops this site's scripts, including inline scripts.</div>
        </div>
        ${{swBtn("scripts", state.block_scripts)}}
      </div>
      <div class="row col">
        <div class="label">Block cookies</div>
        <div class="seg">
          ${{segBtn("cookies", "cross_site", "Cross-site", state.cookie_block)}}
          ${{segBtn("cookies", "all", "Block all", state.cookie_block)}}
          ${{segBtn("cookies", "allow_all", "Allow all", state.cookie_block)}}
        </div>
      </div>
      <div class="row">
        <div>
          <div class="label">Block fingerprinting</div>
          <div class="hint">Canvas &amp; audio noise, 2 ms timer steps, standard navigator.</div>
        </div>
        ${{swBtn("fingerprint", state.block_fingerprinting)}}
      </div>
    </div>
    ${{pickHtml}}
    <div class="row actions">
      <button data-op="pick" data-v="" class="btn${{isSite ? "" : " off"}}">Block element</button>
      <button data-op="clear" data-v="" class="btn"><span class="ic">${{SVG_CLEAR}}</span>Clear blocked elements (${{state.cosmetic || 0}})</button>
    </div>
    <div class="row">
      <a id="globalSettings" href="#"><span class="ic">${{SVG_SETTINGS}}</span>Global Shields settings</a>
      <span class="sub">Alt+Shift+S</span>
    </div>
  `;

  root.querySelectorAll("button[data-op]").forEach((btn) => {{
    btn.addEventListener("click", () => sendAction({{ op: btn.dataset.op, v: btn.dataset.v || "" }}));
  }});
  const detailsBtn = document.getElementById("detailsBtn");
  if (detailsBtn) {{
    detailsBtn.addEventListener("click", () => {{ showDetails = !showDetails; render(); }});
  }}
  const pickSave = document.getElementById("pickSave");
  if (pickSave) {{
    pickSave.addEventListener("click", () => {{
      const sel = document.getElementById("pickSel")?.value || "";
      sendAction({{ op: "pick_save", selector: sel }});
    }});
  }}
  const pickCancel = document.getElementById("pickCancel");
  if (pickCancel) {{
    pickCancel.addEventListener("click", () => sendAction({{ op: "pick_cancel" }}));
  }}
  const globalLink = document.getElementById("globalSettings");
  if (globalLink) {{
    globalLink.addEventListener("click", (e) => {{
      e.preventDefault();
      chrome.tabs.create({{ url: "crust://settings#shields" }});
      window.close();
    }});
  }}
}}

chrome.tabs.query({{ active: true, lastFocusedWindow: true }}, (tabs) => {{
  activeUrl = tabs?.[0]?.url || "";
  fetchState().catch((err) => {{
    document.getElementById("root").innerHTML = `<div class="sub">Shields unavailable: ${{esc(err.message)}}</div>`;
  }});
}});
"##
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constant_time_eq_checks_exact_bytes() {
        assert!(constant_time_eq(b"secret123", b"secret123"));
        assert!(!constant_time_eq(b"secret123", b"secret124"));
        assert!(!constant_time_eq(b"secret", b"secret123"));
    }

    #[test]
    fn validates_bridge_host_origin_and_token() {
        let ext_origin = format!("chrome-extension://{EXT_ID}");
        assert!(validate_bridge_request(
            "GET",
            "127.0.0.1:43210",
            &ext_origin,
            "tok123",
            "127.0.0.1:43210",
            "tok123",
        ));
        assert!(validate_bridge_request(
            "GET",
            "127.0.0.1:43210",
            "",
            "tok123",
            "127.0.0.1:43210",
            "tok123",
        ));
        // DNS rebinding host mismatch rejected
        assert!(!validate_bridge_request(
            "GET",
            "evil.example:43210",
            &ext_origin,
            "tok123",
            "127.0.0.1:43210",
            "tok123",
        ));
        // Web page origin rejected even with leaked token
        assert!(!validate_bridge_request(
            "GET",
            "127.0.0.1:43210",
            "https://evil.example",
            "tok123",
            "127.0.0.1:43210",
            "tok123",
        ));
        // Other Chrome extension rejected
        assert!(!validate_bridge_request(
            "GET",
            "127.0.0.1:43210",
            "chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "tok123",
            "127.0.0.1:43210",
            "tok123",
        ));
        // Wrong or missing token rejected
        assert!(!validate_bridge_request(
            "GET",
            "127.0.0.1:43210",
            &ext_origin,
            "wrong",
            "127.0.0.1:43210",
            "tok123",
        ));
        // Non-GET rejected
        assert!(!validate_bridge_request(
            "POST",
            "127.0.0.1:43210",
            &ext_origin,
            "tok123",
            "127.0.0.1:43210",
            "tok123",
        ));
    }
}
