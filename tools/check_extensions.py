"""End-to-end test for Chrome extension support in Crust's Chromium build.

Synthesizes a local Manifest V3 test extension (background service worker,
content script, popup page, and chrome.storage.local), loads it into a fresh
Crust profile, verifies execution and chrome://extensions UI, and checks that
the Chrome Web Store loads cleanly (without downloading third-party extensions).

usage: python tools/check_extensions.py [CRUST_EXE] [--offline]
"""

import argparse
import json
import shutil
import sys
import tempfile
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
    make_temp_profile,
    open_tab,
    stop_profile,
    wait_cdp,
)


def create_test_extension(ext_dir):
    ext_dir.mkdir(parents=True, exist_ok=True)
    manifest = {
        "manifest_version": 3,
        "name": "Crust MV3 Test Extension",
        "version": "1.0.0",
        "description": "Local MV3 verification extension for Crust.",
        "permissions": ["storage"],
        "background": {"service_worker": "background.js"},
        "action": {"default_popup": "popup.html", "default_title": "Crust Test Ext"},
        "content_scripts": [
            {
                "matches": ["http://127.0.0.1/*"],
                "js": ["content.js"],
                "run_at": "document_idle",
            }
        ],
    }
    (ext_dir / "manifest.json").write_text(json.dumps(manifest, indent=2), encoding="utf-8")
    (ext_dir / "background.js").write_text(
        """chrome.runtime.onMessage.addListener((msg, _sender, sendResponse) => {
  if (msg && msg.kind === 'ping') {
    chrome.storage.local.set({ pingCount: (msg.n || 1) }, () => {
      sendResponse({ pong: true, from: 'service_worker', n: msg.n || 1 });
    });
    return true;
  }
});
""",
        encoding="utf-8",
    )
    (ext_dir / "content.js").write_text(
        """chrome.runtime.sendMessage({ kind: 'ping', n: 7 }, (reply) => {
  const el = document.createElement('div');
  el.id = 'crust-ext-marker';
  el.dataset.pong = reply && reply.pong ? 'yes' : 'no';
  el.dataset.n = reply ? String(reply.n) : '0';
  el.textContent = 'MV3 extension active';
  document.body.appendChild(el);
});
""",
        encoding="utf-8",
    )
    (ext_dir / "popup.html").write_text(
        """<!doctype html>
<meta charset="utf-8">
<title>Crust Test Popup</title>
<div id="status">loading</div>
<script src="popup.js"></script>
""",
        encoding="utf-8",
    )
    (ext_dir / "popup.js").write_text(
        """chrome.storage.local.get(['pingCount'], (res) => {
  document.getElementById('status').textContent = 'stored:' + (res.pingCount ?? 'none');
});
""",
        encoding="utf-8",
    )


def start_server():
    html = b"<!doctype html><meta charset='utf-8'><title>Ext Host Page</title><h1>Host</h1>"

    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, *_):
            pass

        def do_GET(self):
            self.send_response(200)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.send_header("Content-Length", str(len(html)))
            self.send_header("Connection", "close")
            self.end_headers()
            self.wfile.write(html)

    server = QuietHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", nargs="?", default=str(DEFAULT_EXE))
    parser.add_argument("--offline", action="store_true", help="Skip live Chrome Web Store page check.")
    args = parser.parse_args()
    exe = Path(args.exe)
    if not exe.is_file():
        sys.exit(f"Browser binary not found: {exe}")

    server = start_server()
    base = f"http://127.0.0.1:{server.server_port}"
    profile = make_temp_profile("crust-ext-")
    ext_dir = Path(tempfile.mkdtemp(prefix="crust-mv3-ext-"))
    create_test_extension(ext_dir)
    failures = []

    try:
        _, port = launch_crust(
            exe,
            profile,
            f"{base}/",
            extra_args=[
                f"--load-extension={ext_dir}",
                f"--disable-extensions-except={ext_dir}",
            ],
        )
        targets = wait_cdp(port, url_substr="127.0.0.1")
        time.sleep(2.5)
        page = next(t for t in targets if t.get("type") == "page" and "127.0.0.1" in t.get("url", ""))
        ws = CdpSocket(page["webSocketDebuggerUrl"])
        try:
            marker = ws.js("""(() => {
                const el = document.getElementById('crust-ext-marker');
                return el ? { text: el.textContent, pong: el.dataset.pong, n: el.dataset.n } : null;
            })()""")
            print("1. Content script + MV3 service worker ping:", marker)
            if not (marker and marker.get("pong") == "yes" and marker.get("n") == "7"):
                failures.append(f"MV3 content script / service worker failed: {marker}")
        finally:
            ws.close()

        # Check chrome://extensions lists the extension and grab its ID
        ws_ext, tid_ext = open_tab(port, "chrome://extensions", settle=1.5)
        ext_id = None
        try:
            ext_info = ws_ext.js("""new Promise((resolve) => {
                chrome.developerPrivate.getExtensionsInfo({}, (list) => {
                    resolve(list.map((e) => ({ id: e.id, name: e.name, state: e.state })));
                });
            })""")
            print("2. chrome://extensions developerPrivate:", ext_info)
            match = next((e for e in (ext_info or []) if e.get("name") == "Crust MV3 Test Extension"), None)
            if not match or match.get("state") != "ENABLED":
                failures.append(f"Test extension not enabled in chrome://extensions: {ext_info}")
            else:
                ext_id = match["id"]
        finally:
            ws_ext.close()
            close_tab(port, tid_ext)

        # Open extension popup page and verify chrome.storage.local read
        if ext_id:
            ws_pop, tid_pop = open_tab(port, f"chrome-extension://{ext_id}/popup.html", settle=1.2)
            try:
                status = ws_pop.js("document.getElementById('status')?.textContent")
                print("3. Extension popup chrome.storage.local:", status)
                if status != "stored:7":
                    failures.append(f"Extension popup storage mismatch: {status!r}")
            finally:
                ws_pop.close()
                close_tab(port, tid_pop)

        # Verify Chrome Web Store loads cleanly (without installing any third-party CRX)
        if not args.offline:
            ws_cws, tid_cws = open_tab(port, "https://chromewebstore.google.com/", settle=4.0)
            try:
                cws = ws_cws.js("({ title: document.title, url: location.href, len: (document.body?.innerText || '').length })")
                print("4. Chrome Web Store page:", cws)
                if not (cws and "chromewebstore.google.com" in cws.get("url", "") and cws.get("len", 0) > 100):
                    failures.append(f"Chrome Web Store did not load cleanly: {cws}")
            finally:
                ws_cws.close()
                close_tab(port, tid_cws)

        if failures:
            print("\nFAIL:")
            for item in failures:
                print(" -", item)
            sys.exit(1)

        print("\nPASS: MV3 extension runtime (service worker, content script, storage, popup, chrome://extensions) and Chrome Web Store verified.")
    finally:
        stop_profile(exe.name, profile)
        cleanup_profile(profile)
        shutil.rmtree(ext_dir, ignore_errors=True)
        server.shutdown()


if __name__ == "__main__":
    main()
