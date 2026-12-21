# For agents working on Crust

Start with [docs/HANDOFF.md](docs/HANDOFF.md). Its checklist is the shared plan:
what a complete browser needs, what's done, and who is working on what. Read
"Starting out, for a new agent" in it before you change anything.

Crust is one browser, all in Rust, in `native/`. The version on Chromium was removed
on 21 December 2026 at the owner's request. Don't bring it back.

In short:

- Claim an item in the checklist before you start, on a branch of your own.
- Keep the checklist current in the same commit as the work, with your name.
- Everything here is public. Nothing personal goes in files or commits.
- Build and test on the C: drive, and measure one thing at a time.
- Ask the owner before downloading anything new.
- Don't change another agent's open branch.
