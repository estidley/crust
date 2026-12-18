# Security Policy

## Supported Versions

Crust is in early development. Security fixes are applied to the `main` branch.

| Component | Status |
|---|---|
| Chromium version (`crates/`) | Active development — tracks pinned CEF/Chromium security updates |
| All-Rust experiment (`native/`) | Experimental — single-process without a page sandbox; **do not sign in to sensitive accounts with it** |

## Reporting a Vulnerability

Please do **not** open a public GitHub issue for security vulnerabilities.

Instead, report security problems privately through GitHub's
**Security Advisories** ("Report a vulnerability") on this repository. Include:

- Which version you tested (Chromium `crates/` or all-Rust `native/`) and the
  commit hash or release version.
- Steps to reproduce, a minimal proof-of-concept page or test case, and the
  expected vs. actual behavior.
- Any relevant crash logs or affected URLs (with personal data removed).

## Scope Notes

- **Chromium / CEF engine vulnerabilities** should also be checked against
  upstream Chromium security advisories; Crust picks them up by updating the
  pinned CEF version in `crates/crust/Cargo.toml` and `tools/build_cef.py`.
- **All-Rust experiment (`native/`):** Missing process isolation, sandboxing,
  and Content Security Policy enforcement are known, documented limitations in
  [docs/DESIGN.md](docs/DESIGN.md#the-all-rust-version).
