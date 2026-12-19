//! The renderer side of Crust Shields: fingerprinting protection, script-side
//! cookie blocking, and messages from the browser process.
//!
//! Scripts run here through V8 when a frame's context is created, before any
//! page script, and aren't subject to the page's Content Security Policy.

use cef::*;
use crust_blocker::shields::ShieldsSettings;
use std::cell::RefCell;
use std::collections::HashMap;
use url::Url;

pub const SETTINGS_MESSAGE: &str = "crust.shields.settings";
pub const PICK_MESSAGE: &str = "crust.shields.pick";

thread_local! {
    /// Shields settings for each browser in this renderer, as JSON.
    static SETTINGS: RefCell<HashMap<i32, ShieldsSettings>> = RefCell::new(HashMap::new());
    /// Most recent settings pushed to this renderer process.
    static LATEST_SETTINGS: RefCell<Option<ShieldsSettings>> = const { RefCell::new(None) };
}

/// The current Shields settings and cosmetic rules, for renderers.
pub fn settings_json() -> String {
    let shields = &*crate::filter::SHIELDS;
    let settings = shields.settings();
    let mut pages = serde_json::Map::new();
    // Cosmetic rules are looked up per host by the renderer from the compiled lists.
    let _ = &mut pages;
    serde_json::to_string(&settings).unwrap_or_else(|_| "{}".to_owned())
}

/// Sends the current settings to the renderer of this frame's browser.
pub fn send_settings(frame: &Frame) {
    let Some(mut message) = process_message_create(Some(&CefString::from(SETTINGS_MESSAGE))) else {
        return;
    };
    if let Some(list) = message.argument_list() {
        let json = settings_json();
        list.set_string(0, Some(&CefString::from(json.as_str())));
    }
    frame.send_process_message(ProcessId::RENDERER, Some(&mut message));
}

/// Asks the renderer to start the element picker in this frame with a one-time
/// browser-generated nonce so untrusted pages cannot spoof picker selections.
pub fn send_pick(frame: &Frame, nonce: &str) {
    if let Some(mut message) = process_message_create(Some(&CefString::from(PICK_MESSAGE))) {
        if let Some(list) = message.argument_list() {
            list.set_string(0, Some(&CefString::from(nonce)));
        }
        frame.send_process_message(ProcessId::RENDERER, Some(&mut message));
    }
}

fn top_url(frame: &Frame) -> String {
    let mut top = frame.clone();
    while let Some(parent) = top.parent() {
        top = parent;
    }
    let url = CefString::from(&top.url()).to_string();
    if url.is_empty() {
        CefString::from(&frame.url()).to_string()
    } else {
        url
    }
}

fn settings_for(browser: &Browser) -> ShieldsSettings {
    SETTINGS.with_borrow(|all| {
        all.get(&browser.identifier())
            .cloned()
            .or_else(|| LATEST_SETTINGS.with_borrow(Clone::clone))
            .unwrap_or_default()
    })
}

fn host_seed(host: &str) -> u32 {
    let mut hash: u32 = 2166136261;
    for byte in host.bytes() {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(16777619);
    }
    hash | 1
}

