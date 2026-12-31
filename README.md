<p align="center">
  <img src="docs/assets/hero-banner.svg" alt="XCE — eXtreme Compression Engine" width="100%" />
</p>

<p align="center">
  <a href="https://github.com/O-O1112/xce/releases"><img src="https://img.shields.io/github/v/release/O-O1112/xce?color=0ea5e9&label=Release" alt="Release" /></a>
  <img src="https://img.shields.io/badge/Core-100%25%20Pure%20Rust-f97316" alt="Pure Rust" />
  <img src="https://img.shields.io/badge/Platform-Windows%20%7C%20Linux%20%7C%20macOS-334155" alt="Platforms" />
  <img src="https://img.shields.io/badge/GUI-Win11%20Fluent%20%2B%20Bilingual-22c55e" alt="GUI" />
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-64748b" alt="MIT License" /></a>
</p>

<p align="center">
  <strong>English</strong> · <a href="README.zh-TW.md">繁體中文說明</a> · <a href="https://o-o1112.github.io/xce/"><strong>Official Website &amp; Online Workbench</strong></a>
</p>

A portable, pure-Rust adaptive lossless compressor shipping **both a native Windows 11 Fluent desktop GUI (`xce-gui`) and a fast CLI (`xce`)**, with live **繁體中文 / English** language switching shared across both editions.

## Architecture Overview

<p align="center">
  <img src="docs/assets/xce-architecture.svg" alt="XCE Adaptive Lossless Pipeline" width="100%" />
</p>

## Benchmarks & Real-World Data

> Measured locally on **release builds** (`Ryzen 7 5800H`, 16T, 15.3 GB RAM). Every single archive passed **100% bit-exact lossless verification** (`BLAKE3` / `SHA-256`).

### 1. Hutter Prize `enwik9` (1.00 GB English Wikipedia XML)

<p align="center">
  <img src="docs/assets/benchmark-enwik9.svg" alt="enwik9 1.00 GB Compression Benchmark" width="100%" />
</p>

| Engine / Mode | Output Size | Ratio | Pack Time | Throughput | vs. Official ZIP |
| :--- | :---: | :---: | :---: | :---: | :---: |
| Official `enwik9.zip` (ZIP) | `322.59 MB` | `32.26%` | — | — | baseline |
| **`XCE Fast`** (`Zstd-3`) | **`320.58 MB`** | **`32.06%`** | **`9.95 s`** | **`100.5 MB/s`** | `-2.01 MB` |
| **`XCE Balanced`** (`Zstd-9`) | **`295.04 MB`** | **`29.50%`** | **`33.75 s`** | **`29.6 MB/s`** | `-27.55 MB` |
| **`XCE Ultra v0.3`** (parallel ×4 `LZMA2-9e`) | `219.76 MB` | `21.98%` | `265.42 s` | `3.8 MB/s` | `-102.83 MB` (`-31.9%`) |
| **`XCE Ultra v0.6`** (**`WRT+PPMd7`**) | **`198.53 MB`** | **`19.85%`** | **`383.23 s`** | **`2.6 MB/s`** | **`-124.06 MB` (`-38.5%`)** |

*`XCE Ultra v0.6.0` broke the 200 MB barrier on `enwik9` (winners: `wrt+ppmd ×11`, `ppmd ×4`). Trade-off note: because `PPMd7` decoding is symmetric and currently single-threaded during `verify`, full `BLAKE3` verify takes **`147.87 s`** (`6.8 MB/s`) vs. **`10.53 s`** (`95.0 MB/s`) for `LZMA2-only`.*

### 2. Real-World Files & Formats

<p align="center">
  <img src="docs/assets/benchmark-real-world.svg" alt="XCE Real-World Compression Ratios" width="100%" />
</p>

| Dataset / File | Original | Compressed | Ratio | Mode / Winning Codec | Time | Verification |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| **`Gemini Desktop`** (459 files, `v0.6.0`) | `840.81 MB` | **`178.34 MB`** | **`21.21%` (`-78.8%`)** | `Ultra --solid` (`dedup`+`delta`+`wrt`+`ppmd`+`lzma2`) | `254.39 s` | BLAKE3 OK (`14.39 s`) |
| **`agent-bento.exe`** | `9.31 MB` | **`1.76 MB`** | **`18.96%` (`5.29×`)** | `Max` (`lzma2+bcj2`) | `27.27 s` | BLAKE3 OK |
| **`cloudtime.exe`** | `12.96 MB` | **`2.85 MB`** | **`22.02%` (`4.55×`)** | `Ultra` (`lzma2+bcj2`) | **`5.81 s`** | SHA-256 OK |
| **`astrobox-creator-console.exe`** | `26.62 MB` | **`11.85 MB`** | **`44.51%` (`2.25×`)** | `Ultra` (`lzma2+bcj2`) | **`12.83 s`** | SHA-256 OK |
| **`xce/src/`** (19 Rust files, normal) | `242.77 KB` | `63.87 KB` | `26.31%` | `Ultra` | `0.13 s` | BLAKE3 OK |
| **`xce/src/`** (19 Rust files, `--solid`) | `242.77 KB` | **`46.60 KB`** | **`19.20%` (`-27.0%` extra)** | `Ultra --solid` | `0.13 s` | BLAKE3 OK |
| **`sample.jpg`** (lossless JPEG) | `10.73 KB` | **`7.74 KB` payload** | **`72.13%` (`-27.9%`)** | `lepton_jpeg` | `0.01 s` | SHA-256 OK |
| **JSONL Logs** (columnar synthetic) | — | — | **`3.88%`** *(ZIP: `8.49%`)* | `JCL1` + `Zstd` | `157.3 MB/s` enc | Bit-exact OK |

