use std::collections::{HashMap, HashSet};

use anyhow::{bail, Result};

use crate::codec_lzma;

const DELTA_MAGIC: &[u8; 4] = b"DELT";
const OP_LIT: u8 = 0;
const OP_COPY: u8 = 1;
const BLOCK_LEN: usize = 1024;
const SAMPLE_FP_COUNT: usize = 384;
const FP_MIN: usize = 2048;
const FP_MAX: usize = 16384;
// 11-bit mask（平均 2048B 觸發切割，加上 FP_MIN 後平均區塊約 4 KiB，99.9% 於 FP_MAX 前完成內容對齊）
const FP_MASK: u64 = 0xFFE0_0000_0000_0000;

/// 以內容定義邊界（簡化 Gear rolling hash）抽取抗位移指紋集合（最多 512 個 hash）。
/// 就算新舊版本中間插入／刪除幾個 bytes 造成全檔位移，依然能精準命中相似區塊！
pub fn fingerprint(data: &[u8]) -> Vec<u64> {
    if data.len() < FP_MIN * 2 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(SAMPLE_FP_COUNT);
    let mut pos = 0usize;
    let n = data.len();
    while pos + FP_MIN <= n && out.len() < SAMPLE_FP_COUNT {
        let mut h = 0u64;
        let end_max = (pos + FP_MAX).min(n);
        let mut cut = end_max;
        let mut i = pos + FP_MIN;
        // 預熱 64 bytes
        for &b in &data[i.saturating_sub(64)..i] {
            h = (h << 1).wrapping_add(gear_byte(b));
        }
        while i < end_max {
            h = (h << 1).wrapping_add(gear_byte(data[i]));
            if (h & FP_MASK) == 0 {
                cut = i + 1;
                break;
            }
            i += 1;
        }
        let bh = blake3::hash(&data[pos..cut]);
        out.push(u64::from_le_bytes(bh.as_bytes()[..8].try_into().unwrap()));
        pos = cut;
    }
    out
}

#[inline]
fn gear_byte(b: u8) -> u64 {
    // 輕量確定性 64-bit 混合常數（僅供內容邊界切割，非密碼學用途）
    (b as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xBF58_476D_1CE4_E5B9
}

/// 計算兩組指紋的相似重疊率（0.0–1.0）。
pub fn similarity(a: &[u64], b: &[u64]) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let set_a: HashSet<u64> = a.iter().copied().collect();
    let hit = b.iter().filter(|h| set_a.contains(h)).count();
    let denom = a.len().min(b.len()).max(1);
    hit as f64 / denom as f64
}

