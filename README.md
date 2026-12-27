# XCE — eXtreme Compression Engine

A portable, pure-Rust adaptive lossless compressor shipping **both a native desktop GUI (`xce-gui`) and a fast CLI (`xce`)**.

## Downloads & Editions
- **`xce-gui`** — Native desktop app (`eframe / egui`, no Node/WebView2/Electron required): drag & drop files or folders, native File Explorer dialogs, 5-level strength selector, dedup & Reed-Solomon sliders, live progress, inspect table, and one-click repair.
- **`xce`** — Scriptable CLI + interactive terminal menu (when launched with no arguments), with `--stream` stdin/stdout piping and `--bandwidth <MB/s>` auto-tuning.

## Compression Engines (All 100% Bit-Exact Lossless)
- **Fast** (`Zstd-3`), **Balanced** (`Zstd-9`), **Extreme** (`Zstd-19`)
- **Ultra** (parallel `std::thread::scope` race): `Zstd-22 LDM` + `LZMA2-9e` + `x86 BCJ` + **`BCJ2` 4-stream** + **`Precomp` (zlib/gzip)** + **Columnar JSONL**
- **Max** (parallel `Ultra` + bounded-RAM pure-integer **PAQ8-core 12-model Context Mixing** + **BCJ3** hybrid per-stream `min(CM, LZMA2)`)
- **FastCDC** cross-file deduplication (`256 KiB – 4 MiB` rolling Gear hash)
- **Reed-Solomon** recovery record (`--recovery 1..50`, `REC!` footer) with `repair` command
- **BLAKE3** verification on every chunk and every file + Zip Slip path traversal protection

## Real-World Highlights (Local Release Builds)
- `cloudtime.exe` (`12.96 MB`) -> **`2.85 MB` (`22.02%`, 4.55x smaller)** in **`8.89 s`** (`Ultra`, `lzma2+bcj2`)
- `astrobox-creator-console.exe` (`26.62 MB`) -> **`11.85 MB` (`44.51%`)** (`lzma2+bcj2`, smaller than raw C `liblzma -9e + BCJ`)
- Structured JSONL logs -> **`3.88%`** ratio with zero-allocation columnar encoding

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

# Pack with parallel Ultra mode and 10% Reed-Solomon recovery record
xce pack ./my_folder -o backup.xce --mode ultra --recovery 10

# Stream pack -> unpack across machines (no temp file)
xce pack ./my_folder -o - --stream | ssh user@host "xce unpack - -o ./restored --stream"

# Inspect, verify, and repair
xce list backup.xce
xce verify backup.xce
xce repair damaged.xce -o fixed.xce
```

> **Windows PowerShell 5.1 tip**: Use `cmd /c "xce.exe pack ... -o - --stream | xce.exe unpack - -o ... --stream"` for binary piping (PowerShell 5.1 converts piped stdout to text).

## Documentation
- [`.xce` v1 Format Specification](docs/spec/format-v1.md)

## License
MIT
