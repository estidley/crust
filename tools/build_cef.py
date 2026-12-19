"""Builds and packages Crust's custom CEF distribution with proprietary codecs
and native Windows DRM support.

Produces a minimal CEF distribution laid out for `cef-dll-sys` so Crust can be
built against it by setting `CEF_PATH=<out-dir>`:

    python tools/build_cef.py --work-dir F:\\cef-build
    $env:CEF_PATH = "F:\\cef-build\\cef-out"
    cargo xtask bundle --release

See docs/MEDIA_CODECS.md for prerequisites, GN flags, and licensing notes.
"""

import argparse
import hashlib
import json
import os
import shutil
import struct
import subprocess
import sys
import urllib.request
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent

# Official Crust toast icon (assets/brand/crust.svg) in Chromium's Skia vector
# .icon syntax so compiled C++ Chrome/Chromium product icons (Omnibox chip,
# 3-dot Help -> About Crust menu, notifications) render the Crust toast.
CRUST_PRODUCT_VECTOR_ICON = """\
// Crust browser official toast vector icon (converted from assets/brand/crust.svg)

CANVAS_DIMENSIONS, 64,
FILL_RULE_NONZERO,
PATH_COLOR_ARGB, 0xFF, 0x91, 0x43, 0x22,
MOVE_TO, 10, 49,
LINE_TO, 16, 24,
CUBIC_TO, 11, 16, 20, 6, 30, 6,
R_CUBIC_TO, 6, 0, 9, 2, 11, 5,
R_CUBIC_TO, 9, -3, 17, 1, 19, 8,
R_CUBIC_TO, 2, 6, -1, 13, -6, 16,
R_LINE_TO, -7, 23,
R_CUBIC_TO, -0.7f, 2, -2, 3, -5, 2,
LINE_TO, 11, 54,
R_CUBIC_TO, -2, -0.5f, -3, -2, -1, -5,
CLOSE,
NEW_PATH,
STROKE, 2.5f,
PATH_COLOR_ARGB, 0xFF, 0x35, 0x22, 0x19,
MOVE_TO, 10, 49,
LINE_TO, 16, 24,
CUBIC_TO, 11, 16, 20, 6, 30, 6,
R_CUBIC_TO, 6, 0, 9, 2, 11, 5,
R_CUBIC_TO, 9, -3, 17, 1, 19, 8,
R_CUBIC_TO, 2, 6, -1, 13, -6, 16,
R_LINE_TO, -7, 23,
R_CUBIC_TO, -0.7f, 2, -2, 3, -5, 2,
LINE_TO, 11, 54,
R_CUBIC_TO, -2, -0.5f, -3, -2, -1, -5,
CLOSE,
NEW_PATH,
FILL_RULE_NONZERO,
PATH_COLOR_ARGB, 0xFF, 0xC8, 0x6E, 0x31,
MOVE_TO, 6, 47,
R_LINE_TO, 7, -23,
CUBIC_TO, 8, 17, 17, 6, 27, 5,
R_CUBIC_TO, 6, -0.5f, 10, 2, 13, 5,
R_CUBIC_TO, 8, -4, 16, 0, 18, 6,
R_CUBIC_TO, 2, 6, -2, 12, -7, 15,
R_LINE_TO, -7, 24,
R_CUBIC_TO, -0.4f, 1.4f, -1.7f, 2, -3, 1.7f,
LINE_TO, 8, 51,
R_CUBIC_TO, -2, -0.4f, -2.7f, -1.8f, -2, -4,
CLOSE,
NEW_PATH,
STROKE, 2.5f,
PATH_COLOR_ARGB, 0xFF, 0x35, 0x22, 0x19,
MOVE_TO, 6, 47,
R_LINE_TO, 7, -23,
CUBIC_TO, 8, 17, 17, 6, 27, 5,
R_CUBIC_TO, 6, -0.5f, 10, 2, 13, 5,
R_CUBIC_TO, 8, -4, 16, 0, 18, 6,
R_CUBIC_TO, 2, 6, -2, 12, -7, 15,
R_LINE_TO, -7, 24,
R_CUBIC_TO, -0.4f, 1.4f, -1.7f, 2, -3, 1.7f,
LINE_TO, 8, 51,
R_CUBIC_TO, -2, -0.4f, -2.7f, -1.8f, -2, -4,
CLOSE,
NEW_PATH,
FILL_RULE_NONZERO,
PATH_COLOR_ARGB, 0xFF, 0xFF, 0xD8, 0x8C,
MOVE_TO, 10, 46,
R_LINE_TO, 7, -23,
R_CUBIC_TO, -4, -5, 3, -13, 11, -14,
R_CUBIC_TO, 5, -0.6f, 9, 2, 11, 5,
R_CUBIC_TO, 7, -4, 13, -2, 15, 3,
R_CUBIC_TO, 2, 5, -2, 10, -6, 12,
R_LINE_TO, -7, 24,
R_LINE_TO, -30, -5,
R_CUBIC_TO, -1, -0.2f, -1.4f, -0.9f, -1, -2,
CLOSE,
NEW_PATH,
FILL_RULE_NONZERO,
PATH_COLOR_ARGB, 0xFF, 0xEF, 0xA1, 0x4A,
MOVE_TO, 14, 43,
R_CUBIC_TO, 10, -4, 11, -10, 19, -13,
R_CUBIC_TO, 6, -2, 12, -3, 16, -10,
R_CUBIC_TO, 1, 5, -4, 9, -9, 11,
R_CUBIC_TO, -7, 3, -8, 7, -13, 10,
R_CUBIC_TO, -4, 2, -9, 2, -13, 2,
CLOSE,
NEW_PATH,
FILL_RULE_NONZERO,
PATH_COLOR_ARGB, 0xA6, 0xEF, 0xA1, 0x4A,
MOVE_TO, 19, 17,
R_CUBIC_TO, 3, -4, 9, -6, 14, -4,
R_CUBIC_TO, -5, 0.6f, -7, 4, -14, 4,
CLOSE,
MOVE_TO, 32, 48,
R_CUBIC_TO, 2, -3, 6, -4, 9, -4,
R_LINE_TO, -2, 6,
CLOSE
"""

