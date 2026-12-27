use std::collections::HashMap;

use anyhow::{bail, Result};

use crate::codec_lzma;
use crate::codec_zstd;

const CSV_MAGIC: &[u8; 4] = b"CSV1";
const COL_INT_DELTA: u8 = 0;
const COL_INT_RAW: u8 = 1;
const COL_DICT_STR: u8 = 2;
const COL_RAW_BYTES: u8 = 3;
const OUTER_ZSTD: u8 = 0;
const OUTER_LZMA2: u8 = 1;

struct LineSlice<'a> {
    body: &'a [u8],
    ending: u8, // 0 = none, 1 = \n, 2 = \r\n
}

fn split_lines_exact(data: &[u8]) -> Vec<LineSlice<'_>> {
    let mut lines = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < data.len() {
        if data[i] == b'\n' {
            if i > start && data[i - 1] == b'\r' {
                lines.push(LineSlice {
                    body: &data[start..i - 1],
                    ending: 2,
                });
            } else {
                lines.push(LineSlice {
                    body: &data[start..i],
                    ending: 1,
                });
            }
            start = i + 1;
        }
        i += 1;
    }
    if start < data.len() {
        lines.push(LineSlice {
            body: &data[start..],
            ending: 0,
        });
    }
    lines
}

fn put_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_u64(out: &mut Vec<u8>, v: u64) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_i64(out: &mut Vec<u8>, v: i64) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push(((v as u8) & 0x7F) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn put_zigzag(out: &mut Vec<u8>, v: i64) {
    put_varint(out, ((v << 1) ^ (v >> 63)) as u64);
}

fn put_bytes(out: &mut Vec<u8>, b: &[u8]) {
    put_varint(out, b.len() as u64);
    out.extend_from_slice(b);
}

fn read_u8(data: &[u8], pos: &mut usize) -> Result<u8> {
    if *pos >= data.len() {
        bail!("CSV 列式資料截斷 (u8)");
    }
    let v = data[*pos];
    *pos += 1;
    Ok(v)
}

fn read_u32(data: &[u8], pos: &mut usize) -> Result<u32> {
    if *pos + 4 > data.len() {
        bail!("CSV 列式資料截斷 (u32)");
    }
    let v = u32::from_le_bytes(data[*pos..*pos + 4].try_into()?);
    *pos += 4;
    Ok(v)
}

fn read_u64(data: &[u8], pos: &mut usize) -> Result<u64> {
    if *pos + 8 > data.len() {
        bail!("CSV 列式資料截斷 (u64)");
    }
    let v = u64::from_le_bytes(data[*pos..*pos + 8].try_into()?);
    *pos += 8;
    Ok(v)
}

fn read_i64(data: &[u8], pos: &mut usize) -> Result<i64> {
    if *pos + 8 > data.len() {
        bail!("CSV 列式資料截斷 (i64)");
    }
    let v = i64::from_le_bytes(data[*pos..*pos + 8].try_into()?);
    *pos += 8;
    Ok(v)
}

fn read_varint(data: &[u8], pos: &mut usize) -> Result<u64> {
    let mut result = 0u64;
    let mut shift = 0u32;
    loop {
        if shift >= 64 {
            bail!("無效 varint");
        }
        let b = read_u8(data, pos)?;
        result |= ((b & 0x7F) as u64) << shift;
        if b & 0x80 == 0 {
            return Ok(result);
        }
        shift += 7;
    }
}

fn read_zigzag(data: &[u8], pos: &mut usize) -> Result<i64> {
    let zz = read_varint(data, pos)?;
    Ok(((zz >> 1) as i64) ^ -((zz & 1) as i64))
}

fn read_bytes<'a>(data: &'a [u8], pos: &mut usize) -> Result<&'a [u8]> {
    let len = read_varint(data, pos)? as usize;
    if *pos + len > data.len() {
        bail!("CSV 列式資料截斷 (bytes)");
    }
    let s = &data[*pos..*pos + len];
    *pos += len;
    Ok(s)
}

fn parse_canonical_i64(bytes: &[u8]) -> Option<i64> {
    if bytes.is_empty() {
        return None;
    }
    let (neg, digits) = if bytes[0] == b'-' {
        (true, &bytes[1..])
    } else {
        (false, bytes)
    };
    if digits.is_empty() || (digits[0] == b'0' && (neg || digits.len() > 1)) {
        return None;
    }
    if !digits.iter().all(|b| b.is_ascii_digit()) {
        return None;
    }
    std::str::from_utf8(bytes).ok()?.parse::<i64>().ok()
}

