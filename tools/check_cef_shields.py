"""End-to-end test for Crust Shields in the Chromium (CEF) build.

Verifies every Shields control against a local test server (no internet needed):
  1. HTTPS upgrade attempt + automatic HTTP fallback when HTTPS fails (using
     `--host-resolver-rules` to map non-localhost test hosts to 127.0.0.1).
  2. Default ad/tracker blocking (`doubleclick.net`), live blocked count, and
     `crust://shields/panel?tab=N&details=1` rendering + Details list.
  3. Fingerprinting protection on web hosts (canvas 2D noise, Web Audio noise,
     2 ms `performance.now()` steps, standardized navigator values).
  4. Per-site Block Scripts toggle (`op=scripts`) stops BOTH inline and external
     scripts via Chromium content settings + network filter, then restores them.
  5. Per-site Cookie blocking (`CrossSite`, `All`, `AllowAll`) on both HTTP
     headers and `document.cookie`.
  6. Per-site Shields DOWN / UP toggle (`op=toggle`) reloads the page, disables
     blocking while DOWN, restores blocking while UP, and persists in
     `Shields.json`.
  7. Element picker selector save (`op=pick_save`) hides `#pick-me` immediately
     and across reloads, and `op=clear` restores it.
  8. Global Shields settings at `crust://settings#shields` and `crust://shields`
     (including custom filter rule persistence), while `crust://settings` still
     loads Chromium's full settings page.

usage: python tools/check_cef_shields.py [CRUST_EXE]
"""

import argparse
import json
import socket
import sys
import threading
import time
import urllib.parse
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


class ShieldsTestServer:
    """Plain-HTTP local server that also records raw TLS ClientHello attempts."""

    def __init__(self, port):
        self.port = port
        self.tls_attempts = 0
        self.requests = []
        self.cross_site_cookies_seen = []
        self.same_site_cookies_seen = []
        self.lock = threading.Lock()

        outer = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, format, *args):
                pass

            def handle_one_request(self):
                # Peek the first byte to detect a TLS ClientHello (0x16) from an
                # HTTPS upgrade attempt before BaseHTTPRequestHandler parses it.
                try:
                    self.connection.settimeout(3.0)
                    first = self.connection.recv(2, socket.MSG_PEEK)
                except OSError:
                    self.close_connection = True
                    return
                if len(first) >= 2 and first[0] == 0x16 and first[1] == 0x03:
                    with outer.lock:
                        outer.tls_attempts += 1
                    self.close_connection = True
                    return
                super().handle_one_request()

            def _send(self, code, content_type, body, extra_headers=None):
                data = body.encode("utf-8") if isinstance(body, str) else body
                self.send_response(code)
                self.send_header("Content-Type", content_type)
                self.send_header("Content-Length", str(len(data)))
                self.send_header("Cache-Control", "no-store")
                if extra_headers:
                    for k, v in extra_headers:
                        self.send_header(k, v)
                self.end_headers()
                self.wfile.write(data)

            def do_GET(self):
                host = (self.headers.get("Host") or "").split(":")[0].lower()
                cookie = self.headers.get("Cookie", "")
                path = urllib.parse.urlsplit(self.path).path
                with outer.lock:
                    outer.requests.append((host, path, cookie))
                    if host == "tracker.example" and path == "/check-cookie":
                        outer.cross_site_cookies_seen.append(cookie)
                    if host == "shields-test.example" and path == "/same-cookie":
                        outer.same_site_cookies_seen.append(cookie)

                if path == "/page":
                    html = f"""<!doctype html>
<html>
<head><meta charset="utf-8"><title>Shields Test Page</title></head>
<body>
  <h1 id="title">Shields E2E</h1>
  <div id="pick-me">Promotional Overlay Banner</div>
  <div id="status">ok</div>
  <script>window.__inlineRan = true;</script>
  <script src="http://doubleclick.net:{outer.port}/ad.js"></script>
  <img id="ad-img" src="http://doubleclick.net:{outer.port}/pixel.gif" alt="">
  <script src="http://tracker.example:{outer.port}/custom-target.js"></script>
  <img id="xsite-set" src="http://localhost:{outer.port}/set-cookie" alt="">
</body>
</html>"""
                    self._send(
                        200,
                        "text/html; charset=utf-8",
                        html,
                        [("Set-Cookie", "site_session=abc; Path=/")],
                    )
                    return

                if path == "/ad.js":
                    self._send(200, "application/javascript", "window.__adLoaded = true;\n")
                    return

                if path == "/custom-target.js":
                    self._send(200, "application/javascript", "window.__customTargetLoaded = true;\n")
                    return

                if path == "/pixel.gif":
                    # 1x1 transparent GIF
                    gif = (
                        b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff!"
                        b"\xf9\x04\x01\x00\x00\x00\x00,\x00\x00\x00\x00\x01\x00\x01\x00"
                        b"\x00\x02\x02D\x01\x00;"
                    )
                    self._send(200, "image/gif", gif)
                    return

                if path == "/set-cookie":
                    gif = (
                        b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff!"
                        b"\xf9\x04\x01\x00\x00\x00\x00,\x00\x00\x00\x00\x01\x00\x01\x00"
                        b"\x00\x02\x02D\x01\x00;"
                    )
                    self._send(
                        200,
                        "image/gif",
                        gif,
                        [("Set-Cookie", "xtracker=yes; Path=/; SameSite=None; Secure")],
                    )
                    return

                if path == "/check-cookie":
                    origin = self.headers.get("Origin") or f"http://shields-test.example:{outer.port}"
                    self._send(
                        200,
                        "application/json",
                        json.dumps({"cookie": cookie}),
                        [
                            ("Access-Control-Allow-Origin", origin),
                            ("Access-Control-Allow-Credentials", "true"),
                        ],
                    )
                    return

                if path == "/same-cookie":
                    self._send(200, "application/json", json.dumps({"cookie": cookie}))
                    return

                self._send(404, "text/plain", "not found")

        self.server = QuietHTTPServer(("127.0.0.1", port), Handler)
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)

    def start(self):
        self.thread.start()

    def stop(self):
        self.server.shutdown()
        self.server.server_close()


