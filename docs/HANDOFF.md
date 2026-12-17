# Handoff guide

Start here to pick up work on Crust. It says where things stand, how to work on
them, and what comes next. [The design notes](DESIGN.md) explain why things are
the way they are.

*Last updated 17 December 2026.*

## Where things stand

There are two versions of Crust in this repository.

| | Chromium version | All-Rust version |
|---|---|---|
| Folder | `crates/` | `native/` |
| Page engine | Chromium, through CEF | Blitz and Boa, with changes |
| Meant for | Everyday use, once it's finished | Finding out how far Rust alone can go |
| Follows | [The roadmap](DESIGN.md#roadmap) | The goal below |

**The goal of the all-Rust version** is to match the Chromium version's script
speed and the pages it can show, open its window in about 0.1 seconds, and use
less memory.

| Goal | State |
|---|---|
| Script speed | Reached: 56 ms, Chromium 57 ms |
| Window opens | Reached: about 110 ms |
| Page features | 26 of 27. WebGL is missing |
| Memory | Better on three of the four pages measured. A GitHub page needs 262 MB, Chromium 226 MB |

[The design notes](DESIGN.md#the-all-rust-version) have all measurements and the
list of what doesn't work yet. Read the part about pages sharing one process
before signing in to anything with this version.

## Branches

- `main` builds, and its tests pass. Everything finished is here.
- `webgl` has the unfinished WebGL work. It builds with warnings, and pages can't
  use it yet.

## Find your way around

| Path | What it is |
|---|---|
| `crates/crust` | The Chromium version's app |
| `crates/blocker` | The ad blocker, which both versions use |
| `crates/xtask` | Builds and bundles the Chromium version |
| `native/src` | The all-Rust version's app |
| `native/src/web` | JavaScript that gives pages what Blitz lacks |
| `native/src/canvas` | Canvas drawing, and WebGL on its branch |
| `native/boa` | The script engine, with a compiler added |
| `native/blitz` | The page layout engine, with shadow DOM added |
| `tools/compare` | Opens test pages in both versions and compares them |

`native/` is a workspace of its own, so run its commands from that folder.

The files in `native/src/web` become one big function, in the order that `WEB` in
`native/src/page.rs` gives. They share one scope, so every name at the top level
of a file has to be unique.

`native/boa` and `native/blitz` hold only the parts that Crust changes. The rest
comes from the exact versions pinned in `native/Cargo.toml`. Edit the copies in
place. To move to a newer version, change the pinned version and carry the
changes over together.

## Build and test

[The README](../README.md#build) covers the first build. Before each commit:

```powershell
# In the main folder, for the Chromium version
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# In native/, for the all-Rust version
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --release

# In native/, after a change to the layout engine
cargo test --release -p blitz-dom --lib
```

The script engine's own tests need a checkout of the Boa version pinned in
`native/Cargo.toml`. Copy the folders from `native/boa` over the ones in its
`core/` folder, then run this there:

```powershell
cargo test -p boa_engine -p boa_gc -p boa_string --features annex-b,intl_bundled --lib
```

[`tools/compare`](../tools/compare/README.md) shows where the all-Rust version
differs from Chromium. Run its pages after every change to what pages can do, and
add a page for each new feature.

Follow the [rules for speed claims](DESIGN.md#rules-for-speed-claims) when you
measure something. Use a release build, and let nothing compile meanwhile.

## What to do next

### 1. Finish WebGL

On the `webgl` branch, the Rust side is written:

- `canvas/driver.rs` opens an OpenGL ES 3 context that doesn't show on screen,
  and reads its picture back. Its tests pass.
- `canvas/webgl.rs` has the functions that scripts call, in `tools.canvas.webgl`.
  It checks sizes and buffers, so a page can't reach memory that isn't its own.
  No test covers it yet.
- `canvas/sheet.rs` has `feed`, which hands the picture to the page.

What's left:

1. Write `native/src/web/webgl.js` and add it after `canvas.js` in `WEB`.
   - Have `contextOf` in `canvas.js` answer for `webgl`, `experimental-webgl` and
     `webgl2`, and return `null` if the driver can't do it.
   - Call `make` with the two prototypes it needs, the sheet, and the page's
     options. Its comment in `webgl.rs` lists them in order.
   - Call `resize` when the canvas changes size.
   - Add the interfaces with their constants, and the functions that need sorting
     out first, such as `texImage2D`, `readPixels`, `getParameter` and
     `getExtension`.
   - List only extensions that really work.
   - Keep `createNothing` away from pages. It only fills a gap in a table.
2. Add a WebGL page to `tools/compare`, with triangles, textures, depth, both versions
   of WebGL, errors, and wrong calls that must not crash. Both browsers should
   give the same answers.
3. Update the design notes, and merge the branch.

### 2. Use less memory on heavy pages

The GitHub page is the one to measure. Styles and pictures take about 45 MB each,
and scripts add almost nothing.

Workers are worth a look too. In a single run, the `worker` page needed 197 MB,
and 141 MB in Chromium.

### 3. Compare again

Measure everything once more with a release build, and update the table in the
design notes, including where Crust loses.

### Later

- Video that scripts put together (MediaSource), which YouTube needs.
- Keep cookies, `localStorage` and databases after closing.
- Run pages in processes of their own. The all-Rust version can't replace the
  Chromium version without this.
- For the Chromium version, the next steps on [the roadmap](DESIGN.md#roadmap).

## How we work

- **Add features for real.** The feature page mostly checks that something
  exists. Never add an empty shell to pass it.
- **Say what doesn't work.** When something is missing, the design notes say so.
- **Rust first.** Don't bring in C or C++ libraries for the all-Rust version.
- **Ship what's ours.** Ask before adding filter lists, extensions or media made
  by others. Their licenses may not allow it.

## Before this repository goes public

It's private for now, but everything in it is written as if it were public. Keep
personal details, local paths, keys and private notes out of files and commit
messages, because the history becomes public too.

- [x] No keys, personal paths or private email addresses in the history, as of
      17 December 2026. Check again right before the switch.
- [x] The changed copies of Boa and Blitz keep their license files.
- [ ] Choose a license for Crust and add it as `LICENSE`. Until then, nobody else
      may use the code.
- [ ] List the licenses of everything that ships with Crust.
- [ ] Get the automatic checks in `.github/workflows/ci.yml` to pass on GitHub.
      They haven't run there yet.
- [ ] Say how to report security problems, in `SECURITY.md`.
- [ ] Try the README's build steps on a computer that has never built Crust.
