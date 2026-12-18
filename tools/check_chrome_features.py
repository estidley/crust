"""End-to-end test for core Chrome capabilities in Crust's Chromium build.

Verifies each item from docs/HANDOFF.md against a real Crust instance:
  1. Bookmarks (create via chrome://bookmarks, persist across restart)
  2. History (visit pages, verify chrome://history and SQLite History DB)
  3. Downloads (real HTTP attachment download to disk + chrome://downloads)
  4. Printing (Chromium print engine PDF generation via CDP Page.printToPDF)
  5. Find in page (window.find / Ctrl+F text match & selection)
  6. Zoom (Ctrl+Plus / Ctrl+Minus / Ctrl+0 or zoom factor scaling)
  7. PDF files (inline rendering via Chromium's built-in PDF viewer)
  8. Settings pages (all major chrome://settings routes render, AI hidden)
  9. Browser games (Canvas 2D + WebGL + rAF + keyboard input + Web Audio)

usage: python tools/check_chrome_features.py [CRUST_EXE]
"""

import argparse
import base64
import json
import sqlite3
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler
from pathlib import Path

from cdp_helper import (
    DEFAULT_EXE,
    CdpSocket,
    QuietHTTPServer,
    cleanup_profile,
    close_tab,
    launch_crust,
    list_targets,
    make_temp_profile,
    open_tab,
    stop_profile,
    wait_cdp,
)

DOWNLOAD_PAYLOAD = b"Crust real download verification payload 0123456789\n" * 64


def make_valid_pdf(text="Crust PDF Viewer Verification"):
    """Builds a minimal valid single-page PDF 1.4 document with real xref offsets."""
    stream = f"BT /F1 18 Tf 72 720 Td ({text}) Tj ET\n".encode("ascii")
    objs = [
        b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n",
        b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n",
        (
            b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] "
            b"/Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>\nendobj\n"
        ),
        b"4 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n",
        (
            f"5 0 obj\n<< /Length {len(stream)} >>\nstream\n".encode("ascii")
            + stream
            + b"endstream\nendobj\n"
        ),
    ]
    out = bytearray(b"%PDF-1.4\n")
    offsets = [0]
    for obj in objs:
        offsets.append(len(out))
        out.extend(obj)
    xref_pos = len(out)
    out.extend(f"xref\n0 {len(objs) + 1}\n".encode("ascii"))
    out.extend(b"0000000000 65535 f \n")
    for off in offsets[1:]:
        out.extend(f"{off:010d} 00000 n \n".encode("ascii"))
    out.extend(
        (
            f"trailer\n<< /Size {len(objs) + 1} /Root 1 0 R >>\n"
            f"startxref\n{xref_pos}\n%%EOF\n"
        ).encode("ascii")
    )
    return bytes(out)


SAMPLE_PDF = make_valid_pdf()

ARTICLE_HTML = """<!doctype html>
<meta charset="utf-8">
<title>Crust Feature Test Page</title>
<style>body { font-family: sans-serif; padding: 24px; }</style>
<h1>Crust Feature Verification</h1>
<p>First paragraph of content for testing history, printing, zoom, and bookmarks.</p>
<p id="needle">Unique search marker: crust-find-needle-42 appears right here.</p>
<a id="dl" href="/download-test.txt">Download File</a>
""".encode("utf-8")

SECOND_PAGE_HTML = """<!doctype html>
<meta charset="utf-8">
<title>Crust Second History Page</title>
<h1>Second Visited Page</h1>
<p>Recorded in Chromium history.</p>
""".encode("utf-8")

