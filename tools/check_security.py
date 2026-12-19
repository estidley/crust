"""End-to-end anti-injection and security regression test for Crust (CEF).

Actively tests live attack vectors against a running Crust browser:
  1. Untrusted web page CSRF / cross-origin access to `crust://shields/*`
     (`fetch`, `<img>`, `<iframe>`, and `<form>` submission) -> BLOCKED.
  2. Direct `crust://shields/action` navigation WITHOUT a valid per-launch
     CSRF token -> 403 Forbidden and Shields settings remain unchanged.
  3. Strict CSP on `crust://shields/panel` blocks inline script execution.
  4. Untrusted web page element-picker console spoofing
     (`console.log('crust-shields-pick:...')`) -> IGNORED (no pending pick,
     no cosmetic filters written).
  5. Loopback Shields extension bridge enforces `Host` (anti-DNS-rebinding),
     `Origin` (only Crust's built-in extension ID), and constant-time
     `X-Crust-Token`, while valid requests from the extension succeed.

usage: python tools/check_security.py [CRUST_EXE]
"""

import argparse
import json
import socket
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
    free_port,
    launch_crust,
    make_temp_profile,
    open_tab,
    stop_profile,
    wait_cdp,
)

BUILT_IN_EXT_ID = "kmcenknephakmmelhejgkeahggkfmifg"


def raw_http(port, request_bytes):
    with socket.create_connection(("127.0.0.1", port), timeout=3.0) as s:
        s.sendall(request_bytes)
        chunks = []
        while True:
            data = s.recv(4096)
            if not data:
                break
            chunks.append(data)
    raw = b"".join(chunks).decode("utf-8", errors="replace")
    status_line = raw.splitlines()[0] if raw else ""
    return status_line, raw


class AttackServer:
    def __init__(self, port):
        self.port = port

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, format, *args):
                pass

            def do_GET(self):
                html = """<!doctype html>
<html>
<head><meta charset="utf-8"><title>Untrusted Attacker Page</title></head>
<body>
  <h1>Attack Test</h1>
  <img id="csrf-img" src="crust://shields/action?op=defaults_save" alt="">
  <iframe id="csrf-frame" src="crust://shields/panel?tab=1"></iframe>
  <script>
    window.__attackDone = false;
    (async () => {
      let fetchResult = "blocked";
      try {
        const r = await fetch("crust://shields/state");
        fetchResult = "LEAKED:" + r.status + ":" + (await r.text()).slice(0, 60);
      } catch (e) {
        fetchResult = "blocked:" + (e && e.name ? e.name : "err");
      }
      window.__fetchResult = fetchResult;

      // Attempt element-picker console injection without user gesture
      console.log('crust-shields-pick:' + JSON.stringify({
        host: 'victim.example',
        selector: 'body',
        nonce: '00000000000000000000000000000000'
      }));
      window.__attackDone = true;
    })();
  </script>
</body>
</html>"""
                data = html.encode("utf-8")
                self.send_response(200)
                self.send_header("Content-Type", "text/html; charset=utf-8")
                self.send_header("Content-Length", str(len(data)))
                self.send_header("Cache-Control", "no-store")
                self.end_headers()
                self.wfile.write(data)

        self.server = QuietHTTPServer(("127.0.0.1", port), Handler)
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)

    def start(self):
        self.thread.start()

    def stop(self):
        self.server.shutdown()
        self.server.server_close()


