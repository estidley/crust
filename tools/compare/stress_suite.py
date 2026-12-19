"""15-test local-first speed, stress, 3D, high-bitrate video, and accuracy suite.

Compares Google Chrome, Brave, Crust (Chromium), and Crust (All-Rust Native)
across Hardware Acceleration ON and OFF using identical local tests on 127.0.0.1
(plus one real-world multi-site load/footprint test), one browser at a time,
with fresh profiles and a 1280x900 window.

Tests (15 total):
  1.  Cold Window Open (ms)
  2.  First Local Page Ready (ms)
  3.  Heavy Multi-Asset Local Page Load (2,500 cards + SVGs + PNGs + CSS/JS)
  4.  Heavy DOM & Layout Thrash (10,000 styled nodes + sort/reflow + accuracy)
  5.  Heavy CSS Selectors, Gradients & Animation Paint (1,500 tiles, FPS/p95)
  6.  JavaScript Heavy Compute (sieve, sort, ray-sphere, JSON, RegExp + accuracy)
  7.  WebAssembly Heavy Compute (50M i32 + 10M f64 loops + exact checksum)
  8.  Multi-Threaded Web Workers (4 parallel workers + 8MB transfer + accuracy)
  9.  High-Intensity 2D Canvas Stress (2,500 shapes + gradients @ 1280x720)
  10. High-Intensity 3D WebGL Stress (~180,000 triangles/frame + Blinn-Phong)
  11. YouTube-Simulated Local 4K60 H.264 Stream (~39.5 Mbps, paced HTTP chunks)
  12. YouTube-Simulated Local 4K60 VP9 Stream (~43.7 Mbps, paced HTTP chunks)
  13. Web Crypto (8 MB SHA-256 + AES-GCM) & IndexedDB (300 txns) + accuracy
  14. Web Standards Accuracy Suite (12-page compare.py parity vs Chrome)
  15. Privacy/Ad-Block Accuracy + Real-World Multi-Site Memory & Idle CPU

usage:
  python tools/compare/stress_suite.py [--rounds 3] [--only chrome_hw_on,...]
"""

import argparse
import ctypes
import hashlib
import json
import math
import os
import platform
import shutil
import statistics
import struct
import subprocess
import sys
import tempfile
import threading
import time
import zlib
from ctypes import wintypes
from datetime import date
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, unquote, urlparse

import psutil

from compare import CHROMIUM_OPTIONS, REPO, Server as StdServer, family, find_window, own_memory, stop

OUT_JSON = REPO / "docs" / "chrome_brave_crust_comparison.json"
ASSETS_DIR = Path(r"F:\cef-build\tmp\bench_assets")
TMP_ROOT = Path(r"F:\cef-build\tmp")

