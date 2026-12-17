<p align="center">
  <img src="assets/brand/crust-desktop.png" alt="A slice of toast, the Crust icon" width="128">
</p>

# Crust

A fast, light web browser for Windows, written in Rust on top of Chromium's engine.

Crust aims to feel instantly familiar: tabs on top, one toolbar, everything
where you expect it. Ads and trackers are blocked from the start, idle tabs give
their memory back, and there are no AI features and no tracking.

> **Status: early development.** Crust opens, with tabs, extensions, settings
> and ad blocking working. It isn't ready for everyday use and there is nothing
> to download yet. See the [roadmap](docs/DESIGN.md#roadmap).

## Goals

- **Light.** Use less memory than other Chromium browsers with the same tabs
  open, and do nothing in the background that you didn't ask for.
- **Familiar.** A clean Chrome-style window, with tabs, bookmarks, split screen
  and the usual settings.
- **Compatible.** Real sites, browser games, and Chrome extensions, including
  password managers.
- **Private.** Built-in ad and tracker blocking. No usage reporting.
- **Measured.** Speed and memory claims come from repeatable tests, not guesses.

## How it works

| Part | Built with |
|---|---|
| Browser app, ad blocking and features specific to Crust | Rust |
| Web engine | Chromium, through the [Chromium Embedded Framework](https://github.com/chromiumembedded/cef) |
| Filter engine | Brave's [adblock-rust](https://github.com/brave/adblock-rust) |

[The design notes](docs/DESIGN.md) explain why, and what comes next. Working on
Crust? Start with [the handoff guide](docs/HANDOFF.md).

## Build

You need Windows 10 or 11 (64-bit), [Rust](https://rustup.rs), and the
"Desktop development with C++" tools from Visual Studio.

```powershell
git clone https://github.com/estidley/crust
cd crust
cargo xtask bundle --release
```

The first build downloads Chromium's engine (about 170 MB). Set `CEF_PATH` to a
folder to keep it there and reuse it. Crust ends up in
`target/bundle/release/crust.exe`.

Run the tests with `cargo test --workspace`.

### The all-Rust experiment

`native/` is a separate, experimental Crust without Chromium: the page engine is
Rust too. It opens faster and runs the script speed test as quickly, but some
features that pages use are missing. [The design notes](docs/DESIGN.md#the-all-rust-version) have the details
and measurements.

```powershell
cd native
cargo run --release
```

Try the ad blocker with any filter list:

```powershell
cargo run --package crust-blocker --example check -- easylist.txt https://example.com/ad.js https://example.org
```

## Credits

Crust builds on [Chromium](https://www.chromium.org), CEF and adblock-rust. The
all-Rust version builds on [Blitz](https://github.com/DioxusLabs/blitz),
[Boa](https://github.com/boa-dev/boa), [Stylo](https://github.com/servo/stylo) and
[Wasmtime](https://wasmtime.dev), and includes changed copies of parts of Blitz
and Boa. Each is under its own license. Crust is not affiliated with Google.