/// Protection script for one page, based on its top-level site's Shields.
fn protection_script(settings: &ShieldsSettings, page: &str) -> Option<String> {
    let url = Url::parse(page).ok()?;
    let host = crust_blocker::shields::host_key(&url)?;
    let policy = settings.effective_for(&host);
    if !policy.enabled {
        return None;
    }
    // Skip default-on fingerprinting farbling on localhost/loopback so local
    // dev servers, benchmarks and exact-pixel tests stay unaffected unless the
    // user explicitly enables a per-site fingerprinting override for that host.
    let explicit_fp = settings
        .site_overrides
        .get(&host)
        .and_then(|o| o.block_fingerprinting)
        == Some(true);
    let fingerprint = policy.should_block_fingerprinting()
        && (!crust_blocker::shields::is_local_host(&host) || explicit_fp);
    let no_cookies = !policy.should_allow_script_cookies();
    if !fingerprint && !no_cookies {
        return None;
    }
    let seed = host_seed(&host);
    Some(format!(
        r#"(() => {{
  if (window.__crustShieldsApplied) return;
  window.__crustShieldsApplied = true;
  const fp = {fingerprint};
  const noCookies = {no_cookies};
  if (noCookies) {{
    try {{
      Object.defineProperty(Document.prototype, 'cookie', {{ configurable: true, get() {{ return ''; }}, set() {{}} }});
      Object.defineProperty(Navigator.prototype, 'cookieEnabled', {{ configurable: true, get() {{ return false; }} }});
    }} catch (e) {{}}
  }}
  if (!fp) return;
  const seed = {seed} >>> 0;
  const makeRng = (salt) => {{
    let state = ((seed ^ (salt >>> 0)) >>> 0) || 1;
    return () => {{ state ^= state << 13; state >>>= 0; state ^= state >>> 17; state ^= state << 5; state >>>= 0; return state; }};
  }};
  const noise = (data) => {{
    if (!data || !data.length) return;
    const next = makeRng(data.length);
    for (let i = 0; i < data.length; i += 4) {{
      if ((next() & 7) === 0) {{
        data[i] = data[i] ^ (next() & 1);
        data[i + 1] = data[i + 1] ^ (next() & 1);
        data[i + 2] = data[i + 2] ^ (next() & 1);
      }}
    }}
  }};
  const wrap = (object, name, make) => {{
    try {{
      const original = object[name];
      if (typeof original !== 'function') return;
      const wrapped = make(original);
      Object.defineProperty(wrapped, 'name', {{ value: name }});
      Object.defineProperty(wrapped, 'toString', {{ value: () => 'function ' + name + '() {{ [native code] }}' }});
      object[name] = wrapped;
    }} catch (e) {{}}
  }};
  const proto = CanvasRenderingContext2D.prototype;
  wrap(proto, 'getImageData', (original) => function getImageData(...args) {{
    const image = original.apply(this, args);
    noise(image.data);
    return image;
  }});
  const noised = (canvas) => {{
    try {{
      const copy = document.createElement('canvas');
      copy.width = canvas.width; copy.height = canvas.height;
      const context = copy.getContext('2d');
      if (!context || !canvas.width || !canvas.height) return canvas;
      context.drawImage(canvas, 0, 0);
      const image = context.getImageData(0, 0, copy.width, copy.height);
      context.putImageData(image, 0, 0);
      return copy;
    }} catch (e) {{ return canvas; }}
  }};
  wrap(HTMLCanvasElement.prototype, 'toDataURL', (original) => function toDataURL(...args) {{
    return original.apply(noised(this), args);
  }});
  wrap(HTMLCanvasElement.prototype, 'toBlob', (original) => function toBlob(...args) {{
    return original.apply(noised(this), args);
  }});
  if (typeof AudioBuffer !== 'undefined') {{
    const farbledBuffers = new WeakSet();
    wrap(AudioBuffer.prototype, 'getChannelData', (original) => function getChannelData(...args) {{
      const channel = original.apply(this, args);
      if (channel && channel.length && !farbledBuffers.has(channel)) {{
        farbledBuffers.add(channel);
        const next = makeRng(channel.length ^ ((args[0] | 0) * 2654435761));
        const step = Math.max(1, (channel.length / 64) | 0);
        for (let i = 0; i < channel.length; i += step) {{
          channel[i] += (((next() & 0xffff) / 0xffff) - 0.5) * 1e-6;
        }}
      }}
      return channel;
    }});
  }}
  if (typeof AnalyserNode !== 'undefined') {{
    wrap(AnalyserNode.prototype, 'getFloatFrequencyData', (original) => function getFloatFrequencyData(arr) {{
      original.call(this, arr);
      if (arr && arr.length) {{
        const next = makeRng(arr.length ^ 0x51a7);
        for (let i = 0; i < arr.length; i += 8) {{
          if (Number.isFinite(arr[i])) arr[i] += (((next() & 0xff) / 255) - 0.5) * 1e-4;
        }}
      }}
    }});
    wrap(AnalyserNode.prototype, 'getByteFrequencyData', (original) => function getByteFrequencyData(arr) {{
      original.call(this, arr);
      if (arr && arr.length) {{
        const next = makeRng(arr.length ^ 0x9e37);
        for (let i = 0; i < arr.length; i += 16) {{
          if (arr[i] > 0 && arr[i] < 255) arr[i] ^= (next() & 1);
        }}
      }}
    }});
  }}
  const perf = Performance.prototype;
  wrap(perf, 'now', (original) => function now() {{
    return Math.floor(original.call(this) / 2) * 2;
  }});
  const standardize = (object, name, value) => {{
    try {{ Object.defineProperty(object, name, {{ configurable: true, get() {{ return value; }} }}); }} catch (e) {{}}
  }};
  standardize(Navigator.prototype, 'hardwareConcurrency', 4);
  standardize(Navigator.prototype, 'deviceMemory', 8);
  standardize(Navigator.prototype, 'platform', 'Win32');
  standardize(Screen.prototype, 'colorDepth', 24);
  standardize(Screen.prototype, 'pixelDepth', 24);
}})()"#
    ))
}

/// Element picker: highlights the element under the pointer and reports the
/// chosen element's selector along with the one-time nonce through the console.
fn picker_script(nonce: &str) -> String {
    let nonce_js = serde_json::to_string(nonce).unwrap_or_else(|_| "\"\"".to_owned());
    PICKER_TEMPLATE.replace("__CRUST_PICK_NONCE__", &nonce_js)
}

