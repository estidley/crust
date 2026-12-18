# Third-Party Licenses

Crust builds on open-source engines, libraries, and Rust crates. Each
component remains under its own license. Regenerate this file with
`python tools/generate_licenses.py` after dependency updates.

## Core Engines and Bundled Components

| Component | Applies to | License / Notes |
|---|---|---|
| Chromium & Chromium Embedded Framework (CEF) | Chromium version (`crates/`) | BSD-3-Clause (keep `CREDITS.html` and `LICENSE.txt` with distributed bundles) |
| FFmpeg (`ffmpeg_branding="Chrome"`) | Custom CEF build | LGPL-2.1-or-later (obligations apply to public binary distribution; see `docs/MEDIA_CODECS.md`) |
| OpenH264 | Custom CEF build | BSD-2-Clause (source) |
| Widevine CDM | Optional runtime component | Proprietary Google component (downloaded at runtime; commercial VMP signing requires a Widevine agreement) |
| adblock-rust (`brave/adblock-rust`) | Both versions (`crates/blocker`) | MPL-2.0 |
| Blitz (`native/blitz` patched copy) | All-Rust version (`native/`) | MIT OR Apache-2.0 (license files kept in `native/blitz/`) |
| Boa (`native/boa` patched copy) | All-Rust version (`native/`) | Unlicense OR MIT (license files kept in `native/boa/`) |
| Vello / AnyRender (`native/vello-window`) | All-Rust version (`native/`) | MIT OR Apache-2.0 |
| Stylo (`stylo`) | All-Rust version (`native/`) | MPL-2.0 |
| Wasmtime (`wasmtime`) | All-Rust version (`native/`) | Apache-2.0 WITH LLVM-exception |
| Graviola (`graviola`, `rustls-graviola`) | All-Rust version (`native/`) | Apache-2.0 OR ISC OR MIT-0 |

## Chromium Version Crates (`Cargo.lock` — 204 external crates)

License breakdown:

- MIT OR Apache-2.0: 113
- MIT: 21
- Unicode-3.0: 18
- Apache-2.0 OR MIT: 15
- MPL-2.0: 5
- MIT/Apache-2.0: 5
- ISC: 3
- Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT: 3
- Unlicense OR MIT: 2
- Zlib: 2
- BSD-3-Clause: 2
- BSD-2-Clause OR Apache-2.0 OR MIT: 2
- 0BSD OR MIT OR Apache-2.0: 1
- ISC AND (Apache-2.0 OR ISC): 1
- ISC AND (Apache-2.0 OR ISC) AND Apache-2.0 AND MIT AND BSD-3-Clause AND (Apache-2.0 OR ISC OR MIT) AND (Apache-2.0 OR ISC OR MIT-0): 1
- CC0-1.0 OR MIT-0 OR Apache-2.0: 1
- BSD-2-Clause: 1
- Apache-2.0: 1
- bzip2-1.0.6: 1
- MIT OR Zlib OR Apache-2.0: 1
- MIT OR Apache-2.0 OR LGPL-2.1-or-later: 1
- Apache-2.0 AND ISC: 1
- Apache-2.0 OR ISC OR MIT: 1
- (MIT OR Apache-2.0) AND Unicode-3.0: 1
- CDLA-Permissive-2.0: 1

<details>
<summary>Full Chromium workspace crate list</summary>

