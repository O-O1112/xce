# xpack Phase 1 MVP 驗證記錄

## 完成項目
- 建立 `xpack`（暫名，副檔名 `.xpk`）Rust 核心 CLI 專案。
- 完成 `.xpk` v1 二進位容器格式、BLAKE3 全區塊與全檔案校驗、Zip Slip 路徑穿越防護。
- 完成 `classifier.rs`（Shannon 熵值偵測 + JSONL 結構探測）、`codec_zstd.rs`（多執行緒 Zstd + 頻寬自動選檔位）、`codec_jsonl.rs`（3 版位元級無損列式 + 字典 + Delta + 例外行旁路保護）。
- 完成 `pack` / `unpack` / `list` / `verify` / `bench` 五大指令與 `README.md`、`docs/spec/format-v1.md`。

## 驗證結果
1. **整合測試 `cargo test`**：`2 passed; 0 failed`（含 CRLF、異常空白、非 JSON 錯誤行、空檔、混合目錄、1-bit 竄改攔截）。
   - 測試過程成功抓出 `zstd::bulk::Decompressor::decompress` 的容量參數未驗證精確解壓長度的隱患，已於 `codec_zstd.rs` 與 `codec_jsonl.rs` 補上精確長度檢查。
2. **Release 建置**：`cargo build --release` 成功產出 `target/release/xpack.exe`（零 warning）。
3. **CLI 端對端煙霧測試**：`pack`（`27.50 KB → 169 B` payload / `541 B` 整包）→ `list` → `verify` → `unpack` → `SHA256 match: True`。
4. **Rust 本機 Benchmark（10 GB @ 10 MB/s 推算）**：
   - 純 JSON/Log：`xpack JSONL列式 (3版)` 壓縮率 **`3.88%`（388 MB）**，贏過 ZIP（849 MB）、Zstd-3（1,147 MB）、Zstd-9（851 MB）；解壓 **`401.2 MB/s`**；編碼速度目前 **`36.0 MB/s`**（列式 parser 仍有很大最佳化空間）。
   - 混合日常檔：`xpack 自適應 (1+3純無損)` 壓縮率 **`58.12%`（5,812 MB）**、解壓 **`1,482.1 MB/s`**、串流總計 **`581.2 s`**（優於 ZIP 598.8 s、單塊 Zstd-3 603.7 s 與 Store 1,000 s）。
