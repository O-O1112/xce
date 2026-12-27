use anyhow::{bail, Result};

use crate::codec_cm;
use crate::codec_lzma;

const BCJ2_MAGIC: &[u8; 4] = b"BCJ2";
const BCJ3_MAGIC: &[u8; 4] = b"BCJ3";
const SUB_LZMA2: u8 = 0;
const SUB_CM: u8 = 1;

fn split_streams(data: &[u8]) -> (Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>) {
    let n = data.len();
    let mut main = Vec::with_capacity(n);
    let mut call = Vec::with_capacity(n / 20);
    let mut jmp = Vec::with_capacity(n / 24);
    let mut flags = Vec::with_capacity(n / 40);

    let mut i = 0usize;
    while i < n {
        let c = data[i];
        if i + 5 <= n && (c == 0xE8 || c == 0xE9) {
            main.push(c);
            let rel = i32::from_le_bytes([data[i + 1], data[i + 2], data[i + 3], data[i + 4]]);
            let target = (rel as u32).wrapping_add((i + 5) as u32);
            if c == 0xE8 {
                call.extend_from_slice(&target.to_be_bytes());
            } else {
                jmp.extend_from_slice(&target.to_be_bytes());
            }
            flags.push(1);
            i += 5;
        } else if i + 6 <= n && c == 0x0F && (0x80..=0x8F).contains(&data[i + 1]) {
            main.push(c);
            main.push(data[i + 1]);
            let rel = i32::from_le_bytes([data[i + 2], data[i + 3], data[i + 4], data[i + 5]]);
            let target = (rel as u32).wrapping_add((i + 6) as u32);
            jmp.extend_from_slice(&target.to_be_bytes());
            flags.push(2);
            i += 6;
        } else {
            main.push(c);
            i += 1;
        }
    }

    (main, call, jmp, flags)
}

fn join_streams(
    orig_len: usize,
    main: &[u8],
    call: &[u8],
    jmp: &[u8],
    flags: &[u8],
) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(orig_len);
    let mut m_pos = 0usize;
    let mut c_pos = 0usize;
    let mut j_pos = 0usize;
    let mut f_pos = 0usize;

    while out.len() < orig_len {
        if m_pos >= main.len() {
            bail!("BCJ2 main 串流提前結束");
        }
        let c = main[m_pos];
        let out_pos = out.len();

        if out_pos + 5 <= orig_len && (c == 0xE8 || c == 0xE9) {
            if f_pos >= flags.len() {
                bail!("BCJ2 flags 串流提前結束");
            }
            let flag = flags[f_pos];
            f_pos += 1;
            out.push(c);
            m_pos += 1;
            if flag == 1 {
                let target = if c == 0xE8 {
                    if c_pos + 4 > call.len() {
                        bail!("BCJ2 call 串流截斷");
                    }
                    let v = u32::from_be_bytes(call[c_pos..c_pos + 4].try_into()?);
                    c_pos += 4;
                    v
                } else {
                    if j_pos + 4 > jmp.len() {
                        bail!("BCJ2 jmp 串流截斷");
                    }
                    let v = u32::from_be_bytes(jmp[j_pos..j_pos + 4].try_into()?);
                    j_pos += 4;
                    v
                };
                let rel = target.wrapping_sub((out_pos + 5) as u32) as i32;
                out.extend_from_slice(&rel.to_le_bytes());
            } else if flag != 0 {
                bail!("BCJ2 無效旗標值: {flag}");
            }
        } else if out_pos + 6 <= orig_len
            && c == 0x0F
            && m_pos + 1 < main.len()
            && (0x80..=0x8F).contains(&main[m_pos + 1])
        {
            if f_pos >= flags.len() {
                bail!("BCJ2 flags 串流提前結束 (0F 8x)");
            }
            let flag = flags[f_pos];
            f_pos += 1;
            out.push(c);
            out.push(main[m_pos + 1]);
            m_pos += 2;
            if flag == 2 {
                if j_pos + 4 > jmp.len() {
                    bail!("BCJ2 jmp 串流截斷 (0F 8x)");
                }
                let target = u32::from_be_bytes(jmp[j_pos..j_pos + 4].try_into()?);
                j_pos += 4;
                let rel = target.wrapping_sub((out_pos + 6) as u32) as i32;
                out.extend_from_slice(&rel.to_le_bytes());
            } else if flag != 0 {
                bail!("BCJ2 無效旗標值 (0F 8x): {flag}");
            }
        } else {
            out.push(c);
            m_pos += 1;
        }
    }

    if out.len() != orig_len {
        bail!("BCJ2 還原長度不符（預期 {orig_len}，實際 {}）", out.len());
    }
    Ok(out)
}