PRODUCT_VECTOR_ICONS = (
    "components/omnibox/browser/vector_icons/chrome_product.icon",
    "components/omnibox/browser/vector_icons/product_chrome_refresh_old.icon",
    "components/omnibox/browser/vector_icons/product_old.icon",
    "components/vector_icons/chromium/product.icon",
    "components/vector_icons/chromium/product_refresh.icon",
    "chrome/app/vector_icons/chrome_product.icon",
    "chrome/app/vector_icons/browser_logo_old.icon",
    "ui/message_center/vector_icons/chrome_product.icon",
    "ui/message_center/vector_icons/product_old.icon",
)


def apply_crust_icons(src_dir: Path):
    """Replaces Chromium's compiled-in product vector icons and Win32 ICOs with Crust's toast art."""
    for rel in PRODUCT_VECTOR_ICONS:
        target = src_dir / rel
        if target.exists():
            target.write_text(CRUST_PRODUCT_VECTOR_ICON, encoding="utf-8")

    brand_dir = REPO_ROOT / "assets" / "brand" / "crust"
    sizes = (16, 24, 32, 64, 128, 256)
    imgs = [(sz, (brand_dir / f"{sz}.png").read_bytes()) for sz in sizes]
    header = struct.pack("<HHH", 0, 1, len(imgs))
    offset = 6 + 16 * len(imgs)
    entries = bytearray()
    blobs = bytearray()
    for sz, blob in imgs:
        dim = 0 if sz >= 256 else sz
        entries += struct.pack("<BBBBHHII", dim, dim, 0, 0, 1, 32, len(blob), offset)
        blobs += blob
        offset += len(blob)
    ico_bytes = header + bytes(entries) + bytes(blobs)

    win_dir = src_dir / "chrome" / "app" / "theme" / "chromium" / "win"
    for name in (
        "chromium.ico",
        "app_list.ico",
        "chromium_doc.ico",
        "chromium_pdf.ico",
        "isolated.ico",
        "omnibox_everywhere.ico",
    ):
        target = win_dir / name
        if target.exists():
            target.write_bytes(ico_bytes)
    tiles_dir = win_dir / "tiles"
    if tiles_dir.is_dir():
        shutil.copy2(brand_dir / "256.png", tiles_dir / "Logo.png")
        shutil.copy2(brand_dir / "64.png", tiles_dir / "SmallLogo.png")
    print("Applied Crust toast vector icons and Win32 ICOs to Chromium source.", flush=True)

# Keep in sync with `cef` in crates/crust/Cargo.toml and Cargo.lock.
CEF_VERSION = "158.0.7"
CEF_BRANCH = "8127"
CEF_COMMIT = "89004482e7003e635a6178275ac8c294c1512103"
CHROMIUM_VERSION = "158.0.8127.108"
ARCHIVE_NAME = (
    f"cef_binary_{CEF_VERSION}+g{CEF_COMMIT[:7]}+chromium-{CHROMIUM_VERSION}"
    "_windows64_minimal.tar.bz2"
)

