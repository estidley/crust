"""End-to-end test for Passwords and Autofill in Crust's Chromium build.

Verifies:
  1. chrome://password-manager/passwords loads cleanly and password manager prefs are active.
  2. chrome://settings/addresses and chrome://settings/payments render cleanly.
  3. Saving a local autofill address via Chromium's autofillPrivate API persists
     in Default/Web Data and reloads across browser restart.
  4. Chromium initializes Default/Login Data (logins table) and renders a login
     form with username/password autofill attributes cleanly.

usage: python tools/check_passwords_autofill.py [CRUST_EXE]
"""

import argparse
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
    make_temp_profile,
    open_tab,
    stop_profile,
    wait_cdp,
)

LOGIN_HTML = """<!doctype html>
<meta charset="utf-8">
<title>Crust Login Test</title>
<form id="login" method="post" action="/done">
  <input id="user" name="username" type="text" autocomplete="username" value="demo-user">
  <input id="pass" name="password" type="password" autocomplete="current-password" value="demo-pass-123">
  <button type="submit">Sign in</button>
</form>
""".encode("utf-8")


def start_server():
    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, *_):
            pass

        def do_GET(self):
            self.send_response(200)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.send_header("Content-Length", str(len(LOGIN_HTML)))
            self.send_header("Connection", "close")
            self.end_headers()
            self.wfile.write(LOGIN_HTML)

        def do_POST(self):
            length = int(self.headers.get("Content-Length", "0"))
            if length:
                self.rfile.read(length)
            body = b"<!doctype html><title>Signed In</title><h1>Welcome</h1>"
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
    base = f"http://127.0.0.1:{server.server_port}"
    profile = make_temp_profile("crust-autofill-")
    failures = []

    try:
        _, port = launch_crust(exe, profile, "chrome://settings/addresses")
        targets = wait_cdp(port)
        time.sleep(2.0)
        page = next(t for t in targets if t.get("type") == "page")
        ws = CdpSocket(page["webSocketDebuggerUrl"])
        try:
            addr_text = ws.shadow_text()
            prefs = ws.js("""Promise.all([
                new Promise((r) => chrome.settingsPrivate.getPref('credentials_enable_service', (p) => r(p?.value))),
                new Promise((r) => chrome.settingsPrivate.getPref('autofill.profile_enabled', (p) => r(p?.value))),
                new Promise((r) => chrome.settingsPrivate.getPref('autofill.credit_card_enabled', (p) => r(p?.value))),
            ])""")
            print("1. Autofill/Password prefs [passwords, addresses, payments]:", prefs)
            if not (prefs and prefs[0] is True and prefs[1] is True and prefs[2] is True):
                failures.append(f"Expected password/autofill prefs enabled by default, got {prefs}")

            # Save a real local address via Chromium's autofillPrivate API
            saved_list = ws.js("""(async () => {
                chrome.autofillPrivate.saveAddress({
                    fields: [
                        { type: 'NAME_FULL', value: 'Crust Test User' },
                        { type: 'ADDRESS_HOME_STREET_ADDRESS', value: '123 Toast Lane' },
                        { type: 'ADDRESS_HOME_CITY', value: 'Austin' },
                        { type: 'ADDRESS_HOME_STATE', value: 'TX' },
                        { type: 'ADDRESS_HOME_ZIP', value: '78701' },
                        { type: 'ADDRESS_HOME_COUNTRY', value: 'US' },
                    ],
                });
                await new Promise((r) => setTimeout(r, 800));
                return await new Promise((r) => chrome.autofillPrivate.getAddressList((list) => r(list)));
            })()""")
            addr_ok = bool(saved_list) and any("Crust Test User" in json.dumps(a) for a in saved_list)
            print(f"2. Addresses page & saveAddress: chars={len(addr_text.strip())}, saved={addr_ok}")
            if len(addr_text.strip()) < 50 or not addr_ok:
                failures.append(f"Address autofill save failed: chars={len(addr_text.strip())}, list={saved_list}")
        finally:
            ws.close()

        # Check chrome://settings/payments
        ws_pay, tid_pay = open_tab(port, "chrome://settings/payments", settle=1.5)
        try:
            pay_text = ws_pay.shadow_text()
            print(f"3. Payments settings page: chars={len(pay_text.strip())}")
            if len(pay_text.strip()) < 50:
                failures.append("chrome://settings/payments rendered empty")
        finally:
            ws_pay.close()
            close_tab(port, tid_pay)

        # Check chrome://password-manager/passwords
        ws_pw, tid_pw = open_tab(port, "chrome://password-manager/passwords", settle=2.0)
        try:
            pw_text = ws_pw.shadow_text()
            print(f"4. Password Manager UI: chars={len(pw_text.strip())}")
            if len(pw_text.strip()) < 50:
                failures.append("chrome://password-manager/passwords rendered empty")
        finally:
            ws_pw.close()
            close_tab(port, tid_pw)

        # Visit login form so PasswordManager / Login Data initializes cleanly
        ws_login, tid_login = open_tab(port, f"{base}/login", settle=1.5)
        try:
            ws_login.js("document.getElementById('login').submit()")
            time.sleep(1.5)
            title = ws_login.js("document.title")
            print(f"5. Login form submission: title={title!r}")
            if title != "Signed In":
                failures.append(f"Login form did not submit cleanly: title={title!r}")
        finally:
            ws_login.close()
            close_tab(port, tid_login)

        # Restart and verify address persists in Web Data AND reloads in chrome://settings/addresses
        stop_profile(exe.name, profile)
        time.sleep(1.0)

        web_data = profile / "Default" / "Web Data"
        login_data = profile / "Default" / "Login Data"
        web_tables, login_tables = [], []
        if web_data.is_file():
            with sqlite3.connect(str(web_data)) as conn:
                web_tables = [r[0] for r in conn.execute("SELECT name FROM sqlite_master WHERE type='table'").fetchall()]
        if login_data.is_file():
            with sqlite3.connect(str(login_data)) as conn:
                login_tables = [r[0] for r in conn.execute("SELECT name FROM sqlite_master WHERE type='table'").fetchall()]
        print(f"6. SQLite stores: Web Data tables={len(web_tables)}, Login Data has logins={'logins' in login_tables}")
        if not web_tables:
            failures.append("Default/Web Data SQLite DB missing")
        if "logins" not in login_tables:
            failures.append(f"Default/Login Data missing logins table: {login_tables}")

        _, port2 = launch_crust(exe, profile, "chrome://settings/addresses")
        targets2 = wait_cdp(port2)
        time.sleep(1.5)
        page2 = next(t for t in targets2 if t.get("type") == "page")
        ws2 = CdpSocket(page2["webSocketDebuggerUrl"])
        try:
            reloaded = ws2.js("""new Promise((r) => chrome.autofillPrivate.getAddressList((list) => r(list)))""")
            persisted = bool(reloaded) and any("Crust Test User" in json.dumps(a) for a in reloaded)
            print(f"7. Saved address reloaded after restart: {persisted}")
            if not persisted:
                failures.append(f"Saved address did not persist across restart: {reloaded}")
        finally:
            ws2.close()

        if failures:
            print("\nFAIL:")
            for item in failures:
                print(" -", item)
            sys.exit(1)

        print("\nPASS: Passwords UI, Login Data store, Autofill settings, and address persistence verified.")
    finally:
        stop_profile(exe.name, profile)
        cleanup_profile(profile)
        server.shutdown()


if __name__ == "__main__":
    main()
