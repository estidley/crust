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
| `shadow` | Shadow DOM |
| `canvas` | Canvas drawing, down to the pixel |
| `webgl` | WebGL 1 and 2: shapes, textures, framebuffers, errors and wrong calls |
| `idb` | IndexedDB |
| `wasm` | WebAssembly |
| `worker` | Workers |
| `speed` | Five small script tests, in milliseconds |

Let nothing else run while you measure speed, and run it a few times. The first
start after a build is always slower.

The pages of other people's sites, and the video clips used for testing, aren't
included.
