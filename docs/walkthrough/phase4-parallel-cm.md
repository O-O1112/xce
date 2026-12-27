# XCE 並行競速加速與安全 Context Mixing（`Max`）驗證記錄

## 完成項目
- `src/codec_cm.rs`：純 Rust 7 模型（Order-0/1/2/3/4/6 + 4 MiB Match）Context Mixing + 整數 Logistic Mixer + SSE 校準 + Witten-Neal-Cleary 32-bit 算術編碼器（**全整數零浮點、固定約 20 MiB RAM 上限**，全平台決定性一致、不 OOM 不當機）。
- `src/lib.rs`：`Mode::Ultra` / `Mode::Max` 全面改為 **`std::thread::scope` 並行全引擎競速**，進度條啟用 **`enable_steady_tick(200ms)`** 即時跳秒並顯示 `{done}/{total} | best: <codec> <size>`。
- `src/ui.rs` / `src/main.rs`：完整 5 級單調強度階梯（`Fast` < `Balanced` < `Extreme` < `Ultra` < `Max` + `Auto`）。

## 實測結果（`cloudtime.exe`, `12.96 MB`）
| 模式 | 壓後大小 | 壓縮率 | 耗時 | 較舊版加速 |
| :--- | :---: | :---: | :---: | :---: |
| 舊 `Ultra`（單核排隊） | 2.85 MB | 22.02% | 42.98 s | 基準 |
| **新並行 `Ultra`** | **2.85 MB** | **22.02%** | **8.89 s** | **4.83× 更快** |
| **新 `Max`（並行 + CM）** | **2.85 MB** | **22.02%** | **17.50 s** | **2.46× 更快** |

- `cargo test`：`10 passed; 0 failed`（含 CM 文字、高熵 E3 邊界、全 0、全 `0xFF`、空檔）。
- `verify`：`0.17 s`（`74.4 MB/s`）；`unpack`：`0.18 s`（`72.8 MB/s`）；`SHA256 match: True`。
- 單檔體積：**`2.25 MB`**（零外部執行檔依賴）。