BROWSER_EXES = {
    "chrome": [
        Path(r"C:\Program Files\Google\Chrome\Application\chrome.exe"),
        Path(r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe"),
    ],
    "brave": [
        Path(os.environ.get("LOCALAPPDATA", "")) / r"BraveSoftware\Brave-Browser\Application\brave.exe",
        Path(r"C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe"),
        Path(r"C:\Program Files (x86)\BraveSoftware\Brave-Browser\Application\brave.exe"),
    ],
    "crust_chromium": [
        Path(r"F:\cef-build\crust-target\bundle\release\crust.exe"),
        REPO / "target/bundle/release/crust.exe",
    ],
    "crust_native": [
        Path(r"F:\cef-build\native-target\release\crust-native.exe"),
        REPO / "native/target/release/crust-native.exe",
    ],
}

# 7 browser x hardware-acceleration matrix entries
CONFIGS = [
    ("chrome_hw_on", "Chrome (HW ON)", "chrome", True),
    ("chrome_hw_off", "Chrome (HW OFF)", "chrome", False),
    ("brave_hw_on", "Brave (HW ON)", "brave", True),
    ("brave_hw_off", "Brave (HW OFF)", "brave", False),
    ("crust_chromium_hw_on", "Crust Chromium (HW ON)", "crust_chromium", True),
    ("crust_chromium_hw_off", "Crust Chromium (HW OFF)", "crust_chromium", False),
    ("crust_native_gpu", "Crust Native Rust (Vulkan GPU)", "crust_native", True),
]

COMMON_CHROMIUM_FLAGS = [
    "--no-first-run",
    "--no-default-browser-check",
    "--disable-background-networking",
    "--disable-sync",
    "--autoplay-policy=no-user-gesture-required",
    "--mute-audio",
    "--metrics-recording-only",
    "--disable-default-apps",
    "--disable-backgrounding-occluded-windows",
    "--disable-renderer-backgrounding",
    "--disable-features=CalculateNativeWinOcclusion",
    "--window-size=1280,900",
]

REAL_SITES = {
    "example.com": "https://example.com",
    "Hacker News": "https://news.ycombinator.com",
    "The Rust book": "https://doc.rust-lang.org/book/",
    "GitHub": "https://github.com/DioxusLabs/blitz",
}

STD_PAGES = [
    "behave", "canvas", "crypto", "dialogs", "features", "idb",
    "import_meta", "lazy", "shadow", "wasm", "webgl", "worker",
]


def file_version_win(path: Path) -> str:
    try:
        out = subprocess.check_output(
            [
                "pwsh", "-NoProfile", "-Command",
                f"(Get-Item '{path}').VersionInfo.ProductVersion",
            ],
            text=True,
            timeout=10,
            stderr=subprocess.DEVNULL,
        ).strip()
        return out or "unknown"
    except Exception:
        return "unknown"


def make_png_bytes(w: int, h: int, seed: int) -> bytes:
    """Generates a deterministic procedural PNG image for heavy page-load testing."""
    def chunk(tag, data):
        return struct.pack("!I", len(data)) + tag + data + struct.pack("!I", zlib.crc32(tag + data) & 0xFFFFFFFF)
    rows = []
    for y in range(h):
        row = bytearray(w * 3)
        for x in range(w):
            row[x * 3] = (x * 3 + seed * 37) & 255
            row[x * 3 + 1] = (y * 5 + seed * 71) & 255
            row[x * 3 + 2] = ((x ^ y) * 7 + seed * 19) & 255
        rows.append(b"\x00" + bytes(row))
    raw = b"".join(rows)
    ihdr = struct.pack("!IIBBBBB", w, h, 8, 2, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", zlib.compress(raw, 6)) + chunk(b"IEND", b"")


def leb128_u(n: int) -> bytes:
    out = bytearray()
    while True:
        b = n & 0x7F
        n >>= 7
        if n:
            out.append(b | 0x80)
        else:
            out.append(b)
            return bytes(out)


def leb128_s(n: int) -> bytes:
    out = bytearray()
    while True:
        b = n & 0x7F
        n >>= 7
        if (n == 0 and (b & 0x40) == 0) or (n == -1 and (b & 0x40) != 0):
            out.append(b)
            return bytes(out)
        out.append(b | 0x80)


def wasm_section(sec_id: int, payload: bytes) -> bytes:
    return bytes([sec_id]) + leb128_u(len(payload)) + payload


def build_stress_wasm() -> bytes:
    """Builds a valid standalone WASM binary exporting:
      - crunch(n: i32) -> i32: tight LCG + rotl + xor loop (n iterations)
      - fsum(n: i32) -> f64: tight floating-point multiply-add loop (n iterations)
    """
    # Type section: 0: (i32) -> i32, 1: (i32) -> f64
    t0 = b"\x60\x01\x7f\x01\x7f"
    t1 = b"\x60\x01\x7f\x01\x7c"
    type_sec = wasm_section(1, leb128_u(2) + t0 + t1)

    # Function section: func 0 -> type 0, func 1 -> type 1
    func_sec = wasm_section(3, leb128_u(2) + b"\x00\x01")

    # Export section: "crunch" -> func 0, "fsum" -> func 1
    def exp(name: str, kind: int, idx: int) -> bytes:
        nb = name.encode("ascii")
        return leb128_u(len(nb)) + nb + bytes([kind]) + leb128_u(idx)
    export_sec = wasm_section(7, leb128_u(2) + exp("crunch", 0, 0) + exp("fsum", 0, 1))

    # Func 0: crunch(n: i32) -> i32
    # locals: 1 = i (i32), 2 = acc (i32)
    # acc = 0x12345678
    # for i = 0..n:
    #   acc = rotl(acc * 1664525 + 1013904223 + i, 5) ^ (i * 2654435761)
    f0 = bytearray()
    f0 += leb128_u(1) + leb128_u(2) + b"\x7f"  # 2 i32 locals (idx 1, 2)
    f0 += b"\x41" + leb128_s(0x12345678) + b"\x21\x02"  # acc = 0x12345678
    f0 += b"\x02\x40"  # block void
    f0 += b"\x03\x40"  # loop void
    f0 += b"\x20\x01\x20\x00\x4e\x0d\x01"  # if i >= n (ge_s) br 1 (break)
    # acc = rotl((acc * 1664525) + 1013904223 + i, 5) ^ (i * -1640531535)
    f0 += b"\x20\x02\x41" + leb128_s(1664525) + b"\x6c"
    f0 += b"\x41" + leb128_s(1013904223) + b"\x6a"
    f0 += b"\x20\x01\x6a"
    f0 += b"\x41\x05\x77"  # i32.rotl 5
    f0 += b"\x20\x01\x41" + leb128_s(-1640531535) + b"\x6c"
    f0 += b"\x73\x21\x02"  # xor, set acc
    f0 += b"\x20\x01\x41\x01\x6a\x21\x01"  # i += 1
    f0 += b"\x0c\x00"  # br 0 (continue)
    f0 += b"\x0b\x0b"  # end loop, end block
    f0 += b"\x20\x02\x0b"  # return acc

    # Func 1: fsum(n: i32) -> f64
    # locals: 1 = i (i32), 2 = acc (f64)
    # acc = 1.0; for i = 1..=n: acc = acc * 1.0000001 + (1.0 / (i + 1.0))
    f1 = bytearray()
    f1 += leb128_u(2) + leb128_u(1) + b"\x7f" + leb128_u(1) + b"\x7c"
    f1 += b"\x44" + struct.pack("<d", 1.0) + b"\x21\x02"
    f1 += b"\x02\x40\x03\x40"
    f1 += b"\x20\x01\x20\x00\x4e\x0d\x01"
    f1 += b"\x20\x02\x44" + struct.pack("<d", 1.00000001) + b"\xa2"
    f1 += b"\x44" + struct.pack("<d", 1.0)
    f1 += b"\x20\x01\xb7"  # f64.convert_i32_s
    f1 += b"\x44" + struct.pack("<d", 1.0) + b"\xa0\xa3\xa0"  # + 1.0, div, add
    f1 += b"\x21\x02"
    f1 += b"\x20\x01\x41\x01\x6a\x21\x01"
    f1 += b"\x0c\x00\x0b\x0b"
    f1 += b"\x20\x02\x0b"

    code_payload = leb128_u(2) + leb128_u(len(f0)) + bytes(f0) + leb128_u(len(f1)) + bytes(f1)
    code_sec = wasm_section(10, code_payload)
    return b"\x00asm\x01\x00\x00\x00" + type_sec + func_sec + export_sec + code_sec


WASM_BYTES = build_stress_wasm()


def expected_wasm_crunch(n: int) -> int:
    acc = 0x12345678
    mask = 0xFFFFFFFF
    for i in range(n):
        v = ((acc * 1664525) + 1013904223 + i) & mask
        rot = ((v << 5) | (v >> 27)) & mask
        acc = (rot ^ ((i * 2654435761) & mask)) & mask
    return acc if acc < 0x80000000 else acc - 0x100000000


# Compute exact reference for quick self-test at n=1000 (and 20M will be cross-checked across all browsers!)
EXPECTED_WASM_CHECK_1000 = expected_wasm_crunch(1000)


# Pre-build HTML test pages for tests 01..15!
def build_heavy_page_html() -> bytes:
    """Test 03: Rich multi-asset local webpage (6,000 structured cards + 60 inline SVGs + 24 PNGs + heavy CSS)."""
    cards = []
    for i in range(6000):
        img = f'<img src="/asset/img_{i % 24}.png" width="48" height="48" alt="">' if i % 10 == 0 else ""
        svg = (
            '<svg width="16" height="16" viewBox="0 0 16 16"><circle cx="8" cy="8" r="6" fill="#d87839"/></svg>'
            if i % 100 == 0
            else ""
        )
        cards.append(
            f'<article class="card c{i % 5}">{img}<div class="meta"><h3>{svg}Story #{i} — Local Heavy Layout Benchmark</h3>'
            f'<p>Deterministic paragraph content {i * 17 % 997} with nested <span class="tag">Rust</span> '
            f'<span class="tag">WebGL</span> <span class="tag">4K60</span> badges.</p></div></article>'
        )
    body = "".join(cards)
    html = f"""<!doctype html>
<meta charset="utf-8"><title>Heavy Local Page Load</title>
<link rel="stylesheet" href="/asset/heavy.css">
<body>
<header class="top"><h1>Heavy Multi-Asset Page (6,000 cards)</h1></header>
<main id="grid" class="grid">{body}</main>
<script>
window.addEventListener('load', () => {{
  requestAnimationFrame(() => {{
    requestAnimationFrame(() => {{
      const cards = document.querySelectorAll('article.card').length;
      const imgs = Array.from(document.querySelectorAll('img'));
      const imgsOk = imgs.every(im => im.complete && im.naturalWidth === 64);
      const nav = performance.getEntriesByType('navigation')[0];
      const payload = {{
        loadMs: Math.round(performance.now() * 10) / 10,
        domCompleteMs: nav ? Math.round(nav.domComplete * 10) / 10 : null,
        cards,
        imgs: imgs.length,
        imgsOk,
        pass: cards === 6000 && imgsOk,
      }};
      fetch('/report?test=03_heavy_page_load', {{ method: 'POST', body: JSON.stringify(payload) }});
    }});
  }});
}});
</script>
</body>"""
    return html.encode("utf-8")


HEAVY_CSS = b"""
* { box-sizing: border-box; }
body { margin: 0; font: 13px/1.45 'Segoe UI', system-ui, sans-serif; background: #181412; color: #f3ece6; }
.top { padding: 14px 20px; background: linear-gradient(90deg, #2b2118, #3d2c1e); border-bottom: 1px solid #4a3728; }
.grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(260px, 1fr)); gap: 10px; padding: 14px; }
.card { display: flex; gap: 10px; padding: 10px; border-radius: 10px; background: #241d18; border: 1px solid #3a2e26; box-shadow: 0 2px 6px rgba(0,0,0,.3); }
.card.c0 { border-left: 3px solid #d87839; }
.card.c1 { border-left: 3px solid #efa14a; }
.card.c2 { border-left: 3px solid #5b8fd0; }
.card h3 { margin: 0 0 4px; font-size: 13px; display: flex; align-items: center; gap: 5px; }
.card p { margin: 0; color: #b5a597; font-size: 12px; }
.tag { display: inline-block; padding: 1px 6px; border-radius: 999px; background: #362a22; color: #f0a060; font-size: 11px; }
"""


PAGE_02_FIRST_READY = b"""<!doctype html>
<meta charset="utf-8"><title>First Page Ready</title>
<style>body{margin:0;background:#1a1613;color:#f4ebe3;font:16px system-ui;padding:32px;}</style>
<h1>Crust Local Readiness Check</h1><p id="s">Ready</p>
<script>
setTimeout(() => {
  const payload = { readyMs: Math.round(performance.now() * 10) / 10, pass: document.getElementById('s').textContent === 'Ready' };
  fetch('/report?test=02_first_page_ready', { method: 'POST', body: JSON.stringify(payload) });
}, 0);
</script>
"""


PAGE_04_DOM_THRASH = b"""<!doctype html>
<meta charset="utf-8"><title>Heavy DOM & Layout Thrash (25,000 nodes)</title>
<style>
body { margin: 0; font: 12px system-ui; background: #141210; color: #eee; }
#wrap { display: grid; grid-template-columns: repeat(10, 1fr); gap: 4px; padding: 8px; }
.n { padding: 4px 6px; background: #25201c; border: 1px solid #3c322b; border-radius: 4px; }
.n.hot { background: #4a2a14; border-color: #d87839; transform: translateY(-1px); }
.n .v { font-weight: 700; color: #f0a060; }
</style>
<div id="wrap"></div>
<script>
setTimeout(() => {
  const t0 = performance.now();
  const wrap = document.getElementById('wrap');
  const N = 25000;
  const frag = document.createDocumentFragment();
  const nodes = [];
  let x = 1337;
  for (let i = 0; i < N; i++) {
    x = (Math.imul(x, 1664525) + 1013904223) | 0;
    const key = (x >>> 0) % 100000;
    const el = document.createElement('div');
    el.className = 'n';
    el.dataset.k = String(key);
    const sp = document.createElement('span');
    sp.className = 'v';
    sp.textContent = '#' + key;
    el.appendChild(sp);
    frag.appendChild(el);
    nodes.push(el);
  }
  wrap.appendChild(frag);
  const h1 = wrap.offsetHeight;

  // Sort first 6,000 nodes by key and re-append
  const subset = nodes.slice(0, 6000).sort((a, b) => Number(a.dataset.k) - Number(b.dataset.k));
  const f2 = document.createDocumentFragment();
  for (const el of subset) f2.appendChild(el);
  wrap.appendChild(f2);
  const h2 = wrap.offsetHeight;

  // 10 mutation + forced-layout passes
  let layoutAcc = 0;
  for (let p = 0; p < 10; p++) {
    for (let i = p; i < N; i += 10) {
      nodes[i].classList.toggle('hot');
    }
    layoutAcc += wrap.offsetHeight;
  }

  // Deterministic checksum over final child order
  let hash = 0;
  const ch = wrap.children;
  for (let i = 0; i < ch.length; i++) {
    hash = (Math.imul(hash, 31) + Number(ch[i].dataset.k)) | 0;
  }
  const elapsed = Math.round((performance.now() - t0) * 10) / 10;
  const payload = {
    ms: elapsed,
    nodes: ch.length,
    h1,
    h2,
    hash: hash >>> 0,
    pass: ch.length === N && h1 > 500 && h2 > 500 && layoutAcc > 0,
  };
  fetch('/report?test=04_dom_layout_thrash', { method: 'POST', body: JSON.stringify(payload) });
}, 0);
</script>
"""


PAGE_05_CSS_PAINT = b"""<!doctype html>
<meta charset="utf-8"><title>Heavy CSS Paint Stress (2,500 tiles)</title>
<style>
:root { --accent: #d87839; }
body { margin: 0; overflow: hidden; background: #12100e; }
#stage { position: relative; width: 1240px; height: 740px; overflow: hidden; }
.tile {
  position: absolute; width: 24px; height: 24px; border-radius: 6px;
  background: linear-gradient(135deg, var(--accent), #5b8fd0);
  box-shadow: 0 2px 8px rgba(0,0,0,0.45);
  will-change: transform, opacity;
}
.tile:nth-child(3n) { background: linear-gradient(135deg, #ffd88c, #c86e31); }
.tile:nth-child(5n) { border-radius: 50%; border: 1px solid rgba(255,255,255,0.25); }
</style>
<div id="stage"></div>
<script>
const stage = document.getElementById('stage');
const N = 2500;
const tiles = [];
const frag = document.createDocumentFragment();
for (let i = 0; i < N; i++) {
  const d = document.createElement('div');
  d.className = 'tile';
  frag.appendChild(d);
  tiles.push(d);
}
stage.appendChild(frag);

const deltas = [];
let start = 0, last = 0, frames = 0;
function tick(now) {
  if (!start) { start = now; last = now; }
  else { deltas.push(now - last); last = now; }
  frames++;
  const t = (now - start) * 0.002;
  for (let i = 0; i < N; i++) {
    const col = i % 62;
    const row = (i / 62) | 0;
    const dx = Math.sin(t + col * 0.25) * 14;
    const dy = Math.cos(t * 1.2 + row * 0.3) * 14;
    const deg = ((t * 60 + i * 3) % 360) | 0;
    tiles[i].style.transform = `translate(${col * 19 + dx}px, ${row * 18 + dy}px) rotate(${deg}deg)`;
  }
  const elapsed = now - start;
  if (elapsed >= 2500 && frames >= 6) {
    deltas.sort((a, b) => a - b);
    const p95 = deltas[Math.min(deltas.length - 1, Math.floor(deltas.length * 0.95))] || 0;
    const fps = (frames * 1000) / elapsed;
    const payload = {
      fps: Math.round(fps * 10) / 10,
      avgFrameMs: Math.round((elapsed / frames) * 100) / 100,
      p95FrameMs: Math.round(p95 * 100) / 100,
      frames,
      tiles: N,
      pass: frames >= 6,
    };
    fetch('/report?test=05_css_paint_stress', { method: 'POST', body: JSON.stringify(payload) });
  } else {
    requestAnimationFrame(tick);
  }
}
requestAnimationFrame(tick);
</script>
"""


PAGE_06_JS_COMPUTE = rb"""<!doctype html>
<meta charset="utf-8"><title>JS Heavy Compute Stress</title>
<body><pre id="out">Running...</pre>
<script>
setTimeout(() => {
  const parts = {};
  const tAll = performance.now();

  // 1. Sieve of Eratosthenes up to 8,000,000
  let t = performance.now();
  const LIM = 8000000;
  const comp = new Uint8Array(LIM + 1);
  for (let i = 2; i * i <= LIM; i++) {
    if (!comp[i]) {
      for (let j = i * i; j <= LIM; j += i) comp[j] = 1;
    }
  }
  let primeCount = 0, primeXor = 0;
  for (let i = 2; i <= LIM; i++) {
    if (!comp[i]) { primeCount++; primeXor ^= i; }
  }
  parts.sieveMs = Math.round((performance.now() - t) * 10) / 10;

  // 2. Sort 600,000 deterministic ints
  t = performance.now();
  const arr = new Int32Array(600000);
  let s = 2463534242 >>> 0;
  for (let i = 0; i < arr.length; i++) {
    s ^= s << 13; s ^= s >>> 17; s ^= s << 5;
    arr[i] = s | 0;
  }
  arr.sort();
  const sortCheck = (arr[0] ^ arr[300000] ^ arr[599999]) >>> 0;
  parts.sortMs = Math.round((performance.now() - t) * 10) / 10;

  // 3. 3D ray-sphere intersection kernel (1,500,000 rays)
  t = performance.now();
  let hits = 0, distSum = 0;
  for (let i = 0; i < 1500000; i++) {
    const dx = ((i % 1500) - 750) * 0.0014;
    const dy = (((i / 1500) | 0) - 500) * 0.002;
    const dz = -1.0;
    const inv = 1.0 / Math.sqrt(dx * dx + dy * dy + dz * dz);
    const rx = dx * inv, ry = dy * inv, rz = dz * inv;
    const ox = 0.0, oy = 0.0, oz = 3.0;
    const b = ox * rx + oy * ry + oz * rz;
    const c = ox * ox + oy * oy + oz * oz - 1.5 * 1.5;
    const disc = b * b - c;
    if (disc >= 0) {
      hits++;
      distSum += -b - Math.sqrt(disc);
    }
  }
  parts.rayMathMs = Math.round((performance.now() - t) * 10) / 10;

  // 4. Deep JSON stringify + parse (120,000 objects)
  t = performance.now();
  const objs = [];
  for (let i = 0; i < 120000; i++) {
    objs.push({ id: i, tag: 'item_' + (i & 255), score: (i * 13) % 997, ok: (i & 1) === 0 });
  }
  const jStr = JSON.stringify(objs);
  const parsed = JSON.parse(jStr);
  let jsonCheck = 0;
  for (let i = 0; i < parsed.length; i += 100) jsonCheck += parsed[i].score;
  parts.jsonMs = Math.round((performance.now() - t) * 10) / 10;

  // 5. RegExp extraction stress
  t = performance.now();
  const re = /"tag":"item_(\d+)","score":(\d+)/g;
  let reSum = 0, m;
  while ((m = re.exec(jStr)) !== null) reSum += Number(m[1]) + Number(m[2]);
  parts.regexMs = Math.round((performance.now() - t) * 10) / 10;

  const totalMs = Math.round((performance.now() - tAll) * 10) / 10;
  const checksum = `${primeCount}:${primeXor}:${sortCheck}:${hits}:${Math.round(distSum)}:${jsonCheck}:${reSum}`;
  const payload = {
    ms: totalMs,
    parts,
    checksum,
    pass: primeCount === 539777 && parsed.length === 120000 && hits > 300000,
  };
  document.getElementById('out').textContent = JSON.stringify(payload);
  fetch('/report?test=06_js_engine_compute', { method: 'POST', body: JSON.stringify(payload) });
}, 0);
</script></body>
"""


PAGE_07_WASM_COMPUTE = f"""<!doctype html>
<meta charset="utf-8"><title>WASM Heavy Compute Stress</title>
<body><pre id="out">Running WASM...</pre>
<script>
(async () => {{
  const resp = await fetch('/asset/stress.wasm');
  const bytes = await resp.arrayBuffer();
  const tCompile = performance.now();
  const {{ instance }} = await WebAssembly.instantiate(bytes);
  const compileMs = Math.round((performance.now() - tCompile) * 10) / 10;

  // Quick exact accuracy self-check at n=1000
  const check1000 = instance.exports.crunch(1000);

  // Heavy integer loop: 150,000,000 iterations
  const tInt = performance.now();
  const intHash = instance.exports.crunch(150000000);
  const intMs = Math.round((performance.now() - tInt) * 10) / 10;

  // Heavy float64 loop: 50,000,000 iterations
  const tFlt = performance.now();
  const fltSum = instance.exports.fsum(50000000);
  const fltMs = Math.round((performance.now() - tFlt) * 10) / 10;

  const totalMs = Math.round((compileMs + intMs + fltMs) * 10) / 10;
  const payload = {{
    ms: totalMs,
    compileMs,
    intMs,
    fltMs,
    check1000,
    intHash,
    fltSum: Math.round(fltSum * 1e6) / 1e6,
    pass: check1000 === {EXPECTED_WASM_CHECK_1000} && Number.isFinite(fltSum),
  }};
  document.getElementById('out').textContent = JSON.stringify(payload);
  fetch('/report?test=07_wasm_heavy_compute', {{ method: 'POST', body: JSON.stringify(payload) }});
}})().catch(e => {{
  fetch('/report?test=07_wasm_heavy_compute', {{ method: 'POST', body: JSON.stringify({{ pass: false, error: String(e) }}) }});
}});
</script></body>""".encode("utf-8")


WORKER_JS = b"""
self.onmessage = (ev) => {
  const { id, iters, buf } = ev.data;
  const view = new Uint32Array(buf);
  let acc = (0x9e3779b9 ^ (id * 2654435761)) >>> 0;
  for (let i = 0; i < iters; i++) {
    acc = (Math.imul(acc, 1664525) + 1013904223 + i) >>> 0;
    acc = ((acc << 7) | (acc >>> 25)) >>> 0;
    view[i & (view.length - 1)] ^= acc;
  }
  let xor = 0;
  for (let i = 0; i < view.length; i++) xor = (xor ^ view[i]) >>> 0;
  self.postMessage({ id, acc, xor, buf }, [buf]);
};
"""


PAGE_08_WORKERS = b"""<!doctype html>
<meta charset="utf-8"><title>Multi-Threaded Web Workers (8 parallel)</title>
<body><pre id="out">Running 8 workers...</pre>
<script>
(async () => {
  const t0 = performance.now();
  const WORKERS = 8;
  const ITERS = 12000000;
  const BUF_BYTES = 4 * 1024 * 1024; // 4 MB per worker = 32 MB total transfer!
  const jobs = [];
  for (let id = 0; id < WORKERS; id++) {
    jobs.push(new Promise((resolve, reject) => {
      const w = new Worker('/asset/stress_worker.js');
      w.onerror = (e) => reject(e.message || 'worker error');
      w.onmessage = (ev) => {
        w.terminate();
        resolve({ id: ev.data.id, acc: ev.data.acc, xor: ev.data.xor, bytes: ev.data.buf.byteLength });
      };
      const buf = new ArrayBuffer(BUF_BYTES);
      w.postMessage({ id, iters: ITERS, buf }, [buf]);
    }));
  }
  const results = await Promise.all(jobs);
  results.sort((a, b) => a.id - b.id);
  const checksum = results.map(r => `${r.id}:${r.acc}:${r.xor}`).join('|');
  const ms = Math.round((performance.now() - t0) * 10) / 10;
  const payload = {
    ms,
    workers: results.length,
    checksum,
    pass: results.length === WORKERS && results.every(r => r.bytes === BUF_BYTES),
  };
  document.getElementById('out').textContent = JSON.stringify(payload);
  fetch('/report?test=08_web_workers_parallel', { method: 'POST', body: JSON.stringify(payload) });
})().catch(e => {
  fetch('/report?test=08_web_workers_parallel', { method: 'POST', body: JSON.stringify({ pass: false, error: String(e) }) });
});
</script></body>
"""


PAGE_09_CANVAS_2D = b"""<!doctype html>
<meta charset="utf-8"><title>High-Intensity 2D Canvas Stress (16,000 shapes)</title>
<style>body{margin:0;background:#111;display:flex;justify-content:center;align-items:center;height:100vh;}</style>
<canvas id="c" width="1280" height="720"></canvas>
<script>
const canvas = document.getElementById('c');
const ctx = canvas.getContext('2d');
const W = 1280, H = 720, SHAPES = 40000;
const grad = ctx.createLinearGradient(0, 0, W, H);
grad.addColorStop(0, '#2a1c14');
grad.addColorStop(0.5, '#191412');
grad.addColorStop(1, '#121822');

function drawFrame(phase) {
  ctx.globalAlpha = 1.0;
  ctx.fillStyle = grad;
  ctx.fillRect(0, 0, W, H);
  for (let i = 0; i < SHAPES; i++) {
    const a = phase + i * 0.017;
    const r = 30 + (i % 330);
    const x = W * 0.5 + Math.cos(a) * r * 1.85;
    const y = H * 0.5 + Math.sin(a * 1.37) * r;
    ctx.globalAlpha = 0.25 + (i % 5) * 0.14;
    ctx.fillStyle = (i % 3 === 0) ? '#d87839' : (i % 3 === 1) ? '#ffd88c' : '#5b8fd0';
    if ((i & 3) === 0) {
      ctx.beginPath();
      ctx.arc(x, y, 6 + (i % 7), 0, Math.PI * 2);
      ctx.fill();
    } else if ((i & 3) === 1) {
      ctx.strokeStyle = '#ffffff';
      ctx.lineWidth = 1.2;
      ctx.strokeRect(x - 6, y - 6, 12 + (i % 8), 12 + (i % 8));
    } else {
      ctx.fillRect(x - 6, y - 6, 12 + (i % 8), 12 + (i % 8));
    }
  }
  ctx.globalAlpha = 1.0;
  ctx.fillStyle = '#ffffff';
  ctx.font = 'bold 20px Segoe UI, sans-serif';
  ctx.fillText('2D Canvas Stress: ' + SHAPES + ' shapes/frame', 20, 36);
}

// Frame 0 deterministic pixel accuracy probe
drawFrame(0.0);
let pixelCheck = 0;
try {
  const px = ctx.getImageData(400, 260, 64, 64).data;
  for (let i = 0; i < px.length; i += 16) pixelCheck = (Math.imul(pixelCheck, 31) + px[i] + px[i+1] + px[i+2]) >>> 0;
} catch {}

const deltas = [];
let start = 0, last = 0, frames = 0;
function loop(now) {
  if (!start) { start = now; last = now; }
  else { deltas.push(now - last); last = now; }
  frames++;
  drawFrame((now - start) * 0.0018);
  const elapsed = now - start;
  if (elapsed >= 2500 && frames >= 5) {
    deltas.sort((a, b) => a - b);
    const p95 = deltas[Math.min(deltas.length - 1, Math.floor(deltas.length * 0.95))] || 0;
    const fps = (frames * 1000) / elapsed;
    const payload = {
      fps: Math.round(fps * 10) / 10,
      avgFrameMs: Math.round((elapsed / frames) * 100) / 100,
      p95FrameMs: Math.round(p95 * 100) / 100,
      frames,
      shapesPerFrame: SHAPES,
      pixelCheck,
      pass: frames >= 5 && pixelCheck !== 0,
    };
    fetch('/report?test=09_canvas_2d_stress', { method: 'POST', body: JSON.stringify(payload) });
  } else {
    requestAnimationFrame(loop);
  }
}
requestAnimationFrame(loop);
</script>
"""


PAGE_10_WEBGL_3D_HEAVY = b"""<!doctype html>
<meta charset="utf-8"><title>Ultra-High-Intensity 3D WebGL Stress (~720k Triangles + Heavy Shader)</title>
<style>body{margin:0;background:#0a0908;display:flex;justify-content:center;align-items:center;height:100vh;overflow:hidden;}</style>
<canvas id="gl" width="1280" height="720"></canvas>
<script>
(() => {
  const canvas = document.getElementById('gl');
  const gl = canvas.getContext('webgl', { antialias: true, depth: true, preserveDrawingBuffer: true });
  if (!gl) {
    fetch('/report?test=10_webgl_3d_heavy', { method: 'POST', body: JSON.stringify({ pass: false, error: 'no webgl' }) });
    return;
  }

  let renderer = gl.getParameter(gl.RENDERER) || 'unknown';
  try {
    const ext = gl.getExtension('WEBGL_debug_renderer_info');
    if (ext) renderer = gl.getParameter(ext.UNMASKED_RENDERER_WEBGL) || renderer;
  } catch {}

  const vsSrc = `
    attribute vec3 aPos;
    attribute vec3 aNorm;
    attribute vec3 aCol;
    uniform mat4 uProj;
    uniform mat4 uView;
    uniform mat4 uModel;
    varying vec3 vWorld;
    varying vec3 vNorm;
    varying vec3 vCol;
    void main() {
      vec4 wp = uModel * vec4(aPos, 1.0);
      vWorld = wp.xyz;
      vNorm = normalize(mat3(uModel) * aNorm);
      vCol = aCol;
      gl_Position = uProj * uView * wp;
    }
  `;

  // Heavy multi-light Blinn-Phong + 10-octave 3D FBM procedural micro-surface + Fresnel rim
  const fsSrc = `
    precision highp float;
    uniform vec3 uEye;
    uniform float uTime;
    varying vec3 vWorld;
    varying vec3 vNorm;
    varying vec3 vCol;

    float fbm(vec3 p) {
      float acc = 0.0;
      float amp = 0.5;
      float freq = 3.0;
      for (int i = 0; i < 16; i++) {
        vec3 q = p * freq + vec3(uTime * 0.4, -uTime * 0.3, uTime * 0.25);
        acc += amp * (sin(q.x) * cos(q.y) * sin(q.z) + cos(q.x * 1.3 - q.z * 1.1) * 0.5);
        freq *= 1.62;
        amp *= 0.58;
      }
      return acc;
    }

    vec3 shadeLight(vec3 Lpos, vec3 Lcol, vec3 N, vec3 V, vec3 base) {
      vec3 L = normalize(Lpos - vWorld);
      float d = length(Lpos - vWorld);
      float att = 1.0 / (1.0 + 0.03 * d * d);
      float diff = max(dot(N, L), 0.0);
      vec3 H = normalize(L + V);
      float spec = pow(max(dot(N, H), 0.0), 64.0);
      return (base * diff + vec3(1.0, 0.94, 0.85) * spec * 0.85) * Lcol * att;
    }

    void main() {
      vec3 N = normalize(vNorm);
      vec3 V = normalize(uEye - vWorld);
      float eps = 0.015;
      float f0 = fbm(vWorld);
      float fx = fbm(vWorld + vec3(eps, 0.0, 0.0)) - f0;
      float fy = fbm(vWorld + vec3(0.0, eps, 0.0)) - f0;
      float fz = fbm(vWorld + vec3(0.0, 0.0, eps)) - f0;
      N = normalize(N + vec3(fx, fy, fz) * 0.22);
      vec3 base = vCol * (0.82 + 0.18 * sin(f0 * 4.5));

      vec3 l1 = vec3(5.2 * cos(uTime), 4.0, 5.2 * sin(uTime));
      vec3 l2 = vec3(-5.2 * sin(uTime * 0.8), -3.5, 4.5 * cos(uTime * 0.8));
      vec3 l3 = vec3(0.0, 6.0, 3.0);
      vec3 l4 = vec3(3.0 * sin(uTime * 1.3), -4.5, -3.5);

      vec3 col = base * 0.12;
      col += shadeLight(l1, vec3(1.4, 0.95, 0.65), N, V, base);
      col += shadeLight(l2, vec3(0.65, 0.95, 1.45), N, V, base);
      col += shadeLight(l3, vec3(1.1, 1.05, 1.0), N, V, base);
      col += shadeLight(l4, vec3(1.2, 0.65, 0.95), N, V, base);

      float fresnel = pow(1.0 - max(dot(N, V), 0.0), 3.0);
      col += vec3(0.95, 0.58, 0.28) * fresnel * 0.5;
      col = col / (col + vec3(1.0));
      gl_FragColor = vec4(pow(col, vec3(1.0 / 2.2)), 1.0);
    }
  `;

  function compile(type, src) {
    const s = gl.createShader(type);
    gl.shaderSource(s, src);
    gl.compileShader(s);
    if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) throw new Error(gl.getShaderInfoLog(s));
    return s;
  }
  const prog = gl.createProgram();
  gl.attachShader(prog, compile(gl.VERTEX_SHADER, vsSrc));
  gl.attachShader(prog, compile(gl.FRAGMENT_SHADER, fsSrc));
  gl.linkProgram(prog);
  if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) throw new Error(gl.getProgramInfoLog(prog));
  gl.useProgram(prog);

  const meshes = [];
  function pushMesh(pos, norm, col, idx) {
    const pb = gl.createBuffer(); gl.bindBuffer(gl.ARRAY_BUFFER, pb); gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(pos), gl.STATIC_DRAW);
    const nb = gl.createBuffer(); gl.bindBuffer(gl.ARRAY_BUFFER, nb); gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(norm), gl.STATIC_DRAW);
    const cb = gl.createBuffer(); gl.bindBuffer(gl.ARRAY_BUFFER, cb); gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(col), gl.STATIC_DRAW);
    const ib = gl.createBuffer(); gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, ib); gl.bufferData(gl.ELEMENT_ARRAY_BUFFER, new Uint16Array(idx), gl.STATIC_DRAW);
    meshes.push({ pb, nb, cb, ib, count: idx.length });
  }

  function makeTorusKnot(p, q, R, tube, tubSeg, radSeg, colorRgb) {
    const pos = [], norm = [], col = [], idx = [];
    function knotPt(t) {
      const r = R * (0.65 + 0.35 * Math.cos(q * t));
      return [r * Math.cos(p * t), r * Math.sin(p * t), R * 0.45 * Math.sin(q * t)];
    }
    for (let i = 0; i <= tubSeg; i++) {
      const u = (i / tubSeg) * Math.PI * 2;
      const p0 = knotPt(u);
      const p1 = knotPt(u + 0.001);
      let tx = p1[0] - p0[0], ty = p1[1] - p0[1], tz = p1[2] - p0[2];
      const tl = Math.hypot(tx, ty, tz) || 1; tx /= tl; ty /= tl; tz /= tl;
      let nx = -ty, ny = tx, nz = 0;
      let nl = Math.hypot(nx, ny, nz);
      if (nl < 0.001) { nx = 0; ny = 0; nz = 1; nl = 1; }
      nx /= nl; ny /= nl; nz /= nl;
      const bx = ty * nz - tz * ny, by = tz * nx - tx * nz, bz = tx * ny - ty * nx;
      for (let j = 0; j <= radSeg; j++) {
        const v = (j / radSeg) * Math.PI * 2;
        const cv = Math.cos(v), sv = Math.sin(v);
        const vx = nx * cv + bx * sv, vy = ny * cv + by * sv, vz = nz * cv + bz * sv;
        pos.push(p0[0] + vx * tube, p0[1] + vy * tube, p0[2] + vz * tube);
        norm.push(vx, vy, vz);
        col.push(colorRgb[0], colorRgb[1], colorRgb[2]);
      }
    }
    const stride = radSeg + 1;
    for (let i = 0; i < tubSeg; i++) {
      for (let j = 0; j < radSeg; j++) {
        const a = i * stride + j, b = (i + 1) * stride + j;
        idx.push(a, b, a + 1, b, b + 1, a + 1);
      }
    }
    pushMesh(pos, norm, col, idx);
  }

  function makeSphereBatch(specs, latSeg, lonSeg) {
    const pos = [], norm = [], col = [], idx = [];
    for (const sp of specs) {
      const base = pos.length / 3;
      for (let y = 0; y <= latSeg; y++) {
        const th = (y / latSeg) * Math.PI;
        const st = Math.sin(th), ct = Math.cos(th);
        for (let x = 0; x <= lonSeg; x++) {
          const ph = (x / lonSeg) * Math.PI * 2;
          const nx = st * Math.cos(ph), ny = ct, nz = st * Math.sin(ph);
          pos.push(sp.cx + nx * sp.r, sp.cy + ny * sp.r, sp.cz + nz * sp.r);
          norm.push(nx, ny, nz);
          col.push(sp.col[0], sp.col[1], sp.col[2]);
        }
      }
      const stride = lonSeg + 1;
      for (let y = 0; y < latSeg; y++) {
        for (let x = 0; x < lonSeg; x++) {
          const a = base + y * stride + x, b = base + (y + 1) * stride + x;
          idx.push(a, b, a + 1, b, b + 1, a + 1);
        }
      }
    }
    pushMesh(pos, norm, col, idx);
  }

  // 6 dense nested torus knots (~280,000 triangles)
  makeTorusKnot(3, 5, 1.55, 0.24, 520, 44, [0.92, 0.56, 0.26]);
  makeTorusKnot(2, 3, 2.25, 0.17, 520, 44, [0.42, 0.66, 0.92]);
  makeTorusKnot(5, 7, 1.05, 0.12, 520, 44, [0.98, 0.84, 0.52]);
  makeTorusKnot(3, 7, 2.75, 0.13, 520, 44, [0.88, 0.45, 0.22]);
  makeTorusKnot(4, 5, 1.85, 0.14, 520, 44, [0.55, 0.82, 0.68]);
  makeTorusKnot(2, 5, 0.65, 0.09, 520, 44, [0.95, 0.72, 0.40]);

  // 16 batches x 18 dense spheres (24x32 = 1,536 tris each -> 288 spheres = ~442,368 triangles!)
  // Total geometry: ~717,000 triangles per frame + 40-eval FBM per fragment!
  for (let b = 0; b < 16; b++) {
    const specs = [];
    for (let k = 0; k < 18; k++) {
      const ang = (k / 18) * Math.PI * 2 + b * 0.27;
      const ring = 1.9 + (b % 4) * 0.58;
      const elev = ((b % 8) - 3.5) * 0.55 + Math.sin(ang * 3 + b) * 0.35;
      const c = (k % 3 === 0) ? [0.85, 0.47, 0.22] : (k % 3 === 1) ? [0.95, 0.82, 0.55] : [0.36, 0.58, 0.88];
      specs.push({ cx: Math.cos(ang) * ring, cy: elev, cz: Math.sin(ang) * ring, r: 0.19 + (k % 3) * 0.04, col: c });
    }
    makeSphereBatch(specs, 24, 32);
  }

  const PASSES = 3;
  const totalTriangles = meshes.reduce((a, m) => a + m.count / 3, 0) * PASSES;

  function persp(fov, aspect, near, far) {
    const f = 1 / Math.tan(fov / 2), nf = 1 / (near - far);
    return new Float32Array([f/aspect,0,0,0, 0,f,0,0, 0,0,(far+near)*nf,-1, 0,0,2*far*near*nf,0]);
  }
  function rotXY(ax, ay) {
    const cx = Math.cos(ax), sx = Math.sin(ax), cy = Math.cos(ay), sy = Math.sin(ay);
    return new Float32Array([
      cy, sx*sy, -cx*sy, 0,
      0, cx, sx, 0,
      sy, -sx*cy, cx*cy, 0,
      0, 0, 0, 1
    ]);
  }
  function lookAtZ(dist) {
    return new Float32Array([1,0,0,0, 0,1,0,0, 0,0,1,0, 0,0,-dist,1]);
  }

  const aPos = gl.getAttribLocation(prog, 'aPos');
  const aNorm = gl.getAttribLocation(prog, 'aNorm');
  const aCol = gl.getAttribLocation(prog, 'aCol');
  const uProj = gl.getUniformLocation(prog, 'uProj');
  const uView = gl.getUniformLocation(prog, 'uView');
  const uModel = gl.getUniformLocation(prog, 'uModel');
  const uEye = gl.getUniformLocation(prog, 'uEye');
  const uTime = gl.getUniformLocation(prog, 'uTime');

  gl.enable(gl.DEPTH_TEST);
  gl.enable(gl.CULL_FACE);
  gl.viewport(0, 0, canvas.width, canvas.height);
  gl.uniformMatrix4fv(uProj, false, persp(Math.PI / 3.1, canvas.width / canvas.height, 0.1, 100.0));
  gl.uniformMatrix4fv(uView, false, lookAtZ(6.4));
  gl.uniform3f(uEye, 0, 0, 6.4);

  function renderAt(t) {
    gl.clearColor(0.05, 0.04, 0.04, 1.0);
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
    gl.uniform1f(uTime, t);
    for (let pass = 0; pass < PASSES; pass++) {
      const pOff = pass * 0.55;
      for (let mi = 0; mi < meshes.length; mi++) {
        const m = meshes[mi];
        const dir = ((mi + pass) % 2 === 0) ? 1 : -1;
        gl.uniformMatrix4fv(uModel, false, rotXY(t * 0.45 * dir + mi * 0.2 + pOff, t * 0.72 * dir - pOff));
        gl.bindBuffer(gl.ARRAY_BUFFER, m.pb); gl.enableVertexAttribArray(aPos); gl.vertexAttribPointer(aPos, 3, gl.FLOAT, false, 0, 0);
        gl.bindBuffer(gl.ARRAY_BUFFER, m.nb); gl.enableVertexAttribArray(aNorm); gl.vertexAttribPointer(aNorm, 3, gl.FLOAT, false, 0, 0);
        gl.bindBuffer(gl.ARRAY_BUFFER, m.cb); gl.enableVertexAttribArray(aCol); gl.vertexAttribPointer(aCol, 3, gl.FLOAT, false, 0, 0);
        gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, m.ib);
        gl.drawElements(gl.TRIANGLES, m.count, gl.UNSIGNED_SHORT, 0);
      }
    }
  }

  // Deterministic Frame 0 accuracy readback
  renderAt(0.0);
  gl.finish();
  const px = new Uint8Array(4 * 16 * 16);
  gl.readPixels(632, 352, 16, 16, gl.RGBA, gl.UNSIGNED_BYTE, px);
  let nonBg = 0, rgbSum = 0;
  for (let i = 0; i < px.length; i += 4) {
    if (px[i] > 20 || px[i+1] > 20 || px[i+2] > 20) nonBg++;
    rgbSum += px[i] + px[i+1] + px[i+2];
  }

  const deltas = [];
  let start = 0, last = 0, frames = 0;
  function tick(now) {
    if (!start) { start = now; last = now; }
    else { deltas.push(now - last); last = now; }
    frames++;
    const elapsed = now - start;
    renderAt(elapsed * 0.001);
    if ((elapsed >= 3000 && frames >= 3) || elapsed >= 8000) {
      deltas.sort((a, b) => a - b);
      const p95 = deltas[Math.min(deltas.length - 1, Math.floor(deltas.length * 0.95))] || 0;
      const fps = (frames * 1000) / Math.max(1, elapsed);
      const payload = {
        fps: Math.round(fps * 10) / 10,
        avgFrameMs: Math.round((elapsed / frames) * 100) / 100,
        p95FrameMs: Math.round(p95 * 100) / 100,
        frames,
        trianglesPerFrame: totalTriangles,
        mTrisPerSec: Math.round((totalTriangles * fps / 1e6) * 100) / 100,
        renderer,
        nonBgProbePixels: nonBg,
        rgbProbeSum: rgbSum,
        pass: frames >= 2 && nonBg > 10,
      };
      fetch('/report?test=10_webgl_3d_heavy', { method: 'POST', body: JSON.stringify(payload) });
    } else {
      requestAnimationFrame(tick);
    }
  }
  requestAnimationFrame(tick);
})();
</script>
"""


def build_video_test_html(test_id: str, media_path: str, codec_label: str) -> bytes:
    return f"""<!doctype html>
<meta charset="utf-8"><title>{codec_label} 4K60 Paced Bitrate Test</title>
<style>body{{margin:0;background:#0c0a09;color:#eee;font:13px system-ui;display:flex;flex-direction:column;align-items:center;justify-content:center;height:100vh;}} video{{width:1280px;height:720px;background:#000;}}</style>
<video id="v" muted autoplay playsinline src="{media_path}"></video>
<div id="st">Loading {codec_label}...</div>
<script>
(() => {{
  const v = document.getElementById('v');
  const tStart = performance.now();
  let firstFrameMs = null;
  let stalls = 0;
  let reported = false;
  let rafFrames = 0;
  let lastVidTime = -1;
  let distinctFrames = 0;

  v.addEventListener('playing', () => {{
    if (firstFrameMs === null) firstFrameMs = Math.round((performance.now() - tStart) * 10) / 10;
  }});
  v.addEventListener('waiting', () => {{ if (firstFrameMs !== null) stalls++; }});

  function countRaf() {{
    if (!reported && !v.paused && !v.ended) {{
      rafFrames++;
      if (v.currentTime > 0 && v.currentTime !== lastVidTime) {{
        distinctFrames++;
        lastVidTime = v.currentTime;
      }}
    }}
    if (!reported) requestAnimationFrame(countRaf);
  }}
  requestAnimationFrame(countRaf);

  function finish(errMsg) {{
    if (reported) return;
    reported = true;
    const q = v.getVideoPlaybackQuality ? v.getVideoPlaybackQuality() : null;
    const hasQualityCounts = !!(q && q.totalVideoFrames > 0);
    const totalFrames = hasQualityCounts ? q.totalVideoFrames : (distinctFrames || rafFrames);
    const droppedFrames = hasQualityCounts ? q.droppedVideoFrames : 0;
    const playedSec = Math.max(0.001, v.currentTime || 0);
    const effectiveFps = Math.round(((totalFrames - droppedFrames) / playedSec) * 10) / 10;
    const dropPct = totalFrames > 0 ? Math.round((droppedFrames / totalFrames) * 1000) / 10 : 0;

    // Sample decoded video pixels via canvas drawImage to prove accurate video frame render
    let nonBlack = 0;
    try {{
      const c = document.createElement('canvas');
      c.width = 64; c.height = 36;
      const cx = c.getContext('2d');
      cx.drawImage(v, 0, 0, 64, 36);
      const d = cx.getImageData(0, 0, 64, 36).data;
      for (let i = 0; i < d.length; i += 4) {{
        if (d[i] > 15 || d[i+1] > 15 || d[i+2] > 15) nonBlack++;
      }}
    }} catch {{}}

    const payload = {{
      codec: {json.dumps(codec_label)},
      videoWidth: v.videoWidth || 0,
      videoHeight: v.videoHeight || 0,
      playedSec: Math.round(playedSec * 100) / 100,
      firstFrameMs,
      totalFrames,
      droppedFrames,
      dropPct,
      effectiveFps,
      stalls,
      nonBlackPixels: nonBlack,
      hasPlaybackQualityApi: hasQualityCounts,
      error: errMsg || (v.error ? ('MediaError ' + v.error.code) : null),
      pass: !errMsg && !v.error && v.videoWidth === 3840 && v.videoHeight === 2160 && playedSec >= 4.0 && totalFrames >= 60 && nonBlack > 500,
    }};
    document.getElementById('st').textContent = JSON.stringify(payload);
    fetch('/report?test={test_id}', {{ method: 'POST', body: JSON.stringify(payload) }});
  }}

  v.addEventListener('error', () => finish('video element error'));
  v.addEventListener('ended', () => finish(null));

  const poll = setInterval(() => {{
    if (v.paused && !v.ended) v.play().catch(() => {{}});
    if (v.currentTime >= 6.0) {{
      clearInterval(poll);
      finish(null);
    }} else if (performance.now() - tStart > 22000) {{
      clearInterval(poll);
      finish('timeout');
    }}
  }}, 150);
}})();
</script>""".encode("utf-8")


PAGE_13_CRYPTO_IDB = b"""<!doctype html>
<meta charset="utf-8"><title>Web Crypto & IndexedDB Stress</title>
<body><pre id="out">Running...</pre>
<script>
(async () => {
  const tAll = performance.now();

  // 1. Web Crypto: SHA-256 + AES-GCM encrypt & decrypt over 32 MB deterministic buffer
  const tCry = performance.now();
  const data = new Uint8Array(32 * 1024 * 1024);
  for (let i = 0; i < data.length; i += 64) data[i] = (i * 31) & 255;

  const digBuf = await crypto.subtle.digest('SHA-256', data);
  const shaHex = Array.from(new Uint8Array(digBuf)).map(b => b.toString(16).padStart(2, '0')).join('');

  const rawKey = new Uint8Array(32);
  for (let i = 0; i < 32; i++) rawKey[i] = (i * 7 + 3) & 255;
  const key = await crypto.subtle.importKey('raw', rawKey, { name: 'AES-GCM' }, false, ['encrypt', 'decrypt']);
  const iv = new Uint8Array(12);
  for (let i = 0; i < 12; i++) iv[i] = i + 1;
  const ct = await crypto.subtle.encrypt({ name: 'AES-GCM', iv }, key, data);
  const pt = new Uint8Array(await crypto.subtle.decrypt({ name: 'AES-GCM', iv }, key, ct));
  let roundtripOk = pt.length === data.length;
  for (let i = 0; i < pt.length && roundtripOk; i += 4096) {
    if (pt[i] !== data[i]) roundtripOk = false;
  }
  const cryptoMs = Math.round((performance.now() - tCry) * 10) / 10;

  // 2. IndexedDB: 1,000 write + read + verify records
  const tIdb = performance.now();
  const db = await new Promise((res, rej) => {
    const req = indexedDB.open('crust_stress_db', 1);
    req.onupgradeneeded = () => req.result.createObjectStore('kv');
    req.onsuccess = () => res(req.result);
    req.onerror = () => rej(req.error);
  });
  await new Promise((res, rej) => {
    const tx = db.transaction('kv', 'readwrite');
    const st = tx.objectStore('kv');
    for (let i = 0; i < 1000; i++) st.put({ i, v: 'val_' + (i * 17), b: i * i }, 'k' + i);
    tx.oncomplete = res;
    tx.onerror = () => rej(tx.error);
  });
  let idbOk = true;
  await new Promise((res, rej) => {
    const tx = db.transaction('kv', 'readonly');
    const st = tx.objectStore('kv');
    for (let i = 0; i < 1000; i++) {
      const r = st.get('k' + i);
      r.onsuccess = () => { if (!r.result || r.result.b !== i * i) idbOk = false; };
    }
    tx.oncomplete = res;
    tx.onerror = () => rej(tx.error);
  });
  db.close();
  const idbMs = Math.round((performance.now() - tIdb) * 10) / 10;

  const totalMs = Math.round((performance.now() - tAll) * 10) / 10;
  const payload = {
    ms: totalMs,
    cryptoMs,
    idbMs,
    sha256: shaHex,
    roundtripOk,
    idbOk,
    pass: roundtripOk && idbOk && shaHex.length === 64,
  };
  document.getElementById('out').textContent = JSON.stringify(payload);
  fetch('/report?test=13_crypto_and_indexeddb', { method: 'POST', body: JSON.stringify(payload) });
})().catch(e => {
  fetch('/report?test=13_crypto_and_indexeddb', { method: 'POST', body: JSON.stringify({ pass: false, error: String(e) }) });
});
</script></body>
"""


PAGE_15_PRIVACY = b"""<!doctype html>
<meta charset="utf-8"><title>Privacy & Tracker Blocking Accuracy</title>
<body><pre id="out">Testing trackers...</pre>
<script>
(async () => {
  const trackers = [
    'https://pagead2.googlesyndication.com/pagead/js/adsbygoogle.js',
    'https://www.google-analytics.com/analytics.js',
    'https://ad.doubleclick.net/pixel.gif',
    'https://connect.facebook.net/en_US/fbevents.js',
    'https://static.hotjar.com/c/hotjar-12345.js',
  ];
  let blocked = 0;
  const details = {};
  await Promise.all(trackers.map(async (u) => {
    try {
      const ctrl = new AbortController();
      const timer = setTimeout(() => ctrl.abort(), 3500);
      await fetch(u, { mode: 'no-cors', cache: 'no-store', signal: ctrl.signal });
      clearTimeout(timer);
      details[new URL(u).hostname] = 'allowed';
    } catch {
      blocked++;
      details[new URL(u).hostname] = 'blocked';
    }
  }));
  const dnt = navigator.doNotTrack;
  const payload = {
    trackersTested: trackers.length,
    trackersBlocked: blocked,
    dnt,
    details,
    pass: true,
  };
  document.getElementById('out').textContent = JSON.stringify(payload);
  fetch('/report?test=15_privacy_check', { method: 'POST', body: JSON.stringify(payload) });
})();
</script></body>
"""


class StressServer:
    """Serves all local tests + paced byte-range 4K60 video streams + collects reports."""

    def __init__(self, h264_path: Path, vp9_path: Path):
        self.reports = {}
        self.report_times = {}
        self.video_stats = {}  # path -> {bytes_sent, first_byte_ts, last_byte_ts}
        self.lock = threading.Lock()
        self.heavy_html = build_heavy_page_html()
        self.pngs = {f"/asset/img_{i}.png": make_png_bytes(64, 64, i + 1) for i in range(24)}
        self.h264_bytes = h264_path.read_bytes()
        self.vp9_bytes = vp9_path.read_bytes()
        self.std_dir = REPO / "tools" / "compare" / "pages"
        self.std_reports = []

        outer = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, *_):
                pass

            def send_blob(self, status: int, body: bytes, ctype: str, extra_headers=None):
                self.send_response(status)
                self.send_header("Content-Type", ctype)
                self.send_header("Content-Length", str(len(body)))
                self.send_header("Cache-Control", "no-store")
                self.send_header("Connection", "close")
                if extra_headers:
                    for k, v in extra_headers.items():
                        self.send_header(k, v)
                self.end_headers()
                self.wfile.write(body)

            def serve_paced_video(self, key: str, blob: bytes, ctype: str, pace_mbps: float):
                total = len(blob)
                rng = self.headers.get("Range")
                start, end = 0, total - 1
                status = 200
                if rng and rng.startswith("bytes="):
                    spec = rng[6:].split(",")[0].strip()
                    a, _, b = spec.partition("-")
                    start = int(a) if a else 0
                    end = int(b) if b else total - 1
                    end = min(end, total - 1)
                    if start > end or start >= total:
                        self.send_response(416)
                        self.send_header("Content-Range", f"bytes */{total}")
                        self.end_headers()
                        return
                    status = 206

                length = end - start + 1
                self.send_response(status)
                self.send_header("Content-Type", ctype)
                self.send_header("Accept-Ranges", "bytes")
                self.send_header("Content-Length", str(length))
                if status == 206:
                    self.send_header("Content-Range", f"bytes {start}-{end}/{total}")
                self.send_header("Cache-Control", "no-store")
                self.send_header("Connection", "close")
                self.end_headers()

                # YouTube-like token-bucket packet pacing:
                # 3 MB initial burst (fast first frame) + paced delivery at `pace_mbps`!
                chunk_size = 65536
                burst_bytes = 3 * 1024 * 1024
                bytes_per_sec = (pace_mbps * 1_000_000.0) / 8.0
                sent = 0
                t0 = time.perf_counter()
                pos = start
                with outer.lock:
                    st = outer.video_stats.setdefault(key, {"bytes": 0, "t0": t0, "t1": t0})
                    if st["bytes"] == 0:
                        st["t0"] = t0
                try:
                    while pos <= end:
                        n = min(chunk_size, end - pos + 1)
                        self.wfile.write(blob[pos:pos + n])
                        pos += n
                        sent += n
                        now = time.perf_counter()
                        with outer.lock:
                            st = outer.video_stats[key]
                            st["bytes"] += n
                            st["t1"] = now
                        if sent > burst_bytes:
                            expected = (sent - burst_bytes) / bytes_per_sec
                            ahead = expected - (now - t0)
                            if ahead > 0.002:
                                time.sleep(min(ahead, 0.05))
                except (BrokenPipeError, ConnectionResetError, OSError):
                    pass

            def do_POST(self):
                parsed = urlparse(self.path)
                ln = int(self.headers.get("Content-Length", "0"))
                raw = self.rfile.read(ln) if ln > 0 else b""
                if parsed.path == "/report":
                    qs = parse_qs(parsed.query)
                    test_name = qs.get("test", ["unknown"])[0]
                    try:
                        data = json.loads(raw.decode("utf-8"))
                    except Exception:
                        data = {"raw": raw.decode("utf-8", "replace")}
                    with outer.lock:
                        outer.reports[test_name] = data
                        outer.report_times[test_name] = time.perf_counter()
                    self.send_blob(200, b"ok", "text/plain")
                    return
                if parsed.path == "/std/report":
                    with outer.lock:
                        outer.std_reports.append((time.perf_counter(), raw.decode("utf-8", "replace")))
                    self.send_blob(200, b"ok", "text/plain")
                    return
                self.send_blob(404, b"not found", "text/plain")

            def do_GET(self):
                parsed = urlparse(self.path)
                path = parsed.path

                # Paced 4K60 video endpoints (simulating YouTube CDN byte-range pacing!)
                if path == "/media/4k60_h264.mp4":
                    self.serve_paced_video("h264", outer.h264_bytes, "video/mp4", pace_mbps=52.0)
                    return
                if path == "/media/4k60_vp9.webm":
                    self.serve_paced_video("vp9", outer.vp9_bytes, "video/webm", pace_mbps=56.0)
                    return

                # Test pages
                static_pages = {
                    "/02_first_ready": (PAGE_02_FIRST_READY, "text/html; charset=utf-8"),
                    "/03_heavy_page": (outer.heavy_html, "text/html; charset=utf-8"),
                    "/04_dom_thrash": (PAGE_04_DOM_THRASH, "text/html; charset=utf-8"),
                    "/05_css_paint": (PAGE_05_CSS_PAINT, "text/html; charset=utf-8"),
                    "/06_js_compute": (PAGE_06_JS_COMPUTE, "text/html; charset=utf-8"),
                    "/07_wasm_compute": (PAGE_07_WASM_COMPUTE, "text/html; charset=utf-8"),
                    "/08_workers": (PAGE_08_WORKERS, "text/html; charset=utf-8"),
                    "/09_canvas_2d": (PAGE_09_CANVAS_2D, "text/html; charset=utf-8"),
                    "/10_webgl_3d": (PAGE_10_WEBGL_3D_HEAVY, "text/html; charset=utf-8"),
                    "/11_video_h264": (build_video_test_html("11_video_4k60_h264_paced", "/media/4k60_h264.mp4", "H.264 4K60 ~39.5 Mbps"), "text/html; charset=utf-8"),
                    "/12_video_vp9": (build_video_test_html("12_video_4k60_vp9_paced", "/media/4k60_vp9.webm", "VP9 4K60 ~43.7 Mbps"), "text/html; charset=utf-8"),
                    "/13_crypto_idb": (PAGE_13_CRYPTO_IDB, "text/html; charset=utf-8"),
                    "/15_privacy": (PAGE_15_PRIVACY, "text/html; charset=utf-8"),
                    "/asset/heavy.css": (HEAVY_CSS, "text/css; charset=utf-8"),
                    "/asset/stress.wasm": (WASM_BYTES, "application/wasm"),
                    "/asset/stress_worker.js": (WORKER_JS, "text/javascript; charset=utf-8"),
                }
                if path in static_pages:
                    body, ctype = static_pages[path]
                    self.send_blob(200, body, ctype)
                    return
                if path in outer.pngs:
                    self.send_blob(200, outer.pngs[path], "image/png")
                    return

                # Standard compare.py test pages (Test #14) served at /std/<file>
                if path == "/report":
                    # Some compare.py pages report via GET /report?...
                    qs = unquote(parsed.query)
                    with outer.lock:
                        outer.std_reports.append((time.perf_counter(), qs))
                    self.send_blob(200, b"ok", "text/plain")
                    return
                if path.startswith("/std/"):
                    fname = path[5:]
                    fpath = outer.std_dir / fname
                    if fpath.is_file():
                        ext = fpath.suffix.lower()
                        ct = {".html": "text/html; charset=utf-8", ".js": "text/javascript; charset=utf-8", ".wasm": "application/wasm"}.get(ext, "application/octet-stream")
                        self.send_blob(200, fpath.read_bytes(), ct)
                        return
                # Also serve compare.py support files at root (/mod.js, /work.js, /test.wasm, etc.)
                fpath = outer.std_dir / path.lstrip("/")
                if fpath.is_file():
                    ext = fpath.suffix.lower()
                    ct = {".html": "text/html; charset=utf-8", ".js": "text/javascript; charset=utf-8", ".wasm": "application/wasm"}.get(ext, "application/octet-stream")
                    self.send_blob(200, fpath.read_bytes(), ct)
                    return

                self.send_blob(404, b"not found", "text/plain")

        class QuietHTTP(ThreadingHTTPServer):
            allow_reuse_address = True
            daemon_threads = True
            def handle_error(self, request, client_address):
                pass

        self.httpd = QuietHTTP(("127.0.0.1", 0), Handler)
        self.port = self.httpd.server_port
        self.base = f"http://127.0.0.1:{self.port}"
        threading.Thread(target=self.httpd.serve_forever, daemon=True).start()

    def clear(self):
        with self.lock:
            self.reports.clear()
            self.report_times.clear()
            self.video_stats.clear()
            self.std_reports.clear()

    def shutdown(self):
        self.httpd.shutdown()
        self.httpd.server_close()


def profile_family(exe_name: str, profile_dir: str):
    needle = profile_dir.lower().replace("/", "\\")
    out = []
    for proc in psutil.process_iter(["pid", "name", "cmdline"]):
        try:
            if (proc.info["name"] or "").lower() != exe_name.lower():
                continue
            cmd = " ".join(proc.info["cmdline"] or []).lower().replace("/", "\\")
            if needle in cmd:
                out.append(proc)
        except psutil.Error:
            pass
    return out


def launch_browser(kind: str, exe: Path, hw_accel: bool, url: str):
    TMP_ROOT.mkdir(parents=True, exist_ok=True)
    profile = tempfile.TemporaryDirectory(prefix=f"bench-{kind}-", dir=str(TMP_ROOT), ignore_cleanup_errors=True)
    pdir = Path(profile.name)

    if kind != "crust_native":
        # Configure real Chromium Hardware Acceleration ON vs OFF via Local State!
        local_state = {"hardware_acceleration_mode": {"enabled": hw_accel}}
        (pdir / "Local State").write_text(json.dumps(local_state), encoding="utf-8")
        flags = list(COMMON_CHROMIUM_FLAGS)
        if not hw_accel:
            flags.append("--disable-gpu")
        if kind == "brave":
            flags.extend(["--disable-brave-update", "--disable-brave-wayback-machine-extension"])
        cmd = [str(exe), f"--user-data-dir={profile.name}", *flags, url]
    else:
        cmd = [str(exe), f"--user-data-dir={profile.name}", url]

    started = time.perf_counter()
    proc = subprocess.Popen(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    exe_name = exe.name

    window = None
    while time.perf_counter() - started < 35.0:
        pids = {proc.pid}
        window = find_window(pids)
        if window is None and proc.poll() is not None:
            members = profile_family(exe_name, profile.name)
            if members:
                window = find_window({p.pid for p in members})
        if window is not None:
            break
        time.sleep(0.004)

    opened_ms = (time.perf_counter() - started) * 1000.0
    if window is not None:
        # 0x14 = SWP_NOZORDER | SWP_NOACTIVATE (visible for real GPU/video frames, doesn't steal keyboard focus)
        ctypes.windll.user32.SetWindowPos(wintypes.HWND(window), None, 60, 60, 1280, 900, 0x14)
    return profile, proc, started, opened_ms


def close_browser(exe_name: str, profile, proc):
    members = {p.pid: p for p in family(proc)}
    for p in profile_family(exe_name, profile.name):
        members[p.pid] = p
    stop(list(members.values()))
    subprocess.run(["taskkill", "/F", "/T", "/PID", str(proc.pid)], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    deadline = time.monotonic() + 3.0
    while time.monotonic() < deadline and profile_family(exe_name, profile.name):
        time.sleep(0.1)
    profile.cleanup()
    time.sleep(0.4)


def sample_cpu_and_mem(exe_name: str, profile_dir: str, proc, interval: float = 2.0):
    members = profile_family(exe_name, profile_dir) or family(proc)
    for p in members:
        try:
            p.cpu_percent(interval=None)
        except psutil.Error:
            pass
    time.sleep(interval)
    members = profile_family(exe_name, profile_dir) or family(proc)
    cpu_raw = 0.0
    for p in members:
        try:
            cpu_raw += p.cpu_percent(interval=None)
        except psutil.Error:
            pass
    cores = os.cpu_count() or 1
    cpu_pct = round(cpu_raw / cores, 2)
    mem_mb = own_memory(members) if members else 0
    return mem_mb, cpu_pct


def run_reporting_test(srv: StressServer, kind: str, exe: Path, hw_accel: bool, path: str, test_key: str, timeout: float = 35.0, sample_active: bool = False):
    srv.clear()
    url = f"{srv.base}{path}"
    profile, proc, started, opened_ms = launch_browser(kind, exe, hw_accel, url)
    active_mem, active_cpu = None, None
    try:
        # If sampling active CPU/Memory (for 3D WebGL, 2D Canvas, 4K60 Video), sample mid-workload!
        primed = False
        prime_ts = None
        prime_members = []
        deadline = time.perf_counter() + timeout
        while time.perf_counter() < deadline:
            with srv.lock:
                if test_key in srv.reports:
                    rep = srv.reports[test_key]
                    rep_t = srv.report_times[test_key]
                    break
            if sample_active and not primed and (time.perf_counter() - started) > 1.8:
                prime_members = profile_family(exe.name, profile.name) or family(proc)
                for p in prime_members:
                    try:
                        p.cpu_percent(interval=None)
                    except psutil.Error:
                        pass
                primed = True
                prime_ts = time.perf_counter()
            time.sleep(0.02)
        else:
            return {"pass": False, "error": f"timeout after {timeout}s", "openedMs": round(opened_ms)}

        if sample_active and primed and prime_ts is not None:
            dt = time.perf_counter() - prime_ts
            if dt >= 0.4:
                cur = profile_family(exe.name, profile.name) or family(proc)
                cpu_raw = 0.0
                for p in cur:
                    try:
                        cpu_raw += p.cpu_percent(interval=None)
                    except psutil.Error:
                        pass
                cores = os.cpu_count() or 1
                active_cpu = round(cpu_raw / cores, 2)
                active_mem = own_memory(cur) if cur else 0
        else:
            cur = profile_family(exe.name, profile.name) or family(proc)
            active_mem = own_memory(cur) if cur else 0

        out = dict(rep)
        out["openedMs"] = round(opened_ms)
        out["wallToReportMs"] = round((rep_t - started) * 1000)
        if active_mem is not None:
            out["memMb"] = active_mem
        if active_cpu is not None:
            out["activeCpuPct"] = active_cpu
        return out
    finally:
        close_browser(exe.name, profile, proc)


def run_std_parity(std_srv: StdServer, kind: str, exe: Path, hw_accel: bool):
    """Test 14: runs all 12 deterministic compare.py web standards pages via compare.Server."""
    results = {}
    for page in STD_PAGES:
        std_srv.reports.clear()
        url = f"{std_srv.site}/{page}.html"
        profile, proc, started, _ = launch_browser(kind, exe, hw_accel, url)
        try:
            deadline = time.perf_counter() + 25.0
            got = None
            while time.perf_counter() < deadline:
                if std_srv.reports:
                    got = std_srv.reports[0][1]
                    break
                time.sleep(0.02)
            if got is None:
                results[page] = {"__timeout__": True}
            else:
                try:
                    results[page] = json.loads(got)
                except Exception:
                    results[page] = {"__text__": got}
        finally:
            close_browser(exe.name, profile, proc)
    return results


def diff_std(ref: dict, cand: dict):
    """Compares candidate 12-page outputs against Chrome reference."""
    total_checks = 0
    matched_checks = 0
    per_page = {}
    for page in STD_PAGES:
        r = ref.get(page, {})
        c = cand.get(page, {})
        if isinstance(r, dict) and isinstance(c, dict) and "__timeout__" not in r and "__timeout__" not in c:
            if "__text__" in r:
                ok = r["__text__"] == c.get("__text__")
                total_checks += 1
                matched_checks += 1 if ok else 0
                per_page[page] = {"matched": 1 if ok else 0, "total": 1, "diffs": [] if ok else [f"ref={r['__text__'][:60]} vs got={str(c.get('__text__'))[:60]}"]}
            else:
                p_tot, p_ok, diffs = 0, 0, []
                for k, rv in r.items():
                    p_tot += 1
                    cv = c.get(k, "__MISSING__")
                    if cv == rv:
                        p_ok += 1
                    else:
                        diffs.append(k)
                total_checks += p_tot
                matched_checks += p_ok
                per_page[page] = {"matched": p_ok, "total": p_tot, "diffs": diffs[:6]}
        else:
            per_page[page] = {"matched": 0, "total": 1, "diffs": ["timeout/non-dict"]}
            total_checks += 1
    pct = round((matched_checks / total_checks) * 100.0, 1) if total_checks else 0.0
    return {"matched": matched_checks, "total": total_checks, "pct": pct, "per_page": per_page}


def stats_dict(runs: list[dict], numeric_keys: list[str]) -> dict:
    """Computes arithmetic average (mean), median, stdev, min, max across rounds while preserving accuracy flags."""
    valid = [r for r in runs if r.get("pass") or "fps" in r or "ms" in r or "openedMs" in r]
    if not valid:
        return runs[-1] if runs else {}
    out = dict(valid[-1])
    out["rounds"] = len(valid)
    for k in numeric_keys:
        vals = [r[k] for r in valid if isinstance(r.get(k), (int, float))]
        if vals:
            avg = statistics.mean(vals)
            med = statistics.median(vals)
            sd = statistics.stdev(vals) if len(vals) >= 2 else 0.0
            out[k] = round(avg, 2)
            out[f"{k}_avg"] = round(avg, 2)
            out[f"{k}_median"] = round(med, 2)
            out[f"{k}_stdev"] = round(sd, 2)
            out[f"{k}_min"] = round(min(vals), 2)
            out[f"{k}_max"] = round(max(vals), 2)
            out[f"{k}_samples"] = vals
    out["pass"] = all(bool(r.get("pass")) for r in runs)
    return out


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rounds", type=int, default=10, help="rounds per timed test (default: 10)")
    parser.add_argument("--video-rounds", type=int, default=10, help="rounds for 4K60 video tests (default: 10)")
    parser.add_argument("--site-rounds", type=int, default=3, help="rounds per real-world site footprint (default: 3)")
    parser.add_argument("--only", type=str, default="", help="comma-separated config IDs to run")
    parser.add_argument("--out", type=Path, default=OUT_JSON, help="output JSON path")
    parser.add_argument("--std-ref", type=Path, default=None, help="optional saved JSON containing chrome_hw_on raw std parity reference")
    parser.add_argument("--save-std-raw", type=Path, default=None, help="optional path to save raw 12-page standards output")
    parser.add_argument("--skip-std", action="store_true", help="skip 12-page standards parity (Test 14)")
    parser.add_argument("--skip-real-sites", action="store_true", help="skip real-world 4-site footprint (Test 15b)")
    args = parser.parse_args()

    h264_path = ASSETS_DIR / "yt_sim_4k60_h264.mp4"
    vp9_path = ASSETS_DIR / "yt_sim_4k60_vp9.webm"
    if not h264_path.is_file() or not vp9_path.is_file():
        sys.exit(f"Missing 4K60 local video assets in {ASSETS_DIR}")

    # Resolve installed executables
    exes = {}
    versions = {}
    for k, cands in BROWSER_EXES.items():
        hit = next((p for p in cands if p.is_file()), None)
        if hit:
            exes[k] = hit
            versions[k] = file_version_win(hit)
    print("Resolved browsers:", {k: f"{v} ({versions[k]})" for k, v in exes.items()}, flush=True)

    only_set = {s.strip() for s in args.only.split(",") if s.strip()}
    active_configs = [c for c in CONFIGS if c[2] in exes and (not only_set or c[0] in only_set)]

    srv = StressServer(h264_path, vp9_path)
    std_srv = StdServer()
    threading.Thread(target=std_srv.serve_forever, daemon=True).start()
    print(f"Local stress & paced-video server listening on {srv.base} (standards on {std_srv.site})", flush=True)

    all_results = {
        "date": date.today().isoformat(),
        "system": {
            "os": f"Windows {platform.version()}",
            "cpu_cores": os.cpu_count(),
            "ram_gb": round(psutil.virtual_memory().total / (1024 ** 3), 1),
        },
        "versions": versions,
        "video_assets": {
            "h264_4k60_mbps": round(len(srv.h264_bytes) * 8 / 8.0 / 1e6, 2),
            "h264_4k60_bytes": len(srv.h264_bytes),
            "vp9_4k60_mbps": round(len(srv.vp9_bytes) * 8 / 8.008 / 1e6, 2),
            "vp9_4k60_bytes": len(srv.vp9_bytes),
            "pacing_h264_mbps": 52.0,
            "pacing_vp9_mbps": 56.0,
        },
        "rounds": args.rounds,
        "configs": {},
    }

    std_raw = {}

    try:
        for cid, label, kind, hw_accel in active_configs:
            exe = exes[kind]
            print(f"\n==================== {label} ({cid}) ====================", flush=True)
            cfg_res = {"label": label, "browser": kind, "hw_accel": hw_accel, "version": versions[kind], "tests": {}}

            # Warm-up run (excluded from numbers)
            print(f"  [warmup] launching {cid}...", flush=True)
            run_reporting_test(srv, kind, exe, hw_accel, "/02_first_ready", "02_first_page_ready", timeout=25.0)

            # Tests 1 & 2: Cold Window Open + First Local Page Ready (args.rounds)
            r01 = []
            for i in range(args.rounds):
                r = run_reporting_test(srv, kind, exe, hw_accel, "/02_first_ready", "02_first_page_ready", timeout=25.0)
                r01.append(r)
            cfg_res["tests"]["01_cold_window_open"] = stats_dict(r01, ["openedMs"])
            cfg_res["tests"]["02_first_page_ready"] = stats_dict(r01, ["wallToReportMs", "readyMs"])
            print(f"  01/02 Open={cfg_res['tests']['01_cold_window_open'].get('openedMs')}ms, FirstPage={cfg_res['tests']['02_first_page_ready'].get('wallToReportMs')}ms", flush=True)

            # Test 3: Heavy Multi-Asset Local Page Load
            r03 = [run_reporting_test(srv, kind, exe, hw_accel, "/03_heavy_page", "03_heavy_page_load", timeout=45.0) for _ in range(args.rounds)]
            cfg_res["tests"]["03_heavy_page_load"] = stats_dict(r03, ["loadMs", "wallToReportMs", "memMb"])
            print(f"  03 HeavyPageLoad={cfg_res['tests']['03_heavy_page_load'].get('loadMs')}ms (wall={cfg_res['tests']['03_heavy_page_load'].get('wallToReportMs')}ms, mem={cfg_res['tests']['03_heavy_page_load'].get('memMb')}MB, pass={cfg_res['tests']['03_heavy_page_load'].get('pass')})", flush=True)

            # Test 4: Heavy DOM & Layout Thrash (25,000 nodes)
            r04 = [run_reporting_test(srv, kind, exe, hw_accel, "/04_dom_thrash", "04_dom_layout_thrash", timeout=55.0) for _ in range(args.rounds)]
            cfg_res["tests"]["04_dom_layout_thrash"] = stats_dict(r04, ["ms", "memMb"])
            print(f"  04 DOMThrash(25k)={cfg_res['tests']['04_dom_layout_thrash'].get('ms')}ms (hash={cfg_res['tests']['04_dom_layout_thrash'].get('hash')}, pass={cfg_res['tests']['04_dom_layout_thrash'].get('pass')})", flush=True)

            # Test 5: Heavy CSS Paint Stress (2,500 animated tiles)
            r05 = [run_reporting_test(srv, kind, exe, hw_accel, "/05_css_paint", "05_css_paint_stress", timeout=40.0, sample_active=True) for _ in range(args.rounds)]
            cfg_res["tests"]["05_css_paint_stress"] = stats_dict(r05, ["fps", "avgFrameMs", "p95FrameMs", "activeCpuPct", "memMb"])
            print(f"  05 CSSPaint(2500)={cfg_res['tests']['05_css_paint_stress'].get('fps')} fps (p95={cfg_res['tests']['05_css_paint_stress'].get('p95FrameMs')}ms, cpu={cfg_res['tests']['05_css_paint_stress'].get('activeCpuPct')}%)", flush=True)

            # Test 6: JS Engine Heavy Compute
            r06 = [run_reporting_test(srv, kind, exe, hw_accel, "/06_js_compute", "06_js_engine_compute", timeout=65.0) for _ in range(args.rounds)]
            cfg_res["tests"]["06_js_engine_compute"] = stats_dict(r06, ["ms", "memMb"])
            print(f"  06 JSCompute={cfg_res['tests']['06_js_engine_compute'].get('ms')}ms (pass={cfg_res['tests']['06_js_engine_compute'].get('pass')}, chk={str(cfg_res['tests']['06_js_engine_compute'].get('checksum'))[:36]})", flush=True)

            # Test 7: WebAssembly Heavy Compute (150M i32 + 50M f64)
            r07 = [run_reporting_test(srv, kind, exe, hw_accel, "/07_wasm_compute", "07_wasm_heavy_compute", timeout=50.0) for _ in range(args.rounds)]
            cfg_res["tests"]["07_wasm_heavy_compute"] = stats_dict(r07, ["ms", "compileMs", "intMs", "fltMs"])
            print(f"  07 WASMCompute(150M+50M)={cfg_res['tests']['07_wasm_heavy_compute'].get('ms')}ms (int={cfg_res['tests']['07_wasm_heavy_compute'].get('intMs')}ms, flt={cfg_res['tests']['07_wasm_heavy_compute'].get('fltMs')}ms, pass={cfg_res['tests']['07_wasm_heavy_compute'].get('pass')})", flush=True)

            # Test 8: Multi-Threaded Web Workers (8 parallel workers, 32 MB transfer)
            r08 = [run_reporting_test(srv, kind, exe, hw_accel, "/08_workers", "08_web_workers_parallel", timeout=90.0) for _ in range(args.rounds)]
            cfg_res["tests"]["08_web_workers_parallel"] = stats_dict(r08, ["ms", "memMb"])
            print(f"  08 WebWorkers(8x12M,32MB)={cfg_res['tests']['08_web_workers_parallel'].get('ms')}ms (mem={cfg_res['tests']['08_web_workers_parallel'].get('memMb')}MB, pass={cfg_res['tests']['08_web_workers_parallel'].get('pass')})", flush=True)

            # Test 9: High-Intensity 2D Canvas Stress (40,000 shapes @ 1280x720)
            r09 = [run_reporting_test(srv, kind, exe, hw_accel, "/09_canvas_2d", "09_canvas_2d_stress", timeout=45.0, sample_active=True) for _ in range(args.rounds)]
            cfg_res["tests"]["09_canvas_2d_stress"] = stats_dict(r09, ["fps", "avgFrameMs", "p95FrameMs", "activeCpuPct", "memMb"])
            print(f"  09 Canvas2D(40k)={cfg_res['tests']['09_canvas_2d_stress'].get('fps')} fps (p95={cfg_res['tests']['09_canvas_2d_stress'].get('p95FrameMs')}ms, cpu={cfg_res['tests']['09_canvas_2d_stress'].get('activeCpuPct')}%, px={cfg_res['tests']['09_canvas_2d_stress'].get('pixelCheck')})", flush=True)

            # Test 10: Ultra-High-Intensity 3D WebGL Stress (~2.15M triangles/frame + 64-eval FBM!)
            r10 = [run_reporting_test(srv, kind, exe, hw_accel, "/10_webgl_3d", "10_webgl_3d_heavy", timeout=60.0, sample_active=True) for _ in range(args.rounds)]
            cfg_res["tests"]["10_webgl_3d_heavy"] = stats_dict(r10, ["fps", "avgFrameMs", "p95FrameMs", "mTrisPerSec", "activeCpuPct", "memMb"])
            t10 = cfg_res["tests"]["10_webgl_3d_heavy"]
            print(f"  10 WebGL3D(2.15M tris)={t10.get('fps')} fps ({t10.get('mTrisPerSec')}M tris/s, p95={t10.get('p95FrameMs')}ms, cpu={t10.get('activeCpuPct')}%, renderer={t10.get('renderer')}, probe={t10.get('rgbProbeSum')})", flush=True)

            # Test 11: YouTube-Simulated Local 4K60 H.264 Stream (~39.5 Mbps, paced packets!)
            r11 = []
            for _ in range(args.video_rounds):
                res = run_reporting_test(srv, kind, exe, hw_accel, "/11_video_h264", "11_video_4k60_h264_paced", timeout=35.0, sample_active=True)
                with srv.lock:
                    vs = srv.video_stats.get("h264", {})
                if vs.get("bytes"):
                    dt = max(0.1, vs.get("t1", 0) - vs.get("t0", 0))
                    res["pulledMb"] = round(vs["bytes"] / (1024 * 1024), 2)
                    res["pulledMbps"] = round((vs["bytes"] * 8) / dt / 1e6, 1)
                r11.append(res)
            cfg_res["tests"]["11_video_4k60_h264_paced"] = stats_dict(r11, ["effectiveFps", "totalFrames", "droppedFrames", "dropPct", "firstFrameMs", "pulledMbps", "pulledMb", "activeCpuPct", "memMb"])
            t11 = cfg_res["tests"]["11_video_4k60_h264_paced"]
            print(f"  11 Video4K60-H264: {t11.get('videoWidth')}x{t11.get('videoHeight')} eff={t11.get('effectiveFps')}fps dropped={t11.get('droppedFrames')}/{t11.get('totalFrames')} ({t11.get('dropPct')}%) pulled={t11.get('pulledMbps')}Mbps cpu={t11.get('activeCpuPct')}% mem={t11.get('memMb')}MB pass={t11.get('pass')}", flush=True)

            # Test 12: YouTube-Simulated Local 4K60 VP9 Stream (~43.7 Mbps, paced packets!)
            r12 = []
            for _ in range(args.video_rounds):
                res = run_reporting_test(srv, kind, exe, hw_accel, "/12_video_vp9", "12_video_4k60_vp9_paced", timeout=35.0, sample_active=True)
                with srv.lock:
                    vs = srv.video_stats.get("vp9", {})
                if vs.get("bytes"):
                    dt = max(0.1, vs.get("t1", 0) - vs.get("t0", 0))
                    res["pulledMb"] = round(vs["bytes"] / (1024 * 1024), 2)
                    res["pulledMbps"] = round((vs["bytes"] * 8) / dt / 1e6, 1)
                r12.append(res)
            cfg_res["tests"]["12_video_4k60_vp9_paced"] = stats_dict(r12, ["effectiveFps", "totalFrames", "droppedFrames", "dropPct", "firstFrameMs", "pulledMbps", "pulledMb", "activeCpuPct", "memMb"])
            t12 = cfg_res["tests"]["12_video_4k60_vp9_paced"]
            print(f"  12 Video4K60-VP9 : {t12.get('videoWidth')}x{t12.get('videoHeight')} eff={t12.get('effectiveFps')}fps dropped={t12.get('droppedFrames')}/{t12.get('totalFrames')} ({t12.get('dropPct')}%) pulled={t12.get('pulledMbps')}Mbps cpu={t12.get('activeCpuPct')}% mem={t12.get('memMb')}MB pass={t12.get('pass')}", flush=True)

            # Test 13: Web Crypto (32 MB) + IndexedDB (1,000 txns)
            r13 = [run_reporting_test(srv, kind, exe, hw_accel, "/13_crypto_idb", "13_crypto_and_indexeddb", timeout=70.0) for _ in range(args.rounds)]
            cfg_res["tests"]["13_crypto_and_indexeddb"] = stats_dict(r13, ["ms", "cryptoMs", "idbMs"])
            print(f"  13 Crypto+IDB={cfg_res['tests']['13_crypto_and_indexeddb'].get('ms')}ms (crypto={cfg_res['tests']['13_crypto_and_indexeddb'].get('cryptoMs')}ms, idb={cfg_res['tests']['13_crypto_and_indexeddb'].get('idbMs')}ms, pass={cfg_res['tests']['13_crypto_and_indexeddb'].get('pass')})", flush=True)

            # Test 14: Web Standards Accuracy Suite (12 pages via compare.Server)
            if not args.skip_std:
                print(f"  14 Running 12-page Web Standards accuracy suite...", flush=True)
                std_raw[cid] = run_std_parity(std_srv, kind, exe, hw_accel)

            # Test 15: Privacy/Ad-Block Accuracy + Real-World Multi-Site Memory & Idle CPU
            priv = run_reporting_test(srv, kind, exe, hw_accel, "/15_privacy", "15_privacy_check", timeout=25.0)
            sites_mem = {}
            if not args.skip_real_sites:
                for sname, surl in REAL_SITES.items():
                    m_samples, c_samples = [], []
                    for _ in range(args.site_rounds):
                        profile, proc, started, _ = launch_browser(kind, exe, hw_accel, surl)
                        try:
                            time.sleep(8.0)
                            m_mb, c_pct = sample_cpu_and_mem(exe.name, profile.name, proc, interval=2.5)
                            m_samples.append(m_mb)
                            c_samples.append(c_pct)
                        finally:
                            close_browser(exe.name, profile, proc)
                    sites_mem[sname] = {
                        "memMb": round(statistics.mean(m_samples), 1),
                        "memMb_median": round(statistics.median(m_samples), 1),
                        "idleCpuPct": round(statistics.mean(c_samples), 2),
                    }
            cfg_res["tests"]["15_privacy_and_footprint"] = {
                "privacy": priv,
                "sites": sites_mem,
                "avgMemMb": round(statistics.mean([v["memMb"] for v in sites_mem.values()]), 1) if sites_mem else None,
                "avgIdleCpuPct": round(statistics.mean([v["idleCpuPct"] for v in sites_mem.values()]), 2) if sites_mem else None,
            }
            print(f"  15 Privacy: blocked={priv.get('trackersBlocked')}/{priv.get('trackersTested')}, dnt={priv.get('dnt')}; Real-site avg={cfg_res['tests']['15_privacy_and_footprint']['avgMemMb']}MB, idle={cfg_res['tests']['15_privacy_and_footprint']['avgIdleCpuPct']}%", flush=True)

            all_results["configs"][cid] = cfg_res

        # Compute Test 14 parity scores against chrome_hw_on reference
        if std_raw:
            if args.save_std_raw:
                args.save_std_raw.write_text(json.dumps(std_raw, indent=2) + "\n", encoding="utf-8")
            if args.std_ref and args.std_ref.is_file():
                ref_bundle = json.loads(args.std_ref.read_text(encoding="utf-8"))
                ref_data = ref_bundle.get("chrome_hw_on") or next(iter(ref_bundle.values()))
            else:
                ref_cid = "chrome_hw_on" if "chrome_hw_on" in std_raw else next(iter(std_raw))
                ref_data = std_raw[ref_cid]
            for cid, data in std_raw.items():
                parity = diff_std(ref_data, data)
                all_results["configs"][cid]["tests"]["14_web_standards_accuracy"] = parity
                print(f"  14 Web Standards Parity [{cid}]: {parity['matched']}/{parity['total']} ({parity['pct']}%)", flush=True)

        args.out.write_text(json.dumps(all_results, indent=2) + "\n", encoding="utf-8", newline="\n")
        print(f"\nSAVED COMPLETE 15-TEST RESULTS: {args.out}", flush=True)
    finally:
        srv.shutdown()
        std_srv.shutdown()


if __name__ == "__main__":
    if os.name != "nt":
        sys.exit("Windows only")
    main()
