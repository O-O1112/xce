use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::codec_zstd;
use crate::constants::{
    APP_NAME, FILE_MAGIC, FLAG_ENCRYPTED, FOOTER_MAGIC, FORMAT_VERSION, STREAM_FRAME_CHUNK,
    STREAM_FRAME_EOF, STREAM_FRAME_FILE_END, STREAM_FRAME_FILE_START,
};
use crate::crypto::{CryptoContext, CryptoHeader, CRYPTO_HEADER_LEN, ERR_PASSWORD_REQUIRED};
use crate::recovery::try_read_recovery_meta;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u8)]
pub enum CodecId {
    Store = 0,
    Zstd = 1,
    ColumnarJsonl = 2,
    MediaLossy = 3,
    ZstdBcj = 4,
    Lzma2 = 5,
    Lzma2Bcj = 6,
    Lzma2Bcj2 = 7,
    PrecompLzma2 = 8,
    Cm = 9,
    CmBcj = 10,
    MaxBcj2 = 11,
    ColumnarCsv = 12,
    RawMediaDelta = 13,
    LeptonJpeg = 14,
    RecursiveChain = 15,
    Delta = 16,
    WrtLzma2 = 17,
    Ppmd = 18,
    WrtPpmd = 19,
}

impl CodecId {
    pub fn from_u8(v: u8) -> Result<Self> {
        match v {
            0 => Ok(CodecId::Store),
            1 => Ok(CodecId::Zstd),
            2 => Ok(CodecId::ColumnarJsonl),
            3 => Ok(CodecId::MediaLossy),
            4 => Ok(CodecId::ZstdBcj),
            5 => Ok(CodecId::Lzma2),
            6 => Ok(CodecId::Lzma2Bcj),
            7 => Ok(CodecId::Lzma2Bcj2),
            8 => Ok(CodecId::PrecompLzma2),
            9 => Ok(CodecId::Cm),
            10 => Ok(CodecId::CmBcj),
            11 => Ok(CodecId::MaxBcj2),
            12 => Ok(CodecId::ColumnarCsv),
            13 => Ok(CodecId::RawMediaDelta),
            14 => Ok(CodecId::LeptonJpeg),
            15 => Ok(CodecId::RecursiveChain),
            16 => Ok(CodecId::Delta),
            17 => Ok(CodecId::WrtLzma2),
            18 => Ok(CodecId::Ppmd),
            19 => Ok(CodecId::WrtPpmd),
            other => bail!("不支援的 codec_id: {other}"),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            CodecId::Store => "store",
            CodecId::Zstd => "zstd",
            CodecId::ColumnarJsonl => "jsonl-col",
            CodecId::MediaLossy => "media-lossy",
            CodecId::ZstdBcj => "zstd+bcj",
            CodecId::Lzma2 => "lzma2",
            CodecId::Lzma2Bcj => "lzma2+bcj",
            CodecId::Lzma2Bcj2 => "lzma2+bcj2",
            CodecId::PrecompLzma2 => "precomp+lzma2",
            CodecId::Cm => "cm",
            CodecId::CmBcj => "cm+bcj",
            CodecId::MaxBcj2 => "max-bcj2",
            CodecId::ColumnarCsv => "csv-col",
            CodecId::RawMediaDelta => "rawmedia",
            CodecId::LeptonJpeg => "lepton-jpg",
            CodecId::RecursiveChain => "chain-max",
            CodecId::Delta => "delta+lzma2",
            CodecId::WrtLzma2 => "wrt+lzma2",
            CodecId::Ppmd => "ppmd",
            CodecId::WrtPpmd => "wrt+ppmd",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChunkRef {
    pub offset: u64,
    pub raw_len: u64,
    pub comp_len: u64,
    pub codec: CodecId,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileEntry {
    pub rel_path: String,
    pub orig_size: u64,
    pub full_blake3: String,
    pub mtime_secs: Option<i64>,
    pub lossy: bool,
    pub codec_summary: String,
    pub chunks: Vec<ChunkRef>,
    /// Solid 模式下，此檔案第一個 chunk 內的起始 byte 偏移量；舊版封存檔自動預設為 0。
    #[serde(default)]
    pub solid_offset: u64,
    /// Delta 模式下參考的基準檔案相對路徑；舊版封存檔自動預設為 None。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta_base: Option<String>,
}

fn default_true() -> bool {
    true
}

/// 隨點即解凍結 App 的啟動描述檔（選填，向後相容 v0.1–v0.3 封存檔）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppMeta {
    pub id: String,
    pub name: String,
    pub entry_exe: String,
    #[serde(default)]
    pub default_args: Vec<String>,
    #[serde(default)]
    pub working_dir: String,
    #[serde(default = "default_true")]
    pub overlay_save: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchiveIndex {
    pub created_with: String,
    pub entries: Vec<FileEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppMeta>,
}

impl ArchiveIndex {
    pub fn new(entries: Vec<FileEntry>) -> Self {
        Self {
            created_with: format!("{APP_NAME} v{}", env!("CARGO_PKG_VERSION")),
            entries,
            app: None,
        }
    }

    pub fn with_app(entries: Vec<FileEntry>, app: Option<AppMeta>) -> Self {
        Self {
            created_with: format!("{APP_NAME} v{}", env!("CARGO_PKG_VERSION")),
            entries,
            app,
        }
    }
}

/// 寫入封存檔檔頭（8 bytes），可指定 flags。
pub fn write_header_with_flags<W: Write>(w: &mut W, flags: u16) -> Result<u64> {
    w.write_all(FILE_MAGIC)?;
    w.write_all(&FORMAT_VERSION.to_le_bytes())?;
    w.write_all(&flags.to_le_bytes())?;
    Ok(8)
}

/// 寫入一般封存檔檔頭（8 bytes）。
pub fn write_header<W: Write>(w: &mut W) -> Result<u64> {
    write_header_with_flags(w, 0)
}

/// 串流模式：寫入單檔起始 frame。
pub fn write_stream_file_start<W: Write>(
    w: &mut W,
    rel_path: &str,
    orig_size: u64,
    mtime_secs: Option<i64>,
) -> Result<()> {
    let pb = rel_path.as_bytes();
    w.write_all(&[STREAM_FRAME_FILE_START])?;
    w.write_all(&(pb.len() as u32).to_le_bytes())?;
    w.write_all(pb)?;
    w.write_all(&orig_size.to_le_bytes())?;
    match mtime_secs {
        Some(ts) => {
            w.write_all(&[1])?;
            w.write_all(&ts.to_le_bytes())?;
        }
        None => w.write_all(&[0])?,
    }
    Ok(())
}

/// 串流模式：寫入單一區塊 frame。
pub fn write_stream_chunk<W: Write>(
    w: &mut W,
    codec: CodecId,
    raw_len: u64,
    raw_blake3: &[u8; 32],
    payload: &[u8],
) -> Result<()> {
    w.write_all(&[STREAM_FRAME_CHUNK, codec as u8])?;
    w.write_all(&raw_len.to_le_bytes())?;
    w.write_all(&(payload.len() as u64).to_le_bytes())?;
    w.write_all(raw_blake3)?;
    w.write_all(payload)?;
    Ok(())
}

/// 串流模式：寫入單檔結尾 frame（含整檔 BLAKE3）。
pub fn write_stream_file_end<W: Write>(w: &mut W, full_blake3: &[u8; 32]) -> Result<()> {
    w.write_all(&[STREAM_FRAME_FILE_END])?;
    w.write_all(full_blake3)?;
    Ok(())
}

/// 串流模式：寫入串流 EOF 標記。
pub fn write_stream_eof<W: Write>(w: &mut W) -> Result<()> {
    w.write_all(&[STREAM_FRAME_EOF])?;
    Ok(())
}

/// 驗證封存檔檔頭。
pub fn read_header<R: Read>(r: &mut R) -> Result<(u16, u16)> {
    let mut magic = [0u8; 4];
    r.read_exact(&mut magic).context("讀取檔頭 magic 失敗")?;
    if &magic != FILE_MAGIC {
        bail!("不是有效的 .{APP_NAME} 封存檔（magic 不符）");
    }
    let mut ver_buf = [0u8; 2];
    let mut flag_buf = [0u8; 2];
    r.read_exact(&mut ver_buf)?;
    r.read_exact(&mut flag_buf)?;
    let version = u16::from_le_bytes(ver_buf);
    if version != FORMAT_VERSION {
        bail!("不支援的格式版本: {version}（僅支援 {FORMAT_VERSION}）");
    }
    let flags = u16::from_le_bytes(flag_buf);
    Ok((version, flags))
}

fn chunk_aad(offset: u64, codec: CodecId, raw_len: u64, raw_blake3: &[u8; 32]) -> [u8; 49] {
    let mut aad = [0u8; 49];
    aad[0..8].copy_from_slice(&offset.to_le_bytes());
    aad[8] = codec as u8;
    aad[9..17].copy_from_slice(&raw_len.to_le_bytes());
    aad[17..49].copy_from_slice(raw_blake3);
    aad
}

/// 寫入單一 Chunk（選填 `CryptoContext` 進行 XChaCha20-Poly1305 AEAD 加密）。
pub fn write_chunk_enc<W: Write>(
    w: &mut W,
    offset: u64,
    codec: CodecId,
    raw_len: u64,
    raw_blake3: &[u8; 32],
    payload: &[u8],
    crypto: Option<&CryptoContext>,
) -> Result<(ChunkRef, u64)> {
    let owned;
    let body: &[u8] = if let Some(ctx) = crypto {
        let aad = chunk_aad(offset, codec, raw_len, raw_blake3);
        owned = ctx.encrypt(payload, &aad)?;
        &owned
    } else {
        payload
    };
    write_chunk(w, offset, codec, raw_len, raw_blake3, body)
}

/// 寫入單一 Chunk，回傳 (ChunkRef, 新檔案偏移量)。
pub fn write_chunk<W: Write>(
    w: &mut W,
    offset: u64,
    codec: CodecId,
    raw_len: u64,
    raw_blake3: &[u8; 32],
    payload: &[u8],
) -> Result<(ChunkRef, u64)> {
    let comp_len = payload.len() as u64;
    w.write_all(&[codec as u8])?;
    w.write_all(&raw_len.to_le_bytes())?;
    w.write_all(&comp_len.to_le_bytes())?;
    w.write_all(raw_blake3)?;
    w.write_all(payload)?;
    let total_written = 1 + 8 + 8 + 32 + comp_len;
    let cref = ChunkRef {
        offset,
        raw_len,
        comp_len,
        codec,
    };
    Ok((cref, offset + total_written))
}

pub struct RawChunk {
    pub codec: CodecId,
    pub raw_len: u64,
    pub raw_blake3: [u8; 32],
    pub payload: Vec<u8>,
}

/// 從目前偏移讀取一個完整的 Chunk。
pub fn read_chunk<R: Read + Seek>(r: &mut R, offset: u64) -> Result<RawChunk> {
    r.seek(SeekFrom::Start(offset))?;
    let mut codec_b = [0u8; 1];
    let mut raw_len_b = [0u8; 8];
    let mut comp_len_b = [0u8; 8];
    let mut hash_b = [0u8; 32];
    r.read_exact(&mut codec_b)?;
    r.read_exact(&mut raw_len_b)?;
    r.read_exact(&mut comp_len_b)?;
    r.read_exact(&mut hash_b)?;

    let codec = CodecId::from_u8(codec_b[0])?;
    let raw_len = u64::from_le_bytes(raw_len_b);
    let comp_len_u64 = u64::from_le_bytes(comp_len_b);
    let file_end = r.seek(SeekFrom::End(0))?;
    let payload_start = offset
        .checked_add(49)
        .ok_or_else(|| anyhow::anyhow!("區塊偏移量溢位"))?;
    let payload_end = payload_start
        .checked_add(comp_len_u64)
        .ok_or_else(|| anyhow::anyhow!("區塊壓縮長度溢位"))?;
    if payload_end > file_end {
        bail!("區塊壓縮長度超出檔案範圍（可能已損壞）");
    }
    let comp_len = usize::try_from(comp_len_u64)
        .map_err(|_| anyhow::anyhow!("區塊壓縮長度超出平台上限"))?;
    r.seek(SeekFrom::Start(payload_start))?;
    let mut payload = vec![0u8; comp_len];
    r.read_exact(&mut payload)?;

    Ok(RawChunk {
        codec,
        raw_len,
        raw_blake3: hash_b,
        payload,
    })
}

/// 從目前偏移讀取一個完整的 Chunk（若提供 `CryptoContext` 則驗證並解密）。
pub fn read_chunk_enc<R: Read + Seek>(
    r: &mut R,
    offset: u64,
    crypto: Option<&CryptoContext>,
) -> Result<RawChunk> {
    let mut chunk = read_chunk(r, offset)?;
    if let Some(ctx) = crypto {
        let aad = chunk_aad(offset, chunk.codec, chunk.raw_len, &chunk.raw_blake3);
        chunk.payload = ctx.decrypt(&chunk.payload, &aad)?;
    }
    Ok(chunk)
}

/// 寫入 Central Index 與 Footer（支援選填 XChaCha20-Poly1305 隱藏檔名與中繼資料）。
pub fn write_index_and_footer_enc<W: Write>(
    w: &mut W,
    index_offset: u64,
    index: &ArchiveIndex,
    threads: u32,
    crypto: Option<&CryptoContext>,
) -> Result<()> {
    if let Some(ctx) = crypto {
        let raw_json = serde_json::to_vec(index)?;
        let hash = *blake3::hash(&raw_json).as_bytes();
        let comp = codec_zstd::compress(&raw_json, 3, threads)?;
        let mut inner = Vec::with_capacity(8 + 32 + comp.len());
        inner.extend_from_slice(&(raw_json.len() as u64).to_le_bytes());
        inner.extend_from_slice(&hash);
        inner.extend_from_slice(&comp);
        let encrypted = ctx.encrypt(&inner, b"XCE_INDEX_V1")?;
        w.write_all(&(encrypted.len() as u64).to_le_bytes())?;
        w.write_all(&0u64.to_le_bytes())?;
        w.write_all(&[0u8; 32])?;
        w.write_all(&encrypted)?;
        w.write_all(&index_offset.to_le_bytes())?;
        w.write_all(FOOTER_MAGIC)?;
        return Ok(());
    }
    write_index_and_footer(w, index_offset, index, threads)
}

/// 寫入 Central Index 與 Footer。
pub fn write_index_and_footer<W: Write>(
    w: &mut W,
    index_offset: u64,
    index: &ArchiveIndex,
    threads: u32,
) -> Result<()> {
    let raw_json = serde_json::to_vec(index)?;
    let hash = *blake3::hash(&raw_json).as_bytes();
    let comp = codec_zstd::compress(&raw_json, 3, threads)?;

    w.write_all(&(comp.len() as u64).to_le_bytes())?;
    w.write_all(&(raw_json.len() as u64).to_le_bytes())?;
    w.write_all(&hash)?;
    w.write_all(&comp)?;

    w.write_all(&index_offset.to_le_bytes())?;
    w.write_all(FOOTER_MAGIC)?;
    Ok(())
}

/// 從檔尾讀取並驗證 Central Index（自動兼容附加了 `REC!` 恢復記錄的封存檔）。
pub fn read_index<R: Read + Seek>(r: &mut R) -> Result<ArchiveIndex> {
    read_index_with_password(r, None).map(|(idx, _)| idx)
}

/// 讀取並驗證 Central Index（加密封存檔需提供密碼，並回傳衍生之 `CryptoContext`）。
pub fn read_index_with_password<R: Read + Seek>(
    r: &mut R,
    password: Option<&str>,
) -> Result<(ArchiveIndex, Option<CryptoContext>)> {
    let rec_meta = try_read_recovery_meta(r)?;
    r.seek(SeekFrom::Start(0))?;
    let (_, flags) = read_header(r)?;
    let encrypted = (flags & FLAG_ENCRYPTED) != 0;
    let min_data_off = if encrypted {
        8 + CRYPTO_HEADER_LEN as u64
    } else {
        8
    };
    let crypto = if encrypted {
        let Some(pw) = password else {
            bail!("{ERR_PASSWORD_REQUIRED}");
        };
        let hdr = CryptoHeader::read_from(r)?;
        Some(CryptoContext::derive(pw, &hdr)?)
    } else {
        None
    };

    let total_len = r.seek(SeekFrom::End(0))?;
    let logical_len = rec_meta.map(|m| m.main_len).unwrap_or(total_len);
    if logical_len < min_data_off + 12 || logical_len > total_len {
        bail!("封存檔過短或主體長度異常");
    }

    r.seek(SeekFrom::Start(logical_len - 12))?;
    let mut idx_off_b = [0u8; 8];
    let mut foot_b = [0u8; 4];
    r.read_exact(&mut idx_off_b)?;
    r.read_exact(&mut foot_b)?;
    if &foot_b != FOOTER_MAGIC {
        bail!("封存檔尾端 magic 無效，檔案可能未寫完或已損壞");
    }
    let idx_offset = u64::from_le_bytes(idx_off_b);
    if idx_offset < min_data_off || idx_offset >= logical_len - 12 {
        bail!("封存檔索引偏移量異常: {idx_offset}");
    }

    r.seek(SeekFrom::Start(idx_offset))?;
    let mut comp_len_b = [0u8; 8];
    let mut raw_len_b = [0u8; 8];
    let mut hash_b = [0u8; 32];
    r.read_exact(&mut comp_len_b)?;
    r.read_exact(&mut raw_len_b)?;
    r.read_exact(&mut hash_b)?;

    let comp_len_u64 = u64::from_le_bytes(comp_len_b);
    let blob_start = idx_offset
        .checked_add(48)
        .ok_or_else(|| anyhow::anyhow!("索引偏移量溢位"))?;
    let blob_end = blob_start
        .checked_add(comp_len_u64)
        .ok_or_else(|| anyhow::anyhow!("索引長度溢位"))?;
    if blob_end > logical_len - 12 {
        bail!("索引壓縮長度超出主體範圍（可能已損壞）");
    }
    let comp_len = usize::try_from(comp_len_u64)
        .map_err(|_| anyhow::anyhow!("索引長度超出平台上限"))?;
    let mut blob = vec![0u8; comp_len];
    r.read_exact(&mut blob)?;

    let (raw_len, expected_hash, comp) = if let Some(ctx) = &crypto {
        let plain = ctx.decrypt(&blob, b"XCE_INDEX_V1")?;
        if plain.len() < 8 + 32 {
            bail!("加密索引結構異常");
        }
        let rl = u64::from_le_bytes(plain[0..8].try_into().unwrap()) as usize;
        let mut h = [0u8; 32];
        h.copy_from_slice(&plain[8..40]);
        (rl, h, plain[40..].to_vec())
    } else {
        (u64::from_le_bytes(raw_len_b) as usize, hash_b, blob)
    };

    let raw_json = codec_zstd::decompress(&comp, raw_len)?;
    let actual = *blake3::hash(&raw_json).as_bytes();
    if actual != expected_hash {
        bail!("Central Index BLAKE3 校驗失敗，索引表已損壞");
    }
    let index: ArchiveIndex = serde_json::from_slice(&raw_json)?;
    Ok((index, crypto))
}

/// 防止 Zip Slip 路徑穿越攻擊，確保所有解壓路徑都落在 target_dir 內。
pub fn safe_join(target_dir: &Path, rel_path: &str) -> Result<PathBuf> {
    let mut clean = PathBuf::from(target_dir);
    let p = Path::new(rel_path);
    for comp in p.components() {
        match comp {
            Component::Normal(seg) => clean.push(seg),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                bail!("偵測到不安全的解壓路徑: {rel_path}");
            }
        }
    }
    Ok(clean)
}