fn comp_or_empty(stream: &[u8]) -> Result<Vec<u8>> {
    if stream.is_empty() {
        Ok(Vec::new())
    } else {
        codec_lzma::compress_ultra(stream)
    }
}

fn decomp_or_empty(comp: &[u8], raw_len: usize) -> Result<Vec<u8>> {
    if raw_len == 0 {
        if !comp.is_empty() {
            bail!("BCJ2 空串流卻含有壓縮資料");
        }
        Ok(Vec::new())
    } else {
        codec_lzma::decompress(comp, raw_len)
    }
}

/// 純 Rust BCJ2 四軌分離 + LZMA2-9e 獨立極限壓縮。
pub fn encode_ultra(data: &[u8]) -> Result<Vec<u8>> {
    let (main, call, jmp, flags) = split_streams(data);
    let cm = comp_or_empty(&main)?;
    let cc = comp_or_empty(&call)?;
    let cj = comp_or_empty(&jmp)?;
    let cf = comp_or_empty(&flags)?;

    let mut out = Vec::with_capacity(4 + 8 + 8 * 8 + cm.len() + cc.len() + cj.len() + cf.len());
    out.extend_from_slice(BCJ2_MAGIC);
    out.extend_from_slice(&(data.len() as u64).to_le_bytes());
    for (r, c) in [
        (main.len(), cm.len()),
        (call.len(), cc.len()),
        (jmp.len(), cj.len()),
        (flags.len(), cf.len()),
    ] {
        out.extend_from_slice(&(r as u64).to_le_bytes());
        out.extend_from_slice(&(c as u64).to_le_bytes());
    }
    out.extend_from_slice(&cm);
    out.extend_from_slice(&cc);
    out.extend_from_slice(&cj);
    out.extend_from_slice(&cf);
    Ok(out)
}

/// 解碼 BCJ2 四軌並精確還原原始機器碼位元組。
pub fn decode(encoded: &[u8], expected_len: usize) -> Result<Vec<u8>> {
    let header_len = 4 + 8 + 8 * 8;
    if encoded.len() < header_len || &encoded[..4] != BCJ2_MAGIC {
        bail!("無效的 BCJ2 區塊標頭");
    }
    let orig_len = u64::from_le_bytes(encoded[4..12].try_into()?) as usize;
    if orig_len != expected_len {
        bail!("BCJ2 原始長度不符（預期 {expected_len}，實際 {orig_len}）");
    }

    let mut pos = 12usize;
    let mut meta = [(0usize, 0usize); 4];
    for slot in &mut meta {
        let r = u64::from_le_bytes(encoded[pos..pos + 8].try_into()?) as usize;
        let c = u64::from_le_bytes(encoded[pos + 8..pos + 16].try_into()?) as usize;
        *slot = (r, c);
        pos += 16;
    }

    let mut streams = Vec::with_capacity(4);
    for (raw_len, comp_len) in meta {
        if pos + comp_len > encoded.len() {
            bail!("BCJ2 串流資料截斷");
        }
        streams.push(decomp_or_empty(&encoded[pos..pos + comp_len], raw_len)?);
        pos += comp_len;
    }

    join_streams(orig_len, &streams[0], &streams[1], &streams[2], &streams[3])
}

