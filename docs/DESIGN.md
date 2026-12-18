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

- The ready-made builds leave out the H.264 and AAC formats that many video
  sites use. Crust will need its own CEF build before release.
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
including H.264, which the Chromium version can't play. The graphics card decodes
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
- Copies of shadow trees (`clonable`, `serializable`) and `delegatesFocus`.
- Downloads, file uploads, extensions, printing, and questions that pages ask in
  a pop-up window.
- Remember cookies, `localStorage` and databases after it closes.
- Keep pages apart. They run in the same process as the window, so a page that
  crashes or hangs takes all of Crust with it. It also ignores a site's content
  security policy. **Don't sign in to anything important with it.**

**How it compares.** Measured on 17 December 2026, on one Windows 11 computer.
One browser at a time, fresh profiles, the same pages, and a window of 1280 by
900. Each number is the middle of 15 rounds for time and 3 for
memory, taken with `tools/compare/measure.py`.

| | Chromium version | All-Rust version |
|---|---|---|
| Page features that work, of 27 | 27 | 27 |
| Script speed test | 64 ms | 64 ms |
| WebGL, 3,000 cubes | **165 frames a second** | 120 |
| Window opens | 357 ms | **119 ms** |
| Memory, example.com | 124 MB | **110 MB** |
| Memory, Hacker News | 134 MB | **119 MB** |
| Memory, the Rust book | 141 MB | **134 MB** |
| Memory, a GitHub page | **228 MB** | 271 MB |
| Memory, a page with workers | **143 MB** | 167 MB |
| Size on disk | 423 MB | **85 MB** |

The window opens before the graphics are ready, in plain Crust colors, and fills
in later. `src/app.rs` does this. The first page, a local test page, is done after
962 ms here and 696 ms in Chromium. While the computer is busy the window takes
closer to 0.2 seconds. The first start after a break is slower, at 0.4 seconds for
this version and up to 1.3 seconds for Chromium. The first start after a new build
needs far more memory, about 270 MB on a blank page, because the graphics driver
compiles its shaders again.

The script test has five parts, and each version wins some. This one is faster at
long loops (22 ms against 31) and sorting (10 against 19). Chromium is faster at
building text (8 ms against 16) and changing the page (2 against 11). Single
rounds took between 55 and 78 ms here, and between 60 and 73 in Chromium. Scripts that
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
The table above comes from an earlier measurement.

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

CEF's Chrome style provides this window, so the work is trimming it, not
redrawing it.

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

## Rules for speed claims

Compare browsers one at a time, with fresh profiles, the same pages and the same
window size, over several rounds. Report start time, memory, idle CPU and frame
rate, including the results where Crust loses.


## Crust Shields in the Chromium version

The Chromium version has a Brave Shields-style ad and tracker blocker, built on
the shared `crates/blocker` crate (Brave's adblock-rust). Settings are saved in
`Shields.json` in the profile folder. Nothing is sent anywhere.

Chromium draws its own toolbar in CEF's Chrome style, and CEF can't add buttons
to it. So the toast button is a small window of Crust's own that floats over the
toolbar, near the right end of the address bar. It shows the number of requests
blocked on the current page, and looks dimmed when Shields are down for the
site. Clicking it, or pressing `Alt+Shift+S`, opens the Shields pop-down, a
frameless window showing `crust://shields/panel`.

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
  small noise to Canvas 2D readback (`getImageData`, `toDataURL`, `toBlob`), rounds
  `performance.now()` to 2 ms steps, and reports standard `navigator` and
  `screen` values. Audio and font fingerprinting are not changed yet.
- **Block element**: highlights the element under the pointer, and a click asks
  for an editable selector. The rule is saved as `host##selector` and hides the
  element on later visits. **Clear blocked elements** removes a site's rules.

**Global Shields settings** are at `crust://settings#shields`: defaults, the
bundled lists (`starter.txt`, `trackers.txt`, `annoyances.txt`, plus
`aggressive.txt` in Aggressive mode, and any `.txt` files in the profile's
`Filter Lists` folder), custom filters, per-site exceptions and blocked elements.

Known limits:

- The toast button's place is measured from the window edges, so it can overlap
  other toolbar buttons if the toolbar layout changes, for example with many
  pinned extensions.
- An upgraded subresource that fails over HTTPS is not retried over HTTP.
- Cosmetic rules are applied when the page starts loading, not before its first
  paint.
