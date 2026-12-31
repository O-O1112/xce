use std::collections::HashMap;

use anyhow::{bail, Result};

const WRT_MAGIC: &[u8; 4] = b"WRT1";
const SINGLE_MAX: usize = 126; // bytes 0x80..=0xFD
const EXT_MAX: usize = 256;    // [0xFE, 0x00..=0xFF]
const DICT_MAX: usize = SINGLE_MAX + EXT_MAX; // 382 tokens

/// 判斷區塊是否像高度可讀的文字／XML／程式碼（避免在二進位上浪費時間）。
pub fn looks_like_text(data: &[u8]) -> bool {
    if data.len() < 1024 {
        return false;
    }
    let sample = &data[..data.len().min(65_536)];
    let mut good = 0usize;
    for &b in sample {
        if (0x20..=0x7E).contains(&b) || b == b'\n' || b == b'\r' || b == b'\t' {
            good += 1;
        }
    }
    good * 100 >= sample.len() * 82
}

/// 100% 雙射可逆 WRT 動態詞彙與 XML 標籤預處理：
/// - `0x00..=0x7F`：原樣 ASCII
/// - `0x80..=0xFD`：1-byte 字典 token（前 126 高頻詞/標籤）
/// - `0xFE, id`：2-byte 字典 token（第 127..382 高頻詞/標籤）
/// - `0xFF, lit`：原始資料中的任何 `>= 0x80` 位元組（數學保證無衝突 100% 無損）
pub fn try_encode(data: &[u8]) -> Option<Vec<u8>> {
    if !looks_like_text(data) {
        return None;
    }

    // 抽樣統計（最多掃前 16 MiB，避免超大檔詞表掃描太久）
    let scan_end = data.len().min(16 * 1024 * 1024);
    let mut freq: HashMap<&[u8], usize> = HashMap::new();
    let mut i = 0usize;
    while i < scan_end {
        let b = data[i];
        if b == b'<' {
            let start = i;
            let mut j = i + 1;
            while j < scan_end && j - start <= 24 && data[j] != b'>' && data[j] != b'\n' && data[j] != b'<' {
                j += 1;
            }
            if j < scan_end && data[j] == b'>' && j - start >= 2 {
                *freq.entry(&data[start..=j]).or_insert(0) += 1;
                i = j + 1;
                continue;
            }
        }
        if b.is_ascii_alphabetic() {
            let start = i;
            let mut j = i + 1;
            while j < scan_end && j - start <= 20 && data[j].is_ascii_alphabetic() {
                j += 1;
            }
            let len = j - start;
            if (3..=20).contains(&len) {
                *freq.entry(&data[start..j]).or_insert(0) += 1;
            }
            i = j;
            continue;
        }
        i += 1;
    }

    // 依淨收益 `(len - 2) * count - len - 2` 排序挑出前 382 個最佳詞彙/標籤
    let mut ranked: Vec<(&[u8], isize)> = freq
        .into_iter()
        .filter_map(|(tok, cnt)| {
            let gain = ((tok.len() as isize) - 2) * (cnt as isize) - (tok.len() as isize) - 2;
            if gain > 24 && cnt >= 6 {
                Some((tok, gain))
            } else {
                None
            }
        })
        .collect();
    if ranked.len() < 8 {
        return None;
    }
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    ranked.truncate(DICT_MAX);

    let dict: Vec<&[u8]> = ranked.into_iter().map(|(t, _)| t).collect();
    let mut lookup: HashMap<&[u8], u16> = HashMap::with_capacity(dict.len());
    for (idx, tok) in dict.iter().enumerate() {
        lookup.insert(*tok, idx as u16);
    }

    let mut out = Vec::with_capacity(data.len());
    out.extend_from_slice(WRT_MAGIC);
    out.extend_from_slice(&(dict.len() as u16).to_le_bytes());
    for tok in &dict {
        out.push(tok.len() as u8);
        out.extend_from_slice(tok);
    }

    let mut p = 0usize;
    let n = data.len();
    while p < n {
        let b = data[p];
        if b == b'<' {
            let start = p;
            let mut j = p + 1;
            while j < n && j - start <= 24 && data[j] != b'>' && data[j] != b'\n' && data[j] != b'<' {
                j += 1;
            }
            if j < n && data[j] == b'>' && j - start >= 2 {
                if let Some(&id) = lookup.get(&data[start..=j]) {
                    emit_token(&mut out, id);
                    p = j + 1;
                    continue;
                }
            }
        }
        if b.is_ascii_alphabetic() {
            let start = p;
            let mut j = p + 1;
            while j < n && j - start <= 20 && data[j].is_ascii_alphabetic() {
                j += 1;
            }
            if (3..=20).contains(&(j - start)) {
                if let Some(&id) = lookup.get(&data[start..j]) {
                    emit_token(&mut out, id);
                    p = j;
                    continue;
                }
            }
            for &ch in &data[start..j] {
                out.push(ch);
            }
            p = j;
            continue;
        }
        if b >= 0x80 {
            out.push(0xFF);
            out.push(b);
        } else {
            out.push(b);
        }
        p += 1;
    }

    if out.len() < data.len() {
        Some(out)
    } else {
        None
    }
}

#[inline]
fn emit_token(out: &mut Vec<u8>, id: u16) {
    if (id as usize) < SINGLE_MAX {
        out.push(0x80 + id as u8);
    } else {
        out.push(0xFE);
        out.push((id as usize - SINGLE_MAX) as u8);
    }
}

/// 100% 無損還原 WRT1 轉碼資料至原始位元組。
pub fn decode(encoded: &[u8]) -> Result<Vec<u8>> {
    if encoded.len() < 6 || &encoded[..4] != WRT_MAGIC {
        bail!("無效的 WRT1 區塊標頭");
    }
    let dict_len = u16::from_le_bytes(encoded[4..6].try_into()?) as usize;
    if dict_len > DICT_MAX {
        bail!("WRT1 詞表數量異常：{dict_len}");
    }
    let mut pos = 6usize;
    let mut dict: Vec<&[u8]> = Vec::with_capacity(dict_len);
    for _ in 0..dict_len {
        if pos >= encoded.len() {
            bail!("WRT1 詞表截斷");
        }
        let tlen = encoded[pos] as usize;
        pos += 1;
        if pos + tlen > encoded.len() {
            bail!("WRT1 詞彙內容截斷");
        }
        dict.push(&encoded[pos..pos + tlen]);
        pos += tlen;
    }

    let mut out = Vec::with_capacity(encoded.len().saturating_mul(2));
    while pos < encoded.len() {
        let b = encoded[pos];
        pos += 1;
        if b < 0x80 {
            out.push(b);
        } else if b == 0xFF {
            if pos >= encoded.len() {
                bail!("WRT1 跳脫序列截斷");
            }
            out.push(encoded[pos]);
            pos += 1;
        } else if b == 0xFE {
            if pos >= encoded.len() {
                bail!("WRT1 擴充 token 截斷");
            }
            let idx = SINGLE_MAX + encoded[pos] as usize;
            pos += 1;
            let tok = dict.get(idx).ok_or_else(|| anyhow::anyhow!("WRT1 token 越界：{idx}"))?;
            out.extend_from_slice(tok);
        } else {
            let idx = (b - 0x80) as usize;
            let tok = dict.get(idx).ok_or_else(|| anyhow::anyhow!("WRT1 token 越界：{idx}"))?;
            out.extend_from_slice(tok);
        }
    }
    Ok(out)
}
