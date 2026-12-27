use std::path::Path;

use serde_json::Value;

use crate::constants::HIGH_ENTROPY_THRESHOLD;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum FileClass {
    /// JPEG 影像（SOI `\xFF\xD8\xFF`），走 Microsoft Lepton 純 Rust 無損重編碼。
    Jpeg,
    /// 結構化 JSONL / NDJSON 日誌，走列式＋字典＋Delta。
    StructuredJsonl,
    /// 結構化 CSV / TSV 表格，走列式＋字典＋Delta。
    Csv,
    /// 未壓縮 PCM WAV 或 BI_RGB BMP，走通道分離＋一階 Delta 差分。
    RawMediaBmpWav,
    /// x86/x64 執行檔（PE MZ / ELF / 常見副檔名），走 BCJ / BCJ2 專屬管線。
    X86Binary,
    /// 已壓縮影音／封存檔／加密檔等高熵資料，預設 Store（Ultra/Max 僅於偵測到內嵌 zlib/gzip 簽章時試行 precomp）。
    HighEntropy,
    /// 一般文字、程式碼、混合二進位等。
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

/// 快速檢查樣本是否為 JPEG 影像。
pub fn looks_like_jpeg(sample: &[u8]) -> bool {
    sample.len() >= 4 && sample[0] == 0xFF && sample[1] == 0xD8 && sample[2] == 0xFF
}

/// 快速檢查樣本是否為未壓縮 PCM WAV 或 BI_RGB BMP。
pub fn looks_like_raw_bmp_or_wav(sample: &[u8]) -> bool {
    // WAV: RIFF....WAVE
    if sample.len() >= 44 && &sample[0..4] == b"RIFF" && &sample[8..12] == b"WAVE" {
        return true;
    }
    // BMP: "BM" header with BITMAPINFOHEADER (size >= 40) and BI_RGB (compression == 0)
    if sample.len() >= 54 && &sample[0..2] == b"BM" {
        let dib_size = u32::from_le_bytes([sample[14], sample[15], sample[16], sample[17]]);
        let comp = u32::from_le_bytes([sample[30], sample[31], sample[32], sample[33]]);
        let bpp = u16::from_le_bytes([sample[28], sample[29]]);
        if dib_size >= 40 && comp == 0 && matches!(bpp, 8 | 24 | 32) {
            return true;
        }
    }
    false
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

/// 快速檢查樣本是否為規則欄位數的 CSV / TSV。
pub fn looks_like_csv(path: &Path, sample: &[u8]) -> bool {
    let ext_hint = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| matches!(s.to_ascii_lowercase().as_str(), "csv" | "tsv"))
        .unwrap_or(false);

    let text = match std::str::from_utf8(sample) {
        Ok(s) => s,
        Err(e) => match std::str::from_utf8(&sample[..e.valid_up_to()]) {
            Ok(s) => s,
            Err(_) => return false,
        },
    };

    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).take(16).collect();
    if lines.len() < 4 {
        return false;
    }

    // 偵測較穩定的分隔符號（逗號或 Tab）
    for delim in [b',', b'\t'] {
        let counts: Vec<usize> = lines
            .iter()
            .map(|l| l.bytes().filter(|&b| b == delim).count())
            .collect();
        let target = counts[0];
        if target < 1 {
            continue;
        }
        let matching = counts.iter().filter(|&&c| c == target).count();
        if matching * 4 >= counts.len() * 3 && (ext_hint || target >= 2) {
            return true;
        }
    }
    false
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
            | "png" | "webp" | "avif" | "heic" | "jxl"
    )
}

/// 判斷樣本前綴是否包含可能的 zlib / gzip 串流簽章（給智慧分派決定是否值得嘗試 precomp）。
pub fn has_zlib_or_gzip_signature(sample: &[u8]) -> bool {
    let mut i = 0usize;
    while i + 3 < sample.len() {
        let b0 = sample[i];
        let b1 = sample[i + 1];
        if b0 == 0x78
            && matches!(b1, 0x01 | 0x5E | 0x9C | 0xDA)
            && ((u16::from(b0) * 256 + u16::from(b1)) % 31) == 0
        {
            return true;
        }
        if b0 == 0x1F && b1 == 0x8B && sample[i + 2] == 0x08 {
            return true;
        }
        i += 1;
    }
    false
}

/// 依樣本內容與副檔名綜合精準判斷檔案類別（供智慧精準分派與 Solid 分群排序）。
pub fn classify_file(path: &Path, sample: &[u8]) -> FileClass {
    // 優先辨識 JPEG（即使其熵值極高，Lepton 仍可無損再省 ~20%）
    if looks_like_jpeg(sample) {
        return FileClass::Jpeg;
    }

    if looks_like_raw_bmp_or_wav(sample) {
        return FileClass::RawMediaBmpWav;
    }

    if sample.len() >= 512 {
        let ent = shannon_entropy(sample);
        if ent >= HIGH_ENTROPY_THRESHOLD {
            return FileClass::HighEntropy;
        }
        if is_known_compressed_ext(path) && ent >= 7.50 {
            return FileClass::HighEntropy;
        }
    }

    if looks_like_jsonl(sample) {
        return FileClass::StructuredJsonl;
    }

    if looks_like_csv(path, sample) {
        return FileClass::Csv;
    }

    if crate::codec_bcj::looks_like_x86_binary(path, sample) {
        return FileClass::X86Binary;
    }

    FileClass::General
}
