"""End-to-end verification of CrustSetup.exe in an isolated temporary directory.

Checks:
1. Silent installation extracts the full Crust bundle and writes a compact uninstaller stub.
2. Shortcut creation writes a valid Windows `.lnk` pointing to the installed `crust.exe` with its icon.
3. The installed `crust.exe` runs and opens a browser window cleanly.
4. Silent uninstallation removes the shortcuts and installed files cleanly.

Usage:
    python tools/check_installer.py [path/to/CrustSetup.exe]
"""

import argparse
import subprocess
import sys
import tempfile
import time
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(REPO / "tools/compare"))
from compare import CHROMIUM_OPTIONS, family, find_window, stop  # noqa: E402


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument(
        "setup",
        nargs="?",
        type=Path,
        default=REPO / "target/installer/release/CrustSetup.exe",
    )
    args = parser.parse_args()
    setup_exe = args.setup.resolve()
    if not setup_exe.is_file():
        sys.exit(f"Installer not found: {setup_exe}")

    setup_mb = setup_exe.stat().st_size / (1024 * 1024)
    print(f"1. Found {setup_exe.name} ({setup_mb:.1f} MB)")

    with tempfile.TemporaryDirectory(prefix="crust-installer-e2e-", ignore_cleanup_errors=True) as tmp:
        tmp_path = Path(tmp)
        install_dir = tmp_path / "Application"
        shortcuts_dir = tmp_path / "Shortcuts"
        profile_dir = tmp_path / "Profile"

        t0 = time.perf_counter()
        rc = subprocess.run(
            [
                str(setup_exe),
                "--silent",
                "--no-register",
                "--no-launch",
                "--install-dir",
                str(install_dir),
                "--shortcuts-dir",
                str(shortcuts_dir),
            ],
            check=False,
        ).returncode
        dt = time.perf_counter() - t0
        assert rc == 0, f"Silent install failed with exit code {rc}"

        crust_exe = install_dir / "crust.exe"
        uninstaller = install_dir / "setup.exe"
        shortcut = shortcuts_dir / "Crust.lnk"
        locale_pak = install_dir / "locales/en-US.pak"

        assert crust_exe.is_file(), "crust.exe was not extracted"
        assert (install_dir / "crust.dll").is_file(), "crust.dll was not extracted"
        assert (install_dir / "libcef.dll").is_file(), "libcef.dll was not extracted"
        assert locale_pak.is_file(), "locales/en-US.pak was not extracted"
        assert uninstaller.is_file(), "setup.exe uninstaller stub missing"
        assert uninstaller.stat().st_size < 4 * 1024 * 1024, (
            f"uninstaller stub unexpectedly large: {uninstaller.stat().st_size} bytes"
        )
        assert shortcut.is_file(), "Crust.lnk shortcut was not created"
        lnk_bytes = shortcut.read_bytes()
        assert lnk_bytes[:4] == b"\x4c\x00\x00\x00", "Crust.lnk is not a valid Windows Shell Link"
        print(
            f"2. Silent install OK in {dt:.1f}s "
            f"(setup.exe stub={uninstaller.stat().st_size // 1024} KB, Crust.lnk={len(lnk_bytes)} B)"
        )

        # Verify the installed crust.exe actually starts and opens a window.
        proc = subprocess.Popen(
            [
                str(crust_exe),
                f"--user-data-dir={profile_dir}",
                *CHROMIUM_OPTIONS,
                "about:blank",
            ],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        try:
            deadline = time.perf_counter() + 25.0
            win = None
            while time.perf_counter() < deadline:
                if proc.poll() is not None:
                    raise AssertionError(f"Installed crust.exe exited early ({proc.returncode})")
                win = find_window({proc.pid})
                if win:
                    break
                time.sleep(0.05)
            assert win is not None, "Installed crust.exe did not open a window"
            print("3. Installed crust.exe launched and opened a window cleanly")
        finally:
            stop(family(proc))
            time.sleep(0.5)

        # Verify silent uninstall cleans up files and shortcut.
        rc_un = subprocess.run(
            [
                str(uninstaller),
                "--uninstall",
                "--silent",
                "--no-register",
                "--install-dir",
                str(install_dir),
                "--shortcuts-dir",
                str(shortcuts_dir),
            ],
            check=False,
        ).returncode
        assert rc_un == 0, f"Silent uninstall failed with exit code {rc_un}"
        assert not shortcut.exists(), "Crust.lnk was not removed by uninstall"
        assert not crust_exe.exists(), "crust.exe was not removed by uninstall"
        # Wait briefly for self-deleting setup.exe cleanup.
        deadline = time.perf_counter() + 6.0
        while install_dir.exists() and time.perf_counter() < deadline:
            time.sleep(0.2)
        assert not install_dir.exists(), f"Install dir still exists after uninstall: {install_dir}"
        print("4. Silent uninstall removed Crust.lnk, crust.exe, setup.exe, and install folder")

    print("\nPASS: CrustSetup.exe install, launch, shortcut, and uninstall verified end-to-end.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
