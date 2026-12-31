use std::io::{Cursor, Read, Write};

use anyhow::{bail, Context, Result};
use lzma_rust2::{EncodeMode, Lzma2Options, Lzma2Reader, Lzma2Writer};

/// 純 Rust LZMA2-9 極限壓縮（最大 match length 273 + 深度搜尋 512，零 C 依賴）。
/// Payload 前 4 bytes 紀錄實際 dict_size (u32 LE)，解壓端可精準配置最低記憶體。
pub fn compress_ultra(data: &[u8]) -> Result<Vec<u8>> {
    compress_with_dict(data, 64 * 1024 * 1024)
}

/// 支援超大字典（最高 256 MiB）的純 Rust LZMA2-9 壓縮，供大檔跨邊界長距離去重使用。
pub fn compress_with_dict(data: &[u8], max_dict_bytes: u32) -> Result<Vec<u8>> {
    let mut opts = Lzma2Options::with_preset(9);
    let safe_max = max_dict_bytes.clamp(4096, 256 * 1024 * 1024);
    let fit_dict = (data.len().max(4096) as u32)
        .checked_next_power_of_two()
        .unwrap_or(safe_max);
    let dict_size = fit_dict.clamp(4096, safe_max);
    opts.lzma_options.dict_size = dict_size;
    opts.lzma_options.mode = EncodeMode::Normal;
    opts.lzma_options.nice_len = 273;
    opts.lzma_options.depth_limit = 512;

    let mut out = Vec::with_capacity(data.len() / 2 + 16);
    out.extend_from_slice(&dict_size.to_le_bytes());

    let mut writer = Lzma2Writer::new(&mut out, opts);
    writer.write_all(data).context("LZMA2 寫入壓縮失敗")?;
    writer.finish().context("LZMA2 結束壓縮失敗")?;
    Ok(out)
}

/// 解碼 LZMA2 區塊並強制檢查精確未壓縮長度。
pub fn decompress(encoded: &[u8], expected_len: usize) -> Result<Vec<u8>> {
    if encoded.len() < 4 {
        bail!("LZMA2 區塊長度不足");
    }
    let dict_size = u32::from_le_bytes(encoded[..4].try_into()?);
    if dict_size < 4096 {
        bail!("無效的 LZMA2 dict_size: {dict_size}");
    }
    let cursor = Cursor::new(&encoded[4..]);
    let mut reader = Lzma2Reader::new(cursor, dict_size, None);
    let mut out = Vec::with_capacity(expected_len);
    reader
        .read_to_end(&mut out)
        .context("LZMA2 解壓失敗")?;
    if out.len() != expected_len {
        bail!(
            "LZMA2 解壓長度不符（預期 {expected_len}，實際 {}）",
            out.len()
        );
    }
    Ok(out)
}
