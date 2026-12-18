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
| Script speed | Reached: 56 ms, and 58 in Chromium, in the latest measurement, though rounds differ by 15 ms |
| Window opens | Reached: 97 ms. The first page was done after 846 ms, and 1,063 in Chromium, whose rounds varied a lot |
| Page features | Reached: 27 of 27 |
| Memory | Better on simple pages. A GitHub page needs 238 MB, Chromium 227 MB, and a page with workers 162 MB, Chromium 142 MB |

[The design notes](DESIGN.md#the-all-rust-version) have all measurements and the
list of what doesn't work yet. Read the part about pages sharing one process
before signing in to anything with this version.

## Branches

- `main` builds, and its tests pass. Everything finished is here.
- Unfinished work gets a branch of its own. There is none right now.

## Find your way around

| Path | What it is |
|---|---|
| `crates/crust` | The Chromium version's app |
| `crates/blocker` | The ad blocker, which both versions use |
| `crates/xtask` | Builds and bundles the Chromium version |
| `native/src` | The all-Rust version's app |
| `native/src/web` | JavaScript that gives pages what Blitz lacks |
| `native/src/canvas` | Canvas drawing and WebGL |
| `native/boa` | The script engine, its parser and its syntax tree, with a compiler added |
| `native/blitz` | The page layout engine, with shadow DOM added, and its painter |
| `native/vello-window` | What draws the window, from AnyRender, with only the shaders Crust uses |
| `tools/compare` | Opens test pages in both versions and compares them |

`native/` is a workspace of its own, so run its commands from that folder.

The files in `native/src/web` become one big function, in the order that `WEB` in
`native/src/page.rs` gives. They share one scope, so every name at the top level
of a file has to be unique.

`native/boa`, `native/blitz` and `native/vello-window` hold only the parts that Crust
changes. The rest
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

[`tools/compare`](../tools/compare/README.md) shows where the all-Rust version
differs from Chromium. Run its pages after every change to what pages can do, and
add a page for each new feature.

Follow the [rules for speed claims](DESIGN.md#rules-for-speed-claims) when you
measure something. Use a release build, and let nothing compile meanwhile.

## What to do next

### 1. Use less memory on heavy pages

The GitHub page is the one to measure: 238 MB here, 227 MB in Chromium. The
`worker` page needs 162 MB, and 142 MB in Chromium.

Already done: pictures keep only their file until they are painted, and their
pixels go two seconds after they leave the screen (`blitz/dom/src/node/raster.rs`).
The window prepares one kind of smoothing instead of three (`vello-window`).
Workers collect their garbage when they are idle, and `JSON.parse` doesn't keep
the names it reads. Functions are compiled on their first call, and the text of
scripts takes one byte a letter where it can
(`boa/engine/src/bytecompiler/lazy.rs`, `boa/engine/src/spanned_source_text.rs`).

What's left, largest first:

- **Style sheets, about 19 MB.**
- **Methods, about 4 MB.** The methods of classes and object literals are still
  compiled when their script loads. They need the same placeholder as functions,
  read again with their class or object around them. Run with `CRUST_LAZY_CHECK=1`
  afterwards: it compiles each function both ways and prints any difference.
- **Workers.** Each worker has a script engine of its own, which is most of the
  difference on the `worker` page.
- **The graphics driver, about 60 MB on every page.** Most of a blank page's
  memory. On a first start after a new build the driver compiles its shaders
  again, and a blank page needs about 270 MB once.

A smaller gap found on the way: `import.meta.url` is empty in modules here
(`blitz/script/src/runtime/modules.rs`).

### 2. Make more kinds of scripts fast

The speed test is as fast as in Chromium, but it only covers five things. Others
are much slower here, and games need them most. Times for one step, in
nanoseconds:

| Step | Chromium | All-Rust |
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

`tools/compare/measure.py` measures both versions and `chart.py` draws the chart
in the README. Run both after a change that could make Crust faster or lighter,
and update the tables in the design notes with the new `docs/measurements.json`.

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