| Crate | Version | License |
|---|---|---|
| `adblock` | `0.13.3` | MPL-2.0 |
| `addr` | `0.15.6` | MIT/Apache-2.0 |
| `adler2` | `2.0.1` | 0BSD OR MIT OR Apache-2.0 |
| `aho-corasick` | `1.1.5` | Unlicense OR MIT |
| `anstream` | `1.0.1` | MIT OR Apache-2.0 |
| `anstyle` | `1.0.15` | MIT OR Apache-2.0 |
| `anstyle-parse` | `1.0.1` | MIT OR Apache-2.0 |
| `anstyle-query` | `1.1.6` | MIT OR Apache-2.0 |
| `anstyle-wincon` | `3.0.12` | MIT OR Apache-2.0 |
| `anyhow` | `1.0.105` | MIT OR Apache-2.0 |
| `arrayvec` | `0.7.9` | MIT OR Apache-2.0 |
| `autocfg` | `1.5.2` | Apache-2.0 OR MIT |
| `aws-lc-rs` | `1.20.0` | ISC AND (Apache-2.0 OR ISC) |
| `aws-lc-sys` | `0.48.0` | ISC AND (Apache-2.0 OR ISC) AND Apache-2.0 AND MIT AND BSD-3-Clause AND (Apache-2.0 OR ISC OR MIT) AND (Apache-2.0 OR ISC OR MIT-0) |
| `base64` | `0.22.1` | MIT OR Apache-2.0 |
| `base64` | `0.23.1` | MIT OR Apache-2.0 |
| `bitflags` | `2.13.2` | MIT OR Apache-2.0 |
| `bumpalo` | `3.20.4` | MIT OR Apache-2.0 |
| `bytes` | `1.12.2` | MIT |
| `bzip2` | `0.6.1` | MIT OR Apache-2.0 |
| `cc` | `1.14.0` | MIT OR Apache-2.0 |
| `cef` | `158.1.1+158.0.7` | Apache-2.0 OR MIT |
| `cef-dll-sys` | `158.1.1+158.0.7` | Apache-2.0 OR MIT |
| `cfg-if` | `1.0.5` | MIT OR Apache-2.0 |
| `clap` | `4.6.10` | MIT OR Apache-2.0 |
| `clap_builder` | `4.6.10` | MIT OR Apache-2.0 |
| `clap_derive` | `4.6.9` | MIT OR Apache-2.0 |
| `clap_lex` | `1.1.2` | MIT OR Apache-2.0 |
| `cmake` | `0.1.58` | MIT OR Apache-2.0 |
| `colorchoice` | `1.0.6` | MIT OR Apache-2.0 |
| `console` | `0.16.8` | MIT |
| `cookie` | `0.18.4` | MIT OR Apache-2.0 |
| `cookie_store` | `0.22.1` | MIT OR Apache-2.0 |
| `crc32fast` | `1.5.6` | MIT OR Apache-2.0 |
| `cssparser` | `0.35.0` | MPL-2.0 |
| `cssparser-macros` | `0.6.1` | MPL-2.0 |
| `debug-ignore` | `1.0.5` | MIT OR Apache-2.0 |
| `deranged` | `0.5.9` | MIT OR Apache-2.0 |
| `derive_more` | `2.1.1` | MIT |
| `derive_more-impl` | `2.1.1` | MIT |
| `displaydoc` | `0.2.7` | MIT OR Apache-2.0 |
| `document-features` | `0.2.12` | MIT OR Apache-2.0 |
| `download-cef` | `3.0.1` | Apache-2.0 OR MIT |
| `dtoa` | `1.0.11` | MIT OR Apache-2.0 |
| `dtoa-short` | `0.3.5` | MPL-2.0 |
| `dunce` | `1.0.5` | CC0-1.0 OR MIT-0 OR Apache-2.0 |
| `editpe` | `0.2.4` | BSD-2-Clause |
| `either` | `1.19.0` | MIT OR Apache-2.0 |
| `encode_unicode` | `1.0.0` | Apache-2.0 OR MIT |
| `equivalent` | `1.0.3` | Apache-2.0 OR MIT |
| `errno` | `0.3.15` | MIT OR Apache-2.0 |
| `filetime` | `0.2.30` | MIT/Apache-2.0 |
| `find-msvc-tools` | `0.1.18` | MIT OR Apache-2.0 |
| `flatbuffers` | `25.12.19` | Apache-2.0 |
| `flate2` | `1.1.11` | MIT OR Apache-2.0 |
| `foldhash` | `0.2.0` | Zlib |
| `form_urlencoded` | `1.2.3` | MIT OR Apache-2.0 |
| `fs-err` | `3.3.2` | MIT OR Apache-2.0 |
| `futures-core` | `0.3.34` | MIT OR Apache-2.0 |
| `futures-task` | `0.3.34` | MIT OR Apache-2.0 |
| `futures-util` | `0.3.34` | MIT OR Apache-2.0 |
| `getrandom` | `0.2.17` | MIT OR Apache-2.0 |
| `getrandom` | `0.4.4` | MIT OR Apache-2.0 |
| `hashbrown` | `0.17.2` | MIT OR Apache-2.0 |
| `heck` | `0.5.0` | MIT OR Apache-2.0 |
| `http` | `1.6.0` | MIT OR Apache-2.0 |
| `httparse` | `1.10.1` | MIT OR Apache-2.0 |
| `icu_collections` | `2.4.0` | Unicode-3.0 |
| `icu_locale_core` | `2.4.0` | Unicode-3.0 |
| `icu_normalizer` | `2.4.0` | Unicode-3.0 |
| `icu_normalizer_data` | `2.4.0` | Unicode-3.0 |
| `icu_properties` | `2.4.0` | Unicode-3.0 |
| `icu_properties_data` | `2.4.0` | Unicode-3.0 |
| `icu_provider` | `2.4.0` | Unicode-3.0 |
| `idna` | `1.1.0` | MIT OR Apache-2.0 |
| `idna_adapter` | `1.2.2` | Apache-2.0 OR MIT |
| `indexmap` | `2.15.0` | Apache-2.0 OR MIT |
| `indicatif` | `0.18.6` | MIT |
| `is_terminal_polyfill` | `1.70.2` | MIT OR Apache-2.0 |
| `itertools` | `0.14.0` | MIT OR Apache-2.0 |
| `itoa` | `1.0.19` | MIT OR Apache-2.0 |
| `jobserver` | `0.1.36` | MIT OR Apache-2.0 |
| `js-sys` | `0.3.107` | MIT OR Apache-2.0 |
| `libbz2-rs-sys` | `0.2.8` | bzip2-1.0.6 |
| `libc` | `0.2.191` | MIT OR Apache-2.0 |
| `libloading` | `0.9.1` | ISC |
| `linux-raw-sys` | `0.12.1` | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT |
| `litemap` | `0.8.3` | Unicode-3.0 |
| `litrs` | `1.1.0` | MIT OR Apache-2.0 |
| `log` | `0.4.35` | MIT OR Apache-2.0 |
| `memchr` | `2.8.4` | Unlicense OR MIT |
| `miniz_oxide` | `0.9.1` | MIT OR Zlib OR Apache-2.0 |
| `new_debug_unreachable` | `1.0.6` | MIT |
| `num-conv` | `0.2.2` | MIT OR Apache-2.0 |
| `objc2` | `0.6.5` | MIT |
| `objc2-encode` | `4.1.0` | MIT |
| `once_cell` | `1.21.4` | MIT OR Apache-2.0 |
| `once_cell_polyfill` | `1.70.2` | MIT OR Apache-2.0 |
| `percent-encoding` | `2.3.2` | MIT OR Apache-2.0 |
| `phf` | `0.11.3` | MIT |
| `phf_codegen` | `0.11.3` | MIT |
| `phf_generator` | `0.11.3` | MIT |
| `phf_macros` | `0.11.3` | MIT |
| `phf_shared` | `0.11.3` | MIT |
| `pin-project-lite` | `0.2.19` | Apache-2.0 OR MIT |
| `pkg-config` | `0.3.34` | MIT OR Apache-2.0 |
| `portable-atomic` | `1.15.0` | Apache-2.0 OR MIT |
| `potential_utf` | `0.1.6` | Unicode-3.0 |
| `powerfmt` | `0.2.1` | MIT OR Apache-2.0 |
| `precomputed-hash` | `0.1.1` | MIT |
| `proc-macro2` | `1.0.107` | MIT OR Apache-2.0 |
| `psl` | `2.1.280` | MIT/Apache-2.0 |
| `psl-types` | `2.0.11` | MIT/Apache-2.0 |
| `quote` | `1.0.47` | MIT OR Apache-2.0 |
| `r-efi` | `7.2.0` | MIT OR Apache-2.0 OR LGPL-2.1-or-later |
| `rand` | `0.8.8` | MIT OR Apache-2.0 |
| `rand_core` | `0.6.4` | MIT OR Apache-2.0 |
| `regex` | `1.13.2` | MIT OR Apache-2.0 |
| `regex-automata` | `0.4.19` | MIT OR Apache-2.0 |
| `regex-syntax` | `0.8.12` | MIT OR Apache-2.0 |
| `ring` | `0.17.14` | Apache-2.0 AND ISC |
| `rustc-hash` | `2.1.5` | Apache-2.0 OR MIT |
| `rustc_version` | `0.4.1` | MIT OR Apache-2.0 |
| `rustix` | `1.1.6` | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT |
| `rustls` | `0.23.49` | Apache-2.0 OR ISC OR MIT |
| `rustls-pki-types` | `1.16.0` | MIT OR Apache-2.0 |
| `rustls-webpki` | `0.103.17` | ISC |
| `rustversion` | `1.0.23` | MIT OR Apache-2.0 |
| `seahash` | `4.1.0` | MIT |
| `selectors` | `0.32.0` | MPL-2.0 |
| `semver` | `1.0.28` | MIT OR Apache-2.0 |
| `serde` | `1.0.230` | MIT OR Apache-2.0 |
| `serde_core` | `1.0.230` | MIT OR Apache-2.0 |
| `serde_derive` | `1.0.230` | MIT OR Apache-2.0 |
| `serde_json` | `1.0.157` | MIT OR Apache-2.0 |
| `servo_arc` | `0.4.3` | MIT OR Apache-2.0 |
| `sha1_smol` | `1.0.1` | BSD-3-Clause |
| `shlex` | `2.0.1` | MIT OR Apache-2.0 |
| `simd-adler32` | `0.3.10` | MIT |
| `siphasher` | `1.0.5` | MIT OR Apache-2.0 |
| `slab` | `0.4.12` | MIT |
| `smallvec` | `1.16.6` | MIT OR Apache-2.0 |
| `stable_deref_trait` | `1.2.1` | MIT OR Apache-2.0 |
| `strsim` | `0.11.1` | MIT |
| `subtle` | `2.6.1` | BSD-3-Clause |
| `syn` | `2.0.119` | MIT OR Apache-2.0 |
| `syn` | `3.0.10` | MIT OR Apache-2.0 |
| `synstructure` | `0.14.0` | MIT |
| `tar` | `0.4.47` | MIT OR Apache-2.0 |
| `thiserror` | `1.0.69` | MIT OR Apache-2.0 |
| `thiserror` | `2.0.21` | MIT OR Apache-2.0 |
| `thiserror-impl` | `1.0.69` | MIT OR Apache-2.0 |
| `thiserror-impl` | `2.0.21` | MIT OR Apache-2.0 |
| `time` | `0.3.55` | MIT OR Apache-2.0 |
| `time-core` | `0.1.9` | MIT OR Apache-2.0 |
| `time-macros` | `0.2.32` | MIT OR Apache-2.0 |
| `tinystr` | `0.8.5` | Unicode-3.0 |
| `unicode-ident` | `1.0.27` | (MIT OR Apache-2.0) AND Unicode-3.0 |
| `unicode-width` | `0.2.3` | MIT OR Apache-2.0 |
| `unit-prefix` | `0.5.2` | MIT |
| `untrusted` | `0.9.0` | ISC |
| `ureq` | `3.6.0` | MIT OR Apache-2.0 |
| `ureq-proto` | `0.7.2` | MIT OR Apache-2.0 |
| `url` | `2.5.9` | MIT OR Apache-2.0 |
| `utf8-zero` | `0.8.1` | MIT OR Apache-2.0 |
| `utf8_iter` | `1.1.0` | Apache-2.0 OR MIT |
| `utf8parse` | `0.2.2` | Apache-2.0 OR MIT |
| `utf_types` | `1.0.0` | Apache-2.0 OR MIT |
| `version_check` | `0.9.5` | MIT/Apache-2.0 |
| `wasi` | `0.11.1+wasi-snapshot-preview1` | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT |
| `wasm-bindgen` | `0.2.130` | MIT OR Apache-2.0 |
| `wasm-bindgen-macro` | `0.2.130` | MIT OR Apache-2.0 |
| `wasm-bindgen-macro-support` | `0.2.130` | MIT OR Apache-2.0 |
| `wasm-bindgen-shared` | `0.2.130` | MIT OR Apache-2.0 |
| `web-time` | `1.1.0` | MIT OR Apache-2.0 |
| `webpki-roots` | `1.0.12` | CDLA-Permissive-2.0 |
| `windows-link` | `0.101.0` | MIT OR Apache-2.0 |
| `windows-link` | `0.2.1` | MIT OR Apache-2.0 |
| `windows-sys` | `0.101.0` | MIT OR Apache-2.0 |
| `windows-sys` | `0.52.0` | MIT OR Apache-2.0 |
| `windows-sys` | `0.61.2` | MIT OR Apache-2.0 |
| `windows-targets` | `0.52.6` | MIT OR Apache-2.0 |
| `windows_aarch64_gnullvm` | `0.52.6` | MIT OR Apache-2.0 |
| `windows_aarch64_msvc` | `0.52.6` | MIT OR Apache-2.0 |
| `windows_i686_gnu` | `0.52.6` | MIT OR Apache-2.0 |
| `windows_i686_gnullvm` | `0.52.6` | MIT OR Apache-2.0 |
| `windows_i686_msvc` | `0.52.6` | MIT OR Apache-2.0 |
| `windows_x86_64_gnu` | `0.52.6` | MIT OR Apache-2.0 |
| `windows_x86_64_gnullvm` | `0.52.6` | MIT OR Apache-2.0 |
| `windows_x86_64_msvc` | `0.52.6` | MIT OR Apache-2.0 |
| `writeable` | `0.6.4` | Unicode-3.0 |
| `xattr` | `1.7.0` | MIT OR Apache-2.0 |
| `yoke` | `0.8.4` | Unicode-3.0 |
| `yoke-derive` | `0.8.4` | Unicode-3.0 |
| `zerocopy` | `0.8.66` | BSD-2-Clause OR Apache-2.0 OR MIT |
| `zerocopy-derive` | `0.8.66` | BSD-2-Clause OR Apache-2.0 OR MIT |
| `zerofrom` | `0.1.8` | Unicode-3.0 |
| `zerofrom-derive` | `0.1.8` | Unicode-3.0 |
| `zeroize` | `1.9.2` | Apache-2.0 OR MIT |
| `zerotrie` | `0.2.5` | Unicode-3.0 |
| `zerovec` | `0.11.9` | Unicode-3.0 |
| `zerovec-derive` | `0.11.7` | Unicode-3.0 |
| `zlib-rs` | `0.6.10` | Zlib |
| `zmij` | `1.0.23` | MIT |

</details>

## All-Rust Version Crates (`native/Cargo.lock` — 740 external crates)

License breakdown:

- MIT OR Apache-2.0: 335
- MIT: 117
- Apache-2.0 OR MIT: 58
- Unicode-3.0: 40
- Apache-2.0 WITH LLVM-exception: 29
- Apache-2.0: 23
- MIT/Apache-2.0: 23
- MPL-2.0: 18
- Zlib OR Apache-2.0 OR MIT: 15
- Unlicense OR MIT: 13
- Zlib: 8
- MIT OR Apache-2.0 OR Zlib: 7
- Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT: 6
- BSD-3-Clause: 5
- ISC: 4
- See upstream repository: 4
- Apache-2.0/MIT: 3
- Apache-2.0 OR ISC OR MIT: 3
- Apache-2.0 OR ISC OR MIT-0: 2
- MIT OR Zlib OR Apache-2.0: 2
- BSD-3-Clause OR Apache-2.0: 2
- BSD-3-Clause OR MIT OR Apache-2.0: 2
- Apache-2.0 OR BSL-1.0: 2
- Unlicense/MIT: 2
- BSD-2-Clause OR Apache-2.0 OR MIT: 2
- 0BSD OR MIT OR Apache-2.0: 1
- BSD-2-Clause: 1
- BSD-3-Clause AND MIT: 1
- BSD-3-Clause/MIT: 1
- Apache-2.0 AND MIT: 1
- CC0-1.0 OR MIT-0 OR Apache-2.0: 1
- (Apache-2.0 OR MIT) AND BSD-3-Clause: 1
- Apache-2.0 / MIT: 1
- CC0-1.0: 1
- BSD-2-Clause OR MIT OR Apache-2.0: 1
- MIT OR Apache-2.0 OR LGPL-2.1-or-later: 1
- Apache-2.0 AND ISC: 1
- (MIT OR Apache-2.0) AND Unicode-3.0: 1
- CDLA-Permissive-2.0: 1
- BSL-1.0: 1

<details>
<summary>Full All-Rust workspace crate list</summary>