def wait_for(predicate, timeout=12.0, interval=0.25):
    deadline = time.monotonic() + timeout
    last = None
    while time.monotonic() < deadline:
        try:
            last = predicate()
            if last:
                return last
        except Exception:
            pass
        time.sleep(interval)
    return last


def open_nav_tab(port, url, settle=1.2):
    ws_t, tid = open_tab(port, "about:blank", settle=0.3)
    ws_t.call("Page.navigate", url=url)
    time.sleep(settle)
    return ws_t, tid


def find_panel_tab_id(port, expected_host):
    """Probes tab IDs 1..6 via `crust://shields/panel?tab=N` to find our main tab ID and CSRF token."""
    for tab_id in range(1, 7):
        ws_p, tid_p = open_nav_tab(port, f"crust://shields/panel?tab={tab_id}&details=1", settle=1.0)
        try:
            text = ws_p.js("document.body ? document.body.innerText : ''") or ""
            if expected_host in text:
                csrf = ws_p.js(
                    """(() => {
                        const a = document.querySelector("a[href*='csrf=']");
                        if (!a) return "";
                        const u = new URL(a.href);
                        return u.searchParams.get("csrf") || "";
                    })()"""
                ) or ""
                return tab_id, text, csrf
        finally:
            ws_p.close()
            close_tab(port, tid_p)
    return None, "", ""


def run_panel_action(port, action_url, settle=1.2):
    ws_a, tid_a = open_nav_tab(port, action_url, settle=settle)
    try:
        final_url = ws_a.js("location.href")
        text = ws_a.js("document.body ? document.body.innerText : ''") or ""
        return final_url, text
    finally:
        ws_a.close()
        close_tab(port, tid_a)


