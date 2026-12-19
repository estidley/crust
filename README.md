<p align="center">
  <img src="assets/brand/crust-desktop.png" alt="A slice of toast, the Crust icon" width="128">
</p>

<h1 align="center">Crust</h1>

<p align="center">A fast, light web browser for Windows, written in Rust.</p>

Crust should feel familiar from the first minute: tabs on top, one toolbar, and
everything where Chrome has it. It blocks ads and has no AI features and no
usage reporting.

> **Status: active beta (`v0.1.0`).** Crust ships with a standalone Windows
> installer & built-in updater (`CrustSetup.exe`), native H.264/AAC/HEVC/PlayReady/Widevine
> video, hardware acceleration ON/OFF toggle, pinned toolbar Shields, extensions,
> and an experimental all-Rust portable build (`crust-native.exe`). See
> [Releases](https://github.com/estidley/crust/releases) and the
> [roadmap](docs/DESIGN.md#roadmap).

## Two versions

| | Crust (Main Browser) | Crust Native (All-Rust) |
|---|---|---|
| Folder | `crates/` | `native/` |
| Page engine | Chromium, through the [Chromium Embedded Framework](https://github.com/chromiumembedded/cef) | [Blitz](https://github.com/DioxusLabs/blitz) and [Boa](https://github.com/boa-dev/boa), with changes |
| Meant for | Everyday use | Experimental — finding out how far pure Rust alone can go |

Both share the ad blocker, which uses Brave's
[adblock-rust](https://github.com/brave/adblock-rust). Crust comes with a small
starter list, and takes more lists from its profile folder.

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
    <img src="assets/charts/benchmark_overview_light.png" width="960" alt="Crust vs. Chrome vs. Brave — Core Speed, Compute, Accuracy and Memory across 10-round averages (Tests 01-04, 06-08, 13-15). Crust Native opens in 97.4 ms (2.75x faster than Chrome), wins the 6,000-card heavy page load at 579.2 ms, runs WebAssembly 2.41x faster at 308.2 ms, and uses the lowest real-site RAM (143.4 MB). Crust (Main) opens in 241.2 ms, wins First Local Page Ready at 383.8 ms, scores 97.0% Web Standards parity (ahead of Brave 94.7%), uses less RAM than Chrome and Brave (172.3 MB HW ON / 154.1 MB HW OFF), and both Crust versions block 5/5 trackers with DNT=1 out of the box.">
  </picture>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/charts/benchmark_graphics_video_dark.png">
    <img src="assets/charts/benchmark_graphics_video_light.png" width="960" alt="Hardware Acceleration ON vs. OFF — 2D/3D Graphics Stress, Local Paced 4K60 Video Efficiency, and Pure-Rust Optimization Gains (Tests 05, 09-12). Crust Native leads 2.15M-triangle 3D WebGL at 164.2 fps (+18% vs Chrome 138.9 fps); Crust (Main) hits 137.7 fps at the lowest 3D GPU CPU (1.87%). Turning Hardware Acceleration OFF drops 3D WebGL 34x and increases 4K60 H.264/VP9 decode CPU 10-14x across all Chromium browsers.">
  </picture>
</p>

**Honest trade-offs:**
- **Crust (Main Browser)** wraps a custom-built Chromium 158 engine (built with `chrome_pgo_phase=0` and
  `disable_fieldtrial_testing_config=true`, without Google's proprietary PGO
  profile), so CPU-bound Blink/V8 workloads (`Heavy Page Load`, `DOM Thrash`,
  `JS Compute`, `CSS Paint`, `2D Canvas`, `Crypto+IDB`) currently trail PGO
  Chrome 159 and Brave 159 even as Crust leads on cold open (`241 ms`), first
  page ready (`384 ms`), 3D GPU CPU efficiency (`1.87%`), 4K60 VP9 efficiency vs
  Chrome, Web Standards parity vs Brave (`97.0%` vs `94.7%`), real-world memory
  (`172 MB` HW ON / `154 MB` HW OFF), and out-of-the-box tracker blocking (`5/5`).
- **Crust Native (All-Rust)** wins Cold Open (`97.4 ms`), 6,000-Card Page Load
  (`579 ms`), WebAssembly (`308 ms`), 2.15M-tri 3D WebGL (`164.2 fps`), and
  real-site memory (`143 MB`), while trailing V8 on heavy JS/worker loops and
  running CPU `tiny-skia` for 2D Canvas. It is still experimental (no process
  sandbox, no YouTube MSE yet, and cookies reset on close — see
  [the design notes](docs/DESIGN.md#the-all-rust-version)).

## Goals

- **Light.** Less memory than other Chromium browsers with the same tabs open,
  idle tabs that give their memory back, and nothing running in the background
  that you didn't ask for.
- **Familiar.** A clean Chrome-style window with tabs, bookmarks, split screen
  and the usual settings.
- **Compatible.** Real sites, browser games and Chrome extensions, including
  password managers.
- **Private.** Ads and trackers blocked, and no usage reporting.
- **Measured.** Speed and memory claims come from tests anyone can repeat,
  including the results where Crust loses.

## Download, Install & Update

Pre-built Windows x64 binaries are published under [GitHub Releases](https://github.com/estidley/crust/releases):

- **Install (`CrustSetup.exe`):** Download and double-click `CrustSetup.exe` (or run `CrustSetup.exe --silent`). Crust installs per-user into `%LOCALAPPDATA%\Crust\Application`, creates Desktop & Start Menu shortcuts, registers in Windows Installed Apps / Default Apps, and writes a lightweight updater/uninstaller (`setup.exe`).
- **Update in place:** Run `"%LOCALAPPDATA%\Crust\Application\setup.exe" --update` (or `--check-update`). The updater enforces HTTPS to allowlisted GitHub hosts and **mandatory SHA-256 verification** against `SHA256SUMS.txt` before executing any downloaded installer.
- **Uninstall:** Windows Settings -> Installed Apps -> **Crust**, or `"%LOCALAPPDATA%\Crust\Application\setup.exe" --uninstall`.
- **Experimental All-Rust Portable Build (`crust-native.exe`):** Download and run directly with zero Chromium files.

## Build & Release Publishing

You need Windows 10 or 11 (64-bit), [Rust](https://rustup.rs), and the
"Desktop development with C++" tools from Visual Studio.

```powershell
git clone https://github.com/estidley/crust
cd crust
cargo xtask bundle --release
# Or build the standalone Chrome-style Windows installer (CrustSetup.exe):
cargo xtask installer --release
```

The first build downloads Chromium's engine (about 170 MB). Set `CEF_PATH` to a
folder to keep it there and reuse it. To include H.264, AAC, HEVC, Dolby audio,
and Windows 11 PlayReady SL3000, build Crust's own CEF with
`tools/build_cef.py` (see [docs/MEDIA_CODECS.md](docs/MEDIA_CODECS.md)). Crust
ends up in `target/bundle/release/crust.exe` and the standalone installer in
`target/installer/release/CrustSetup.exe`. Run the unit tests with
`cargo test --workspace` and the live anti-injection/CSRF/CSP security suite
with `python tools/check_security.py`.

To audit, build, push `main`, and publish/update a GitHub Release (`CrustSetup.exe`, `crust-native.exe`, and `SHA256SUMS.txt`) in one command:

```powershell
python tools/publish_release.py --tag v0.1.0 --run-e2e
```

The all-Rust version builds on its own:

```powershell
cd native
cargo run --release
```

Try the ad blocker with any filter list:

```powershell
cargo run --package crust-blocker --example check -- easylist.txt https://example.com/ad.js https://example.org
```

[The design notes](docs/DESIGN.md) explain the choices and what comes next.
Working on Crust? Start with [the handoff guide](docs/HANDOFF.md).

## Credits

Crust builds on [Chromium](https://www.chromium.org), CEF and adblock-rust. The
all-Rust version builds on [Blitz](https://github.com/DioxusLabs/blitz),
[Boa](https://github.com/boa-dev/boa), [Stylo](https://github.com/servo/stylo),
[Vello](https://github.com/linebender/vello) and [Wasmtime](https://wasmtime.dev),
and includes changed copies of parts of Blitz, AnyRender and Boa. Each is under
its own license. Crust is not affiliated with Google.
