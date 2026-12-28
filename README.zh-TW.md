# XCE — 極限自適應壓縮引擎

[English README](README.md)

以 **100% 純 Rust** 打造的跨平台無損自適應壓縮工具，同時提供 **Windows 11 Fluent 桌面 UI 版（`xce-gui`）** 與 **CLI 命令列版（`xce`）**，兩者皆共用**繁體中文／English 即時切換**偏好（預設繁體中文）。

## 雙版本說明
- **`xce-gui.exe`（桌面 UI 版）**：免裝 Node / WebView2 / Electron；原生 `Segoe UI` + `Microsoft JhengHei` 字型、深淺色切換、拖拉檔案、5 段強度選擇、Solid / 去重 / Reed-Solomon 恢復記錄開關、即時結果卡片與一鍵 `.xce` 全域關聯設定。
- **`xce.exe`（CLI 命令列版）**：支援腳本化指令、`--stream` 串流管線、`--bandwidth <MB/s>` 自動選檔位；無參數啟動則進入雙語互動式檔案總管選單（`[6]` 切換語言並與桌面版同步）。

## 核心壓縮引擎（100% 位元級無損）
- **智慧精準分派**：自動辨識 `Jpeg`、`StructuredJsonl`、`Csv`、`RawMediaBmpWav`、`X86Binary`、`HighEntropy`、`General`，直接送入最適合管線，不浪費 CPU。
- **Solid 跨檔合併壓縮（`--solid`）**：依 `(類型, 副檔名, 大小)` 排序合併共用字典，搭配單區塊解壓快取，對專案資料夾效果顯著。
- **專屬媒體與資料無損濾鏡**：
  - **JPEG 無損重編碼**：Microsoft 官方純 Rust `lepton_jpeg`（壓縮當下逐位元驗證）
  - **JSONL / CSV 列式引擎**：字典編碼 + 整數 Delta + 例外行旁路保護
  - **未壓縮 WAV (PCM) / BMP (BI_RGB)**：通道分離 + 一階 Delta 差分
- **5 段壓縮強度**：`Fast` (`Zstd-3`)、`Balanced` (`Zstd-9`)、`Extreme` (`Zstd-19`)、**`Ultra`（多區塊並行 `LZMA2-9e` / `BCJ2`）**、**`Max`（迭代多層壓榨 + PAQ8 核心級 12 模型 Context Mixing + `BCJ3`，達極限點自動收斂停止）**。
- **安全與抗損**：**FastCDC** 內容去重、**Reed-Solomon** 恢復記錄（`--recovery 1..50` + `repair`）、全區塊 **BLAKE3** 校驗與 Zip Slip 防護。

## 本機實測亮點
- **`enwik9`（1.00 GB 英文維基百科 XML）**：
  - 官方 `enwik9.zip`：`322.59 MB`（`32.26%`）
  - `XCE Fast`：**`320.58 MB`（`32.06%`）**（`9.95 s`，`100.5 MB/s`）
  - `XCE Balanced`：**`295.04 MB`（`29.50%`）**（`33.75 s`）
  - **`XCE Ultra`（多區塊並行 ×4）**：**`219.76 MB`（`21.98%`）**（`265.42 s`，比 ZIP 小 **`102.83 MB`**！）
- `cloudtime.exe`（`12.96 MB`）→ **`2.85 MB`（`22.02%`，`5.81 s`）**
- `astrobox-creator-console.exe`（`26.62 MB`）→ **`11.85 MB`（`44.51%`，`12.83 s`）**
- `xce/src/`（19 個 Rust 檔，`242.77 KB`）→ 一般 `63.87 KB` vs **`--solid` `46.60 KB`（`19.20%`，再省 `27.0%`）**
- `sample.jpg`（`10.73 KB`）→ **`7.74 KB` payload（無損省 `27.9%`）**

## 常用 CLI 指令

```powershell
# 啟動互動式選單
xce

# 封存資料夾（Solid + Ultra + 10% 恢復記錄）
xce pack .\my_folder -o backup.xce --mode ultra --solid --recovery 10

# 終極迭代模式（--time-budget 0 代表自動壓到極限點停止）
xce pack .\my_file -o extreme.xce --mode max --time-budget 0

# 檢視、驗證、修復
xce list backup.xce
xce verify backup.xce
xce repair damaged.xce -o fixed.xce

# 註冊 Windows 全域 .xce 關聯、右鍵選單與使用者 PATH（免管理員）
xce assoc --install --add-path
xce assoc --remove
```

## 授權
MIT License
