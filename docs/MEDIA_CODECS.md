# Media codecs and DRM in Crust (Chromium version)

Crust's Chromium version uses the Chromium Embedded Framework (CEF). Spotify's
ready-made CEF builds disable proprietary audio and video codecs
(`proprietary_codecs=false`, `ffmpeg_branding="Chromium"`), so H.264, AAC, MP3,
HEVC, Dolby audio, and HLS/MPEG-TS MSE do not work with stock CEF binaries.

To match Chrome's native codec support on Windows, Crust builds its own CEF
distribution from the exact CEF/Chromium commit pinned in
`crates/crust/Cargo.toml`.

## Building Crust's custom CEF (Windows x64)

### Requirements

- Windows 11 (64-bit) with at least **160 GB free** on an NTFS drive (for
  source, `depot_tools`, and build outputs).
- Visual Studio 2026 (`>=18.0.0`, MSVC + ATL/MFC + DIA SDK).
- Windows 11 SDK `10.0.28000.0` (including **Debugging Tools for Windows**).
- Git for Windows with long paths enabled (`git config --global core.longpaths true`)
  and Python 3.12+.

### Build and package

Run `tools/build_cef.py` pointing `--work-dir` at a drive with enough space:

```powershell
python tools/build_cef.py --work-dir F:\cef-build
```

The script pins the exact CEF commit matching `crates/crust/Cargo.toml`, sets
the codec and DRM `GN_DEFINES`, compiles the x64 Release minimal distribution,
and lays it out for `cef-dll-sys` under `<work-dir>\cef-out\158.0.7\cef_windows_x86_64`
with a valid `archive.json`.

Then build and bundle Crust against that directory:

```powershell
$env:CEF_PATH = "F:\cef-build\cef-out"
cargo xtask bundle --release
```

### GN build flags

| Flag | Purpose |
|---|---|
| `is_official_build=true` | Production optimization matching release CEF builds |
| `proprietary_codecs=true` | Enables H.264 (AVC1), AAC (MP4A), MP3, HEVC parser + Windows HW decoder, Dolby Vision, and HLS/MPEG-TS MSE |
| `ffmpeg_branding="Chrome"` | Builds Chromium's LGPL FFmpeg configuration with H.264, AAC, and MP3 support |
| `enable_platform_ac3_eac3_audio=true` | Enables Dolby Digital (AC-3) and Dolby Digital Plus (EAC-3) via Windows Media Foundation |
| `enable_playready=true` | Enables native Windows 11 PlayReady SL3000 hardware-secure DRM (`com.microsoft.playready.recommendation.3000`) via `Windows.Media.Protection.PlayReady.dll` |
| `ignore_missing_widevine_signing_cert=true` | Allows local official builds without Google's private Widevine VMP signing keys |
| `chrome_pgo_phase=0` | Disables Google-internal PGO profile lookup for local builds |
| `symbol_level=0` | Omits multi-gigabyte PDBs by default (pass `--symbols` to include them) |

CEF's own `gn_args.py` already enables `enable_widevine=true`,
`enable_cdm_host_verification=true`, and `enable_cdm_storage_id=true`.

## Verification

Run the automated codec and DRM check against the bundled `crust.exe`:

```powershell
python tools/check_media_codecs.py target/bundle/release/crust.exe
```

It synthesizes a 64x64 H.264 + 48 kHz stereo AAC-LC MP4 in memory, verifies
`canPlayType` and `MediaSource.isTypeSupported`, decodes real H.264 pixels into
a `<canvas>`, decodes real AAC samples through `OfflineAudioContext.decodeAudioData`,
checks hardware H.264/HEVC video decode status in `chrome://gpu`, verifies
automatic first-launch Widevine CDM installation and license-request generation,
and verifies Windows 11 PlayReady SL3000 negotiation and license-request
generation alongside `chrome://media-internals/#cdms`. Pass `--skip-drm` on
offline machines where Widevine cannot download.

### Windows AppContainer ACL requirement for PlayReady SL3000

