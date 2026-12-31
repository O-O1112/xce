use std::io::{Cursor, Read, Write};

use anyhow::{bail, Context, Result};
use ppmd_rust::{Ppmd7Decoder, Ppmd7Encoder, PPMD7_MAX_MEM_SIZE, PPMD7_MIN_MEM_SIZE};

/// 純 Rust PPMd7（7-Zip PPMdH 移植版，零 C 依賴、`#![forbid(unsafe_code)]`）。
/// Payload 格式：`order (1B)` + `mem_size (u32 LE)` + PPMd7 編碼流（含 end marker）。
pub fn compress(data: &[u8], order: u32, max_mem_mb: u32) -> Result<Vec<u8>> {
    let order = order.clamp(2, 32);
    let max_mem = (max_mem_mb.max(1) * 1024 * 1024).min(PPMD7_MAX_MEM_SIZE);
    let fit_mem = (data.len().saturating_mul(2) as u32)
        .max(1024 * 1024)
        .min(max_mem)
        .max(PPMD7_MIN_MEM_SIZE);

    let mut out = Vec::with_capacity(data.len() / 3 + 16);
    out.push(order as u8);
    out.extend_from_slice(&fit_mem.to_le_bytes());

    let mut enc = Ppmd7Encoder::new(&mut out, order, fit_mem)
        .map_err(|_| anyhow::anyhow!("PPMd7 編碼器初始化失敗"))?;
    enc.write_all(data).context("PPMd7 壓縮寫入失敗")?;
    let _ = enc.finish(true).context("PPMd7 結束編碼失敗")?;
    Ok(out)
}

/// 解碼 PPMd7 並嚴格驗證未壓縮長度與 range decoder 結束狀態。
pub fn decompress(encoded: &[u8], expected_len: usize) -> Result<Vec<u8>> {
    if encoded.len() < 5 {
        bail!("PPMd7 區塊標頭不足");
    }
    let order = encoded[0] as u32;
    let mem_size = u32::from_le_bytes(encoded[1..5].try_into()?);
    if !(2..=64).contains(&order) || mem_size < PPMD7_MIN_MEM_SIZE {
        bail!("無效的 PPMd7 參數：order={order}, mem_size={mem_size}");
    }
    let mut dec = Ppmd7Decoder::new(Cursor::new(&encoded[5..]), order, mem_size)
        .map_err(|_| anyhow::anyhow!("PPMd7 解碼器初始化失敗"))?;
    let mut out = Vec::with_capacity(expected_len);
    dec.read_to_end(&mut out).context("PPMd7 解壓失敗")?;
    if out.len() != expected_len {
        bail!("PPMd7 解壓長度不符（預期 {expected_len}，實際 {}）", out.len());
    }
    if !dec.is_finished_ok() {
        bail!("PPMd7 串流結束狀態異常（資料可能損壞）");
    }
    Ok(out)
}