| Crate | Version | License |
|---|---|---|
| `ab_glyph` | `0.2.33` | Apache-2.0 |
| `ab_glyph_rasterizer` | `0.1.10` | Apache-2.0 |
| `accesskit` | `0.25.2` | MIT OR Apache-2.0 |
| `adblock` | `0.13.3` | MPL-2.0 |
| `addr` | `0.15.6` | MIT/Apache-2.0 |
| `addr2line` | `0.26.1` | Apache-2.0 OR MIT |
| `adler2` | `2.0.1` | 0BSD OR MIT OR Apache-2.0 |
| `aho-corasick` | `1.1.5` | Unlicense OR MIT |
| `aligned-vec` | `0.6.4` | MIT |
| `alloc-no-stdlib` | `3.0.0` | BSD-3-Clause |
| `alloc-stdlib` | `0.3.0` | BSD-3-Clause |
| `allocator-api2` | `0.2.22` | MIT OR Apache-2.0 |
| `android-activity` | `0.6.1` | MIT OR Apache-2.0 |
| `android-properties` | `0.2.2` | MIT |
| `android_system_properties` | `0.1.7` | MIT OR Apache-2.0 |
| `anyhow` | `1.0.105` | MIT OR Apache-2.0 |
| `anyrender` | `0.16.0` | MIT OR Apache-2.0 |
| `anyrender_svg` | `0.17.0` | MIT OR Apache-2.0 |
| `anyrender_vello_cpu` | `0.20.0` | MIT OR Apache-2.0 |
| `app_units` | `0.7.8` | MPL-2.0 |
| `arbitrary` | `1.5.0` | MIT OR Apache-2.0 |
| `arrayref` | `0.3.9` | BSD-2-Clause |
| `arrayvec` | `0.7.9` | MIT OR Apache-2.0 |
| `as-raw-xcb-connection` | `1.0.1` | MIT OR Apache-2.0 |
| `ash` | `0.38.0+1.3.281` | MIT OR Apache-2.0 |
| `async-channel` | `2.5.0` | Apache-2.0 OR MIT |
| `async-compression` | `0.4.54` | MIT OR Apache-2.0 |
| `async-trait` | `0.1.92` | MIT OR Apache-2.0 |
| `atomic-waker` | `1.1.2` | Apache-2.0 OR MIT |
| `atomic_refcell` | `0.1.14` | Apache-2.0 OR MIT |
| `autocfg` | `1.5.2` | Apache-2.0 OR MIT |
| `base64` | `0.22.1` | MIT OR Apache-2.0 |
| `base64` | `0.23.1` | MIT OR Apache-2.0 |
| `bit-set` | `0.10.0` | Apache-2.0 OR MIT |
| `bit-set` | `0.9.1` | Apache-2.0 OR MIT |
| `bit-vec` | `0.9.1` | Apache-2.0 OR MIT |
| `bitflags` | `1.3.2` | MIT/Apache-2.0 |
| `bitflags` | `2.13.2` | MIT OR Apache-2.0 |
| `blitz-html` | `0.3.0-beta.7` | MIT OR Apache-2.0 |
| `blitz-shell` | `0.3.0-beta.7` | MIT OR Apache-2.0 |
| `blitz-traits` | `0.3.0-beta.7` | MIT OR Apache-2.0 |
| `block-buffer` | `0.10.4` | MIT OR Apache-2.0 |
| `block2` | `0.6.2` | MIT |
| `boa_icu_provider` | `0.22.0` | Unlicense OR MIT |
| `boa_interner` | `0.22.0` | Unlicense OR MIT |
| `boa_macros` | `0.22.0` | Unlicense OR MIT |
| `boa_runtime` | `0.22.0` | Unlicense OR MIT |
| `boa_wintertc` | `0.22.0` | Unlicense OR MIT |
| `borsh` | `1.9.0` | MIT OR Apache-2.0 |
| `brotli` | `9.1.6` | BSD-3-Clause AND MIT |
| `brotli-decompressor` | `6.4.2` | BSD-3-Clause/MIT |
| `bumpalo` | `3.20.4` | MIT OR Apache-2.0 |
| `bytemuck` | `1.25.2` | Zlib OR Apache-2.0 OR MIT |
| `bytemuck_derive` | `1.12.1` | Zlib OR Apache-2.0 OR MIT |
| `byteorder` | `1.5.1` | Unlicense OR MIT |
| `byteorder-lite` | `0.1.0` | Unlicense OR MIT |
| `bytes` | `1.12.2` | MIT |
| `calendrical_calculations` | `0.2.4` | Apache-2.0 |
| `calloop` | `0.14.5` | MIT |
| `calloop-wayland-source` | `0.4.2` | MIT |
| `cc` | `1.14.0` | MIT OR Apache-2.0 |
| `cesu8` | `1.1.0` | Apache-2.0/MIT |
| `cfb` | `0.7.3` | MIT |
| `cfg-if` | `1.0.5` | MIT OR Apache-2.0 |
| `cfg_aliases` | `0.2.2` | MIT |
| `chacha20` | `0.10.2` | MIT OR Apache-2.0 |
| `cobs` | `0.3.0` | MIT OR Apache-2.0 |
| `codespan-reporting` | `0.13.1` | Apache-2.0 |
| `color` | `0.3.3` | Apache-2.0 OR MIT |
| `color_quant` | `1.1.0` | MIT |
| `combine` | `4.6.10` | MIT |
| `comfy-table` | `8.0.1` | MIT |
| `compression-codecs` | `0.4.49` | MIT OR Apache-2.0 |
| `compression-core` | `0.4.34` | MIT OR Apache-2.0 |
| `concurrent-queue` | `2.5.0` | Apache-2.0 OR MIT |
| `const-array-vec` | `0.8.0-alpha.4` | MIT OR Apache-2.0 |
| `const-serialize` | `0.8.0-alpha.4` | MIT OR Apache-2.0 |
| `const-serialize-macro` | `0.8.0-alpha.4` | MIT OR Apache-2.0 |
| `const_format` | `0.2.37` | Zlib |
| `const_format_proc_macros` | `0.2.37` | Zlib |
| `convert_case` | `0.12.0` | MIT |
| `cookie` | `0.18.4` | MIT OR Apache-2.0 |
| `cookie_store` | `0.22.1` | MIT OR Apache-2.0 |
| `core-foundation` | `0.10.1` | MIT OR Apache-2.0 |
| `core-foundation-sys` | `0.8.7` | MIT OR Apache-2.0 |
| `core_detect` | `1.0.0` | MIT/Apache-2.0 |
| `core_maths` | `0.1.1` | MIT |
| `cow-utils` | `0.1.3` | MIT |
| `cpp_demangle` | `0.5.1` | MIT OR Apache-2.0 |
| `cpufeatures` | `0.2.17` | MIT OR Apache-2.0 |
| `cpufeatures` | `0.3.2` | MIT OR Apache-2.0 |
| `cranelift-assembler-x64` | `0.138.1` | Apache-2.0 WITH LLVM-exception |
| `cranelift-assembler-x64-meta` | `0.138.1` | Apache-2.0 WITH LLVM-exception |
| `cranelift-bforest` | `0.138.1` | Apache-2.0 WITH LLVM-exception |
| `cranelift-bitset` | `0.138.1` | Apache-2.0 WITH LLVM-exception |
| `cranelift-codegen` | `0.138.1` | Apache-2.0 WITH LLVM-exception |
| `cranelift-codegen-meta` | `0.138.1` | Apache-2.0 WITH LLVM-exception |
| `cranelift-codegen-shared` | `0.138.1` | Apache-2.0 WITH LLVM-exception |
| `cranelift-control` | `0.138.1` | Apache-2.0 WITH LLVM-exception |
| `cranelift-entity` | `0.138.1` | Apache-2.0 WITH LLVM-exception |
| `cranelift-frontend` | `0.138.1` | Apache-2.0 WITH LLVM-exception |
| `cranelift-isle` | `0.138.1` | Apache-2.0 WITH LLVM-exception |
| `cranelift-jit` | `0.138.1` | Apache-2.0 WITH LLVM-exception |
| `cranelift-module` | `0.138.1` | Apache-2.0 WITH LLVM-exception |
| `cranelift-native` | `0.138.1` | Apache-2.0 WITH LLVM-exception |
| `cranelift-srcgen` | `0.138.1` | Apache-2.0 WITH LLVM-exception |
| `crc32fast` | `1.5.6` | MIT OR Apache-2.0 |
| `critical-section` | `1.2.0` | MIT OR Apache-2.0 |
| `crossbeam-deque` | `0.8.8` | MIT OR Apache-2.0 |
| `crossbeam-epoch` | `0.9.21` | MIT OR Apache-2.0 |
| `crossbeam-utils` | `0.8.23` | MIT OR Apache-2.0 |
| `crunchy` | `0.2.4` | MIT |
| `crypto-common` | `0.1.7` | MIT OR Apache-2.0 |
| `cssparser` | `0.35.0` | MPL-2.0 |
| `cssparser` | `0.38.0` | MPL-2.0 |
| `cssparser-macros` | `0.6.1` | MPL-2.0 |
| `cssparser-macros` | `0.7.1` | MPL-2.0 |
| `cursor-icon` | `1.2.0` | MIT OR Apache-2.0 OR Zlib |
| `darling` | `0.20.11` | MIT |
| `darling` | `0.21.3` | MIT |
| `darling_core` | `0.20.11` | MIT |
| `darling_core` | `0.21.3` | MIT |
| `darling_macro` | `0.20.11` | MIT |
| `darling_macro` | `0.21.3` | MIT |
| `dashmap` | `6.2.1` | MIT |
| `data-encoding` | `2.11.1` | MIT |
| `data-url` | `0.3.2` | MIT OR Apache-2.0 |
| `databake` | `0.2.1` | Unicode-3.0 |
| `databake-derive` | `0.2.2` | Unicode-3.0 |
| `debug_timer` | `0.1.3` | MIT OR Apache-2.0 |
| `debug_timer` | `0.1.3` | MIT OR Apache-2.0 |
| `deranged` | `0.5.9` | MIT OR Apache-2.0 |
| `derive_more` | `2.1.1` | MIT |
| `derive_more-impl` | `2.1.1` | MIT |
| `digest` | `0.10.7` | MIT OR Apache-2.0 |
| `dioxus-asset-resolver` | `0.8.0-alpha.4` | MIT OR Apache-2.0 |
| `dioxus-cli-config` | `0.8.0-alpha.4` | MIT OR Apache-2.0 |
| `dioxus-document` | `0.8.0-alpha.4` | MIT OR Apache-2.0 |
| `dioxus-history` | `0.8.0-alpha.4` | MIT OR Apache-2.0 |
| `dioxus-hooks` | `0.8.0-alpha.4` | MIT OR Apache-2.0 |
| `dioxus-html` | `0.8.0-alpha.4` | MIT OR Apache-2.0 |
| `dioxus-html-internal-macro` | `0.8.0-alpha.4` | MIT OR Apache-2.0 |
| `dioxus-native` | `0.7.0` | MIT OR Apache-2.0 |
| `dioxus-native-dom` | `0.7.0` | MIT OR Apache-2.0 |
| `dioxus-rsx` | `0.8.0-alpha.4` | MIT OR Apache-2.0 |
| `dioxus-signals` | `0.8.0-alpha.4` | MIT OR Apache-2.0 |
| `dioxus-stores` | `0.8.0-alpha.4` | MIT OR Apache-2.0 |
| `dioxus-stores-macro` | `0.8.0-alpha.4` | MIT OR Apache-2.0 |
| `dioxus-vdom` | `0.8.0-alpha.4` | MIT OR Apache-2.0 |
| `dioxus-vdom-macro` | `0.8.0-alpha.4` | MIT OR Apache-2.0 |
| `dioxus-vdom-template` | `0.8.0-alpha.4` | MIT OR Apache-2.0 |
| `dispatch2` | `0.3.1` | Zlib OR Apache-2.0 OR MIT |
| `displaydoc` | `0.2.7` | MIT OR Apache-2.0 |
| `dlib` | `0.5.3` | MIT |
| `document-features` | `0.2.12` | MIT OR Apache-2.0 |
| `downcast-rs` | `1.2.1` | MIT/Apache-2.0 |
| `dpi` | `0.1.2` | Apache-2.0 AND MIT |
| `dtoa` | `1.0.11` | MIT OR Apache-2.0 |
| `dtoa-short` | `0.3.5` | MPL-2.0 |
| `dunce` | `1.0.5` | CC0-1.0 OR MIT-0 OR Apache-2.0 |
| `dx-env` | `0.8.0-alpha.4` | MIT OR Apache-2.0 |
| `dynify` | `0.1.2` | MIT OR Apache-2.0 |
| `dynify-macros` | `0.1.2` | MIT OR Apache-2.0 |
| `either` | `1.19.0` | MIT OR Apache-2.0 |
| `embedded-io` | `0.4.0` | MIT OR Apache-2.0 |
| `embedded-io` | `0.6.1` | MIT OR Apache-2.0 |
| `encoding_rs` | `0.8.44` | (Apache-2.0 OR MIT) AND BSD-3-Clause |
| `enumset` | `1.1.15` | MIT/Apache-2.0 |
| `enumset_derive` | `0.15.1` | MIT/Apache-2.0 |
| `equator` | `0.4.2` | MIT |
| `equator-macro` | `0.4.2` | MIT |
| `equivalent` | `1.0.3` | Apache-2.0 OR MIT |
| `erased-serde` | `0.4.12` | MIT OR Apache-2.0 |
| `errno` | `0.3.15` | MIT OR Apache-2.0 |
| `etagere` | `0.3.1` | MIT OR Apache-2.0 |
| `euclid` | `0.22.14` | MIT OR Apache-2.0 |
| `event-listener` | `5.4.2` | Apache-2.0 OR MIT |
| `event-listener-strategy` | `0.5.4` | Apache-2.0 OR MIT |
| `fast-float2` | `0.2.4` | MIT OR Apache-2.0 |
| `fastrand` | `2.5.0` | Apache-2.0 OR MIT |
| `fdeflate` | `0.3.7` | MIT OR Apache-2.0 |
| `fearless_simd` | `1.3.0` | Apache-2.0 OR MIT |
| `fearless_simd_macros` | `0.1.0` | Apache-2.0 OR MIT |
| `filtra` | `0.1.1` | Apache-2.0 OR MIT |
| `filtra_core` | `0.1.1` | Apache-2.0 OR MIT |
| `filtra_kernels` | `0.1.1` | Apache-2.0 OR MIT |
| `filtra_types` | `0.1.1` | Apache-2.0 OR MIT |
| `find-msvc-tools` | `0.1.18` | MIT OR Apache-2.0 |
| `fixed_decimal` | `0.7.3` | Unicode-3.0 |
| `fixedbitset` | `0.5.9` | MIT OR Apache-2.0 |
| `flatbuffers` | `25.12.19` | Apache-2.0 |
| `flate2` | `1.1.11` | MIT OR Apache-2.0 |
| `float-cmp` | `0.9.0` | MIT |
| `float16` | `0.1.7` | MIT OR Apache-2.0 |
| `fnv` | `1.0.7` | Apache-2.0 / MIT |
| `foldhash` | `0.1.5` | Zlib |
| `foldhash` | `0.2.0` | Zlib |
| `font-types` | `0.12.7` | MIT OR Apache-2.0 |
| `fontique` | `0.14.0` | Apache-2.0 OR MIT |
| `form_urlencoded` | `1.2.3` | MIT OR Apache-2.0 |
| `futures` | `0.3.34` | MIT OR Apache-2.0 |
| `futures-channel` | `0.3.34` | MIT OR Apache-2.0 |
| `futures-concurrency` | `7.7.1` | MIT OR Apache-2.0 |
| `futures-core` | `0.3.34` | MIT OR Apache-2.0 |
| `futures-executor` | `0.3.34` | MIT OR Apache-2.0 |
| `futures-intrusive` | `0.5.0` | MIT OR Apache-2.0 |
| `futures-io` | `0.3.34` | MIT OR Apache-2.0 |
| `futures-lite` | `2.7.0` | Apache-2.0 OR MIT |
| `futures-macro` | `0.3.34` | MIT OR Apache-2.0 |
| `futures-sink` | `0.3.34` | MIT OR Apache-2.0 |
| `futures-task` | `0.3.34` | MIT OR Apache-2.0 |
| `futures-util` | `0.3.34` | MIT OR Apache-2.0 |
| `generational-box` | `0.8.0-alpha.4` | MIT OR Apache-2.0 |
| `generic-array` | `0.14.7` | MIT |
| `gethostname` | `1.1.0` | Apache-2.0 |
| `getrandom` | `0.2.17` | MIT OR Apache-2.0 |
| `getrandom` | `0.3.4` | MIT OR Apache-2.0 |
| `getrandom` | `0.4.4` | MIT OR Apache-2.0 |
| `gif` | `0.14.2` | MIT OR Apache-2.0 |
| `gimli` | `0.33.0` | MIT OR Apache-2.0 |
| `gl_generator` | `0.14.0` | Apache-2.0 |
| `glifo` | `0.6.0` | Apache-2.0 OR MIT |
| `glow` | `0.17.0` | MIT OR Apache-2.0 OR Zlib |
| `glutin_wgl_sys` | `0.6.1` | Apache-2.0 |
| `gpu-allocator` | `0.28.0` | MIT OR Apache-2.0 |
| `gpu-descriptor` | `0.3.2` | MIT OR Apache-2.0 |
| `gpu-descriptor-types` | `0.2.0` | MIT OR Apache-2.0 |
| `graviola` | `0.4.6` | Apache-2.0 OR ISC OR MIT-0 |
| `guillotiere` | `0.7.0` | MIT/Apache-2.0 |
| `h2` | `0.4.21` | MIT |
| `half` | `2.7.1` | MIT OR Apache-2.0 |
| `harfrust` | `0.16.2` | MIT |
| `hashbrown` | `0.14.5` | MIT OR Apache-2.0 |
| `hashbrown` | `0.15.5` | MIT OR Apache-2.0 |
| `hashbrown` | `0.16.1` | MIT OR Apache-2.0 |
| `hashbrown` | `0.17.2` | MIT OR Apache-2.0 |
| `heck` | `0.5.0` | MIT OR Apache-2.0 |
| `hermit-abi` | `0.5.3` | MIT OR Apache-2.0 |
| `hexf-parse` | `0.2.1` | CC0-1.0 |
| `html-escape` | `0.2.15` | MIT |
| `html5ever` | `0.40.1` | MIT OR Apache-2.0 |
| `http` | `1.6.0` | MIT OR Apache-2.0 |
| `http-body` | `1.1.0` | MIT |
| `http-body-util` | `0.1.5` | MIT |
| `httparse` | `1.10.1` | MIT OR Apache-2.0 |
| `hyper` | `1.13.1` | MIT |
| `hyper-rustls` | `0.27.11` | Apache-2.0 OR ISC OR MIT |
| `hyper-util` | `0.1.22` | MIT |
| `icu_calendar` | `2.4.0` | Unicode-3.0 |
| `icu_calendar_data` | `2.4.0` | Unicode-3.0 |
| `icu_casemap` | `2.4.0` | Unicode-3.0 |
| `icu_casemap_data` | `2.4.0` | Unicode-3.0 |
| `icu_collator` | `2.4.1` | Unicode-3.0 |
| `icu_collections` | `2.4.0` | Unicode-3.0 |
| `icu_datetime` | `2.4.0` | Unicode-3.0 |
| `icu_decimal` | `2.4.0` | Unicode-3.0 |
| `icu_list` | `2.4.0` | Unicode-3.0 |
| `icu_locale` | `2.4.0` | Unicode-3.0 |
| `icu_locale_core` | `2.4.0` | Unicode-3.0 |
| `icu_locale_fallback` | `2.4.0` | Unicode-3.0 |
| `icu_locale_fallback_data` | `2.4.0` | Unicode-3.0 |
| `icu_normalizer` | `2.4.0` | Unicode-3.0 |
| `icu_normalizer_data` | `2.4.0` | Unicode-3.0 |
| `icu_pattern` | `0.5.1` | Unicode-3.0 |
| `icu_plurals` | `2.4.0` | Unicode-3.0 |
| `icu_properties` | `2.4.0` | Unicode-3.0 |
| `icu_properties_data` | `2.4.0` | Unicode-3.0 |
| `icu_provider` | `2.4.0` | Unicode-3.0 |
| `icu_provider_adapters` | `2.4.0` | Unicode-3.0 |
| `icu_provider_blob` | `2.4.0` | Unicode-3.0 |
| `icu_segmenter` | `2.4.0` | Unicode-3.0 |
| `icu_segmenter_data` | `2.4.0` | Unicode-3.0 |
| `icu_time` | `2.4.0` | Unicode-3.0 |
| `ident_case` | `1.0.1` | MIT/Apache-2.0 |
| `idna` | `1.1.0` | MIT OR Apache-2.0 |
| `idna_adapter` | `1.2.2` | Apache-2.0 OR MIT |
| `image` | `0.25.10` | MIT OR Apache-2.0 |
| `image-webp` | `0.2.5` | MIT OR Apache-2.0 |
| `image_filters_types` | `0.1.0` | MIT OR Apache-2.0 |
| `imagesize` | `0.15.0` | MIT |
| `indexmap` | `2.15.0` | Apache-2.0 OR MIT |
| `infer` | `0.19.0` | MIT |
| `intrusive-collections` | `0.10.3` | MIT OR Apache-2.0 |
| `ipnet` | `2.12.3` | MIT OR Apache-2.0 |
| `itertools` | `0.14.0` | MIT OR Apache-2.0 |
| `itertools` | `0.15.0` | MIT OR Apache-2.0 |
| `itoa` | `1.0.19` | MIT OR Apache-2.0 |
| `ixdtf` | `0.6.7` | Unicode-3.0 |
| `jni` | `0.21.1` | MIT/Apache-2.0 |
| `jni` | `0.22.5` | MIT OR Apache-2.0 |
| `jni-macros` | `0.22.5` | MIT OR Apache-2.0 |
| `jni-sys` | `0.3.1` | MIT OR Apache-2.0 |
| `jni-sys` | `0.4.1` | MIT OR Apache-2.0 |
| `jni-sys-macros` | `0.4.1` | MIT OR Apache-2.0 |
| `jobserver` | `0.1.36` | MIT OR Apache-2.0 |
| `js-sys` | `0.3.107` | MIT OR Apache-2.0 |
| `keyboard-types` | `0.8.3` | MIT OR Apache-2.0 |
| `khronos-egl` | `6.0.0` | MIT/Apache-2.0 |
| `khronos_api` | `3.1.0` | Apache-2.0 |
| `konst` | `0.2.20` | Zlib |
| `konst_macro_rules` | `0.2.19` | Zlib |
| `kurbo` | `0.13.1` | Apache-2.0 OR MIT |
| `lazy-js-bundle` | `0.8.0-alpha.4` | MIT OR Apache-2.0 |
| `leb128fmt` | `0.1.0` | MIT OR Apache-2.0 |
| `libc` | `0.2.191` | MIT OR Apache-2.0 |
| `libloading` | `0.8.9` | ISC |
| `libloading` | `0.9.1` | ISC |
| `libm` | `0.2.16` | MIT |
| `libredox` | `0.1.25` | MIT |
| `linebender_resource_handle` | `0.1.1` | Apache-2.0 OR MIT |
| `linux-raw-sys` | `0.12.1` | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT |
| `litemap` | `0.8.3` | Unicode-3.0 |
| `litrs` | `1.1.0` | MIT OR Apache-2.0 |
| `lock_api` | `0.4.14` | MIT OR Apache-2.0 |
| `log` | `0.4.35` | MIT OR Apache-2.0 |
| `longest-increasing-subsequence` | `0.1.0` | MIT/Apache-2.0 |
| `mach2` | `0.4.3` | See upstream repository |
| `mach2` | `0.6.0` | BSD-2-Clause OR MIT OR Apache-2.0 |
| `macro-string` | `0.1.4` | MIT OR Apache-2.0 |
| `malloc_size_of_derive` | `0.1.3` | MIT OR Apache-2.0 |
| `manganis` | `0.8.0-alpha.4` | MIT OR Apache-2.0 |
| `manganis-core` | `0.8.0-alpha.4` | MIT OR Apache-2.0 |
| `manganis-macro` | `0.8.0-alpha.4` | MIT OR Apache-2.0 |
| `markup5ever` | `0.40.0` | MIT OR Apache-2.0 |
| `memchr` | `2.8.4` | Unlicense OR MIT |
| `memfd` | `0.6.6` | MIT OR Apache-2.0 |
| `memmap2` | `0.9.12` | MIT OR Apache-2.0 |
| `mime` | `0.3.18` | MIT OR Apache-2.0 |
| `miniz_oxide` | `0.8.9` | MIT OR Zlib OR Apache-2.0 |
| `miniz_oxide` | `0.9.1` | MIT OR Zlib OR Apache-2.0 |
| `mio` | `1.2.6` | MIT |
| `moxcms` | `0.8.2` | BSD-3-Clause OR Apache-2.0 |
| `multiversion_no_op` | `1.0.0` | Apache-2.0 OR MIT |
| `naga` | `29.0.4` | MIT OR Apache-2.0 |
| `naga` | `30.0.2` | MIT OR Apache-2.0 |
| `naga-types` | `30.0.2` | MIT OR Apache-2.0 |
| `ndk` | `0.9.0` | MIT OR Apache-2.0 |
| `ndk-context` | `0.1.1` | MIT OR Apache-2.0 |
| `ndk-sys` | `0.6.0+11769913` | MIT OR Apache-2.0 |
| `new_debug_unreachable` | `1.0.6` | MIT |
| `num-bigint` | `0.5.1` | MIT OR Apache-2.0 |
| `num-conv` | `0.2.2` | MIT OR Apache-2.0 |
| `num-derive` | `0.4.2` | MIT OR Apache-2.0 |
| `num-integer` | `0.1.47` | MIT OR Apache-2.0 |
| `num-traits` | `0.2.19` | MIT OR Apache-2.0 |
| `num_cpus` | `1.17.0` | MIT OR Apache-2.0 |
| `num_enum` | `0.7.6` | BSD-3-Clause OR MIT OR Apache-2.0 |
| `num_enum_derive` | `0.7.6` | BSD-3-Clause OR MIT OR Apache-2.0 |
| `num_threads` | `0.1.8` | MIT OR Apache-2.0 |
| `objc2` | `0.6.5` | MIT |
| `objc2-app-kit` | `0.3.2` | Zlib OR Apache-2.0 OR MIT |
| `objc2-core-foundation` | `0.3.2` | Zlib OR Apache-2.0 OR MIT |
| `objc2-core-graphics` | `0.3.2` | Zlib OR Apache-2.0 OR MIT |
| `objc2-core-text` | `0.3.2` | Zlib OR Apache-2.0 OR MIT |
| `objc2-core-video` | `0.3.2` | Zlib OR Apache-2.0 OR MIT |
| `objc2-encode` | `4.1.0` | MIT |
| `objc2-exception-helper` | `0.1.1` | Zlib OR Apache-2.0 OR MIT |
| `objc2-foundation` | `0.3.2` | MIT |
| `objc2-io-surface` | `0.3.2` | Zlib OR Apache-2.0 OR MIT |
| `objc2-metal` | `0.3.2` | Zlib OR Apache-2.0 OR MIT |
| `objc2-quartz-core` | `0.3.2` | Zlib OR Apache-2.0 OR MIT |
| `objc2-ui-kit` | `0.3.2` | Zlib OR Apache-2.0 OR MIT |
| `object` | `0.40.0` | Apache-2.0 OR MIT |
| `once_cell` | `1.21.4` | MIT OR Apache-2.0 |
| `oneshot` | `0.2.1` | MIT OR Apache-2.0 |
| `openssl-probe` | `0.2.2` | MIT OR Apache-2.0 |
| `orbclient` | `0.4.6` | MIT |
| `ordered-float` | `5.5.1` | MIT |
| `owned_ttf_parser` | `0.25.3` | Apache-2.0 |
| `parking` | `2.2.1` | Apache-2.0 OR MIT |
| `parking_lot` | `0.12.5` | MIT OR Apache-2.0 |
| `parking_lot_core` | `0.9.12` | MIT OR Apache-2.0 |
| `parlance` | `0.1.2` | Apache-2.0 OR MIT |
| `parley` | `0.14.0` | Apache-2.0 OR MIT |
| `parley_data` | `0.14.0` | Apache-2.0 OR MIT |
| `parley_emoji` | `0.14.0` | MIT |
| `parley_engine` | `0.14.0` | Apache-2.0 OR MIT |
| `parley_web` | `0.1.0` | MIT OR Apache-2.0 |
| `pastey` | `0.2.3` | MIT OR Apache-2.0 |
| `peniko` | `0.6.1` | Apache-2.0 OR MIT |
| `percent-encoding` | `2.3.2` | MIT OR Apache-2.0 |
| `phf` | `0.11.3` | MIT |
| `phf` | `0.14.0` | MIT |
| `phf_codegen` | `0.11.3` | MIT |
| `phf_codegen` | `0.14.0` | MIT |
| `phf_generator` | `0.11.3` | MIT |
| `phf_generator` | `0.14.0` | MIT |
| `phf_macros` | `0.11.3` | MIT |
| `phf_macros` | `0.14.0` | MIT |
| `phf_shared` | `0.11.3` | MIT |
| `phf_shared` | `0.14.0` | MIT |
| `pico-args` | `0.5.0` | MIT |
| `pin-project` | `1.2.0` | Apache-2.0 OR MIT |
| `pin-project-internal` | `1.2.0` | Apache-2.0 OR MIT |
| `pin-project-lite` | `0.2.19` | Apache-2.0 OR MIT |
| `pixels` | `0.17.2` | MIT |
| `pixels_window_renderer` | `0.11.0` | MIT OR Apache-2.0 |
| `pkg-config` | `0.3.34` | MIT OR Apache-2.0 |
| `plain` | `0.2.3` | MIT/Apache-2.0 |
| `png` | `0.18.1` | MIT OR Apache-2.0 |
| `polling` | `3.12.0` | Apache-2.0 OR MIT |
| `pollster` | `0.4.0` | Apache-2.0/MIT |
| `pollster` | `1.0.3` | MIT OR Apache-2.0 |
| `polycool` | `0.4.0` | MIT OR Apache-2.0 |
| `portable-atomic` | `1.15.0` | Apache-2.0 OR MIT |
| `portable-atomic-util` | `0.2.8` | Apache-2.0 OR MIT |
| `postcard` | `1.2.0` | MIT OR Apache-2.0 |
| `potential_utf` | `0.1.6` | Unicode-3.0 |
| `powerfmt` | `0.2.1` | MIT OR Apache-2.0 |
| `ppv-lite86` | `0.2.21` | MIT OR Apache-2.0 |
| `precomputed-hash` | `0.1.1` | MIT |
| `presser` | `0.3.1` | MIT OR Apache-2.0 |
| `proc-macro-crate` | `3.5.0` | MIT OR Apache-2.0 |
| `proc-macro2` | `1.0.107` | MIT OR Apache-2.0 |
| `proc-macro2-diagnostics` | `0.10.1` | MIT/Apache-2.0 |
| `profiling` | `1.0.18` | MIT OR Apache-2.0 |
| `psl` | `2.1.280` | MIT/Apache-2.0 |
| `psl-types` | `2.0.11` | MIT/Apache-2.0 |
| `publicsuffix` | `2.3.0` | MIT/Apache-2.0 |
| `pulley-interpreter` | `51.0.1` | Apache-2.0 WITH LLVM-exception |
| `pulley-macros` | `51.0.1` | Apache-2.0 WITH LLVM-exception |
| `pxfm` | `0.2.2` | BSD-3-Clause OR Apache-2.0 |
| `quick-error` | `2.0.1` | MIT/Apache-2.0 |
| `quick-xml` | `0.41.0` | MIT |
| `quote` | `1.0.47` | MIT OR Apache-2.0 |
| `r-efi` | `5.3.0` | See upstream repository |
| `r-efi` | `7.2.0` | MIT OR Apache-2.0 OR LGPL-2.1-or-later |
| `rand` | `0.10.5` | MIT OR Apache-2.0 |
| `rand` | `0.8.8` | MIT OR Apache-2.0 |
| `rand` | `0.9.5` | MIT OR Apache-2.0 |
| `rand_chacha` | `0.9.0` | MIT OR Apache-2.0 |
| `rand_core` | `0.10.1` | MIT OR Apache-2.0 |
| `rand_core` | `0.6.4` | MIT OR Apache-2.0 |
| `rand_core` | `0.9.5` | MIT OR Apache-2.0 |
| `range-alloc` | `0.1.5` | MIT OR Apache-2.0 |
| `raw-window-handle` | `0.6.2` | MIT OR Apache-2.0 OR Zlib |
| `raw-window-metal` | `1.1.0` | MIT OR Apache-2.0 |
| `rayon` | `1.12.0` | MIT OR Apache-2.0 |
| `rayon-core` | `1.13.0` | MIT OR Apache-2.0 |
| `read-fonts` | `0.47.0` | MIT OR Apache-2.0 |
| `redox_event` | `0.4.8` | MIT |
| `redox_syscall` | `0.5.18` | MIT |
| `redox_syscall` | `0.9.5` | MIT |
| `regalloc2` | `0.15.4` | Apache-2.0 WITH LLVM-exception |
| `regex` | `1.13.2` | MIT OR Apache-2.0 |
| `regex-automata` | `0.4.19` | MIT OR Apache-2.0 |
| `regex-syntax` | `0.8.12` | MIT OR Apache-2.0 |
| `region` | `3.0.2` | MIT |
| `regress` | `0.12.0` | MIT OR Apache-2.0 |
| `renderdoc-sys` | `1.1.0` | MIT OR Apache-2.0 |
| `reqwest` | `0.13.5` | MIT OR Apache-2.0 |
| `resvg` | `0.51.0` | Apache-2.0 OR MIT |
| `rgb` | `0.8.53` | MIT |
| `ring` | `0.17.14` | Apache-2.0 AND ISC |
| `roxmltree` | `0.21.3` | MIT OR Apache-2.0 |
| `rustc-demangle` | `0.1.28` | MIT/Apache-2.0 |
| `rustc-hash` | `1.1.0` | Apache-2.0/MIT |
| `rustc-hash` | `2.1.5` | Apache-2.0 OR MIT |
| `rustc_version` | `0.4.1` | MIT OR Apache-2.0 |
| `rustix` | `1.1.6` | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT |
| `rustls` | `0.23.49` | Apache-2.0 OR ISC OR MIT |
| `rustls-graviola` | `0.4.6` | Apache-2.0 OR ISC OR MIT-0 |
| `rustls-native-certs` | `0.8.5` | Apache-2.0 OR ISC OR MIT |
| `rustls-pki-types` | `1.16.0` | MIT OR Apache-2.0 |
| `rustls-platform-verifier` | `0.7.1` | MIT OR Apache-2.0 |
| `rustls-platform-verifier-android` | `0.2.0` | MIT OR Apache-2.0 |
| `rustls-webpki` | `0.103.17` | ISC |
| `rustversion` | `1.0.23` | MIT OR Apache-2.0 |
| `ryu` | `1.0.23` | Apache-2.0 OR BSL-1.0 |
| `ryu-js` | `1.0.4` | Apache-2.0 OR BSL-1.0 |
| `safe_arch` | `0.7.4` | Zlib OR Apache-2.0 OR MIT |
| `same-file` | `1.0.6` | Unlicense/MIT |
| `schannel` | `0.1.31` | MIT |
| `scoped-tls` | `1.0.1` | MIT/Apache-2.0 |
| `scopeguard` | `1.2.0` | MIT OR Apache-2.0 |
| `sctk-adwaita` | `0.12.0` | MIT |
| `seahash` | `4.1.0` | MIT |
| `security-framework` | `3.7.0` | MIT OR Apache-2.0 |
| `security-framework-sys` | `2.17.0` | MIT OR Apache-2.0 |
| `selectors` | `0.32.0` | MPL-2.0 |
| `selectors` | `0.44.0` | MPL-2.0 |
| `semver` | `1.0.28` | MIT OR Apache-2.0 |
| `serde` | `1.0.230` | MIT OR Apache-2.0 |
| `serde_core` | `1.0.230` | MIT OR Apache-2.0 |
| `serde_derive` | `1.0.230` | MIT OR Apache-2.0 |
| `serde_json` | `1.0.157` | MIT OR Apache-2.0 |
| `serde_repr` | `0.1.21` | MIT OR Apache-2.0 |
| `serde_spanned` | `1.1.3` | MIT OR Apache-2.0 |
| `serde_urlencoded` | `0.7.1` | MIT/Apache-2.0 |
| `servo_arc` | `0.4.3` | MIT OR Apache-2.0 |
| `servo_arc` | `0.7.0` | MIT OR Apache-2.0 |
| `sha1` | `0.10.7` | MIT OR Apache-2.0 |
| `sha2` | `0.10.9` | MIT OR Apache-2.0 |
| `shlex` | `2.0.1` | MIT OR Apache-2.0 |
| `simd-adler32` | `0.3.10` | MIT |
| `simd_cesu8` | `1.2.1` | Apache-2.0 OR MIT |
| `simdutf8` | `0.1.5` | MIT OR Apache-2.0 |
| `simplecss` | `0.2.2` | Apache-2.0 OR MIT |
| `siphasher` | `1.0.5` | MIT OR Apache-2.0 |
| `skrifa` | `0.50.0` | MIT OR Apache-2.0 |
| `slab` | `0.4.12` | MIT |
| `slotmap` | `1.1.1` | Zlib |
| `small_btree` | `0.1.0` | Unlicense OR MIT |
| `smallbitvec` | `2.6.1` | MIT OR Apache-2.0 |
| `smallvec` | `1.16.6` | MIT OR Apache-2.0 |
| `smithay-client-toolkit` | `0.21.1` | MIT |
| `smol_str` | `0.3.7` | MIT OR Apache-2.0 |
| `socket2` | `0.6.7` | MIT OR Apache-2.0 |
| `spirv` | `0.4.0+sdk-1.4.341.0` | Apache-2.0 |
| `stable_deref_trait` | `1.2.1` | MIT OR Apache-2.0 |
| `static_assertions` | `1.1.0` | MIT OR Apache-2.0 |
| `strict-num` | `0.1.1` | MIT |
| `string_cache` | `0.11.0` | MIT OR Apache-2.0 |
| `string_cache_codegen` | `0.11.2` | MIT OR Apache-2.0 |
| `strum` | `0.28.0` | MIT |
| `strum_macros` | `0.28.0` | MIT |
| `stylo` | `0.26.0` | MPL-2.0 |
| `stylo_atoms` | `0.26.0` | MPL-2.0 |
| `stylo_derive` | `0.26.0` | MPL-2.0 |
| `stylo_dom` | `0.26.0` | MPL-2.0 |
| `stylo_malloc_size_of` | `0.26.0` | MIT OR Apache-2.0 |
| `stylo_static_prefs` | `0.26.0` | MPL-2.0 |
| `stylo_taffy` | `0.3.0-beta.7` | MIT OR Apache-2.0 |
| `stylo_traits` | `0.26.0` | MPL-2.0 |
| `subsecond` | `0.8.0-alpha.4` | MIT OR Apache-2.0 |
| `subsecond-types` | `0.8.0-alpha.4` | MIT OR Apache-2.0 |
| `subtle` | `2.6.1` | BSD-3-Clause |
| `svg_fmt` | `0.4.5` | MIT/Apache-2.0 |
| `svgtypes` | `0.16.2` | Apache-2.0 OR MIT |
| `syn` | `2.0.119` | MIT OR Apache-2.0 |
| `syn` | `3.0.10` | MIT OR Apache-2.0 |
| `sync_wrapper` | `1.0.3` | Apache-2.0 |
| `synstructure` | `0.13.2` | MIT |
| `synstructure` | `0.14.0` | MIT |
| `sys-locale` | `0.3.2` | MIT OR Apache-2.0 |
| `taffy` | `0.17.0` | MIT |
| `tag_ptr` | `0.1.0` | Unlicense OR MIT |
| `tap` | `1.0.1` | MIT |
| `target-lexicon` | `0.13.6` | Apache-2.0 WITH LLVM-exception |
| `temporal_rs` | `0.2.6` | MIT OR Apache-2.0 |
| `tendril` | `0.5.1` | MIT OR Apache-2.0 |
| `termcolor` | `1.4.1` | Unlicense OR MIT |
| `thin-vec` | `0.2.21` | MIT OR Apache-2.0 |
| `thiserror` | `1.0.69` | MIT OR Apache-2.0 |
| `thiserror` | `2.0.21` | MIT OR Apache-2.0 |
| `thiserror-impl` | `1.0.69` | MIT OR Apache-2.0 |
| `thiserror-impl` | `2.0.21` | MIT OR Apache-2.0 |
| `thread_local` | `1.1.10` | MIT OR Apache-2.0 |
| `time` | `0.3.55` | MIT OR Apache-2.0 |
| `time-core` | `0.1.9` | MIT OR Apache-2.0 |
| `time-macros` | `0.2.32` | MIT OR Apache-2.0 |
| `timezone_provider` | `0.2.6` | MIT OR Apache-2.0 |
| `tiny-skia` | `0.12.0` | BSD-3-Clause |
| `tiny-skia-path` | `0.12.0` | BSD-3-Clause |
| `tinystr` | `0.8.5` | Unicode-3.0 |
| `to_shmem` | `0.9.0` | MPL-2.0 |
| `to_shmem_derive` | `0.3.0` | MPL-2.0 |
| `tokio` | `1.54.2` | MIT |
| `tokio-macros` | `2.7.2` | MIT |
| `tokio-rustls` | `0.26.6` | MIT OR Apache-2.0 |
| `tokio-tungstenite` | `0.29.0` | MIT |
| `tokio-util` | `0.7.20` | MIT |
| `toml` | `1.2.3+spec-1.1.0` | MIT OR Apache-2.0 |
| `toml_datetime` | `1.1.3+spec-1.1.0` | MIT OR Apache-2.0 |
| `toml_edit` | `0.25.22+spec-1.1.0` | MIT OR Apache-2.0 |
| `toml_parser` | `1.1.7+spec-1.1.0` | MIT OR Apache-2.0 |
| `toml_writer` | `1.2.0+spec-1.1.0` | MIT OR Apache-2.0 |
| `tower` | `0.5.3` | MIT |
| `tower-http` | `0.6.11` | MIT |
| `tower-layer` | `0.3.3` | MIT |
| `tower-service` | `0.3.3` | MIT |
| `tracing` | `0.1.45` | MIT |
| `tracing-attributes` | `0.1.32` | MIT |
| `tracing-core` | `0.1.37` | MIT |
| `try-lock` | `0.2.5` | MIT |
| `ttf-parser` | `0.25.1` | MIT OR Apache-2.0 |
| `tungstenite` | `0.29.0` | MIT OR Apache-2.0 |
| `typeid` | `1.0.3` | MIT OR Apache-2.0 |
| `typenum` | `1.20.1` | MIT OR Apache-2.0 |
| `ultraviolet` | `0.10.0` | MIT OR Apache-2.0 OR Zlib |
| `uluru` | `3.1.0` | MPL-2.0 |
| `unicode-bidi` | `0.3.18` | MIT OR Apache-2.0 |
| `unicode-ident` | `1.0.27` | (MIT OR Apache-2.0) AND Unicode-3.0 |
| `unicode-script` | `0.5.9` | MIT OR Apache-2.0 |
| `unicode-segmentation` | `1.14.0` | MIT OR Apache-2.0 |
| `unicode-vo` | `0.1.0` | MIT/Apache-2.0 |
| `unicode-width` | `0.2.3` | MIT OR Apache-2.0 |
| `unicode-xid` | `0.2.6` | MIT OR Apache-2.0 |
| `untrusted` | `0.9.0` | ISC |
| `url` | `2.5.9` | MIT OR Apache-2.0 |
| `usvg` | `0.51.0` | Apache-2.0 OR MIT |
| `utf16_iter` | `1.1.0` | Apache-2.0 OR MIT |
| `utf8_iter` | `1.1.0` | Apache-2.0 OR MIT |
| `utf_types` | `1.0.0` | Apache-2.0 OR MIT |
| `uuid` | `1.29.3` | Apache-2.0 OR MIT |
| `vello` | `0.12.1` | Apache-2.0 OR MIT |
| `vello_common` | `0.5.0` | Apache-2.0 OR MIT |
| `vello_cpu` | `0.5.0` | Apache-2.0 OR MIT |
| `vello_encoding` | `0.12.1` | Apache-2.0 OR MIT |
| `vello_shaders` | `0.12.1` | Apache-2.0 OR MIT |
| `version_check` | `0.9.5` | MIT/Apache-2.0 |
| `void` | `1.0.2` | MIT |
| `walkdir` | `2.5.1` | Unlicense/MIT |
| `want` | `0.3.2` | MIT |
| `warnings` | `0.2.1` | MIT OR Apache-2.0 |
| `warnings-macro` | `0.2.0` | MIT OR Apache-2.0 |
| `wasi` | `0.11.1+wasi-snapshot-preview1` | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT |
| `wasip2` | `1.0.4+wasi-0.2.12` | See upstream repository |
| `wasm-bindgen` | `0.2.130` | MIT OR Apache-2.0 |
| `wasm-bindgen-futures` | `0.4.80` | MIT OR Apache-2.0 |
| `wasm-bindgen-macro` | `0.2.130` | MIT OR Apache-2.0 |
| `wasm-bindgen-macro-support` | `0.2.130` | MIT OR Apache-2.0 |
| `wasm-bindgen-shared` | `0.2.130` | MIT OR Apache-2.0 |
| `wasm-encoder` | `0.263.0` | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT |
| `wasmparser` | `0.263.0` | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT |
| `wasmprinter` | `0.263.0` | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT |
| `wasmtime` | `51.0.1` | Apache-2.0 WITH LLVM-exception |
| `wasmtime-environ` | `51.0.1` | Apache-2.0 WITH LLVM-exception |
| `wasmtime-internal-component-util` | `51.0.1` | Apache-2.0 WITH LLVM-exception |
| `wasmtime-internal-core` | `51.0.1` | Apache-2.0 WITH LLVM-exception |
| `wasmtime-internal-cranelift` | `51.0.1` | Apache-2.0 WITH LLVM-exception |
| `wasmtime-internal-fiber` | `51.0.1` | Apache-2.0 WITH LLVM-exception |
| `wasmtime-internal-jit-debug` | `51.0.1` | Apache-2.0 WITH LLVM-exception |
| `wasmtime-internal-jit-icache-coherence` | `51.0.1` | Apache-2.0 WITH LLVM-exception |
| `wasmtime-internal-unwinder` | `51.0.1` | Apache-2.0 WITH LLVM-exception |
| `wasmtime-internal-versioned-export-macros` | `51.0.1` | Apache-2.0 WITH LLVM-exception |
| `wayland-backend` | `0.3.17` | MIT |
| `wayland-client` | `0.31.15` | MIT |
| `wayland-csd-frame` | `0.3.0` | MIT |
| `wayland-cursor` | `0.31.14` | MIT |
| `wayland-protocols` | `0.32.13` | MIT |
| `wayland-protocols-experimental` | `20251230.0.3` | MIT |
| `wayland-protocols-misc` | `0.3.12` | MIT |
| `wayland-protocols-plasma` | `0.3.12` | MIT |
| `wayland-protocols-wlr` | `0.3.12` | MIT |
| `wayland-scanner` | `0.31.11` | MIT |
| `wayland-sys` | `0.31.11` | MIT |
| `web-sys` | `0.3.107` | MIT OR Apache-2.0 |
| `web-time` | `1.1.0` | MIT OR Apache-2.0 |
| `web_atoms` | `0.3.0` | MIT OR Apache-2.0 |
| `webbrowser` | `1.2.8` | MIT OR Apache-2.0 |
| `webpki-root-certs` | `1.0.12` | CDLA-Permissive-2.0 |
| `weezl` | `0.1.12` | MIT OR Apache-2.0 |
| `wgpu` | `29.0.4` | MIT OR Apache-2.0 |
| `wgpu` | `30.0.2` | MIT OR Apache-2.0 |
| `wgpu-core` | `29.0.4` | MIT OR Apache-2.0 |
| `wgpu-core` | `30.0.2` | MIT OR Apache-2.0 |
| `wgpu-core-deps-apple` | `29.0.4` | MIT OR Apache-2.0 |
| `wgpu-core-deps-apple` | `30.0.2` | MIT OR Apache-2.0 |
| `wgpu-core-deps-emscripten` | `29.0.4` | MIT OR Apache-2.0 |
| `wgpu-core-deps-emscripten` | `30.0.2` | MIT OR Apache-2.0 |
| `wgpu-core-deps-wasm` | `29.0.4` | MIT OR Apache-2.0 |
| `wgpu-core-deps-windows-linux-android` | `29.0.4` | MIT OR Apache-2.0 |
| `wgpu-core-deps-windows-linux-android` | `30.0.2` | MIT OR Apache-2.0 |
| `wgpu-hal` | `29.0.4` | MIT OR Apache-2.0 |
| `wgpu-hal` | `30.0.2` | MIT OR Apache-2.0 |
| `wgpu-naga-bridge` | `29.0.4` | MIT OR Apache-2.0 |
| `wgpu-naga-bridge` | `30.0.2` | MIT OR Apache-2.0 |
| `wgpu-types` | `29.0.4` | MIT OR Apache-2.0 |
| `wgpu-types` | `30.0.2` | MIT OR Apache-2.0 |
| `wgpu_context` | `0.11.0` | MIT OR Apache-2.0 |
| `wide` | `0.7.33` | Zlib OR Apache-2.0 OR MIT |
| `winapi-util` | `0.1.11` | Unlicense OR MIT |
| `windows` | `0.62.2` | MIT OR Apache-2.0 |
| `windows-collections` | `0.3.2` | MIT OR Apache-2.0 |
| `windows-core` | `0.62.2` | MIT OR Apache-2.0 |
| `windows-future` | `0.3.2` | MIT OR Apache-2.0 |
| `windows-implement` | `0.60.2` | MIT OR Apache-2.0 |
| `windows-interface` | `0.59.3` | MIT OR Apache-2.0 |
| `windows-link` | `0.100.0` | MIT OR Apache-2.0 |
| `windows-link` | `0.101.0` | MIT OR Apache-2.0 |
| `windows-link` | `0.2.1` | MIT OR Apache-2.0 |
| `windows-numerics` | `0.3.1` | MIT OR Apache-2.0 |
| `windows-result` | `0.4.1` | MIT OR Apache-2.0 |
| `windows-strings` | `0.5.1` | MIT OR Apache-2.0 |
| `windows-sys` | `0.101.0` | MIT OR Apache-2.0 |
| `windows-sys` | `0.45.0` | MIT OR Apache-2.0 |
| `windows-sys` | `0.52.0` | MIT OR Apache-2.0 |
| `windows-sys` | `0.61.2` | MIT OR Apache-2.0 |
| `windows-targets` | `0.42.2` | MIT OR Apache-2.0 |
| `windows-targets` | `0.52.6` | MIT OR Apache-2.0 |
| `windows-threading` | `0.2.1` | MIT OR Apache-2.0 |
| `windows_aarch64_gnullvm` | `0.42.2` | MIT OR Apache-2.0 |
| `windows_aarch64_gnullvm` | `0.52.6` | MIT OR Apache-2.0 |
| `windows_aarch64_msvc` | `0.42.2` | MIT OR Apache-2.0 |
| `windows_aarch64_msvc` | `0.52.6` | MIT OR Apache-2.0 |
| `windows_i686_gnu` | `0.42.2` | MIT OR Apache-2.0 |
| `windows_i686_gnu` | `0.52.6` | MIT OR Apache-2.0 |
| `windows_i686_gnullvm` | `0.52.6` | MIT OR Apache-2.0 |
| `windows_i686_msvc` | `0.42.2` | MIT OR Apache-2.0 |
| `windows_i686_msvc` | `0.52.6` | MIT OR Apache-2.0 |
| `windows_x86_64_gnu` | `0.42.2` | MIT OR Apache-2.0 |
| `windows_x86_64_gnu` | `0.52.6` | MIT OR Apache-2.0 |
| `windows_x86_64_gnullvm` | `0.42.2` | MIT OR Apache-2.0 |
| `windows_x86_64_gnullvm` | `0.52.6` | MIT OR Apache-2.0 |
| `windows_x86_64_msvc` | `0.42.2` | MIT OR Apache-2.0 |
| `windows_x86_64_msvc` | `0.52.6` | MIT OR Apache-2.0 |
| `winit` | `0.31.0-beta.5` | Apache-2.0 |
| `winit-android` | `0.31.0-beta.5` | Apache-2.0 |
| `winit-appkit` | `0.31.0-beta.5` | Apache-2.0 |
| `winit-common` | `0.31.0-beta.5` | Apache-2.0 |
| `winit-core` | `0.31.0-beta.5` | Apache-2.0 |
| `winit-orbital` | `0.31.0-beta.5` | Apache-2.0 |
| `winit-uikit` | `0.31.0-beta.5` | Apache-2.0 |
| `winit-wayland` | `0.31.0-beta.5` | Apache-2.0 |
| `winit-web` | `0.31.0-beta.5` | Apache-2.0 |
| `winit-win32` | `0.31.0-beta.5` | Apache-2.0 |
| `winit-x11` | `0.31.0-beta.5` | Apache-2.0 |
| `winnow` | `0.7.15` | MIT |
| `winnow` | `1.0.5` | MIT |
| `wit-bindgen` | `0.57.1` | See upstream repository |
| `write16` | `1.0.0` | Apache-2.0 OR MIT |
| `writeable` | `0.6.4` | Unicode-3.0 |
| `wuff` | `0.2.10` | MIT |
| `x11-dl` | `2.21.0` | MIT |
| `x11rb` | `0.14.0` | MIT OR Apache-2.0 |
| `x11rb-protocol` | `0.14.0` | MIT OR Apache-2.0 |
| `xcursor` | `0.3.12` | MIT |
| `xkbcommon-dl` | `0.4.2` | MIT |
| `xkeysym` | `0.2.1` | MIT OR Apache-2.0 OR Zlib |
| `xml-rs` | `0.8.29` | MIT |
| `xml5ever` | `0.40.0` | MIT OR Apache-2.0 |
| `xmlwriter` | `0.1.0` | MIT |
| `xsum` | `0.1.6` | MIT |
| `xxhash-rust` | `0.8.21` | BSL-1.0 |
| `yeslogic-fontconfig-sys` | `6.0.2` | MIT |
| `yoke` | `0.8.4` | Unicode-3.0 |
| `yoke-derive` | `0.8.4` | Unicode-3.0 |
| `zerocopy` | `0.8.66` | BSD-2-Clause OR Apache-2.0 OR MIT |
| `zerocopy-derive` | `0.8.66` | BSD-2-Clause OR Apache-2.0 OR MIT |
| `zerofrom` | `0.1.8` | Unicode-3.0 |
| `zerofrom-derive` | `0.1.8` | Unicode-3.0 |
| `zeroize` | `1.9.2` | Apache-2.0 OR MIT |
| `zerotrie` | `0.2.5` | Unicode-3.0 |
| `zerovec` | `0.11.9` | Unicode-3.0 |
| `zerovec-derive` | `0.11.7` | Unicode-3.0 |
| `zlib-rs` | `0.6.10` | Zlib |
| `zmij` | `1.0.23` | MIT |
| `zune-core` | `0.5.5` | MIT OR Apache-2.0 OR Zlib |
| `zune-jpeg` | `0.5.17` | MIT OR Apache-2.0 OR Zlib |

</details>