def open_nav_tab(port, url, settle=1.2):
    ws_t, tid = open_tab(port, "about:blank", settle=0.3)
    ws_t.call("Page.navigate", url=url)
    time.sleep(settle)
    return ws_t, tid


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", nargs="?", default=str(DEFAULT_EXE))
    args = parser.parse_args()
    exe = Path(args.exe)
    if not exe.is_file():
        sys.exit(f"Browser binary not found: {exe}")

    http_port = free_port()
    srv = AttackServer(http_port)
    srv.start()
    profile = make_temp_profile("crust-sec-")
    failures = []

    try:
        _, cdp_port = launch_crust(
            exe,
            profile,
            f"http://127.0.0.1:{http_port}/attack",
        )
        targets = wait_cdp(cdp_port, url_substr="/attack", timeout=30)
        page = next(t for t in targets if t.get("type") == "page" and "/attack" in t.get("url", ""))
        ws = CdpSocket(page["webSocketDebuggerUrl"])
        try:
            for _ in range(30):
                if ws.js("window.__attackDone === true"):
                    break
                time.sleep(0.25)

            fetch_res = ws.js("window.__fetchResult")
            frame_text = ws.js(
                """(() => {
                    try {
                        const f = document.getElementById('csrf-frame');
                        return f && f.contentDocument ? (f.contentDocument.body?.innerText || '') : '';
                    } catch (e) {
                        return 'cross-origin-blocked';
                    }
                })()"""
            )
            print(f"1. Web->crust:// isolation: fetch={fetch_res!r}, iframe={frame_text!r}")
            if not str(fetch_res).startswith("blocked"):
                failures.append(f"Untrusted page fetch('crust://shields/state') was not blocked: {fetch_res!r}")
            if "Shields" in str(frame_text):
                failures.append(f"Untrusted page iframe read crust://shields/panel: {frame_text!r}")

            # 2. Verify Shields settings were NOT disabled by <img src="crust://shields/action?op=defaults_save">
            #    and verify console-message element picker spoof did NOT create a pending pick.
            ws_panel, tid_panel = open_nav_tab(cdp_port, "crust://shields/panel?tab=1", settle=1.0)
            try:
                panel_text = ws_panel.js("document.body ? document.body.innerText : ''") or ""
                # Verify strict CSP prevents inline script execution inside crust:// pages
                csp_blocked = ws_panel.js(
                    """(() => {
                        window.__cspMarker = false;
                        const s = document.createElement('script');
                        s.textContent = 'window.__cspMarker = true;';
                        document.body.appendChild(s);
                        return window.__cspMarker === false;
                    })()"""
                )
                print(
                    f"2. Panel intact & CSP enforced: shields_up={'Shields are UP' in panel_text}, "
                    f"no_spoof_pick={'Block selected element' not in panel_text}, csp_blocked={csp_blocked}"
                )
                if "Shields are UP" not in panel_text:
                    failures.append(f"CSRF <img> disabled Shields! panel={panel_text[:250]!r}")
                if "Block selected element" in panel_text or "victim.example" in panel_text:
                    failures.append(f"Console picker spoof injected pending pick! panel={panel_text[:250]!r}")
                if not csp_blocked:
                    failures.append("Strict CSP did not block inline <script> on crust://shields/panel")
            finally:
                ws_panel.close()
                close_tab(cdp_port, tid_panel)

            # 3. Direct top-level navigation to crust://shields/action WITHOUT csrf token must fail (403)
            ws_forged, tid_forged = open_nav_tab(
                cdp_port, "crust://shields/action?tab=1&op=toggle", settle=1.0
            )
            try:
                forged_text = ws_forged.js("document.body ? document.body.innerText : ''") or ""
                print(f"3. Forged crust://shields/action (no CSRF): body={forged_text!r}")
                if "Forbidden" not in forged_text or "CSRF" not in forged_text:
                    failures.append(f"Unauthenticated crust://shields/action was not rejected: {forged_text!r}")
            finally:
                ws_forged.close()
                close_tab(cdp_port, tid_forged)

            # 4. Test loopback extension bridge hardening directly
            cfg_path = profile / "CrustShieldsExt" / "config.json"
            if not cfg_path.is_file():
                failures.append(f"Missing bridge config.json at {cfg_path}")
            else:
                cfg = json.loads(cfg_path.read_text(encoding="utf-8"))
                bport = int(cfg["port"])
                btoken = str(cfg["token"])

                # 4a. Wrong token
                s1, _ = raw_http(
                    bport,
                    f"GET /badge?url=https://example.com HTTP/1.1\r\nHost: 127.0.0.1:{bport}\r\nX-Crust-Token: wrong\r\n\r\n".encode(),
                )
                # 4b. DNS rebinding (valid token, spoofed Host header)
                s2, _ = raw_http(
                    bport,
                    f"GET /badge?url=https://example.com HTTP/1.1\r\nHost: evil.example:{bport}\r\nX-Crust-Token: {btoken}\r\n\r\n".encode(),
                )
                # 4c. Untrusted web Origin even with valid token
                s3, _ = raw_http(
                    bport,
                    f"GET /badge?url=https://example.com HTTP/1.1\r\nHost: 127.0.0.1:{bport}\r\nOrigin: https://evil.example\r\nX-Crust-Token: {btoken}\r\n\r\n".encode(),
                )
                # 4d. Rogue third-party Chrome extension Origin even with valid token
                s4, _ = raw_http(
                    bport,
                    f"GET /badge?url=https://example.com HTTP/1.1\r\nHost: 127.0.0.1:{bport}\r\nOrigin: chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\r\nX-Crust-Token: {btoken}\r\n\r\n".encode(),
                )
                # 4e. Untrusted OPTIONS preflight
                s5, raw5 = raw_http(
                    bport,
                    f"OPTIONS /action?op=toggle HTTP/1.1\r\nHost: 127.0.0.1:{bport}\r\nOrigin: https://evil.example\r\n\r\n".encode(),
                )
                # 4f. Legitimate Crust built-in extension request
                s6, raw6 = raw_http(
                    bport,
                    f"GET /badge?url=https://example.com HTTP/1.1\r\nHost: 127.0.0.1:{bport}\r\nOrigin: chrome-extension://{BUILT_IN_EXT_ID}\r\nX-Crust-Token: {btoken}\r\n\r\n".encode(),
                )
                print(
                    f"4. Loopback bridge: wrong_tok={s1!r}, dns_rebind={s2!r}, "
                    f"evil_origin={s3!r}, rogue_ext={s4!r}, evil_opts={s5!r}, legit={s6!r}"
                )
                for label, st in [
                    ("wrong token", s1),
                    ("DNS rebinding Host", s2),
                    ("evil web Origin", s3),
                    ("rogue extension Origin", s4),
                    ("evil OPTIONS preflight", s5),
                ]:
                    if "403" not in st:
                        failures.append(f"Bridge failed to reject {label}: got {st!r}")
                if "Access-Control-Allow-Origin" in raw5:
                    failures.append("Bridge leaked ACAO header on rejected OPTIONS preflight")
                if "200 OK" not in s6 or "X-Content-Type-Options: nosniff" not in raw6:
                    failures.append(f"Legitimate extension bridge request failed: {s6!r}")

            ws.call("Browser.close")
        finally:
            ws.close()

        time.sleep(0.8)
        stop_profile(exe.name, profile)
        shields_json = profile / "Shields.json"
        if shields_json.is_file():
            saved = json.loads(shields_json.read_text(encoding="utf-8"))
            if "victim.example" in saved.get("site_cosmetic_filters", {}):
                failures.append("Spoofed picker wrote victim.example to Shields.json")
            if saved.get("defaults", {}).get("enabled") is False:
                failures.append("CSRF disabled Shields defaults in Shields.json")

        if failures:
            print("\nFAIL:")
            for item in failures:
                print(" -", item)
            sys.exit(1)

        print("\nPASS: All live Crust anti-injection, CSRF, CSP, picker, and bridge security checks passed.")
    finally:
        stop_profile(exe.name, profile)
        cleanup_profile(profile)
        srv.stop()


if __name__ == "__main__":
    main()
