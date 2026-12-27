use std::path::Path;

/// 判斷是否可能為 x86/x64 執行檔（PE MZ / ELF / 常見副檔名），僅在有可能獲益時試行 BCJ。
pub fn looks_like_x86_binary(path: &Path, sample: &[u8]) -> bool {
    if sample.len() >= 4 {
        if &sample[..2] == b"MZ" || &sample[..4] == b"\x7fELF" {
            return true;
        }
    }
    if let Some(ext) = path.extension().and_then(|s| s.to_str()) {
        return matches!(
            ext.to_ascii_lowercase().as_str(),
            "exe" | "dll" | "so" | "sys" | "dylib" | "ocx" | "pyd"
        );
    }
    false
}

/// 純 Rust 可逆 x86 E8/E9 (CALL/JMP) BCJ 預處理濾鏡（編碼：相對 → 絕對）。
/// 透過跳過已改寫的 4-byte 運算元，對任意輸入皆數學保證 100% 雙射可逆。
pub fn encode_x86(data: &[u8]) -> Vec<u8> {
    let mut out = data.to_vec();
    let len = out.len();
    if len < 5 {
        return out;
    }
    let mut i = 0usize;
    while i + 5 <= len {
        let b = out[i];
        if b == 0xE8 || b == 0xE9 {
            let rel = i32::from_le_bytes([out[i + 1], out[i + 2], out[i + 3], out[i + 4]]);
            let abs = rel.wrapping_add(i as i32);
            out[i + 1..i + 5].copy_from_slice(&abs.to_le_bytes());
            i += 5;
        } else {
            i += 1;
        }
    }
    out
}

/// 純 Rust 可逆 x86 E8/E9 (CALL/JMP) BCJ 還原濾鏡（解碼：絕對 → 相對）。
pub fn decode_x86(data: &[u8]) -> Vec<u8> {
    let mut out = data.to_vec();
    let len = out.len();
    if len < 5 {
        return out;
    }
    let mut i = 0usize;
    while i + 5 <= len {
        let b = out[i];
        if b == 0xE8 || b == 0xE9 {
            let abs = i32::from_le_bytes([out[i + 1], out[i + 2], out[i + 3], out[i + 4]]);
            let rel = abs.wrapping_sub(i as i32);
            out[i + 1..i + 5].copy_from_slice(&rel.to_le_bytes());
            i += 5;
        } else {
            i += 1;
        }
    }
    out
}
