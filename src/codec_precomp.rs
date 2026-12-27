use std::io::{Read, Write};

use anyhow::{bail, Result};
use flate2::read::{GzDecoder, ZlibDecoder};
use flate2::write::{GzEncoder, ZlibEncoder};
use flate2::Compression;

use crate::codec_lzma;

const PRECOMP_MAGIC: &[u8; 4] = b"PRC1";
const KIND_ZLIB: u8 = 0;
const KIND_GZIP: u8 = 1;

const MIN_STREAM_IN: usize = 128;
const MIN_STREAM_OUT: usize = 256;
const MAX_STREAM_IN: usize = 4 * 1024 * 1024;
const MAX_STREAM_OUT: usize = 16 * 1024 * 1024;
const CANDIDATE_LEVELS: [u32; 10] = [6, 9, 1, 5, 4, 7, 8, 2, 3, 0];

struct PatchRecord {
    orig_offset: u64,
    orig_comp_len: u32,
    raw_len: u32,
    kind: u8,
    level: u8,
}

fn is_valid_zlib_header(b0: u8, b1: u8) -> bool {
    b0 == 0x78
        && matches!(b1, 0x01 | 0x5E | 0x9C | 0xDA)
        && ((u16::from(b0) * 256 + u16::from(b1)) % 31) == 0
}

fn try_reencode_zlib(raw: &[u8], orig_slice: &[u8]) -> Option<u8> {
    for lvl in CANDIDATE_LEVELS {
        let mut enc = ZlibEncoder::new(Vec::with_capacity(orig_slice.len()), Compression::new(lvl));
        if enc.write_all(raw).is_ok() {
            if let Ok(recomp) = enc.finish() {
                if recomp == orig_slice {
                    return Some(lvl as u8);
                }
            }
        }
    }
    None
}

fn try_unpack_at(data: &[u8], pos: usize) -> Option<(usize, Vec<u8>, u8, u8)> {
    let avail = (data.len() - pos).min(MAX_STREAM_IN);
    if avail < MIN_STREAM_IN {
        return None;
    }
    let slice = &data[pos..pos + avail];

    if is_valid_zlib_header(slice[0], slice[1]) {
        let mut dec = ZlibDecoder::new(slice);
        let mut out = Vec::new();
        let res = (&mut dec).take(MAX_STREAM_OUT as u64 + 1).read_to_end(&mut out);
        if res.is_ok() && out.len() >= MIN_STREAM_OUT && out.len() <= MAX_STREAM_OUT {
            let used = dec.total_in() as usize;
            if used >= MIN_STREAM_IN && used <= avail && out.len() > used + 32 {
                if let Some(lvl) = try_reencode_zlib(&out, &slice[..used]) {
                    return Some((used, out, KIND_ZLIB, lvl));
                }
            }
        }
        return None;
    }

    if avail >= 18 && slice[0] == 0x1F && slice[1] == 0x8B && slice[2] == 0x08 {
        let mut dec = GzDecoder::new(slice);
        let mut out = Vec::new();
        let res = (&mut dec).take(MAX_STREAM_OUT as u64 + 1).read_to_end(&mut out);
        if res.is_ok() && out.len() >= MIN_STREAM_OUT && out.len() <= MAX_STREAM_OUT {
            // 僅接受恰好耗盡串流且可逐位元重編碼的標準 gzip 區段
            for lvl in CANDIDATE_LEVELS {
                let mut enc = GzEncoder::new(Vec::new(), Compression::new(lvl));
                if enc.write_all(&out).is_ok() {
                    if let Ok(recomp) = enc.finish() {
                        if recomp.len() >= MIN_STREAM_IN
                            && recomp.len() <= avail
                            && out.len() > recomp.len() + 32
                            && slice[..recomp.len()] == recomp[..]
                        {
                            return Some((recomp.len(), out, KIND_GZIP, lvl as u8));
                        }
                    }
                }
            }
        }
    }

    None
}

