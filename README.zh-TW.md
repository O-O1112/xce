<p align="center">
  <img src="docs/assets/hero-banner.svg" alt="XCE — 極限自適應壓縮引擎" width="100%" />
</p>

<p align="center">
  <a href="https://github.com/O-O1112/xce/releases"><img src="https://img.shields.io/github/v/release/O-O1112/xce?color=0ea5e9&label=Release" alt="Release" /></a>
  <img src="https://img.shields.io/badge/Core-100%25%20Pure%20Rust-f97316" alt="Pure Rust" />
  <img src="https://img.shields.io/badge/Platform-Windows%20%7C%20Linux%20%7C%20macOS-334155" alt="Platforms" />
  <img src="https://img.shields.io/badge/GUI-Win11%20Fluent%20%2B%20%E7%B9%81%E4%B8%AD-22c55e" alt="GUI" />
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-64748b" alt="MIT License" /></a>
</p>

<p align="center">
  <a href="README.md">English README</a> · <strong>繁體中文</strong> · <a href="https://o-o1112.github.io/xce/"><strong>官方網站與零上傳線上版</strong></a>
</p>

以 **100% 純 Rust** 打造的跨平台無損自適應壓縮工具，同時提供 **Windows 11 Fluent 桌面 UI 版（`xce-gui`）** 與 **CLI 命令列版（`xce`）**，兩者共用**繁體中文／English 即時切換**偏好（預設繁體中文）。

## 系統架構與管線總覽

<p align="center">
  <img src="docs/assets/xce-architecture.svg" alt="XCE 自適應無損壓縮管線" width="100%" />
</p>

## 實測數據與圖表

> 以下皆為本機 **Release 正式建置**實測結果（`Ryzen 7 5800H`、16 執行緒、15.3 GB RAM），所有封存檔皆通過 **100% 位元級無損驗證**（`BLAKE3` / `SHA-256`）。

### 1. Hutter Prize `enwik9`（1.00 GB 英文維基百科 XML）

<p align="center">
  <img src="docs/assets/benchmark-enwik9.svg" alt="enwik9 1.00 GB 壓縮對比圖表" width="100%" />
</p>

| 引擎 / 模式 | 壓後大小 | 壓縮率 | 壓縮耗時 | 處理速度 | 較官方 ZIP 差距 |
| :--- | :---: | :---: | :---: | :---: | :---: |
| 官方 `enwik9.zip`（ZIP） | `322.59 MB` | `32.26%` | — | — | 基準線 |
| **`XCE Fast`**（`Zstd-3`） | **`320.58 MB`** | **`32.06%`** | **`9.95 秒`** | **`100.5 MB/s`** | `-2.01 MB` |
| **`XCE Balanced`**（`Zstd-9`） | **`295.04 MB`** | **`29.50%`** | **`33.75 秒`** | **`29.6 MB/s`** | `-27.55 MB` |
| **`XCE Ultra v0.3`**（多區塊並行 ×4 `LZMA2-9e`） | `219.76 MB` | `21.98%` | `265.42 秒` | `3.8 MB/s` | `-102.83 MB`（再小 `31.9%`） |
| **`XCE Ultra v0.6`**（**`WRT+PPMd7`**） | **`198.53 MB`** | **`19.85%`** | **`383.23 秒`** | **`2.6 MB/s`** | **`-124.06 MB`（再小 `38.5%`）** |

*`XCE Ultra v0.6.0` 正式突破 `enwik9` 200 MB 大關（勝出區塊：`wrt+ppmd ×11`、`ppmd ×4`）。實測取捨說明：因 `PPMd7` 屬對稱型統計解碼（目前驗證為單執行緒逐塊解碼），完整 `BLAKE3` 驗證耗時為 **`147.87 秒`**（`6.8 MB/s`），相較純 `LZMA2` 的 **`10.53 秒`**（`95.0 MB/s`）較慢。*

### 2. 真實檔案壓縮率總覽

<p align="center">
  <img src="docs/assets/benchmark-real-world.svg" alt="XCE 真實檔案壓縮率長條圖" width="100%" />
</p>