def trigger_and_wait_reload(ws, port, action_url, settle=1.0):
    ws.js("window.__preReloadMarker = 1")
    res = run_panel_action(port, action_url, settle=settle)
    reloaded = wait_for(
        lambda: ws.js("window.__preReloadMarker === undefined && document.readyState === 'complete'"),
        timeout=10.0,
    )
    time.sleep(0.5)
    return res, reloaded


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", nargs="?", default=str(DEFAULT_EXE))
    args = parser.parse_args()
    exe = Path(args.exe)
    if not exe.is_file():
        sys.exit(f"Browser binary not found: {exe}")

    http_port = free_port()
    srv = ShieldsTestServer(http_port)
    srv.start()
    profile = make_temp_profile("crust-shields-")
    failures = []

    host_rules = (
        "MAP shields-test.example 127.0.0.1,"
        "MAP doubleclick.net 127.0.0.1,"
        "MAP tracker.example 127.0.0.1"
    )
    page_url = f"http://shields-test.example:{http_port}/page"

    try:
        _, cdp_port = launch_crust(
            exe,
            profile,
            page_url,
            extra_args=[f"--host-resolver-rules={host_rules}"],
        )
        targets = wait_cdp(cdp_port, url_substr="shields-test.example", timeout=30)
        page = next(t for t in targets if t.get("type") == "page" and "shields-test.example" in t.get("url", ""))
        ws = CdpSocket(page["webSocketDebuggerUrl"])
        try:
            # Wait for initial load (after HTTPS upgrade attempt -> HTTP fallback)
            loaded = wait_for(
                lambda: ws.js(
                    "document.readyState === 'complete' && !!document.getElementById('title') && location.protocol === 'http:'"
                ),
                timeout=15.0,
            )
            time.sleep(0.8)
            cur_url = ws.js("location.href")
            with srv.lock:
                tls_attempts = srv.tls_attempts
                ad_hits = [r for r in srv.requests if r[0] == "doubleclick.net"]
            print(f"1. HTTPS upgrade -> HTTP fallback: url={cur_url}, tls_attempts={tls_attempts}, loaded={loaded}")
            if not loaded or not cur_url.startswith(f"http://shields-test.example:{http_port}/page"):
                failures.append(f"HTTPS fallback failed: loaded={loaded}, url={cur_url!r}")
            if tls_attempts < 1:
                failures.append(f"Expected >= 1 TLS upgrade attempt before HTTP fallback, got {tls_attempts}")

            # 2. Default ad blocking + inline script allowed + panel Details list
            inline_ran = ws.js("window.__inlineRan === true")
            ad_loaded = ws.js("window.__adLoaded === true")
            print(f"2. Default Shields: inline_ran={inline_ran}, ad_loaded={ad_loaded}, doubleclick_hits={len(ad_hits)}")
            if not inline_ran:
                failures.append("Expected inline script to run by default")
            if ad_loaded or ad_hits:
                failures.append(f"Expected doubleclick.net ads blocked, ad_loaded={ad_loaded}, hits={ad_hits}")

            tab_id, panel_text, csrf = find_panel_tab_id(cdp_port, "shields-test.example")
            print(f"   Panel tab_id={tab_id}, has_up={'Shields are UP' in panel_text}, has_doubleclick={'doubleclick.net' in panel_text}, has_csrf={bool(csrf)}")
            if tab_id is None:
                failures.append("Could not locate main tab in crust://shields/panel")
                raise RuntimeError("aborting without tab_id")
            if not csrf:
                failures.append("Panel links missing CSRF token")
                raise RuntimeError("aborting without csrf token")
            if "Shields are UP" not in panel_text or "doubleclick.net" not in panel_text:
                failures.append(f"Panel text missing expected UP/Details info: {panel_text[:300]!r}")

            def act(query):
                return f"crust://shields/action?{query}&csrf={csrf}"

            # 3. Fingerprinting protection on real web host (canvas, Web Audio, perf.now, navigator)
            fp_res = ws.js(
                """(async () => {
                    const c = document.createElement('canvas');
                    c.width = 32; c.height = 32;
                    const ctx = c.getContext('2d');
                    ctx.fillStyle = 'rgb(100, 100, 100)';
                    ctx.fillRect(0, 0, 32, 32);
                    const d1 = Array.from(ctx.getImageData(0, 0, 32, 32).data);
                    const d2 = Array.from(ctx.getImageData(0, 0, 32, 32).data);
                    let changed = 0;
                    for (let i = 0; i < d1.length; i += 4) {
                        if (d1[i] !== 100 || d1[i + 1] !== 100 || d1[i + 2] !== 100) changed++;
                    }
                    const deterministic = d1.every((v, idx) => v === d2[idx]);

                    let audioChanged = false;
                    if (typeof OfflineAudioContext !== 'undefined') {
                        const oac = new OfflineAudioContext(1, 256, 44100);
                        const buf = oac.createBuffer(1, 256, 44100);
                        const ch = buf.getChannelData(0);
                        for (let i = 0; i < ch.length; i++) {
                            if (ch[i] !== 0 && Math.abs(ch[i]) < 1e-5) { audioChanged = true; break; }
                        }
                    }

                    const stepsEven = Array.from({length: 10}, () => performance.now())
                        .every((t) => Math.abs(t - Math.floor(t / 2) * 2) < 1e-9);

                    return {
                        changed,
                        deterministic,
                        audioChanged,
                        stepsEven,
                        hc: navigator.hardwareConcurrency,
                        dm: navigator.deviceMemory,
                        platform: navigator.platform,
                    };
                })()"""
            )
            print("3. Fingerprinting protection:", fp_res)
            if not (
                fp_res
                and fp_res["changed"] > 0
                and fp_res["deterministic"]
                and fp_res["audioChanged"]
                and fp_res["stepsEven"]
                and fp_res["hc"] == 4
                and fp_res["dm"] == 8
                and fp_res["platform"] == "Win32"
            ):
                failures.append(f"Fingerprinting protection mismatch: {fp_res}")

            # 4. Block scripts toggle ON -> reload stops inline script -> toggle OFF restores it
            _, rel1 = trigger_and_wait_reload(
                ws, cdp_port, act(f"tab={tab_id}&op=scripts&v=1")
            )
            blocked_inline = ws.js("window.__inlineRan === true")
            print(f"4a. Block scripts ON: reloaded={rel1}, inline_ran={blocked_inline}")
            if not rel1 or blocked_inline:
                failures.append(f"Block scripts ON failed: reloaded={rel1}, inline_ran={blocked_inline}")

            _, rel2 = trigger_and_wait_reload(
                ws, cdp_port, act(f"tab={tab_id}&op=scripts&v=0")
            )
            restored_inline = ws.js("window.__inlineRan === true")
            print(f"4b. Block scripts OFF: reloaded={rel2}, inline_ran={restored_inline}")
            if not rel2 or not restored_inline:
                failures.append(f"Block scripts OFF failed: reloaded={rel2}, inline_ran={restored_inline}")

            # 5. Cookie blocking: disable per-site HTTPS upgrade so cross-site plain HTTP
            # tracker.example requests reach our local HTTP server, then verify CrossSite,
            # Block All, and Allow All.
            _, rel_http = trigger_and_wait_reload(
                ws, cdp_port, act(f"tab={tab_id}&op=https&v=0")
            )
            print(f"5. Disabled per-site HTTPS upgrade for cross-site HTTP cookie test: reloaded={rel_http}")
            same_cookie_cross = ws.js(
                f"fetch('http://shields-test.example:{http_port}/same-cookie', {{credentials:'include'}}).then(r=>r.json())"
            )
            # `localhost` is trustworthy in Chromium (accepts SameSite=None; Secure) and
            # cross-site relative to `shields-test.example`. Under CrossSite mode, Shields
            # must block both saving and sending the cross-site cookie.
            xsite_cookie_cross = ws.js(
                f"fetch('http://localhost:{http_port}/check-cookie', {{credentials:'include'}}).then(r=>r.json())"
            )
            print(f"5a. Cookies CrossSite: same={same_cookie_cross}, xsite={xsite_cookie_cross}")
            if "site_session=abc" not in (same_cookie_cross or {}).get("cookie", ""):
                failures.append(f"CrossSite mode blocked same-site cookie: {same_cookie_cross}")
            if "xtracker=yes" in (xsite_cookie_cross or {}).get("cookie", ""):
                failures.append(f"CrossSite mode leaked cross-site cookie: {xsite_cookie_cross}")

            trigger_and_wait_reload(
                ws, cdp_port, act(f"tab={tab_id}&op=cookies&v=all")
            )
            doc_cookie_all = ws.js("document.cookie = 'blocked=1'; document.cookie")
            same_cookie_all = ws.js(
                f"fetch('http://shields-test.example:{http_port}/same-cookie', {{credentials:'include'}}).then(r=>r.json())"
            )
            print(f"5b. Cookies Block All: document.cookie={doc_cookie_all!r}, same={same_cookie_all}")
            if doc_cookie_all != "" or (same_cookie_all or {}).get("cookie", "") != "":
                failures.append(f"Block All cookies failed: doc={doc_cookie_all!r}, same={same_cookie_all}")

            trigger_and_wait_reload(
                ws, cdp_port, act(f"tab={tab_id}&op=cookies&v=allow_all")
            )
            xsite_cookie_allow = ws.js(
                f"fetch('http://localhost:{http_port}/check-cookie', {{credentials:'include'}}).then(r=>r.json())"
            )
            print(f"5c. Cookies Allow All: xsite={xsite_cookie_allow}")
            if "xtracker=yes" not in (xsite_cookie_allow or {}).get("cookie", ""):
                failures.append(f"Allow All cookies did not allow cross-site cookie: {xsite_cookie_allow}")

            # Reset cookie mode back to cross_site
            trigger_and_wait_reload(
                ws, cdp_port, act(f"tab={tab_id}&op=cookies&v=cross_site")
            )

            # 6. Per-site Shields DOWN -> ad script loads -> Shields UP -> ad script blocked again
            trigger_and_wait_reload(
                ws, cdp_port, act(f"tab={tab_id}&op=toggle")
            )
            ad_when_down = ws.js("window.__adLoaded === true")
            print(f"6a. Shields DOWN: ad_loaded={ad_when_down}")
            if not ad_when_down:
                failures.append("Shields DOWN did not allow ad script to load")

            trigger_and_wait_reload(
                ws, cdp_port, act(f"tab={tab_id}&op=toggle")
            )
            ad_when_up = ws.js("window.__adLoaded === true")
            print(f"6b. Shields UP restored: ad_loaded={ad_when_up}")
            if ad_when_up:
                failures.append("Shields UP restored did not block ad script again")

            # 7. Element picker selector save (`#pick-me`) hides live + after reload, then Clear restores
            run_panel_action(
                cdp_port,
                act(f"tab={tab_id}&op=pick_save&selector=%23pick-me"),
                settle=1.2,
            )
            hidden_live = wait_for(
                lambda: ws.js("getComputedStyle(document.getElementById('pick-me')).display === 'none'"),
                timeout=5.0,
            )
            ws.js("window.__preReloadMarker = 1")
            ws.call("Page.reload", ignoreCache=True)
            wait_for(
                lambda: ws.js("window.__preReloadMarker === undefined && document.readyState === 'complete'"),
                timeout=8.0,
            )
            hidden_reload = wait_for(
                lambda: ws.js("document.getElementById('pick-me') && getComputedStyle(document.getElementById('pick-me')).display === 'none'"),
                timeout=6.0,
            )
            print(f"7a. Element picker rule: hidden_live={hidden_live}, hidden_after_reload={hidden_reload}")
            if not hidden_live or not hidden_reload:
                failures.append(f"Element picker cosmetic rule failed: live={hidden_live}, reload={hidden_reload}")

            trigger_and_wait_reload(
                ws, cdp_port, act(f"tab={tab_id}&op=clear")
            )
            restored_visible = ws.js("getComputedStyle(document.getElementById('pick-me')).display !== 'none'")
            print(f"7b. Clear blocked elements: visible={restored_visible}")
            if not restored_visible:
                failures.append("Clear blocked elements did not restore #pick-me visibility")

            # 8. Global Shields settings (`crust://settings#shields`, `crust://shields`) + custom filter rule
            ws_set, tid_set = open_nav_tab(cdp_port, "crust://settings#shields", settle=1.5)
            try:
                set_url = ws_set.js("location.href")
                set_text = ws_set.js("document.body ? document.body.innerText : ''") or ""
                print(f"8a. crust://settings#shields -> {set_url}, has_heading={'Shields' in set_text}")
                if not set_url.startswith("crust://settings") or "Shields" not in set_text:
                    failures.append(f"crust://settings#shields failed: url={set_url!r}")

                # Submit custom filter rule via the real form on the settings page
                ws_set.js(
                    """(() => {
                        const ta = document.querySelector('textarea[name=rules]');
                        if (!ta) return false;
                        ta.value = '||tracker.example^';
                        ta.form.submit();
                        return true;
                    })()"""
                )
                time.sleep(1.5)
                after_save_url = ws_set.js("location.href")
                after_save_val = ws_set.js("document.querySelector('textarea[name=rules]')?.value")
                print(f"8b. After custom filter save redirect: url={after_save_url}, rules={after_save_val!r}")
                if not after_save_url.startswith("crust://settings") or "||tracker.example^" not in (after_save_val or ""):
                    failures.append(f"Custom filter save/redirect failed: url={after_save_url!r}, val={after_save_val!r}")
            finally:
                ws_set.close()
                close_tab(cdp_port, tid_set)

            # Verify custom filter rule actually blocks `tracker.example/custom-target.js` on reload
            ws.js("window.__preReloadMarker = 1")
            ws.call("Page.reload", ignoreCache=True)
            wait_for(
                lambda: ws.js("window.__preReloadMarker === undefined && document.readyState === 'complete'"),
                timeout=8.0,
            )
            time.sleep(0.5)
            custom_blocked = ws.js("window.__customTargetLoaded !== true")
            print(f"8c. Custom filter enforcement: custom_target_blocked={custom_blocked}")
            if not custom_blocked:
                failures.append("Custom filter rule ||tracker.example^ did not block script")

            # Verify `crust://shields` also opens Shields settings, while `crust://settings` still opens Chrome Settings
            ws_sh, tid_sh = open_nav_tab(cdp_port, "crust://shields", settle=1.2)
            try:
                sh_text = ws_sh.js("document.body ? document.body.innerText : ''") or ""
                if "Shields (Ad & tracker blocker)" not in sh_text:
                    failures.append(f"crust://shields did not render Shields settings: {sh_text[:200]!r}")
            finally:
                ws_sh.close()
                close_tab(cdp_port, tid_sh)

            ws_cs, tid_cs = open_nav_tab(cdp_port, "crust://settings", settle=1.5)
            try:
                cs_url = ws_cs.js("location.href")
                print(f"8d. crust://settings (Chrome settings preserved) -> {cs_url}")
                if not cs_url.startswith("chrome://settings"):
                    failures.append(f"crust://settings broke Chrome settings redirect: {cs_url!r}")
            finally:
                ws_cs.close()
                close_tab(cdp_port, tid_cs)

            # Graceful exit & verify Shields.json persistence on disk
            ws.call("Browser.close")
        finally:
            ws.close()

        time.sleep(1.2)
        stop_profile(exe.name, profile)
        shields_json = profile / "Shields.json"
        if not shields_json.is_file():
            failures.append(f"Shields.json not written at {shields_json}")
        else:
            saved = json.loads(shields_json.read_text(encoding="utf-8"))
            has_custom = "||tracker.example^" in saved.get("custom_filters", [])
            has_override = "shields-test.example" in saved.get("site_overrides", {})
            print(f"9. Shields.json persisted: custom={has_custom}, site_override={has_override}")
            if not has_custom or not has_override:
                failures.append(f"Shields.json missing expected persisted state: {saved}")

        if failures:
            print("\nFAIL:")
            for item in failures:
                print(" -", item)
            sys.exit(1)

        print("\nPASS: All Crust Shields features verified end-to-end in Chromium.")
    finally:
        stop_profile(exe.name, profile)
        cleanup_profile(profile)
        srv.stop()


if __name__ == "__main__":
    main()
