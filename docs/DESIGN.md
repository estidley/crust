# Design

## What Crust is

A browser for Windows that is lighter than the alternatives, with every part in
Rust. The aim is a complete everyday browser. It isn't one yet.
It looks and behaves like Chrome, so there is nothing to relearn.

Left out on purpose: AI features, usage reporting, news feeds, shopping
assistants and other extras.

## The engine

The [Blitz](https://github.com/DioxusLabs/blitz) engine lays out and draws pages,
[Boa](https://github.com/boa-dev/boa) runs their scripts, and reqwest, rustls and
Graviola load them. The ad blocker is Brave's adblock-rust.

Until 21 December 2026 this repository also held a version of Crust on Chromium,
through the Chromium Embedded Framework. It was removed so that all work goes
into the all-Rust browser. Commit `256cf22` is the last one that has it.

What that choice costs: extensions, protected video and many sites are built for
Chromium, so each has to be built here or stays missing.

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

**WebGL.** Scripts reach the graphics driver through OpenGL ES, in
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
including H.264. The graphics card decodes
and shrinks each frame to the size it's shown at. A 4K video in H.264 with 60 frames
a second plays without dropping any, and one in VP9 drops 18%. Sites that send video in pieces from a script,
such as YouTube, work too. Protected video doesn't yet.

**Animations** run as often as the display shows something new, such as 165 times
a second.

Shadow DOM keeps two trees. `blitz/dom/src/shadow.rs` holds the one that scripts
see apart from the one that is displayed, where slots and shadow roots have their
place, and `src/web/shadow.js` has the classes that pages use.

`src/memory.rs` keeps small pieces of memory at hand instead of asking Windows
each time.

### Scrolling

A page sends the window a picture that reaches one screen further up and down than what shows, with
the parts that stay in place (`position: fixed`) apart. The wheel, the scrollbar and the keys move
that picture at once in `native/src/pane.rs`; `native/src/scroll.rs` holds the arithmetic. The page
hears of each step with a number, does it too when its scripts let it, and says with its next
picture which steps it has done. A step that the page refuses is taken back.

Scripts run in slices: `Slice` in `native/blitz/script/src/runtime.rs` ends a round of timers after
a few times what the last picture cost, or at once when somebody presses something. One long script
still can't be interrupted, but the window scrolls meanwhile.

Layout puts sticky boxes where they would be without `position: sticky`.
`native/blitz/dom/src/sticky.rs` moves them after each layout and each scroll. Those that are stuck
to the window are painted apart, like `position: fixed`, so they don't move with the picture.

What `html` or `body` say about `overflow` counts for the page as a whole, not for their own boxes:
`Node::gives_overflow_to_page` decides, and layout, painting, hit tests and scrolling all ask it.

## What it can't do yet

- Protected video. Pages can ask PlayReady for keys, but the video isn't decrypted yet.
- Pause downloads.
- File uploads, extensions and printing. Some of these have a button or a page already, with nothing
  behind it. [The overhaul plan](HANDOFF.md#the-overhaul-plan) lists them.
- Remember databases (`IndexedDB`) after it closes.
- Keep pages apart. Each page has a thread of its own, so a busy page doesn't stop the window, and most
  crashes only close their tab. But all of them share the window's process without a sandbox, so a bad
  crash takes all of Crust with it. It also ignores a site's content
  security policy. **Don't sign in to anything important with it.**

**How it compares.** [The tables below](#comparison-with-chrome-and-brave) have
Crust next to Chrome and Brave. In short, it opens faster and uses less memory, and
heavy scripts are its weak side.

The window opens before the graphics are ready, in plain Crust colors, and fills
in later. `src/app.rs` does this. While the computer is busy the window takes
closer to 0.2 seconds. The first start after a break is slower, at 0.4 seconds.
The first start after a new build needs far more memory, about 270 MB on a blank
page, because the graphics driver compiles its shaders again.

## How it got lighter

"Chromium" in this part is the version of Crust that has since been removed.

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

## Look and feel

Someone coming from Chrome should find every control without searching.

- Two rows at the top: tabs, then the toolbar. Nothing else by default.
- Tab row, left to right: tab search, tabs, new tab button, window buttons.
- Toolbar, left to right: back, forward, reload, the address bar taking all the
  spare width, then extensions and the menu.
- Same shortcuts, same right-click menus, same settings layout.
- Follows the Windows light or dark setting.
- Crust has its own name, icon and colors, and doesn't use Google's branding.

Crust has this toolbar, favorites bar, Crust Shields toast button and Brave-style pop-down panel (with per-site toggles, expandable blocked list, interactive element picker, and global `crust://settings#shields` powered locally by `crates/blocker` / `adblock-rust`), extensions pop-out, local profiles (with 14 curated 3-tone color themes, custom hex themes, and 12 original generated SVG avatars), 3-dot menu, keyboard shortcuts, and `crust://settings` / `crust://extensions` pages. See [the settings and menu spec](SETTINGS_SPEC.md) for the full layout, privacy-first exclusions, fingerprinting enforcement boundaries, and follow-up roadmap.

## Privacy

Crust has no usage reporting and no background services. The ad blocker works on
your computer, and its settings stay in the profile folder. Crust asks GitHub for
the latest release only when you check for updates in its settings.

## Plan

[The checklist](HANDOFF.md#the-checklist) has everything a complete browser needs,
most important first. Sync comes last, if at all.

## Comparison with Chrome and Brave

Measured on 18 December 2026 with `tools/compare/stress_suite.py`: 10 timed rounds
per workload, 3 rounds per real site, warm-up excluded, fresh profiles, a visible
window of 1280 by 900, and a local server that also paces the 4K60 streams (H.264
at 39.45 Mbps, VP9 at 43.66 Mbps). All averages and deviations are in
[docs/chrome_brave_crust_comparison.json](chrome_brave_crust_comparison.json).

| Workload (10-Round Mean) | Chrome HW ON | Chrome HW OFF | Brave HW ON | Brave HW OFF | Crust |
|---|---:|---:|---:|---:|---:|
| 01 Cold Window Open | 267.6 ms | 267.0 ms | 320.0 ms | 329.4 ms | **97.4 ms** |
| 02 First Local Page Ready | 397.8 ms | **396.1 ms** | 422.8 ms | 480.4 ms | 804.7 ms |
| 03 Heavy Page (6k cards + 600 imgs) | 680.0 ms | 605.9 ms | 620.9 ms | 771.5 ms | **579.2 ms** |
| 04 Heavy DOM Thrash (25k nodes) | 1,618.9 ms | **1,465.5 ms** | 1,552.4 ms | 1,530.3 ms | 5,270.5 ms |
| 05 CSS Paint (2,500 tiles) | 19.9 fps | 5.7 fps | **20.4 fps** | 5.7 fps | 18.3 fps (3.5% CPU) |
| 06 JS Compute (Sieve+Sort+Ray+JSON) | 105.3 ms | 107.9 ms | **105.0 ms** | 131.7 ms | 3,027.1 ms |
| 07 WebAssembly (150M i32 + 50M f64) | 743.5 ms | 732.2 ms | 751.5 ms | 751.3 ms | **308.2 ms** |
| 08 Parallel Web Workers (8×12M, 32 MB) | 92.2 ms | 97.9 ms | **89.2 ms** | 98.6 ms | 11,630.9 ms |
| 09 2D Canvas (40k shapes/frame) | 63.0 fps | 20.6 fps | **64.8 fps** | 21.7 fps | 4.6 fps |
| 10 3D WebGL (2.15M tris + 16-oct FBM) | 138.9 fps | 4.05 fps | 140.1 fps | 4.10 fps | **164.2 fps** |
| 11 Paced 4K60 H.264 (39.5 Mbps) | 60.7 fps (**1.05% CPU**) | 60.7 fps (10.0% CPU) | 59.9 fps (1.72% CPU) | 60.7 fps (10.7% CPU) | 59.5 fps (0% drop, 1.68% CPU) |
| 12 Paced 4K60 VP9 (43.7 Mbps) | 59.0 fps (**0.96% CPU**) | 60.7 fps (13.5% CPU) | 59.8 fps (1.70% CPU) | 60.6 fps (14.2% CPU) | 49.0 fps (1.62% CPU) |
| 13 Web Crypto (32 MB) + IDB (1k) | **156.6 ms** | 157.7 ms | 159.4 ms | 163.4 ms | 876.4 ms |
| 14 Web Standards Parity (133 checks) | **99.2%** | 92.5% | 94.7% | 92.5% | 91.7% |
| 15 Privacy Blocking / Real-Site RAM | 0/5 · 188.6 MB | 0/5 · 167.8 MB | 0/5 · 178.2 MB | 0/5 · 160.7 MB | **5/5 · 143.4 MB** |

Where Crust loses: heavy scripts and workers, which mostly run in Boa's
interpreter; 2D canvas, which is drawn on the processor; and VP9 at 4K60, where it
drops 18% of the frames. It drops none of the H.264 stream.

## Rules for speed claims

Compare browsers one at a time, with fresh profiles, the same pages and the same
window size, over several rounds. Report start time, memory, idle CPU and frame
rate, including the results where Crust loses.