| 測試檔案 / 資料集 | 原始大小 | 壓後大小 | 壓縮率 | 模式 / 獲勝策略 | 耗時 | 驗證狀態 |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| **`Gemini Desktop`**（459 檔，`v0.6.0`） | `840.81 MB` | **`178.34 MB`** | **`21.21%`（省 `78.8%`）** | `Ultra --solid`（四軸全開） | `254.39 秒` | BLAKE3 通過（`14.39 秒`） |
| **`agent-bento.exe`** | `9.31 MB` | **`1.76 MB`** | **`18.96%`（`5.29×`）** | `Max`（`lzma2+bcj2`） | `27.27 秒` | BLAKE3 通過 |
| **`cloudtime.exe`** | `12.96 MB` | **`2.85 MB`** | **`22.02%`（`4.55×`）** | `Ultra`（`lzma2+bcj2`） | **`5.81 秒`** | SHA-256 通過 |
| **`astrobox-creator-console.exe`** | `26.62 MB` | **`11.85 MB`** | **`44.51%`（`2.25×`）** | `Ultra`（`lzma2+bcj2`） | **`12.83 秒`** | SHA-256 通過 |
| **`xce/src/`**（19 個 Rust 檔，一般） | `242.77 KB` | `63.87 KB` | `26.31%` | `Ultra` | `0.13 秒` | BLAKE3 通過 |
| **`xce/src/`**（19 個 Rust 檔，`--solid`） | `242.77 KB` | **`46.60 KB`** | **`19.20%`（額外省 `27.0%`）** | `Ultra --solid` | `0.13 秒` | BLAKE3 通過 |
| **`sample.jpg`**（無損 JPEG 重編碼） | `10.73 KB` | **`7.74 KB` payload** | **`72.13%`（無損省 `27.9%`）** | `lepton_jpeg` | `0.01 秒` | SHA-256 通過 |
| **JSONL 日誌**（列式合成資料） | — | — | **`3.88%`** *（ZIP：`8.49%`）* | `JCL1` + `Zstd` | 編碼 `157.3 MB/s` | 位元一致 |

### 3. 版本演進與加速幅度

| 測試項目 | 早期單核排隊基準 | 並行競速版 | 智慧分派版（現行） | 總加速倍數 |
| :--- | :---: | :---: | :---: | :---: |
| **`cloudtime.exe`**（`Ultra`，`2.85 MB`） | `42.98 秒` | `8.89 秒` | **`5.81 秒`** | **`7.4×` 加速** |
| **`astrobox-creator-console.exe`**（`Ultra`，`11.85 MB`） | `75.06 秒` | — | **`12.83 秒`** | **`5.85×` 加速** |
| **JSONL 列式編碼速度** | `36.0 MB/s` | — | **`157.3 MB/s`** | **`4.37×` 加速** |
| **JSONL 列式解碼速度** | `401.2 MB/s` | — | **`572.5 MB/s`** | **`1.43×` 加速** |

## 多軸解構壓縮引擎（`v0.6.0`）
四條正交壓縮軸嚴格遵守「變小才採用、100% 位元級無損」，完整向後相容 `v0.1`–`v0.5` 封存檔：
- **軸 1 — 跨檔／跨版本去重與差分（`CodecId::Delta = 16`）**：全檔 `BLAKE3` 去重＋抗位移 Gear rolling hash 二進位 Delta（`32B` 錨點、同名成對優先）。`Google\Gemini`（`app-1.29.2` → `1.29.3`）實測：`GeminiConnector.exe` **`23.06 MB → 1.45 KB`**、`gemini_native.node` **`7.53 MB → 1.65 KB`**、`resources.pak` **`13.23 MB → 129.42 KB`**、`dxcompiler.dll` **`25.80 MB → 4.75 MB`**、`Gemini.exe` **`251.33 MB → 54.92 MB`**。
- **軸 2 — 結構／語言預處理（`WRT1`，`CodecId 17/19`）**：雙射動態詞彙與 XML 標籤轉換後接 `LZMA2-9e` 或 `PPMd7`。實測 `LICENSES.chromium.html`（`5.65 MB → 149.76 KB`，`2.65%`）、`gemini.log.1`（`5.24 MB → 56.40 KB`，`1.08%`）。
- **軸 3 — 統計模型（`PPMd7`，`CodecId 18/19`）**：純 Rust `ppmd-rust` 統計建模。在 `enwik9` 上贏下 **15/15 全部區塊**，將 1.00 GB 維基百科壓進 **`198.53 MB`**。
- **軸 4 — 超大字典視窗（`LZMA2-9e` 最高 `256 MiB`）**：`Ultra`/`Max` 遇 `≥ 64 MiB` 輸入自動啟用。

## 加密保險箱與主流格式解壓（`v0.5.0`）
- **軍事級加密保險箱**（`XChaCha20-Poly1305` + `Argon2id` + `zeroize`，`FLAG_ENCRYPTED = 0x0008`）：
  - 同時加密**每個區塊內容與整份檔名索引**（無密碼連裡面有幾個檔、叫什麼名字都看不到）。
  - 完整相容 **`Reed-Solomon REC!`** 恢復記錄：壞軌時先數學修復密文，再用密碼解開並通過 AEAD + BLAKE3 驗證。
  - CLI 支援 `--password-prompt`（終端機隱藏輸入）與 `XCE_PASSWORD`；GUI 壓縮／解壓／檢視頁皆內建遮蔽密碼欄。