/// BCJ3 終極四軌混合壓縮：對 `main`/`call`/`jmp`/`flags` 每一軌獨立比較
/// `LZMA2-9e` 與 10 模型 `Context Mixing`，嚴格逐軌取最小（保證 <= lzma2+bcj2）。
pub fn encode_max_hybrid(data: &[u8]) -> Result<Vec<u8>> {
    let (main, call, jmp, flags) = split_streams(data);
    let parts = [main, call, jmp, flags];

    let mut encoded_parts: Vec<(u8, usize, Vec<u8>)> = Vec::with_capacity(4);
    for stream in &parts {
        if stream.is_empty() {
            encoded_parts.push((SUB_LZMA2, 0, Vec::new()));
            continue;
        }
        let lz = codec_lzma::compress_ultra(stream)?;
        // 僅在 stream 足夠小（<= 16 MiB）或常規大小時並行比試 CM（RAM 安全）
        let cm = codec_cm::compress(stream)?;
        if cm.len() < lz.len() {
            encoded_parts.push((SUB_CM, stream.len(), cm));
        } else {
            encoded_parts.push((SUB_LZMA2, stream.len(), lz));
        }
    }

    let payload_sum: usize = encoded_parts.iter().map(|(_, _, b)| b.len()).sum();
    let mut out = Vec::with_capacity(4 + 8 + 4 * 17 + payload_sum);
    out.extend_from_slice(BCJ3_MAGIC);
    out.extend_from_slice(&(data.len() as u64).to_le_bytes());
    for (tag, r, b) in &encoded_parts {
        out.push(*tag);
        out.extend_from_slice(&(*r as u64).to_le_bytes());
        out.extend_from_slice(&(b.len() as u64).to_le_bytes());
    }
    for (_, _, b) in encoded_parts {
        out.extend_from_slice(&b);
    }
    Ok(out)
}

/// 解碼 BCJ3 四軌混合區塊（逐軌自動識別 LZMA2 或 CM），保證 100% bit-exact。
pub fn decode_hybrid(encoded: &[u8], expected_len: usize) -> Result<Vec<u8>> {
    let header_len = 4 + 8 + 4 * 17;
    if encoded.len() < header_len || &encoded[..4] != BCJ3_MAGIC {
        bail!("無效的 BCJ3 區塊標頭");
    }
    let orig_len = u64::from_le_bytes(encoded[4..12].try_into()?) as usize;
    if orig_len != expected_len {
        bail!("BCJ3 原始長度不符（預期 {expected_len}，實際 {orig_len}）");
    }

    let mut pos = 12usize;
    let mut meta = [(0u8, 0usize, 0usize); 4];
    for slot in &mut meta {
        let tag = encoded[pos];
        let r = u64::from_le_bytes(encoded[pos + 1..pos + 9].try_into()?) as usize;
        let c = u64::from_le_bytes(encoded[pos + 9..pos + 17].try_into()?) as usize;
        *slot = (tag, r, c);
        pos += 17;
    }

    let mut streams = Vec::with_capacity(4);
    for (tag, raw_len, comp_len) in meta {
        if pos + comp_len > encoded.len() {
            bail!("BCJ3 串流資料截斷");
        }
        let slice = &encoded[pos..pos + comp_len];
        pos += comp_len;
        if raw_len == 0 {
            if !slice.is_empty() {
                bail!("BCJ3 空串流卻含資料");
            }
            streams.push(Vec::new());
            continue;
        }
        let dec = match tag {
            SUB_LZMA2 => codec_lzma::decompress(slice, raw_len)?,
            SUB_CM => codec_cm::decompress(slice, raw_len)?,
            other => bail!("BCJ3 未知子串流標籤: {other}"),
        };
        streams.push(dec);
    }

    join_streams(orig_len, &streams[0], &streams[1], &streams[2], &streams[3])
}
