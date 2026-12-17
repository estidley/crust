# Crust

A fast, light web browser for Windows, written in Rust on top of Chromium's engine.

Crust aims to feel instantly familiar: tabs on top, one toolbar, everything
where you expect it. Ads and trackers are blocked from the start, idle tabs give
their memory back, and there are no AI features and no tracking.

> **Status: early development.** The ad blocker works and is tested on its own.
> There is no browser to download yet. See the [roadmap](docs/DESIGN.md#roadmap).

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

[The design notes](docs/DESIGN.md) explain why, and what comes next.

## Build

You need Windows 10 or 11 (64-bit), [Rust](https://rustup.rs), and the
"Desktop development with C++" tools from Visual Studio.

```powershell
git clone https://github.com/estidley/crust
cd crust
cargo test --workspace
```

Try the ad blocker with any filter list:

```powershell
cargo run --example check -- easylist.txt https://example.com/ad.js https://example.org
```

## Credits

Crust builds on [Chromium](https://www.chromium.org), CEF and adblock-rust, each
under its own license. It is not affiliated with Google.