/// 快速切分無引號跳脫的 CSV/TSV 列；若含引號 `"` 則交由例外行旁路保存，確保 100% 位元無損。
fn split_simple_fields<'a>(line: &'a [u8], delim: u8, expected_cols: usize, out: &mut Vec<&'a [u8]>) -> bool {
    if line.contains(&b'"') {
        return false;
    }
    out.clear();
    let mut start = 0usize;
    for (i, &b) in line.iter().enumerate() {
        if b == delim {
            out.push(&line[start..i]);
            start = i + 1;
        }
    }
    out.push(&line[start..]);
    out.len() == expected_cols
}

/// 純 Rust CSV/TSV 無損列式編碼器（鍵欄分離 + 整數 Delta + 字串字典 + 例外行旁路）。
pub fn try_encode(
    data: &[u8],
    use_lzma2: bool,
    zstd_level: i32,
    threads: u32,
) -> Result<Option<Vec<u8>>> {
    let lines = split_lines_exact(data);
    if lines.len() < 8 {
        return Ok(None);
    }

    // 抽樣決定分隔符（`,` 或 `\t`）與主導欄位數
    let sample_n = lines.len().min(32);
    let mut chosen: Option<(u8, usize, usize)> = None;
    for delim in [b',', b'\t'] {
        let mut counts: HashMap<usize, usize> = HashMap::new();
        for ls in &lines[..sample_n] {
            if ls.body.is_empty() || ls.body.contains(&b'"') {
                continue;
            }
            let c = ls.body.iter().filter(|&&b| b == delim).count() + 1;
            if c >= 2 && c <= 256 {
                *counts.entry(c).or_insert(0) += 1;
            }
        }
        if let Some((cols, hit)) = counts.into_iter().max_by_key(|(_, v)| *v) {
            if hit * 4 >= sample_n * 3 {
                match chosen {
                    Some((_, _, best_hit)) if hit <= best_hit => {}
                    _ => chosen = Some((delim, cols, hit)),
                }
            }
        }
    }
    let Some((delim, num_cols, _)) = chosen else {
        return Ok(None);
    };

    let total_rows = lines.len();
    let mut is_exception = vec![0u8; (total_rows + 7) / 8];
    let mut columns: Vec<Vec<&[u8]>> = (0..num_cols)
        .map(|_| Vec::with_capacity(total_rows))
        .collect();
    let mut exceptions: Vec<&[u8]> = Vec::new();
    let mut row_scratch: Vec<&[u8]> = Vec::with_capacity(num_cols);
    let mut schema_rows = 0usize;

    for (row_idx, ls) in lines.iter().enumerate() {
        if split_simple_fields(ls.body, delim, num_cols, &mut row_scratch) {
            for (c, &cell) in row_scratch.iter().enumerate() {
                columns[c].push(cell);
            }
            schema_rows += 1;
        } else {
            is_exception[row_idx / 8] |= 1 << (row_idx % 8);
            exceptions.push(ls.body);
        }
    }

    if schema_rows < 8 || exceptions.len() > total_rows / 2 {
        return Ok(None);
    }

    let all_lf = lines.iter().all(|l| l.ending == 1);
    let all_crlf = lines.iter().all(|l| l.ending == 2);
    let ending_mode: u8 = if all_lf {
        0
    } else if all_crlf {
        1
    } else {
        2
    };

    let mut payload = Vec::with_capacity(data.len() / 2 + 64);
    payload.extend_from_slice(CSV_MAGIC);
    put_u64(&mut payload, data.len() as u64);
    put_u32(&mut payload, total_rows as u32);
    put_u32(&mut payload, schema_rows as u32);
    put_u32(&mut payload, num_cols as u32);
    payload.push(delim);
    payload.push(ending_mode);
    if ending_mode == 2 {
        for l in &lines {
            payload.push(l.ending);
        }
    }
    payload.extend_from_slice(&is_exception);

    // 單次掃描決定各欄位編碼策略並寫出
    for col in &columns {
        if let Some(_first) = parse_canonical_i64(col[0]) {
            let mut ints = Vec::with_capacity(col.len());
            let mut all_i64 = true;
            for &raw in col {
                if let Some(v) = parse_canonical_i64(raw) {
                    ints.push(v);
                } else {
                    all_i64 = false;
                    break;
                }
            }
            if all_i64 {
                let sample_m = ints.len().min(32);
                let mut mono_small = 0usize;
                for i in 1..sample_m {
                    let diff = ints[i].wrapping_sub(ints[i - 1]).unsigned_abs();
                    if diff < ints[i].unsigned_abs() {
                        mono_small += 1;
                    }
                }
                if sample_m > 1 && mono_small * 4 >= (sample_m - 1) * 3 {
                    payload.push(COL_INT_DELTA);
                    put_i64(&mut payload, ints[0]);
                    let mut prev = ints[0];
                    for &curr in &ints[1..] {
                        put_zigzag(&mut payload, curr.wrapping_sub(prev));
                        prev = curr;
                    }
                } else {
                    payload.push(COL_INT_RAW);
                    for &curr in &ints {
                        put_zigzag(&mut payload, curr);
                    }
                }
                continue;
            }
        }

        // 嘗試低基數字串字典
        let mut dict_list: Vec<&[u8]> = Vec::new();
        let mut dict_map: HashMap<&[u8], u32> = HashMap::new();
        let mut ids: Vec<u32> = Vec::with_capacity(col.len());
        let mut low_card = true;
        for &raw in col {
            let id = if let Some(&existing) = dict_map.get(raw) {
                existing
            } else {
                let next_id = dict_list.len() as u32;
                dict_list.push(raw);
                dict_map.insert(raw, next_id);
                if dict_list.len() > 4096 && dict_list.len() * 4 > col.len() {
                    low_card = false;
                    break;
                }
                next_id
            };
            ids.push(id);
        }

        if low_card {
            payload.push(COL_DICT_STR);
            put_u32(&mut payload, dict_list.len() as u32);
            for s in &dict_list {
                put_bytes(&mut payload, s);
            }
            for id in ids {
                put_varint(&mut payload, id as u64);
            }
        } else {
            payload.push(COL_RAW_BYTES);
            for &raw in col {
                put_bytes(&mut payload, raw);
            }
        }
    }

    put_u32(&mut payload, exceptions.len() as u32);
    for &ex in &exceptions {
        put_bytes(&mut payload, ex);
    }

    let (outer_tag, comp) = if use_lzma2 {
        (OUTER_LZMA2, codec_lzma::compress_ultra(&payload)?)
    } else {
        (OUTER_ZSTD, codec_zstd::compress(&payload, zstd_level, threads)?)
    };

    let mut wrapped = Vec::with_capacity(9 + comp.len());
    wrapped.push(outer_tag);
    put_u64(&mut wrapped, payload.len() as u64);
    wrapped.extend_from_slice(&comp);
    Ok(Some(wrapped))
}

