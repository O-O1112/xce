use std::io::Cursor;

use anyhow::{bail, Context, Result};
use lepton_jpeg::{decode_lepton, encode_lepton_verify, EnabledFeatures, DEFAULT_THREAD_POOL};

/// 使用 Microsoft 官方純 Rust `lepton_jpeg` 執行 100% 位元級無損 JPEG 重編碼。
/// 僅在「成功轉碼」、「內建逐位元驗證通過」且「體積確實比原檔更小」時回傳 `Some(encoded)`；
/// 任何不支援的變體或負壓縮情況皆回傳 `Ok(None)`，由外層安全回退 `Store`。
pub fn try_encode(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 128 || data[0] != 0xFF || data[1] != 0xD8 || data[2] != 0xFF {
        return None;
    }
    let mut features = EnabledFeatures::compat_lepton_vector_write();
    features.stop_reading_at_eoi = false;

    let (encoded, _metrics) = encode_lepton_verify(data, &features, &DEFAULT_THREAD_POOL).ok()?;
    if encoded.len() >= data.len() {
        return None;
    }
    Some(encoded)
}

/// 解碼 Lepton 無損重編碼區塊，並強制檢查還原後 JPEG 長度與原始位元數完全一致。
pub fn decode(encoded: &[u8], expected_len: usize) -> Result<Vec<u8>> {
    let mut features = EnabledFeatures::compat_lepton_vector_write();
    features.stop_reading_at_eoi = false;

    let mut reader = Cursor::new(encoded);
    let mut out = Vec::with_capacity(expected_len);
    decode_lepton(&mut reader, &mut out, &features, &DEFAULT_THREAD_POOL)
        .context("Lepton JPEG 無損解碼失敗")?;

    if out.len() != expected_len {
        bail!(
            "Lepton JPEG 還原長度不符（預期 {expected_len}，實際 {}）",
            out.len()
        );
    }
    Ok(out)
}
