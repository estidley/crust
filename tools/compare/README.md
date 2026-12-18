# Compare the two versions

`compare.py` opens test pages in the Chromium version and the all-Rust version,
one after the other, and shows where their answers differ. The numbers in
[the design notes](../../docs/DESIGN.md#the-all-rust-version) come from these
pages.

You need Python 3.12 or newer, `psutil` (`pip install psutil`), and a release
build of each version:

```powershell
cargo xtask bundle --release
cd native
cargo build --release
cd ..
python tools/compare/compare.py features behave
```

Use `--only rust` or `--only chromium` to run just one, and `--rust PATH` or
`--chromium PATH` if your builds are somewhere else.

| Page | What it checks |
|---|---|
| `features` | Whether the 27 page features exist. Most checks are shallow |
| `behave` | Requests, cookies, events and other everyday behavior |
| `lazy` | Functions that are compiled on their first call: their text, names, scopes, errors and `eval` |
| `shadow` | Shadow DOM |
| `canvas` | Canvas drawing, down to the pixel |
| `webgl` | WebGL 1 and 2: shapes, textures, framebuffers, errors and wrong calls |
| `idb` | IndexedDB |
| `wasm` | WebAssembly |
| `worker` | Workers |
| `crypto` | Web Crypto (`crypto.subtle`): SHA, HMAC, AES-GCM, HKDF, PBKDF2, ECDSA, Ed25519, ECDH |
| `import_meta` | `import.meta.url` and `import.meta.resolve` in inline and imported ES modules |
| `dialogs` | Native `alert`, `confirm`, `prompt`, `navigator.permissions`, and `Notification` |
| `speed` | Five small script tests, in milliseconds |

## Measure

`measure.py` takes the numbers for the README and the design notes, and
`chart.py` draws them:

```powershell
python tools/compare/measure.py
python tools/compare/chart.py
```

It opens the speed page 15 times in each version, and five pages three times
each for memory: example.com, Hacker News, the Rust book, a GitHub page, and
`worker`. The versions take turns. A start before the first round doesn't
count, because the first start after a build is always slower. Every round goes
into `docs/measurements.json`, and `chart.py` makes `assets/charts/`.

The window counts as open when it is on the screen with a title. Memory is the
private memory of all of a version's processes, three seconds after a test page
reported, or 15 seconds after a site started loading. Sites change, so their
numbers drift over time.

Let nothing else run while it measures: a build in the background makes every
time longer. It takes about 15 minutes.

The pages of other people's sites, and the video clips used for testing, aren't
included.

## Compare against Chrome, Edge, and Opera

`compare_browsers.py` compares Crust against whichever of Chrome, Edge, and
Opera are installed (or paths passed via `--chrome`, `--edge`, `--opera`),
measuring start time, script speed, animation frame rate, private memory, and
idle CPU:

```powershell
python tools/compare/compare_browsers.py --rounds 5 --memory-rounds 3
```

Results are written to `docs/browser_comparison.json`.