/// 掃描並無損展開內嵌且可 100% 逐位元重編的 `zlib` / `gzip` 串流，再交由 LZMA2-9e 統一極限壓縮。
/// 若未找到任何可無損重編的串流，回傳 `Ok(None)` 避免多餘開銷。
pub fn try_encode_ultra(data: &[u8]) -> Result<Option<(Vec<u8>, usize)>> {
    let mut records: Vec<PatchRecord> = Vec::new();
    let mut flattened = Vec::with_capacity(data.len());
    let mut i = 0usize;
    let n = data.len();

    while i < n {
        let b = data[i];
        if (b == 0x78 && i + 1 < n && is_valid_zlib_header(b, data[i + 1]))
            || (b == 0x1F && i + 2 < n && data[i + 1] == 0x8B && data[i + 2] == 0x08)
        {
            if let Some((used, raw_out, kind, level)) = try_unpack_at(data, i) {
                records.push(PatchRecord {
                    orig_offset: i as u64,
                    orig_comp_len: used as u32,
                    raw_len: raw_out.len() as u32,
                    kind,
                    level,
                });
                flattened.extend_from_slice(&raw_out);
                i += used;
                continue;
            }
        }
        flattened.push(b);
        i += 1;
    }

    if records.is_empty() {
        return Ok(None);
    }

    let count = records.len();
    let mut inner = Vec::with_capacity(4 + 8 + 4 + count * 18 + flattened.len());
    inner.extend_from_slice(PRECOMP_MAGIC);
    inner.extend_from_slice(&(data.len() as u64).to_le_bytes());
    inner.extend_from_slice(&(count as u32).to_le_bytes());
    for r in &records {
        inner.extend_from_slice(&r.orig_offset.to_le_bytes());
        inner.extend_from_slice(&r.orig_comp_len.to_le_bytes());
        inner.extend_from_slice(&r.raw_len.to_le_bytes());
        inner.push(r.kind);
        inner.push(r.level);
    }
    inner.extend_from_slice(&flattened);

    let comp = codec_lzma::compress_ultra(&inner)?;
    let mut wrapped = Vec::with_capacity(8 + comp.len());
    wrapped.extend_from_slice(&(inner.len() as u64).to_le_bytes());
    wrapped.extend_from_slice(&comp);

    Ok(Some((wrapped, count)))
}

/// 解碼 `PrecompLzma2` 區塊並以原始 `zlib`/`gzip` 參數精確重封回 100% 位元相同的原檔。
pub fn decode(encoded: &[u8], expected_len: usize) -> Result<Vec<u8>> {
    if encoded.len() < 8 {
        bail!("Precomp 區塊長度不足");
    }
    let inner_len = u64::from_le_bytes(encoded[..8].try_into()?) as usize;
    let inner = codec_lzma::decompress(&encoded[8..], inner_len)?;

    if inner.len() < 16 || &inner[..4] != PRECOMP_MAGIC {
        bail!("無效的 Precomp magic");
    }
    let orig_len = u64::from_le_bytes(inner[4..12].try_into()?) as usize;
    if orig_len != expected_len {
        bail!("Precomp 原始長度不符（預期 {expected_len}，實際 {orig_len}）");
    }
    let count = u32::from_le_bytes(inner[12..16].try_into()?) as usize;
    let mut pos = 16usize;
    let mut records = Vec::with_capacity(count);
    for _ in 0..count {
        if pos + 18 > inner.len() {
            bail!("Precomp patch 表截斷");
        }
        records.push(PatchRecord {
            orig_offset: u64::from_le_bytes(inner[pos..pos + 8].try_into()?),
            orig_comp_len: u32::from_le_bytes(inner[pos + 8..pos + 12].try_into()?),
            raw_len: u32::from_le_bytes(inner[pos + 12..pos + 16].try_into()?),
            kind: inner[pos + 16],
            level: inner[pos + 17],
        });
        pos += 18;
    }

    let flattened = &inner[pos..];
    let mut out = Vec::with_capacity(orig_len);
    let mut flat_pos = 0usize;
    let mut orig_cursor = 0usize;

    for r in records {
        let gap = (r.orig_offset as usize)
            .checked_sub(orig_cursor)
            .ok_or_else(|| anyhow::anyhow!("Precomp offset 順序異常"))?;
        if flat_pos + gap > flattened.len() {
            bail!("Precomp 原始區段截斷");
        }
        out.extend_from_slice(&flattened[flat_pos..flat_pos + gap]);
        flat_pos += gap;
        orig_cursor += gap;

        let raw_end = flat_pos + r.raw_len as usize;
        if raw_end > flattened.len() {
            bail!("Precomp 展開串流截斷");
        }
        let raw_stream = &flattened[flat_pos..raw_end];
        flat_pos = raw_end;

        let recomp = match r.kind {
            KIND_ZLIB => {
                let mut enc = ZlibEncoder::new(Vec::new(), Compression::new(r.level as u32));
                enc.write_all(raw_stream)?;
                enc.finish()?
            }
            KIND_GZIP => {
                let mut enc = GzEncoder::new(Vec::new(), Compression::new(r.level as u32));
                enc.write_all(raw_stream)?;
                enc.finish()?
            }
            other => bail!("未知的 Precomp 串流種類: {other}"),
        };

        if recomp.len() != r.orig_comp_len as usize {
            bail!(
                "Precomp 重編長度不符（預期 {}，實際 {}）",
                r.orig_comp_len,
                recomp.len()
            );
        }
        out.extend_from_slice(&recomp);
        orig_cursor += r.orig_comp_len as usize;
    }

    out.extend_from_slice(&flattened[flat_pos..]);
    if out.len() != expected_len {
        bail!(
            "Precomp 還原總長度不符（預期 {expected_len}，實際 {}）",
            out.len()
        );
    }
    Ok(out)
}
