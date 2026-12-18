# Crust Settings, Menu, and Profile Specification

This document specifies the Chrome-familiar browser chrome, 3-dot menu, toolbar controls, local profiles, and `crust://settings` architecture for Crust. Crust follows Chrome's layout and keyboard shortcuts so everyday controls sit where users expect them, while keeping every feature **local-first, privacy-first, and free of AI or cloud sign-in**.

## Design Principles

- **Familiar layout, local-first behavior:** Controls and sections mirror Chrome's organization and keyboard shortcuts, backed by local JSON storage (`settings.json`, `profiles.json`) in the user's profile folder.
- **Privacy by default:** No account sign-in, no sync servers, no telemetry, no AI assistants, and no cloud-only accessibility or translation services.
- **No empty shells:** Every control shipped in the UI either persists real state, performs a real action, or clearly states its scope.
- **Pure Rust in `native/`:** No C or C++ dependencies (including QR code generation, SVG avatars, and HTTPS release checks via `rustls-graviola`).

## Toolbar and Browser Chrome

1. **Tab Strip:** Horizontal tab strip by default, with optional **Vertical tabs** sidebar mode. Supports tab groups (create, assign, collapse) and custom window naming.
2. **Navigation & Address Bar:** Back, Forward, Reload/Stop, security indicator, address/search input (supporting custom search engine keyword shortcuts), and Bookmark star (`Ctrl+D`).
3. **Extensions Button (right of URL bar):** Shows pinned extension icons inline plus an Extensions puzzle button that opens a pop-out listing installed extensions, quick toggles, pin/unpin controls, and a link to `crust://extensions`.
4. **Profile Button (right of Extensions):** Shows the active local profile's generated SVG avatar and opens a local profile switcher pop-out (switch, create, customize, Incognito).
5. **3-Dot Menu Button:** Opens the Chrome-layout application menu.
6. **Favorites / Bookmarks Bar:** Toggleable bar directly below the toolbar (`Ctrl+Shift+B` or Appearance settings) displaying saved bookmarks.

## 3-Dot Menu & Keyboard Shortcuts

| Section / Item | Shortcut | Behavior |
|---|---|---|
| New tab | `Ctrl+T` | Opens `crust:new-tab` |
| New window | `Ctrl+N` | Launches a new Crust window |
| New Incognito window | `Ctrl+Shift+N` | Launches an ephemeral Crust window (`--incognito`) |
| Local Profile row | — | Displays current local profile (no sign-in) and opens profile customization |
| Passwords and autofill | — | Opens `crust:settings#autofill` (with CSV/JSON export) |
| History | `Ctrl+H` | Opens `crust:history` |
| Downloads | `Ctrl+J` | Opens `crust:downloads` |
| Bookmarks and lists | `Ctrl+Shift+B` (bar) | Opens `crust:bookmarks` / toggles favorites bar |
| Tab groups | — | Creates and manages local tab groups in the tab strip |
| Extensions | — | Opens `crust:extensions` |
| Delete browsing data | `Ctrl+Shift+Delete` | Opens Delete Browsing Data / clears local browsing data |
| Zoom (`-` / `%` / `+` / Fullscreen) | `Ctrl+-`, `Ctrl+=`, `Ctrl+0`, `F11` | Adjusts page zoom percentage and toggles fullscreen |
| Print | `Ctrl+P` | Saves/prints the current page |
| Find and edit | `Ctrl+F` | Toggles the inline Find bar |
| Save & Share -> Save page as | `Ctrl+S` | Saves the current page to the download folder |
| Save & Share -> Copy link | — | Copies the active tab URL to the clipboard |
| Save & Share -> Create QR code | — | Generates a scannable pure-Rust SVG QR code modal for the current URL |
| Save & Share -> Cast | — | Shows Cast status (pure-Rust mDNS/Cast planned for follow-up PR) |
| More tools -> Tab search | `Ctrl+Shift+A` | Opens live Tab Search overlay |
| More tools -> Name window | — | Sets a custom label for the current window |
| More tools -> Show tabs vertically | — | Toggles vertical tab sidebar |
| More tools -> Customize Crust | — | Opens `crust:settings#profiles` |
| More tools -> Reading mode | `Alt+Shift+R` | Opens distraction-free reading view |
| More tools -> Performance | — | Opens `crust:settings#performance` |
| More tools -> Task manager | `Shift+Esc` | Opens `crust:task-manager` |
| More tools -> Developer tools | `Ctrl+Shift+I` | Toggles the built-in inspector/DevTools panel |
| Settings | — | Opens `crust:settings` |
| Help -> About Crust | — | Opens `crust:settings#about` |
| Help -> Report an issue | — | Opens `https://github.com/estidley/crust/issues/new` |
| Exit | — | Closes the browser window |

