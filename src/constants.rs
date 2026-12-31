/// 正式專案名稱與格式常數；所有識別字統一由此處定義。
pub const APP_NAME: &str = "xce";
pub const DEFAULT_EXT: &str = "xce";
pub const FILE_MAGIC: &[u8; 4] = b"XCE\x01";
pub const FOOTER_MAGIC: &[u8; 4] = b"XCE!";
pub const REC_MAGIC: &[u8; 4] = b"REC!";
pub const FORMAT_VERSION: u16 = 1;

/// Header flags（位元遮罩，向後相容 v1）。
pub const FLAG_STREAM: u16 = 0x0001;
pub const FLAG_RECOVERY: u16 = 0x0002;
pub const FLAG_SOLID: u16 = 0x0004;
pub const FLAG_ENCRYPTED: u16 = 0x0008;

/// 串流模式 frame 標籤。
pub const STREAM_FRAME_FILE_START: u8 = 1;
pub const STREAM_FRAME_CHUNK: u8 = 2;
pub const STREAM_FRAME_FILE_END: u8 = 3;
pub const STREAM_FRAME_EOF: u8 = 0xFF;

/// 單一 Chunk 的最大未壓縮大小（一般模式 16 MiB；Ultra 模式 64 MiB 減少邊界損失）。
pub const CHUNK_SIZE: usize = 16 * 1024 * 1024;
pub const ULTRA_CHUNK_SIZE: usize = 64 * 1024 * 1024;

/// 分類器抽樣前綴大小（64 KiB）。
pub const PROBE_SIZE: usize = 64 * 1024;

/// Shannon 熵值高於此門檻（bits/byte）視為已壓縮或高熵資料，預設直接 Store 不浪費 CPU。
pub const HIGH_ENTROPY_THRESHOLD: f64 = 7.80;
