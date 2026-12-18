"""End-to-end test for native Split Screen (Split View) in Crust's Chromium build.

Verifies:
  1. The Split View toolbar button is pinned by default on new profiles
     (`browser.pin_split_tab_button == true`).
  2. Launching Crust with `--split <left_url> <right_url>` opens both pages
     simultaneously side-by-side inside one 1280px window (each pane's
     viewport width is ~half the window width, rather than full-width tabs).

usage: python tools/check_split_screen.py [CRUST_EXE]
"""

import argparse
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


def start_server():
    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, *_):
            pass

        def do_GET(self):
            side = "LEFT" if "left" in self.path else "RIGHT"
            body = f"<!doctype html><meta charset='utf-8'><title>Split {side}</title><h1>{side} PANE</h1>".encode("utf-8")
            self.send_response(200)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Connection", "close")
            self.end_headers()
            self.wfile.write(body)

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
    left_url = f"http://127.0.0.1:{server.server_port}/left"
    right_url = f"http://127.0.0.1:{server.server_port}/right"
    profile = make_temp_profile("crust-split-")
    failures = []

    try:
        _, port = launch_crust(
            exe,
            profile,
            url=None,
            extra_args=["--split", left_url, right_url],
        )
        wait_cdp(port, url_substr="/left")
        # Wait for the second split pane to finish navigating
        deadline = time.monotonic() + 15
        left_t = right_t = None
        while time.monotonic() < deadline:
            targets = list_targets(port)
            left_t = next((t for t in targets if t.get("type") == "page" and "/left" in t.get("url", "")), None)
            right_t = next((t for t in targets if t.get("type") == "page" and "/right" in t.get("url", "")), None)
            if left_t and right_t:
                break
            time.sleep(0.3)
        time.sleep(1.5)

        if not (left_t and right_t):
            failures.append(f"Did not find both split tabs: left={left_t}, right={right_t}")
        else:
            ws_l = CdpSocket(left_t["webSocketDebuggerUrl"])
            ws_r = CdpSocket(right_t["webSocketDebuggerUrl"])
            try:
                dims_l = ws_l.js("({ title: document.title, innerWidth: window.innerWidth, outerWidth: window.outerWidth, visible: document.visibilityState })")
                dims_r = ws_r.js("({ title: document.title, innerWidth: window.innerWidth, outerWidth: window.outerWidth, visible: document.visibilityState })")
                print("1. Left split pane:", dims_l)
                print("2. Right split pane:", dims_r)
                # Both panes must be visible simultaneously and each take ~half the window width
                if not (
                    dims_l["visible"] == "visible"
                    and dims_r["visible"] == "visible"
                    and dims_l["innerWidth"] < dims_l["outerWidth"] * 0.65
                    and dims_r["innerWidth"] < dims_r["outerWidth"] * 0.65
                    and dims_l["innerWidth"] > 200
                    and dims_r["innerWidth"] > 200
                ):
                    failures.append(f"Split panes are not rendered side-by-side: left={dims_l}, right={dims_r}")
            finally:
                ws_l.close()
                ws_r.close()

        # Verify toolbar pin preference is enabled by default
        ws_s, tid_s = open_tab(port, "chrome://settings/appearance", settle=1.5)
        try:
            pinned = ws_s.js("new Promise((r) => chrome.settingsPrivate.getPref('browser.pin_split_tab_button', (p) => r(p?.value)))")
            print("3. browser.pin_split_tab_button:", pinned)
            if pinned is not True:
                failures.append(f"Expected browser.pin_split_tab_button == True, got {pinned!r}")
        finally:
            ws_s.close()
            close_tab(port, tid_s)

        if failures:
            print("\nFAIL:")
            for item in failures:
                print(" -", item)
            sys.exit(1)

        print("\nPASS: Native Split Screen side-by-side layout and pinned toolbar button verified.")
    finally:
        stop_profile(exe.name, profile)
        cleanup_profile(profile)
        server.shutdown()


if __name__ == "__main__":
    main()
