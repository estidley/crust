"""Generates THIRD_PARTY_LICENSES.md from Cargo.lock and native/Cargo.lock.

Reads crate metadata from the local Cargo cache (when available) so every
shipped crate and engine component has an accurate, reproducible license list.

usage: python tools/generate_licenses.py
"""

import os
import re
from collections import Counter
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
OUT = REPO / "THIRD_PARTY_LICENSES.md"


def cargo_cache_roots():
    home = Path(os.environ.get("CARGO_HOME") or (Path.home() / ".cargo"))
    roots = []
    reg = home / "registry" / "src"
    if reg.is_dir():
        roots.extend(p for p in reg.iterdir() if p.is_dir())
    git = home / "git" / "checkouts"
    if git.is_dir():
        for repo_dir in git.iterdir():
            if repo_dir.is_dir():
                roots.extend(p for p in repo_dir.iterdir() if p.is_dir())
    return roots


def parse_lock(path):
    pkgs = []
    cur = {}
    for line in path.read_text(encoding="utf-8").splitlines():
        if line == "[[package]]":
            if cur:
                pkgs.append(cur)
            cur = {}
        elif "=" in line and not line.startswith(" "):
            k, v = line.split("=", 1)
            cur[k.strip()] = v.strip().strip('"')
    if cur:
        pkgs.append(cur)
    return pkgs


def build_license_index(roots):
    index = {}
    for root in roots:
        # Registry directories are <name>-<version>/Cargo.toml
        for entry in root.iterdir():
            toml = entry / "Cargo.toml"
            if entry.is_dir() and toml.is_file():
                text = toml.read_text(encoding="utf-8", errors="ignore")
                name_m = re.search(r'^name\s*=\s*"([^"]+)"', text, re.M)
                ver_m = re.search(r'^version\s*=\s*"([^"]+)"', text, re.M)
                lic_m = re.search(r'^license\s*=\s*"([^"]+)"', text, re.M)
                lic_file = re.search(r'^license-file\s*=\s*"([^"]+)"', text, re.M)
                if name_m and ver_m:
                    lic = lic_m.group(1) if lic_m else (f"See {lic_file.group(1)}" if lic_file else None)
                    if lic:
                        index[(name_m.group(1), ver_m.group(1))] = lic
        # Also check workspace crates inside git checkouts (1-2 levels deep)
        for sub in ("core", "packages", "crates", "."):
            base = root / sub
            if not base.is_dir():
                continue
            for entry in base.iterdir():
                toml = entry / "Cargo.toml"
                if entry.is_dir() and toml.is_file():
                    text = toml.read_text(encoding="utf-8", errors="ignore")
                    name_m = re.search(r'^name\s*=\s*"([^"]+)"', text, re.M)
                    ver_m = re.search(r'^version\s*=\s*"([^"]+)"', text, re.M)
                    lic_m = re.search(r'^license\s*=\s*"([^"]+)"', text, re.M)
                    if name_m and ver_m and lic_m:
                        index.setdefault((name_m.group(1), ver_m.group(1)), lic_m.group(1))
    return index


def known_git_license(name, source):
    if "brave/adblock-rust" in source:
        return "MPL-2.0"
    if "DioxusLabs/blitz" in source:
        return "MIT OR Apache-2.0"
    if "DioxusLabs/boa" in source:
        return "Unlicense OR MIT"
    if name.startswith(("boa_",)):
        return "Unlicense OR MIT"
    if name.startswith(("blitz-", "dioxus-")):
        return "MIT OR Apache-2.0"
    return "See upstream repository"


def render_table(pkgs, lic_index):
    ext = sorted(
        (p for p in pkgs if "source" in p),
        key=lambda p: (p["name"].lower(), p["version"]),
    )
    summary = Counter()
    rows = []
    for p in ext:
        name, ver, src = p["name"], p["version"], p["source"]
        lic = lic_index.get((name, ver)) or known_git_license(name, src)
        summary[lic] += 1
        rows.append(f"| `{name}` | `{ver}` | {lic} |")
    return ext, summary, rows


