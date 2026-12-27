use std::collections::HashMap;

use anyhow::{bail, Result};
use serde_json::Value;

use crate::codec_zstd;

const COL_MAGIC: &[u8; 4] = b"JCL1";
const COL_INT_DELTA: u8 = 0;
const COL_INT_RAW: u8 = 1;
const COL_DICT_STR: u8 = 2;
const COL_RAW_JSON: u8 = 3;

#[derive(Debug, Clone)]
enum ColumnKind {
    IntDelta,
    IntRaw,
    DictStr,
    RawJson,
}

#[derive(Debug)]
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
    let zz = ((v << 1) ^ (v >> 63)) as u64;
    put_varint(out, zz);
}

fn put_bytes(out: &mut Vec<u8>, b: &[u8]) {
    put_varint(out, b.len() as u64);
    out.extend_from_slice(b);
}

fn read_u8(data: &[u8], pos: &mut usize) -> Result<u8> {
    if *pos >= data.len() {
        bail!("JSONL 列式資料截斷 (u8)");
    }
    let v = data[*pos];
    *pos += 1;
    Ok(v)
}

fn read_u32(data: &[u8], pos: &mut usize) -> Result<u32> {
    if *pos + 4 > data.len() {
        bail!("JSONL 列式資料截斷 (u32)");
    }
    let v = u32::from_le_bytes(data[*pos..*pos + 4].try_into()?);
    *pos += 4;
    Ok(v)
}

fn read_u64(data: &[u8], pos: &mut usize) -> Result<u64> {
    if *pos + 8 > data.len() {
        bail!("JSONL 列式資料截斷 (u64)");
    }
    let v = u64::from_le_bytes(data[*pos..*pos + 8].try_into()?);
    *pos += 8;
    Ok(v)
}

fn read_i64(data: &[u8], pos: &mut usize) -> Result<i64> {
    if *pos + 8 > data.len() {
        bail!("JSONL 列式資料截斷 (i64)");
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
        bail!("JSONL 列式資料截斷 (bytes)");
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
    if digits.is_empty() {
        return None;
    }
    // 禁止 -0 與前導 0（如 01），確保數字還原後逐 byte 完全一致
    if digits[0] == b'0' && (neg || digits.len() > 1) {
        return None;
    }
    if !digits.iter().all(|b| b.is_ascii_digit()) {
        return None;
    }
    std::str::from_utf8(bytes).ok()?.parse::<i64>().ok()
}

fn is_valid_scalar_raw(bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return false;
    }
    if matches!(bytes, b"true" | b"false" | b"null") {
        return true;
    }
    bytes
        .iter()
        .all(|b| b.is_ascii_digit() || matches!(b, b'-' | b'+' | b'.' | b'e' | b'E'))
}

/// 零配置快速掃描單行 canonical JSON 物件，直接切出各欄位原始位元組切片。
/// 因完全逐位元比對 `{`、`"key":`、`,` 與 `}`，匹配成功即保證位元級無損。
fn scan_canonical_row<'a>(
    line: &'a [u8],
    key_tokens: &[Vec<u8>],
    out_vals: &mut [&'a [u8]],
) -> bool {
    if line.len() < 4 || line[0] != b'{' || line[line.len() - 1] != b'}' {
        return false;
    }
    let mut pos = 1usize;
    let end_brace = line.len() - 1;

    for (c, ktok) in key_tokens.iter().enumerate() {
        if c > 0 {
            if pos >= end_brace || line[pos] != b',' {
                return false;
            }
            pos += 1;
        }
        if pos + ktok.len() > end_brace || &line[pos..pos + ktok.len()] != ktok.as_slice() {
            return false;
        }
        pos += ktok.len();
        if pos >= end_brace {
            return false;
        }

        let val_start = pos;
        if line[pos] == b'"' {
            pos += 1;
            let mut closed = false;
            while pos < end_brace {
                let b = line[pos];
                // 含反斜線或控制字元時交給 exceptions 旁路保存，確保 100% 無轉義差異
                if b == b'\\' || b < 0x20 {
                    return false;
                }
                if b == b'"' {
                    pos += 1;
                    closed = true;
                    break;
                }
                pos += 1;
            }
            if !closed {
                return false;
            }
        } else {
            while pos < end_brace && line[pos] != b',' {
                pos += 1;
            }
            let raw = &line[val_start..pos];
            if !is_valid_scalar_raw(raw) {
                return false;
            }
        }
        out_vals[c] = &line[val_start..pos];
    }

    pos == end_brace
}

