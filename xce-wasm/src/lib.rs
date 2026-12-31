use std::io::{Cursor, Read, Write};

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::XChaCha20Poly1305;
use lzma_rust2::{EncodeMode, Lzma2Options, Lzma2Reader, Lzma2Writer};
use serde::{Deserialize, Serialize};
use wasm_bindgen::prelude::*;
use zeroize::Zeroizing;

const FILE_MAGIC: &[u8; 4] = b"XCE\x01";
const FOOTER_MAGIC: &[u8; 4] = b"XCE!";
const REC_MAGIC: &[u8; 4] = b"REC!";
const BCJ2_MAGIC: &[u8; 4] = b"BCJ2";
const FORMAT_VERSION: u16 = 1;

const FLAG_STREAM: u16 = 0x0001;
const FLAG_RECOVERY: u16 = 0x0002;
const FLAG_SOLID: u16 = 0x0004;
const FLAG_ENCRYPTED: u16 = 0x0008;

const CRYPTO_HEADER_LEN: usize = 32;
const KDF_ARGON2ID: u8 = 1;
const NONCE_LEN: usize = 24;
const DEFAULT_MEM_KIB: u32 = 65_536;
const DEFAULT_ITERS: u32 = 3;
const DEFAULT_LANES: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u8)]
enum CodecId {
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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ChunkRef {
    offset: u64,
    raw_len: u64,
    comp_len: u64,
    codec: CodecId,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct FileEntry {
    rel_path: String,
    orig_size: u64,
    full_blake3: String,
    mtime_secs: Option<i64>,
    lossy: bool,
    codec_summary: String,
    chunks: Vec<ChunkRef>,
    #[serde(default)]
    solid_offset: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct AppMeta {
    id: String,
    name: String,
    entry_exe: String,
    #[serde(default)]
    default_args: Vec<String>,
    #[serde(default)]
    working_dir: String,
    #[serde(default)]
    overlay_save: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ArchiveIndex {
    created_with: String,
    entries: Vec<FileEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    app: Option<AppMeta>,
}

#[derive(Serialize)]
struct InspectEntryView {
    index: usize,
    rel_path: String,
    orig_size: u64,
    stored_size: u64,
    codec: String,
    supported_extract: bool,
}

#[derive(Serialize)]
struct InspectReport {
    version: u16,
    encrypted: bool,
    solid: bool,
    recovery: bool,
    stream: bool,
    created_with: String,
    app_name: Option<String>,
    entries: Vec<InspectEntryView>,
}

#[derive(Serialize)]
struct VerifyReport {
    files: usize,
    total_bytes: u64,
}

#[derive(Clone)]
struct CryptoCtx {
    key: Zeroizing<[u8; 32]>,
}

impl CryptoCtx {
    fn derive(pw: &str, mem_kib: u32, iters: u32, lanes: u32, salt: &[u8; 16]) -> Result<Self, String> {
        if pw.is_empty() {
            return Err("密碼不得為空".to_string());
        }
        let params = Params::new(mem_kib, iters, lanes, Some(32))
            .map_err(|e| format!("Argon2id 參數無效：{e}"))?;
        let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
        let mut key = Zeroizing::new([0u8; 32]);
        argon2
            .hash_password_into(pw.as_bytes(), salt, &mut *key)
            .map_err(|e| format!("Argon2id 金鑰衍生失敗：{e}"))?;
        Ok(Self { key })
    }

    fn encrypt(&self, plaintext: &[u8], aad: &[u8]) -> Result<Vec<u8>, String> {
        let mut nonce = [0u8; NONCE_LEN];
        getrandom::fill(&mut nonce).map_err(|e| format!("隨機數產生失敗：{e}"))?;
        let cipher = XChaCha20Poly1305::new((&*self.key).into());
        let ct = cipher
            .encrypt(
                (&nonce).into(),
                Payload {
                    msg: plaintext,
                    aad,
                },
            )
            .map_err(|_| "AEAD 加密失敗".to_string())?;
        let mut out = Vec::with_capacity(NONCE_LEN + ct.len());
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&ct);
        Ok(out)
    }

    fn decrypt(&self, blob: &[u8], aad: &[u8]) -> Result<Vec<u8>, String> {
        if blob.len() < NONCE_LEN + 16 {
            return Err("加密資料長度異常".to_string());
        }
        let (ns, ct) = blob.split_at(NONCE_LEN);
        let nonce: [u8; NONCE_LEN] = ns.try_into().unwrap();
        let cipher = XChaCha20Poly1305::new((&*self.key).into());
        cipher
            .decrypt((&nonce).into(), Payload { msg: ct, aad })
            .map_err(|_| "密碼錯誤或封存資料已遭竄改".to_string())
    }
}

fn chunk_aad(offset: u64, codec: u8, raw_len: u64, raw_hash: &[u8; 32]) -> [u8; 49] {
    let mut aad = [0u8; 49];
    aad[0..8].copy_from_slice(&offset.to_le_bytes());
    aad[8] = codec;
    aad[9..17].copy_from_slice(&raw_len.to_le_bytes());
    aad[17..49].copy_from_slice(raw_hash);
    aad
}

fn logical_main_len(data: &[u8]) -> usize {
    if data.len() >= 36 && &data[data.len() - 4..] == REC_MAGIC {
        let base = data.len() - 36;
        let main_len = u64::from_le_bytes(data[base..base + 8].try_into().unwrap()) as usize;
        if main_len >= 20 && main_len <= base {
            return main_len;
        }
    }
    data.len()
}

fn parse_archive(
    data: &[u8],
    password: Option<&str>,
) -> Result<(u16, u16, ArchiveIndex, Option<CryptoCtx>), String> {
    if data.len() < 20 || &data[0..4] != FILE_MAGIC {
        return Err("不是有效的 .xce 封存檔".to_string());
    }
    let version = u16::from_le_bytes(data[4..6].try_into().unwrap());
    if version != FORMAT_VERSION {
        return Err(format!("不支援的格式版本：{version}"));
    }
    let flags = u16::from_le_bytes(data[6..8].try_into().unwrap());
    if (flags & FLAG_STREAM) != 0 {
        return Err("串流格式（--stream）請使用桌面版解壓".to_string());
    }
    let encrypted = (flags & FLAG_ENCRYPTED) != 0;
    let min_off = if encrypted { 8 + CRYPTO_HEADER_LEN } else { 8 };

    let crypto = if encrypted {
        let pw = password.filter(|s| !s.is_empty()).ok_or("PASSWORD_REQUIRED")?;
        if data.len() < 8 + CRYPTO_HEADER_LEN {
            return Err("加密標頭截斷".to_string());
        }
        let hdr = &data[8..8 + CRYPTO_HEADER_LEN];
        if hdr[0] != KDF_ARGON2ID {
            return Err(format!("不支援的 KDF：{}" , hdr[0]));
        }
        let mem_kib = u32::from_le_bytes(hdr[4..8].try_into().unwrap());
        let iters = u32::from_le_bytes(hdr[8..12].try_into().unwrap());
        let lanes = u32::from_le_bytes(hdr[12..16].try_into().unwrap());
        let mut salt = [0u8; 16];
        salt.copy_from_slice(&hdr[16..32]);
        Some(CryptoCtx::derive(pw, mem_kib, iters, lanes, &salt)?)
    } else {
        None
    };

    let main_len = logical_main_len(data);
    if main_len < min_off + 12 {
        return Err("封存檔主體過短".to_string());
    }
    if &data[main_len - 4..main_len] != FOOTER_MAGIC {
        return Err("封存檔尾端 magic 無效".to_string());
    }
    let idx_off = u64::from_le_bytes(data[main_len - 12..main_len - 4].try_into().unwrap()) as usize;
    if idx_off < min_off || idx_off + 48 > main_len - 12 {
        return Err("索引偏移量異常".to_string());
    }
    let comp_len = u64::from_le_bytes(data[idx_off..idx_off + 8].try_into().unwrap()) as usize;
    let raw_len_hdr = u64::from_le_bytes(data[idx_off + 8..idx_off + 16].try_into().unwrap()) as usize;
    let mut hash_hdr = [0u8; 32];
    hash_hdr.copy_from_slice(&data[idx_off + 16..idx_off + 48]);
    let blob_start = idx_off + 48;
    let blob_end = blob_start.checked_add(comp_len).ok_or("索引長度溢位")?;
    if blob_end > main_len - 12 {
        return Err("索引資料截斷".to_string());
    }
    let blob = &data[blob_start..blob_end];

    let (raw_len, expected_hash, comp) = if let Some(ctx) = &crypto {
        let plain = ctx.decrypt(blob, b"XCE_INDEX_V1")?;
        if plain.len() < 40 {
            return Err("加密索引結構異常".to_string());
        }
        let rl = u64::from_le_bytes(plain[0..8].try_into().unwrap()) as usize;
        let mut h = [0u8; 32];
        h.copy_from_slice(&plain[8..40]);
        (rl, h, plain[40..].to_vec())
    } else {
        (raw_len_hdr, hash_hdr, blob.to_vec())
    };

    let raw_json = zstd_decompress(&comp, raw_len)?;
    let actual = *blake3::hash(&raw_json).as_bytes();
    if actual != expected_hash {
        return Err("Central Index BLAKE3 校驗失敗".to_string());
    }
    let index: ArchiveIndex = serde_json::from_slice(&raw_json)
        .map_err(|e| format!("解析索引 JSON 失敗：{e}"))?;
    Ok((version, flags, index, crypto))
}

fn zstd_decompress(comp: &[u8], expected_len: usize) -> Result<Vec<u8>, String> {
    let mut decoder = ruzstd::decoding::StreamingDecoder::new(Cursor::new(comp))
        .map_err(|e| format!("Zstd 初始化失敗：{e}"))?;
    let mut out = Vec::with_capacity(expected_len);
    decoder
        .read_to_end(&mut out)
        .map_err(|e| format!("Zstd 解壓失敗：{e}"))?;
    if out.len() != expected_len {
        return Err(format!("Zstd 解壓長度不符（預期 {expected_len}，實際 {}）", out.len()));
    }
    Ok(out)
}

fn lzma2_decompress(encoded: &[u8], expected_len: usize) -> Result<Vec<u8>, String> {
    if encoded.len() < 4 {
        return Err("LZMA2 區塊長度不足".to_string());
    }
    let dict_size = u32::from_le_bytes(encoded[..4].try_into().unwrap());
    if dict_size < 4096 {
        return Err("無效的 LZMA2 dict_size".to_string());
    }
    let mut reader = Lzma2Reader::new(Cursor::new(&encoded[4..]), dict_size, None);
    let mut out = Vec::with_capacity(expected_len);
    reader
        .read_to_end(&mut out)
        .map_err(|e| format!("LZMA2 解壓失敗：{e}"))?;
    if out.len() != expected_len {
        return Err(format!("LZMA2 解壓長度不符（預期 {expected_len}，實際 {}）", out.len()));
    }
    Ok(out)
}

fn bcj_decode_x86(data: &[u8]) -> Vec<u8> {
    let mut out = data.to_vec();
    let len = out.len();
    if len < 5 {
        return out;
    }
    let mut i = 0usize;
    while i + 5 <= len {
        let b = out[i];
        if b == 0xE8 || b == 0xE9 {
            let abs = i32::from_le_bytes([out[i + 1], out[i + 2], out[i + 3], out[i + 4]]);
            let rel = abs.wrapping_sub(i as i32);
            out[i + 1..i + 5].copy_from_slice(&rel.to_le_bytes());
            i += 5;
        } else {
            i += 1;
        }
    }
    out
}

fn bcj2_decode(encoded: &[u8], expected_len: usize) -> Result<Vec<u8>, String> {
    let header_len = 4 + 8 + 8 * 8;
    if encoded.len() < header_len || &encoded[..4] != BCJ2_MAGIC {
        return Err("無效的 BCJ2 標頭".to_string());
    }
    let orig_len = u64::from_le_bytes(encoded[4..12].try_into().unwrap()) as usize;
    if orig_len != expected_len {
        return Err("BCJ2 原始長度不符".to_string());
    }
    let mut pos = 12usize;
    let mut meta = [(0usize, 0usize); 4];
    for slot in &mut meta {
        let r = u64::from_le_bytes(encoded[pos..pos + 8].try_into().unwrap()) as usize;
        let c = u64::from_le_bytes(encoded[pos + 8..pos + 16].try_into().unwrap()) as usize;
        *slot = (r, c);
        pos += 16;
    }
    let mut streams = Vec::with_capacity(4);
    for (raw_len, comp_len) in meta {
        if pos + comp_len > encoded.len() {
            return Err("BCJ2 串流資料截斷".to_string());
        }
        if raw_len == 0 {
            streams.push(Vec::new());
        } else {
            streams.push(lzma2_decompress(&encoded[pos..pos + comp_len], raw_len)?);
        }
        pos += comp_len;
    }
    let (main, call, jmp, flags) = (&streams[0], &streams[1], &streams[2], &streams[3]);
    let mut out = Vec::with_capacity(orig_len);
    let (mut m_pos, mut c_pos, mut j_pos, mut f_pos) = (0usize, 0usize, 0usize, 0usize);
    while out.len() < orig_len {
        let out_pos = out.len();
        if m_pos >= main.len() {
            return Err("BCJ2 main 串流提前結束".to_string());
        }
        let c = main[m_pos];
        if out_pos + 5 <= orig_len && (c == 0xE8 || c == 0xE9) {
            if f_pos >= flags.len() {
                return Err("BCJ2 flags 提前結束".to_string());
            }
            let flag = flags[f_pos];
            f_pos += 1;
            out.push(c);
            m_pos += 1;
            if flag == 1 {
                let target = if c == 0xE8 {
                    if c_pos + 4 > call.len() {
                        return Err("BCJ2 call 串流截斷".to_string());
                    }
                    let v = u32::from_be_bytes(call[c_pos..c_pos + 4].try_into().unwrap());
                    c_pos += 4;
                    v
                } else {
                    if j_pos + 4 > jmp.len() {
                        return Err("BCJ2 jmp 串流截斷".to_string());
                    }
                    let v = u32::from_be_bytes(jmp[j_pos..j_pos + 4].try_into().unwrap());
                    j_pos += 4;
                    v
                };
                let rel = target.wrapping_sub((out_pos + 5) as u32) as i32;
                out.extend_from_slice(&rel.to_le_bytes());
            } else if flag != 0 {
                return Err("BCJ2 無效旗標值".to_string());
            }
        } else if out_pos + 6 <= orig_len
            && c == 0x0F
            && m_pos + 1 < main.len()
            && (0x80..=0x8F).contains(&main[m_pos + 1])
        {
            if f_pos >= flags.len() {
                return Err("BCJ2 flags 提前結束 (0F 8x)".to_string());
            }
            let flag = flags[f_pos];
            f_pos += 1;
            out.push(c);
            out.push(main[m_pos + 1]);
            m_pos += 2;
            if flag == 2 {
                if j_pos + 4 > jmp.len() {
                    return Err("BCJ2 jmp 串流截斷 (0F 8x)".to_string());
                }
                let target = u32::from_be_bytes(jmp[j_pos..j_pos + 4].try_into().unwrap());
                j_pos += 4;
                let rel = target.wrapping_sub((out_pos + 6) as u32) as i32;
                out.extend_from_slice(&rel.to_le_bytes());
            } else if flag != 0 {
                return Err("BCJ2 無效旗標值 (0F 8x)".to_string());
            }
        } else {
            out.push(c);
            m_pos += 1;
        }
    }
    Ok(out)
}

fn codec_supported_in_wasm(codec: CodecId) -> bool {
    matches!(
        codec,
        CodecId::Store
            | CodecId::Zstd
            | CodecId::ZstdBcj
            | CodecId::Lzma2
            | CodecId::Lzma2Bcj
            | CodecId::Lzma2Bcj2
    )
}

fn decode_chunk(
    data: &[u8],
    offset: u64,
    crypto: Option<&CryptoCtx>,
) -> Result<(Vec<u8>, u64), String> {
    let off = offset as usize;
    if off + 49 > data.len() {
        return Err("區塊標頭截斷".to_string());
    }
    let codec_b = data[off];
    let raw_len = u64::from_le_bytes(data[off + 1..off + 9].try_into().unwrap());
    let comp_len = u64::from_le_bytes(data[off + 9..off + 17].try_into().unwrap()) as usize;
    let mut hash_b = [0u8; 32];
    hash_b.copy_from_slice(&data[off + 17..off + 49]);
    let end = (off + 49).checked_add(comp_len).ok_or("區塊長度溢位")?;
    if end > data.len() {
        return Err("區塊資料截斷".to_string());
    }
    let payload_owned;
    let payload: &[u8] = if let Some(ctx) = crypto {
        let aad = chunk_aad(offset, codec_b, raw_len, &hash_b);
        payload_owned = ctx.decrypt(&data[off + 49..end], &aad)?;
        &payload_owned
    } else {
        &data[off + 49..end]
    };

    let expected = raw_len as usize;
    let decoded = match codec_b {
        0 => {
            if payload.len() != expected {
                return Err("Store 區塊長度不符".to_string());
            }
            payload.to_vec()
        }
        1 => zstd_decompress(payload, expected)?,
        4 => bcj_decode_x86(&zstd_decompress(payload, expected)?),
        5 => lzma2_decompress(payload, expected)?,
        6 => bcj_decode_x86(&lzma2_decompress(payload, expected)?),
        7 => bcj2_decode(payload, expected)?,
        other => {
            return Err(format!(
                "此區塊使用進階濾鏡（codec_id={other}），目前瀏覽器 WASM 版僅支援 Store / Zstd / LZMA2 / BCJ / BCJ2，請使用桌面版解壓"
            ))
        }
    };

    let actual_hash = *blake3::hash(&decoded).as_bytes();
    if actual_hash != hash_b {
        return Err("區塊 BLAKE3 校驗失敗".to_string());
    }
    Ok((decoded, raw_len))
}

fn read_entry_bytes(
    data: &[u8],
    entry: &FileEntry,
    crypto: Option<&CryptoCtx>,
) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(entry.orig_size as usize);
    if entry.solid_offset > 0
        || (entry.chunks.len() == 1 && entry.chunks[0].raw_len > entry.orig_size)
    {
        if entry.chunks.len() != 1 {
            return Err("Solid 項目 chunk 數量異常".to_string());
        }
        let (block, _) = decode_chunk(data, entry.chunks[0].offset, crypto)?;
        let start = entry.solid_offset as usize;
        let end = start
            .checked_add(entry.orig_size as usize)
            .ok_or("Solid 偏移溢位")?;
        if end > block.len() {
            return Err("Solid 切片越界".to_string());
        }
        out.extend_from_slice(&block[start..end]);
    } else {
        for cref in &entry.chunks {
            let (decoded, _) = decode_chunk(data, cref.offset, crypto)?;
            out.extend_from_slice(&decoded);
        }
    }
    if out.len() as u64 != entry.orig_size {
        return Err("檔案總長度不符".to_string());
    }
    let hex = blake3::hash(&out).to_hex().to_string();
    if hex != entry.full_blake3 {
        return Err(format!("檔案 BLAKE3 校驗失敗：{}", entry.rel_path));
    }
    Ok(out)
}

#[wasm_bindgen]
pub fn inspect_xce(data: &[u8], password: Option<String>) -> Result<String, JsValue> {
    let (version, flags, index, _) =
        parse_archive(data, password.as_deref()).map_err(|e| JsValue::from_str(&e))?;
    let entries = index
        .entries
        .iter()
        .enumerate()
        .map(|(i, e)| InspectEntryView {
            index: i,
            rel_path: e.rel_path.clone(),
            orig_size: e.orig_size,
            stored_size: e.chunks.iter().map(|c| c.comp_len).sum(),
            codec: e.codec_summary.clone(),
            supported_extract: e.chunks.iter().all(|c| codec_supported_in_wasm(c.codec)),
        })
        .collect();
    let report = InspectReport {
        version,
        encrypted: (flags & FLAG_ENCRYPTED) != 0,
        solid: (flags & FLAG_SOLID) != 0,
        recovery: (flags & FLAG_RECOVERY) != 0,
        stream: (flags & FLAG_STREAM) != 0,
        created_with: index.created_with,
        app_name: index.app.map(|a| a.name),
        entries,
    };
    serde_json::to_string(&report).map_err(|e| JsValue::from_str(&e.to_string()))
}

#[wasm_bindgen]
pub fn verify_xce(data: &[u8], password: Option<String>) -> Result<String, JsValue> {
    let (_, _, index, crypto) =
        parse_archive(data, password.as_deref()).map_err(|e| JsValue::from_str(&e))?;
    let mut total_bytes = 0u64;
    for entry in &index.entries {
        let bytes =
            read_entry_bytes(data, entry, crypto.as_ref()).map_err(|e| JsValue::from_str(&e))?;
        total_bytes += bytes.len() as u64;
    }
    let report = VerifyReport {
        files: index.entries.len(),
        total_bytes,
    };
    serde_json::to_string(&report).map_err(|e| JsValue::from_str(&e.to_string()))
}

#[wasm_bindgen]
pub fn extract_xce_file(
    data: &[u8],
    entry_index: usize,
    password: Option<String>,
) -> Result<Vec<u8>, JsValue> {
    let (_, _, index, crypto) =
        parse_archive(data, password.as_deref()).map_err(|e| JsValue::from_str(&e))?;
    let entry = index
        .entries
        .get(entry_index)
        .ok_or_else(|| JsValue::from_str("索引超出範圍"))?;
    read_entry_bytes(data, entry, crypto.as_ref()).map_err(|e| JsValue::from_str(&e))
}

fn lzma2_compress_balanced(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut opts = Lzma2Options::with_preset(6);
    let max_dict = opts.lzma_options.dict_size;
    let fit_dict = (data.len().max(4096) as u32)
        .checked_next_power_of_two()
        .unwrap_or(max_dict);
    let dict_size = fit_dict.clamp(4096, max_dict);
    opts.lzma_options.dict_size = dict_size;
    opts.lzma_options.mode = EncodeMode::Normal;
    let mut out = Vec::with_capacity(data.len() / 2 + 16);
    out.extend_from_slice(&dict_size.to_le_bytes());
    let mut writer = Lzma2Writer::new(&mut out, opts);
    writer
        .write_all(data)
        .map_err(|e| format!("LZMA2 寫入失敗：{e}"))?;
    writer
        .finish()
        .map_err(|e| format!("LZMA2 結束失敗：{e}"))?;
    Ok(out)
}

/// 在瀏覽器端直接打包產生 100% 相容桌面版的 `.xce` v1 封存檔（支援選填 XChaCha20-Poly1305 加密）。
#[wasm_bindgen]
pub fn pack_xce_single(
    filename: &str,
    data: &[u8],
    password: Option<String>,
    use_lzma: bool,
) -> Result<Vec<u8>, JsValue> {
    let (flags, salt, crypto) = match password.as_deref().filter(|s| !s.is_empty()) {
        Some(pw) => {
            let mut salt = [0u8; 16];
            getrandom::fill(&mut salt).map_err(|e| JsValue::from_str(&format!("鹽值失敗：{e}")))?;
            let ctx = CryptoCtx::derive(pw, DEFAULT_MEM_KIB, DEFAULT_ITERS, DEFAULT_LANES, &salt)
                .map_err(|e| JsValue::from_str(&e))?;
            (FLAG_ENCRYPTED, Some(salt), Some(ctx))
        }
        None => (0u16, None, None),
    };

    let mut out = Vec::with_capacity(data.len() + 256);
    out.extend_from_slice(FILE_MAGIC);
    out.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    if let Some(s) = salt {
        out.extend_from_slice(&[KDF_ARGON2ID, 0, 0, 0]);
        out.extend_from_slice(&DEFAULT_MEM_KIB.to_le_bytes());
        out.extend_from_slice(&DEFAULT_ITERS.to_le_bytes());
        out.extend_from_slice(&DEFAULT_LANES.to_le_bytes());
        out.extend_from_slice(&s);
    }

    let raw_hash = *blake3::hash(data).as_bytes();
    let (codec, raw_payload) = if use_lzma && !data.is_empty() {
        let comp = lzma2_compress_balanced(data).map_err(|e| JsValue::from_str(&e))?;
        if comp.len() < data.len() {
            (CodecId::Lzma2, comp)
        } else {
            (CodecId::Store, data.to_vec())
        }
    } else {
        (CodecId::Store, data.to_vec())
    };

    let chunk_off = out.len() as u64;
    let payload = if let Some(ctx) = &crypto {
        let aad = chunk_aad(chunk_off, codec as u8, data.len() as u64, &raw_hash);
        ctx.encrypt(&raw_payload, &aad)
            .map_err(|e| JsValue::from_str(&e))?
    } else {
        raw_payload
    };

    let comp_len = payload.len() as u64;
    out.push(codec as u8);
    out.extend_from_slice(&(data.len() as u64).to_le_bytes());
    out.extend_from_slice(&comp_len.to_le_bytes());
    out.extend_from_slice(&raw_hash);
    out.extend_from_slice(&payload);

    let index_off = out.len() as u64;
    let rel_name = filename
        .replace('\\', "/")
        .trim_start_matches('/')
        .to_string();
    let summary = match codec {
        CodecId::Lzma2 => "lzma2",
        _ => "store",
    }
    .to_string();
    let index = ArchiveIndex {
        created_with: format!("xce-wasm v{}", env!("CARGO_PKG_VERSION")),
        entries: vec![FileEntry {
            rel_path: if rel_name.is_empty() { "file.bin".to_string() } else { rel_name },
            orig_size: data.len() as u64,
            full_blake3: blake3::Hash::from_bytes(raw_hash).to_hex().to_string(),
            mtime_secs: None,
            lossy: false,
            codec_summary: summary,
            chunks: vec![ChunkRef {
                offset: chunk_off,
                raw_len: data.len() as u64,
                comp_len,
                codec,
            }],
            solid_offset: 0,
        }],
        app: None,
    };

    let raw_json = serde_json::to_vec(&index).map_err(|e| JsValue::from_str(&e.to_string()))?;
    let idx_hash = *blake3::hash(&raw_json).as_bytes();
    // 索引表以 Zstd uncompressed raw frame 或直接由桌面端讀？
    // 桌面端 read_index 預期索引經 Zstd 壓縮 → 若無 C zstd encoder，寫入合法 Zstd Raw Block Frame！
    let zstd_raw = encode_zstd_raw_frame(&raw_json);

    if let Some(ctx) = &crypto {
        let mut inner = Vec::with_capacity(8 + 32 + zstd_raw.len());
        inner.extend_from_slice(&(raw_json.len() as u64).to_le_bytes());
        inner.extend_from_slice(&idx_hash);
        inner.extend_from_slice(&zstd_raw);
        let enc = ctx
            .encrypt(&inner, b"XCE_INDEX_V1")
            .map_err(|e| JsValue::from_str(&e))?;
        out.extend_from_slice(&(enc.len() as u64).to_le_bytes());
        out.extend_from_slice(&0u64.to_le_bytes());
        out.extend_from_slice(&[0u8; 32]);
        out.extend_from_slice(&enc);
    } else {
        out.extend_from_slice(&(zstd_raw.len() as u64).to_le_bytes());
        out.extend_from_slice(&(raw_json.len() as u64).to_le_bytes());
        out.extend_from_slice(&idx_hash);
        out.extend_from_slice(&zstd_raw);
    }

    out.extend_from_slice(&index_off.to_le_bytes());
    out.extend_from_slice(FOOTER_MAGIC);
    Ok(out)
}

/// 最小純 Rust RFC 8878 Zstd Raw Block Frame 編碼器（免 C zstd-sys，桌面版與 ruzstd 皆 100% 原生相容）。
fn encode_zstd_raw_frame(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len() + 16);
    out.extend_from_slice(&0xFD2FB528u32.to_le_bytes()); // Zstd Frame Magic
    // Frame_Header_Descriptor: Single_Segment=1 (bit 5), FCS_Field_Size=2 (4B when Single_Segment=1? No: 00->1B, 01->2B, 10->4B)
    out.push(0xA0); // FCS_Field_Size = 2 (4 bytes), Single_Segment = 1, no checksum, no dict
    out.extend_from_slice(&(input.len() as u32).to_le_bytes());

    let max_blk = 128 * 1024;
    if input.is_empty() {
        // Last_Block=1, Block_Type=0 (Raw), Block_Size=0
        out.extend_from_slice(&[0x01, 0x00, 0x00]);
        return out;
    }
    let mut pos = 0usize;
    while pos < input.len() {
        let end = (pos + max_blk).min(input.len());
        let is_last = end == input.len();
        let blk_len = (end - pos) as u32;
        let hdr = (blk_len << 3) | u32::from(is_last);
        let hb = hdr.to_le_bytes();
        out.extend_from_slice(&hb[0..3]);
        out.extend_from_slice(&input[pos..end]);
        pos = end;
    }
    out
}
