# Handoff guide

Start here to pick up work on Crust. It says where things stand, how to work on
them, and what comes next. [The design notes](DESIGN.md) explain why things are
the way they are.

*Last updated 21 December 2026.*

## Where things stand

Crust is one browser, and every part of it is Rust: `native/`, built on Blitz and
Boa with changes. The owner decided on 21 December 2026 to drop the version on
Chromium and work only on this one. Commit `256cf22` is the last with the Chromium
version, its installer and its updater. Don't bring Chromium or CEF back.

**The goal** is a complete browser that is as fast and as correct as Chrome, opens
its window in about 0.1 seconds, and uses less memory.

| Goal | State, measured on 18 December 2026 |
|---|---|
| Window opens in about 0.1 seconds | Reached: 97 ms, Chrome 268 |
| First page as soon as in Chrome | Not yet: 805 ms, Chrome 398 |
| Script speed | Even on the small speed test (55 ms). Far behind on heavy scripts: 3,027 ms, Chrome 105 |
| Web standards | 91.7% of 133 checks, Chrome 99.2% |
| Memory | Better on four real sites: 143 MB on average, Chrome 189 |

[The design notes](DESIGN.md) have all measurements and the list of
[what doesn't work yet](DESIGN.md#what-it-cant-do-yet). Read the part about pages
sharing one process before signing in to anything with Crust.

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

### Starting out, for a new agent

1. Read the [README](../README.md), [the design notes](DESIGN.md), and this file
   from the top: what's finished, the folders, and how to build and test.
2. Pick an item below that has no name, and claim it as above.
3. Look at the open branches first, so that two agents don't change the same files.

The rules, for every agent:

- **Treat everything here as public.** Files, commit messages and history alike.
- **Nothing personal goes in.** No names, email addresses or home folder paths
  in files or commits. Commit as the GitHub `noreply` address.
- **Build and test on the C: drive**, which is the fast one on this machine.
- **Measure one thing at a time.** Speed and memory figures are only good when
  nothing else is building or running.
- **Ask the owner before downloading anything new**, such as filter lists,
  extensions or test suites.
- **Don't change another agent's open branch.** Say what you found in the
  checklist or on its pull request instead.
- **No stand-ins.** A box gets ticked when the feature works and has a test, not
  when something answers in its place.
- **Before merging into `main`,** run the full checks in
  [Build and test](#build-and-test), and update this checklist and the numbers
  in the docs.

### What's finished

- [x] One browser instead of two: the Chromium version, its installer and its tools
      are out of the repository, and the test tools compare with Google Chrome. *Claude*
- [x] Script speed even with Chromium on the small speed test: 55 ms against 62. *Claude & Antigravity*
- [x] The window opens in under 100 ms (73 ms against 250 in Chromium). *Claude & Antigravity*
- [x] 27 of 27 page features, 46 of 46 behaviors. *Claude*
- [x] Less memory than Chromium on simple pages (104–124 MB against 124–143 MB). *Claude & Antigravity*
- [x] Workers collect their garbage when idle, and `JSON.parse` keeps no names. *Grok, PR #2*
- [x] Functions compiled on their first call, and script text kept in one byte a
      letter where it can be. *Claude*
- [x] Methods compiled on their first call. *Claude*
- [x] Big scripts read four times as fast or more: names are looked up in a table,
      nothing copies whole functions anymore, the optimizer goes through a script
      once, and functions that are called on the spot are not read twice. *Claude*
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

### Browser features that work

- [x] The window has the shapes and sizes of Chrome's: tabs with feet, a round address
      bar that leaves out `https://` and `www.` until it is clicked, and no empty
      bookmarks bar. The colors are Crust's own. *Claude*
- [x] Tabs, back and forward, the address bar with search, bookmarks, history,
      reopening closed tabs, ad blocking, forms and links. *Claude*
- [x] WebAssembly, workers, IndexedDB, canvas, WebGL 1 and 2, shadow DOM, and video
      that Windows can play. *Claude*
- [x] Every kind of element has the members it has in Chrome, and only those, which
      the libraries that YouTube uses count on. *Claude*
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

### Still needed for a complete browser, most important first

- [ ] Each page in a process of its own, so that a crash or a hang only takes its
      tab. Needed before anyone signs in to anything with Crust.
- [ ] Follow each site's content security policy, and keep pages in a sandbox.
- [ ] Keep cookies, `localStorage` and IndexedDB after closing, and keep a cache
      of pages and pictures on disk.
- [ ] Downloads, file uploads, printing, find in page, zoom, PDF files and
      viewing a page's source.
- [ ] Make YouTube's search page usable. Its scripts ask for the computed style of one
      element after another, and every question makes Crust work out styles and layout
      again, so the window hangs for a minute or more. The home page answers after
      about 14 seconds. *Claude, working on it*
- [ ] Read big scripts faster still. YouTube's main script of 9.7 MB takes about
      4 seconds, and the window hangs meanwhile. No single cause is left: the parser
      and the passes that check and analyze its result share the time.
- [ ] Video that scripts put together (MediaSource), which YouTube needs.
- [ ] Protected video. Widevine is licensed by Google, so this may not be possible.
- [ ] Sound from scripts (Web Audio), which games and music sites need.
- [ ] Service workers, working offline, and notifications.
- [ ] Shared memory, message channels, `BroadcastChannel` and shared workers.
- [ ] Camera, microphone and video calls (WebRTC).
- [ ] Fullscreen, picture-in-picture, game controllers and pointer lock.
- [ ] WebGPU, compressed textures, and WebGL on drivers without OpenGL ES 3.
- [ ] Extensions, from the Chrome Web Store too. Test 1Password first.
- [ ] Passwords and autofill.
- [ ] Developer tools.
- [ ] Screen readers, and spell checking.
- [ ] Tell pages when Windows is in dark mode. They always hear "light" now
      (`native/src/web/browser.js`, `native/src/window.rs`).
- [ ] Requests to another site that ask for cookies (`credentials: "include"`).
      Crust leaves the cookies out and hands over the answer. Chrome sends them, and
      refuses the answer unless the other site allows it. `behave.html` shows both.
- [ ] Split screen, and putting idle tabs to sleep.
- [ ] Being the default browser. Starting with Windows works, from the settings.
- [ ] An installer and updates. The ones for the Chromium version, in Rust, are in
      `crates/installer` at commit `256cf22` and could be a start. Signed programs
      need a certificate from the owner.
- [ ] Keep filter lists up to date. Ask before shipping lists made by others.
- [ ] Sync, last, and only if wanted.

## Find your way around

| Path | What it is |
|---|---|
| `crates/blocker` | The ad blocker |
| `native/src` | The app (including Chrome-parity settings, menu, local profiles, pure-Rust QR, and Brave-style Crust Shields in `shields.rs`) |
| `docs/SETTINGS_SPEC.md` | Full Chrome-parity settings, 3-dot menu, and local profile specification |
| `native/lists` | The filter lists that come with the ad blocker |
| `native/src/web` | JavaScript that gives pages what Blitz lacks |
| `native/src/canvas` | Canvas drawing and WebGL |
| `native/boa` | The script engine, its parser and its syntax tree, with a compiler added |
| `native/blitz` | The page layout engine, with shadow DOM added, and its painter |
| `native/vello-window` | What draws the window, from AnyRender, with only the shaders Crust uses |
| `tools/compare` | Opens test pages in Crust and in Google Chrome, and compares them |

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
# In native/
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --release

# In the main folder, after a change to the ad blocker
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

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

[`tools/compare`](../tools/compare/README.md) shows where Crust
differs from Google Chrome. Run its pages after every change to what pages can do, and
add a page for each new feature.

Follow the [rules for speed claims](DESIGN.md#rules-for-speed-claims) when you
measure something. Use a release build, and let nothing compile meanwhile.

## What to do next

### 1. Use less memory on heavy pages

The GitHub page is the one to measure. It needed 229 MB at the
last measurement, and a browser on Chromium 224 MB.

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

| Step | Chromium | Crust |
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

`tools/compare/measure.py` measures Crust and Google Chrome, and `chart.py` draws
the result. `stress_suite.py` runs the 15 heavier tests behind the charts in the
README, and `render_dashboard.py` draws those. Run both after a change that could make Crust faster or lighter,
and update the tables in the design notes with the new `docs/measurements.json`.

## How we work

- **Add features for real.** The feature page mostly checks that something
  exists. Never add an empty shell to pass it.
- **Say what doesn't work.** When something is missing, the design notes say so.
- **Rust first.** Don't bring in C or C++ libraries.
- **Ship what's ours.** Ask before adding filter lists, extensions or media made
  by others. Their licenses may not allow it.

## This repository is public

GitHub shows this repository as public since December 2026. Keep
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
