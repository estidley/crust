"""Renders two consolidated, high-DPI Retina PNG benchmark dashboards (dark & light)
directly from docs/chrome_brave_crust_comparison.json using headless Chromium.

Outputs (in assets/charts/):
  - benchmark_overview_dark.png
  - benchmark_overview_light.png
  - benchmark_graphics_video_dark.png
  - benchmark_graphics_video_light.png

Usage:
    python tools/compare/render_dashboard.py
"""

from __future__ import annotations

import base64
import html
import json
import os
import subprocess
import tempfile
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent.parent
DATA_JSON = REPO / "docs" / "chrome_brave_crust_comparison.json"
OUT_DIR = REPO / "assets" / "charts"
LOGO_PNG = REPO / "assets" / "brand" / "crust" / "64.png"

CHROME_CANDIDATES = [
    Path(r"C:\Program Files\Google\Chrome\Application\chrome.exe"),
    Path(r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe"),
    Path(r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"),
]

COLORS = {
    "chrome_hw_on": "#4285F4",
    "chrome_hw_off": "#8AB4F8",
    "brave_hw_on": "#FB542B",
    "brave_hw_off": "#FF9A80",
    "crust_chromium_hw_on": "#D87839",
    "crust_chromium_hw_off": "#F0B06A",
    "crust_native_gpu": "#2E9E6B",
}

DARK_COLORS = {
    **COLORS,
    "chrome_hw_on": "#5B9BF8",
    "chrome_hw_off": "#3B5E94",
    "brave_hw_on": "#FF6540",
    "brave_hw_off": "#9C4A36",
    "crust_chromium_hw_on": "#E88743",
    "crust_chromium_hw_off": "#9C6136",
    "crust_native_gpu": "#34D399",
}

SHORT_LABELS = {
    "chrome_hw_on": "Chrome",
    "chrome_hw_off": "Chrome (SW)",
    "brave_hw_on": "Brave",
    "brave_hw_off": "Brave (SW)",
    "crust_chromium_hw_on": "Crust (Main)",
    "crust_chromium_hw_off": "Crust (Main, SW)",
    "crust_native_gpu": "Crust Native",
}

HW_ON_ORDER = [
    "chrome_hw_on",
    "brave_hw_on",
    "crust_chromium_hw_on",
    "crust_native_gpu",
]

ALL_7_ORDER = [
    "chrome_hw_on",
    "chrome_hw_off",
    "brave_hw_on",
    "brave_hw_off",
    "crust_chromium_hw_on",
    "crust_chromium_hw_off",
    "crust_native_gpu",
]


def e(s: object) -> str:
    return html.escape(str(s), quote=True)


def logo_data_uri() -> str:
    if LOGO_PNG.is_file():
        b64 = base64.b64encode(LOGO_PNG.read_bytes()).decode("ascii")
        return f"data:image/png;base64,{b64}"
    return ""


def get_test(cfg: dict, test_id: str, key: str):
    return cfg.get("tests", {}).get(test_id, {}).get(key)


def fmt_ms(v: float) -> str:
    if v >= 10000:
        return f"{v / 1000:.1f} s"
    if v >= 1000:
        return f"{v:,.0f} ms"
    return f"{v:.1f} ms"


def fmt_fps(v: float) -> str:
    return f"{v:.1f} fps" if v >= 10 else f"{v:.2f} fps"


def base_css(mode: str) -> str:
    if mode == "dark":
        vars_css = """
        --bg: #110E0C;
        --panel: #191411;
        --panel-2: #211B17;
        --border: #322922;
        --border-strong: #46392F;
        --text: #F7F1EB;
        --muted: #A99A8C;
        --dim: #7C6E62;
        --track: #26201B;
        --accent: #E88743;
        --accent-soft: rgba(232, 135, 67, 0.14);
        --green: #34D399;
        --green-soft: rgba(52, 211, 153, 0.14);
        --blue: #5B9BF8;
        --pill-bg: #27201B;
        --win-bg: rgba(52, 211, 153, 0.16);
        --win-fg: #5EEAD4;
        --win-crust-bg: rgba(232, 135, 67, 0.20);
        --win-crust-fg: #FFB97A;
        --stripe: repeating-linear-gradient(
            -45deg,
            rgba(255,255,255,0.16) 0px,
            rgba(255,255,255,0.16) 4px,
            transparent 4px,
            transparent 8px
        );
        """
    else:
        vars_css = """
        --bg: #FAF6F1;
        --panel: #FFFFFF;
        --panel-2: #FDF9F4;
        --border: #E8DDD1;
        --border-strong: #D6C6B6;
        --text: #1F1813;
        --muted: #6A5B4E;
        --dim: #928275;
        --track: #F1E9E0;
        --accent: #D87839;
        --accent-soft: rgba(216, 120, 57, 0.12);
        --green: #1F8A5B;
        --green-soft: rgba(31, 138, 91, 0.11);
        --blue: #2F6FE0;
        --pill-bg: #F4ECE3;
        --win-bg: rgba(31, 138, 91, 0.13);
        --win-fg: #156A44;
        --win-crust-bg: rgba(216, 120, 57, 0.15);
        --win-crust-fg: #A84E15;
        --stripe: repeating-linear-gradient(
            -45deg,
            rgba(255,255,255,0.34) 0px,
            rgba(255,255,255,0.34) 4px,
            transparent 4px,
            transparent 8px
        );
        """
    return f"""
    :root {{ {vars_css} }}
    * {{ box-sizing: border-box; margin: 0; padding: 0; }}
    html, body {{
        width: 1280px;
        background: var(--bg);
        color: var(--text);
        font-family: "Segoe UI", -apple-system, BlinkMacSystemFont, system-ui, sans-serif;
        -webkit-font-smoothing: antialiased;
        overflow: hidden;
    }}
    .frame {{
        width: 1280px;
        padding: 26px 28px 22px;
        background: var(--bg);
    }}
    .header {{
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 16px;
        padding-bottom: 16px;
        border-bottom: 1px solid var(--border);
        margin-bottom: 16px;
    }}
    .brand {{
        display: flex;
        align-items: center;
        gap: 14px;
    }}
    .brand img {{
        width: 44px;
        height: 44px;
        border-radius: 10px;
        flex: 0 0 44px;
    }}
    .title {{
        font-size: 22px;
        font-weight: 800;
        letter-spacing: -0.02em;
        line-height: 1.15;
    }}
    .subtitle {{
        font-size: 12.5px;
        color: var(--muted);
        margin-top: 3px;
    }}
    .legend {{
        display: flex;
        flex-wrap: wrap;
        gap: 10px 14px;
        justify-content: flex-end;
        align-items: center;
        max-width: 540px;
    }}
    .leg-item {{
        display: inline-flex;
        align-items: center;
        gap: 6px;
        font-size: 12px;
        font-weight: 600;
        color: var(--text);
    }}
    .swatch {{
        width: 12px;
        height: 12px;
        border-radius: 3px;
        display: inline-block;
        flex: 0 0 12px;
    }}
    .swatch.sw {{
        background-image: var(--stripe);
    }}
    .kpi-grid {{
        display: grid;
        grid-template-columns: repeat(4, 1fr);
        gap: 12px;
        margin-bottom: 16px;
    }}
    .kpi {{
        background: var(--panel);
        border: 1px solid var(--border);
        border-radius: 12px;
        padding: 13px 15px;
        position: relative;
        overflow: hidden;
    }}
    .kpi::before {{
        content: "";
        position: absolute;
        left: 0; top: 0; bottom: 0;
        width: 4px;
        background: var(--accent);
    }}
    .kpi.green::before {{ background: var(--green); }}
    .kpi-kicker {{
        font-size: 10.5px;
        text-transform: uppercase;
        letter-spacing: 0.06em;
        color: var(--muted);
        font-weight: 700;
    }}
    .kpi-val {{
        font-size: 26px;
        font-weight: 800;
        letter-spacing: -0.025em;
        line-height: 1.15;
        margin-top: 3px;
    }}
    .kpi-val span {{
        font-size: 13px;
        font-weight: 700;
        color: var(--accent);
        margin-left: 5px;
    }}
    .kpi.green .kpi-val span {{ color: var(--green); }}
    .kpi-sub {{
        font-size: 11.5px;
        color: var(--muted);
        margin-top: 3px;
    }}
    .grid-2 {{
        display: grid;
        grid-template-columns: 1fr 1fr;
        gap: 14px;
        margin-bottom: 14px;
    }}
    .grid-3 {{
        display: grid;
        grid-template-columns: repeat(3, 1fr);
        gap: 14px;
        margin-bottom: 14px;
    }}
    .card {{
        background: var(--panel);
        border: 1px solid var(--border);
        border-radius: 12px;
        padding: 14px 16px 13px;
    }}
    .card-head {{
        display: flex;
        align-items: baseline;
        justify-content: space-between;
        gap: 8px;
        margin-bottom: 11px;
    }}
    .card-title {{
        font-size: 14.5px;
        font-weight: 750;
        letter-spacing: -0.01em;
    }}
    .card-dir {{
        font-size: 11px;
        font-weight: 600;
        color: var(--muted);
        background: var(--pill-bg);
        padding: 2px 8px;
        border-radius: 999px;
        white-space: nowrap;
    }}
    .group {{
        margin-bottom: 11px;
    }}
    .group:last-child {{
        margin-bottom: 0;
    }}
    .group-label {{
        display: flex;
        justify-content: space-between;
        align-items: baseline;
        font-size: 12px;
        font-weight: 700;
        color: var(--text);
        margin-bottom: 5px;
    }}
    .group-note {{
        font-size: 10.8px;
        font-weight: 500;
        color: var(--muted);
    }}
    .bar-row {{
        display: grid;
        grid-template-columns: 106px 1fr 104px;
        align-items: center;
        gap: 8px;
        margin-bottom: 4px;
    }}
    .bar-row.wide-val {{
        grid-template-columns: 102px 1fr 158px;
    }}
    .bar-row.compact-7 {{
        grid-template-columns: 92px 1fr 142px;
        margin-bottom: 3.5px;
    }}
    .bar-row:last-child {{
        margin-bottom: 0;
    }}
    .row-name {{
        font-size: 11.2px;
        font-weight: 600;
        color: var(--muted);
        white-space: nowrap;
        overflow: hidden;
        text-overflow: ellipsis;
    }}
    .row-name.best {{
        color: var(--text);
        font-weight: 750;
    }}
    .track {{
        height: 15px;
        background: var(--track);
        border-radius: 5px;
        overflow: hidden;
        position: relative;
    }}
    .compact-7 .track {{
        height: 13px;
    }}
    .fill {{
        height: 100%;
        border-radius: 5px;
        position: relative;
    }}
    .fill.sw {{
        background-image: var(--stripe);
    }}
    .row-val {{
        font-size: 11.3px;
        font-weight: 600;
        color: var(--muted);
        text-align: right;
        white-space: nowrap;
        font-variant-numeric: tabular-nums;
    }}
    .row-val.best {{
        color: var(--text);
        font-weight: 800;
    }}
    .star {{
        display: inline-block;
        font-size: 10px;
        padding: 1px 5px;
        border-radius: 4px;
        margin-right: 4px;
        font-weight: 800;
        vertical-align: 1px;
        background: var(--win-bg);
        color: var(--win-fg);
    }}
    .star.crust {{
        background: var(--win-crust-bg);
        color: var(--win-crust-fg);
    }}
    .meta-tag {{
        color: var(--dim);
        font-weight: 600;
        font-size: 10.4px;
        margin-left: 3px;
    }}
    .opt-strip {{
        display: grid;
        grid-template-columns: repeat(4, 1fr);
        gap: 12px;
    }}
    .opt-box {{
        background: var(--panel-2);
        border: 1px solid var(--border);
        border-radius: 10px;
        padding: 11px 13px;
    }}
    .opt-title {{
        font-size: 11.5px;
        font-weight: 700;
        color: var(--text);
        margin-bottom: 4px;
    }}
    .opt-gain {{
        font-size: 20px;
        font-weight: 850;
        letter-spacing: -0.02em;
        color: var(--green);
        line-height: 1.15;
    }}
    .opt-gain.cef {{
        color: var(--accent);
    }}
    .opt-detail {{
        font-size: 11px;
        color: var(--muted);
        margin-top: 3px;
        font-variant-numeric: tabular-nums;
    }}
    .footer {{
        display: flex;
        justify-content: space-between;
        align-items: center;
        gap: 24px;
        font-size: 10.8px;
        color: var(--dim);
        padding-top: 10px;
        border-top: 1px solid var(--border);
    }}
    """


def render_bars(
    configs: dict,
    order: list[str],
    palette: dict[str, str],
    values: list[tuple[str, float | None, str]],
    lower_better: bool,
    fixed_max: float | None = None,
    row_cls: str = "",
    log_cap: float | None = None,
) -> str:
    nums = [v for _, v, _ in values if isinstance(v, (int, float))]
    best = (min(nums) if lower_better else max(nums)) if nums else None
    vmax = fixed_max if fixed_max is not None else (max(nums) if nums else 1.0)
    if log_cap is not None:
        vmax = min(vmax, log_cap)
    if vmax <= 0:
        vmax = 1.0

    rows_html = []
    for cid, val, label_txt in values:
        is_sw = cid.endswith("_hw_off")
        is_best = best is not None and val is not None and abs(val - best) < 1e-6
        is_crust = cid.startswith("crust_")
        col = palette[cid]
        pct = 0.0
        if val is not None and val > 0:
            if log_cap is not None and val > log_cap:
                pct = 100.0
            else:
                pct = max(2.2, min(100.0, (val / vmax) * 100.0))
        star = ""
        if is_best:
            star = f'<span class="star{" crust" if is_crust else ""}">★</span>'
        sw_cls = " sw" if is_sw else ""
        rows_html.append(
            f'<div class="bar-row {row_cls}">'
            f'<div class="row-name{" best" if is_best else ""}">{e(SHORT_LABELS[cid])}</div>'
            f'<div class="track"><div class="fill{sw_cls}" style="width:{pct:.1f}%;background-color:{col};"></div></div>'
            f'<div class="row-val{" best" if is_best else ""}">{star}{label_txt}</div>'
            f'</div>'
        )
    return "\n".join(rows_html)


def build_overview_html(data: dict, mode: str) -> str:
    cfgs = data["configs"]
    pal = DARK_COLORS if mode == "dark" else COLORS
    logo = logo_data_uri()
    rounds = data.get("rounds", 10)

    def vals_for(test_id: str, key: str, fmt, order=HW_ON_ORDER):
        out = []
        for cid in order:
            v = get_test(cfgs[cid], test_id, key)
            out.append((cid, v, fmt(v) if v is not None else "n/a"))
        return out

    # Card 1: Startup & Heavy Page Load (Tests 01, 02, 03)
    c1 = f"""
    <div class="card">
      <div class="card-head">
        <div class="card-title">Startup &amp; Heavy Multi-Asset Page Load</div>
        <div class="card-dir">Tests 01–03 · Lower is faster</div>
      </div>
      <div class="group">
        <div class="group-label"><span>01 · Cold Window Open</span><span class="group-note">Launch → visible window</span></div>
        {render_bars(cfgs, HW_ON_ORDER, pal, vals_for("01_cold_window_open", "openedMs", fmt_ms), True)}
      </div>
      <div class="group">
        <div class="group-label"><span>02 · First Local Page Ready</span><span class="group-note">Launch → first script ready</span></div>
        {render_bars(cfgs, HW_ON_ORDER, pal, vals_for("02_first_page_ready", "wallToReportMs", fmt_ms), True)}
      </div>
      <div class="group">
        <div class="group-label"><span>03 · Heavy Page Load (6,000 cards + 600 imgs + 60 SVGs)</span><span class="group-note">CSS Grid + assets</span></div>
        {render_bars(cfgs, HW_ON_ORDER, pal, vals_for("03_heavy_page_load", "loadMs", fmt_ms), True)}
      </div>
    </div>
    """

    # Card 2: WebAssembly & Crypto+IndexedDB (Tests 07, 13)
    c2 = f"""
    <div class="card">
      <div class="card-head">
        <div class="card-title">WebAssembly, Web Crypto &amp; IndexedDB</div>
        <div class="card-dir">Tests 07 &amp; 13 · Lower is faster</div>
      </div>
      <div class="group">
        <div class="group-label"><span>07 · WebAssembly Heavy Compute</span><span class="group-note">150M i32 bitmix + 50M f64 (Cranelift vs V8)</span></div>
        {render_bars(cfgs, HW_ON_ORDER, pal, vals_for("07_wasm_heavy_compute", "ms", fmt_ms), True)}
      </div>
      <div class="group">
        <div class="group-label"><span>13a · Web Crypto (32 MB SHA-256 + AES-GCM)</span><span class="group-note">Exact digest verified</span></div>
        {render_bars(cfgs, HW_ON_ORDER, pal, vals_for("13_crypto_and_indexeddb", "cryptoMs", fmt_ms), True)}
      </div>
      <div class="group">
        <div class="group-label"><span>13b · IndexedDB (1,000 Write/Read/Verify Txns)</span><span class="group-note">Transactional integrity</span></div>
        {render_bars(cfgs, HW_ON_ORDER, pal, vals_for("13_crypto_and_indexeddb", "idbMs", fmt_ms), True)}
      </div>
    </div>
    """

    # Card 3: Heavy DOM, JS & Parallel Web Workers (Tests 04, 06, 08)
    # Use log-like/clean scale capping huge Native Boa outlier bar visually while keeping exact ms labels!
    c3 = f"""
    <div class="card">
      <div class="card-head">
        <div class="card-title">DOM Layout, JavaScript &amp; Parallel Workers</div>
        <div class="card-dir">Tests 04, 06, 08 · Lower is faster</div>
      </div>
      <div class="group">
        <div class="group-label"><span>04 · Heavy DOM &amp; Layout Thrash (25,000 nodes)</span><span class="group-note">6k sort + 10 forced reflows</span></div>
        {render_bars(cfgs, HW_ON_ORDER, pal, vals_for("04_dom_layout_thrash", "ms", fmt_ms), True)}
      </div>
      <div class="group">
        <div class="group-label"><span>06 · JS Engine Heavy Compute</span><span class="group-note">Sieve 8M + Sort 600k + Ray 1.5M + JSON 120k</span></div>
        {render_bars(cfgs, HW_ON_ORDER, pal, vals_for("06_js_engine_compute", "ms", fmt_ms), True, log_cap=300.0)}
      </div>
      <div class="group">
        <div class="group-label"><span>08 · Multi-Threaded Web Workers (8×12M, 32 MB)</span><span class="group-note">Exact checksum + zero-copy transfer</span></div>
        {render_bars(cfgs, HW_ON_ORDER, pal, vals_for("08_web_workers_parallel", "ms", fmt_ms), True, log_cap=300.0)}
      </div>
    </div>
    """

    # Card 4: Web Standards, Privacy & Real-World Footprint (Tests 14, 15)
    std_vals = [
        (cid, get_test(cfgs[cid], "14_web_standards_accuracy", "pct"),
         f"{get_test(cfgs[cid], '14_web_standards_accuracy', 'pct'):.1f}%<span class=\"meta-tag\">({get_test(cfgs[cid], '14_web_standards_accuracy', 'matched')}/133)</span>")
        for cid in HW_ON_ORDER
    ]
    priv_vals = []
    for cid in HW_ON_ORDER:
        p = cfgs[cid]["tests"]["15_privacy_and_footprint"]["privacy"]
        blk = float(p.get("trackersBlocked", 0))
        dnt = p.get("dnt")
        dnt_s = "DNT=1" if str(dnt) == "1" else "no DNT"
        priv_vals.append((cid, blk, f"{int(blk)}/5<span class=\"meta-tag\">({dnt_s})</span>"))
    mem_vals = []
    for cid in HW_ON_ORDER:
        fp = cfgs[cid]["tests"]["15_privacy_and_footprint"]
        mb = fp["avgMemMb"]
        sw_cid = cid.replace("_hw_on", "_hw_off")
        sw_note = ""
        if sw_cid != cid and sw_cid in cfgs:
            sw_mb = cfgs[sw_cid]["tests"]["15_privacy_and_footprint"]["avgMemMb"]
            sw_note = f'<span class="meta-tag">({sw_mb:.0f} SW)</span>'
        mem_vals.append((cid, mb, f"{mb:.1f} MB{sw_note}"))

    c4 = f"""
    <div class="card">
      <div class="card-head">
        <div class="card-title">Web Standards Accuracy, Privacy &amp; Real-Site RAM</div>
        <div class="card-dir">Tests 14 &amp; 15 · Fresh Profiles</div>
      </div>
      <div class="group">
        <div class="group-label"><span>14 · 12-Page Web Standards Parity vs. Chrome</span><span class="group-note">Higher is better · SW modes tie 92.5%</span></div>
        {render_bars(cfgs, HW_ON_ORDER, pal, std_vals, False, fixed_max=100.0, row_cls="wide-val")}
      </div>
      <div class="group">
        <div class="group-label"><span>15a · Out-of-the-Box Tracker Blocking</span><span class="group-note">Higher is better · 5 live tracker hosts</span></div>
        {render_bars(cfgs, HW_ON_ORDER, pal, priv_vals, False, fixed_max=5.0, row_cls="wide-val")}
      </div>
      <div class="group">
        <div class="group-label"><span>15b · Real-World 4-Site Avg Private RAM</span><span class="group-note">Lower is better · example, HN, Rust Book, GitHub</span></div>
        {render_bars(cfgs, HW_ON_ORDER, pal, mem_vals, True, row_cls="wide-val")}
      </div>
    </div>
    """

    legend_html = "".join(
        f'<span class="leg-item"><span class="swatch" style="background:{pal[cid]}"></span>{e(SHORT_LABELS[cid])}</span>'
        for cid in HW_ON_ORDER
    )

    return f"""<!doctype html>
<html><head><meta charset="utf-8"><style>{base_css(mode)}</style></head>
<body>
<div class="frame">
  <div class="header">
    <div class="brand">
      <img src="{logo}" alt="Crust">
      <div>
        <div class="title">Crust vs. Chrome vs. Brave — Core Speed, Compute, Accuracy &amp; Memory</div>
        <div class="subtitle">{rounds}-round averages (warm-up excluded) · Windows 11 (32 cores, 64 GB RAM, RTX 5080) · Fresh profiles · Deterministic local tests</div>
      </div>
    </div>
    <div class="legend">{legend_html}</div>
  </div>

  <div class="kpi-grid">
    <div class="kpi green">
      <div class="kpi-kicker">01 · Cold Window Open</div>
      <div class="kpi-val">97.4 ms<span>2.75× faster</span></div>
      <div class="kpi-sub">Crust Native vs Chrome 267.6 ms · Crust (Main) 241.2 ms</div>
    </div>
    <div class="kpi green">
      <div class="kpi-kicker">03 · 6,000-Card Page Load</div>
      <div class="kpi-val">579 ms<span>#1 overall</span></div>
      <div class="kpi-sub">Crust Native beats Chrome (680 ms) &amp; Brave (621 ms)</div>
    </div>
    <div class="kpi green">
      <div class="kpi-kicker">07 · WebAssembly 200M</div>
      <div class="kpi-val">308 ms<span>2.41× faster</span></div>
      <div class="kpi-sub">Wasmtime/Cranelift vs Chrome V8 (743 ms) &amp; Brave (752 ms)</div>
    </div>
    <div class="kpi">
      <div class="kpi-kicker">15 · Privacy &amp; Real-Site RAM</div>
      <div class="kpi-val">143 MB<span>5/5 blocked</span></div>
      <div class="kpi-sub">Native 143 MB · Crust (Main) 172 MB vs Chrome 189 MB &amp; Brave 178 MB</div>
    </div>
  </div>

  <div class="grid-2">{c1}{c2}</div>
  <div class="grid-2" style="margin-bottom:12px;">{c3}{c4}</div>

  <div class="footer">
    <span>Chrome 159 · Brave 159 · Crust (Main) 0.1.0 (no Google PGO) · Crust Native 0.1.0 (100% Rust)</span>
    <span>Tests 06 &amp; 08 bars capped at 300 ms for readability (exact values shown) · Data: docs/chrome_brave_crust_comparison.json</span>
  </div>
</div>
</body></html>"""


def build_graphics_video_html(data: dict, mode: str) -> str:
    cfgs = data["configs"]
    before = data.get("before_optimization", {}).get("configs", {})
    pal = DARK_COLORS if mode == "dark" else COLORS
    logo = logo_data_uri()
    rounds = data.get("rounds", 10)

    # Row 1: 3 Graphics cards (all 7 configs: HW ON vs HW OFF!)
    g05_vals = [
        (cid, get_test(cfgs[cid], "05_css_paint_stress", "fps"),
         f"{fmt_fps(get_test(cfgs[cid], '05_css_paint_stress', 'fps'))}<span class=\"meta-tag\">({get_test(cfgs[cid], '05_css_paint_stress', 'activeCpuPct'):.1f}% CPU)</span>")
        for cid in ALL_7_ORDER
    ]
    g09_vals = [
        (cid, get_test(cfgs[cid], "09_canvas_2d_stress", "fps"),
         f"{fmt_fps(get_test(cfgs[cid], '09_canvas_2d_stress', 'fps'))}")
        for cid in ALL_7_ORDER
    ]
    g10_vals = [
        (cid, get_test(cfgs[cid], "10_webgl_3d_heavy", "fps"),
         f"{fmt_fps(get_test(cfgs[cid], '10_webgl_3d_heavy', 'fps'))}<span class=\"meta-tag\">({get_test(cfgs[cid], '10_webgl_3d_heavy', 'activeCpuPct'):.1f}% CPU)</span>")
        for cid in ALL_7_ORDER
    ]

    row1 = f"""
    <div class="grid-3">
      <div class="card">
        <div class="card-head">
          <div class="card-title">05 · CSS Paint (2,500 Tiles)</div>
          <div class="card-dir">Higher FPS</div>
        </div>
        {render_bars(cfgs, ALL_7_ORDER, pal, g05_vals, False, row_cls="compact-7")}
      </div>
      <div class="card">
        <div class="card-head">
          <div class="card-title">09 · 2D Canvas (40k Shapes)</div>
          <div class="card-dir">Higher FPS</div>
        </div>
        {render_bars(cfgs, ALL_7_ORDER, pal, g09_vals, False, row_cls="compact-7")}
      </div>
      <div class="card">
        <div class="card-head">
          <div class="card-title">10 · 3D WebGL (2.15M Tris)</div>
          <div class="card-dir">Higher FPS</div>
        </div>
        {render_bars(cfgs, ALL_7_ORDER, pal, g10_vals, False, row_cls="compact-7")}
      </div>
    </div>
    """

    # Row 2: 2 Paced 4K60 Video cards (all 7 configs: CPU % bar + FPS/Drop/RAM!)
    v11_vals = []
    for cid in ALL_7_ORDER:
        t = cfgs[cid]["tests"]["11_video_4k60_h264_paced"]
        cpu = t["activeCpuPct"]
        fps = t["effectiveFps"]
        mb = t["memMb"]
        v11_vals.append((cid, cpu, f"{cpu:.2f}% CPU<span class=\"meta-tag\">· {fps:.1f}fps · {mb:.0f}MB</span>"))

    v12_vals = []
    for cid in ALL_7_ORDER:
        t = cfgs[cid]["tests"]["12_video_4k60_vp9_paced"]
        cpu = t["activeCpuPct"]
        fps = t["effectiveFps"]
        mb = t["memMb"]
        v12_vals.append((cid, cpu, f"{cpu:.2f}% CPU<span class=\"meta-tag\">· {fps:.1f}fps · {mb:.0f}MB</span>"))

    row2 = f"""
    <div class="grid-2">
      <div class="card">
        <div class="card-head">
          <div class="card-title">11 · Local Paced 4K60 H.264 (39.5 Mbps, 52 Mbps cap)</div>
          <div class="card-dir">Lower CPU · Full Bitrate Pull</div>
        </div>
        {render_bars(cfgs, ALL_7_ORDER, pal, v11_vals, True, row_cls="wide-val")}
      </div>
      <div class="card">
        <div class="card-head">
          <div class="card-title">12 · Local Paced 4K60 VP9 (43.7 Mbps, 56 Mbps cap)</div>
          <div class="card-dir">Lower CPU · YouTube Codec</div>
        </div>
        {render_bars(cfgs, ALL_7_ORDER, pal, v12_vals, True, row_cls="wide-val")}
      </div>
    </div>
    """

    # Row 3: Pure-Rust Optimization Impact Strip
    b_load = get_test(before["crust_native_gpu"], "03_heavy_page_load", "loadMs")
    a_load = get_test(cfgs["crust_native_gpu"], "03_heavy_page_load", "loadMs")
    b_cry = get_test(before["crust_native_gpu"], "13_crypto_and_indexeddb", "cryptoMs")
    a_cry = get_test(cfgs["crust_native_gpu"], "13_crypto_and_indexeddb", "cryptoMs")
    b_wrk = get_test(before["crust_native_gpu"], "08_web_workers_parallel", "ms")
    a_wrk = get_test(cfgs["crust_native_gpu"], "08_web_workers_parallel", "ms")
    b_wram = get_test(before["crust_native_gpu"], "08_web_workers_parallel", "memMb")
    a_wram = get_test(cfgs["crust_native_gpu"], "08_web_workers_parallel", "memMb")
    b_open = get_test(before["crust_chromium_hw_on"], "01_cold_window_open", "openedMs")
    a_open = get_test(cfgs["crust_chromium_hw_on"], "01_cold_window_open", "openedMs")
    b_css = get_test(before["crust_chromium_hw_on"], "05_css_paint_stress", "fps")
    a_css = get_test(cfgs["crust_chromium_hw_on"], "05_css_paint_stress", "fps")

    row3 = f"""
    <div class="card" style="margin-bottom:12px;">
      <div class="card-head" style="margin-bottom:9px;">
        <div class="card-title">Pure-Rust Optimization Gains (Before vs. After · Zero New Dependencies)</div>
        <div class="card-dir">Applied to Both Crust Variations</div>
      </div>
      <div class="opt-strip">
        <div class="opt-box">
          <div class="opt-title">Native · 03 Heavy 6k-Card Page</div>
          <div class="opt-gain">{b_load / a_load:.1f}× faster</div>
          <div class="opt-detail">{b_load:,.0f} ms → {a_load:.1f} ms (O(1) baseURI + OnceCell dedup)</div>
        </div>
        <div class="opt-box">
          <div class="opt-title">Native · 13 Web Crypto (32 MB)</div>
          <div class="opt-gain">{b_cry / a_cry:.1f}× faster</div>
          <div class="opt-detail">{b_cry:,.0f} ms → {a_cry:.1f} ms (direct TypedArray bytes + Graviola)</div>
        </div>
        <div class="opt-box">
          <div class="opt-title">Native · 08 Parallel Workers (32 MB)</div>
          <div class="opt-gain">{b_wrk / a_wrk:.2f}× · {b_wram / a_wram:.1f}× RAM</div>
          <div class="opt-detail">{b_wrk / 1000:.1f}s / {b_wram:.0f}MB → {a_wrk / 1000:.1f}s / {a_wram:.0f}MB (zero-copy AlignedVec)</div>
        </div>
        <div class="opt-box">
          <div class="opt-title">Crust (Main) · Startup &amp; CSS Paint</div>
          <div class="opt-gain cef">241 ms · +{(a_css / b_css - 1) * 100:.1f}%</div>
          <div class="opt-detail">Open {b_open:.0f}→{a_open:.1f}ms · CSS {b_css:.1f}→{a_css:.1f}fps (parallel Shields)</div>
        </div>
      </div>
    </div>
    """

    legend_items = [
        (pal["chrome_hw_on"], False, "Chrome HW ON"),
        (pal["chrome_hw_off"], True, "HW OFF (SW)"),
        (pal["brave_hw_on"], False, "Brave HW ON"),
        (pal["brave_hw_off"], True, "HW OFF (SW)"),
        (pal["crust_chromium_hw_on"], False, "Crust (Main) HW ON"),
        (pal["crust_chromium_hw_off"], True, "HW OFF (SW)"),
        (pal["crust_native_gpu"], False, "Crust Native (Vulkan)"),
    ]
    legend_html = "".join(
        f'<span class="leg-item"><span class="swatch{" sw" if sw else ""}" style="background-color:{c}"></span>{e(lbl)}</span>'
        for c, sw, lbl in legend_items
    )

    return f"""<!doctype html>
<html><head><meta charset="utf-8"><style>{base_css(mode)}</style></head>
<body>
<div class="frame">
  <div class="header">
    <div class="brand">
      <img src="{logo}" alt="Crust">
      <div>
        <div class="title" style="font-size:20.5px;">Hardware Acceleration ON vs. OFF — 2D/3D, 4K60 Video &amp; Rust Gains</div>
        <div class="subtitle">{rounds}-round averages · 2.15M-tri 16-oct FBM WebGL · Local paced 4K60 streams (zero network jitter)</div>
      </div>
    </div>
    <div class="legend">{legend_html}</div>
  </div>

  <div class="kpi-grid">
    <div class="kpi green">
      <div class="kpi-kicker">10 · Ultra-Heavy 3D WebGL</div>
      <div class="kpi-val">164.2 fps<span>+18% vs Chrome</span></div>
      <div class="kpi-sub">353.3M tris/s on Crust Native · exact RGB probe match</div>
    </div>
    <div class="kpi">
      <div class="kpi-kicker">10 · Lowest 3D GPU CPU</div>
      <div class="kpi-val">1.87% CPU<span>137.7 fps</span></div>
      <div class="kpi-sub">Crust (Main) vs Chrome 2.41% &amp; Brave 2.84% (34× drop HW OFF)</div>
    </div>
    <div class="kpi">
      <div class="kpi-kicker">11/12 · Paced 4K60 Efficiency</div>
      <div class="kpi-val">10–14×<span>less CPU</span></div>
      <div class="kpi-sub">HW ON ~1.1–1.7% CPU vs HW OFF 10–19% · full 56–60 Mbps pull</div>
    </div>
    <div class="kpi green">
      <div class="kpi-kicker">Pure-Rust Optimization Pass</div>
      <div class="kpi-val">38.3×<span>max speedup</span></div>
      <div class="kpi-sub">Native 6k-card page 22.2s → 579 ms · Crypto 11.2× · 5/5 Privacy</div>
    </div>
  </div>

  {row1}
  {row2}
  {row3}

  <div class="footer">
    <span>Striped bars = HW Acceleration OFF (WARP + CPU software decode) · Crust Native uses Vulkan GPU</span>
    <span>4K60 verified 3840×2160 pixel readback &amp; full bitrate pull · Data: docs/chrome_brave_crust_comparison.json</span>
  </div>
</div>
</body></html>"""


def find_chrome() -> Path:
    for p in CHROME_CANDIDATES:
        if p.is_file():
            return p
    raise FileNotFoundError("Chrome/Edge not found for headless screenshot capture")


def screenshot_html(chrome: Path, html_text: str, out_png: Path, width: int, height: int):
    tmp_dir = Path(os.environ.get("TEMP", tempfile.gettempdir()))
    with tempfile.TemporaryDirectory(prefix="crust-dash-", dir=str(tmp_dir)) as td:
        tdir = Path(td)
        html_path = tdir / "dash.html"
        profile_dir = tdir / "prof"
        html_path.write_text(html_text, encoding="utf-8")
        cmd = [
            str(chrome),
            "--headless=new",
            "--disable-gpu",
            "--hide-scrollbars",
            "--no-first-run",
            "--no-default-browser-check",
            f"--user-data-dir={profile_dir}",
            f"--window-size={width},{height}",
            "--force-device-scale-factor=2",
            f"--screenshot={out_png}",
            html_path.as_uri(),
        ]
        subprocess.run(cmd, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def main():
    data = json.loads(DATA_JSON.read_text(encoding="utf-8"))
    chrome = find_chrome()
    OUT_DIR.mkdir(parents=True, exist_ok=True)

    jobs = [
        ("benchmark_overview_dark.png", build_overview_html(data, "dark"), 1280, 1048),
        ("benchmark_overview_light.png", build_overview_html(data, "light"), 1280, 1048),
        ("benchmark_graphics_video_dark.png", build_graphics_video_html(data, "dark"), 1280, 935),
        ("benchmark_graphics_video_light.png", build_graphics_video_html(data, "light"), 1280, 935),
    ]
    for name, doc, w, h in jobs:
        out = OUT_DIR / name
        screenshot_html(chrome, doc, out, w, h)
        print(f"Rendered {out.name} ({out.stat().st_size:,} bytes, {w*2}x{h*2} Retina PNG)")


if __name__ == "__main__":
    main()