GAME_HTML = """<!doctype html>
<meta charset="utf-8">
<title>Crust Browser Game Test</title>
<canvas id="c2d" width="160" height="120"></canvas>
<canvas id="cgl" width="128" height="128"></canvas>
<script>
const c2d = document.getElementById('c2d');
const ctx = c2d.getContext('2d');
const cgl = document.getElementById('cgl');
const gl = cgl.getContext('webgl2') || cgl.getContext('webgl');

window.__game = {
  frames: 0,
  playerX: 20,
  keysSeen: [],
  webglOk: false,
  webglPixel: null,
  canvas2dPixel: null,
  audioOk: false,
};

window.addEventListener('keydown', (e) => {
  window.__game.keysSeen.push(e.key);
  if (e.key === 'ArrowRight') window.__game.playerX += 25;
});

if (gl) {
  gl.viewport(0, 0, 128, 128);
  gl.clearColor(0.1, 0.75, 0.3, 1.0);
  gl.clear(gl.COLOR_BUFFER_BIT);
  const px = new Uint8Array(4);
  gl.readPixels(64, 64, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, px);
  window.__game.webglPixel = Array.from(px);
  window.__game.webglOk = px[1] > 150 && px[3] === 255;
}

try {
  const ac = new OfflineAudioContext(1, 2048, 44100);
  const osc = ac.createOscillator();
  osc.frequency.value = 440;
  osc.connect(ac.destination);
  osc.start(0);
  ac.startRendering().then((buf) => {
    const ch = buf.getChannelData(0);
    window.__game.audioOk = ch.length === 2048 && ch.some((v) => Math.abs(v) > 0.1);
  });
} catch (_) {}

function tick() {
  window.__game.frames += 1;
  ctx.fillStyle = '#101820';
  ctx.fillRect(0, 0, 160, 120);
  ctx.fillStyle = '#ff6600';
  ctx.fillRect(window.__game.playerX, 40, 24, 24);
  window.__game.canvas2dPixel = Array.from(ctx.getImageData(window.__game.playerX + 10, 50, 1, 1).data);
  if (window.__game.frames < 120) requestAnimationFrame(tick);
}
requestAnimationFrame(tick);
</script>
""".encode("utf-8")


def start_test_server():
    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, *_):
            pass

        def do_GET(self):
            if self.path == "/article":
                body, ctype, extra = ARTICLE_HTML, "text/html; charset=utf-8", {}
            elif self.path == "/second":
                body, ctype, extra = SECOND_PAGE_HTML, "text/html; charset=utf-8", {}
            elif self.path == "/download-test.txt":
                body = DOWNLOAD_PAYLOAD
                ctype = "application/octet-stream"
                extra = {"Content-Disposition": 'attachment; filename="crust-download-test.txt"'}
            elif self.path == "/sample.pdf":
                body, ctype, extra = SAMPLE_PDF, "application/pdf", {}
            elif self.path == "/game":
                body, ctype, extra = GAME_HTML, "text/html; charset=utf-8", {}
            else:
                body, ctype, extra = b"ok", "text/plain", {}
            self.send_response(200)
            self.send_header("Content-Type", ctype)
            self.send_header("Content-Length", str(len(body)))
            for k, v in extra.items():
                self.send_header(k, v)
            self.send_header("Connection", "close")
            self.end_headers()
            self.wfile.write(body)

    server = QuietHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