## `crust://settings` Sections (Left Sidebar Order)

A **Search settings** input sits at the top of `crust://settings` and filters settings sections and cards live.

1. **You and Crust**
   - Local-only profiles (no Google or cloud sign-in).
   - **Customize profile:** Rename profile, choose from **14 curated 3-tone color themes** (Classic Crust, Slate, Ocean Cyan, Forest, Sage, Sunset, Rose Pink, Salmon, Berry, Lavender, Amber, Sand, Midnight, Mint) or a **custom hex color** (automatically generating a 3-tone palette), and choose from **12 freshly designed original SVG avatars**.
   - **Import bookmarks and settings:** Import bookmarks from local HTML or JSON files.
   - Switch between, create, or delete local profiles.
2. **Autofill and passwords**
   - Local password and autofill entry store.
   - Add, inspect, remove entries, and **export to CSV or JSON** locally.
3. **Privacy and security**
   - **Delete browsing data** (`Ctrl+Shift+Delete`).
   - **Third-party cookies** policy (Block all, Block in Incognito, Allow).
   - **Security** toggles: Do Not Track, HTTPS-First mode, built-in ad/tracker blocker.
   - **Site settings** summary (local permissions defaults).
4. **Performance**
   - **Memory Saver** toggle with an expandable **"Learn about Memory Saver"** explainer.
   - **Speed / Preloading** toggle.
   - **Multi-core worker concurrency:** Configure worker thread count up to the machine's available CPU cores.
5. **Appearance**
   - Theme color shortcut, **Show bookmarks/favorites bar** toggle, **Show tabs vertically** toggle, **Page zoom** default (50%–200%), and **Font size** selector.
6. **Search engine**
   - Default search engine selector supporting **Google**, **Microsoft Bing**, **DuckDuckGo** (default), **Brave**, and **Ecosia**.
   - **Site search & custom search engines:** Add, edit, and delete custom search engines with keyword shortcuts and `%s` URL templates.
   - **Address bar shortcut trigger:** Choose between **Space or Tab** and **Tab**.
7. **Default browser**
   - **"Make default"** button opening Windows Default Apps settings (`ms-settings:defaultapps`).
8. **On startup**
   - **Open the New Tab page**, **Continue where you left off**, or **Open a specific page or set of pages** (editable URL list).
   - **"Launch Crust when Windows starts"** toggle wired to `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
9. **Languages**
   - Explicit notice that Crust currently supports **English only**.
10. **Downloads**
    - Configurable download folder location.
    - **"Ask where to save each file before downloading"** toggle.
    - **"Show downloads when they're done"** toggle.
11. **Accessibility**
    - Local-only toggles: Always show focus outlines, High contrast mode, Reduced motion, Minimum font size.
    - Explicitly excludes cloud-based Live Translate and Cloud Captions.
12. **System**
    - **Continue running background apps when Crust is closed** toggle.
    - **Use graphics acceleration when available** toggle.
    - **Show system notifications about Crust features and tips** toggle.
    - **Open your computer's proxy settings** button (`ms-settings:network-proxy`).
13. **Reset settings**
    - **"Restore settings to their original defaults"** with confirmation.
14. **Extensions (`crust://extensions`)**
    - Installed extensions list with **toggle on/off without removing**, **pin/unpin to toolbar**, **Details** view (version, description, site access, allow in Incognito, allow file URLs), **Remove**, and **Keyboard shortcuts** management.
