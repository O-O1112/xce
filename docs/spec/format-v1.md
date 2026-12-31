# `.xce` v1 容器格式規格書（含跨平台 1 + 3 擴充）

> 正式名稱：`xce` / `.xce`（統一由 `src/constants.rs` 定義）。所有整數一律為小端序（Little-Endian），路徑分隔符統一為 `/`。

## 1. 一般封存檔配置

```text
[Header (8B)] [Chunk 0] [Chunk 1] ... [Central Index] [Footer (12B)] [可選: Recovery Section + REC! Footer (36B)]
```

### Header（8 bytes）
| 欄位 | 長度 | 說明 |
| :--- | :---: | :--- |
| `magic` | 4B | 固定 `XCE\x01` |
| `version` | 2B | `u16 LE`，目前為 `1` |
| `flags` | 2B | `0x0001 = FLAG_STREAM`, `0x0002 = FLAG_RECOVERY`, `0x0004 = FLAG_SOLID`, `0x0008 = FLAG_ENCRYPTED` |

### CodecId 定義
| ID | 名稱 | 說明 |
| :---: | :--- | :--- |
| `0` | `Store` | 原始直存（高熵已壓縮資料／防負壓縮） |
| `1` | `Zstd` | 多執行緒 Zstandard |
| `2` | `ColumnarJsonl` | `JCL1` 位元級無損列式＋字典＋Delta＋例外行旁路＋Zstd |
| `3` | `MediaLossy` | 保留欄位（未來可選影音瘦身） |
| `4` | `ZstdBcj` | 可逆 x86 `E8/E9` BCJ 濾鏡後接 Zstd |
| `5` | `Lzma2` | 純 Rust LZMA2-9e（`nice_len=273`, `depth_limit=512`, `dict_size` 最高 `256 MiB`, payload 前 4B 存 `dict_size`） |
| `6` | `Lzma2Bcj` | 可逆 x86 `E8/E9` BCJ 濾鏡後接純 Rust LZMA2-9e |
| `7` | `Lzma2Bcj2` | 純 Rust 四軌可逆 `BCJ2`（`main` / `CALL` / `JMP+Jcc` / `flags`）各軌獨立 LZMA2-9e |
| `8` | `PrecompLzma2` | 純 Rust `precomp` 內嵌 `zlib`/`gzip` 精確重編展開攤平後接 LZMA2-9e |
| `9` | `Cm` | 純 Rust PAQ8 核心級 12 模型 Context Mixing（256-state + StateMap + 雙層 APM + 4 槽 16 MiB Match + 32-bit 算術編碼） |
| `10` | `CmBcj` | 可逆 x86 `E8/E9` BCJ 濾鏡後接純 Rust PAQ8 核心級 12 模型 Context Mixing |
| `11` | `MaxBcj2` | `BCJ3` 四軌混合（每軌獨立擇優 `LZMA2-9e` 或 `CM`，保證 ≤ `lzma2+bcj2`） |
| `12` | `ColumnarCsv` | `CSV1` 純 Rust CSV/TSV 列式＋整數 Delta＋字典＋例外行旁路＋Zstd/LZMA2 |
| `13` | `RawMediaDelta` | `RMD1` 未壓縮 PCM WAV / BI_RGB BMP 保留檔頭＋通道分離＋一階 Delta＋Zstd/LZMA2 |
| `14` | `LeptonJpeg` | Microsoft 官方純 Rust `lepton_jpeg` 100% 位元級無損 JPEG 重編碼 |
| `15` | `RecursiveChain` | `Max` 迭代極限壓榨封裝：`inner_codec(1B)` + `inner_raw_len(u64)` + `inner_comp_len(u64)` + `outer_codec(1B)` + `outer_payload`（最多 4 層，達極限點自動收斂停止） |
| `16` | `Delta` | `DELT` 抗位移跨檔二進位差分（`32B` 錨點 + `COPY/LIT` 指令流）後接 `LZMA2-9e`；由 `FileEntry.delta_base` 指向同封存檔基準檔路徑 |
| `17` | `WrtLzma2` | `WRT1` 雙射動態詞彙與 XML 標籤轉換（`0x80..=0xFD` 單 byte、`0xFE` 雙 byte、`0xFF` 跳脫）後接 `LZMA2-9e` |
| `18` | `Ppmd` | 純 Rust `PPMd7` 統計壓縮模型（`order (1B) + mem_size (u32 LE)` 標頭 + `ppmd-rust` 編碼流） |
| `19` | `WrtPpmd` | `WRT1` 雙射動態詞彙／XML 標籤轉換後接純 Rust `PPMd7` |

