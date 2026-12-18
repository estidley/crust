"""End-to-end test for Memory Saver (idle tab sleeping) and tab discarding in Crust.

Verifies:
  1. New Crust profiles start with Memory Saver enabled (Balanced), tab freezing
     enabled, and inactive tab discard rings enabled in Local State &
     chrome://settings/performance.
  2. Opening a memory-allocating tab, backgrounding it, and discarding it via
     chrome://discards actually discards the tab (freeing its renderer memory).
  3. Re-activating the discarded tab reloads the page cleanly.

usage: python tools/check_memory_saver.py [CRUST_EXE]
"""

import argparse
import json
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

HEAVY_HTML = """<!doctype html>
<meta charset="utf-8">
<title>Crust Heavy Tab</title>
<h1>Heavy Background Tab</h1>
<div id="status">allocating</div>
<script>
// Allocate ~24 MB so discarding frees real renderer memory.
window.__buf = new Uint8Array(24 * 1024 * 1024);
for (let i = 0; i < window.__buf.length; i += 4096) window.__buf[i] = i & 0xff;
document.getElementById('status').textContent = 'allocated:' + window.__buf.length;
</script>
""".encode("utf-8")


def start_server():
    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, *_):
            pass

        def do_GET(self):
            self.send_response(200)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.send_header("Content-Length", str(len(HEAVY_HTML)))
            self.send_header("Connection", "close")
            self.end_headers()
            self.wfile.write(HEAVY_HTML)

    server = QuietHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", nargs="?", default=str(DEFAULT_EXE))
    args = parser.parse_args()
    exe = Path(args.exe)
    if not exe.is_file():
        sys.exit(f"Browser binary not found: {exe}")

    server = start_server()
    heavy_url = f"http://127.0.0.1:{server.server_port}/heavy"
    profile = make_temp_profile("crust-memory-")
    failures = []

    try:
        _, port = launch_crust(exe, profile, heavy_url)
        targets = wait_cdp(port, url_substr="/heavy")
        time.sleep(1.5)
        heavy_target = next(t for t in targets if t.get("type") == "page" and "/heavy" in t.get("url", ""))
        ws_heavy = CdpSocket(heavy_target["webSocketDebuggerUrl"])
        try:
            status = ws_heavy.js("document.getElementById('status')?.textContent")
            print("1. Heavy tab loaded:", status)
            if status != f"allocated:{24 * 1024 * 1024}":
                failures.append(f"Heavy tab failed to allocate: {status!r}")
        finally:
            ws_heavy.close()

        # 2. Check Memory Saver prefs in chrome://settings/performance
        ws_perf, tid_perf = open_tab(port, "chrome://settings/performance", settle=1.5)
        try:
            prefs = ws_perf.js("""Promise.all([
                new Promise((r) => chrome.settingsPrivate.getPref('performance_tuning.high_efficiency_mode.state', (p) => r(p?.value))),
                new Promise((r) => chrome.settingsPrivate.getPref('performance_tuning.high_efficiency_mode.aggressiveness', (p) => r(p?.value))),
                new Promise((r) => chrome.settingsPrivate.getPref('performance_tuning.discard_ring_treatment.enabled', (p) => r(p?.value))),
            ])""")
            print("2. Memory Saver prefs [state, aggressiveness, ring]:", prefs)
            if prefs != [2, 1, True]:
                failures.append(f"Expected Memory Saver defaults [2, 1, True], got {prefs}")
        finally:
            ws_perf.close()
            close_tab(port, tid_perf)

        # 3. Open chrome://discards and discard the background /heavy tab
        ws_disc, tid_disc = open_tab(port, "chrome://discards", settle=2.0)
        try:
            discard_res = ws_disc.js("""(async () => {
                function walkAll(root, out = []) {
                    if (!root) return out;
                    for (const el of root.querySelectorAll('*')) {
                        out.push(el);
                        if (el.shadowRoot) walkAll(el.shadowRoot, out);
                    }
                    return out;
                }
                const all = walkAll(document);
                const rows = all.filter((el) => el.tagName === 'TR' && el.textContent.includes('Crust Heavy Tab'));
                if (!rows.length) return { found: false };
                const row = rows[0];
                const links = walkAll(row).filter((el) => el.getAttribute?.('is') === 'action-link' || el.tagName === 'A' || el.tagName === 'BUTTON');
                const btn = links.find((el) => /urgent discard/i.test(el.textContent || ''));
                if (!btn) return { found: true, buttonFound: false, rowText: row.textContent.slice(0, 200) };
                btn.click();
                await new Promise((r) => setTimeout(r, 1500));
                const rowsAfter = walkAll(document).filter((el) => el.tagName === 'TR' && el.textContent.includes('Crust Heavy Tab'));
                return {
                    found: true,
                    buttonFound: true,
                    clickedText: btn.textContent.trim(),
                    afterText: rowsAfter[0] ? rowsAfter[0].textContent.replace(/\\s+/g, ' ').trim().slice(0, 220) : '',
                };
            })()""")
            print("3. chrome://discards action:", discard_res)
            after_text = (discard_res or {}).get("afterText", "")
            if not (discard_res and discard_res.get("buttonFound") and "discarded" in after_text.lower()):
                failures.append(f"Tab discard via chrome://discards did not confirm discarded state: {discard_res}")
        finally:
            ws_disc.close()
            close_tab(port, tid_disc)

        # 4. Re-activate the discarded /heavy tab and verify it reloads cleanly
        all_t = list_targets(port)
        heavy_now = next((t for t in all_t if t.get("type") == "page" and "/heavy" in t.get("url", "")), None)
        if heavy_now:
            ws_re = CdpSocket(heavy_now["webSocketDebuggerUrl"])
            try:
                ws_re.call("Page.bringToFront")
                time.sleep(1.5)
                reloaded = ws_re.js("document.getElementById('status')?.textContent")
                print("4. Discarded tab reactivated:", reloaded)
                if reloaded != f"allocated:{24 * 1024 * 1024}":
                    failures.append(f"Discarded tab did not reload cleanly: {reloaded!r}")
            finally:
                ws_re.close()
        else:
            failures.append("Could not locate /heavy tab after discard")

        stop_profile(exe.name, profile)
        time.sleep(0.8)
        local_state = json.loads((profile / "Local State").read_text(encoding="utf-8"))
        pt = local_state.get("performance_tuning", {})
        print("5. Local State performance_tuning:", pt)
        if not (
            pt.get("high_efficiency_mode", {}).get("state") == 2
            and pt.get("tab_freezing", {}).get("enabled") is True
        ):
            failures.append(f"Local State performance_tuning unexpected: {pt}")

        if failures:
            print("\nFAIL:")
            for item in failures:
                print(" -", item)
            sys.exit(1)

        print("\nPASS: Memory Saver defaults, tab discarding, and tab reload after sleep verified.")
    finally:
        stop_profile(exe.name, profile)
        cleanup_profile(profile)
        server.shutdown()


if __name__ == "__main__":
    main()
