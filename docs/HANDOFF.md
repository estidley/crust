# Handoff guide

Start here to pick up work on Crust. It says where things stand, how to work on
them, and what comes next. [The design notes](DESIGN.md) explain why things are
the way they are.

*Last updated 28 December 2026, for v0.1.12.*

## Where things stand

Crust is one browser, and every part of it is Rust: `native/`, built on Blitz and
Boa with changes. The owner decided on 21 December 2026 to drop the version on
Chromium and work only on this one. Commit `256cf22` is the last with the Chromium
version, its installer and its updater. Don't bring Chromium or CEF back.

**The goal** is a complete browser that is as fast and as correct as Chrome, opens
its window in about 0.1 seconds, and uses less memory.

| Goal | State |
|---|---|
| Window opens in about 0.1 seconds | Reached on a quiet PC: 82 ms, Chrome 261 (v0.1.10, 24 December). With other programs busy: 119, Chrome 309 (v0.1.12, 28 December) |
| First page as soon as in Chrome | Depends on the test: 716 ms, Chrome 993 in `measure.py` (v0.1.10, 24 December), but 805, Chrome 398 in `stress_suite.py` (18 December, not repeated since) |
| Script speed | Ahead on the small speed test: 51.5 ms, Chrome 59 (v0.1.12, 28 December, 6 rounds in turns). Far behind on heavy scripts: 3,027 ms, Chrome 105 (18 December, not repeated since) |
| Web standards | 245 of 259 answers are the same as Chrome's, 94.6% (v0.1.12, 28 December) |
| Memory | Less than Chrome on 4 of 5 pages and the same on a GitHub page, 296 MB against 295 (v0.1.10, 24 December) |

