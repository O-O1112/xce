# XCE — eXtreme Compression Engine

[繁體中文說明](README.zh-TW.md)

A portable, pure-Rust adaptive lossless compressor shipping **both a native desktop GUI (`xce-gui`) and a fast CLI (`xce`)**.

## Downloads & Editions
- **`xce-gui`** — Native desktop app (`eframe / egui`, no Node/WebView2/Electron required): drag & drop files or folders, native File Explorer dialogs, 5-level strength selector, dedup & Reed-Solomon sliders, live progress, inspect table, and one-click repair.
- **`xce`** — Scriptable CLI + interactive terminal menu (when launched with no arguments), with `--stream` stdin/stdout piping and `--bandwidth <MB/s>` auto-tuning.

## Compression Engines (All 100% Bit-Exact Lossless)
- **Smart Routing** (no wasteful full-ensemble racing): classifies every file (`Jpeg`, `StructuredJsonl`, `Csv`, `RawMediaBmpWav`, `X86Binary`, `HighEntropy`, `General`) and dispatches straight to its optimal pipeline.
- **Solid Cross-File Compression** (`--solid` / GUI toggle): groups and sorts similar files by `(class, extension, size)` into shared compression blocks with cached block decompression.
- **Specialized Lossless Media & Data Codecs**:
  - **JPEG Lossless Recompression** via Microsoft's pure-Rust [`lepton_jpeg`](https://github.com/microsoft/lepton_jpeg_rust) (round-trip verified before storing)
  - **Columnar JSONL & CSV/TSV** (dictionary + integer delta + exact line-ending/exception bypass)
  - **Uncompressed WAV (PCM) & BMP (BI_RGB)** channel de-interleave + 1st-order delta
- **Modes**: **Fast** (`Zstd-3`), **Balanced** (`Zstd-9`), **Extreme** (`Zstd-19`), **Ultra** (bounded-RAM **parallel multi-chunk** `LZMA2-9e` / `BCJ2` / `Precomp`), **Max** (iterative multi-pass + bounded-RAM pure-integer PAQ8-core 12-model Context Mixing + `BCJ3` + `RecursiveChain`, **auto-stops at convergence** or optional `--time-budget <secs>`)
- **Windows Global `.xce` Association** (zero admin required via `HKCU\Software\Classes`): double-click any `.xce` to open in `xce-gui`, right-click **"Extract with XCE"** / **"Compress with XCE"**, and optional user `PATH` setup right inside **Settings** or `xce assoc --install`
- **FastCDC** cross-file deduplication (`256 KiB – 4 MiB` rolling Gear hash)
- **Reed-Solomon** recovery record (`--recovery 1..50`, `REC!` footer) with `repair` command
- **BLAKE3** verification on every chunk and every file + Zip Slip path traversal protection

## Real-World Highlights (Local Release Builds)
- **`enwik9` (1.00 GB English Wikipedia XML, Hutter Prize corpus)**:
  - Official `enwik9.zip` (ZIP): `322.59 MB` (`32.26%`)
  - `XCE Fast` (`Zstd-3`): **`320.58 MB` (`32.06%`)** in **`9.95 s`** (`100.5 MB/s`)
  - `XCE Balanced` (`Zstd-9`): **`295.04 MB` (`29.50%`)** in **`33.75 s`** (`29.6 MB/s`)
  - `XCE Ultra` (parallel ×4 `LZMA2-9e`): **`219.76 MB` (`21.98%`)** in **`265.42 s`** (`-102.83 MB` smaller than ZIP!)
- `cloudtime.exe` (`12.96 MB`) -> **`2.85 MB` (`22.02%`, 4.55x smaller)** in **`5.81 s`** (`Ultra`, `lzma2+bcj2`)
- `astrobox-creator-console.exe` (`26.62 MB`) -> **`11.85 MB` (`44.51%`)** in **`12.83 s`** (`lzma2+bcj2`)
- `xce/src/` (19 Rust files, `242.77 KB`) -> `63.87 KB` normal vs **`46.60 KB` (`19.20%`)** with `--solid` (`-27.0%`)
- `sample.jpg` (`10.73 KB`) -> **`7.74 KB` payload (`-27.9%` lossless)** via `lepton_jpeg`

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
# Launch interactive English menu with File Explorer dialogs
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
```

> **Windows PowerShell 5.1 tip**: Use `cmd /c "xce.exe pack ... -o - --stream | xce.exe unpack - -o ... --stream"` for binary piping (PowerShell 5.1 converts piped stdout to text).

## Documentation
- [`.xce` v1 Format Specification](docs/spec/format-v1.md)

## License
MIT