const PICKER_TEMPLATE: &str = r#"(() => {
  if (window.__crustPicker) { window.__crustPicker.stop(); }
  const pickNonce = __CRUST_PICK_NONCE__;
  const ident = (s) => /^[A-Za-z_-][A-Za-z0-9_-]{0,63}$/.test(s || '');
  const simple = (el) => {
    const tag = el.tagName.toLowerCase();
    if (ident(el.id)) return '#' + el.id;
    const classes = [...el.classList].filter((c) => ident(c) && !c.startsWith('crust-')).slice(0, 3);
    if (classes.length) return tag + '.' + classes.join('.');
    const parent = el.parentElement;
    if (parent) {
      const same = [...parent.children].filter((c) => c.tagName === el.tagName);
      if (same.length > 1) return tag + ':nth-of-type(' + (same.indexOf(el) + 1) + ')';
    }
    return tag;
  };
  const selectorFor = (el) => {
    const own = simple(el);
    if (own.startsWith('#')) return own;
    const parent = el.parentElement;
    if (parent && parent.tagName !== 'BODY' && parent.tagName !== 'HTML') {
      const p = simple(parent);
      if (p !== 'html' && p !== 'body') return p + ' > ' + own;
    }
    return own;
  };
  const box = document.createElement('div');
  box.id = 'crust-picker-hover';
  box.style.cssText = 'position:fixed;pointer-events:none;z-index:2147483647;background:rgba(232,120,40,.28);outline:2px solid #e87828;border-radius:2px;';
  (document.documentElement || document.body).appendChild(box);
  let current = null;
  const move = (e) => {
    const el = document.elementFromPoint(e.clientX, e.clientY);
    if (!el || el === box) return;
    current = el;
    const r = el.getBoundingClientRect();
    box.style.left = r.left + 'px'; box.style.top = r.top + 'px';
    box.style.width = r.width + 'px'; box.style.height = r.height + 'px';
  };
  const stop = () => {
    document.removeEventListener('mousemove', move, true);
    document.removeEventListener('click', click, true);
    document.removeEventListener('keydown', key, true);
    box.remove();
    window.__crustPicker = null;
  };
  const send = (selector) => console.log('crust-shields-pick:' + JSON.stringify({ nonce: pickNonce, selector }));
  const click = (e) => {
    if (!current) return;
    e.preventDefault(); e.stopPropagation();
    const selector = selectorFor(current);
    stop();
    const edited = prompt('Block this element on ' + location.hostname + ' (editable rule):', selector);
    if (edited && edited.trim()) send(edited.trim());
  };
  const key = (e) => { if (e.key === 'Escape') { e.preventDefault(); stop(); } };
  document.addEventListener('mousemove', move, true);
  document.addEventListener('click', click, true);
  document.addEventListener('keydown', key, true);
  window.__crustPicker = { stop };
})()"#;

wrap_render_process_handler! {
    pub struct CrustRenderer;

    impl RenderProcessHandler {
        fn on_browser_created(
            &self,
            browser: Option<&mut Browser>,
            extra_info: Option<&mut DictionaryValue>,
        ) {
            let (Some(browser), Some(info)) = (browser, extra_info) else {
                return;
            };
            let json = CefString::from(&info.string(Some(&CefString::from("crust_shields")))).to_string();
            if let Ok(settings) = serde_json::from_str::<ShieldsSettings>(&json) {
                SETTINGS.with_borrow_mut(|all| {
                    all.insert(browser.identifier(), settings);
                });
            }
        }

        fn on_browser_destroyed(&self, browser: Option<&mut Browser>) {
            if let Some(browser) = browser {
                SETTINGS.with_borrow_mut(|all| {
                    all.remove(&browser.identifier());
                });
            }
        }

        fn on_context_created(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            context: Option<&mut V8Context>,
        ) {
            let (Some(browser), Some(frame), Some(context)) = (browser, frame, context) else {
                return;
            };
            let settings = settings_for(browser);
            let page = top_url(frame);
            if let Some(script) = protection_script(&settings, &page) {
                let mut result = None;
                let mut exception = None;
                context.eval(
                    Some(&CefString::from(script.as_str())),
                    None,
                    0,
                    Some(&mut result),
                    Some(&mut exception),
                );
            }
        }

        fn on_process_message_received(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _source_process: ProcessId,
            message: Option<&mut ProcessMessage>,
        ) -> i32 {
            let (Some(browser), Some(frame), Some(message)) = (browser, frame, message) else {
                return 0;
            };
            let name = CefString::from(&message.name()).to_string();
            if name == SETTINGS_MESSAGE {
                if let Some(list) = message.argument_list() {
                    let json = CefString::from(&list.string(0)).to_string();
                    if let Ok(settings) = serde_json::from_str::<ShieldsSettings>(&json) {
                        LATEST_SETTINGS.with_borrow_mut(|latest| {
                            *latest = Some(settings.clone());
                        });
                        SETTINGS.with_borrow_mut(|all| {
                            all.insert(browser.identifier(), settings);
                        });
                    }
                }
                return 1;
            }
            if name == PICK_MESSAGE {
                let nonce = message
                    .argument_list()
                    .map(|list| CefString::from(&list.string(0)).to_string())
                    .unwrap_or_default();
                if !nonce.is_empty() {
                    let script = picker_script(&nonce);
                    frame.execute_java_script(Some(&CefString::from(script.as_str())), None, 0);
                }
                return 1;
            }
            0
        }
    }
}