DEPOT_TOOLS_URL = "https://chromium.googlesource.com/chromium/tools/depot_tools.git"
AUTOMATE_GIT_URL = (
    f"https://bitbucket.org/chromiumembedded/cef/raw/{CEF_COMMIT}"
    "/tools/automate/automate-git.py"
)


def gn_defines(with_symbols=False):
    flags = [
        "is_official_build=true",
        "proprietary_codecs=true",
        'ffmpeg_branding="Chrome"',
        "enable_platform_ac3_eac3_audio=true",
        "enable_playready=true",
        "ignore_missing_widevine_signing_cert=true",
        "chrome_pgo_phase=0",
    ]
    if not with_symbols:
        flags.append("symbol_level=0")
    return " ".join(flags)


def build_env(work_dir, vs_dir=None, sdk_dir=None, with_symbols=False):
    env = os.environ.copy()
    depot_tools = work_dir / "depot_tools"
    tmp_dir = work_dir / "tmp"
    cipd_dir = work_dir / "cipd_cache"
    vpython_dir = work_dir / "vpython"
    for directory in (tmp_dir, cipd_dir, vpython_dir):
        directory.mkdir(parents=True, exist_ok=True)

    env["TEMP"] = str(tmp_dir)
    env["TMP"] = str(tmp_dir)
    env["CIPD_CACHE_DIR"] = str(cipd_dir)
    env["VPYTHON_VIRTUALENV_ROOT"] = str(vpython_dir)
    env["DEPOT_TOOLS_WIN_TOOLCHAIN"] = "0"
    env["GN_OUT_CONFIGS"] = "Release_GN_x64"
    env["GN_DEFINES"] = gn_defines(with_symbols=with_symbols)
    env["PATH"] = f"{depot_tools}{os.pathsep}{env.get('PATH', '')}"

    if vs_dir:
        env["GYP_MSVS_VERSION"] = "2026"
        env["GYP_MSVS_OVERRIDE_PATH"] = str(vs_dir)
        env["vs2026_install"] = str(vs_dir)
    if sdk_dir:
        env["WINDOWSSDKDIR"] = str(sdk_dir)
    return env


def run(cmd, env=None, cwd=None):
    print("+", " ".join(str(c) for c in cmd), flush=True)
    subprocess.run(cmd, env=env, cwd=cwd, check=True)


def ensure_tools(work_dir, env):
    depot_tools = work_dir / "depot_tools"
    if not depot_tools.exists():
        run(["git", "clone", DEPOT_TOOLS_URL, str(depot_tools)], env=env)
    run([str(depot_tools / "update_depot_tools.bat")], env=env)

    automate_dir = work_dir / "automate"
    automate_dir.mkdir(parents=True, exist_ok=True)
    automate_script = automate_dir / "automate-git.py"
    if not automate_script.exists():
        print(f"Downloading automate-git.py ({CEF_COMMIT[:7]})...", flush=True)
        urllib.request.urlretrieve(AUTOMATE_GIT_URL, automate_script)
    return automate_script


def find_minimal_distrib(work_dir):
    distrib_root = work_dir / "chromium_git" / "chromium" / "src" / "cef" / "binary_distrib"
    if not distrib_root.is_dir():
        raise FileNotFoundError(f"CEF binary_distrib folder not found: {distrib_root}")
    candidates = sorted(
        p for p in distrib_root.iterdir()
        if p.is_dir() and p.name.startswith(f"cef_binary_{CEF_VERSION}") and p.name.endswith("_minimal")
    )
    if not candidates:
        raise FileNotFoundError(f"No minimal CEF {CEF_VERSION} distribution in {distrib_root}")
    return candidates[-1]