- **主流格式統一解壓與檢視**（全格式皆套用 Zip Slip 目錄穿越防護）：
  - **`.zip`**（含密碼保護 ZIP）、**`.7z`**（純 Rust `sevenz-rust2`，含 AES-256 密碼 `.7z`）、**`.tar` / `.tar.gz` / `.tgz` / `.tar.zst` / `.tar.xz`**，以及選配 **`.rar`**（`cargo build --release --features rar`）。

## App Freezer（`v0.4.1` — 應用冷凍庫與隨點即解啟動器）
- **壓縮待機、隨點即解**：將中小型可攜式 App 資料夾（`Ultra` / `Balanced` + `Solid` + `FastCDC`）冷凍成含 `AppMeta` 的 `.xce`（100% 相容既有 `v0.1`–`v0.3` 封存檔）。
- **雙啟動入口**：支援 **Windows 桌面 `.lnk` 捷徑**（透過 `xce-gui.exe --run` 做到**零黑窗閃爍**）與 **GUI「應用庫」分頁卡片**，底層共用 `xce run`。
- **LRU 智慧快取**：預設上限 **`2.00 GB` / `7 天`**（可於設定頁調整），常開秒開、冷門自動回收，並以 `.xce_running.lock` 保護執行中快取不被誤刪。
- **Overlay 差異存檔保護**：執行期間新增／修改／刪除的檔案獨立存於 `%LOCALAPPDATA%\xce\app_data\<id>\`，下次冷解壓自動覆蓋還原；清理快取**絕不刪除設定與存檔**。

## 雙版本說明
- **`xce-gui.exe`（桌面 UI 版）**：免裝 Node / WebView2 / Electron；原生 `Segoe UI` + `Microsoft JhengHei` 字型、深淺色切換、手繪 Fluent 滑桿與側邊向量圖示、**「應用庫」分頁**、拖拉檔案、5 段強度選擇、Solid / 去重 / Reed-Solomon 恢復記錄開關、即時結果卡片與一鍵 `.xce` 全域關聯設定。
- **`xce.exe`（CLI 命令列版）**：支援腳本化指令、`--stream` 串流管線、`--bandwidth <MB/s>` 自動選檔位、**`freeze` / `run` / `apps` / `cache`** 冷凍庫指令；無參數啟動則進入雙語互動式檔案總管選單（`[6]` 切換語言並與桌面版同步）。

## 核心壓縮引擎（100% 位元級無損）
- **智慧精準分派**：自動辨識 `Jpeg`、`StructuredJsonl`、`Csv`、`RawMediaBmpWav`、`X86Binary`、`HighEntropy`、`General`，直接送入最適合管線，不浪費 CPU。
- **Solid 跨檔合併壓縮（`--solid`）**：依 `(類型, 副檔名, 大小)` 排序合併共用字典，搭配單區塊解壓快取，對專案資料夾效果顯著。
- **專屬媒體與資料無損濾鏡**：
  - **JPEG 無損重編碼**：Microsoft 官方純 Rust `lepton_jpeg`（壓縮當下逐位元驗證）
  - **JSONL / CSV 列式引擎**：字典編碼 + 整數 Delta + 例外行旁路保護
  - **未壓縮 WAV (PCM) / BMP (BI_RGB)**：通道分離 + 一階 Delta 差分
- **5 段壓縮強度**：`Fast` (`Zstd-3`)、`Balanced` (`Zstd-9`)、`Extreme` (`Zstd-19`)、**`Ultra`（多區塊並行 `LZMA2-9e` / `BCJ2`）**、**`Max`（迭代多層壓榨 + PAQ8 核心級 12 模型 Context Mixing + `BCJ3`，達極限點自動收斂停止）**。
- **安全與抗損**：**FastCDC** 內容去重、**Reed-Solomon** 恢復記錄（`--recovery 1..50` + `repair`）、全區塊 **BLAKE3** 校驗與 Zip Slip 防護。

## 常用 CLI 指令

```powershell
# 啟動雙語互動式選單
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

# App Freezer：冷凍可攜式 App（附桌面捷徑）、啟動與管理 LRU 快取
xce freeze .\MyPortableApp -o MyPortableApp.xce --entry MyApp.exe --shortcut
xce apps
xce run MyPortableApp.xce
xce cache --status
xce cache --prune

# 加密保險箱（隱藏檔名、可搭配 Reed-Solomon 恢復記錄）
xce pack .\secret_dir -o vault.xce --mode ultra --recovery 10 --password-prompt
xce unpack vault.xce -o .\restored --password-prompt

# 統一檢視與解壓既有格式
xce list bundle.7z
xce unpack archive.tar.gz -o .\extracted
```

## 授權
MIT License