fn quick_hash(slice: &[u8]) -> u64 {
    // 快速 FNV-1a 64-bit 僅供索引查表（命中後一定執行逐位元組精確比對）
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &b in slice {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// 以純 Rust 建立 `base` 區塊索引，將 `target` 編碼為 `COPY(off, len) / LIT(bytes)` 差分流，
/// 再透過 `LZMA2-9e` 壓縮輸出。
pub fn encode_delta(base: &[u8], target: &[u8]) -> Result<Vec<u8>> {
    if base.len() < BLOCK_LEN || target.is_empty() {
        bail!("Delta 輸入過小");
    }

    // 內容位移抗性索引：32B 短錨點 + 128B/256B 步距，更能抓住重編譯執行檔內的小段相同基本區塊
    const ANCHOR: usize = 32;
    let stride = if base.len() > 64 * 1024 * 1024 {
        256
    } else {
        128
    };
    let mut table: HashMap<u64, usize> = HashMap::with_capacity(base.len() / stride + 1);
    let mut bpos = 0usize;
    while bpos + ANCHOR <= base.len() {
        table.entry(quick_hash(&base[bpos..bpos + ANCHOR])).or_insert(bpos);
        bpos += stride;
    }

    let mut raw = Vec::with_capacity(target.len() / 8 + 64);
    raw.extend_from_slice(DELTA_MAGIC);
    raw.extend_from_slice(&(target.len() as u64).to_le_bytes());

    let mut lit_buf: Vec<u8> = Vec::new();
    let mut pos = 0usize;
    let tlen = target.len();

    let flush_lit = |buf: &mut Vec<u8>, out: &mut Vec<u8>| {
        if !buf.is_empty() {
            out.push(OP_LIT);
            out.extend_from_slice(&(buf.len() as u32).to_le_bytes());
            out.extend_from_slice(buf);
            buf.clear();
        }
    };

    while pos < tlen {
        if pos + ANCHOR <= tlen {
            let h = quick_hash(&target[pos..pos + ANCHOR]);
            if let Some(&mut_off) = table.get(&h) {
                if base[mut_off..mut_off + ANCHOR] == target[pos..pos + ANCHOR] {
                    // 貪婪向前擴展（先檢查先前 lit_buf 尾巴能否也併入 COPY）
                    let mut b_start = mut_off;
                    let mut t_start = pos;
                    while !lit_buf.is_empty()
                        && b_start > 0
                        && base[b_start - 1] == *lit_buf.last().unwrap()
                    {
                        lit_buf.pop();
                        b_start -= 1;
                        t_start -= 1;
                    }
                    let mut match_len = pos + ANCHOR - t_start;
                    let max_ext = (base.len() - b_start)
                        .min(tlen - t_start)
                        .min(16 * 1024 * 1024);
                    while match_len < max_ext
                        && base[b_start + match_len] == target[t_start + match_len]
                    {
                        match_len += 1;
                    }

                    flush_lit(&mut lit_buf, &mut raw);
                    raw.push(OP_COPY);
                    raw.extend_from_slice(&(b_start as u64).to_le_bytes());
                    raw.extend_from_slice(&(match_len as u32).to_le_bytes());
                    pos = t_start + match_len;
                    continue;
                }
            }
        }
        lit_buf.push(target[pos]);
        pos += 1;
        if lit_buf.len() >= 1024 * 1024 {
            flush_lit(&mut lit_buf, &mut raw);
        }
    }
    flush_lit(&mut lit_buf, &mut raw);

    codec_lzma::compress_ultra(&raw)
}

/// 透過 `base` 與 Delta 封包精確還原 `target` 位元組。
pub fn decode_delta(base: &[u8], encoded: &[u8], expected_target_len: usize) -> Result<Vec<u8>> {
    // raw delta 長度上限保守估計，先解壓外層 LZMA2（讀 dict_size + 串流）
    let mut raw = {
        if encoded.len() < 4 {
            bail!("Delta LZMA2 標頭不足");
        }
        let dict_size = u32::from_le_bytes(encoded[..4].try_into()?);
        if dict_size < 4096 {
            bail!("無效的 Delta dict_size");
        }
        let mut reader = lzma_rust2::Lzma2Reader::new(std::io::Cursor::new(&encoded[4..]), dict_size, None);
        let mut buf = Vec::new();
        std::io::Read::read_to_end(&mut reader, &mut buf)?;
        buf
    };
    if raw.len() < 12 || &raw[..4] != DELTA_MAGIC {
        bail!("無效的 DELT 標頭");
    }
    let target_len = u64::from_le_bytes(raw[4..12].try_into()?) as usize;
    if target_len != expected_target_len {
        bail!("Delta 目標長度不符（預期 {expected_target_len}，實際 {target_len}）");
    }
    let _ = &mut raw;

    let mut out = Vec::with_capacity(target_len);
    let mut pos = 12usize;
    while pos < raw.len() {
        let op = raw[pos];
        pos += 1;
        match op {
            OP_LIT => {
                if pos + 4 > raw.len() {
                    bail!("Delta LIT 長度截斷");
                }
                let len = u32::from_le_bytes(raw[pos..pos + 4].try_into()?) as usize;
                pos += 4;
                if pos + len > raw.len() {
                    bail!("Delta LIT 資料截斷");
                }
                out.extend_from_slice(&raw[pos..pos + len]);
                pos += len;
            }
            OP_COPY => {
                if pos + 12 > raw.len() {
                    bail!("Delta COPY 參數截斷");
                }
                let off = u64::from_le_bytes(raw[pos..pos + 8].try_into()?) as usize;
                let len = u32::from_le_bytes(raw[pos + 8..pos + 12].try_into()?) as usize;
                pos += 12;
                let end = off
                    .checked_add(len)
                    .ok_or_else(|| anyhow::anyhow!("Delta COPY 偏移溢位"))?;
                if end > base.len() {
                    bail!("Delta COPY 超出基準檔範圍");
                }
                out.extend_from_slice(&base[off..end]);
            }
            other => bail!("未知 Delta 指令：{other}"),
        }
    }
    if out.len() != expected_target_len {
        bail!("Delta 還原長度不符（預期 {expected_target_len}，實際 {}）", out.len());
    }
    Ok(out)
}
