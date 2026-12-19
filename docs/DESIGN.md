# Design

## What Crust is

A complete everyday browser for Windows that is lighter than the alternatives.
It looks and behaves like Chrome, so there is nothing to relearn.

Left out on purpose: AI features, usage reporting, news feeds, shopping
assistants and other extras.

## The engine

A browser engine is tens of millions of lines of code, and extensions, browser
games and most sites are built for Chromium's. Crust uses Chromium for that and
keeps its own code in Rust.

| Option | Verdict |
|---|---|
| **Chromium Embedded Framework (CEF)** | **Chosen.** Crust stays a Rust program. CEF's Chrome style brings Chrome's own window, settings and extension support. |
| Fork Chromium | Full control, but changes to the window are in C++, builds take hours, and every Chromium update has to be merged by hand. |
| WebView2 | Simple, but it has no extension buttons or pop-ups and blocks the built-in settings pages. |
| Servo or another Rust engine | All Rust, but no Chrome extensions, and many sites still break. [Being tried](#the-all-rust-version) on the side. |

Known costs of CEF:

- The ready-made CEF builds leave out the H.264, AAC, HEVC, and Dolby formats
  that many video sites use. `tools/build_cef.py` builds Crust's own CEF with
  those codecs and Windows 11 PlayReady SL3000 enabled (see
  [docs/MEDIA_CODECS.md](MEDIA_CODECS.md) for build steps, DRM details, and
  licenses to check before shipping public binaries). Chromium fetches Widevine
  automatically on first launch, though Windows streaming services that require
  Google's Widevine Verified Media Path (VMP) signatures still require a
  commercial Widevine signing agreement unless they negotiate Windows 11
  PlayReady SL3000 instead.
- Security fixes arrive after CEF picks up each Chromium release, so Crust has
  to follow CEF updates closely.

If CEF's Chrome-style window turns out to be too limited, the fallback is a
Chromium fork. The Rust parts carry over either way.

## The all-Rust version

`native/` holds an experimental Crust without Chromium. The
[Blitz](https://github.com/DioxusLabs/blitz) engine lays out and draws pages,
[Boa](https://github.com/boa-dev/boa) runs their scripts, and reqwest, rustls and
Graviola load them. It shares the ad blocker with the Chromium version.

**What works.** Tabs, back and forward, the address bar with search, bookmarks,
history, reopening closed tabs, ad blocking, forms, and links. Hacker News,
GitHub, Wikipedia, BBC News, DuckDuckGo and the Rust book open and look right,
though some of GitHub's scripts still fail.

**How it fits together.** Blitz lacks many things that pages expect. `src/web/`
adds them in JavaScript before a page's own scripts run. Where that takes more
than JavaScript, such as `fetch`, cookies or `WebSocket`, it sends a message to
`src/bridge.rs`. `src/asks.rs` decides what scripts may read from other sites.

**How scripts got fast.** `boa/` holds the parts of Boa that Crust changes:

- `engine/src/vm/jit/` turns hot loops and number functions into machine code
  with [Cranelift](https://cranelift.dev), which is Rust too. The rest still runs
  in Boa's interpreter, and compiled code hands back to it whenever something
  unexpected happens. Its tests run every script both ways and compare the
  answers, including 400 random programs.
- Joining text, sorting, adding to lists, looking up properties and calling
  built-in functions take fewer steps.
- Garbage is collected less often.
- Lists, typed arrays, and properties that an object gets in its constructor
  skip the general rules when nothing special is involved. So do calls to `Math`,
  canvas and WebGL functions.
- Looking at an object doesn't count another reference to it, and interpreted and
  compiled code share the same short way to properties they have seen before.

**WebAssembly.** [Wasmtime](https://wasmtime.dev) turns it into machine code, with
the same Cranelift. `src/wasm.rs` and `src/web/wasm.js` connect it to pages. In a
test page with 31 checks, only the names of exported functions differ from
Chromium.

**Workers.** Each one is a thread with a script engine of its own, in
`src/worker.rs`. `src/web/worker.js` copies the messages between a worker and its
page. Shared memory, message channels and shared workers are missing.

**IndexedDB.** `src/database.rs` keeps each site's records in order and can undo
a transaction. `src/web/database.js` has the rules. On a page with 37 checks, only
the moment at which one event arrives differs from Chromium.

**Canvas.** `src/canvas/` draws with [tiny-skia](https://github.com/linebender/tiny-skia)
on the processor, and scripts call it directly. `blitz/` holds three parts of Blitz
with the small openings this needs. On a page with 40 checks, everything that
differs from Chromium is rounding at edges, plus a few places where Chromium
doesn't follow the standard. Many small steps are as fast as in Chromium or
faster, but large shapes aren't, because Chromium leaves those to the graphics
card.

**WebGL.** Both versions go to the graphics driver through OpenGL ES, in
`src/canvas/webgl.rs`. It checks every size and buffer first, so a page can't
reach memory that isn't its own. `src/web/webgl.js` has the rules for what pages
hand over, and only runs on pages that use WebGL. On a page with 73 checks, the
only difference from Chromium is two experimental functions. Each finished
picture is copied from the graphics card and back, which is why large canvases
and scenes with thousands of shapes are slower than in Chromium. Compressed
textures are missing, and it needs a driver with OpenGL ES 3, so it doesn't work
on every computer.

**Video and sound.** `src/media/` uses the player that's part of Windows, which
follows the same rules as a browser's. Anything that Windows can decode plays,
including H.264, which stock CEF builds leave out. The graphics card decodes
and shrinks each frame to the size it's shown at, so a 4K video with 60 frames a
second plays without dropping any. Sites that send video in pieces from a script,
such as YouTube, don't work yet, and neither does protected video.

**Animations** run as often as the display shows something new, such as 165 times
a second.

Shadow DOM keeps two trees. `blitz/dom/src/shadow.rs` holds the one that scripts
see apart from the one that is displayed, where slots and shadow roots have their
place, and `src/web/shadow.js` has the classes that pages use.

`src/memory.rs` keeps small pieces of memory at hand instead of asking Windows
each time.

**What it can't do yet.**

- Video that scripts put together (MediaSource).
- Downloads, file uploads, extensions, and printing.
- Remember cookies, `localStorage` and databases after it closes.
- Keep pages apart. They run in the same process as the window, so a page that
  crashes or hangs takes all of Crust with it. It also ignores a site's content
  security policy. **Don't sign in to anything important with it.**

**How it compares.** Measured on 18 December 2026, on one Windows 11 computer.
One browser at a time, fresh profiles, the same pages, and a window of 1280 by
900. Each number is the middle of 15 rounds for time and 3 for
memory, taken with `tools/compare/measure.py`.

| | Chromium version | All-Rust version |
|---|---|---|
| Page features that work, of 27 | 27 | 27 |
| Script speed test | 62 ms | **55 ms** |
| WebGL, 3,000 cubes | **165 frames a second** | 120 |
| Window opens | 250 ms | **73 ms** |
| Memory, example.com | 124 MB | **104 MB** |
| Memory, Hacker News | 129 MB | **106 MB** |
| Memory, the Rust book | 143 MB | **124 MB** |
| Memory, a GitHub page | **224 MB** | 229 MB |
| Memory, a page with workers | 144 MB | **128 MB** |
| Size on disk | 438 MB | **82 MB** |

The window opens before the graphics are ready, in plain Crust colors, and fills
in later. `src/app.rs` does this. The first page, a local test page, is done after
708 ms here and 458 ms in Chromium. While the computer is busy the window takes
closer to 0.2 seconds. The first start after a break is slower, at 0.4 seconds for
this version and up to 1.3 seconds for Chromium. The first start after a new build
needs far more memory, about 270 MB on a blank page, because the graphics driver
compiles its shaders again.

The script test has five parts, and each version wins some. This one is faster at
long loops (20 ms against 30) and sorting (9 against 18). Chromium is faster at
building text (8 ms against 13) and changing the page (2 against 11). Single
rounds took between 54 and 63 ms here, and between 58 and 73 in Chromium. Scripts that
mostly use objects and classes gain less from compiling, so a busy web app still
runs faster in Chromium.

Scripts aren't what makes the GitHub page heavy: without them it needs just as
much. Styles and pictures take about 45 MB each, and most of the rest is in the
engine's layout and drawing.

Profiling the script engine's memory on the GitHub page found that most of it is
compiled code: bytecode, the caches for looking up properties, and the text of
scripts, which every function keeps for `Function.prototype.toString`.

Each worker has a script engine of its own. Garbage was only collected once
enough had been allocated, so a worker that had finished its work kept what it no
longer needed. A worker now collects its garbage when it has nothing to do, if
more than 1 MB was allocated since the last collection. `JSON.parse` also kept the
names it read in the list of names that scripts share, where they stayed until
the end. It now uses a list of its own. The text of a script is copied without the
unused room it grew into.

Measured on the version before these changes and on this one, both built from the
same commit, each figure the middle of three rounds: the `worker` page went from
194 MB to 170 MB, and Chromium needed 142 MB. The GitHub page hardly changed,
from 279 MB to 277 MB, and Chromium needed 238 MB. example.com, Hacker News and
the Rust book stayed within a few MB of before. The script test took 56 to 65 ms
both before and after. Other builds were compiling during part of these rounds.

**Functions are compiled on their first call.** Boa compiled every function when
its script loaded, but the GitHub page calls only about one function in six. Now a
function starts as a small placeholder that knows where its text is. Its first call
reads that text again, works out its names in the scopes it was found in,
simplifies it the way its script was simplified, and compiles it
(`boa/engine/src/bytecompiler/lazy.rs`). A script with a direct `eval` anywhere is
compiled whole, as before, because `eval` can reach every name around it. Methods
of classes and object literals wait too, read again as the method of an object
literal, which is written the same way. Private methods can't be read that way, so
they are compiled with their class. With `CRUST_LAZY_CHECK=1`, each
function is compiled both ways on its first call, and any difference in the code is
printed. On the GitHub page, 1,904 functions came out the same. The `lazy` test page
checks the rest: function text, names, errors, `this`, `super`, private names and
`eval`. The text of scripts, which every function keeps for
`Function.prototype.toString`, is now kept in one byte a letter where it can be,
and as UTF-8 otherwise, instead of two bytes a letter.

Measured with `tools/compare/measure.py`, the GitHub page went from 271 MB to
238 MB, and Chromium needed 227 MB. The page with workers went from 167 MB to
162 MB, and Chromium needed 142 MB. The two measurements were taken hours apart,
and Chromium's figures moved by only a megabyte, so the pages themselves hardly
changed. The speed test stayed even: 56 ms here, 58 in Chromium. Once methods
waited too, the GitHub page needed 230 MB and Chromium 224, and the page with
workers 157 MB against 142.

**Lighter workers and lazy Web APIs.** Workers no longer load the browser's UA
stylesheet, share the page's `FontContext`, and run a dedicated DOM-free web
shim (`WORKER_WEB`). Geometry interfaces (`DOMMatrix`, `DOMRect`, `DOMPoint`),
`WebAssembly`, `crypto.subtle`, `indexedDB`, and `canvas`/`WebGL` all load on
first access instead of eagerly on every page or worker, `CodeBlock` global
declarations are boxed out-of-line (184 to 144 bytes), Windows SegmentHeap is
requested in the manifest, failed unlinked ES modules are dropped, and idle
pages collect garbage via `boa_gc::collect_when_idle`. Measured with
`tools/compare/measure.py`, the worker page dropped from 157 MB to **128 MB**
(16 MB less than Chromium's 144 MB), simple pages dropped by another 5–7 MB,
and the GitHub page stayed at 229 MB against Chromium's 224 MB even after
adding settings, local profiles, and Crust Shields.

**The way forward.** The Chromium version stays the everyday browser. This one
could replace it when it keeps pages in their own processes and passes the same
tests.

## Look and feel

Someone coming from Chrome should find every control without searching.

- Two rows at the top: tabs, then the toolbar. Nothing else by default.
- Tab row, left to right: tab search, tabs, new tab button, window buttons.
- Toolbar, left to right: back, forward, reload, the address bar taking all the
  spare width, then extensions and the menu.
- Same shortcuts, same right-click menus, same settings layout.
- Follows the Windows light or dark setting.
- Crust has its own name, icon and colors, and doesn't use Google's branding.

The all-Rust version implements this Chrome-familiar toolbar, favorites bar, Crust Shields toast button and Brave-style pop-down panel (with per-site toggles, expandable blocked list, interactive element picker, and global `crust://settings#shields` powered locally by `crates/blocker` / `adblock-rust`), extensions pop-out, local profiles (with 14 curated 3-tone color themes, custom hex themes, and 12 original generated SVG avatars), 3-dot menu, keyboard shortcuts, and `crust://settings` / `crust://extensions` pages. See [the settings and menu spec](SETTINGS_SPEC.md) for the full layout, privacy-first exclusions, fingerprinting enforcement boundaries, and follow-up roadmap (the Chromium version ships the matching Shields panel too; see [below](#crust-shields-in-the-chromium-version)).

CEF's Chrome style provides this window, so the work is trimming it, not
redrawing it.

## Privacy

Crust is private by default. The Chromium version turns off Chromium's
background services and the features that tell Google what you do, without
taking away local features such as spell checking and autofill from saved data.

- **Command-line switches** (`crates/crust/src/app.rs`): `--disable-background-networking`,
  `--disable-domain-reliability`, `--disable-breakpad`,
  `--metrics-recording-only`, `--no-pings`, `--disable-sync` and
  `--disable-default-apps` (periodic component polling is stopped by
  `--disable-background-networking`, while `--disable-component-update` is
  omitted so on-demand Widevine CDM installation still works on fresh profiles).
  It also turns off the `OptimizationHints`, `AutofillServerCommunication`,
  `MediaRouter` and `NetworkTimeServiceQuerying` features, while keeping any
  features that `--disable-features` already named.
- **Settings** (`crates/crust/src/defaults.rs`): Google Safe Browsing and its
  reports, suggestions on error pages, search suggestions, Google's spelling
  service, sites asking whether you can pay, Google's ad topics, ad auctions and
  ad measurement, sending feedback, URL-keyed data collection, looking for Cast
  devices, and loading pages ahead of time. "Do Not Track" is sent.

Like the settings that turn off AI features, these are set again on every
start, so turning one back on in Settings lasts only until Crust is closed.
Turning off Safe Browsing also turns off its warnings about dangerous sites and
downloads.

## Roadmap

Each step has to work, with tests, before the next one starts.

1. **Foundation.** A Rust app that opens a Chrome-style window with tabs.
   Confirm extensions, settings pages, downloads and games work.
2. **Everyday use.** Bookmarks, history, downloads, passwords and autofill,
   default browser, launch at startup, hardware acceleration on or off.
3. **Ad blocking.** Connect the blocker to every request, keep filter lists up
   to date, and add a per-site switch.
4. **Extensions.** Install from the Chrome Web Store. Check popular ones,
   starting with the 1Password extension.
5. **Memory and speed.** Put idle tabs to sleep, free memory when the PC runs
   low, and remove background services. Compare with Chrome, Edge and Opera on
   every release.
6. **Finish.** Split screen, installer, automatic updates, signed releases.
7. **Sync.** Last, and optional.

## Comparison with Chrome and Edge

Measured on 18 December 2026 on one Windows 11 computer with
`tools/compare/compare_browsers.py` (one browser at a time, fresh profiles,
1280 by 900 window, 5 speed/FPS rounds and 3 memory/idle-CPU rounds per site,
warm-up excluded; Opera was not installed on this machine and is measured
automatically when present). Every round is in
[docs/browser_comparison.json](browser_comparison.json).

| Metric | Crust (Chromium) | Google Chrome | Microsoft Edge |
|---|---:|---:|---:|
| Window opens | **268 ms** | 289 ms | 374 ms |
| First page is done | **485 ms** | 495 ms | 583 ms |
| Script test | **61 ms** | 62 ms | 69 ms |
| Animation frame rate | 146.7 fps | **147.9 fps** | 126.9 fps |
| example.com | **125 MB** (**0.11% CPU**) | 193 MB (1.37% CPU) | 444 MB (6.99% CPU) |
| Hacker News | **128 MB** (**0.00% CPU**) | 203 MB (1.51% CPU) | 423 MB (6.74% CPU) |
| The Rust book | **142 MB** (**0.09% CPU**) | 209 MB (1.27% CPU) | 591 MB (8.53% CPU) |
| A GitHub page | **225 MB** (**0.06% CPU**) | 296 MB (1.41% CPU) | 364 MB (1.75% CPU) |
| A page with workers | **142 MB** (0.11% CPU) | 209 MB (**0.02% CPU**) | 252 MB (0.03% CPU) |

Crust uses 67–75 MB less private memory than Chrome and 110–449 MB less than
Edge on every measured page, opens 21 ms faster than Chrome (106 ms faster than
Edge), and completes the first page and script test ahead of both. Chrome is
slightly ahead on the 2D animation frame rate test (147.9 vs. 146.7 fps) and
idle CPU on the worker page (0.02% vs. 0.11%).

## Max-Intensity 15-Test Comparison (Chrome vs. Brave vs. Both Crust Variations)

Measured on 18 December 2026 with `tools/compare/stress_suite.py` (10 timed rounds
per workload, 3 rounds per real-world site, warm-up excluded, fresh profiles,
1280×900 visible window, local `127.0.0.1` server including token-bucket paced
4K60 H.264 `39.45 Mbps` and VP9 `43.66 Mbps` streams). Full raw 10-round averages
and standard deviations are in
[docs/chrome_brave_crust_comparison.json](chrome_brave_crust_comparison.json),
with light/dark SVG charts in `assets/charts/stress_*.svg`.

| Workload (10-Round Mean) | Chrome HW ON | Chrome HW OFF | Brave HW ON | Brave HW OFF | Crust CEF HW ON | Crust CEF HW OFF | Crust Native Rust |
|---|---:|---:|---:|---:|---:|---:|---:|
| 01 Cold Window Open | 267.6 ms | 267.0 ms | 320.0 ms | 329.4 ms | 241.2 ms | 252.4 ms | **97.4 ms** |
| 02 First Local Page Ready | 397.8 ms | 396.1 ms | 422.8 ms | 480.4 ms | **383.8 ms** | 399.2 ms | 804.7 ms |
| 03 Heavy Page (6k cards + 600 imgs) | 680.0 ms | 605.9 ms | 620.9 ms | 771.5 ms | 878.9 ms | 1,014.7 ms | **579.2 ms** |
| 04 Heavy DOM Thrash (25k nodes) | 1,618.9 ms | **1,465.5 ms** | 1,552.4 ms | 1,530.3 ms | 1,971.2 ms | 2,049.4 ms | 5,270.5 ms |
| 05 CSS Paint (2,500 tiles) | 19.9 fps | 5.7 fps | **20.4 fps** | 5.7 fps | 14.6 fps | 5.4 fps | 18.3 fps (3.5% CPU) |
| 06 JS Compute (Sieve+Sort+Ray+JSON) | 105.3 ms | 107.9 ms | **105.0 ms** | 131.7 ms | 120.1 ms | 158.7 ms | 3,027.1 ms |
| 07 WebAssembly (150M i32 + 50M f64) | 743.5 ms | 732.2 ms | 751.5 ms | 751.3 ms | 789.7 ms | 770.0 ms | **308.2 ms** |
| 08 Parallel Web Workers (8×12M, 32 MB) | 92.2 ms | 97.9 ms | **89.2 ms** | 98.6 ms | 148.9 ms | 116.9 ms | 11,630.9 ms |
| 09 2D Canvas (40k shapes/frame) | 63.0 fps | 20.6 fps | **64.8 fps** | 21.7 fps | 33.0 fps | 17.4 fps | 4.6 fps |
| 10 3D WebGL (2.15M tris + 16-oct FBM) | 138.9 fps | 4.05 fps | 140.1 fps | 4.10 fps | 137.7 fps (**1.87% CPU**) | 4.07 fps | **164.2 fps** |
| 11 Paced 4K60 H.264 (39.5 Mbps) | 60.7 fps (**1.05% CPU**) | 60.7 fps (10.0% CPU) | 59.9 fps (1.72% CPU) | 60.7 fps (10.7% CPU) | 59.8 fps (1.11% CPU) | 59.4 fps (11.0% CPU) | 59.5 fps (0% drop, 1.68% CPU) |
| 12 Paced 4K60 VP9 (43.7 Mbps) | 59.0 fps (**0.96% CPU**) | 60.7 fps (13.5% CPU) | 59.8 fps (1.70% CPU) | 60.6 fps (14.2% CPU) | 59.2 fps (1.62% CPU) | 56.0 fps (18.6% CPU) | 49.0 fps (1.62% CPU) |
| 13 Web Crypto (32 MB) + IDB (1k) | **156.6 ms** | 157.7 ms | 159.4 ms | 163.4 ms | 214.5 ms | 221.6 ms | 876.4 ms |
| 14 Web Standards Parity (133 checks) | **99.2%** | 92.5% | 94.7% | 92.5% | 97.0% | 92.5% | 91.7% |
| 15 Privacy Blocking / Real-Site RAM | 0/5 · 188.6 MB | 0/5 · 167.8 MB | 0/5 · 178.2 MB | 0/5 · 160.7 MB | **5/5** · 172.3 MB | **5/5** · 154.1 MB | **5/5 · 143.4 MB** |

Where Crust loses honestly: Crust Chromium is built from CEF 158 with
`chrome_pgo_phase=0` and `disable_fieldtrial_testing_config=true` (no Google
proprietary PGO profile), so Blink/V8 CPU-bound paths (`Heavy Page Load`,
`DOM Thrash`, `CSS Paint`, `JS Compute`, `Canvas 2D`, `Crypto+IDB`) trail
PGO-compiled Chrome 159 / Brave 159. Crust All-Rust Native trails V8 TurboFan on
heavy pure-JS/worker compute, runs CPU `tiny-skia` for 2D Canvas, and drops 18%
of frames on 4K60 VP9 D3D11 staging readback (while playing 4K60 H.264 with 0%
drops).

## Rules for speed claims

Compare browsers one at a time, with fresh profiles, the same pages and the same
window size, over several rounds. Report start time, memory, idle CPU and frame
rate, including the results where Crust loses.


## Crust Shields in the Chromium version

The Chromium version has a Brave Shields-style ad and tracker blocker, built on
the shared `crates/blocker` crate (Brave's adblock-rust). Settings are saved in
`Shields.json` in the profile folder. Nothing is sent anywhere.

Chromium draws its own toolbar in CEF's Chrome style, so Crust registers a
built-in MV3 toolbar extension (`Crust Shields`, pinned directly to the right
of the address bar by default via `extensions.pinned_extensions`) backed by a
per-launch token-authenticated `127.0.0.1` loopback bridge (`crates/crust/src/shields_ext.rs`).
Because it is a real Chromium toolbar action, the official Crust toast icon
sits natively inside the toolbar with transparent theme blending, native hover
highlighting, zero floating windows, and a live orange blocked-request badge
(graded to toasted when blocking and burnt when Shields are down for a site).
Clicking it, or pressing `Alt+Shift+S`, opens the native Shields pop-down
bubble anchored directly beneath the toast icon (with `crust://shields/panel`
kept as an internal page route as well).

What the pop-down offers, per site:

- **Shields UP / DOWN**, saved per site. The tab reloads.
- The number of blocked requests, with a **Details** list of their addresses,
  kinds and reasons.
- **Trackers & ads blocking**: Aggressive, Standard or Disabled. Standard leaves
  a site's own requests alone, like Brave.
- **Upgrade connections to HTTPS**: HTTP requests are sent to HTTPS instead.
  If the upgraded main page fails to load, Crust loads the HTTP address again.
  Localhost is never upgraded.
- **Block scripts**: script requests are stopped, and Chromium's per-site
  JavaScript setting is turned off, which also stops inline scripts.
- **Block cookies**: Cross-site (default), Block all, or Allow all, through
  CEF's cookie access filter. With Block all, `document.cookie` is also emptied.
- **Block fingerprinting**: a script that runs before the page's own scripts adds
  deterministic per-host noise to Canvas 2D readback (`getImageData`,
  `toDataURL`, `toBlob`) and Web Audio readback (`AudioBuffer.getChannelData`,
  `AnalyserNode.getFloatFrequencyData`, `getByteFrequencyData`), rounds
  `performance.now()` to 2 ms steps, and reports standard `navigator` and
  `screen` values. Localhost skips default farbling unless explicitly enabled
  per site, and font enumeration is unchanged.
- **Block element**: highlights the element under the pointer, and a click asks
  for an editable selector. The rule is saved as `host##selector` and hides the
  element on later visits. **Clear blocked elements** removes a site's rules.

**Global Shields settings** are at `crust://settings#shields` (also reachable via
`crust://shields`): defaults, the bundled lists (`starter.txt`, `trackers.txt`,
`annoyances.txt`, plus `aggressive.txt` in Aggressive mode, and any `.txt` files
in the profile's `Filter Lists` folder), custom filters, per-site exceptions and
blocked elements.

Known limits:

- An upgraded subresource that fails over HTTPS is not retried over HTTP.
- Cosmetic rules are applied when the page starts loading, not before its first
  paint.
