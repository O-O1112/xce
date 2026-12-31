use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;
use std::time::Instant;

use anyhow::{bail, Context, Result};
use flate2::read::GzDecoder;
use sevenz_rust2::Password;

use crate::crypto::ERR_PASSWORD_REQUIRED;
use crate::format::safe_join;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForeignFormat {
    Zip,
    SevenZ,
    Tar,
    TarGz,
    TarZst,
    TarXz,
    Rar,
}

impl ForeignFormat {
    pub fn label(self) -> &'static str {
        match self {
            ForeignFormat::Zip => "zip",
            ForeignFormat::SevenZ => "7z",
            ForeignFormat::Tar => "tar",
            ForeignFormat::TarGz => "tar.gz",
            ForeignFormat::TarZst => "tar.zst",
            ForeignFormat::TarXz => "tar.xz",
            ForeignFormat::Rar => "rar",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ForeignEntry {
    pub rel_path: String,
    pub orig_size: u64,
    pub comp_size: u64,
    pub encrypted: bool,
}

pub fn detect_foreign_format(path: &Path) -> Option<ForeignFormat> {
    let lower = path
        .file_name()
        .map(|s| s.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") {
        return Some(ForeignFormat::TarGz);
    }
    if lower.ends_with(".tar.zst") || lower.ends_with(".tzst") {
        return Some(ForeignFormat::TarZst);
    }
    if lower.ends_with(".tar.xz") || lower.ends_with(".txz") {
        return Some(ForeignFormat::TarXz);
    }
    if lower.ends_with(".tar") {
        return Some(ForeignFormat::Tar);
    }
    if lower.ends_with(".zip") {
        return Some(ForeignFormat::Zip);
    }
    if lower.ends_with(".7z") {
        return Some(ForeignFormat::SevenZ);
    }
    if lower.ends_with(".rar") {
        return Some(ForeignFormat::Rar);
    }
    None
}

pub fn list_foreign(path: &Path, password: Option<&str>) -> Result<(ForeignFormat, Vec<ForeignEntry>)> {
    let fmt = detect_foreign_format(path)
        .with_context(|| format!("不支援的外部封存格式：{}", path.display()))?;
    let entries = match fmt {
        ForeignFormat::Zip => list_zip(path)?,
        ForeignFormat::SevenZ => list_7z(path, password)?,
        ForeignFormat::Tar
        | ForeignFormat::TarGz
        | ForeignFormat::TarZst
        | ForeignFormat::TarXz => list_tar(path, fmt)?,
        ForeignFormat::Rar => list_rar(path, password)?,
    };
    Ok((fmt, entries))
}

pub fn extract_foreign(
    path: &Path,
    out_dir: &Path,
    password: Option<&str>,
) -> Result<(ForeignFormat, usize, u64, f64)> {
    let fmt = detect_foreign_format(path)
        .with_context(|| format!("不支援的外部封存格式：{}", path.display()))?;
    fs::create_dir_all(out_dir)?;
    let t0 = Instant::now();
    let (files, bytes) = match fmt {
        ForeignFormat::Zip => extract_zip(path, out_dir, password)?,
        ForeignFormat::SevenZ => extract_7z(path, out_dir, password)?,
        ForeignFormat::Tar
        | ForeignFormat::TarGz
        | ForeignFormat::TarZst
        | ForeignFormat::TarXz => extract_tar(path, fmt, out_dir)?,
        ForeignFormat::Rar => extract_rar(path, out_dir, password)?,
    };
    Ok((fmt, files, bytes, t0.elapsed().as_secs_f64()))
}

fn open_tar_reader(path: &Path, fmt: ForeignFormat) -> Result<Box<dyn Read>> {
    let f = File::open(path)?;
    Ok(match fmt {
        ForeignFormat::Tar => Box::new(f),
        ForeignFormat::TarGz => Box::new(GzDecoder::new(f)),
        ForeignFormat::TarZst => Box::new(zstd::stream::read::Decoder::new(f)?),
        ForeignFormat::TarXz => Box::new(lzma_rust2::XzReader::new(f, true)),
        _ => unreachable!(),
    })
}

fn list_tar(path: &Path, fmt: ForeignFormat) -> Result<Vec<ForeignEntry>> {
    let reader = open_tar_reader(path, fmt)?;
    let mut ar = tar::Archive::new(reader);
    let mut out = Vec::new();
    for entry in ar.entries()? {
        let entry = entry?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let p = entry.path()?.to_string_lossy().replace('\\', "/");
        let size = entry.header().size()?;
        out.push(ForeignEntry {
            rel_path: p,
            orig_size: size,
            comp_size: size,
            encrypted: false,
        });
    }
    Ok(out)
}

fn extract_tar(path: &Path, fmt: ForeignFormat, out_dir: &Path) -> Result<(usize, u64)> {
    let reader = open_tar_reader(path, fmt)?;
    let mut ar = tar::Archive::new(reader);
    let mut files = 0usize;
    let mut total_bytes = 0u64;
    for entry in ar.entries()? {
        let mut entry = entry?;
        let et = entry.header().entry_type();
        let rel = entry.path()?.to_string_lossy().replace('\\', "/");
        let dst = safe_join(out_dir, &rel)?;
        if et.is_dir() {
            fs::create_dir_all(&dst)?;
            continue;
        }
        if !et.is_file() {
            continue;
        }
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out = File::create(&dst)?;
        let n = io::copy(&mut entry, &mut out)?;
        files += 1;
        total_bytes += n;
    }
    Ok((files, total_bytes))
}

fn list_zip(path: &Path) -> Result<Vec<ForeignEntry>> {
    let f = File::open(path)?;
    let mut ar = zip::ZipArchive::new(f).context("無法讀取 ZIP 封存檔")?;
    let mut out = Vec::new();
    for i in 0..ar.len() {
        let entry = ar.by_index_raw(i)?;
        if entry.is_dir() {
            continue;
        }
        out.push(ForeignEntry {
            rel_path: entry.name()?.replace('\\', "/"),
            orig_size: entry.size(),
            comp_size: entry.compressed_size(),
            encrypted: entry.encrypted(),
        });
    }
    Ok(out)
}

fn extract_zip(path: &Path, out_dir: &Path, password: Option<&str>) -> Result<(usize, u64)> {
    let f = File::open(path)?;
    let mut ar = zip::ZipArchive::new(f).context("無法讀取 ZIP 封存檔")?;
    let mut files = 0usize;
    let mut total_bytes = 0u64;
    for i in 0..ar.len() {
        let mut entry = if let Some(pw) = password {
            match ar.by_index_decrypt(i, pw.as_bytes()) {
                Ok(e) => e,
                Err(zip::result::ZipError::InvalidPassword) => bail!("ZIP 密碼錯誤"),
                Err(e) => return Err(e.into()),
            }
        } else {
            match ar.by_index(i) {
                Ok(e) => e,
                Err(zip::result::ZipError::UnsupportedArchive(msg)) if msg.contains("Password") => {
                    bail!("{ERR_PASSWORD_REQUIRED}");
                }
                Err(e) => return Err(e.into()),
            }
        };
        let rel = entry.name()?.replace('\\', "/");
        let dst = safe_join(out_dir, &rel)?;
        if entry.is_dir() {
            fs::create_dir_all(&dst)?;
            continue;
        }
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out = File::create(&dst)?;
        let n = io::copy(&mut entry, &mut out)?;
        files += 1;
        total_bytes += n;
    }
    Ok((files, total_bytes))
}

fn list_7z(path: &Path, password: Option<&str>) -> Result<Vec<ForeignEntry>> {
    let pw = password.map(Password::from).unwrap_or_else(Password::empty);
    let reader = sevenz_rust2::ArchiveReader::open(path, pw).map_err(|e| {
        let msg = e.to_string();
        if msg.to_ascii_lowercase().contains("password") {
            anyhow::anyhow!("{ERR_PASSWORD_REQUIRED}")
        } else {
            anyhow::anyhow!("無法開啟 .7z 封存檔：{msg}")
        }
    })?;
    let mut out = Vec::new();
    for entry in &reader.archive().files {
        if entry.is_directory() {
            continue;
        }
        out.push(ForeignEntry {
            rel_path: entry.name().replace('\\', "/"),
            orig_size: entry.size(),
            comp_size: entry.compressed_size,
            encrypted: false,
        });
    }
    Ok(out)
}

fn extract_7z(path: &Path, out_dir: &Path, password: Option<&str>) -> Result<(usize, u64)> {
    let pw = password.map(Password::from).unwrap_or_else(Password::empty);
    let mut reader = sevenz_rust2::ArchiveReader::open(path, pw).map_err(|e| {
        let msg = e.to_string();
        if msg.to_ascii_lowercase().contains("password") {
            anyhow::anyhow!("{ERR_PASSWORD_REQUIRED}")
        } else {
            anyhow::anyhow!("無法開啟 .7z 封存檔：{msg}")
        }
    })?;
    let mut files = 0usize;
    let mut total_bytes = 0u64;
    reader.for_each_entries(|entry, r| {
        let rel = entry.name().replace('\\', "/");
        let dst = safe_join(out_dir, &rel)
            .map_err(|e| sevenz_rust2::Error::Other(e.to_string().into()))?;
        if entry.is_directory() {
            fs::create_dir_all(&dst)?;
            return Ok(true);
        }
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out = File::create(&dst)?;
        let n = io::copy(r, &mut out)?;
        files += 1;
        total_bytes += n;
        Ok(true)
    })?;
    Ok((files, total_bytes))
}

#[cfg(feature = "rar")]
fn list_rar(path: &Path, _password: Option<&str>) -> Result<Vec<ForeignEntry>> {
    let reader = unrar_rs::Archive::open(path)
        .map_err(|e| anyhow::anyhow!("無法開啟 .rar 封存檔：{e:?}"))?;
    let mut out = Vec::new();
    for entry in reader.entries() {
        let rel = entry.name.replace('\\', "/");
        out.push(ForeignEntry {
            rel_path: rel,
            orig_size: entry.unpacked_size,
            comp_size: entry.packed_size,
            encrypted: entry.encrypted,
        });
    }
    Ok(out)
}

#[cfg(feature = "rar")]
fn extract_rar(path: &Path, out_dir: &Path, _password: Option<&str>) -> Result<(usize, u64)> {
    let mut reader = unrar_rs::Archive::open(path)
        .map_err(|e| anyhow::anyhow!("無法開啟 .rar 封存檔：{e:?}"))?;
    let mut files = 0usize;
    let mut total_bytes = 0u64;
    let names: Vec<String> = reader.entries().iter().map(|e| e.name.clone()).collect();
    for name in names {
        let rel = name.replace('\\', "/");
        let dst = safe_join(out_dir, &rel)?;
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)?;
        }
        let data = reader
            .extract_file(&name)
            .map_err(|e| anyhow::anyhow!("解壓 .rar 檔案失敗：{e:?}"))?;
        fs::write(&dst, &data)?;
        files += 1;
        total_bytes += data.len() as u64;
    }
    Ok((files, total_bytes))
}

#[cfg(not(feature = "rar"))]
fn list_rar(_path: &Path, _password: Option<&str>) -> Result<Vec<ForeignEntry>> {
    bail!("此版本未啟用 .rar 支援（因套件授權考量預設關閉，請以 `cargo build --release --features rar` 重新編譯）")
}

#[cfg(not(feature = "rar"))]
fn extract_rar(_path: &Path, _out_dir: &Path, _password: Option<&str>) -> Result<(usize, u64)> {
    bail!("此版本未啟用 .rar 支援（因套件授權考量預設關閉，請以 `cargo build --release --features rar` 重新編譯）")
}