def main():
    roots = cargo_cache_roots()
    lic_index = build_license_index(roots)

    cef_pkgs = parse_lock(REPO / "Cargo.lock")
    native_pkgs = parse_lock(REPO / "native" / "Cargo.lock")

    cef_ext, cef_sum, cef_rows = render_table(cef_pkgs, lic_index)
    nat_ext, nat_sum, nat_rows = render_table(native_pkgs, lic_index)

    lines = [
        "# Third-Party Licenses",
        "",
        "Crust builds on open-source engines, libraries, and Rust crates. Each",
        "component remains under its own license. Regenerate this file with",
        "`python tools/generate_licenses.py` after dependency updates.",
        "",
        "## Core Engines and Bundled Components",
        "",
        "| Component | Applies to | License / Notes |",
        "|---|---|---|",
        "| Chromium & Chromium Embedded Framework (CEF) | Chromium version (`crates/`) | BSD-3-Clause (keep `CREDITS.html` and `LICENSE.txt` with distributed bundles) |",
        "| FFmpeg (`ffmpeg_branding=\"Chrome\"`) | Custom CEF build | LGPL-2.1-or-later (obligations apply to public binary distribution; see `docs/MEDIA_CODECS.md`) |",
        "| OpenH264 | Custom CEF build | BSD-2-Clause (source) |",
        "| Widevine CDM | Optional runtime component | Proprietary Google component (downloaded at runtime; commercial VMP signing requires a Widevine agreement) |",
        "| adblock-rust (`brave/adblock-rust`) | Both versions (`crates/blocker`) | MPL-2.0 |",
        "| Blitz (`native/blitz` patched copy) | All-Rust version (`native/`) | MIT OR Apache-2.0 (license files kept in `native/blitz/`) |",
        "| Boa (`native/boa` patched copy) | All-Rust version (`native/`) | Unlicense OR MIT (license files kept in `native/boa/`) |",
        "| Vello / AnyRender (`native/vello-window`) | All-Rust version (`native/`) | MIT OR Apache-2.0 |",
        "| Stylo (`stylo`) | All-Rust version (`native/`) | MPL-2.0 |",
        "| Wasmtime (`wasmtime`) | All-Rust version (`native/`) | Apache-2.0 WITH LLVM-exception |",
        "| Graviola (`graviola`, `rustls-graviola`) | All-Rust version (`native/`) | Apache-2.0 OR ISC OR MIT-0 |",
        "",
        f"## Chromium Version Crates (`Cargo.lock` — {len(cef_ext)} external crates)",
        "",
        "License breakdown:",
        "",
    ]
    for lic, count in cef_sum.most_common():
        lines.append(f"- {lic}: {count}")
    lines.extend([
        "",
        "<details>",
        "<summary>Full Chromium workspace crate list</summary>",
        "",
        "| Crate | Version | License |",
        "|---|---|---|",
        *cef_rows,
        "",
        "</details>",
        "",
        f"## All-Rust Version Crates (`native/Cargo.lock` — {len(nat_ext)} external crates)",
        "",
        "License breakdown:",
        "",
    ])
    for lic, count in nat_sum.most_common():
        lines.append(f"- {lic}: {count}")
    lines.extend([
        "",
        "<details>",
        "<summary>Full All-Rust workspace crate list</summary>",
        "",
        "| Crate | Version | License |",
        "|---|---|---|",
        *nat_rows,
        "",
        "</details>",
        "",
    ])

    OUT.write_text("\n".join(lines), encoding="utf-8", newline="\n")
    print(f"Wrote {OUT} ({len(cef_ext)} Chromium crates, {len(nat_ext)} All-Rust crates)")


if __name__ == "__main__":
    main()