15. **About Crust**
    - Current version, copyright notice, live check against GitHub Releases (`https://api.github.com/repos/estidley/crust/releases/latest`) reporting up-to-date vs behind (handling offline or unpublished releases gracefully), privacy summary, and **Report an issue** link.

## Explicit Exclusions

- No AI features, Gemini, or "Skills"
- No Google sign-in, Chrome Sync, or Google cloud services
- No Help Center
- No "Send to your devices"
- No "Report an unsafe site"
- No cloud-only Live Translate or Cloud Captions

## Crust Shields (Brave-Style Ad & Tracker Blocker)

Implemented in the all-Rust `native/` browser on top of the shared `crates/blocker` (`adblock-rust`) engine:

- **Toolbar toast icon & live badge:** Official Crust brand toast SVGs (`assets/brand/crust.svg`, `assets/brand/crust-toasted.svg`, `assets/brand/crust-burnt.svg`, plus `assets/brand/crust/*.png` in the Chromium build) placed next to the address bar with a live per-tab blocked-request badge (toggleable via click or `Alt+Shift+S`).
- **Shields pop-down panel:**
  - Per-site **Shields UP / DOWN** toggle (persisted in `Shields.json`, reloads page).
  - Live blocked-request count with an expandable details list (URL, resource kind, reason).
  - **Trackers & ads blocking:** Aggressive / Standard / Disabled.
  - **Upgrade connections to HTTPS** toggle (attempts HTTPS first on web navigations with automatic HTTP fallback, upgrades HTTP subresources; skips localhost).
  - **Block scripts** toggle (stops external script fetching and page JS execution; logs blocked scripts).
  - **Block cookies:** Cross-site (default) / Block all / Allow all (enforced in both HTTP clients and `document.cookie` / `navigator.cookieEnabled`).
  - **Block fingerprinting** toggle (enforces Canvas 2D readback farbling on `getImageData`/`toDataURL`/`toBlob`, 2 ms `performance.now()` coarsening, and standardized `navigator`/`screen`; AudioContext and font enumeration farbling are not yet enforced and are labeled accordingly).
  - **Block element** interactive picker: hover-highlights DOM elements on the page (works even when page scripts are blocked), clicks to generate an editable `host##selector` cosmetic rule, persists it per site, and hides matching elements immediately; includes **Clear blocked elements** for the current site.
  - Direct link to **Global Shields settings** (`crust://settings#shields`).
- **Global Shields settings (`crust://settings#shields`):** Global privacy-first defaults (Shields on, Standard blocking, HTTPS upgrade on, cross-site cookies blocked, fingerprinting protection on, zero telemetry/phone-home), toggleable bundled filter lists (`starter.txt`, `trackers.txt`, `annoyances.txt` plus automatic `aggressive.txt` in Aggressive mode and optional profile `Filter Lists/*.txt`), custom filter rule editor, and per-site exception / blocked-element management.

## Follow-Up PR Roadmap

- **CEF Shields Panel:** Bring the same toast toolbar icon, Shields pop-down panel, element picker, and global Shields settings to the Chromium (`crates/crust`) build.

- **Pure-Rust Cast / mDNS:** Local network discovery (mDNS/DNS-SD) and media casting in Rust.
- **Automatic Updater:** Download, verify, and swap release binaries from GitHub Releases on a regular schedule.
- **"What's New" GitHub Site:** Dedicated release-notes page hosted on GitHub Pages and linked from Help -> What's new.
- **Full WebExtensions Runtime:** Sandboxed JS execution for third-party MV3 extensions in `native/`.
