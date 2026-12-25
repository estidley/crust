<p align="center">
  <img src="assets/brand/crust-desktop.png" alt="A slice of toast, the Crust icon" width="128">
</p>

<h1 align="center">Crust</h1>

<p align="center">A web browser for Windows in which every part is Rust, the page engine included.</p>

Crust should feel familiar from the first minute: tabs on top, one toolbar, and
everything where Chrome has it. It blocks ads and has no AI features and no
usage reporting.

> **Status: experimental.** Many sites open and look right, and YouTube videos start
> but stop after about 40 seconds, and
> parts of a complete browser are still missing. Pages share one process with the
> window and there is no sandbox yet, so don't sign in to anything important with
> it. See [what it can't do yet](docs/DESIGN.md#what-it-cant-do-yet).

[Blitz](https://github.com/DioxusLabs/blitz) lays out and draws pages,
[Boa](https://github.com/boa-dev/boa) runs their scripts, both with changes, and
Brave's [adblock-rust](https://github.com/brave/adblock-rust) blocks ads. There
is no Chromium in it. Crust comes with a small starter list for the ad blocker,
and takes more lists from its profile folder.

## Benchmarks: Crust vs. Chrome vs. Brave

Measured on 18 December 2026 on Windows 11 (32 logical cores, 64 GB RAM, NVIDIA
GeForce RTX 5080) with [`tools/compare/stress_suite.py`](tools/compare/stress_suite.py):
one browser at a time, fresh profile per round, 1280×900 window, warm-up
excluded, **10 timed rounds per test** (3 rounds per live site), with local
`127.0.0.1` stress pages and token-bucket paced 4K60 H.264/VP9 streams so
results reflect real browser speed and accuracy without network jitter. Every
round and standard deviation is in
[`docs/chrome_brave_crust_comparison.json`](docs/chrome_brave_crust_comparison.json),
and these dashboards are generated directly from it via
[`tools/compare/render_dashboard.py`](tools/compare/render_dashboard.py).

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/charts/benchmark_overview_dark.png">
    <img src="assets/charts/benchmark_overview_light.png" width="960" alt="Crust, Chrome and Brave compared: start, page loading, WebAssembly, encryption, page changes, scripts, workers, web standards, tracker blocking and memory. Crust opens in 97.4 ms and Chrome in 267.6 ms. Crust needs 3,027 ms for the script test and Chrome 105 ms.">
  </picture>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/charts/benchmark_graphics_video_dark.png">
    <img src="assets/charts/benchmark_graphics_video_light.png" width="960" alt="Crust, Chrome and Brave compared, with hardware acceleration on and off: page painting, 2D canvas, WebGL and 4K video. Crust draws the WebGL scene at 164.2 frames a second and Chrome at 138.9. Crust draws the 2D canvas at 4.6 and Chrome at 63.">
  </picture>
</p>

**Where Crust wins:** opening its window (97 ms, Chrome 268), a page of 6,000
cards (579 ms, Chrome 680), WebAssembly (308 ms, Chrome 744), a WebGL scene of 2.15
million triangles (164 frames a second, Chrome 139), and memory on real sites
(143 MB, Chrome 189).

**Where it loses:** the first page is ready later (805 ms, Chrome 398). Scripts
that work a lot with objects are far slower (3,027 ms, Chrome 105), and so are
workers with heavy scripts (11.6 seconds, Chrome 0.1). It draws 2D canvas on the
processor, at 4.6 frames a second where Chrome reaches 63.

## Goals

- **Light.** Less memory than other browsers with the same tabs open,
  idle tabs that give their memory back, and nothing running in the background
  that you didn't ask for.
- **Familiar.** A clean Chrome-style window with tabs, bookmarks, split screen
  and the usual settings.
- **Compatible.** Real sites, browser games and Chrome extensions, including
  password managers.
- **Private.** Ads and trackers blocked, and no usage reporting.
- **Measured.** Speed and memory claims come from tests anyone can repeat,
  including the results where Crust loses.

## Download

Get `CrustSetup.exe` from [the releases](https://github.com/estidley/crust/releases) and
run it. It installs Crust for you in `%LOCALAPPDATA%\Programs\Crust`, adds shortcuts, and
can update Crust later (`setup.exe --update` in that folder). `crust-native.exe` is Crust
itself: download it and run it if you want nothing installed.

## Build

You need Windows 10 or 11 (64-bit), [Rust](https://rustup.rs), and the
"Desktop development with C++" tools from Visual Studio, which Rust links with.

```powershell
git clone https://github.com/estidley/crust
cd crust/native
cargo run --release
```

The program ends up in `native/target/release/crust-native.exe`. Run the tests
with `cargo test --release` in the same folder.

To check, build and publish a release:

```powershell
python tools/publish_release.py --tag v0.1.11
```

Try the ad blocker with any filter list:

```powershell
cargo run --package crust-blocker --example check -- easylist.txt https://example.com/ad.js https://example.org
```

[The design notes](docs/DESIGN.md) explain the choices and what comes next.
Working on Crust? Start with [the handoff guide](docs/HANDOFF.md).

## Credits

Crust builds on [Blitz](https://github.com/DioxusLabs/blitz),
[Boa](https://github.com/boa-dev/boa), [Stylo](https://github.com/servo/stylo),
[Vello](https://github.com/linebender/vello), [Wasmtime](https://wasmtime.dev) and
[adblock-rust](https://github.com/brave/adblock-rust), and includes changed copies
of parts of Blitz, AnyRender and Boa. Each is under its own license.
