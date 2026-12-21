# Security Policy

## Supported Versions

Crust is experimental. Security fixes go into the `main` branch.

Pages share one process with the window, without a sandbox, and a site's content
security policy is ignored. **Don't sign in to sensitive accounts with it.**

## Reporting a Vulnerability

Please do **not** open a public GitHub issue for security vulnerabilities.

Instead, report security problems privately through GitHub's
**Security Advisories** ("Report a vulnerability") on this repository. Include:

- The commit hash or release version you tested.
- Steps to reproduce, a minimal proof-of-concept page or test case, and the
  expected vs. actual behavior.
- Any relevant crash logs or affected URLs (with personal data removed).

## Scope Notes

- Missing process isolation, sandboxing and content security policy are known
  limits, listed in [docs/DESIGN.md](docs/DESIGN.md#what-it-cant-do-yet).
- Problems in Blitz, Boa, Wasmtime or another part that Crust builds on should
  also go to that project.
