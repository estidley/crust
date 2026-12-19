<p align="center">
  <img src="assets/brand/crust-desktop.png" alt="A slice of toast, the Crust icon" width="128">
</p>

<h1 align="center">Crust</h1>

<p align="center">A fast, light web browser for Windows, written in Rust.</p>

Crust should feel familiar from the first minute: tabs on top, one toolbar, and
everything where Chrome has it. It blocks ads and has no AI features and no
usage reporting.

> **Status: early development.** Crust opens, with tabs, extensions, settings
> and ad blocking working. It isn't ready for everyday use, and there is nothing
> to download yet. See the [roadmap](docs/DESIGN.md#roadmap).

## Two versions

| | Chromium version | All-Rust version |
|---|---|---|
| Folder | `crates/` | `native/` |
| Page engine | Chromium, through the [Chromium Embedded Framework](https://github.com/chromiumembedded/cef) | [Blitz](https://github.com/DioxusLabs/blitz) and [Boa](https://github.com/boa-dev/boa), with changes |
| Meant for | Everyday use, once it's finished | Finding out how far Rust alone can go |

Both share the ad blocker, which uses Brave's
[adblock-rust](https://github.com/brave/adblock-rust). Crust comes with a small
starter list, and takes more lists from its profile folder.

## How they compare

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/charts/measurements-dark.svg">
  <img src="assets/charts/measurements-light.svg" width="760" alt="Bar chart, shorter is better. Window opens: Chromium version 250 ms, all-Rust version 73 ms. First page is done: 458 ms and 708 ms. Script test: 62 ms and 55 ms. Memory: example.com 124 and 104 MB; Hacker News 129 and 106 MB; The Rust book 143 and 124 MB; A GitHub page 224 and 229 MB; A page with workers 144 and 128 MB.">
</picture>

Measured on 18 December 2026 on one Windows 11 computer, with release builds, fresh
profiles and a window of 1280 by 900. The browsers took turns, one at a time.
Each number is the middle of 15 rounds for time, and of 3
for memory. Memory is what Crust's processes use on their own.
[`tools/compare`](tools/compare/README.md) takes the measurements and draws this
chart, and [`docs/measurements.json`](docs/measurements.json) has every round.

The all-Rust version's window opens three times as fast, in Crust's colors, but
Chromium still finishes the first page sooner. The script test is five short
tests, and it shows
the best case: apps that mostly use objects and classes, and 3D scenes with
thousands of shapes, still run faster in Chromium. The all-Rust version also
can't do everything yet. It has no sandbox, can't play YouTube's videos, and
forgets cookies when it closes. [The design notes](docs/DESIGN.md#the-all-rust-version)
list what's missing.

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

## Build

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
`target/installer/release/CrustSetup.exe`. Run the tests with
`cargo test --workspace`.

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
