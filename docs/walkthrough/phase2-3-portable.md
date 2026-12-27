# XCE 跨平台 1 + 3 升級驗證記錄

## 新增模組與能力（100% 純 Rust、零外部執行檔依賴）
- `--stream` 跨平台串流管線：`pack -o - --stream` → `unpack - --stream`（邊壓、邊傳、邊解、邊做 BLAKE3 驗證，無需 `seek`）。
- `src/dedup.rs`：純 Rust Normalized FastCDC 內容定義分塊跨檔去重（256 KiB ~ 4 MiB，64B 視窗預熱）。
- `src/codec_bcj.rs`：純 Rust 可逆 x86 `E8/E9`（CALL/JMP）BCJ 執行檔濾鏡（`CodecId::ZstdBcj = 4`）。
- `src/recovery.rs`：純 Rust GF(2⁸) Reed-Solomon 恢復記錄（`--recovery <1..50>`，`REC!` footer）與 `xce repair` 自動修復＋重驗指令。

## 實機驗證結果
1. **`cargo test`**：`6 passed; 0 failed`（含原有 2 項 + 串流管線 + FastCDC 位移前綴去重 + BCJ 雙射可逆 + RS 256B 毀損修復）。
2. **`cargo build --release`**：零警告編譯通過。
3. **CLI 實機管線煙霧測試**（用 `xce.exe` 封存 `app.jsonl` + 兩份 `xce.exe` 副本，共 `4.39 MB`）：
   - 真實二進位管線（`cmd /c "xce pack ... -o - --stream | xce unpack - ... --stream"`）：`4.39 MB → 1.78 MB (40.65%)`，`STREAM PIPE SHA256 match: True`。
   - 一般封存（開啟去重 + BCJ + `--recovery 10`）：`4.39 MB → 998.19 KB (22.76%)`，FastCDC 命中 3 個區塊省下 `885.90 KB`！
   - 故意破壞 `512` 個連續 bytes → `verify` 報錯攔截（exit 1）→ `repair` 重建 1 個損壞 shard 並通過完整 BLAKE3 驗證 → 解壓 `REPAIRED SHA256 match: True`。
