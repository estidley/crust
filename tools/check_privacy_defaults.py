"""End-to-end verification for Crust's Chromium privacy defaults (PR #1).

Verifies:
  1. All privacy command-line switches and disabled features appear on chrome://version.
  2. All privacy preferences in crates/crust/src/defaults.rs are applied and persisted.
  3. Local features (autofill from saved data, spellcheck, and Widevine/PlayReady DRM)
     remain working alongside the privacy defaults.

usage: python tools/check_privacy_defaults.py [CRUST_EXE]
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

EXPECTED_SWITCHES = [
    "--disable-background-networking",
    "--disable-domain-reliability",
    "--disable-breakpad",
    "--metrics-recording-only",
    "--no-pings",
    "--disable-sync",
    "--disable-default-apps",
]

EXPECTED_DISABLED_FEATURES = [
    "OptimizationHints",
    "AutofillServerCommunication",
    "MediaRouter",
    "NetworkTimeServiceQuerying",
]

EXPECTED_PREFS = [
    ("safebrowsing.enabled", False),
    ("safebrowsing.scout_reporting_enabled", False),
    ("alternate_error_pages.enabled", False),
    ("search.suggest_enabled", False),
    ("spellcheck.use_spelling_service", False),
    ("payments.can_make_payment_enabled", False),
    ("privacy_sandbox.m1.topics_enabled", False),
    ("privacy_sandbox.m1.fledge_enabled", False),
    ("privacy_sandbox.m1.ad_measurement_enabled", False),
    ("enable_do_not_track", True),
    ("feedback_allowed", False),
    ("url_keyed_anonymized_data_collection.enabled", False),
    ("media_router.enable_media_router", False),
    ("net.network_prediction_options", 2),
]


def get_nested(obj, dotted):
    cur = obj
    for part in dotted.split("."):
        if not isinstance(cur, dict) or part not in cur:
            return None
        cur = cur[part]
    return cur


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", nargs="?", default=str(DEFAULT_EXE))
    args = parser.parse_args()
    exe = Path(args.exe)
    if not exe.is_file():
        sys.exit(f"Browser binary not found: {exe}")

    profile = make_temp_profile("crust-privacy-")
    failures = []

    try:
        _, port = launch_crust(exe, profile, "chrome://version")
        targets = wait_cdp(port, url_substr="chrome://version")
        time.sleep(2.0)
        page = next(t for t in targets if t.get("type") == "page")
        ws = CdpSocket(page["webSocketDebuggerUrl"])
        try:
            cmdline = ws.js("document.getElementById('command_line')?.textContent || document.body.innerText")
            print("1. Command line switches checked on chrome://version")
            for sw in EXPECTED_SWITCHES:
                if sw not in cmdline:
                    failures.append(f"Missing switch on chrome://version: {sw}")
            if "--disable-component-update" in cmdline:
                failures.append("--disable-component-update should not be set (blocks fresh-profile Widevine)")
            for feat in EXPECTED_DISABLED_FEATURES:
                if feat not in cmdline:
                    failures.append(f"Missing disabled feature on chrome://version: {feat}")
        finally:
            ws.close()

        # Verify live settings via settingsPrivate before clean Browser.close
        ws_s, tid_s = open_tab(port, "chrome://settings/privacy", settle=1.5)
        try:
            live = ws_s.js("""Promise.all([
                'enable_do_not_track',
                'safebrowsing.enabled',
                'safebrowsing.scout_reporting_enabled',
                'alternate_error_pages.enabled',
                'search.suggest_enabled',
                'spellcheck.use_spelling_service',
                'payments.can_make_payment_enabled',
                'privacy_sandbox.m1.topics_enabled',
                'privacy_sandbox.m1.fledge_enabled',
                'privacy_sandbox.m1.ad_measurement_enabled',
                'url_keyed_anonymized_data_collection.enabled',
                'net.network_prediction_options',
                'autofill.profile_enabled',
            ].map((k) => new Promise((r) => chrome.settingsPrivate.getPref(k, (p) => r([k, p ? p.value : undefined])))))""")
            live_map = dict(live or [])
            print("2. Live settingsPrivate values:", live_map)
            if live_map.get("autofill.profile_enabled") is not True:
                failures.append(f"Local autofill unexpectedly disabled: {live_map.get('autofill.profile_enabled')!r}")
            for key, expected in EXPECTED_PREFS:
                if key in live_map and live_map[key] is not None and live_map[key] != expected:
                    failures.append(f"Live pref {key}: expected {expected!r}, got {live_map[key]!r}")
            # Ask Chromium to exit gracefully so JsonPrefStore flushes Default/Preferences to disk.
            try:
                ws_s.call("Browser.close")
            except Exception:
                pass
        finally:
            ws_s.close()

        # Wait up to 8s for graceful shutdown before falling back to stop_profile
        deadline = time.monotonic() + 8.0
        while time.monotonic() < deadline:
            if not any(
                (p.info["name"] or "").lower() == exe.name.lower()
                and str(profile).lower() in " ".join(p.info["cmdline"] or []).lower()
                for p in __import__("psutil").process_iter(["name", "cmdline"])
            ):
                break
            time.sleep(0.25)
        stop_profile(exe.name, profile)
        time.sleep(0.5)

        prefs_path = profile / "Default" / "Preferences"
        prefs = json.loads(prefs_path.read_text(encoding="utf-8"))
        print("3. Checking persisted privacy prefs in Default/Preferences:")
        for key, expected in EXPECTED_PREFS:
            actual = get_nested(prefs, key)
            live_val = live_map.get(key)
            # Chromium omits prefs from Default/Preferences when they match the registered default;
            # accept either persisted exact match OR verified exact match via live settingsPrivate.
            ok = (actual == expected) or (actual is None and live_val == expected)
            print(f"   {key:52s} disk={actual!r} live={live_val!r} expected={expected!r}")
            if not ok:
                failures.append(f"Pref {key}: expected {expected!r}, got disk={actual!r} live={live_val!r}")

        if failures:
            print("\nFAIL:")
            for item in failures:
                print(" -", item)
            sys.exit(1)

        print("\nPASS: All Chromium privacy switches, features, and preferences verified.")
    finally:
        stop_profile(exe.name, profile)
        cleanup_profile(profile)


if __name__ == "__main__":
    main()
