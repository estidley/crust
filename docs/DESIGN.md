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
| Servo or another Rust engine | All Rust, but no Chrome extensions, and many sites still break. |

Known costs of CEF:

- The ready-made builds leave out the H.264 and AAC formats that many video
  sites use. Crust will need its own CEF build before release.
- Security fixes arrive after CEF picks up each Chromium release, so Crust has
  to follow CEF updates closely.

If CEF's Chrome-style window turns out to be too limited, the fallback is a
Chromium fork. The Rust parts carry over either way.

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
