"""Automated build, security-audit, git push, and GitHub Release publisher for Crust.

Builds (or reuses) the release artifacts:
  - crust-native.exe (Crust, a single file)
  - SHA256SUMS.txt   (its checksum)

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


def build_environment() -> dict:
    """The environment to build in. Without this the program would contain the names of the
    folders it was built in, and with them often the name of a person."""
    target = Path(os.environ.get("CARGO_TARGET_DIR", REPO_ROOT / "native/target"))
    cargo = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo"))
    rustup = Path(os.environ.get("RUSTUP_HOME", Path.home() / ".rustup"))
    folders = [(REPO_ROOT, "crust"), (target, "target"), (cargo, "cargo"), (rustup, "rustup")]
    flags = [f"--remap-path-prefix={folder}={name}" for folder, name in folders]
    return {**os.environ, "CARGO_ENCODED_RUSTFLAGS": "\x1f".join(flags)}


def audit_program(exe: Path) -> list[str]:
    """The folders of people that are named in the program."""
    folders = re.findall(rb"[A-Za-z]:[\\/]+Users[\\/]+[A-Za-z0-9._-]+", exe.read_bytes())
    return sorted({folder.decode() for folder in folders})


def changes_text(tag: str) -> str:
    """What CHANGELOG.md says about a version."""
    changes = (REPO_ROOT / "CHANGELOG.md").read_text(encoding="utf-8")
    parts = re.split(r"^## (.+)$", changes, flags=re.MULTILINE)
    texts = dict(zip(parts[1::2], parts[2::2]))
    if tag not in texts:
        sys.exit(f"CHANGELOG.md says nothing about {tag}")
    return texts[tag].strip()


def build_all(run_tests: bool):
    native = REPO_ROOT / "native"
    env = build_environment()
    if run_tests:
        print("\n[1/2] Running Clippy and unit tests...")
        run(["cargo", "clippy", "--all-targets", "--locked", "--", "-D", "warnings"], cwd=native, env=env)
        run(["cargo", "test", "--release", "--locked"], cwd=native, env=env)
    print("\n[2/2] Building the release program...")
    run(["cargo", "build", "--release", "--locked"], cwd=native, env=env)


def release_notes_text(tag: str, sums_text: str) -> str:
    return f"""# Crust {tag}

A web browser for Windows in which every part is Rust, the page engine included.

It's experimental. Pages share one process with the window, so don't sign in to
anything important with it.

## What changed

{changes_text(tag)}

## Downloads

| File | Description |
| :--- | :--- |
| **`crust-native.exe`** | Crust. There is nothing to install: download it and run it. |
| **`SHA256SUMS.txt`** | The checksum of the file above. |

## SHA-256 checksum

```text
{sums_text.strip()}
```
"""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tag", required=True, help="Release tag (e.g. v0.1.0 or v0.1.1)")
    parser.add_argument("--repo", default=DEFAULT_REPO, help=f"GitHub owner/repo (default: {DEFAULT_REPO})")
    target = Path(os.environ.get("CARGO_TARGET_DIR", REPO_ROOT / "native/target"))
    parser.add_argument("--exe", type=Path, default=target / "release/crust-native.exe", help="The built program")
    parser.add_argument("--skip-build", action="store_true", help="Reuse already-built release binaries")
    parser.add_argument("--skip-tests", action="store_true", help="Skip Clippy and unit tests during build")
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

    if not args.skip_build:
        build_all(run_tests=not args.skip_tests)

    if not args.exe.is_file():
        sys.exit(f"Missing release artifact: {args.exe}")
    if folders := audit_program(args.exe):
        sys.exit(f"The program names folders of this computer: {folders}. Build it with this tool.")

    # 2. Stage release artifacts and generate SHA256SUMS.txt
    with tempfile.TemporaryDirectory(prefix="crust-release-") as stage_str:
        stage = Path(stage_str)
        staged_native = stage / "crust-native.exe"
        shutil.copy2(args.exe, staged_native)

        native_sha = sha256_file(staged_native)
        sums_text = f"{native_sha}  crust-native.exe\n"
        sums_path = stage / "SHA256SUMS.txt"
        sums_path.write_text(sums_text, encoding="utf-8", newline="\n")

        notes_path = stage / "RELEASE_NOTES.md"
        notes_path.write_text(release_notes_text(args.tag, sums_text), encoding="utf-8", newline="\n")

        print("\nStaged Release Artifacts:")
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
                str(staged_native), str(sums_path),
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
                str(staged_native), str(sums_path),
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
