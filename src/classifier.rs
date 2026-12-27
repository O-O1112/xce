use std::path::Path;

use serde_json::Value;

use crate::constants::HIGH_ENTROPY_THRESHOLD;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileClass {
    /// 已壓縮影音／封存檔／加密檔等高熵資料，無損模式下直接 Store。
    HighEntropy,
    /// 結構化 JSONL / NDJSON 日誌，優先嘗試 3 版列式＋字典＋Delta。
    StructuredJsonl,
    /// 一般文字、程式碼、二進位執行檔等，走 1 版多執行緒 Zstd。
    General,
}

/// 計算樣本的 Shannon 資訊熵（0.0 ~ 8.0 bits/byte）。
pub fn shannon_entropy(sample: &[u8]) -> f64 {
    if sample.is_empty() {
        return 0.0;
    }
    let mut counts = [0u64; 256];
    for &b in sample {
        counts[b as usize] += 1;
    }
    let len = sample.len() as f64;
    let mut entropy = 0.0f64;
    for &c in &counts {
        if c == 0 {
            continue;
        }
        let p = (c as f64) / len;
        entropy -= p * p.log2();
    }
    entropy
}

/// 快速檢查樣本是否為結構化 JSONL / NDJSON。
pub fn looks_like_jsonl(sample: &[u8]) -> bool {
    let text = match std::str::from_utf8(sample) {
        Ok(s) => s,
        Err(e) => match std::str::from_utf8(&sample[..e.valid_up_to()]) {
            Ok(s) => s,
            Err(_) => return false,
        },
    };

    let mut tested = 0usize;
    let mut ok = 0usize;
    for line in text.lines().take(24) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // 只檢查看起來完整的行（避免 sample 截斷處誤判）
        if !trimmed.starts_with('{') || !trimmed.ends_with('}') {
            tested += 1;
            continue;
        }
        tested += 1;
        if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(trimmed) {
            if map.len() >= 2 {
                ok += 1;
            }
        }
    }

    tested >= 3 && ok * 4 >= tested * 3
}

/// 判斷是否為常見已知不可無損再壓的媒體或壓縮副檔名。
fn is_known_compressed_ext(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|s| s.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "zip" | "gz" | "xz" | "7z" | "rar" | "zst" | "xce"
            | "mp4" | "mkv" | "mov" | "webm" | "avi"
            | "mp3" | "aac" | "m4a" | "ogg" | "opus" | "flac"
            | "jpg" | "jpeg" | "png" | "webp" | "avif" | "heic" | "jxl"
    )
}

/// 依樣本內容與副檔名綜合判斷檔案類別。
pub fn classify_file(path: &Path, sample: &[u8]) -> FileClass {
    if sample.len() >= 512 {
        let ent = shannon_entropy(sample);
        if ent >= HIGH_ENTROPY_THRESHOLD {
            return FileClass::HighEntropy;
        }
        // 若已知為壓縮格式且熵值也很高，直接跳過避免浪費時間
        if is_known_compressed_ext(path) && ent >= 7.50 {
            return FileClass::HighEntropy;
        }
    }

    if looks_like_jsonl(sample) {
        return FileClass::StructuredJsonl;
    }

    FileClass::General
}