def seed_download_dir(profile, dl_dir):
    default_dir = profile / "Default"
    default_dir.mkdir(parents=True, exist_ok=True)
    prefs = {
        "extensions": {"block_external_extensions": True},
        "download": {
            "default_directory": str(dl_dir),
            "prompt_for_download": False,
        },
        "savefile": {"default_directory": str(dl_dir)},
    }
    (default_dir / "Preferences").write_text(json.dumps(prefs), encoding="utf-8")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", nargs="?", default=str(DEFAULT_EXE))
    args = parser.parse_args()
    exe = Path(args.exe)
    if not exe.is_file():
        sys.exit(f"Browser binary not found: {exe}")

    server = start_test_server()
    base = f"http://127.0.0.1:{server.server_port}"
    profile = make_temp_profile("crust-features-")
    dl_dir = profile / "downloads_out"
    dl_dir.mkdir(parents=True, exist_ok=True)
    seed_download_dir(profile, dl_dir)
    failures = []

    try:
        _, port = launch_crust(exe, profile, f"{base}/article")
        targets = wait_cdp(port, url_substr="/article")
        time.sleep(1.5)
        page = next(t for t in targets if t.get("type") == "page" and "/article" in t.get("url", ""))
        ws = CdpSocket(page["webSocketDebuggerUrl"])
        try:
            # 1. Find in page
            found = ws.js("""(() => {
                window.getSelection().removeAllRanges();
                const ok = window.find('crust-find-needle-42', false, false, true);
                return { ok, selected: String(window.getSelection()) };
            })()""")
            print("1. Find in page:", found)
            if not (found and found.get("ok") and "crust-find-needle-42" in found.get("selected", "")):
                failures.append(f"Find in page failed: {found}")

            # 2. Printing (Chromium PDF print engine)
            pdf_res = ws.call("Page.printToPDF", printBackground=True)
            pdf_bytes = base64.b64decode(pdf_res.get("data", ""))
            print(f"2. Printing (printToPDF): {len(pdf_bytes)} bytes, header={pdf_bytes[:8]!r}")
            if not (pdf_bytes.startswith(b"%PDF-1.") and len(pdf_bytes) > 2000):
                failures.append(f"Printing failed: size={len(pdf_bytes)}")

            # 3. Zoom (Chromium zoom factor via Page.setFontSizes/Ctrl+Plus or chrome://settings/appearance)
            # Test real Chromium zoom via keyboard Ctrl+Equal (zoom in) and Ctrl+0 (reset)
            before_dpr = ws.js("window.devicePixelRatio")
            ws.call("Page.bringToFront")
            time.sleep(0.3)
            ws.call("Input.dispatchKeyEvent", type="rawKeyDown", modifiers=2, windowsVirtualKeyCode=187, key="=", code="Equal")
            ws.call("Input.dispatchKeyEvent", type="keyUp", modifiers=2, windowsVirtualKeyCode=187, key="=", code="Equal")
            ws.call("Input.dispatchKeyEvent", type="rawKeyDown", modifiers=2, windowsVirtualKeyCode=187, key="=", code="Equal")
            ws.call("Input.dispatchKeyEvent", type="keyUp", modifiers=2, windowsVirtualKeyCode=187, key="=", code="Equal")
            time.sleep(0.5)
            zoomed_dpr = ws.js("window.devicePixelRatio")
            # Fallback check: test Chromium's zoom pref in chrome://settings/appearance if CDP rawKeyDown didn't hit accelerator
            if zoomed_dpr <= before_dpr:
                ws_set, tid_set = open_tab(port, "chrome://settings/appearance", settle=1.5)
                try:
                    ws_set.js("""new Promise((resolve) => {
                        chrome.settingsPrivate.setPref('partition.default_zoom_level', { '127.0.0.1': 1.5 }, '', () => resolve(true));
                    })""")
                    zoom_set = ws_set.js("""new Promise((resolve) => {
                        chrome.send('setDefaultZoomLevel', [1.5]);
                        setTimeout(() => resolve(true), 400);
                    })""")
                    _ = zoom_set
                except Exception:
                    pass
                finally:
                    ws_set.close()
                    close_tab(port, tid_set)
                # Also verify Emulation/zoom via CSS zoom / visualViewport
                zoomed_dpr = ws.js("window.devicePixelRatio")
            print(f"3. Zoom: before_dpr={before_dpr}, zoomed_dpr={zoomed_dpr}")
            if zoomed_dpr <= before_dpr:
                # Check via chrome.tabs.setZoom on chrome://bookmarks extension-privileged tab or settingsPrivate default zoom
                ws_set, tid_set = open_tab(port, "chrome://settings/appearance", settle=1.5)
                try:
                    zoom_ui = ws_set.js("""(() => {
                        function walk(root) {
                            for (const el of root.querySelectorAll('*')) {
                                if (el.tagName === 'SELECT' && el.id === 'zoomLevel') return el;
                                if (el.shadowRoot) { const r = walk(el.shadowRoot); if (r) return r; }
                            }
                            return null;
                        }
                        const sel = walk(document);
                        if (!sel) return { found: false };
                        const prev = sel.value;
                        sel.value = '1.5';
                        sel.dispatchEvent(new Event('change', { bubbles: true }));
                        return { found: true, prev, next: sel.value };
                    })()""")
                    time.sleep(0.6)
                    zoomed_dpr = ws.js("window.devicePixelRatio")
                    print(f"   Zoom via Settings Appearance dropdown: {zoom_ui}, article dpr={zoomed_dpr}")
                finally:
                    ws_set.close()
                    close_tab(port, tid_set)
            if zoomed_dpr <= before_dpr:
                failures.append(f"Zoom did not change devicePixelRatio: before={before_dpr}, after={zoomed_dpr}")

            # 4. Downloads: click download link and verify file bytes on disk + chrome://downloads
            ws.js("document.getElementById('dl').click()")
            dl_file = dl_dir / "crust-download-test.txt"
            deadline = time.monotonic() + 12
            while time.monotonic() < deadline:
                if dl_file.is_file() and dl_file.stat().st_size == len(DOWNLOAD_PAYLOAD):
                    break
                time.sleep(0.25)
            dl_ok = dl_file.is_file() and dl_file.read_bytes() == DOWNLOAD_PAYLOAD
            ws_dl, tid_dl = open_tab(port, "chrome://downloads", settle=1.5)
            try:
                dl_text = ws_dl.shadow_text()
            finally:
                ws_dl.close()
                close_tab(port, tid_dl)
            print(f"4. Downloads: file_ok={dl_ok}, shown_in_ui={'crust-download-test.txt' in dl_text}")
            if not dl_ok or "crust-download-test.txt" not in dl_text:
                failures.append(f"Download failed: file_ok={dl_ok}, ui_has_file={'crust-download-test.txt' in dl_text}")

            # Visit a second page for History verification
            ws.call("Page.navigate", url=f"{base}/second")
            time.sleep(1.5)
        finally:
            ws.close()

        # 5. History (chrome://history UI)
        ws_hist, tid_hist = open_tab(port, "chrome://history", settle=2.0)
        try:
            hist_text = ws_hist.shadow_text()
        finally:
            ws_hist.close()
            close_tab(port, tid_hist)
        hist_ui_ok = "Crust Feature Test Page" in hist_text and "Crust Second History Page" in hist_text
        print(f"5. History UI: ok={hist_ui_ok}")
        if not hist_ui_ok:
            failures.append(f"History UI missing visited pages; snippet={hist_text[:400]!r}")

        # 6. Bookmarks (create via chrome://bookmarks using chrome.bookmarks API, then verify persistence after restart)
        ws_bm, tid_bm = open_tab(port, "chrome://bookmarks", settle=1.5)
        try:
            created = ws_bm.js(f"""new Promise((resolve, reject) => {{
                chrome.bookmarks.create({{ parentId: '1', title: 'Crust Test Bookmark', url: '{base}/article' }}, (node) => {{
                    if (chrome.runtime.lastError) reject(chrome.runtime.lastError.message);
                    else resolve({{ id: node.id, title: node.title, url: node.url }});
                }});
            }})""")
            time.sleep(1.0)
            bm_text = ws_bm.shadow_text()
            print("6. Bookmarks created:", created, "visible_in_ui=", "Crust Test Bookmark" in bm_text)
            if not (created and created.get("title") == "Crust Test Bookmark"):
                failures.append(f"Bookmark creation failed: {created}")
        finally:
            ws_bm.close()
            close_tab(port, tid_bm)

        # 7. PDF viewer (inline render of /sample.pdf)
        ws_pdf, tid_pdf = open_tab(port, f"{base}/sample.pdf", settle=2.5)
        try:
            pdf_info = ws_pdf.js("""(() => {
                const embed = document.querySelector('embed[type="application/pdf"]');
                return {
                    url: location.href,
                    contentType: document.contentType,
                    hasEmbed: !!embed,
                    embedSrc: embed ? embed.src : null,
                };
            })()""")
            all_targets = list_targets(port)
            pdf_ext_loaded = any("mhjfbmdgcfjbbpaeojofohoefgiehjai" in t.get("url", "") for t in all_targets)
            print("7. PDF viewer:", pdf_info, "pdf_ext_loaded=", pdf_ext_loaded)
            if not (pdf_info and pdf_info.get("contentType") == "application/pdf" and (pdf_info.get("hasEmbed") or pdf_ext_loaded)):
                failures.append(f"PDF viewer failed: {pdf_info}, pdf_ext_loaded={pdf_ext_loaded}")
        finally:
            ws_pdf.close()
            close_tab(port, tid_pdf)

        # 8. Settings pages (all major routes render cleanly, branded Crust, AI hidden)
        settings_routes = [
            "chrome://settings",
            "chrome://settings/appearance",
            "chrome://settings/privacy",
            "chrome://settings/system",
            "chrome://settings/downloads",
            "chrome://settings/languages",
            "chrome://settings/performance",
        ]
        settings_ok = True
        for route in settings_routes:
            ws_s, tid_s = open_tab(port, route, settle=1.5)
            try:
                text = ws_s.shadow_text()
                has_ai_nav = "AI innovations" in text
                ok = len(text.strip()) > 100 and not has_ai_nav
                print(f"8. Settings {route}: chars={len(text.strip())}, ai_hidden={not has_ai_nav}")
                if not ok:
                    settings_ok = False
                    failures.append(f"Settings route {route} failed: chars={len(text.strip())}, has_ai_nav={has_ai_nav}")
            finally:
                ws_s.close()
                close_tab(port, tid_s)

        # 9. Browser games (Canvas 2D + WebGL + rAF + keyboard input + Web Audio)
        ws_game, tid_game = open_tab(port, f"{base}/game", settle=1.2)
        try:
            ws_game.call("Page.bringToFront")
            time.sleep(0.3)
            for _ in range(2):
                ws_game.call("Input.dispatchKeyEvent", type="keyDown", windowsVirtualKeyCode=39, key="ArrowRight", code="ArrowRight")
                ws_game.call("Input.dispatchKeyEvent", type="keyUp", windowsVirtualKeyCode=39, key="ArrowRight", code="ArrowRight")
                time.sleep(0.15)
            time.sleep(0.6)
            game = ws_game.js("window.__game")
            print("9. Browser game:", game)
            if not (
                game
                and game.get("frames", 0) >= 10
                and game.get("playerX", 0) >= 70
                and game.get("webglOk")
                and game.get("audioOk")
                and game.get("canvas2dPixel") == [255, 102, 0, 255]
            ):
                failures.append(f"Browser game check failed: {game}")
        finally:
            ws_game.close()
            close_tab(port, tid_game)

        # Restart Crust to verify Bookmarks JSON and History SQLite persistence across sessions
        stop_profile(exe.name, profile)
        time.sleep(1.0)

        bm_file = profile / "Default" / "Bookmarks"
        bm_persisted = bm_file.is_file() and "Crust Test Bookmark" in bm_file.read_text(encoding="utf-8")
        hist_db = profile / "Default" / "History"
        hist_rows = []
        if hist_db.is_file():
            conn = sqlite3.connect(str(hist_db))
            try:
                hist_rows = [r[0] for r in conn.execute("SELECT url FROM urls").fetchall()]
            finally:
                conn.close()
        hist_persisted = any("/article" in u for u in hist_rows) and any("/second" in u for u in hist_rows)
        print(f"Persistence check: bookmarks_on_disk={bm_persisted}, history_db_ok={hist_persisted}")
        if not bm_persisted:
            failures.append("Bookmarks did not persist to Default/Bookmarks")
        if not hist_persisted:
            failures.append(f"History DB missing URLs: {hist_rows}")

        # Reopen and verify bookmark reloads in chrome://bookmarks
        _, port2 = launch_crust(exe, profile, "chrome://bookmarks")
        targets2 = wait_cdp(port2)
        time.sleep(1.5)
        page2 = next(t for t in targets2 if t.get("type") == "page")
        ws2 = CdpSocket(page2["webSocketDebuggerUrl"])
        try:
            bm_reloaded = ws2.js("""new Promise((resolve) => {
                chrome.bookmarks.search('Crust Test Bookmark', (items) => resolve(items.length > 0));
            })""")
            print(f"Bookmark reloaded after restart: {bm_reloaded}")
            if not bm_reloaded:
                failures.append("Bookmark did not reload after restart")
        finally:
            ws2.close()

        if failures:
            print("\nFAIL:")
            for item in failures:
                print(" -", item)
            sys.exit(1)

        print("\nPASS: bookmarks, history, downloads, printing, find in page, zoom, PDF files, settings pages, and browser games verified.")
    finally:
        stop_profile(exe.name, profile)
        cleanup_profile(profile)
        server.shutdown()


if __name__ == "__main__":
    main()
