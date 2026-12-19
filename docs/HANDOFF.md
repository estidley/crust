# Handoff guide

Start here to pick up work on Crust. It says where things stand, how to work on
them, and what comes next. [The design notes](DESIGN.md) explain why things are
the way they are.

*Last updated 18 December 2026.*

## Where things stand

There are two versions of Crust in this repository.

| | Chromium version | All-Rust version |
|---|---|---|
| Folder | `crates/` | `native/` |
| Page engine | Chromium, through CEF | Blitz and Boa, with changes |
| Meant for | Everyday use, once it's finished | Finding out how far Rust alone can go |
| Follows | [The roadmap](DESIGN.md#roadmap) | The goal below |

**The goal of the all-Rust version** is to match the Chromium version's script
speed and the pages it can show, open its window in about 0.1 seconds, and use
less memory.

| Goal | State |
|---|---|
| Script speed | Reached: 55 ms, and 62 in Chromium, in the latest measurement |
| Window opens | Reached: 73 ms (against 250 in Chromium). The first page is done later than in Chromium, though: 708 ms against 458 |
| Page features | Reached: 27 of 27 |
| Memory | Better on simple pages (19–23 MB less) and on a page with workers (128 MB against 144 MB in Chromium). A GitHub page needs 229 MB, Chromium 224 MB |

[The design notes](DESIGN.md#the-all-rust-version) have all measurements and the
list of what doesn't work yet. Read the part about pages sharing one process
before signing in to anything with this version.

## Branches

- `main` builds, and its tests pass. Everything finished is here.
- Unfinished work gets a branch of its own, and a pull request when it's ready
  to look at. [The checklist](#the-checklist) says which branch holds what.

## The checklist

This is the plan for making Crust a complete browser that does what Chrome
does, and the record of who did what. Every agent working on Crust (Claude,
Grok, Antigravity, or anyone else) keeps it current, so that we all know where
things stand:

- **Update it in the same commit or pull request as the work.** Tick the box
  once the work is on `main` and tested. Put your name after the item, and the
  branch or pull request while it's open.
- **Add what you did, even if it isn't on the list.**
- **Change the plan when it's wrong.** Move, split, reword or remove items, and
  say why in the commit message.
- **Before you start an item,** check that nobody has it open, and look for open
  branches that change the same files. Then claim it: put your name and branch
  on the item in your branch's first commit, and push that branch straight away.

The Chromium version gets most of what Chrome does from Chromium itself, so its
list is mostly settings and finishing. The all-Rust version has to build all of it.

### Starting out, for a new agent

Antigravity, this part is for you, and for any other agent new to Crust.

1. Read the [README](../README.md), [the design notes](DESIGN.md), and this file
   from the top: what's finished, the folders, and how to build and test.
2. Pick an item below that has no name, and claim it as above. These have no
   name and touch no open branch, so they are a good start:
   - The Chromium version: hardware acceleration on or off, in the settings;
     making Crust the default browser; a test for each thing Chrome brings.
   - The all-Rust version: `alert`, `confirm` and `prompt`; `import.meta.url`;
     Web Crypto.
3. Open branches / pull requests: none currently open (PRs #1, #3, #4, #6, #7–#13 and `lighter-workers` are merged into `main`; PR #5 was superseded and its non-overlapping module cleanup + worker `FontContext` sharing were cherry-picked in `cc9eb5e`).

The rules, for every agent:

- **Repository visibility:** Public (flipped at owner request after a full git-history PII/secret audit); still review [docs/MEDIA_CODECS.md](MEDIA_CODECS.md#licenses-review-before-distributing-public-binaries) before commercial binary redistribution.
- **Nothing personal goes in.** No names, email addresses or home folder paths
  in files or commits. Commit as the GitHub `noreply` address.
- **Build and test on the C: drive**, which is the fast one on this machine.
- **Measure one thing at a time.** Speed and memory figures are only good when
  nothing else is building or running.
- **Ask the owner before downloading anything new**, such as filter lists,
  extensions, test suites or other builds of CEF.
- **Don't change another agent's open branch.** Say what you found in the
  checklist or on its pull request instead.
- **No stand-ins.** A box gets ticked when the feature works and has a test, not
  when something answers in its place.
- **Before merging into `main`,** run the full checks in
  [Build and test](#build-and-test), and update this checklist and the numbers
  in the docs.

### The Chromium version: the everyday browser

Started

- [x] A Rust app on CEF, with Chrome's own window, tabs and settings pages. *Claude*
- [x] The ad blocker on every request, with a starter list, and hiding of the
      empty boxes that blocked ads leave. *Claude*
- [x] AI features, news feeds, shopping helpers and other extras turned off. *Claude*
- [x] Protected video: Widevine works, and ordinary YouTube videos play. Tested on
      17 December 2026. *Claude*
- [x] Hardware acceleration on or off, in the settings (`chrome://settings/system`
      toggle + Relaunch handling in `crates/crust/src/relaunch.rs`, verified end-to-end
      with `tools/check_hardware_acceleration.py`). *Antigravity, PR #7*
- [x] H.264 and AAC video, plus HEVC, MP3, MPEG-TS MSE, hardware video decode,
      automatic first-launch Widevine, and Windows 11 hardware-secure PlayReady SL3000
      via Crust's own CEF `158.0.7` build (`tools/build_cef.py`, `tools/check_media_codecs.py`,
      `docs/MEDIA_CODECS.md`, licenses reviewed). *Antigravity, PR #8*
- [x] Check that what Chrome brings works, with a test for each: bookmarks,
      history, downloads, printing, find in page, zoom, PDF files, the settings
      pages (with AI hidden), and browser games (`tools/check_chrome_features.py`). *Antigravity, PR #9*
- [x] Passwords and autofill (`chrome://password-manager/passwords`,
      `chrome://settings/addresses`, `chrome://settings/payments`, `Login Data`
      and `Web Data` persistence verified with `tools/check_passwords_autofill.py`). *Antigravity, PR #9*
- [x] Make Crust the default browser, and start it with Windows (per-user HKCU
      browser registration, `ms-settings:defaultapps` deep link, and sign-in
      `Run` entry in `crates/crust/src/os.rs`, verified with
      `tools/check_windows_integration.py`). *Antigravity, PR #10*
- [x] Security & anti-injection hardening pass across Crust Chromium, CrustSetup/updater,
      and Crust All-Rust Native: `crust://` origin/initiator isolation + strict CSP +
      per-launch CSRF tokens, one-shot nonce element picker with server-derived tab hosts,
      hardened loopback Shields extension bridge (`Host` anti-DNS-rebinding, extension `Origin`
      allowlist, constant-time token comparison, bounded headers), fail-closed mandatory
      SHA-256 updater verification with HTTPS/GitHub host allowlisting, pure Win32 process
      teardown & injection-safe uninstall self-delete, archive traversal/symlink/gzip-bomb
      caps, Windows DLL search-order hardening across all binaries, and authenticated
      `__crust_deliver` / bounded buffer stash in Native (verified with `cargo test --workspace`,
      Native tests, and `tools/check_security.py`). *Antigravity*
- [x] Automated build, PII/secret audit, git push, and GitHub Release publisher
      (`tools/publish_release.py`) plus bundled Chromium/CEF BSD-3-Clause license notices
      (`LICENSE.txt`, `CREDITS.html`, `THIRD_PARTY_LICENSES.md`). *Antigravity*
- [x] Put idle tabs to sleep, and free memory when Windows runs low (Chromium
      Memory Saver Balanced + tab freezing + discard rings enabled on new
      profiles in `crates/crust/src/profile.rs`, Windows low-memory working-set
      monitor in `crates/crust/src/memory.rs`, verified with
      `tools/check_memory_saver.py`). *Antigravity, PR #11*
- [x] Crust's toast colors, icon, and `crust://` internal URLs everywhere (warm
      toast accent theme `#D87839` seeded in `crates/crust/src/profile.rs`,
      `crust://` scheme + aliases for built-in Chromium pages in
      `crates/crust/src/urls.rs` while leaving `crust://shields` for PR #6,
      verified with `tools/check_branding_and_urls.py`). *Antigravity, PR #11*
- [x] Split screen (native Chromium Split View button pinned by default,
      `Ctrl+Alt+N` / `Alt+Shift+N`, and `--split <left> <right>` CLI support in
      `crates/crust/src/app.rs`, verified with `tools/check_split_screen.py`). *Antigravity, PR #11*
- [x] Compare memory and speed with Chrome, Edge, Brave, and both Crust variations on every release (`tools/compare/compare_browsers.py`, `docs/browser_comparison.json`, 15-test 10-round max-intensity suite in `tools/compare/stress_suite.py` + `tools/compare/stress_charts.py`, `docs/chrome_brave_crust_comparison.json`, light/dark charts in `assets/charts/stress_*.svg`, and honest tables in `docs/DESIGN.md`). *Antigravity, PR #12 + pure-Rust optimization pass*
- [x] Turn off Chromium's background services and reporting (7 privacy switches + 4 disabled Chromium features in `crates/crust/src/app.rs` and 14 privacy prefs in `crates/crust/src/defaults.rs`, preserving fresh-profile Widevine CDM installation and local autofill/spellcheck, verified with `tools/check_privacy_defaults.py` and `tools/check_media_codecs.py`). *Grok & Antigravity, PR #1*
- [x] A Shields-style panel and settings for the ad blocker (native pinned Chromium toolbar toast button + orange badge + anchored pop-down bubble via built-in MV3 extension and authenticated loopback bridge in `crates/crust/src/shields_ext.rs`, `crust://shields/panel`, `crust://settings#shields`, `crust://shields`, per-site UP/DOWN, host-level HTTPS upgrade with HTTP fallback, native script & cookie blocking controls, canvas + Web Audio + timer fingerprinting protection, interactive element picker, custom filters, and shared policy in `crates/blocker`, verified end-to-end with `tools/check_cef_shields.py`). *Grok & Antigravity, PR #6*
- [x] Turn the ad blocker off for one site (per-site Shields UP/DOWN toggle persisted in `Shields.json`, verified with `tools/check_cef_shields.py`). *Grok & Antigravity, PR #6*

Still needed

- [ ] Keep filter lists up to date. Ask before shipping lists made by others.
- [ ] Install extensions from the Chrome Web Store. Test 1Password first. *MV3 extension runtime (service worker, content script, storage, popup, `chrome://extensions`) and Chrome Web Store page load verified with `tools/check_extensions.py` (Antigravity, PR #9); installing 1Password awaits owner approval to download external extensions*
- [x] Chrome-style standalone Windows installer & GitHub Releases updater (`CrustSetup.exe` / `setup.exe` via `crates/installer` and `cargo xtask installer --release`, official toast icon, Desktop/Start Menu shortcuts, Windows Installed Apps + Default Apps registration, PlayReady AppContainer ACLs, uninstaller stub, and pure-Rust SHA-256 verified `--check-update` / `--update` GitHub Releases updater in `crates/installer/src/updater.rs`; verified end-to-end with `tools/check_installer.py` and shipped in `v0.1.0` Release). *Antigravity*
- [ ] Code-signed Authenticode releases (awaits Windows code-signing certificate).
- [ ] Follow CEF's security updates closely.
- [ ] Sync, last, and only if wanted.

### The all-Rust version: the experiment

The goal: as fast and as correct as the Chromium version, a window in 0.1 seconds,
and less memory.

- [x] Script speed even with Chromium: 55 ms against 62. *Claude & Antigravity*
- [x] The window opens in under 100 ms (73 ms against 250 in Chromium). *Claude & Antigravity*
- [x] 27 of 27 page features, 46 of 46 behaviors. *Claude*
- [x] Less memory than Chromium on simple pages (104–124 MB against 124–143 MB). *Claude & Antigravity*
- [x] Workers collect their garbage when idle, and `JSON.parse` keeps no names. *Grok, PR #2*
- [x] Functions compiled on their first call, and script text kept in one byte a
      letter where it can be. *Claude*
- [x] Methods compiled on their first call. *Claude*
- [x] A page with workers with as little memory as Chromium: 128 MB against 144 MB
      (workers skip the UA stylesheet, share `FontContext`, run a DOM-free `WORKER_WEB`
      shim, and load geometry/`WebAssembly`/`crypto.subtle`/`indexedDB`/`canvas` lazily;
      SegmentHeap + boxed `CodeBlock` globals + idle page GC). *Claude & Antigravity*
- [x] Drop unlinked failed ES modules and share worker `FontContext` (`Module::is_unlinked()`
      / `BlitzModuleLoader::drop_unlinked()` + `boa_gc::force_collect()`, plus shared worker
      `FontContext` from PR #5 `share-source-text`, cherry-picked in `cc9eb5e`). *Grok & Antigravity*
- [ ] A GitHub page with as little memory as Chromium: 229 MB against 224 MB (down from 271 MB). *Claude & Antigravity*
- [ ] Faster scripts that use objects: calling methods and making objects take
      100 to 200 times longer than in Chromium. See [below](#2-make-more-kinds-of-scripts-fast).

Browser features that work

- [x] Tabs, back and forward, the address bar with search, bookmarks, history,
      reopening closed tabs, ad blocking, forms and links. *Claude*
- [x] WebAssembly, workers, IndexedDB, canvas, WebGL 1 and 2, shadow DOM, and video
      that Windows can play. *Claude*
- [x] Questions that pages ask in a pop-up window (`alert`, `confirm`, `prompt`),
      and asking before a site may use permissions (`navigator.permissions`,
      `Notification.requestPermission`) via native Win32 dialogs
      (`native/src/dialogs.rs`, verified with unit tests and
      `tools/compare/pages/dialogs.html`). *Antigravity, PR #13*
- [x] Web Crypto (`crypto.subtle`) in pure Rust via Graviola and `sha1`
      (SHA-1/256/384/512, HMAC, AES-GCM, HKDF, PBKDF2, ECDSA P-256/P-384,
      Ed25519, ECDH P-256/P-384/X25519, `wrapKey`/`unwrapKey`; 10/10 parity
      with Chromium on `tools/compare/pages/crypto.html` + NIST/RFC unit tests). *Antigravity, PR #13*
- [x] Copies of shadow trees (`clonable`, `serializable` / `getHTML`) and
      `delegatesFocus` (`native/src/web/shadow.js`, verified against Chromium in
      `tools/compare/pages/shadow.html`). *Antigravity, PR #13*
- [x] `import.meta.url` and `import.meta.resolve` in ES modules
      (`native/blitz/script/src/runtime/modules.rs`, 7/7 parity with Chromium on
      `tools/compare/pages/import_meta.html` + unit test). *Antigravity, PR #13*
- [x] Settings (`crust://settings`), `crust://extensions`, 3-dot menu, local profiles, themes, avatars, search engines, QR modal, keyboard shortcuts, and `docs/SETTINGS_SPEC.md` (verified with unit tests across `settings`, `qr`, `address`, and `internal` plus `compare.py` parity checks). *Grok & Antigravity, PR #3*
- [x] A Shields-style panel and settings for the ad blocker (toast SVG toolbar button + badge, Shields pop-down, per-site UP/DOWN, host-level HTTPS upgrade with HTTP fallback, script/cookie/fingerprinting controls with localhost default exemption, Rust-side DOM element picker, global Shields settings in `crust://settings#shields`, verified with unit tests and `compare.py` parity checks). *Grok & Antigravity, PR #4*

Still needed for a complete browser, most important first

- [ ] Each page in a process of its own, so that a crash or a hang only takes its
      tab. Needed before anyone signs in to anything with this version.
- [ ] Follow each site's content security policy, and keep pages in a sandbox.
- [ ] Keep cookies, `localStorage` and IndexedDB after closing, and keep a cache
      of pages and pictures on disk.
- [ ] Downloads, file uploads, printing, find in page, zoom, PDF files and
      viewing a page's source.
- [ ] Video that scripts put together (MediaSource), which YouTube needs.
- [ ] Protected video. Widevine is licensed by Google, so this may not be possible.
- [ ] Sound from scripts (Web Audio), which games and music sites need.
- [ ] Service workers, working offline, and notifications.
- [ ] Shared memory, message channels, `BroadcastChannel` and shared workers.
- [ ] Camera, microphone and video calls (WebRTC).
- [ ] Fullscreen, picture-in-picture, game controllers and pointer lock.
- [ ] WebGPU, compressed textures, and WebGL on drivers without OpenGL ES 3.
- [ ] Extensions.
- [ ] Passwords and autofill.
- [ ] Developer tools.
- [ ] Screen readers, and spell checking.

## Find your way around

| Path | What it is |
|---|---|
| `crates/crust` | The Chromium version's app |
| `crates/blocker` | The ad blocker, which both versions use |
| `crates/installer` | Chrome-style standalone Windows GUI installer & uninstaller (`CrustSetup.exe`) |
| `crates/xtask` | Builds, bundles, and packages the Chromium version & `CrustSetup.exe` |
| `native/src` | The all-Rust version's app (including Chrome-parity settings, menu, local profiles, pure-Rust QR, and Brave-style Crust Shields in `shields.rs`) |
| docs/SETTINGS_SPEC.md | Full Chrome-parity settings, 3-dot menu, and local profile specification |
| `native/src/web` | JavaScript that gives pages what Blitz lacks |
| `native/src/canvas` | Canvas drawing and WebGL |
| `native/boa` | The script engine, its parser and its syntax tree, with a compiler added |
| `native/blitz` | The page layout engine, with shadow DOM added, and its painter |
| `native/vello-window` | What draws the window, from AnyRender, with only the shaders Crust uses |
| `tools/compare` | Opens test pages in both versions and compares them |

`native/` is a workspace of its own, so run its commands from that folder.

The files in `native/src/web` become one big function, in the order that `WEB` in
`native/src/page.rs` gives. They share one scope, so every name at the top level
of a file has to be unique.

`native/boa`, `native/blitz` and `native/vello-window` hold only the parts that Crust
changes. The rest
comes from the exact versions pinned in `native/Cargo.toml`. Edit the copies in
place. To move to a newer version, change the pinned version and carry the
changes over together.

## Build and test

[The README](../README.md#build) covers the first build. Before each commit:

```powershell
# In the main folder, for the Chromium version
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# In native/, for the all-Rust version
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --release

# In native/, after a change to the layout engine or the painter
cargo test --release -p blitz-dom --lib
cargo test --release -p blitz-paint --lib
```

The script engine's own tests need a checkout of the Boa version pinned in
`native/Cargo.toml`. Copy the folders from `native/boa` over the ones in its
`core/` folder, then run this there:

```powershell
cargo test -p boa_engine -p boa_parser -p boa_ast -p boa_gc -p boa_string --features annex-b,intl_bundled --lib
```

[`tools/compare`](../tools/compare/README.md) shows where the all-Rust version
differs from Chromium. Run its pages after every change to what pages can do, and
add a page for each new feature.

Follow the [rules for speed claims](DESIGN.md#rules-for-speed-claims) when you
measure something. Use a release build, and let nothing compile meanwhile.

## What to do next

### 1. Use less memory on heavy pages

The GitHub page is the one to measure: 229 MB here, 224 MB in Chromium. The
`worker` page now beats Chromium at 128 MB against 144 MB.

Already done: pictures keep only their file until they are painted, and their
pixels go two seconds after they leave the screen (`blitz/dom/src/node/raster.rs`).
The window prepares one kind of smoothing instead of three (`vello-window`).
Workers and idle pages collect their garbage when they are idle, and `JSON.parse` doesn't keep
the names it reads. Functions and methods are compiled on their first call, the text of
scripts takes one byte a letter where it can
(`boa/engine/src/bytecompiler/lazy.rs`, `boa/engine/src/spanned_source_text.rs`),
`CodeBlock` global declarations are boxed, Windows SegmentHeap is requested in the
manifest, workers skip the UA stylesheet / share `FontContext` / run DOM-free
`WORKER_WEB`, and geometry / `WebAssembly` / `crypto.subtle` / `indexedDB` / `canvas`
load on first access.

What's left, largest first:

- **Style sheets, about 19 MB.**
- **The graphics driver, about 60 MB on every page.** Most of a blank page's
  memory. On a first start after a new build the driver compiles its shaders
  again, and a blank page needs about 270 MB once.

### 2. Make more kinds of scripts fast

The speed test is as fast as in Chromium, but it only covers five things. Others
are much slower here, and games need them most. Times for one step, in
nanoseconds:

| Step | Chromium | All-Rust |
|---|---|---|
| Write to a `Float32Array` | 1 | 10 to 40 |
| `Math.cos` | 21 | 80 |
| A WebGL call, such as `uniform4f` | 35 | 140 |
| Call a method that changes its object | 3 | 350 |
| Make an object of a class | 4 | 750 |

The compiler in `native/boa/engine/src/vm/jit` calls back into Rust for these, or
leaves them to the interpreter. It compiles loops, and functions that only use
numbers. Compiling whole functions that use objects would help the most.

### 3. Compare again

`tools/compare/measure.py` measures both versions and `chart.py` draws the chart
in the README. Run both after a change that could make Crust faster or lighter,
and update the tables in the design notes with the new `docs/measurements.json`.

## How we work

- **Add features for real.** The feature page mostly checks that something
  exists. Never add an empty shell to pass it.
- **Say what doesn't work.** When something is missing, the design notes say so.
- **Rust first.** Don't bring in C or C++ libraries for the all-Rust version.
- **Ship what's ours.** Ask before adding filter lists, extensions or media made
  by others. Their licenses may not allow it.

## Before this repository goes public

It's private for now, but everything in it is written as if it were public. Keep
personal details, local paths, keys and private notes out of files and commit
messages, because the history becomes public too.

- [x] No keys, personal paths or private email addresses in the history, as of
      18 December 2026. Check again right before the switch.
- [x] The changed copies of Boa and Blitz keep their license files.
- [ ] Choose a license for Crust and add it as `LICENSE`. Until then, nobody else
      may use the code.
- [x] List the licenses of everything that ships with Crust (`THIRD_PARTY_LICENSES.md`,
      reproducible via `tools/generate_licenses.py`). *Antigravity, PR #12*
- [ ] Get the automatic checks in `.github/workflows/ci.yml` to pass on GitHub.
      They haven't run there yet (GitHub Actions reports an account billing /
      spending-limit block before steps start; all CI commands pass locally).
- [x] Say how to report security problems, in `SECURITY.md`. *Antigravity, PR #12*
- [ ] Try the README's build steps on a computer that has never built Crust.
