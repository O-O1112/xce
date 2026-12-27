use anyhow::{bail, Result};

use crate::codec_lzma;
use crate::codec_zstd;

const RAWMEDIA_MAGIC: &[u8; 4] = b"RMD1";
const OUTER_ZSTD: u8 = 0;
const OUTER_LZMA2: u8 = 1;

struct MediaLayout {
    data_offset: usize,
    data_len: usize,
    stride: usize, // 單一取樣/像素組（如 stereo 16-bit PCM = 4B, 24-bit BMP RGB = 3B）
}

/// 解析未壓縮 PCM WAV（audio_format == 1），精準定位 `data` chunk 範圍。
fn parse_wav_layout(data: &[u8]) -> Option<MediaLayout> {
    if data.len() < 44 || &data[0..4] != b"RIFF" || &data[8..12] != b"WAVE" {
        return None;
    }
    let mut pos = 12usize;
    let mut block_align = 0usize;
    let mut is_pcm = false;
    while pos + 8 <= data.len() {
        let id = &data[pos..pos + 4];
        let size = u32::from_le_bytes(data[pos + 4..pos + 8].try_into().ok()?) as usize;
        let body_start = pos + 8;
        let body_end = body_start.saturating_add(size).min(data.len());
        if id == b"fmt " && size >= 16 && body_end - body_start >= 16 {
            let fmt_tag = u16::from_le_bytes([data[body_start], data[body_start + 1]]);
            let align = u16::from_le_bytes([data[body_start + 12], data[body_start + 13]]) as usize;
            if fmt_tag == 1 && (1..=16).contains(&align) {
                is_pcm = true;
                block_align = align;
            } else {
                return None;
            }
        } else if id == b"data" && is_pcm && block_align > 0 {
            let usable = body_end - body_start;
            if usable >= 256 {
                return Some(MediaLayout {
                    data_offset: body_start,
                    data_len: usable,
                    stride: block_align,
                });
            }
            return None;
        }
        let step = 8usize.saturating_add(size + (size & 1));
        pos = pos.saturating_add(step);
    }
    None
}

/// 解析未壓縮 BMP（BI_RGB, 8/24/32 bpp）。
fn parse_bmp_layout(data: &[u8]) -> Option<MediaLayout> {
    if data.len() < 54 || &data[0..2] != b"BM" {
        return None;
    }
    let pixel_offset = u32::from_le_bytes(data[10..14].try_into().ok()?) as usize;
    let dib_size = u32::from_le_bytes(data[14..18].try_into().ok()?) as usize;
    let bpp = u16::from_le_bytes([data[28], data[29]]) as usize;
    let comp = u32::from_le_bytes(data[30..34].try_into().ok()?);
    if dib_size < 40 || comp != 0 || pixel_offset >= data.len() {
        return None;
    }
    let stride = match bpp {
        8 => 1,
        24 => 3,
        32 => 4,
        _ => return None,
    };
    let data_len = data.len() - pixel_offset;
    if data_len < 256 {
        return None;
    }
    Some(MediaLayout {
        data_offset: pixel_offset,
        data_len,
        stride,
    })
}

fn detect_layout(data: &[u8]) -> Option<MediaLayout> {
    parse_wav_layout(data).or_else(|| parse_bmp_layout(data))
}

/// 通道分離（De-interleave）+ 一階 byte-plane Delta 差分，完整雙射可逆。
fn transform_forward(region: &[u8], stride: usize) -> Vec<u8> {
    let n = region.len();
    let mut out = Vec::with_capacity(n);
    for ch in 0..stride {
        let mut prev = 0u8;
        let mut i = ch;
        while i < n {
            let cur = region[i];
            out.push(cur.wrapping_sub(prev));
            prev = cur;
            i += stride;
        }
    }
    out
}

fn transform_inverse(transformed: &[u8], stride: usize) -> Vec<u8> {
    let n = transformed.len();
    let mut out = vec![0u8; n];
    let mut src_pos = 0usize;
    for ch in 0..stride {
        let mut acc = 0u8;
        let mut i = ch;
        while i < n {
            acc = acc.wrapping_add(transformed[src_pos]);
            src_pos += 1;
            out[i] = acc;
            i += stride;
        }
    }
    out
}

