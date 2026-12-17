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

**What it can't do yet.**

- Shadow DOM, canvas, WebGL, WebAssembly, workers, video, sound and IndexedDB.
- Downloads, file uploads, extensions, printing, and questions that pages ask in
  a pop-up window.
- Remember cookies and `localStorage` after it closes.
- Keep pages apart. They run in the same process as the window, so a page that
  crashes or hangs takes all of Crust with it. It also ignores a site's content
  security policy. **Don't sign in to anything important with it.**

**How it compares.** Measured on 17 December 2026, on one Windows 11 computer.
One browser at a time, fresh profiles, the same pages, and a window of 1280 by
900. The script test is the average of three rounds, the rest is one.

| | Chromium version | All-Rust version |
|---|---|---|
| Page features that work, of 27 | **27** | 20 |
| Script speed test | **60 ms** | 1,700 ms |
| Window opens | about 400 ms | **about 110 ms** |
| Memory, example.com | 122 MB | **109 MB** |
| Memory, Hacker News | 126 MB | **111 MB** |
| Memory, the Rust book | 138 MB | **127 MB** |
| Memory, a GitHub page | **223 MB** | 263 MB |
| Size on disk | 423 MB | **61 MB** |

The window opens before the graphics are ready, in plain Crust colors, and fills
in about half a second later. `src/app.rs` does this. The 110 ms is the middle of
seven starts. Two were much slower, at 0.4 and 1.4 seconds. The 400 ms for
Chromium came from an earlier, coarser test.

Scripts aren't what makes the GitHub page heavy: without them it needs just as
much. Styles and pictures take about 45 MB each, and most of the rest is in the
engine's layout and drawing.

Chromium turns scripts into machine code and Boa doesn't, which explains most of
the speed difference. Only a faster script engine can close it.

**The way forward.** The Chromium version stays the everyday browser. This one
could replace it when it has a script engine that makes machine code, keeps
pages in their own processes, and passes the same tests.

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
