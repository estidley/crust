"""End-to-end test for Crust toast colors, branding, and crust:// internal URLs.

Verifies:
  1. New profiles receive Crust's warm toast accent theme (`#D87839`, signed
     SkColor `-2590663`) while keeping system light/dark mode customizable.
  2. Launching Crust directly with a `crust://` URL (`crust://settings`) works.
  3. Navigating inside Crust to `crust://gpu`, `crust://bookmarks`,
     `crust://discards`, `crust://performance`, and `crust://passwords` loads
     each corresponding Chromium page cleanly.

usage: python tools/check_branding_and_urls.py [CRUST_EXE]
"""

import argparse
import json
import sys
import time
from pathlib import Path

from cdp_helper import (
    DEFAULT_EXE,
    CdpSocket,
    cleanup_profile,
    close_tab,
    launch_crust,
    make_temp_profile,
    open_tab,
    stop_profile,
    wait_cdp,
)

TOAST_AMBER_SKCOLOR = -2590663  # 0xFFD87839


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", nargs="?", default=str(DEFAULT_EXE))
    args = parser.parse_args()
    exe = Path(args.exe)
    if not exe.is_file():
        sys.exit(f"Browser binary not found: {exe}")

    profile = make_temp_profile("crust-brand-")
    failures = []

    try:
        # 1. Startup with crust://settings directly on the command line
        _, port = launch_crust(exe, profile, "crust://settings")
        targets = wait_cdp(port, url_substr="chrome://settings")
        time.sleep(2.0)
        page = next(t for t in targets if t.get("type") == "page")
        ws = CdpSocket(page["webSocketDebuggerUrl"])
        try:
            url = ws.js("location.href")
            theme_id = ws.js("new Promise((r) => chrome.settingsPrivate.getPref('extensions.theme.id', (p) => r(p?.value)))")
            print("1. Startup crust://settings ->", url)
            print("2. extensions.theme.id:", theme_id)
            if not url.startswith("chrome://settings"):
                failures.append(f"crust://settings did not resolve on startup: {url!r}")
            if theme_id != "user_color_theme_id":
                failures.append(f"Expected extensions.theme.id == 'user_color_theme_id', got {theme_id!r}")

            # Check Crust product branding in chrome://settings/help, appearance, and chrome-urls
            ws_help, tid_help = open_tab(port, "crust://settings/help", settle=1.5)
            try:
                help_url = ws_help.js("location.href")
                help_text = ws_help.shadow_text()
                print(f"3. crust://settings/help -> {help_url}, mentions Crust={'Crust' in help_text}")
                if not help_url.startswith("chrome://settings/help") or "Crust" not in help_text:
                    failures.append(f"Branding check failed on {help_url}: snippet={help_text[:200]!r}")
            finally:
                ws_help.close()
                close_tab(port, tid_help)

            ws_app, tid_app = open_tab(port, "crust://settings/appearance", settle=1.5)
            try:
                app_text = ws_app.shadow_text()
                has_crust_colors = "Crust Colors" in app_text
                has_chrome_leak = "Chrome Colors" in app_text or "Chrome Panels" in app_text
                print(f"3b. crust://settings/appearance -> has_crust_colors={has_crust_colors}, has_chrome_leak={has_chrome_leak}")
                if has_chrome_leak or not has_crust_colors:
                    failures.append(f"Appearance branding check failed: has_crust_colors={has_crust_colors}, has_chrome_leak={has_chrome_leak}")
            finally:
                ws_app.close()
                close_tab(port, tid_app)

            ws_urls, tid_urls = open_tab(port, "crust://crust-urls", settle=1.5)
            try:
                urls_title = ws_urls.js("document.title") or ""
                urls_text = ws_urls.shadow_text()
                print(f"3c. crust://crust-urls -> title={urls_title!r}, has_crust_heading={'List of Crust URLs' in urls_text}")
                if "Crust URLs" not in urls_title or "List of Crust URLs" not in urls_text:
                    failures.append(f"crust://crust-urls branding failed: title={urls_title!r}")
            finally:
                ws_urls.close()
                close_tab(port, tid_urls)

            # 4. Test navigating to crust:// internal URLs and chrome:// shorthand aliases
            routes = [
                ("chrome://help", "chrome://settings/help"),
                ("chrome://help/", "chrome://settings/help"),
                ("crust://help", "chrome://settings/help"),
                ("chrome://passwords", "chrome://password-manager/passwords"),
                ("chrome://performance", "chrome://settings/performance"),
                ("crust://gpu", "chrome://gpu/"),
                ("crust://bookmarks", "chrome://bookmarks/"),
                ("crust://discards", "chrome://discards/"),
                ("crust://performance", "chrome://settings/performance"),
                ("crust://passwords", "chrome://password-manager/passwords"),
            ]
            for src_url, expected_prefix in routes:
                ws_t, tid_t = open_tab(port, src_url, settle=1.8)
                try:
                    actual = ws_t.js("location.href")
                    chars = len(ws_t.shadow_text().strip())
                    ok = actual.startswith(expected_prefix) and chars > 30
                    print(f"4. {src_url:22s} -> {actual} (chars={chars})")
                    if not ok:
                        failures.append(f"{src_url} expected {expected_prefix}*, got {actual!r} (chars={chars})")
                finally:
                    ws_t.close()
                    close_tab(port, tid_t)
        finally:
            ws.close()

        # Verify Chromium preserved Crust's toast accent color in Default/Preferences
        stop_profile(exe.name, profile)
        time.sleep(0.8)
        prefs = json.loads((profile / "Default" / "Preferences").read_text(encoding="utf-8"))
        btheme = prefs.get("browser", {}).get("theme", {})
        etheme = prefs.get("extensions", {}).get("theme", {})
        print("5. Persisted toast theme:", btheme, etheme)
        if not (
            etheme.get("id") == "user_color_theme_id"
            and btheme.get("user_color2") == TOAST_AMBER_SKCOLOR
            and btheme.get("follows_system_colors") is False
        ):
            failures.append(f"Persisted toast theme mismatch: browser.theme={btheme}, extensions.theme={etheme}")

        if failures:
            print("\nFAIL:")
            for item in failures:
                print(" -", item)
            sys.exit(1)

        print("\nPASS: Crust toast theme colors, product branding, and crust:// internal URLs verified.")
    finally:
        stop_profile(exe.name, profile)
        cleanup_profile(profile)


if __name__ == "__main__":
    main()