/// 嘗試將位元組區塊以 3 版「列式 + 字典 + Delta + 例外行旁路 + Zstd」編碼。
/// 採用零配置 canonical 掃描熱路徑，確保 100% bit-exact 且大幅提升編碼速度。
pub fn try_encode(data: &[u8], zstd_level: i32, threads: u32) -> Result<Option<Vec<u8>>> {
    let lines = split_lines_exact(data);
    if lines.len() < 8 {
        return Ok(None);
    }

    // 1. 抽樣找出主導 schema（鍵名與順序）
    let mut schema_counts: HashMap<Vec<String>, usize> = HashMap::new();
    let sample_n = lines.len().min(64);
    for ls in &lines[..sample_n] {
        if let Ok(Value::Object(map)) = serde_json::from_slice::<Value>(ls.body) {
            if map.len() >= 2 && map.len() <= 64 {
                let keys: Vec<String> = map.keys().cloned().collect();
                *schema_counts.entry(keys).or_insert(0) += 1;
            }
        }
    }
    let Some((schema_keys, best_count)) = schema_counts.into_iter().max_by_key(|(_, c)| *c) else {
        return Ok(None);
    };
    if best_count * 4 < sample_n * 3 {
        return Ok(None);
    }

    let num_cols = schema_keys.len();
    let total_rows = lines.len();

    // 預先編譯每個鍵名的精確 JSON token（例："ts":）供零配置比對
    let mut key_tokens: Vec<Vec<u8>> = Vec::with_capacity(num_cols);
    for k in &schema_keys {
        let mut tok = Vec::with_capacity(k.len() + 3);
        serde_json::to_writer(&mut tok, k)?;
        tok.push(b':');
        key_tokens.push(tok);
    }

    // 2. 零配置掃描全行：存入原始切片 Vec<&[u8]>，例外行走原始位元組旁路
    let mut is_exception = vec![0u8; (total_rows + 7) / 8];
    let mut columns: Vec<Vec<&[u8]>> = (0..num_cols)
        .map(|_| Vec::with_capacity(total_rows))
        .collect();
    let mut exceptions: Vec<&[u8]> = Vec::new();
    let mut row_scratch: Vec<&[u8]> = vec![b""; num_cols];
    let mut schema_rows = 0usize;

    for (row_idx, ls) in lines.iter().enumerate() {
        if scan_canonical_row(ls.body, &key_tokens, &mut row_scratch) {
            for (c, &val_slice) in row_scratch.iter().enumerate() {
                columns[c].push(val_slice);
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

    // 3. 決定每一欄位的最佳壓縮表示法（單次掃描同時快取 Int 與 DictStr 編碼結果）
    let mut col_kinds = Vec::with_capacity(num_cols);
    let mut parsed_ints: Vec<Option<Vec<i64>>> = vec![None; num_cols];
    let mut parsed_dicts: Vec<Option<(Vec<&[u8]>, Vec<u32>)>> = vec![None; num_cols];

    for (c, col) in columns.iter().enumerate() {
        if parse_canonical_i64(col[0]).is_some() {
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
                let mut mono_or_small = 0usize;
                for i in 1..sample_m {
                    let diff = ints[i].wrapping_sub(ints[i - 1]).unsigned_abs();
                    if diff < ints[i].unsigned_abs() {
                        mono_or_small += 1;
                    }
                }
                if sample_m > 1 && mono_or_small * 4 >= (sample_m - 1) * 3 {
                    col_kinds.push(ColumnKind::IntDelta);
                } else {
                    col_kinds.push(ColumnKind::IntRaw);
                }
                parsed_ints[c] = Some(ints);
                continue;
            }
        }

        // 單次完成低基數字典偵測 + ID 陣列建立，消除重複雜湊
        if col[0].len() >= 2 && col[0][0] == b'"' && col[0][col[0].len() - 1] == b'"' {
            let mut all_str = true;
            let mut low_card = true;
            let mut dict_list: Vec<&[u8]> = Vec::new();
            let mut dict_map: HashMap<&[u8], u32> = HashMap::new();
            let mut ids: Vec<u32> = Vec::with_capacity(col.len());
            for &raw in col {
                if raw.len() < 2 || raw[0] != b'"' || raw[raw.len() - 1] != b'"' {
                    all_str = false;
                    break;
                }
                let inner = &raw[1..raw.len() - 1];
                let id = if let Some(&existing) = dict_map.get(inner) {
                    existing
                } else {
                    if std::str::from_utf8(inner).is_err() {
                        all_str = false;
                        break;
                    }
                    let new_id = dict_list.len() as u32;
                    dict_list.push(inner);
                    dict_map.insert(inner, new_id);
                    if dict_list.len() > 4096 && dict_list.len() * 4 > col.len() {
                        low_card = false;
                        break;
                    }
                    new_id
                };
                ids.push(id);
            }
            if all_str && low_card {
                col_kinds.push(ColumnKind::DictStr);
                parsed_dicts[c] = Some((dict_list, ids));
                continue;
            }
        }

        col_kinds.push(ColumnKind::RawJson);
    }

    // 4. 決定行尾格式（uniform \n, uniform \r\n, or per-line）
    let all_lf = lines.iter().all(|l| l.ending == 1);
    let all_crlf = lines.iter().all(|l| l.ending == 2);
    let ending_mode: u8 = if all_lf {
        0
    } else if all_crlf {
        1
    } else {
        2
    };

    // 5. 序列化緊湊二進位列式 payload（完全相容既有 JCL1 格式）
    let mut payload = Vec::with_capacity(data.len() / 2);
    payload.extend_from_slice(COL_MAGIC);
    put_u64(&mut payload, data.len() as u64);
    put_u32(&mut payload, total_rows as u32);
    put_u32(&mut payload, schema_rows as u32);
    payload.push(ending_mode);
    if ending_mode == 2 {
        for l in &lines {
            payload.push(l.ending);
        }
    }

    payload.extend_from_slice(&is_exception);

    put_u32(&mut payload, num_cols as u32);
    for k in &schema_keys {
        put_bytes(&mut payload, k.as_bytes());
    }

    for (c, kind) in col_kinds.iter().enumerate() {
        let col = &columns[c];
        match kind {
            ColumnKind::IntDelta => {
                payload.push(COL_INT_DELTA);
                let ints = parsed_ints[c].as_ref().unwrap();
                let first = ints[0];
                put_i64(&mut payload, first);
                let mut prev = first;
                for &curr in &ints[1..] {
                    put_zigzag(&mut payload, curr.wrapping_sub(prev));
                    prev = curr;
                }
            }
            ColumnKind::IntRaw => {
                payload.push(COL_INT_RAW);
                let ints = parsed_ints[c].as_ref().unwrap();
                for &curr in ints {
                    put_zigzag(&mut payload, curr);
                }
            }
            ColumnKind::DictStr => {
                payload.push(COL_DICT_STR);
                let (dict_list, ids) = parsed_dicts[c].as_ref().unwrap();
                put_u32(&mut payload, dict_list.len() as u32);
                for s in dict_list {
                    put_bytes(&mut payload, s);
                }
                for &id in ids {
                    put_varint(&mut payload, id as u64);
                }
            }
            ColumnKind::RawJson => {
                payload.push(COL_RAW_JSON);
                for &raw in col {
                    put_bytes(&mut payload, raw);
                }
            }
        }
    }

    put_u32(&mut payload, exceptions.len() as u32);
    for &ex in &exceptions {
        put_bytes(&mut payload, ex);
    }

    let compressed = codec_zstd::compress(&payload, zstd_level, threads)?;
    let mut wrapped = Vec::with_capacity(8 + compressed.len());
    put_u64(&mut wrapped, payload.len() as u64);
    wrapped.extend_from_slice(&compressed);

    Ok(Some(wrapped))
}

/// 解碼 3 版列式 JSONL 區塊，位元級精確還原原始資料。
pub fn decode(encoded: &[u8], expected_raw_len: usize) -> Result<Vec<u8>> {
    if encoded.len() < 8 {
        bail!("JSONL 區塊長度不足");
    }
    let payload_len = u64::from_le_bytes(encoded[..8].try_into()?) as usize;
    let payload = codec_zstd::decompress(&encoded[8..], payload_len)?;
    if payload.len() != payload_len {
        bail!(
            "JSONL 內層 payload 長度不符（預期 {payload_len}，實際 {}）",
            payload.len()
        );
    }

    let mut pos = 0usize;
    if payload.len() < 4 || &payload[..4] != COL_MAGIC {
        bail!("無效的 JSONL 列式 magic");
    }
    pos += 4;

    let raw_len = read_u64(&payload, &mut pos)? as usize;
    if raw_len != expected_raw_len {
        bail!("JSONL 原始長度不符（預期 {expected_raw_len}，實際 {raw_len}）");
    }
    let total_rows = read_u32(&payload, &mut pos)? as usize;
    let schema_rows = read_u32(&payload, &mut pos)? as usize;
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
        bail!("JSONL 例外 bitset 截斷");
    }
    let is_exception = &payload[pos..pos + bitset_len];
    pos += bitset_len;

    let num_cols = read_u32(&payload, &mut pos)? as usize;
    let mut key_tokens: Vec<Vec<u8>> = Vec::with_capacity(num_cols);
    for _ in 0..num_cols {
        let kb = read_bytes(&payload, &mut pos)?;
        let kstr = std::str::from_utf8(kb)?;
        let mut tok = Vec::with_capacity(kstr.len() + 3);
        serde_json::to_writer(&mut tok, kstr)?;
        tok.push(b':');
        key_tokens.push(tok);
    }

    // 還原每個欄位的 JSON 值 bytes
    enum DecodedCol {
        Ints(Vec<i64>),
        Dict { table: Vec<Vec<u8>>, ids: Vec<u32> },
        Raw(Vec<Vec<u8>>),
    }

    let mut cols: Vec<DecodedCol> = Vec::with_capacity(num_cols);
    for _ in 0..num_cols {
        let tag = read_u8(&payload, &mut pos)?;
        match tag {
            COL_INT_DELTA => {
                let mut vals = Vec::with_capacity(schema_rows);
                if schema_rows > 0 {
                    let mut curr = read_i64(&payload, &mut pos)?;
                    vals.push(curr);
                    for _ in 1..schema_rows {
                        let d = read_zigzag(&payload, &mut pos)?;
                        curr = curr.wrapping_add(d);
                        vals.push(curr);
                    }
                }
                cols.push(DecodedCol::Ints(vals));
            }
            COL_INT_RAW => {
                let mut vals = Vec::with_capacity(schema_rows);
                for _ in 0..schema_rows {
                    vals.push(read_zigzag(&payload, &mut pos)?);
                }
                cols.push(DecodedCol::Ints(vals));
            }
            COL_DICT_STR => {
                let dict_len = read_u32(&payload, &mut pos)? as usize;
                let mut table = Vec::with_capacity(dict_len);
                for _ in 0..dict_len {
                    let sb = read_bytes(&payload, &mut pos)?;
                    let s = std::str::from_utf8(sb)?;
                    let mut quoted = Vec::with_capacity(s.len() + 2);
                    serde_json::to_writer(&mut quoted, s)?;
                    table.push(quoted);
                }
                let mut ids = Vec::with_capacity(schema_rows);
                for _ in 0..schema_rows {
                    ids.push(read_varint(&payload, &mut pos)? as u32);
                }
                cols.push(DecodedCol::Dict { table, ids });
            }
            COL_RAW_JSON => {
                let mut raws = Vec::with_capacity(schema_rows);
                for _ in 0..schema_rows {
                    raws.push(read_bytes(&payload, &mut pos)?.to_vec());
                }
                cols.push(DecodedCol::Raw(raws));
            }
            other => bail!("未知的欄位編碼標籤: {other}"),
        }
    }

    let ex_count = read_u32(&payload, &mut pos)? as usize;
    let mut exceptions = Vec::with_capacity(ex_count);
    for _ in 0..ex_count {
        exceptions.push(read_bytes(&payload, &mut pos)?);
    }

    // 依序精確重建原始位元組
    let mut out = Vec::with_capacity(raw_len);
    let mut s_idx = 0usize;
    let mut ex_idx = 0usize;
    let mut num_buf = String::with_capacity(24);

    for row_idx in 0..total_rows {
        let is_ex = (is_exception[row_idx / 8] & (1 << (row_idx % 8))) != 0;
        if is_ex {
            if ex_idx >= exceptions.len() {
                bail!("例外行索引越界");
            }
            out.extend_from_slice(exceptions[ex_idx]);
            ex_idx += 1;
        } else {
            out.push(b'{');
            for c in 0..num_cols {
                if c > 0 {
                    out.push(b',');
                }
                out.extend_from_slice(&key_tokens[c]);
                match &cols[c] {
                    DecodedCol::Ints(vals) => {
                        use std::fmt::Write;
                        num_buf.clear();
                        let _ = write!(&mut num_buf, "{}", vals[s_idx]);
                        out.extend_from_slice(num_buf.as_bytes());
                    }
                    DecodedCol::Dict { table, ids } => {
                        let id = ids[s_idx] as usize;
                        if id >= table.len() {
                            bail!("字典索引越界");
                        }
                        out.extend_from_slice(&table[id]);
                    }
                    DecodedCol::Raw(raws) => {
                        out.extend_from_slice(&raws[s_idx]);
                    }
                }
            }
            out.push(b'}');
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
            "JSONL 解壓長度驗證失敗（預期 {expected_raw_len}，實際 {}）",
            out.len()
        );
    }

    Ok(out)
}
