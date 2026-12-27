use anyhow::{Context, Result};
use clap::ValueEnum;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Mode {
    /// 極速高壓縮比（Zstd level 3），適合傳檔總耗時最短。
    Fast,
    /// 平衡模式（Zstd level 9），壓縮率與速度兼顧。
    Balanced,
    /// 極限封存（Zstd level 19），追求更小體積但壓縮耗時顯著增加。
    Extreme,
    /// 真・極限（並行競速：LZMA2-9e / Zstd-22 LDM / BCJ / BCJ2 / Precomp / JSONL）。
    Ultra,
    /// 終極破紀錄（並行全引擎 + 純 Rust Context Mixing 算術編碼，最慢但記憶體安全受限）。
    Max,
}

impl Mode {
    pub fn zstd_level(self) -> i32 {
        match self {
            Mode::Fast => 3,
            Mode::Balanced => 9,
            Mode::Extreme => 19,
            Mode::Ultra | Mode::Max => 22,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Mode::Fast => "zstd-3",
            Mode::Balanced => "zstd-9",
            Mode::Extreme => "zstd-19",
            Mode::Ultra => "ultra",
            Mode::Max => "max-cm",
        }
    }
}

/// 依可用執行緒數決定 Zstd 多執行緒參數。
pub fn default_threads() -> u32 {
    std::thread::available_parallelism()
        .map(|n| (n.get() as u32).min(16))
        .unwrap_or(4)
}

/// 依指定的網路頻寬（MB/s）自動挑選較有機會讓總耗時最短的檔位。
pub fn auto_mode_for_bandwidth(bw_mbs: f64) -> Mode {
    if bw_mbs >= 3.0 {
        Mode::Fast
    } else if bw_mbs >= 0.4 {
        Mode::Balanced
    } else {
        Mode::Extreme
    }
}

pub fn compress(data: &[u8], level: i32, threads: u32) -> Result<Vec<u8>> {
    let mut c = zstd::bulk::Compressor::new(level).context("建立 Zstd 壓縮器失敗")?;
    if threads > 1 {
        let _ = c.set_parameter(zstd::zstd_safe::CParameter::NbWorkers(threads));
    }
    c.compress(data).context("Zstd 壓縮失敗")
}

/// Zstd-22 搭配 128 MiB 長距離比對視窗（LDM），供 Ultra 模式競速使用。
pub fn compress_ultra_ldm(data: &[u8], threads: u32) -> Result<Vec<u8>> {
    let mut c = zstd::bulk::Compressor::new(22).context("建立 Zstd-22 壓縮器失敗")?;
    let _ = c.set_parameter(zstd::zstd_safe::CParameter::EnableLongDistanceMatching(true));
    let _ = c.set_parameter(zstd::zstd_safe::CParameter::WindowLog(27));
    if threads > 1 {
        let _ = c.set_parameter(zstd::zstd_safe::CParameter::NbWorkers(threads));
    }
    c.compress(data).context("Zstd-22 LDM 壓縮失敗")
}

pub fn decompress(data: &[u8], expected_len: usize) -> Result<Vec<u8>> {
    let mut d = zstd::bulk::Decompressor::new().context("建立 Zstd 解壓器失敗")?;
    let out = d
        .decompress(data, expected_len)
        .context("Zstd 解壓失敗")?;
    if out.len() != expected_len {
        anyhow::bail!(
            "Zstd 解壓長度不符（預期 {expected_len}，實際 {}）",
            out.len()
        );
    }
    Ok(out)
}
