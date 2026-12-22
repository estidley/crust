# Compare Crust with Chrome

`compare.py` opens test pages in Google Chrome and in Crust, one after the other,
and shows where their answers differ. The numbers in
[the design notes](../../docs/DESIGN.md) come from these pages.

You need Python 3.12 or newer, `psutil` (`pip install psutil`), Google Chrome, and a
release build of Crust:

```powershell
cd native
cargo build --release
cd ..
python tools/compare/compare.py features behave
```

Use `--only rust` or `--only chrome` to run just one, and `--rust PATH` or
`--chrome PATH` if they are somewhere else. Another browser built on Chromium
works in Chrome's place too.

| Page | What it checks |
|---|---|
| `features` | Whether the 27 page features exist. Most checks are shallow |
| `behave` | Requests, cookies, events and other everyday behavior |
| `lazy` | Functions that are compiled on their first call: their text, names, scopes, errors and `eval` |
| `shadow` | Shadow DOM |
| `canvas` | Canvas drawing, down to the pixel |
| `webgl` | WebGL 1 and 2: shapes, textures, framebuffers, errors and wrong calls |
| `idb` | IndexedDB |
| `formats` | How numbers, money, units and dates are written |
| `surface` | Every name that scripts can find. It lists what Crust lacks |
| `wasm` | WebAssembly |
| `worker` | Workers |
| `crypto` | Web Crypto (`crypto.subtle`): SHA, HMAC, AES-GCM, HKDF, PBKDF2, ECDSA, Ed25519, ECDH |
| `import_meta` | `import.meta.url` and `import.meta.resolve` in inline and imported ES modules |
| `dialogs` | Native `alert`, `confirm`, `prompt`, `navigator.permissions`, and `Notification` |
| `speed` | Five small script tests, in milliseconds |

## Measure

`measure.py` takes the numbers for the design notes, and
`chart.py` draws them:

```powershell
python tools/compare/measure.py
python tools/compare/chart.py
```

It opens the speed page 15 times in each browser, and five pages three times
each for memory: example.com, Hacker News, the Rust book, a GitHub page, and
`worker`. The browsers take turns. A start before the first round doesn't
count, because the first start after a build is always slower. Every round goes
into `docs/measurements.json`, and `chart.py` makes `assets/charts/`.

The window counts as open when it is on the screen with a title. Memory is the
private memory of all of a browser's processes, three seconds after a test page
reported, or 15 seconds after a site started loading. Sites change, so their
numbers drift over time.

Let nothing else run while it measures: a build in the background makes every
time longer. It takes about 15 minutes.

The pages of other people's sites, and the video clips used for testing, aren't
included.

## The heavier tests

`stress_suite.py` runs 15 heavier tests in Chrome, Brave and Crust, and
`render_dashboard.py` draws the charts in the README from
`docs/chrome_brave_crust_comparison.json`. Tests 11 and 12 need two 4K60 clips in
the folder that `CRUST_BENCH_ASSETS` names.
