"""Builds the standalone Crust installer, CrustSetup.exe, for the all-Rust browser.

Builds crates/installer, then appends the release program as a compressed package
(CRUSTPKG) that the installer extracts into %LOCALAPPDATA%/Programs/Crust.

Usage:
  python tools/make_setup.py [--native path/to/crust-native.exe] [--out path/to/CrustSetup.exe]

By default the program is native/target/release/crust-native.exe, or
$CARGO_TARGET_DIR/release/crust-native.exe when CARGO_TARGET_DIR is set, and the
installer is written next to it as CrustSetup.exe.
"""

import argparse
import gzip
import os
import shutil
import struct
import subprocess
import sys
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
MAGIC = b"CRUSTPKG"


def build_environment() -> dict:
    """Keep the names of local folders out of the installer, as for the browser."""
    target = Path(os.environ.get("CARGO_TARGET_DIR", REPO_ROOT / "target"))
    cargo = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo"))
    rustup = Path(os.environ.get("RUSTUP_HOME", Path.home() / ".rustup"))
    folders = [(REPO_ROOT, "crust"), (target, "target"), (cargo, "cargo"), (rustup, "rustup")]
    flags = [f"--remap-path-prefix={folder}={name}" for folder, name in folders]
    return {**os.environ, "CARGO_ENCODED_RUSTFLAGS": "\x1f".join(flags)}


def append_payload(setup: Path, files: list[tuple[str, Path]]) -> None:
    payload_offset = setup.stat().st_size
    total = 0
    with setup.open("ab") as out:
        with gzip.GzipFile(fileobj=out, mode="wb", compresslevel=6, mtime=0) as gz:
            for rel, path in files:
                data = path.read_bytes()
                name = rel.encode("utf-8")
                gz.write(struct.pack("<I", len(name)))
                gz.write(name)
                gz.write(struct.pack("<Q", len(data)))
                gz.write(data)
                total += len(data)
            gz.write(struct.pack("<I", 0))
        payload_len = out.tell() - payload_offset
        out.write(MAGIC + struct.pack("<QQQ", payload_offset, payload_len, total))


def main() -> None:
    native_target = Path(os.environ.get("CARGO_TARGET_DIR", REPO_ROOT / "native/target"))
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--native", type=Path, default=native_target / "release/crust-native.exe")
    parser.add_argument("--out", type=Path)
    parser.add_argument("--skip-build", action="store_true", help="Reuse the built installer stub")
    args = parser.parse_args()

    native = args.native.resolve()
    if not native.is_file():
        sys.exit(f"Missing release program: {native}")
    out = (args.out or native.parent / "CrustSetup.exe").resolve()

    if not args.skip_build:
        subprocess.run(
            ["cargo", "build", "--release", "--locked", "-p", "crust-installer"],
            cwd=REPO_ROOT,
            env=build_environment(),
            check=True,
        )
    root_target = Path(os.environ.get("CARGO_TARGET_DIR", REPO_ROOT / "target"))
    stub = root_target / "release/crust-installer.exe"
    if not stub.is_file():
        sys.exit(f"Missing installer: {stub}")

    out.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(stub, out)
    files = [("crust-native.exe", native)]
    icon = native.parent / "crust.ico"
    if icon.is_file():
        files.append(("crust.ico", icon))
    append_payload(out, files)
    print(f"CrustSetup.exe: {out} ({out.stat().st_size} bytes)")


if __name__ == "__main__":
    main()