/// 解碼 CSV/TSV 列式區塊，100% 位元級精確還原原始資料。
pub fn decode(encoded: &[u8], expected_raw_len: usize) -> Result<Vec<u8>> {
    if encoded.len() < 9 {
        bail!("CSV 列式區塊長度不足");
    }
    let outer_tag = encoded[0];
    let payload_len = u64::from_le_bytes(encoded[1..9].try_into()?) as usize;
    let payload = match outer_tag {
        OUTER_ZSTD => codec_zstd::decompress(&encoded[9..], payload_len)?,
        OUTER_LZMA2 => codec_lzma::decompress(&encoded[9..], payload_len)?,
        other => bail!("未知的 CSV 外層壓縮標籤: {other}"),
    };

    let mut pos = 0usize;
    if payload.len() < 4 || &payload[..4] != CSV_MAGIC {
        bail!("無效的 CSV 列式 magic");
    }
    pos += 4;
    let raw_len = read_u64(&payload, &mut pos)? as usize;
    if raw_len != expected_raw_len {
        bail!("CSV 原始長度不符（預期 {expected_raw_len}，實際 {raw_len}）");
    }
    let total_rows = read_u32(&payload, &mut pos)? as usize;
    let schema_rows = read_u32(&payload, &mut pos)? as usize;
    let num_cols = read_u32(&payload, &mut pos)? as usize;
    let delim = read_u8(&payload, &mut pos)?;
    let ending_mode = read_u8(&payload, &mut pos)?;
    let endings: Vec<u8> = if ending_mode == 2 {
        let mut e = Vec::with_capacity(total_rows);
        for _ in 0..total_rows {
            e.push(read_u8(&payload, &mut pos)?);
        }
        e
    } else {
        Vec::new()
    };

    let bitset_len = (total_rows + 7) / 8;
    if pos + bitset_len > payload.len() {
        bail!("CSV 例外 bitset 截斷");
    }
    let is_exception = &payload[pos..pos + bitset_len];
    pos += bitset_len;

    enum DecCol<'a> {
        Ints(Vec<i64>),
        Dict { table: Vec<&'a [u8]>, ids: Vec<u32> },
        Raw(Vec<&'a [u8]>),
    }

    let mut cols: Vec<DecCol<'_>> = Vec::with_capacity(num_cols);
    for _ in 0..num_cols {
        let tag = read_u8(&payload, &mut pos)?;
        match tag {
            COL_INT_DELTA => {
                let mut vals = Vec::with_capacity(schema_rows);
                if schema_rows > 0 {
                    let mut curr = read_i64(&payload, &mut pos)?;
                    vals.push(curr);
                    for _ in 1..schema_rows {
                        curr = curr.wrapping_add(read_zigzag(&payload, &mut pos)?);
                        vals.push(curr);
                    }
                }
                cols.push(DecCol::Ints(vals));
            }
            COL_INT_RAW => {
                let mut vals = Vec::with_capacity(schema_rows);
                for _ in 0..schema_rows {
                    vals.push(read_zigzag(&payload, &mut pos)?);
                }
                cols.push(DecCol::Ints(vals));
            }
            COL_DICT_STR => {
                let dict_len = read_u32(&payload, &mut pos)? as usize;
                let mut table = Vec::with_capacity(dict_len);
                for _ in 0..dict_len {
                    table.push(read_bytes(&payload, &mut pos)?);
                }
                let mut ids = Vec::with_capacity(schema_rows);
                for _ in 0..schema_rows {
                    ids.push(read_varint(&payload, &mut pos)? as u32);
                }
                cols.push(DecCol::Dict { table, ids });
            }
            COL_RAW_BYTES => {
                let mut raws = Vec::with_capacity(schema_rows);
                for _ in 0..schema_rows {
                    raws.push(read_bytes(&payload, &mut pos)?);
                }
                cols.push(DecCol::Raw(raws));
            }
            other => bail!("未知的 CSV 欄位標籤: {other}"),
        }
    }

    let ex_count = read_u32(&payload, &mut pos)? as usize;
    let mut exceptions = Vec::with_capacity(ex_count);
    for _ in 0..ex_count {
        exceptions.push(read_bytes(&payload, &mut pos)?);
    }

    let mut out = Vec::with_capacity(raw_len);
    let mut s_idx = 0usize;
    let mut ex_idx = 0usize;
    let mut num_buf = String::with_capacity(24);

    for row_idx in 0..total_rows {
        let is_ex = (is_exception[row_idx / 8] & (1 << (row_idx % 8))) != 0;
        if is_ex {
            if ex_idx >= exceptions.len() {
                bail!("CSV 例外行索引越界");
            }
            out.extend_from_slice(exceptions[ex_idx]);
            ex_idx += 1;
        } else {
            for (c, col) in cols.iter().enumerate() {
                if c > 0 {
                    out.push(delim);
                }
                match col {
                    DecCol::Ints(vals) => {
                        use std::fmt::Write;
                        num_buf.clear();
                        let _ = write!(&mut num_buf, "{}", vals[s_idx]);
                        out.extend_from_slice(num_buf.as_bytes());
                    }
                    DecCol::Dict { table, ids } => {
                        let id = ids[s_idx] as usize;
                        if id >= table.len() {
                            bail!("CSV 字典索引越界");
                        }
                        out.extend_from_slice(table[id]);
                    }
                    DecCol::Raw(raws) => out.extend_from_slice(raws[s_idx]),
                }
            }
            s_idx += 1;
        }

        let end = match ending_mode {
            0 => 1,
            1 => 2,
            _ => endings[row_idx],
        };
        match end {
            1 => out.push(b'\n'),
            2 => out.extend_from_slice(b"\r\n"),
            _ => {}
        }
    }

    if out.len() != expected_raw_len {
        bail!(
            "CSV 還原總長度不符（預期 {expected_raw_len}，實際 {}）",
            out.len()
        );
    }
    Ok(out)
}