def package_for_cef_rs(distrib_dir, out_dir):
    """Arranges CEF's minimal distribution into the exact layout cef-dll-sys expects."""
    dest = out_dir / CEF_VERSION / "cef_windows_x86_64"
    if dest.exists():
        shutil.rmtree(dest)
    dest.mkdir(parents=True, exist_ok=True)

    release_dir = distrib_dir / "Release"
    resources_dir = distrib_dir / "Resources"
    if not release_dir.is_dir() or not resources_dir.is_dir():
        raise FileNotFoundError(f"Expected Release/ and Resources/ inside {distrib_dir}")

    for src_root in (release_dir, resources_dir):
        for item in src_root.iterdir():
            target = dest / item.name
            if item.is_dir():
                shutil.copytree(item, target)
            else:
                shutil.copy2(item, target)

    for name in ("CMakeLists.txt", "cmake", "include", "libcef_dll", "CREDITS.html", "LICENSE.txt"):
        src = distrib_dir / name
        if not src.exists():
            if name == "LICENSE.txt":
                continue
            raise FileNotFoundError(f"Missing expected distribution item: {src}")
        target = dest / name
        if src.is_dir():
            shutil.copytree(src, target)
        else:
            shutil.copy2(src, target)

    # Compute a deterministic SHA-1 of libcef.dll for archive.json metadata.
    sha1 = hashlib.sha1()
    with open(dest / "libcef.dll", "rb") as libcef:
        while chunk := libcef.read(1024 * 1024):
            sha1.update(chunk)

    archive_meta = {
        "type": "minimal",
        "name": ARCHIVE_NAME,
        "sha1": sha1.hexdigest(),
    }
    (dest / "archive.json").write_text(json.dumps(archive_meta), encoding="utf-8")
    print(f"Packaged custom CEF for cef-dll-sys: {dest}", flush=True)
    return dest


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--work-dir",
        required=True,
        type=Path,
        help="Build workspace on an NTFS drive with at least 160 GB free.",
    )
    parser.add_argument(
        "--out-dir",
        type=Path,
        default=None,
        help="Output CEF_PATH directory (default: <work-dir>/cef-out).",
    )
    parser.add_argument("--vs-dir", type=Path, default=None, help="Visual Studio 2026 root path.")
    parser.add_argument("--sdk-dir", type=Path, default=None, help="Windows 11 SDK 10.0.28000 root path.")
    parser.add_argument("--jobs", type=int, default=None, help="Parallel compile jobs passed to autoninja (-j).")
    parser.add_argument("--symbols", action="store_true", help="Include PDB debug symbols.")
    parser.add_argument("--sync-only", action="store_true", help="Only download/sync source.")
    parser.add_argument("--build-only", action="store_true", help="Skip source sync; build and package.")
    parser.add_argument("--package-only", action="store_true", help="Only package an already-built minimal distrib.")
    args = parser.parse_args()

    work_dir = args.work_dir.resolve()
    out_dir = (args.out_dir or (work_dir / "cef-out")).resolve()
    env = build_env(work_dir, args.vs_dir, args.sdk_dir, with_symbols=args.symbols)

    if args.package_only:
        package_for_cef_rs(find_minimal_distrib(work_dir), out_dir)
        return

    automate_script = ensure_tools(work_dir, env)
    python3 = work_dir / "depot_tools" / "python3.bat"

    if args.sync_only or not args.build_only:
        sync_cmd = [
            str(python3),
            str(automate_script),
            f"--download-dir={work_dir / 'chromium_git'}",
            f"--depot-tools-dir={work_dir / 'depot_tools'}",
            f"--branch={CEF_BRANCH}",
            f"--checkout={CEF_COMMIT}",
            "--no-chromium-history",
            "--no-depot-tools-update",
            "--x64-build",
            "--no-debug-build",
            "--no-debug-tests",
            "--no-release-tests",
            "--no-build",
            "--no-distrib",
        ]
        run(sync_cmd, env=env, cwd=work_dir)
        if args.sync_only:
            return

    src_dir = work_dir / "chromium_git" / "chromium" / "src"
    cef_dir = src_dir / "cef"
    apply_crust_icons(src_dir)
    run(["cmd", "/c", "cef_create_projects.bat"], env=env, cwd=cef_dir)

    autoninja = work_dir / "depot_tools" / "autoninja.bat"
    # Run Blink WebIDL/CSS generators with low outer parallelism first so their
    # internal Python worker pools don't collide with full C++ compilation.
    run(
        [
            str(autoninja),
            "-C",
            "out\\Release_GN_x64",
            "-j",
            "2",
            "third_party/blink/renderer/bindings:generate_bindings_all",
            "third_party/blink/renderer/core:all_generators",
        ],
        env=env,
        cwd=src_dir,
    )

    ninja_cmd = [str(autoninja), "-C", "out\\Release_GN_x64"]
    if args.jobs:
        ninja_cmd.extend(["-j", str(args.jobs)])
    ninja_cmd.extend(["cefsimple", "bootstrap", "bootstrapc"])
    run(ninja_cmd, env=env, cwd=src_dir)

    run(
        [
            str(python3),
            str(cef_dir / "tools" / "make_distrib.py"),
            f"--output-dir={cef_dir / 'binary_distrib'}",
            "--allow-partial",
            "--ninja-build",
            "--x64-build",
            "--minimal",
            "--no-symbols",
            "--no-docs",
            "--no-archive",
        ],
        env=env,
        cwd=cef_dir / "tools",
    )

    package_for_cef_rs(find_minimal_distrib(work_dir), out_dir)
    print(f"\nDone. Build Crust with:\n  $env:CEF_PATH = '{out_dir}'\n  cargo xtask bundle --release")


if __name__ == "__main__":
    if sys.platform != "win32":
        sys.exit("tools/build_cef.py currently targets Windows x64.")
    main()
