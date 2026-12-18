"""End-to-end test for Windows default browser registration and sign-in startup.

Exercises crust.exe's Windows HKCU integration flags directly and verifies the
exact Windows registry entries via `winreg`, restoring any pre-existing state
when finished.

usage: python tools/check_windows_integration.py [CRUST_EXE]
"""

import argparse
import subprocess
import sys
import winreg
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
DEFAULT_EXE = REPO / "target/bundle/release/crust.exe"

RUN_KEY = r"Software\Microsoft\Windows\CurrentVersion\Run"
REGISTERED_APPS_KEY = r"Software\RegisteredApplications"
CAPABILITIES_KEY = r"Software\Clients\StartMenuInternet\Crust\Capabilities"
PROG_ID_CMD_KEY = r"Software\Classes\CrustHTML\shell\open\command"


def read_reg(path, name=None):
    try:
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, path, 0, winreg.KEY_READ) as key:
            val, _ = winreg.QueryValueEx(key, name or "")
            return val
    except FileNotFoundError:
        return None


def restore_value(path, name, prev):
    if prev is None:
        try:
            with winreg.OpenKey(winreg.HKEY_CURRENT_USER, path, 0, winreg.KEY_SET_VALUE) as key:
                winreg.DeleteValue(key, name)
        except FileNotFoundError:
            pass
    else:
        with winreg.CreateKey(winreg.HKEY_CURRENT_USER, path) as key:
            winreg.SetValueEx(key, name, 0, winreg.REG_SZ, prev)


def run_flag(exe, flag):
    res = subprocess.run([str(exe), flag], capture_output=True, text=True, timeout=15)
    return res.returncode


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", nargs="?", default=str(DEFAULT_EXE))
    args = parser.parse_args()
    exe = Path(args.exe).resolve()
    if not exe.is_file():
        sys.exit(f"Browser binary not found: {exe}")

    prev_run = read_reg(RUN_KEY, "Crust")
    prev_reg = read_reg(REGISTERED_APPS_KEY, "Crust")
    failures = []

    try:
        # 1. Start with Windows: enable -> check status & HKCU Run -> disable -> check status
        rc_en = run_flag(exe, "--enable-startup")
        run_val = read_reg(RUN_KEY, "Crust")
        rc_st_on = run_flag(exe, "--startup-status")
        print(f"1. Enable startup: rc={rc_en}, status_rc={rc_st_on}, HKCU Run={run_val!r}")
        if rc_en != 0 or rc_st_on != 0 or run_val != f'"{exe}"':
            failures.append(f"Enable startup failed: rc={rc_en}, st={rc_st_on}, val={run_val!r}")

        rc_dis = run_flag(exe, "--disable-startup")
        run_after = read_reg(RUN_KEY, "Crust")
        rc_st_off = run_flag(exe, "--startup-status")
        print(f"2. Disable startup: rc={rc_dis}, status_rc={rc_st_off}, HKCU Run={run_after!r}")
        if rc_dis != 0 or rc_st_off == 0 or run_after is not None:
            failures.append(f"Disable startup failed: rc={rc_dis}, st={rc_st_off}, val={run_after!r}")

        # 2. Default browser registration: register -> verify Capabilities, ProgID, URL/File associations
        rc_reg = run_flag(exe, "--register-default-browser")
        reg_app = read_reg(REGISTERED_APPS_KEY, "Crust")
        cap_name = read_reg(CAPABILITIES_KEY, "ApplicationName")
        http_assoc = read_reg(CAPABILITIES_KEY + r"\URLAssociations", "http")
        https_assoc = read_reg(CAPABILITIES_KEY + r"\URLAssociations", "https")
        html_assoc = read_reg(CAPABILITIES_KEY + r"\FileAssociations", ".html")
        pdf_assoc = read_reg(CAPABILITIES_KEY + r"\FileAssociations", ".pdf")
        prog_cmd = read_reg(PROG_ID_CMD_KEY, None)
        print(
            f"3. Register default browser: rc={rc_reg}, RegisteredApp={reg_app!r}, "
            f"http={http_assoc!r}, https={https_assoc!r}, .html={html_assoc!r}, .pdf={pdf_assoc!r}"
        )
        expected_cmd = f'"{exe}" -- "%1"'
        if not (
            rc_reg == 0
            and reg_app == CAPABILITIES_KEY
            and cap_name == "Crust"
            and http_assoc == "CrustHTML"
            and https_assoc == "CrustHTML"
            and html_assoc == "CrustHTML"
            and pdf_assoc == "CrustHTML"
            and prog_cmd == expected_cmd
        ):
            failures.append(f"Default browser registration incomplete: prog_cmd={prog_cmd!r}")

        # 3. Default browser status flag returns cleanly (0 if CrustHTML is UserChoice, 1 otherwise)
        rc_def = run_flag(exe, "--is-default-browser")
        print(f"4. --is-default-browser exit code: {rc_def} (0=default, 1=not default)")
        if rc_def not in (0, 1):
            failures.append(f"Unexpected --is-default-browser rc={rc_def}")

        # 4. Unregister cleans up all Crust HKCU registration keys
        rc_unreg = run_flag(exe, "--unregister-default-browser")
        reg_after = read_reg(REGISTERED_APPS_KEY, "Crust")
        cap_after = read_reg(CAPABILITIES_KEY, "ApplicationName")
        prog_after = read_reg(PROG_ID_CMD_KEY, None)
        print(f"5. Unregister default browser: rc={rc_unreg}, remaining={(reg_after, cap_after, prog_after)}")
        if rc_unreg != 0 or reg_after is not None or cap_after is not None or prog_after is not None:
            failures.append(f"Unregister left keys behind: {(reg_after, cap_after, prog_after)}")

        if failures:
            print("\nFAIL:")
            for item in failures:
                print(" -", item)
            sys.exit(1)

        print("\nPASS: Windows default browser registration and start-with-Windows integration verified.")
    finally:
        restore_value(RUN_KEY, "Crust", prev_run)
        if prev_reg is not None:
            run_flag(exe, "--register-default-browser")


if __name__ == "__main__":
    main()