### 3. Speed Optimization Evolution

| Target | Early Serial Baseline | Parallel Racing | Smart Routing (Current) | Speedup |
| :--- | :---: | :---: | :---: | :---: |
| **`cloudtime.exe`** (`Ultra`, `2.85 MB`) | `42.98 s` | `8.89 s` | **`5.81 s`** | **`7.4×` faster** |
| **`astrobox-creator-console.exe`** (`Ultra`, `11.85 MB`) | `75.06 s` | — | **`12.83 s`** | **`5.85×` faster** |
| **JSONL Columnar Encoder** | `36.0 MB/s` | — | **`157.3 MB/s`** | **`4.37×` faster** |
| **JSONL Columnar Decoder** | `401.2 MB/s` | — | **`572.5 MB/s`** | **`1.43×` faster** |

## Downloads & Editions
- **`xce-gui`** — Native desktop app (`eframe / egui`, no Node/WebView2/Electron required): Windows 11 Fluent Dark/Light themes, custom vector navigation & Fluent sliders, drag & drop, native File Explorer dialogs, **App Library (App Freezer)** tab, 5-level strength selector, Solid / FastCDC dedup / Reed-Solomon sliders, inspect table, one-click repair, and bilingual **`繁體中文 / English`** UI.
- **`xce`** — Scriptable CLI + bilingual interactive terminal menu (when launched with no arguments), with `--stream` stdin/stdout piping, `--bandwidth <MB/s>` auto-tuning, and **`freeze` / `run` / `apps` / `cache`** App Freezer commands.

## Multi-Axis Deconstruction Engine (`v0.6.0`)
Four orthogonal, strictly "keep-only-if-smaller" lossless compression axes (100% backward-compatible with `v0.1`–`v0.5` archives):
- **Axis 1 — Cross-File / Version Dedup & Delta (`CodecId::Delta = 16`)**: whole-file `BLAKE3` deduplication + shift-resistant Gear rolling-hash binary Delta (`32B` anchors, basename-pair priority). On `Google\Gemini` (`app-1.29.2` → `1.29.3`): `GeminiConnector.exe` **`23.06 MB → 1.45 KB`**, `gemini_native.node` **`7.53 MB → 1.65 KB`**, `resources.pak` **`13.23 MB → 129.42 KB`**, `dxcompiler.dll` **`25.80 MB → 4.75 MB`**, `Gemini.exe` **`251.33 MB → 54.92 MB`**.
- **Axis 2 — Structure / Language (`WRT1`, `CodecId 17/19`)**: bijective dynamic word/XML-tag transform before `LZMA2-9e` or `PPMd7`. Crushed `LICENSES.chromium.html` (`5.65 MB → 149.76 KB`, `2.65%`) and `gemini.log.1` (`5.24 MB → 56.40 KB`, `1.08%`).
- **Axis 3 — Statistical Model (`PPMd7`, `CodecId 18/19`)**: pure-Rust `ppmd-rust` context modeling. Won **15/15 chunks** on `enwik9` (`198.53 MB`, breaking the 200 MB mark).
- **Axis 4 — Large Window (`LZMA2-9e` up to `256 MiB` dict)**: automatically enabled for inputs `≥ 64 MiB` in `Ultra`/`Max`.

## Encrypted Vault & Universal Format Extraction (`v0.5.0`)
- **Military-Grade Encrypted Vault** (`XChaCha20-Poly1305` + `Argon2id` + `zeroize`, `FLAG_ENCRYPTED = 0x0008`):
  - Encrypts **every chunk payload AND the entire filename index** (hides file count, names, sizes, and `AppMeta`).
  - Fully compatible with **`Reed-Solomon REC!`** recovery records (repair ciphertext shards first, then decrypt & verify).
  - Strict bounds & overflow checks in chunk/index readers reject corrupted lengths cleanly with zero panics.
  - CLI `--password-prompt` (hidden terminal input) or `XCE_PASSWORD` env var; GUI masked password cards on Pack, Unpack, and Inspect pages.
- **Universal Format Extraction & Inspection** (all guarded by `safe_join` Zip Slip protection):
  - **`.zip`** (including ZipCrypto / AES passwords), **`.7z`** (pure-Rust `sevenz-rust2`, AES-256 passwords), **`.tar` / `.tar.gz` / `.tgz` / `.tar.zst` / `.tar.xz`** (reuses `flate2`, `zstd`, `lzma-rust2`), and optional **`.rar`** (`cargo build --release --features rar`).

