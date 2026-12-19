"""Automated build, security-audit, git push, and GitHub Release publisher for Crust.

Builds (or reuses) the release artifacts:
  - CrustSetup.exe  (standalone Chrome-style installer + built-in updater/uninstaller)
  - crust-native.exe (portable all-Rust experimental browser)
  - SHA256SUMS.txt  (mandatory SHA-256 checksum manifest verified by Crust's updater)

Runs a PII / secret hygiene scan before pushing `main` (`git push -4 origin main`)
and creating or updating the GitHub Release via `gh release`.

Examples:
  # Dry-run preflight & audit without touching GitHub
  python tools/publish_release.py --tag v0.1.0 --skip-build --dry-run

  # Full clean build, test, push main, and publish/update release v0.1.0
  python tools/publish_release.py --tag v0.1.0

  # Reuse already-built release binaries, push main, publish release, and flip public
  python tools/publish_release.py --tag v0.1.0 --skip-build --make-public
"""

import argparse
import hashlib
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
DEFAULT_REPO = "estidley/crust"

SECRET_PATTERNS = [
    ("GitHub classic token", re.compile(r"ghp_[A-Za-z0-9]{20,}")),
    ("GitHub fine-grained token", re.compile(r"github_pat_[A-Za-z0-9_]{20,}")),
    ("GitHub OAuth token", re.compile(r"gho_[A-Za-z0-9]{20,}")),
    ("AWS access key", re.compile(r"AKIA[0-9A-Z]{16}")),
    ("Private key block", re.compile(r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----")),
]

PII_PATTERNS = [
    ("Local Windows user path", re.compile(r"[A-Za-z]:[\\/]Users[\\/][A-Za-z0-9._-]+", re.IGNORECASE)),
]

TEXT_EXTS = {
    ".rs", ".toml", ".md", ".py", ".js", ".ts", ".json", ".html", ".css",
    ".txt", ".yml", ".yaml", ".ps1", ".sh", ".bat", ".cmd", ".svg", ".cfg",
}


def run(cmd, cwd=REPO_ROOT, env=None, check=True, capture=False):
    shown = " ".join(str(c) for c in cmd)
    print(f"  $ {shown}")
    res = subprocess.run(
        cmd,
        cwd=str(cwd),
        env=env,
        text=True,
        capture_output=capture,
        encoding="utf-8",
        errors="replace",
    )
    if check and res.returncode != 0:
        if capture:
            if res.stdout:
                print(res.stdout)
            if res.stderr:
                print(res.stderr, file=sys.stderr)
        raise SystemExit(f"Command failed (exit {res.returncode}): {shown}")
    return res


def cargo_env(target_dir: Path):
    env = os.environ.copy()
    cargo_home = Path(env.get("CARGO_HOME", r"D:\AeternBuild\toolchains\cargo"))
    rustup_home = Path(env.get("RUSTUP_HOME", r"D:\AeternBuild\toolchains\rustup"))
    if cargo_home.exists():
        env["CARGO_HOME"] = str(cargo_home)
        env["PATH"] = f"{cargo_home / 'bin'};{env.get('PATH', '')}"
    if rustup_home.exists():
        env["RUSTUP_HOME"] = str(rustup_home)
    env.setdefault("CEF_PATH", r"F:\cef-build\cef-out")
    env["CARGO_TARGET_DIR"] = str(target_dir)
    tmp = Path(r"F:\cef-build\tmp")
    if tmp.exists():
        env["TEMP"] = str(tmp)
        env["TMP"] = str(tmp)
    return env


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        while chunk := f.read(1024 * 1024):
            h.update(chunk)
    return h.hexdigest().lower()


def audit_tracked_files() -> list[str]:
    findings = []
    tracked = run(["git", "ls-files"], capture=True).stdout.splitlines()
    for rel in tracked:
        p = REPO_ROOT / rel
        if not p.is_file():
            continue
        if p.suffix.lower() not in TEXT_EXTS and p.name not in {"LICENSE", "Cargo.lock"}:
            continue
        if p.stat().st_size > 2 * 1024 * 1024:
            continue
        text = p.read_text(encoding="utf-8", errors="ignore")
        for label, pat in SECRET_PATTERNS + PII_PATTERNS:
            for m in pat.finditer(text):
                # Allow documented generic placeholders in docs/tests
                val = m.group(0)
                if label == "Local Windows user path" and any(
                    ok in val.lower() for ok in ("\\test", "/test", "\\user", "/user", "\\you", "/you", "\\<")
                ):
                    continue
                if rel.replace("\\", "/") == "tools/publish_release.py":
                    continue
                findings.append(f"[tracked] {rel}: {label} ({val!r})")
    return findings


def audit_git_history() -> list[str]:
    findings = []
    authors = run(
        ["git", "log", "--all", "--format=%an <%ae> | %cn <%ce>"],
        capture=True,
    ).stdout.splitlines()
    unique_authors = sorted(set(a.strip() for a in authors if a.strip()))
    print("  Git history identities:")
    for ident in unique_authors:
        print(f"    - {ident}")
        if not ("noreply.github.com" in ident.lower() or "crust" in ident.lower()):
            findings.append(f"[history-author] Non-noreply identity: {ident}")

    # Scan full patch history for secrets (tokens / private keys)
    log_proc = subprocess.Popen(
        ["git", "log", "--all", "-p", "--no-color"],
        cwd=str(REPO_ROOT),
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        encoding="utf-8",
        errors="ignore",
    )
    assert log_proc.stdout is not None
    cur_commit = ""
    for line in log_proc.stdout:
        if line.startswith("commit "):
            cur_commit = line.split()[1][:10]
            continue
        if not line.startswith("+") or line.startswith("+++"):
            continue
        for label, pat in SECRET_PATTERNS + PII_PATTERNS:
            m = pat.search(line)
            if not m:
                continue
            val = m.group(0)
            if label == "Local Windows user path" and any(
                ok in val.lower() for ok in ("\\test", "/test", "\\user", "/user", "\\you", "/you", "\\<")
            ):
                continue
            findings.append(f"[history {cur_commit}] {label}: {val!r}")
    log_proc.wait()
    return findings


def resolve_artifacts(crust_target: Path, native_target: Path) -> tuple[Path, Path]:
    setup_exe = crust_target / "installer" / "release" / "CrustSetup.exe"
    native_exe = native_target / "release" / "crust-native.exe"
    return setup_exe, native_exe


def build_all(crust_target: Path, native_target: Path, run_tests: bool, run_e2e: bool):
    w_env = cargo_env(crust_target)
    n_env = cargo_env(native_target)

    if run_tests:
        print("\n[1/4] Running workspace Clippy and unit tests...")
        run(["cargo", "clippy", "--workspace", "--all-targets", "--locked", "--offline", "--", "-D", "warnings"], env=w_env)
        run(["cargo", "test", "--workspace", "--locked", "--offline"], env=w_env)

    print("\n[2/4] Building hardened Crust Chromium bundle & CrustSetup.exe installer/updater...")
    run(["cargo", "xtask", "installer", "--release"], env=w_env)

    if run_tests:
        print("\n[3/4] Running Native Clippy, unit tests, and release build...")
        run(["cargo", "clippy", "--all-targets", "--locked", "--offline", "--", "-D", "warnings"], cwd=REPO_ROOT / "native", env=n_env)
        run(["cargo", "test", "--locked", "--offline"], cwd=REPO_ROOT / "native", env=n_env)
    else:
        print("\n[3/4] Building Native release binary...")
    run(["cargo", "build", "--release", "--locked", "--offline"], cwd=REPO_ROOT / "native", env=n_env)

    if run_e2e:
        print("\n[4/4] Running live E2E security, Shields, branding, and installer checks...")
        bundle_exe = crust_target / "bundle" / "release" / "crust.exe"
        setup_exe = crust_target / "installer" / "release" / "CrustSetup.exe"
        run([sys.executable, "tools/check_security.py", str(bundle_exe)])
        run([sys.executable, "tools/check_cef_shields.py", str(bundle_exe)])
        run([sys.executable, "tools/check_branding_and_urls.py", str(bundle_exe)])
        run([sys.executable, "tools/check_installer.py", str(setup_exe)])


def release_notes_text(tag: str, sums_text: str) -> str:
    return f"""# Crust Browser {tag}

Fast, privacy-first, Chrome-compatible browser built in Rust for Windows.

## Downloads

| File | Description |
| :--- | :--- |
| **`CrustSetup.exe`** | Standalone Windows installer, updater, and uninstaller for **Crust (Chromium engine)** with native toast branding, Crust Shields ad/tracker/fingerprinting protection, and built-in updater (`setup.exe --update`). |
| **`crust-native.exe`** | Portable experimental **All-Rust** browser (`Blitz + Boa + Stylo + wgpu`, zero Chromium). |
| **`SHA256SUMS.txt`** | Mandatory SHA-256 checksum manifest automatically verified by Crust's updater before executing any update. |

## Install & Update

- **Install:** Double-click `CrustSetup.exe` (or run `CrustSetup.exe --silent` for an unattended install to `%LOCALAPPDATA%\\Crust\\Application`).
- **Check for updates:** `"%LOCALAPPDATA%\\Crust\\Application\\setup.exe" --check-update`
- **Update in place:** `"%LOCALAPPDATA%\\Crust\\Application\\setup.exe" --update` (downloads the latest `CrustSetup.exe`, verifies its SHA-256 against `SHA256SUMS.txt`, and upgrades cleanly).
- **Uninstall:** Windows Settings -> Installed Apps -> **Crust**, or `"%LOCALAPPDATA%\\Crust\\Application\\setup.exe" --uninstall`.

## Security Hardening Highlights

- Strict `crust://` local-scheme isolation, per-launch CSRF tokens, and `Content-Security-Policy` headers blocking web pages from accessing or modifying Shields settings.
- One-shot cryptographic nonce authentication and server-derived tab hosts for the Shields element picker.
- Hardened loopback Shields extension bridge (`Host` anti-DNS-rebinding validation, strict built-in extension `Origin` allowlist, constant-time token comparison, bounded headers).
- Fail-closed mandatory SHA-256 verification, HTTPS/GitHub host allowlisting, System32-resolved tools, pure Win32 process teardown, archive traversal/symlink/gzip-bomb defenses, and Windows DLL search-order hardening across all binaries.

## SHA-256 Checksums

```text
{sums_text.strip()}
```
"""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tag", required=True, help="Release tag (e.g. v0.1.0 or v0.1.1)")
    parser.add_argument("--repo", default=DEFAULT_REPO, help=f"GitHub owner/repo (default: {DEFAULT_REPO})")
    parser.add_argument("--crust-target", default=r"F:\cef-build\crust-target", help="Cargo target dir for workspace")
    parser.add_argument("--native-target", default=r"F:\cef-build\native-target", help="Cargo target dir for native/")
    parser.add_argument("--skip-build", action="store_true", help="Reuse already-built release binaries")
    parser.add_argument("--skip-tests", action="store_true", help="Skip Clippy and unit tests during build")
    parser.add_argument("--run-e2e", action="store_true", help="Run live E2E verification suite before publishing")
    parser.add_argument("--skip-push", action="store_true", help="Do not run git push before creating/updating release")
    parser.add_argument("--allow-dirty", action="store_true", help="Allow uncommitted working-tree changes")
    parser.add_argument("--audit-history", action="store_true", help="Scan full git commit history for secrets/PII")
    parser.add_argument("--make-public", action="store_true", help="Flip repo visibility to public after full history audit passes")
    parser.add_argument("--dry-run", action="store_true", help="Verify everything without pushing or modifying GitHub")
    args = parser.parse_args()

    if not re.fullmatch(r"v?\d+\.\d+\.\d+([-.][A-Za-z0-9.]+)?", args.tag):
        sys.exit(f"Invalid release tag format: {args.tag!r}")

    print(f"=== Crust Release Publisher ({args.repo} @ {args.tag}) ===")

    # 1. Git status & hygiene checks
    status = run(["git", "status", "--porcelain"], capture=True).stdout.strip()
    if status and not args.allow_dirty:
        sys.exit(f"Working tree is dirty. Commit or pass --allow-dirty:\n{status}")

    print("\nRunning tracked-file secret & PII audit...")
    findings = audit_tracked_files()
    if args.audit_history or args.make_public:
        print("Running full git history secret & PII audit...")
        findings.extend(audit_git_history())
    if findings:
        print("\nAUDIT FAILED — refusing to publish/make public:")
        for f in findings:
            print("  -", f)
        sys.exit(1)
    print("Audit clean: 0 secret/PII findings.")

    crust_target = Path(args.crust_target)
    native_target = Path(args.native_target)

    if not args.skip_build:
        build_all(crust_target, native_target, run_tests=not args.skip_tests, run_e2e=args.run_e2e)

    setup_exe, native_exe = resolve_artifacts(crust_target, native_target)
    for asset in (setup_exe, native_exe):
        if not asset.is_file():
            sys.exit(f"Missing release artifact: {asset}")

    # 2. Stage release artifacts and generate SHA256SUMS.txt
    with tempfile.TemporaryDirectory(prefix="crust-release-") as stage_str:
        stage = Path(stage_str)
        staged_setup = stage / "CrustSetup.exe"
        staged_native = stage / "crust-native.exe"
        shutil.copy2(setup_exe, staged_setup)
        shutil.copy2(native_exe, staged_native)

        setup_sha = sha256_file(staged_setup)
        native_sha = sha256_file(staged_native)
        sums_text = (
            f"{setup_sha}  CrustSetup.exe\n"
            f"{native_sha}  crust-native.exe\n"
        )
        sums_path = stage / "SHA256SUMS.txt"
        sums_path.write_text(sums_text, encoding="utf-8", newline="\n")

        notes_path = stage / "RELEASE_NOTES.md"
        notes_path.write_text(release_notes_text(args.tag, sums_text), encoding="utf-8", newline="\n")

        print("\nStaged Release Artifacts:")
        print(f"  CrustSetup.exe   : {staged_setup.stat().st_size / (1024 * 1024):.2f} MB  sha256={setup_sha}")
        print(f"  crust-native.exe : {staged_native.stat().st_size / (1024 * 1024):.2f} MB  sha256={native_sha}")
        print(f"  SHA256SUMS.txt   : {sums_path.stat().st_size} bytes")

        if args.dry_run:
            print("\n[DRY RUN] Skipping git push, GitHub Release upload, and visibility change.")
            return

        # 3. Push git branch
        if not args.skip_push:
            print("\nPushing main branch to origin...")
            run(["git", "push", "-4", "origin", "main"])

        # 4. Create or update GitHub Release
        print(f"\nPublishing GitHub Release {args.tag} on {args.repo}...")
        exists = subprocess.run(
            ["gh", "release", "view", args.tag, "--repo", args.repo],
            cwd=str(REPO_ROOT),
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        ).returncode == 0

        if exists:
            run([
                "gh", "release", "upload", args.tag,
                str(staged_setup), str(staged_native), str(sums_path),
                "--repo", args.repo, "--clobber",
            ])
            run([
                "gh", "release", "edit", args.tag,
                "--repo", args.repo,
                "--title", f"Crust {args.tag}",
                "--notes-file", str(notes_path),
            ])
        else:
            run([
                "gh", "release", "create", args.tag,
                str(staged_setup), str(staged_native), str(sums_path),
                "--repo", args.repo,
                "--title", f"Crust {args.tag}",
                "--notes-file", str(notes_path),
            ])

        # 5. Flip repository visibility to public if requested (only after clean full-history audit)
        if args.make_public:
            print(f"\nSwitching {args.repo} visibility to PUBLIC...")
            run([
                "gh", "repo", "edit", args.repo,
                "--visibility", "public",
                "--accept-visibility-change-consequences",
            ])

        url = run(
            ["gh", "release", "view", args.tag, "--repo", args.repo, "--json", "url", "-q", ".url"],
            capture=True,
        ).stdout.strip()
        print(f"\nDONE: Release published at {url}")


if __name__ == "__main__":
    main()