Chromium runs its `MediaFoundationService` utility process (which hosts
Windows 11 hardware-secure PlayReady SL3000) inside an AppContainer/LPAC
sandbox. Installations under `C:\Program Files` inherit read+execute rights for
`ALL APPLICATION PACKAGES` (`S-1-15-2-1`) and `ALL RESTRICTED APPLICATION
PACKAGES` (`S-1-15-2-2`), whereas local build folders do not—causing PlayReady
to fail with `kDisconnectionError`. `cargo xtask bundle` automatically grants
those read+execute ACEs on the bundle directory so PlayReady SL3000 works out
of the box from any local NTFS directory.

### First-launch Widevine bootstrap

Chromium registers Widevine CDM through its component updater, whose first
scheduled poll waits several minutes on a fresh profile. `crates/crust/src/cdm.rs`
checks `CefComponentUpdater` on startup and triggers a one-time background
download only when Widevine is still at version `0.0.0.0`, so Widevine becomes
ready within a few seconds of first launch without extra startup network traffic
once installed. Note: passing `--disable-component-update` (as in PR #1
`privacy-defaults`) prevents Chromium from downloading the Widevine CDM on a
fresh profile; Windows 11 PlayReady SL3000 continues to work because it uses
Windows' built-in `Windows.Media.Protection.PlayReady.dll`.

## DRM reality on Windows (Widevine VMP vs. PlayReady)

- **Widevine CDM (`com.widevine.alpha`):** Chromium fetches the Widevine CDM
  component automatically. Streams that accept unverified Widevine L3 work once
  H.264 and AAC are compiled in. However, strict streaming services on Windows
  (such as Disney+, Netflix, Spotify, and some Crunchyroll streams) enforce
  **Widevine Verified Media Path (VMP)**, which checks `.sig` files signed with
  Google's private keys. Google only grants VMP signing under a commercial
  Widevine CWIP license agreement (as held by Chrome, Edge, Brave, Vivaldi, and
  Opera). Unsigned custom builds report `PLATFORM_UNVERIFIED` to Widevine
  license servers until officially signed under a Google Widevine agreement.
- **Windows 11 PlayReady (`com.microsoft.playready.recommendation.3000`):**
  Compiled in via `enable_playready=true`, using Windows 11's built-in
  `Windows.Media.Protection.PlayReady.dll` (hardware-secure SL3000 via Media
  Foundation) without requiring Google VMP signatures. Services that negotiate
  PlayReady on Windows 11 (such as Disney+, Netflix, and Prime Video) can use
  this OS-native DRM path when available.

## Licenses (review before distributing public binaries)

Private local builds are fine for development and personal use. Before
shipping public binaries of Crust built with proprietary codecs, account for:

- **Chromium & CEF:** BSD-3-Clause (keep `CREDITS.html` and `LICENSE.txt` with
  distributed bundles).
- **FFmpeg (`ffmpeg_branding="Chrome"`):** LGPLv2.1+ (not GPL). Public binary
  distribution must satisfy LGPL attribution and relinking/source obligations.
- **OpenH264:** BSD-2-Clause (source).
- **H.264 (AVC) patents:** Administered by Via LA; royalty-free up to 100,000
  distributed units per year (and many core Baseline/Main patents have expired).
- **AAC patents:** Administered by Via LA; there is no free tier for
  distributing bundled software AAC decoders (commercial licensing applies from
  unit 1 for public binary distribution).
- **HEVC (H.265) / Dolby Vision / AC-3 / EAC-3:** Delegated to Windows OS
  platform/hardware decoders (`enable_platform_hevc=true`,
  `enable_platform_ac3_eac3_audio=true`) rather than bundling software decoders.
- **Widevine CDM / VMP:** Proprietary Google component; commercial distribution
  and VMP `.sig` signing require a Google Widevine license agreement.

## Note on `crust://` internal URLs

Chromium's built-in diagnostics and settings pages currently live under
`chrome://` (such as `chrome://settings/system`, `chrome://gpu`, and
`chrome://media-internals/#cdms`), while Crust's own pages use `crust://`
(e.g. `crust://settings`, `crust://shields/panel`, `crust://extensions` in open
PRs). Any future `crust://` aliasing of Chromium's built-in pages should keep
these pages reachable under `crust://` as well.