## App Freezer (`v0.4.1` — Freeze & Click-to-Launch Portable Apps)
- **Pack Once, Launch Anytime**: freeze portable app folders (`Ultra` / `Balanced` + `Solid` + `FastCDC`) into compact `.xce` archives with embedded `AppMeta` (100% backward-compatible with `v0.1`–`v0.3` archives).
- **Dual Launch Entry**: double-click a Windows **`.lnk` Desktop shortcut** (runs `xce-gui.exe --run` with **zero console flash**) or click **Launch** inside the GUI **Apps** tab — both share `xce run`.
- **LRU Warm Cache**: default **`2.00 GB` / `7 days`** retention (adjustable in Settings) so frequently used apps launch instantaneously, while idle unlocked caches auto-prune (active PID lockfile prevents evicting running apps).
- **Overlay Differential Saves**: files added, modified, or deleted during execution are saved separately under `%LOCALAPPDATA%\xce\app_data\<id>\` and re-applied on cold unpack — cache cleanup **never deletes** your app settings or save data.

## Compression Engines (All 100% Bit-Exact Lossless)
- **Smart Routing**: classifies every file (`Jpeg`, `StructuredJsonl`, `Csv`, `RawMediaBmpWav`, `X86Binary`, `HighEntropy`, `General`) and dispatches straight to its optimal pipeline.
- **Solid Cross-File Compression** (`--solid` / GUI toggle): groups and sorts similar files by `(class, extension, size)` into shared compression blocks with cached block decompression.
- **Specialized Lossless Media & Data Codecs**:
  - **JPEG Lossless Recompression** via Microsoft's pure-Rust [`lepton_jpeg`](https://github.com/microsoft/lepton_jpeg_rust) (round-trip verified before storing)
  - **Columnar JSONL & CSV/TSV** (dictionary + integer delta + exact line-ending/exception bypass)
  - **Uncompressed WAV (PCM) & BMP (BI_RGB)** channel de-interleave + 1st-order delta
- **5 Strength Modes**: **Fast** (`Zstd-3`), **Balanced** (`Zstd-9`), **Extreme** (`Zstd-19`), **Ultra** (bounded-RAM **parallel multi-chunk** `LZMA2-9e` / `BCJ2` / `Precomp`), **Max** (iterative multi-pass + bounded-RAM pure-integer PAQ8-core 12-model Context Mixing + `BCJ3` + `RecursiveChain`, **auto-stops at convergence** or optional `--time-budget <secs>`)
- **Windows Global `.xce` Association** (zero admin required via `HKCU\Software\Classes`): double-click any `.xce` to open in `xce-gui`, right-click **"Extract with XCE"** / **"Compress with XCE"**, and optional user `PATH` setup right inside **Settings** or `xce assoc --install`
- **FastCDC** cross-file deduplication (`256 KiB – 4 MiB` rolling Gear hash)
- **Reed-Solomon** recovery record (`--recovery 1..50`, `REC!` footer) with `repair` command
- **BLAKE3** verification on every chunk and every file + Zip Slip path traversal protection

## Build From Source

```bash
cargo test
cargo build --release --bins
```

Outputs:
- `target/release/xce` (`xce.exe` on Windows)
- `target/release/xce-gui` (`xce-gui.exe` on Windows)

## CLI Quickstart

```bash
# Launch interactive bilingual menu with File Explorer dialogs
xce

# Pack a project folder with Solid cross-file compression + Ultra mode + 10% recovery
xce pack ./my_folder -o backup.xce --mode ultra --solid --recovery 10

# Stream pack -> unpack across machines (no temp file)
xce pack ./my_folder -o - --stream | ssh user@host "xce unpack - -o ./restored --stream"

# Inspect, verify, and repair
xce list backup.xce
xce verify backup.xce
xce repair damaged.xce -o fixed.xce

# Register Windows global .xce association, right-click menu & user PATH (no admin required)
xce assoc --install --add-path
xce assoc --remove

# App Freezer: freeze a portable app + create Desktop shortcut, then launch & manage cache
xce freeze ./MyPortableApp -o MyPortableApp.xce --entry MyApp.exe --shortcut
xce apps
xce run MyPortableApp.xce
xce cache --status
xce cache --prune

# Encrypted vault (hides filenames & works with Reed-Solomon REC!)
xce pack ./secret_dir -o vault.xce --mode ultra --recovery 10 --password-prompt
xce unpack vault.xce -o ./restored --password-prompt

# Extract & inspect mainstream formats seamlessly
xce list bundle.7z
xce unpack archive.tar.gz -o ./extracted
```

> **Windows PowerShell 5.1 tip**: Use `cmd /c "xce.exe pack ... -o - --stream | xce.exe unpack - -o ... --stream"` for binary piping (PowerShell 5.1 converts piped stdout to text).

## Documentation
- [`.xce` v1 Format Specification](docs/spec/format-v1.md)

## License
MIT