/// 純 Rust 未壓縮 BMP / PCM WAV 無損通道分離＋Delta 壓縮器。
pub fn try_encode(
    data: &[u8],
    use_lzma2: bool,
    zstd_level: i32,
    threads: u32,
) -> Result<Option<Vec<u8>>> {
    let Some(layout) = detect_layout(data) else {
        return Ok(None);
    };
    let end = layout.data_offset + layout.data_len;
    let prefix = &data[..layout.data_offset];
    let suffix = &data[end..];
    let transformed = transform_forward(&data[layout.data_offset..end], layout.stride);

    let mut inner = Vec::with_capacity(4 + 8 + 8 + 8 + 1 + data.len());
    inner.extend_from_slice(RAWMEDIA_MAGIC);
    inner.extend_from_slice(&(data.len() as u64).to_le_bytes());
    inner.extend_from_slice(&(layout.data_offset as u64).to_le_bytes());
    inner.extend_from_slice(&(layout.data_len as u64).to_le_bytes());
    inner.push(layout.stride as u8);
    inner.extend_from_slice(prefix);
    inner.extend_from_slice(&transformed);
    inner.extend_from_slice(suffix);

    let (outer_tag, comp) = if use_lzma2 {
        (OUTER_LZMA2, codec_lzma::compress_ultra(&inner)?)
    } else {
        (OUTER_ZSTD, codec_zstd::compress(&inner, zstd_level, threads)?)
    };

    let mut wrapped = Vec::with_capacity(9 + comp.len());
    wrapped.push(outer_tag);
    wrapped.extend_from_slice(&(inner.len() as u64).to_le_bytes());
    wrapped.extend_from_slice(&comp);
    Ok(Some(wrapped))
}

/// 解碼並 100% 逐位元還原未壓縮 BMP / PCM WAV。
pub fn decode(encoded: &[u8], expected_len: usize) -> Result<Vec<u8>> {
    if encoded.len() < 9 {
        bail!("RawMedia 區塊長度不足");
    }
    let outer_tag = encoded[0];
    let inner_len = u64::from_le_bytes(encoded[1..9].try_into()?) as usize;
    let inner = match outer_tag {
        OUTER_ZSTD => codec_zstd::decompress(&encoded[9..], inner_len)?,
        OUTER_LZMA2 => codec_lzma::decompress(&encoded[9..], inner_len)?,
        other => bail!("未知的 RawMedia 外層標籤: {other}"),
    };

    let header_len = 4 + 8 + 8 + 8 + 1;
    if inner.len() < header_len || &inner[..4] != RAWMEDIA_MAGIC {
        bail!("無效的 RawMedia magic");
    }
    let orig_len = u64::from_le_bytes(inner[4..12].try_into()?) as usize;
    if orig_len != expected_len {
        bail!("RawMedia 原始長度不符（預期 {expected_len}，實際 {orig_len}）");
    }
    let data_offset = u64::from_le_bytes(inner[12..20].try_into()?) as usize;
    let data_len = u64::from_le_bytes(inner[20..28].try_into()?) as usize;
    let stride = inner[28] as usize;
    if stride == 0 || stride > 16 || data_offset.saturating_add(data_len) > orig_len {
        bail!("RawMedia 參數異常");
    }
    if inner.len() != header_len + orig_len {
        bail!("RawMedia 內部資料長度不一致");
    }

    let body = &inner[header_len..];
    let prefix = &body[..data_offset];
    let trans = &body[data_offset..data_offset + data_len];
    let suffix = &body[data_offset + data_len..];
    let restored_region = transform_inverse(trans, stride);

    let mut out = Vec::with_capacity(orig_len);
    out.extend_from_slice(prefix);
    out.extend_from_slice(&restored_region);
    out.extend_from_slice(suffix);
    Ok(out)
}