## 2. 串流模式 Frame 格式（`flags & 0x0001`）
不依賴 `seek`，支援 `stdin`/`stdout` 即時管線：
- `0x01 FILE_START`: `path_len (u32)` + `rel_path (UTF-8)` + `orig_size (u64)` + `mtime_flag (u8)` + `[mtime (i64)]`
- `0x02 CHUNK`: `codec_id (u8)` + `raw_len (u64)` + `comp_len (u64)` + `raw_blake3 (32B)` + `payload`
- `0x03 FILE_END`: `full_blake3 (32B)`
- `0xFF EOF`: 串流結束

## 3. Reed-Solomon 恢復記錄（`flags & 0x0002`）
附掛於主封存檔（`0..main_len`）之後，採用純 Rust GF(2⁸) Reed-Solomon（`DATA_SHARDS = 16`, `parity_shards = 1..32`）：
- 每個 stripe 記錄：`data_hashes (16 × 32B)` + `parity_hashes (P × 32B)` + `parity_data (P × shard_size)`。
- 尾端 `REC!` Footer（36B）：`main_len (u64)` + `shard_size (u64)` + `data_shards (u16)` + `parity_shards (u16)` + `num_stripes (u32)` + `meta_blake3_8 (8B)` + `"REC!" (4B)`。

## 4. App Freezer 選填索引欄位（`v0.4.0` 向後相容擴充）
一般 JSON `ArchiveIndex` 內可選填 `app` 物件（舊版封存檔自動省略／反序列化為 `None`，不影響 `FILE_MAGIC` 或 `FORMAT_VERSION`）：
- `id`: 唯一識別碼，用來穩定配對 `%LOCALAPPDATA%\xce\run_cache\<id>\` 與 `app_data\<id>\`
- `name`: 顯示名稱
- `entry_exe`: 封存檔內相對入口執行檔路徑（統一使用 `/`）
- `default_args`: 啟動預設參數陣列
- `working_dir`: 相對工作目錄（空白則取 `entry_exe` 所在資料夾）
- `overlay_save`: 是否啟用執行結束後的 Overlay 差異存檔保護（預設 `true`）

## 5. 加密保險箱格式（`flags & 0x0008`，`v0.5.0`）
當 `FLAG_ENCRYPTED` 啟用時，緊接 8B Header 寫入 **32B CryptoHeader**：
- `kdf_id (u8)`: `1 = Argon2id`
- `reserved (3B)`: 固定 `0`
- `mem_kib (u32 LE)`: 預設 `65536`（64 MiB）
- `iters (u32 LE)`: 預設 `3`
- `lanes (u32 LE)`: 預設 `1`
- `salt (16B)`: 每顆封存檔獨立 CSPRNG 隨機鹽值

所有區塊 payload 與壓縮後的 `ArchiveIndex`（含 `raw_json_len`、`blake3` 與壓縮資料，完全隱藏檔名、檔案數與 `AppMeta`）皆以 **`XChaCha20-Poly1305` AEAD** 獨立 `24B` 隨機 nonce 加密，並綁定 AAD（偏移、codec、原始長度、hash）防區塊調換。可與 `REC!` Reed-Solomon 恢復記錄同時使用（先加密再附加恢復記錄）。

## 6. 多軸解構選填索引欄位（`v0.6.0` 向後相容擴充）
`FileEntry` 內可選填 `delta_base: Option<String>`（`#[serde(default, skip_serializing_if = "Option::is_none")]`）：
- 當某檔案採用 `CodecId::Delta`（`16`）編碼時，記錄同封存檔內的基準檔案相對路徑（以 `/` 分隔）。
- 舊版封存檔自動反序列化為 `None`，不影響 `FILE_MAGIC` 或 `FORMAT_VERSION`；若同一 Delta 檔案出現完全相同副本，全檔 `BLAKE3` 去重會一併保留 `delta_base` 參照。