[The design notes](DESIGN.md) have all measurements and the list of
[what doesn't work yet](DESIGN.md#what-it-cant-do-yet). Read the part about pages
sharing one process before signing in to anything with Crust.

### In short, on 28 December 2026

- **Published:** v0.1.12 is the newest release, and `main` is the same code. GitHub's automatic
  checks pass on it.
- **Works:** ordinary sites, tabs, bookmarks, history, downloads, find, zoom, fullscreen, the ad
  blocker, cookies that stay after closing, the installer, and YouTube videos in the quality Chrome gets.
- **The biggest gaps:** no sandbox and no process for each site, so don't sign in to anything
  important; YouTube stops videos early in many visits, and its player sometimes stays white; protected video doesn't play yet; no
  extensions, printing, file uploads or rich text fields.
- **Being worked on:** YouTube's start ([below](#4-start-youtube-faster)) and the boxes of inline
  elements ([below](#5-give-inline-elements-their-boxes)).
- **Not pushed, and not finished:** three tries at compiling more kinds of scripts, on the owner's
  computer only. Branch `push-loop-speed` runs `a.push(value)` in loops directly. Its tests passed.
  In 12 pairs of speed tests, text got faster in 10 and sorting slower in 8. `jit-cranelift-props`
  and `jit-objects-latest` run functions that use objects without an interpreter frame, and have no
  results written down. Ask the owner before starting
  [the same thing](#2-make-more-kinds-of-scripts-fast) again.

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

What's left is in [the overhaul plan](#the-overhaul-plan).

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
- [x] Settings (`crust://settings`), `crust://extensions`, 3-dot menu, local profiles, themes, avatars, search engines, QR modal, keyboard shortcuts, and `docs/SETTINGS_SPEC.md`. Some of its settings and menu items have nothing behind them yet: see [phase 1](#phase-1-say-only-whats-true-and-get-youtube-to-show-its-pages) (verified with unit tests across `settings`, `qr`, `address`, and `internal` plus `compare.py` parity checks). *Grok & Antigravity, PR #3*
- [x] A Shields-style panel and settings for the ad blocker (toast SVG toolbar button + badge, Shields pop-down, per-site UP/DOWN, host-level HTTPS upgrade with HTTP fallback, script/cookie/fingerprinting controls with localhost default exemption, Rust-side DOM element picker, global Shields settings in `crust://settings#shields`, verified with unit tests and `compare.py` parity checks). *Grok & Antigravity, PR #4*

### The overhaul plan

Written on 22 December 2026, after going through the code and comparing Crust with
Chrome member by member. It replaces the list "Still needed for a complete browser".
Work goes from the top down, because later phases build on earlier ones. A phase is
finished when its "Done when" line is true, not when its boxes look full.

**What the check found**

- Pages in Crust find 38,221 of the 107,625 names that Chrome's objects have
  (35.5%). The number sounds worse than it is: a member that every element lacks counts
  once for every kind of element. SVG, events, sound and video calls are the
  largest groups after the elements.
- Several menu items and settings only look finished. They are listed in phase 1,
  because a browser that says it did something it didn't do is worse than one that
  can't do it.
- Pages, their scripts and the window share one process. Each page has its own thread, so a busy
  one doesn't freeze the window. But a bad crash takes every tab, and pages aren't kept away from
  each other or from the computer by a sandbox.

#### Phase 1: Say only what's true, and get YouTube to show its pages

Done when: no control in Crust pretends, and YouTube's home, search and video pages
show their content.

- [x] YouTube's search results show, and the window answers all the time. The page takes
      about 20 seconds until everything is there. *Claude*
- [x] YouTube's video pages show everything around the video, and videos start. *Claude*
- [ ] YouTube's videos play to the end. They stop after about 35 to 50 seconds with "Something
      went wrong". Crust reports no error: YouTube stops sending. Its answers say why in the
      part with the number 58, the protection status. It is 2 (the check of the browser is
      pending) from the start and becomes 3 (required, 10 more tries) after about 35 seconds.
      This is YouTube's check for automated browsers. **Don't work around it**, neither by
      imitating another browser nor by making up its tokens. It's up to the owner whether to
      ask YouTube. Closing gaps in the standards for all sites is fine.
      Seen again on 28 December after 42 seconds, with the code of 24 December. It isn't every visit:
      one run for the protected video work below played to the end.
      Test videos for at least two minutes from now on. *Claude*
- [x] Saved passwords are encrypted with the Windows account (DPAPI). *Claude*
- [x] Menu items that do nothing yet are gray and say so: Print, Save page as,
      Reading mode, Find, Cast, Developer tools. *Claude*
- [x] Settings that nothing reads are gray and say so: third-party cookies, Do Not
      Track, HTTPS-First and the blocker switch under Privacy (Shields has the working
      ones), preloading, worker threads, font size, "ask where to save",
      all of Accessibility, background apps, graphics acceleration and
      notifications. *Claude*
- [x] The extensions page says that extensions don't run yet. It keeps a list, and
      nothing loads them. *Claude*
- [x] The bookmarks bar has icons and looks like Chrome's, and a click in the address
      bar selects all of it. Folders, dragging and tooltips are missing. *Claude*
- [x] "Delete browsing data" also clears cookies and what sites saved. *Claude*
- [ ] The task manager shows real memory and processor use for each tab.

#### Phase 2: Safe enough to sign in

Done when: a page that crashes or hangs loses only its own tab, and you are still
signed in after a restart.

- [ ] **A process for each site.** This is the largest change, and everything after it
      gets easier. Try first, before building it out: a page process that draws into a
      child window of its own, so that nothing has to be copied between processes. Only
      visible tabs should keep a graphics device, because each one costs about 60 MB.
      Measure memory with 1, 5 and 20 tabs against Chrome before deciding.
- [x] The window never waits for a page. Each page has a thread of its own
      (`native/src/pane.rs`) and sends the window pictures of itself. The longest pause
      while GitHub loads went from 5.8 seconds to 33 ms. A busy page still
      reacts late itself. *Claude*
- [x] A page that crashes only loses its own tab. *Claude*
- [ ] Page processes run in a sandbox (AppContainer) without access to files. Pages have
      no way to files or programs today, but nothing stops a bug that gives them one. *Claude*
- [x] Cookies and `localStorage` stay after closing (`native/src/cookies.rs`,
      `storage.rs`), encrypted with the Windows account. Incognito windows keep nothing. *Claude*
- [ ] IndexedDB stays after closing, too.
- [ ] Content security policy, `X-Frame-Options`, and `sandbox` on frames.
- [ ] Requests to another site that ask for cookies (`credentials: "include"`) follow
      the same rules as in Chrome. `behave.html` shows today's difference.
- [ ] A clear page for certificate errors, sites that can't be reached and crashes.
- [ ] Try real sign-ins: GitHub, Google, Discord, Reddit. Google turns away browsers it
      doesn't know, so find out early whether Crust is one of them.

#### Phase 3: What people do every day

Done when: a week of normal browsing never needs another browser, video aside.

- [x] Downloads: save files, show progress, cancel, ask where, and mark files so that Windows
      checks programs (Claude, `native/src/downloads.rs`).
- [ ] Downloads: pause, resume, and go on after a restart.
- [ ] Choosing files to upload, and dropping files on a page.
- [x] Right-click menus for pages, links, pictures, text and fields (Claude, `menu_parts` in
      `native/src/window.rs`).
- [ ] Right-click menus for tabs, and "Copy image".
- [x] Find on the page, with a count and marks (Claude, `native/blitz/dom/src/find.rs`).
- [ ] Writing in rich text fields (`contenteditable`), and selections that scripts can
      read and change (`Selection`, `Range`). Mail, chat and document sites need them.
- [x] Fullscreen for pages and videos (Claude, `set_fullscreen` in `native/src/window.rs`).
- [x] YouTube's video fills the screen in fullscreen (Claude). Its page waited for the `load` event
      of a style sheet that was there already.
- [x] GitHub's file list gets its commit messages (Claude). `this` was wrong in arrow functions
      inside arrow functions; the fix is in `native/boa/ast/src/scope.rs`.
- [x] Zoom without loading the page again (Claude).
- [ ] Remember the zoom for each site.
- [x] A cache on disk for pages, scripts, styles, pictures and fonts (`native/src/cache.rs`), with the
      rules of RFC 9111, `Vary`, and the cache modes of `fetch`. It holds 320 MB and keeps sites apart.
      Ctrl+Shift+R loads everything anew. Missing: `stale-while-revalidate`. *Claude*
- [x] Large scripts of a site that was visited before are read ahead, before its page asks for them
      (`native/src/ahead.rs`). *Claude*
- [ ] Printing, saving a page for real, viewing its source, and PDF files.
- [ ] Dark mode: pages always hear "light" now (`native/src/web/browser.js`,
      `native/src/window.rs`).
- [ ] Dragging tabs to reorder them and into windows of their own. Real tab groups with
      names and colors. Today a group is only a dot.
- [ ] Passwords and autofill that fill in forms and offer to save.

#### Phase 4: Video and sound

Done when: YouTube and Twitch play in 1080p at 60 frames a second with sound in step.

- [x] Video that scripts put together (`MediaSource`), decoded by Windows on the
      graphics card. YouTube needs it for every video. *Claude*
- [x] YouTube picks the quality that it picks in Chrome, up to 2160p at 60 frames a second without a
      dropped one. Downloads reach scripts in pieces (`ReadableStream`, `src/bridge.rs`). *Claude*
- [ ] `XMLHttpRequest` still gives everything at the end, `fetch` can't send streams, and there is
      no `WritableStream` or `TransformStream`.
- [ ] Now and then (once in 25 starts) the picture of a video stood still while its clock went on.
      `push_if_stuck` in `src/media/mod.rs` gets it going again; the reason isn't known.
- [x] YouTube at rest takes 0.06 to 0.07 cores instead of 1.1 (test build, 24 Dec). Its loading ring
      never went away because the video never said that it was ready, and animations that nobody
      can see no longer make the page paint. *Claude*
- [ ] Wikipedia at rest took about 0.9 cores for a pulsing dot (24 Dec, before the change above, not
      measured since). The window's thread draws the whole picture for each step of an animation. Only
      what moves should be drawn again.
- [x] YouTube's memory stays level at rest, and its icons always show. What a parent hides has no
      boxes (`has_boxes` in `blitz/dom/src/node/node.rs`), so observers don't see it. *Claude*
- [ ] Once in 25 starts of 0.1.9 YouTube's player stayed empty (white) while the rest of the page was
      there, after 60 seconds. It didn't happen in 9 starts of 0.1.8, which is too few to tell.
      On 28 December it happened in 1 of 4 starts, with the code of 24 December. The player said that it
      was playing and dropped no frames, but its place on the page stayed white. Look at this first.
- [ ] Correctness against Chrome (`compare.py`, the 12 pages of `STD_PAGES`): 245 of 259 answers are the
      same (94.6%, 91.7% before 0.1.3). What is left: 8 canvas answers
      differ by at most 1, `toneMapping` is missing from a canvas's attributes, and a quarter pixel (64,
      Chrome 127) and an empty canvas without transparency (black, Chrome clear) differ. Not looked at
      yet: "alpha and modes" (canvas), "functions on the interfaces" (webgl), and the width of the page
      in "boxes" (shadow). In "behave", Crust passes all 46 and Chrome 44. *Claude*
- [x] Properties from further up than the direct prototype are remembered (`Distant` in
      `boa/engine/src/vm/inline_cache`), and page elements share shapes (`JsObject::one_of_many`). Each
      use checks that no prototype on the way changed. `remembered_properties_follow_every_change` in
      `src/page.rs` compares it with code that remembers nothing. *Claude*
- [ ] **Next for speed:** the wrappers in `src/web` around `createElement` and `appendChild`. *Claude*
- [x] `document.createElement` is the engine's own again: it notes a `<base>` and starts custom elements
      itself, instead of through a wrapper in `src/web/nodes.js`. In 12 pairs of runs in turns against
      `230e6fd` (quick builds), dom took 9.5 ms (12 before), faster in 10 of 12 pairs, and the script test
      71.5 (74.5), faster in 7, the same in 1. The 12 `compare.py` pages give the same answers as before.
      Next for dom: the wrappers around `appendChild` and the other ways of adding nodes. *Grok*
- [x] Adding text with `+=` lengthens the string itself when the result replaces it and nothing else
      holds it, and short Latin-1 strings use the allocation of one just dropped again. In 12 pairs of runs in
      turns against `230e6fd` (quick builds), text took 14.5 ms (17 before), faster in 10 pairs and the same in 2,
      and the script test 67.5 (71), faster in 7. Two more sets of 12 while the PC was busy: text 16 (17) and
      15.5 (18); over all 36 pairs text was faster in 28, the same in 2. Loop, sort and dom stayed within noise.
      The 12 `compare.py` pages give the same answers as before. *Grok*
- [x] Scripts put nodes into the page with the engine's own `appendChild`, `insertBefore`, `replaceChild`,
      `append`, `prepend`, `replaceChildren`, `before`, `after` and `replaceWith`. The JavaScript wrappers
      around them are gone. The engine calls the page's script runner (`__blitz_shadow.runsScripts`) only
      when a node put in is a script or holds one, so scripts that scripts add still run, and only once.
      `scripts_put_into_the_page_run_without_wrappers` and `scripts_put_in_run_once_and_only_once_in_the_page`
      in `src/page.rs` check this. In 48 pairs of `compare.py speed --only rust` in turns against `230e6fd`,
      the dom part took 8 ms (11 before), faster in 47, a tie in 1, slower in 0. The script test took
      63.5 ms (68). The first 12 pairs were noisy on sort and the total, and three more sets of 12 did not
      show that again. The 12 pages of `STD_PAGES` give the same 260 answers as `230e6fd`.
- [x] Sorting a plain array without a comparator makes the text of each element once, instead of
      again for every comparison, and a comparator that only subtracts one numeric property of its
      arguments, like `(a, b) => a.x - b.x`, reads that property once for each element. Both keep the
      order of equal elements and fall back to the usual steps when reading could run script. In 12
      pairs of probe runs in turns against `230e6fd`, the default sort of 50,000 numbers took 13 ms (77
      before) and of 50,000 strings 37 (65.5), and sorting 50,000 objects by a field 28 (293.5), each
      faster in all 12. The sort part of the speed test, which builds the array and sorts numbers with
      `(p, q) => p - q` and was already done in place, stayed the same: 16 ms (16.5) in 12 pairs of
      `compare.py speed` runs in turns, faster in 3, the same in 5. The 12 `compare.py` pages give the
      same 260 answers as before. *Grok*
- [x] Regular expressions no longer scan a whole Latin-1 text to see whether it is ASCII before
      every match. A global search asks that once for each match, so searching a long text with
      `exec` in a loop took time in proportion to the length times the number of matches. The answer
      is now kept for the text asked about last, which is kept alive so its address can't be reused.
      The regular expression engine is kept in `native/regress`, changed so that text stored as
      bytes can skip ahead to where a match may start even though UTF-16 support is compiled in,
      and so that literal ASCII characters at the start of a pattern are used for that.
      `latin1_searches_keep_their_rules_when_texts_change` in `src/page.rs` checks Latin-1 text with
      and without characters outside ASCII, slices, the `i`, `y`, `u` and `s` flags, and going back
      and forth between texts. In 12 pairs of runs in turns of the heavy script test (sieve, sort,
      ray and sphere, JSON, and regular expressions) against `230e6fd`, the regular expression part
      took 281 ms (10,723.5 before) and the whole test 2,691.5 ms (13,311.5), each faster in all 12,
      with the same checksums. In 12 pairs of `compare.py speed` runs in turns, the script test took
      63.5 ms (65), faster in 7, the same in 1, and slower in 4; an earlier set of 12 pairs took
      65.5 ms (63.5), faster in 2, the same in 1, and slower in 9, so the small speed test is about
      the same. The `compare.py` pages give the same answers as before. *Grok*
- [x] Speed of 0.1.10 on 24 Dec, 32 pairs of runs in turns with 0.1.9 on a PC in use: the script test
      takes 53 ms (0.1.9: 61), text 11 (14), dom 10 (13). It was faster in 27 of 32 pairs. The window
      takes as long as before. Next to Chrome, 15 rounds: window 82 ms (Chrome 261), first
      page 716 (993), script test 52 (54), of which loop 20 (29), sort 9 (16), text 11 (6), dom 9 (1).
      Memory, one round: example.com 112 MB (195), Hacker News 117 (206), the Rust book 139 (216), a
      GitHub page 296 (295), a page with workers 131 (210). *Claude*
- [ ] Compare versions with `compare.py speed --only rust` in turns. Single runs of `measure.py` differ
      by 10 ms with what else the PC does. *Claude*
- [ ] Speed of 0.1.9 on 24 Dec, Chrome in brackets (`tools/compare/measure.py`, 15 rounds): window 82 ms
      (267), first page done 732 (1243), script test 59 (55), of that text 14 (6) and dom 12 (1).
      Memory, one round: example.com 112 MB (199), Hacker News 118 (200), the Rust book 139 (212), a
      GitHub page 297 (294), a page with workers 131 (210). To do: the text and dom parts of the
      script test, the charts in the README, and correctness against Chrome.
- [ ] Quality that changes while playing, seeking, captions, and the keyboard's media keys.
- [ ] Sound from scripts (Web Audio), for games and music sites.
- [ ] Picture-in-picture.
- [ ] Protected video through PlayReady, which comes with Windows and needs no license
      from Google. Sites that only offer Widevine won't play, and Crust says so. *Claude*
      This is on `main` and in v0.1.12. Pages get
      navigator.requestMediaKeySystemAccess, MediaKeySystemAccess, MediaKeys,
      MediaKeySession and MediaKeyStatusMap, and a video or sound gets
      setMediaKeys, mediaKeys and onencrypted. Windows Media Foundation answers
      for PlayReady (com.microsoft.playready and its recommendation and hardware
      names) for cenc and keyids, including MP4 H.264, VP9 and AAC. Widevine and
      ClearKey are refused. createMediaKeys makes a PlayReady module.
      A configuration that also names an init data type PlayReady doesn't use,
      such as webm, keeps the types it does use.
      Unprotected playback is unchanged: 1080p60 MP4, 720p60 VP9 and 2160p60 MP4 played with
      no dropped frames in the local probe, and the public YouTube watch page
      played through to the end. License sessions are on `main` and in v0.1.12 too.
      PlayReady needs a host for its protected process outside packaged apps, so the
      module now gets an IMFPMPHostApp that lets PlayReady start the objects it keeps
      there. createSession makes a PlayReady session. generateRequest asks it for a
      license request, and the session fires a message event with it.
      update gives PlayReady the license server's answer, and keystatuseschange follows.
      sessionId and keyStatuses come from PlayReady. When pieces added to a SourceBuffer
      hold a pssh box that wasn't seen before, the video gets an encrypted event with it.
      In a local probe with Microsoft's PlayReady test content, generateRequest gave a
      license request, Microsoft's test license server answered it, and after update the
      key status was usable. The encrypted event carried the pssh box that was added.
      Still missing: the keys aren't given to the media engine yet, so protected samples
      aren't decrypted and protected video doesn't play. Next: give the media engine the
      content decryption module, then try protected playback.

#### Phase 5: Speed

Done when: heavy scripts take at most three times as long as in Chrome (29 times
today), and the first page shows as soon as in Chrome (twice as late today).

- [ ] Compile whole functions that use objects. Method calls and new objects take 100 to
      200 times as long as in Chrome. See [below](#2-make-more-kinds-of-scripts-fast).
- [x] Read scripts away from the thread that draws (Claude, `Code::read` in `native/src/net.rs`).
      The reader itself takes about 40% less time than it did.
- [x] Scripts inside pages are read on helper threads, too, from 10 KB on. *Claude*
- [x] The machine code for loops is written on another thread, while the loop goes on in the
      interpreter (`native/boa/engine/src/vm/jit/helper.rs`). Functions still wait for theirs. *Claude*
- [ ] Keep compiled scripts on disk for the next visit, and read modules on other threads too.
- [ ] Work out styles only for what changed, not for the whole page.
- [x] Run a page's scripts in the right order, and show it before all of them have run (Claude,
      `run_next_script` in `native/blitz/script/src/document.rs`).
- [ ] Sort numeric typed arrays directly in Rust. *Codex, `codex/typed-array-sort`*
      Default sort and toSorted work on the exact bytes of ordinary integer, BigInt,
      Float32 and Float64 views. Comparators and shared buffers use the general code.
      The focused typed array and regular array sorting tests passed in a debug build.
      On stress suite page 06, the combined preview before and after this change ran in
      opposite orders in two pairs with fresh profiles. The 600,000 integer fill and sort
      took 418 and 442 ms before, 202 and 206 ms after. The full page took 1,666 and
      1,818 ms before, 1,496 and 1,502 ms after. All checksums matched. Window opening
      was 86 and 90 ms before, 316 and 88 ms after. Private memory after the test was
      246 and 246 MiB before, 288 and 245 MiB after. No general startup or memory claim.
- [ ] Speed up typed array reads and writes. *Codex, `codex/typed-array-access`*
      Borrow the values used by a compiled store, check the current view bounds and
      use direct integer loads and stores on private buffers. Shared access stays atomic.
      Narrow integers wrap even outside i64 range, including in DataView. The browser test
      `typed_array_loops_keep_numeric_conversions_and_bounds` covers these conversions,
      changes to buffer size, detachment and clamping.
      Two pairs on stress page 06 in opposite order, fresh profiles, combined release
      preview against the previous preview with the sorting change. All four checksums
      matched. The sieve took 590 and 589 ms (740 and 754 before), total 1,392 and
      1,389 ms (1,504 and 1,506 before). JSON was slower at 265 and 267 ms (246 and
      244), as were regular expressions at 156 and 158 ms (146 and 142). Sorting was
      204 and 200 ms (197 and 203), ray math 177 and 175 ms (175 and 163). Window
      opening took 306 and 82 ms (85 and 84), private memory 288 and 246 MiB (247
      and 246). No overall memory or startup improvement established.
- [ ] Stream ordinary records with primitive fields in JSON.stringify. Cache one shared layout per call and format numbers directly. Both native JSON tests passed. On Windows, the 120k-record section of PAGE_06_JS_COMPUTE took 271/257 ms on preview 19e8bb3 and 174/182 ms on ec18799 (two pairs in opposite order, same checksum). This includes creation, writing, parsing and sampling. *Codex, `codex/json-records`*
- [ ] Compile JavaScript conditions on unknown values in loops. Adapted the earlier loop compiler to branch directly on integer payloads. Two focused native loop tests passed. *Codex, `codex/loop-conditions`*
      On Windows, two pairs of PAGE_06_JS_COMPUTE runs in opposite orders, 4ae1d9b to
      2136013, had identical checksums. Total time fell from 1276/1309 to 1204/1177 ms,
      sieve from 546/615 to 442/399. Sort rose from 203/200 to 226/210, regex from
      151/140 to 153/180. Ray math took 179/177 to 190/175 and JSON 197/177 to 193/213.
      Opening took 87/91 to 369/85 ms and private memory 246/246 to 318/247 MiB.
      One Chrome reference run took 102.7 ms total, including 26 ms sieve, 223 MiB.
      These are short local comparisons, with extra overhead on the new binary's first launch.
- [ ] Pass integer indices and values directly from compiled loops to array stores. Reuse the existing checked writes and fall back to the VM for other receivers. The two focused native tests passed. *Codex, `codex/indexed-stores`, builds on the performance preview*
      The first version alone was inconclusive. Compared fa0d1d3 with e4c3303 on Windows in opposite orders.
      PAGE_06_JS_COMPUTE took 1151/1070 ms before and 1061/1074 after. Sieve went
      from 424/382 to 387/389 and sort from 214/200 to 189/194. All checksums matched.
      A separate page filled 2 million Uint8 entries with 1 and 2 million Int32 entries
      with i ^ 12345. After one warmup the three fills took 55/55/55 ms before and
      54/60/58 after. Both verified every element and used 111 MiB of private memory.
      A debug trace confirmed both fills emitted direct stores and a redundant array
      copy each iteration. Skip the copy for identical bits. Three focused tests passed.
      With that check, the same four million writes took 41/43/41 ms on 872f71a
      versus 58/59/55 on fa0d1d3, with no incorrect elements. First launch on the new
      binary took 343 ms and 153 MiB versus 89 ms and 111 MiB for the previous preview.
      In two opposite-order pairs on PAGE_06_JS_COMPUTE, total time fell from
      1092/1166 to 1062/1131 ms and sieve from 398/452 to 327/383. Sort went from
      201/204 to 205/202, ray math 165/171 to 178/185, JSON 182/190 to 198/198,
      regex 146/149 to 154/163. Checksums matched. Private memory was 246 to 245 MiB.
      Next, try limiting the register comparison to repeated array receivers.
- [ ] Compare the preview with Chrome on [ten live browsing tasks](../tools/compare/LIVE.md). Six targets appeared in Crust and nine in Chrome. YouTube showed the title in 11 vs 4 seconds. Both played the short clip through, but Crust stopped during the longer lesson. OpenStreetMap showed controls without streets. *Codex, `codex/real-world-comparison`*
- [ ] Trace longer playback with CRUST_MEDIA_TRACE. The lesson paused after 38.18 s with no native error event. See tools/compare/LIVE.md. Playback remains unresolved. *Codex, `codex/playback-trace`*
- [ ] Send streamed fetch chunks as Uint8Arrays without converting through text. Two stream tests passed. The Python lesson still paused after 39 s. See tools/compare/LIVE.md. *Codex, `codex/binary-fetch`*
- [ ] Release discarded syntax trees gradually on continuously busy pages and workers. Two focused tests passed. One YouTube pair averaged 1,353 vs 1,062 MiB over four playback samples. See tools/compare/LIVE.md for limits. *Codex, `codex/busy-script-cleanup`*
- [ ] Trim background video immediately with Memory Saver. Range feeds retain the current 256 KiB block and eight ahead. Open finite MediaSource video keeps a keyframe margin behind and trims excess ahead once while paused. Four focused checks passed, including a local Windows tab switch and refill. Live YouTube and many-tab savings remain unverified. See tools/compare/LIVE.md. *Codex, `codex/background-video`*
- [ ] Skip hidden video frame transfers while keeping Windows media ticks and allowing canvas requests. Two Windows tab tests passed. One local hidden 720p pair used 0.922 vs 0.172 CPU seconds in ten seconds. See tools/compare/LIVE.md. *Codex, `codex/hidden-video-frames`*
- [ ] Live YouTube frame transfers stopped while hidden during preroll and resumed within the 0.5 s sample. The lesson stopped after 46.833 s. See tools/compare/LIVE.md. *Codex, `codex/live-video-switch`*
- [ ] Open about:blank locally. Five address tests passed and a release launch retained about:blank#local with a blank body. *Codex, `codex/live-video-switch`*
- [x] Wake video downloads on demand when read-ahead is full. Direct media now waits for a read, a visibility change or shutdown instead of checking every 50 ms. Four feed tests passed. A hidden 65 s local HTTP range video held at 1.14 s during pause, resumed and played past 55 s after seeking to 52 s. This path is separate from YouTube MediaSource. *Codex, `codex/video-read-ahead`*
- [x] Release cached video pixels while hidden and refresh paused frames on return. Confirmed a matching paused picture after switching back, then playback advanced. See tools/compare/LIVE.md. *Codex, `codex/hidden-frame-release`*
- [ ] Collect startup scripts once and preserve completed downloads for duplicate tags. Three focused tests passed. Experimental only, one YouTube start took 12.5 s versus 11 s on preview and 5 s in Chrome. See tools/compare/LIVE.md. *Codex, `codex/script-startup-scan`*
- [ ] Start on scripts and styles while the page is still arriving.
- [x] Scroll without waiting for scripts, with a scrollbar and the keys (Claude, `native/src/scroll.rs`
      and `pane.rs`).
- [x] Headers with `position: sticky` (Claude, `native/blitz/dom/src/sticky.rs`).
- [ ] Scrollbars of boxes and frames that can be dragged, and animations that don't wait for
      scripts.
- [x] Hidden tabs draw nothing, get no animation frames, and run their timers once a
      second. *Claude*
- [ ] Cache the next timer deadline so idle polls skip the timer list.
      Two queue tests passed in isolation. Both page timer tests passed in a debug build
      with the custom element lookup branch. Release checks still pending. *Codex, `codex/timer-deadlines`*
- [ ] Put idle tabs to sleep (Memory Saver). *Codex, `codex/idle-tab-sleep`*
      After 20 seconds hidden, the page releases its decoded images and shares unused
      allocation lists. When idle it waits for events instead of polling every two seconds.
      Timers, messages and visibility changes still wake it. This keeps the document and
      form state in memory. The Performance setting applies to open tabs and defaults to on.
      Five focused browser tests and three image tests passed in debug builds. To exercise
      the real grace period, run the ignored test `memory_saver_wakes_for_timer_and_restores_form`.
      Combined release preview, one fresh profile per setting, two tabs. The hidden tab
      drew a 4096 by 3072 PNG into a one-pixel canvas and confirmed the pixel and its
      hidden state. Private memory at 10 and 27 seconds was 290 to 290 MiB with the
      setting off and 215 to 167 MiB with it on. Compare changes within each run.
      The 48 MiB released matches one RGBA image. Savings depend on the page.
- [ ] A GitHub page in as little memory as Chrome: 229 MB against 224.

#### Phase 6: What websites expect

Done when: the comparison with Chrome passes 98% of its web standards checks (91.7%
today, Chrome 99.2%). `python compare.py surface` lists every missing name.

- [x] `Element.animate()` and `getAnimations()`. Not for `::before` and `::after` yet, and
      `composite: "add"` replaces. *Claude*
- [x] Numbers, money, units and dates are written like in Chrome: 219 of 219 checks in
      `formats`. *Claude*
- [x] Observers of size, visibility and changes hear about them when they should. *Claude*
- [ ] Streams (`ReadableStream` and the rest), compression streams, and `EventSource`.
- [ ] Message channels, `BroadcastChannel`, shared workers and shared memory.
- [ ] Service workers, `caches`, working offline, and notifications.
- [ ] SVG elements with their real members, such as `getBBox`.
- [ ] Popovers, dialogs, form checks and the newer input types.
- [ ] Game controllers, pointer lock, and WebGPU.
- [ ] WebGL compressed textures, and drivers without OpenGL ES 3.
- [ ] Camera, microphone and video calls (WebRTC).
- [ ] Lists of elements have types of their own. They are plain arrays now.

#### Phase 7: A complete product

Done when: someone who has never built Crust can install it, use it and get updates.

- [ ] Extensions. Start with content scripts, storage, tabs and messaging, and test with
      1Password first.
- [ ] Split screen, and vertical tabs that match the rest.
- [ ] Developer tools: console, elements and network come first.
- [x] Crust can be chosen as the default browser (`native/src/os.rs`). *Claude*
- [x] An installer. `CrustSetup.exe` comes from `crates/installer`, brought back from `256cf22`
      and changed for the all-Rust browser: it installs `crust-native.exe` in
      `%LOCALAPPDATA%\Programs\Crust`, where Crust can become the default browser, and keeps
      the shortcuts, the entry in installed apps, the uninstaller and the update check.
      `python tools/make_setup.py` builds it around the release program. *Grok*
      The automatic checks on GitHub run the tests without optimizations, and two of them stopped
      at a check in `native/boa/string/src/vtable/slice.rs`. That check compared the new end of a
      slice with the length in the table of the buffer it grows in, which stays 0, instead of with
      the characters written there. It now uses the written length. The check only exists in
      builds without optimizations, so the programs of v0.1.11 stay as they are. *Grok*
- [ ] Updates on their own. The installer can check and apply them when asked
      (`setup.exe --update`); Crust doesn't look for updates by itself yet.
- [ ] Menus, pop-ups, hover and settings compared with Chrome side by side. Tabs, the
      address bar and the toolbar are done.
- [ ] Browser games that start from a new tab.
- [ ] Screen readers and spell checking.
- [ ] Filter lists that stay up to date.
- [ ] Sync, last, and only if wanted.

**Changes to how Crust is built**, which the phases need:

- [ ] Split `native/src/window.rs` (2,758 lines, most of them in one component) into tabs, toolbar,
      menu and dialogs before phase 3, so that two agents can work on it.
- [ ] Settings are described in one table that makes the page, saves them and says what
      reads them. A test fails when nothing reads a setting. That keeps phase 1 true.
- [ ] A test page for each site that matters (YouTube, GitHub, Wikipedia, Reddit), run
      before every release: it shows content, answers in time, and has no script errors.

**Only the owner can decide or get these:** a certificate to sign programs, a license
for Crust itself, permission to ship filter lists made by others, and a Widevine license.

## Find your way around

| Path | What it is |
|---|---|
| `crates/blocker` | The ad blocker |
| `native/src` | The app (including Chrome-parity settings, menu, local profiles, pure-Rust QR, and Brave-style Crust Shields in `shields.rs`) |
| `docs/SETTINGS_SPEC.md` | Full Chrome-parity settings, 3-dot menu, and local profile specification |
| `native/lists` | The filter lists that come with the ad blocker |
| `native/src/pane.rs` | The thread that each page runs on, and what the window shows of it |
| `native/src/web` | JavaScript that gives pages what Blitz lacks |
| `native/src/canvas` | Canvas drawing and WebGL |
| `native/boa` | The script engine, its parser and its syntax tree, with a compiler added |
| `native/blitz` | The page layout engine, with shadow DOM added, and its painter |
| `native/regress` | Regular expressions, with faster searches in text stored as bytes |
| `native/taffy` | How boxes are laid out, with changes to flexible boxes that hide what overflows and to how far pages reach |
| `native/vello-window` | What draws the window, from AnyRender, with only the shaders Crust uses |
| `native/vello-encoding` | What turns drawings and letters into data for the graphics card, from Vello |
| `tools/compare` | Opens test pages in Crust and in Google Chrome, and compares them |

`native/` is a workspace of its own, so run its commands from that folder.

The files in `native/src/web` become one big function, in the order that `WEB` in
`native/src/page.rs` gives. They share one scope, so every name at the top level
of a file has to be unique.

`native/boa`, `native/blitz`, `native/regress`, `native/taffy`, `native/vello-encoding` and
`native/vello-window` hold only the parts that Crust changes. The rest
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

Not measured since the changes named here: heavy scripts, 2D canvas and the live sites of
`stress_suite.py` (last on 18 December), and memory (last with v0.1.10). `docs/measurements.json` and the
charts in the README are older than v0.1.10, too.


`tools/compare/measure.py` measures Crust and Google Chrome, and `chart.py` draws
the result. `stress_suite.py` runs the 15 heavier tests behind the charts in the
README, and `render_dashboard.py` draws those. Run both after a change that could make Crust faster or lighter,
and update the tables in the design notes with the new `docs/measurements.json`.

### 4. Start YouTube faster

Times on 24 December for a video page, in milliseconds, medians of 3 visits each, for the code before and
after scripts inside pages and the machine code for loops moved to other threads (test builds):

| | First visit | Second | Third |
|---|---|---|---|
| Title appears, before | 8,084 | 8,084 | 8,072 |
| Title appears, after | 8,616 | 6,628 | 6,838 |
| Suggested videos, before | 9,578 | 8,794 | 8,978 |
| Suggested videos, after | 10,162 | 7,706 | 7,860 |

Later visits got about 1.3 seconds faster, first visits didn't. After the main script there is one task of
about 4 seconds in which nothing waits for the network. What to try, most promising first:

- **Look for custom elements once.** *Codex, `codex/custom-element-lookups`*
  YouTube registers hundreds of names in a row. Repeated document scans took 2.7% of the
  profiled task. The branch indexes custom element IDs in shadow-including order and reuses
  them until the document changes. Three focused page tests passed in a debug build
  together with the timer branch. In a combined release build, a local page with 250
  sections of 19 empty spans registered 300 absent names in 1–2 ms per batch, versus
  9–12 ms on v0.1.12. Three batches per fresh profile, two runs in opposite order,
  with a warm-up definition and one matching element upgraded afterward. Private
  memory at 3 seconds was 211 vs 117 MB on first launch and 119 vs 120 MB on the
  second. Window times were 395 vs 410 ms, then 87 vs 72 ms. No consistent startup
  or memory win. The effect on YouTube startup still needs measuring.
- **Build with recorded use** (profile-guided optimization). The time in the interpreter is spread over many
  tiny functions, which is where it helps. `tools/pgo/raw_to_text.py` turns the profiles of Rust 1.98.1 into
  text that LLVM 23's `llvm-profdata` can read. The first recording failed: all 14 profile files were
  empty, and the reason isn't known. Try `__llvm_profile_write_file()` just before the program ends.
- **Garbage collection** took 8.3% of the time, nearly all of it in full collections.
- **Functions that wait for their first call** (10,609 in one start) took 0.9 seconds to read and compile.
- **Freeing syntax trees** took about 6%. They can't go to another thread while `Scope` uses `Rc`.
- Fonts are asked for up to four times at once.

### 5. Give inline elements their boxes

Margins, borders, padding, round corners, pictures and shadows of inline elements are ignored. Only a plain
background behind the letters is drawn (`draw_inline_backgrounds` in `native/blitz/paint/src/text/parley.rs`).
That is why Hacker News lacks the space after its name, and why code chips and badges look bare. A plan:

- `native/blitz/dom/src/layout/inline/build.rs` puts an inline box without height at the start and end of
  such an element, as wide as its margin, border and padding there. A line may not break between that box
  and the element's text, which needs a small change to Parley, so Parley and `parley_web` have to be kept
  here like `native/vello-encoding`. White space has to collapse across these boxes.
- `inline_fragment_boxes` in `native/blitz/dom/src/node/node.rs` includes padding and border.
- The painter draws one piece for each line. Start and end borders and round corners go only on the first
  and last piece.
- Clicks on the padding count, and a change of margin, padding or border lays the text out again.

Also seen on real sites, and not looked into: a large empty gray area at the top of BBC's front page, and
`Object.defineProperty: expected 'this' to be an Object` on Wikipedia.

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
- [x] The automatic checks in `.github/workflows/ci.yml` pass on GitHub, since 25 December 2026.
- [x] Say how to report security problems, in `SECURITY.md`. *Antigravity, PR #12*
- [ ] Try the README's build steps on a computer that has never built Crust.
