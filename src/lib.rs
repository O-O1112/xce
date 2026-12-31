pub mod app_freezer;
pub mod assoc;
pub mod classifier;
pub mod codec_bcj;
pub mod codec_bcj2;
pub mod codec_cm;
pub mod codec_csv;
pub mod codec_delta;
pub mod codec_jpeg;
pub mod codec_jsonl;
pub mod codec_lzma;
pub mod codec_ppmd;
pub mod codec_precomp;
pub mod codec_rawmedia;
pub mod codec_wrt;
pub mod codec_zstd;
pub mod constants;
pub mod crypto;
pub mod dedup;
pub mod foreign;
pub mod format;
pub mod i18n;
pub mod recovery;

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use indicatif::{ProgressBar, ProgressStyle};
use walkdir::WalkDir;

use crate::classifier::{classify_file, has_zlib_or_gzip_signature, FileClass};
use crate::codec_zstd::Mode;
use crate::constants::{
    CHUNK_SIZE, FLAG_ENCRYPTED, FLAG_RECOVERY, FLAG_SOLID, FLAG_STREAM, PROBE_SIZE,
    STREAM_FRAME_CHUNK, STREAM_FRAME_EOF, STREAM_FRAME_FILE_END, STREAM_FRAME_FILE_START,
    ULTRA_CHUNK_SIZE,
};
use crate::crypto::{CryptoContext, CryptoHeader, CRYPTO_HEADER_LEN};
use crate::format::{
    read_chunk_enc, read_header, read_index_with_password, safe_join, write_chunk_enc,
    write_header_with_flags, write_index_and_footer_enc, write_stream_chunk, write_stream_eof,
    write_stream_file_end, write_stream_file_start, AppMeta, ArchiveIndex, ChunkRef, CodecId,
    FileEntry,
};
use crate::recovery::append_recovery_section;

pub struct PackStats {
    pub files: usize,
    pub raw_bytes: u64,
    pub comp_bytes: u64,
    pub archive_bytes: u64,
    pub dedup_saved_bytes: u64,
    pub dedup_chunks: usize,
    pub solid_blocks: usize,
    pub solid_files: usize,
    pub recovery_percent: u8,
    pub elapsed_secs: f64,
    pub codec_counts: Vec<(String, usize)>,
}

/// 將輸入路徑展開為 `(磁碟實際路徑, 封存檔內相對路徑)` 清單。
fn collect_inputs(inputs: &[PathBuf]) -> Result<Vec<(PathBuf, String)>> {
    let mut out = Vec::new();
    for input in inputs {
        if !input.exists() {
            bail!("找不到輸入路徑: {}", input.display());
        }
        if input.is_file() {
            let name = input
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .context("無法取得檔名")?;
            out.push((input.clone(), name));
        } else {
            let root_name = input
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "archive".to_string());
            for entry in WalkDir::new(input).follow_links(false) {
                let entry = entry?;
                if entry.file_type().is_file() {
                    let rel = entry
                        .path()
                        .strip_prefix(input)
                        .context("計算相對路徑失敗")?;
                    let norm = format!(
                        "{}/{}",
                        root_name,
                        rel.to_string_lossy().replace('\\', "/")
                    );
                    out.push((entry.path().to_path_buf(), norm));
                }
            }
        }
    }
    Ok(out)
}

fn guard_smaller<'a>(
    raw: &'a [u8],
    codec: CodecId,
    candidate: Vec<u8>,
) -> (CodecId, Cow<'a, [u8]>) {
    if candidate.len() < raw.len() {
        (codec, Cow::Owned(candidate))
    } else {
        (CodecId::Store, Cow::Borrowed(raw))
    }
}

/// 智慧精準分派（Smart Routing）：直接依 FileClass 與 Mode 送入最適合管線，
/// 徹底告別浪費 CPU 與電量的全體陪跑競速，同時保證零負壓縮與 100% 位元無損。
const MAX_RECURSIVE_DEPTH: usize = 4;

fn wrap_recursive(
    inner_codec: CodecId,
    inner_raw_len: usize,
    inner_comp_len: usize,
    outer_codec: CodecId,
    outer_payload: &[u8],
) -> Vec<u8> {
    let mut out = Vec::with_capacity(1 + 8 + 8 + 1 + outer_payload.len());
    out.push(inner_codec as u8);
    out.extend_from_slice(&(inner_raw_len as u64).to_le_bytes());
    out.extend_from_slice(&(inner_comp_len as u64).to_le_bytes());
    out.push(outer_codec as u8);
    out.extend_from_slice(outer_payload);
    out
}

fn decode_recursive(encoded: &[u8], expected_raw_len: usize, depth: usize) -> Result<Vec<u8>> {
    if depth > MAX_RECURSIVE_DEPTH {
        bail!("RecursiveChain 遞迴深度超過安全上限 ({MAX_RECURSIVE_DEPTH})");
    }
    if encoded.len() < 18 {
        bail!("RecursiveChain 區塊長度不足");
    }
    let inner_codec = CodecId::from_u8(encoded[0])?;
    let inner_raw_len = u64::from_le_bytes(encoded[1..9].try_into()?) as usize;
    let inner_comp_len = u64::from_le_bytes(encoded[9..17].try_into()?) as usize;
    let outer_codec = CodecId::from_u8(encoded[17])?;
    if inner_raw_len != expected_raw_len {
        bail!(
            "RecursiveChain 原始長度不符（預期 {expected_raw_len}，實際 {inner_raw_len}）"
        );
    }
    let inner_payload = decode_chunk_bytes_inner(outer_codec, &encoded[18..], inner_comp_len, depth + 1)?;
    decode_chunk_bytes_inner(inner_codec, &inner_payload, inner_raw_len, depth + 1)
}

fn has_time_left(deadline: Option<Instant>) -> bool {
    deadline.map(|d| Instant::now() < d).unwrap_or(true)
}

/// `Max` 迭代極限壓榨：多輪套用異質引擎與二次壓縮（RecursiveChain），
/// 直到「無實質進步（< 64B 且 < 0.01%）」或達時間預算自動停止！
fn encode_max_iterative<'a>(
    data: &'a [u8],
    class: FileClass,
    threads: u32,
    deadline: Option<Instant>,
    pb: Option<&ProgressBar>,
    base_label: &str,
) -> Result<(CodecId, Cow<'a, [u8]>)> {
    // Pass 1：先拿智慧精準分派 Ultra 的最強基準作為起跑線
    let (mut best_codec, mut best_cow) =
        encode_chunk(data, class, Mode::Ultra, threads, pb, base_label)?;

    if data.is_empty() || !has_time_left(deadline) {
        return Ok((best_codec, best_cow));
    }

    // Pass 2：異質極限挑戰（針對不同類別補上 CM / BCJ3 / Zstd-22 LDM）
    let mut best_len = best_cow.len();
    if class != FileClass::HighEntropy && has_time_left(deadline) {
        if let Some(bar) = pb {
            bar.set_message(format!("{base_label} [max pass 1: hetero]"));
        }
        let hetero = match class {
            FileClass::X86Binary => codec_bcj2::encode_max_hybrid(data).map(|v| (CodecId::MaxBcj2, v)),
            _ => codec_cm::compress(data).map(|v| (CodecId::Cm, v)),
        };
        if let Ok((hc, hpayload)) = hetero {
            if hpayload.len() < best_len {
                best_codec = hc;
                best_len = hpayload.len();
                best_cow = Cow::Owned(hpayload);
            }
        }
    }

    // Pass 3+：迭代遞迴二次壓榨（最多 MAX_RECURSIVE_DEPTH 層，達極限點立刻自動停止）
    for pass in 1..=MAX_RECURSIVE_DEPTH {
        if !has_time_left(deadline) || best_codec == CodecId::Store || best_len < 128 {
            break;
        }
        if let Some(bar) = pb {
            bar.set_message(format!(
                "{base_label} [max iter {pass}/{MAX_RECURSIVE_DEPTH} | {} B]",
                best_len
            ));
        }

        let inner_bytes = best_cow.as_ref();
        let inner_codec = best_codec;
        let inner_raw_len = data.len();
        let inner_comp_len = inner_bytes.len();

        // 測試兩種異質外層：Zstd-22 LDM 與 LZMA2-9e（避免只重跑同一個引擎做白工）
        let mut best_wrapped: Option<Vec<u8>> = None;
        let mut best_wrapped_len = best_len;

        if has_time_left(deadline) {
            if let Ok(z22) = codec_zstd::compress_ultra_ldm(inner_bytes, (threads / 2).clamp(1, 4)) {
                let w = wrap_recursive(inner_codec, inner_raw_len, inner_comp_len, CodecId::Zstd, &z22);
                if w.len() < best_wrapped_len {
                    best_wrapped_len = w.len();
                    best_wrapped = Some(w);
                }
            }
        }
        if has_time_left(deadline) && inner_codec != CodecId::Lzma2 {
            if let Ok(lz) = codec_lzma::compress_ultra(inner_bytes) {
                let w = wrap_recursive(inner_codec, inner_raw_len, inner_comp_len, CodecId::Lzma2, &lz);
                if w.len() < best_wrapped_len {
                    best_wrapped = Some(w);
                }
            }
        }

        let Some(winner) = best_wrapped else {
            // 已達極限點，再包也不會更小，立刻停止！
            break;
        };
        let saved = best_len.saturating_sub(winner.len());
        let rel_tiny = (saved as u128) * 10_000 < (best_len as u128); // < 0.01%
        best_codec = CodecId::RecursiveChain;
        best_len = winner.len();
        best_cow = Cow::Owned(winner);

        if saved < 64 && rel_tiny {
            // 收益收斂，到達實用極限點自動停止
            break;
        }
    }

    Ok((best_codec, best_cow))
}

fn encode_chunk<'a>(
    data: &'a [u8],
    class: FileClass,
    mode: Mode,
    threads: u32,
    pb: Option<&ProgressBar>,
    base_label: &str,
) -> Result<(CodecId, Cow<'a, [u8]>)> {
    let zlevel = mode.zstd_level();
    let is_ultra = mode == Mode::Ultra;
    let is_max = mode == Mode::Max;
    let use_lzma2 = is_ultra || is_max;

    if is_max {
        return encode_max_iterative(data, class, threads, None, pb, base_label);
    }

    if let Some(bar) = pb {
        bar.set_message(format!("{base_label} [{}]", mode.label()));
    }

    match class {
        FileClass::Jpeg => {
            if let Some(lepton) = codec_jpeg::try_encode(data) {
                return Ok((CodecId::LeptonJpeg, Cow::Owned(lepton)));
            }
            Ok((CodecId::Store, Cow::Borrowed(data)))
        }

        FileClass::StructuredJsonl => {
            if let Some(col) = codec_jsonl::try_encode(data, zlevel, threads)? {
                if col.len() < data.len() {
                    if use_lzma2 {
                        let lz = codec_lzma::compress_ultra(data)?;
                        if lz.len() < col.len() {
                            return Ok(guard_smaller(data, CodecId::Lzma2, lz));
                        }
                    }
                    return Ok((CodecId::ColumnarJsonl, Cow::Owned(col)));
                }
            }
            if use_lzma2 {
                Ok(guard_smaller(data, CodecId::Lzma2, codec_lzma::compress_ultra(data)?))
            } else {
                Ok(guard_smaller(
                    data,
                    CodecId::Zstd,
                    codec_zstd::compress(data, zlevel, threads)?,
                ))
            }
        }

        FileClass::Csv => {
            if let Some(col) = codec_csv::try_encode(data, use_lzma2, zlevel, threads)? {
                if col.len() < data.len() {
                    return Ok((CodecId::ColumnarCsv, Cow::Owned(col)));
                }
            }
            if use_lzma2 {
                Ok(guard_smaller(data, CodecId::Lzma2, codec_lzma::compress_ultra(data)?))
            } else {
                Ok(guard_smaller(
                    data,
                    CodecId::Zstd,
                    codec_zstd::compress(data, zlevel, threads)?,
                ))
            }
        }

        FileClass::RawMediaBmpWav => {
            if let Some(rm) = codec_rawmedia::try_encode(data, use_lzma2, zlevel, threads)? {
                if rm.len() < data.len() {
                    return Ok((CodecId::RawMediaDelta, Cow::Owned(rm)));
                }
            }
            if use_lzma2 {
                Ok(guard_smaller(data, CodecId::Lzma2, codec_lzma::compress_ultra(data)?))
            } else {
                Ok(guard_smaller(
                    data,
                    CodecId::Zstd,
                    codec_zstd::compress(data, zlevel, threads)?,
                ))
            }
        }

        FileClass::X86Binary => {
            if is_max {
                if let Some(bar) = pb {
                    bar.set_message(format!("{base_label} [max: bcj2 vs bcj3]"));
                }
                let (r_bcj2, r_bcj3) = std::thread::scope(|s| {
                    let h1 = s.spawn(|| codec_bcj2::encode_ultra(data));
                    let h2 = s.spawn(|| codec_bcj2::encode_max_hybrid(data));
                    (h1.join().unwrap(), h2.join().unwrap())
                });
                let c2 = r_bcj2?;
                let c3 = r_bcj3?;
                if c3.len() < c2.len() {
                    Ok(guard_smaller(data, CodecId::MaxBcj2, c3))
                } else {
                    Ok(guard_smaller(data, CodecId::Lzma2Bcj2, c2))
                }
            } else if is_ultra {
                if let Some(bar) = pb {
                    bar.set_message(format!("{base_label} [ultra: lzma2+bcj2]"));
                }
                Ok(guard_smaller(
                    data,
                    CodecId::Lzma2Bcj2,
                    codec_bcj2::encode_ultra(data)?,
                ))
            } else {
                let filtered = codec_bcj::encode_x86(data);
                let bcj_z = codec_zstd::compress(&filtered, zlevel, threads)?;
                let raw_z = codec_zstd::compress(data, zlevel, threads)?;
                if bcj_z.len() < raw_z.len() {
                    Ok(guard_smaller(data, CodecId::ZstdBcj, bcj_z))
                } else {
                    Ok(guard_smaller(data, CodecId::Zstd, raw_z))
                }
            }
        }

        FileClass::HighEntropy => {
            if use_lzma2 && has_zlib_or_gzip_signature(&data[..data.len().min(PROBE_SIZE)]) {
                if let Some((precomp, _cnt)) = codec_precomp::try_encode_ultra(data)? {
                    return Ok(guard_smaller(data, CodecId::PrecompLzma2, precomp));
                }
            }
            Ok((CodecId::Store, Cow::Borrowed(data)))
        }

        FileClass::General => {
            if is_ultra || is_max {
                if let Some(bar) = pb {
                    bar.set_message(format!(
                        "{base_label} [{}: multi-axis]",
                        if is_max { "max" } else { "ultra" }
                    ));
                }
                let dict_cap = if data.len() >= 64 * 1024 * 1024 {
                    256 * 1024 * 1024
                } else {
                    64 * 1024 * 1024
                };
                let ppmd_order = if is_max { 12 } else { 8 };
                let is_text = codec_wrt::looks_like_text(data);
                let wrt_opt = if is_text {
                    codec_wrt::try_encode(data)
                } else {
                    None
                };

                let (r_lz, r_ppmd, r_wrt_lz, r_wrt_ppmd, r_cm) = std::thread::scope(|s| {
                    let h_lz = s.spawn(|| codec_lzma::compress_with_dict(data, dict_cap));
                    let h_ppmd = is_text.then(|| {
                        s.spawn(|| codec_ppmd::compress(data, ppmd_order, 128))
                    });
                    let wrt_ref = wrt_opt.as_deref();
                    let h_wlz = wrt_ref.map(|w| {
                        s.spawn(move || {
                            let comp = codec_lzma::compress_with_dict(w, dict_cap)?;
                            let mut packed = Vec::with_capacity(8 + comp.len());
                            packed.extend_from_slice(&(w.len() as u64).to_le_bytes());
                            packed.extend_from_slice(&comp);
                            Ok::<Vec<u8>, anyhow::Error>(packed)
                        })
                    });
                    let h_wppmd = wrt_ref.map(|w| {
                        s.spawn(move || {
                            let comp = codec_ppmd::compress(w, ppmd_order, 128)?;
                            let mut packed = Vec::with_capacity(8 + comp.len());
                            packed.extend_from_slice(&(w.len() as u64).to_le_bytes());
                            packed.extend_from_slice(&comp);
                            Ok::<Vec<u8>, anyhow::Error>(packed)
                        })
                    });
                    let h_cm = is_max.then(|| s.spawn(|| codec_cm::compress(data)));
                    (
                        h_lz.join().unwrap(),
                        h_ppmd.map(|h| h.join().unwrap()),
                        h_wlz.map(|h| h.join().unwrap()),
                        h_wppmd.map(|h| h.join().unwrap()),
                        h_cm.map(|h| h.join().unwrap()),
                    )
                });

                let mut best_codec = CodecId::Lzma2;
                let mut best_buf = r_lz?;
                for (cid, res) in [
                    (CodecId::Ppmd, r_ppmd),
                    (CodecId::WrtLzma2, r_wrt_lz),
                    (CodecId::WrtPpmd, r_wrt_ppmd),
                    (CodecId::Cm, r_cm),
                ] {
                    if let Some(Ok(buf)) = res {
                        if buf.len() < best_buf.len() {
                            best_codec = cid;
                            best_buf = buf;
                        }
                    }
                }
                Ok(guard_smaller(data, best_codec, best_buf))
            } else {
                Ok(guard_smaller(
                    data,
                    CodecId::Zstd,
                    codec_zstd::compress(data, zlevel, threads)?,
                ))
            }
        }
    }
}

/// 快速檢查檔案檔頭是否帶有 `FLAG_STREAM` 標記，供 `unpack` 自動識別串流檔。
pub fn is_stream_archive(path: &Path) -> Result<bool> {
    let f = File::open(path)?;
    let mut r = BufReader::new(f);
    let (_ver, flags) = read_header(&mut r)?;
    Ok((flags & FLAG_STREAM) != 0)
}

pub fn decode_chunk_bytes(codec: CodecId, payload: &[u8], raw_len: usize) -> Result<Vec<u8>> {
    decode_chunk_bytes_inner(codec, payload, raw_len, 0)
}

fn decode_chunk_bytes_inner(
    codec: CodecId,
    payload: &[u8],
    raw_len: usize,
    depth: usize,
) -> Result<Vec<u8>> {
    match codec {
        CodecId::Store => {
            if payload.len() != raw_len {
                bail!("Store 區塊長度不符");
            }
            Ok(payload.to_vec())
        }
        CodecId::Zstd => codec_zstd::decompress(payload, raw_len),
        CodecId::ColumnarJsonl => codec_jsonl::decode(payload, raw_len),
        CodecId::ZstdBcj => {
            let filtered = codec_zstd::decompress(payload, raw_len)?;
            Ok(codec_bcj::decode_x86(&filtered))
        }
        CodecId::Lzma2 => codec_lzma::decompress(payload, raw_len),
        CodecId::Lzma2Bcj => {
            let filtered = codec_lzma::decompress(payload, raw_len)?;
            Ok(codec_bcj::decode_x86(&filtered))
        }
        CodecId::Lzma2Bcj2 => codec_bcj2::decode(payload, raw_len),
        CodecId::PrecompLzma2 => codec_precomp::decode(payload, raw_len),
        CodecId::Cm => codec_cm::decompress(payload, raw_len),
        CodecId::CmBcj => {
            let filtered = codec_cm::decompress(payload, raw_len)?;
            Ok(codec_bcj::decode_x86(&filtered))
        }
        CodecId::MaxBcj2 => codec_bcj2::decode_hybrid(payload, raw_len),
        CodecId::ColumnarCsv => codec_csv::decode(payload, raw_len),
        CodecId::RawMediaDelta => codec_rawmedia::decode(payload, raw_len),
        CodecId::LeptonJpeg => codec_jpeg::decode(payload, raw_len),
        CodecId::RecursiveChain => decode_recursive(payload, raw_len, depth),
        CodecId::Ppmd => codec_ppmd::decompress(payload, raw_len),
        CodecId::WrtLzma2 => {
            if payload.len() < 8 {
                bail!("WRT+LZMA2 標頭不足");
            }
            let wrt_len = u64::from_le_bytes(payload[..8].try_into()?) as usize;
            let wrt = codec_lzma::decompress(&payload[8..], wrt_len)?;
            let out = codec_wrt::decode(&wrt)?;
            if out.len() != raw_len {
                bail!("WRT+LZMA2 還原長度不符（預期 {raw_len}，實際 {}）", out.len());
            }
            Ok(out)
        }
        CodecId::WrtPpmd => {
            if payload.len() < 8 {
                bail!("WRT+PPMd 標頭不足");
            }
            let wrt_len = u64::from_le_bytes(payload[..8].try_into()?) as usize;
            let wrt = codec_ppmd::decompress(&payload[8..], wrt_len)?;
            let out = codec_wrt::decode(&wrt)?;
            if out.len() != raw_len {
                bail!("WRT+PPMd 還原長度不符（預期 {raw_len}，實際 {}）", out.len());
            }
            Ok(out)
        }
        CodecId::Delta => bail!("Delta 區塊需要基準檔案（請使用 unpack_archive / verify_archive）"),
        CodecId::MediaLossy => bail!("目前版本尚未啟用 MediaLossy 解碼"),
    }
}

fn summarize_codecs(used_codecs: &BTreeSet<&'static str>, mode: Mode) -> String {
    match used_codecs.len() {
        0 => "empty".to_string(),
        1 => {
            let only = *used_codecs.iter().next().unwrap();
            if only == "zstd" {
                mode.label().to_string()
            } else {
                only.to_string()
            }
        }
        _ => "mixed".to_string(),
    }
}

struct ProbedFile {
    path: PathBuf,
    rel_path: String,
    ext: String,
    size: u64,
    mtime_secs: Option<i64>,
    class: FileClass,
}

fn probe_file(path: &Path, rel_path: &str) -> Result<ProbedFile> {
    let meta = fs::metadata(path)?;
    let size = meta.len();
    let mtime_secs = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64);
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    let mut sample = vec![0u8; (size as usize).min(PROBE_SIZE)];
    if !sample.is_empty() {
        let mut f = File::open(path).with_context(|| format!("開啟檔案失敗: {}", path.display()))?;
        let mut got = 0usize;
        while got < sample.len() {
            let n = f.read(&mut sample[got..])?;
            if n == 0 {
                break;
            }
            got += n;
        }
        sample.truncate(got);
    }

    let class = classify_file(path, &sample);
    Ok(ProbedFile {
        path: path.to_path_buf(),
        rel_path: rel_path.to_string(),
        ext,
        size,
        mtime_secs,
        class,
    })
}

/// 支援時間預算與多區塊並行壓縮的完整版封存 API。
#[allow(clippy::too_many_arguments)]
pub fn pack_paths_budgeted(
    inputs: &[PathBuf],
    output: &Path,
    mode: Mode,
    threads: u32,
    enable_dedup: bool,
    enable_solid: bool,
    recovery_percent: u8,
    time_budget_secs: u64,
    show_progress: bool,
) -> Result<PackStats> {
    pack_paths_with_meta(
        inputs,
        output,
        mode,
        threads,
        enable_dedup,
        enable_solid,
        recovery_percent,
        time_budget_secs,
        show_progress,
        None,
    )
}

/// 支援嵌入選填 `AppMeta`（App Freezer 冷凍庫）的封存 API。
#[allow(clippy::too_many_arguments)]
pub fn pack_paths_with_meta(
    inputs: &[PathBuf],
    output: &Path,
    mode: Mode,
    threads: u32,
    enable_dedup: bool,
    enable_solid: bool,
    recovery_percent: u8,
    time_budget_secs: u64,
    show_progress: bool,
    app_meta: Option<AppMeta>,
) -> Result<PackStats> {
    pack_paths_full(
        inputs,
        output,
        mode,
        threads,
        enable_dedup,
        enable_solid,
        recovery_percent,
        time_budget_secs,
        show_progress,
        app_meta,
        None,
    )
}

/// 支援密碼保護（`XChaCha20-Poly1305` + `Argon2id`）與 `AppMeta` 的完整封存 API。
#[allow(clippy::too_many_arguments)]
pub fn pack_paths_full(
    inputs: &[PathBuf],
    output: &Path,
    mode: Mode,
    threads: u32,
    enable_dedup: bool,
    enable_solid: bool,
    recovery_percent: u8,
    time_budget_secs: u64,
    show_progress: bool,
    app_meta: Option<AppMeta>,
    password: Option<&str>,
) -> Result<PackStats> {
    let t0 = Instant::now();
    let deadline = if mode == Mode::Max && time_budget_secs > 0 {
        Some(t0 + Duration::from_secs(time_budget_secs))
    } else {
        None
    };
    let raw_files = collect_inputs(inputs)?;
    if raw_files.is_empty() {
        bail!("沒有可封存的檔案");
    }

    if let Some(parent) = output.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }

    let mut probed = Vec::with_capacity(raw_files.len());
    let mut total_raw = 0u64;
    for (p, rel) in &raw_files {
        let pf = probe_file(p, rel)?;
        total_raw += pf.size;
        probed.push(pf);
    }

    let pb = if show_progress {
        let b = ProgressBar::new(total_raw);
        b.set_style(
            ProgressStyle::with_template(
                "[{elapsed_precise}] {spinner:.cyan} {bar:28.cyan/blue} {bytes}/{total_bytes} ({bytes_per_sec}) {msg}",
            )
            .unwrap(),
        );
        b.enable_steady_tick(Duration::from_millis(200));
        b
    } else {
        ProgressBar::hidden()
    };

    let crypto_header = match password {
        Some(pw) if !pw.is_empty() => Some(CryptoHeader::generate_default()?),
        _ => None,
    };
    let crypto_ctx = match (&crypto_header, password) {
        (Some(hdr), Some(pw)) => Some(CryptoContext::derive(pw, hdr)?),
        _ => None,
    };

    let out_file = File::create(output)
        .with_context(|| format!("無法建立輸出檔: {}", output.display()))?;
    let mut writer = BufWriter::new(out_file);
    let mut flags = 0u16;
    if recovery_percent > 0 {
        flags |= FLAG_RECOVERY;
    }
    if enable_solid {
        flags |= FLAG_SOLID;
    }
    if crypto_header.is_some() {
        flags |= FLAG_ENCRYPTED;
    }
    let mut offset = write_header_with_flags(&mut writer, flags)?;
    if let Some(hdr) = &crypto_header {
        hdr.write_to(&mut writer)?;
        offset += CRYPTO_HEADER_LEN as u64;
    }

    let chunk_cap = match mode {
        Mode::Ultra => ULTRA_CHUNK_SIZE,
        Mode::Max => 32 * 1024 * 1024,
        _ => CHUNK_SIZE,
    };

    let mut entries = Vec::with_capacity(probed.len());
    let mut raw_total = 0u64;
    let mut comp_total = 0u64;
    let mut dedup_saved = 0u64;
    let mut dedup_chunks = 0usize;
    let mut solid_blocks = 0usize;
    let mut solid_files = 0usize;
    let mut seen_chunks: HashMap<[u8; 32], ChunkRef> = HashMap::new();
    let mut seen_whole_files: HashMap<String, (Vec<ChunkRef>, u64, u64, Option<String>)> = HashMap::new();
    let mut delta_pool: Vec<(String, PathBuf, u64, u64, Vec<u64>)> = Vec::new();
    let mut codec_tally: BTreeMap<String, usize> = BTreeMap::new();

    // 1. 分流：Solid 可合併小檔 vs 獨立專屬處理檔
    //    在 Ultra/Max 啟用去重時，將 >=64 KiB 檔案留給整檔 BLAKE3 去重與相似檔 Binary Delta
    let mut solid_candidates: Vec<ProbedFile> = Vec::new();
    let mut individual_files: Vec<ProbedFile> = Vec::new();
    let solid_max_file = if enable_dedup && matches!(mode, Mode::Ultra | Mode::Max) {
        (64 * 1024).min(chunk_cap as u64)
    } else {
        chunk_cap as u64
    };

    for pf in probed {
        let eligible_solid = enable_solid
            && pf.size > 0
            && pf.size <= solid_max_file
            && matches!(pf.class, FileClass::General | FileClass::X86Binary);
        if eligible_solid {
            solid_candidates.push(pf);
        } else {
            individual_files.push(pf);
        }
    }

    // 2. 先打包 Solid 群組（依 FileClass -> extension -> size 排序最大化跨檔相似性）
    solid_candidates.sort_by(|a, b| {
        a.class
            .cmp(&b.class)
            .then_with(|| a.ext.cmp(&b.ext))
            .then_with(|| a.size.cmp(&b.size))
            .then_with(|| a.rel_path.cmp(&b.rel_path))
    });

    let mut s_pos = 0usize;
    while s_pos < solid_candidates.len() {
        let group_class = solid_candidates[s_pos].class;
        let mut batch_end = s_pos;
        let mut batch_bytes = 0usize;
        while batch_end < solid_candidates.len() && solid_candidates[batch_end].class == group_class
        {
            let fsz = solid_candidates[batch_end].size as usize;
            if batch_end > s_pos && batch_bytes + fsz > chunk_cap {
                break;
            }
            batch_bytes += fsz;
            batch_end += 1;
        }

        let batch = &solid_candidates[s_pos..batch_end];
        if batch.len() == 1 {
            // 單一孤立檔案直接走一般路徑（無需 solid_offset）
            let pf = &batch[0];
            let data = fs::read(&pf.path)?;
            let file_hash = *blake3::hash(&data).as_bytes();
            let (codec, payload) = encode_chunk(
                &data,
                pf.class,
                mode,
                threads,
                if show_progress { Some(&pb) } else { None },
                &pf.rel_path,
            )?;
            let (cref, next_off) = write_chunk_enc(
                &mut writer,
                offset,
                codec,
                data.len() as u64,
                &file_hash,
                &payload,
                crypto_ctx.as_ref(),
            )?;
            offset = next_off;
            raw_total += data.len() as u64;
            comp_total += cref.comp_len;
            pb.inc(data.len() as u64);

            let label = if codec == CodecId::Zstd {
                mode.label().to_string()
            } else {
                codec.label().to_string()
            };
            *codec_tally.entry(label.clone()).or_insert(0) += 1;
            let f_hex = blake3::Hash::from_bytes(file_hash).to_hex().to_string();
            if enable_dedup {
                seen_whole_files.insert(f_hex.clone(), (vec![cref.clone()], 0, cref.comp_len, None));
            }
            entries.push(FileEntry {
                rel_path: pf.rel_path.clone(),
                orig_size: data.len() as u64,
                full_blake3: f_hex,
                mtime_secs: pf.mtime_secs,
                lossy: false,
                codec_summary: label,
                chunks: vec![cref],
                solid_offset: 0,
                delta_base: None,
            });
        } else {
            // 多檔合併為單一 Solid 區塊（先排除與先前完全相同的整檔副本）
            let mut unique_batch: Vec<&ProbedFile> = Vec::with_capacity(batch.len());
            let mut unique_data: Vec<(Vec<u8>, String)> = Vec::with_capacity(batch.len());
            for pf in batch {
                let data = fs::read(&pf.path)?;
                let hash_hex = blake3::hash(&data).to_hex().to_string();
                if enable_dedup {
                    if let Some((ex_chunks, ex_off, ex_stored, ex_base)) = seen_whole_files.get(&hash_hex) {
                        dedup_chunks += 1;
                        dedup_saved += *ex_stored;
                        raw_total += data.len() as u64;
                        *codec_tally.entry("dedup".to_string()).or_insert(0) += 1;
                        pb.inc(data.len() as u64);
                        entries.push(FileEntry {
                            rel_path: pf.rel_path.clone(),
                            orig_size: data.len() as u64,
                            full_blake3: hash_hex,
                            mtime_secs: pf.mtime_secs,
                            lossy: false,
                            codec_summary: "dedup".to_string(),
                            chunks: ex_chunks.clone(),
                            solid_offset: *ex_off,
                            delta_base: ex_base.clone(),
                        });
                        continue;
                    }
                }
                unique_batch.push(pf);
                unique_data.push((data, hash_hex));
            }
            if unique_batch.is_empty() {
                s_pos = batch_end;
                continue;
            }
            let mut merged = Vec::with_capacity(batch_bytes);
            let mut offsets: Vec<(u64, u64, String)> = Vec::with_capacity(unique_batch.len());
            for (data, hash_hex) in unique_data {
                let start = merged.len() as u64;
                merged.extend_from_slice(&data);
                offsets.push((start, data.len() as u64, hash_hex));
            }
            let block_hash = *blake3::hash(&merged).as_bytes();
            let label_msg = format!("solid({} files)", unique_batch.len());
            let (codec, payload) = encode_chunk(
                &merged,
                group_class,
                mode,
                threads,
                if show_progress { Some(&pb) } else { None },
                &label_msg,
            )?;
            let (cref, next_off) = write_chunk_enc(
                &mut writer,
                offset,
                codec,
                merged.len() as u64,
                &block_hash,
                &payload,
                crypto_ctx.as_ref(),
            )?;
            offset = next_off;
            raw_total += merged.len() as u64;
            comp_total += cref.comp_len;
            solid_blocks += 1;
            solid_files += unique_batch.len();
            pb.inc(merged.len() as u64);

            let summary = format!("solid:{}", codec.label());
            *codec_tally.entry(summary.clone()).or_insert(0) += unique_batch.len();
            for (pf, (s_off, f_len, f_hash)) in unique_batch.iter().zip(offsets.into_iter()) {
                if enable_dedup {
                    seen_whole_files
                        .entry(f_hash.clone())
                        .or_insert_with(|| (vec![cref.clone()], s_off, cref.comp_len, None));
                }
                entries.push(FileEntry {
                    rel_path: pf.rel_path.clone(),
                    orig_size: f_len,
                    full_blake3: f_hash,
                    mtime_secs: pf.mtime_secs,
                    lossy: false,
                    codec_summary: summary.clone(),
                    chunks: vec![cref.clone()],
                    solid_offset: s_off,
                    delta_base: None,
                });
            }
        }
        s_pos = batch_end;
    }

    // 3. 打包獨立專屬檔案（Ultra/Max 大檔自動啟用「安全多區塊並行壓縮」，保持順序 100% 決定性）
    let batch_workers: usize = match mode {
        Mode::Ultra => (threads as usize).clamp(1, 4), // 64 MiB LZMA2 字典 × 4 ≒ ~3 GB 尖峰 RAM，兼顧速度與防 OOM
        Mode::Max => (threads as usize).clamp(1, 3),
        _ => 1,
    };

    for pf in &individual_files {
        pb.set_message(pf.rel_path.clone());

        // 軸 1：在 Ultra/Max 對中大型檔案執行「整檔 BLAKE3 去重 + 相似檔 Binary Delta 差分」
        let mut pending_fp: Option<Vec<u64>> = None;
        if enable_dedup && matches!(mode, Mode::Ultra | Mode::Max) && pf.size >= 4096 && pf.size <= 256 * 1024 * 1024 {
            let file_bytes = fs::read(&pf.path)?;
            let f_hash_raw = *blake3::hash(&file_bytes).as_bytes();
            let f_hex = blake3::Hash::from_bytes(f_hash_raw).to_hex().to_string();
            if let Some((ex_chunks, ex_off, ex_stored, ex_base)) = seen_whole_files.get(&f_hex) {
                dedup_chunks += 1;
                dedup_saved += *ex_stored;
                raw_total += file_bytes.len() as u64;
                *codec_tally.entry("dedup".to_string()).or_insert(0) += 1;
                pb.inc(file_bytes.len() as u64);
                entries.push(FileEntry {
                    rel_path: pf.rel_path.clone(),
                    orig_size: file_bytes.len() as u64,
                    full_blake3: f_hex,
                    mtime_secs: pf.mtime_secs,
                    lossy: false,
                    codec_summary: "dedup".to_string(),
                    chunks: ex_chunks.clone(),
                    solid_offset: *ex_off,
                    delta_base: ex_base.clone(),
                });
                continue;
            }

            if pf.size >= 16 * 1024 {
                let fp = codec_delta::fingerprint(&file_bytes);
                let pf_base = Path::new(&pf.rel_path)
                    .file_name()
                    .map(|s| s.to_string_lossy().to_ascii_lowercase());
                let mut best_base: Option<(f64, usize)> = None;
                for (idx, (brel, _bpath, bsize, _bcomp, bfp)) in delta_pool.iter().enumerate() {
                    let ratio = pf.size as f64 / (*bsize).max(1) as f64;
                    if !(0.35..=2.8).contains(&ratio) {
                        continue;
                    }
                    let same_name = pf_base.is_some()
                        && pf_base
                            == Path::new(brel)
                                .file_name()
                                .map(|s| s.to_string_lossy().to_ascii_lowercase());
                    let sim = codec_delta::similarity(&fp, bfp);
                    // 同名跨版本孿生檔（如 app-1.29.2/Gemini.exe vs app-1.29.3/Gemini.exe）優先配對
                    let score = if same_name { 1.0 + sim } else { sim };
                    if (same_name || sim >= 0.20)
                        && best_base.map(|(bs, _)| score > bs).unwrap_or(true)
                    {
                        best_base = Some((score, idx));
                    }
                }
                if let Some((_sim, bidx)) = best_base {
                    let (base_rel, base_path, _bsize, base_comp_len, _bfp) = &delta_pool[bidx];
                    if let Ok(base_bytes) = fs::read(base_path) {
                        if let Ok(delta_payload) = codec_delta::encode_delta(&base_bytes, &file_bytes) {
                            let threshold = (*base_comp_len as u128 * 92) / 100;
                            if (delta_payload.len() as u128) < threshold
                                && delta_payload.len() < file_bytes.len()
                            {
                                let (cref, next_off) = write_chunk_enc(
                                    &mut writer,
                                    offset,
                                    CodecId::Delta,
                                    file_bytes.len() as u64,
                                    &f_hash_raw,
                                    &delta_payload,
                                    crypto_ctx.as_ref(),
                                )?;
                                offset = next_off;
                                raw_total += file_bytes.len() as u64;
                                comp_total += cref.comp_len;
                                *codec_tally.entry("delta+lzma2".to_string()).or_insert(0) += 1;
                                pb.inc(file_bytes.len() as u64);
                                seen_whole_files.insert(
                                    f_hex.clone(),
                                    (vec![cref.clone()], 0, cref.comp_len, Some(base_rel.clone())),
                                );
                                entries.push(FileEntry {
                                    rel_path: pf.rel_path.clone(),
                                    orig_size: file_bytes.len() as u64,
                                    full_blake3: f_hex,
                                    mtime_secs: pf.mtime_secs,
                                    lossy: false,
                                    codec_summary: "delta+lzma2".to_string(),
                                    chunks: vec![cref],
                                    solid_offset: 0,
                                    delta_base: Some(base_rel.clone()),
                                });
                                continue;
                            }
                        }
                    }
                }
                pending_fp = Some(fp);
            }
        }

        let whole_single = matches!(
            pf.class,
            FileClass::Jpeg | FileClass::Csv | FileClass::StructuredJsonl | FileClass::RawMediaBmpWav
        ) && pf.size <= chunk_cap as u64;

        let f = File::open(&pf.path).with_context(|| format!("開啟檔案失敗: {}", pf.path.display()))?;
        let mut reader = BufReader::new(f);
        let mut file_hasher = blake3::Hasher::new();
        let mut chunks = Vec::new();
        let mut used_codecs = BTreeSet::new();
        let mut file_raw = 0u64;

        if batch_workers > 1 && pf.size > chunk_cap as u64 && !whole_single {
            // 多區塊批次並行模式（如 1 GB enwik9 = 16 × 64 MiB 塊，分批 4 塊同時壓！）
            let pb_ref = if show_progress { Some(&pb) } else { None };
            loop {
                let mut batch: Vec<Vec<u8>> = Vec::with_capacity(batch_workers);
                for _ in 0..batch_workers {
                    let mut buf = vec![0u8; chunk_cap];
                    let mut filled = 0usize;
                    while filled < chunk_cap {
                        let n = reader.read(&mut buf[filled..])?;
                        if n == 0 {
                            break;
                        }
                        filled += n;
                    }
                    if filled == 0 {
                        break;
                    }
                    buf.truncate(filled);
                    batch.push(buf);
                }
                if batch.is_empty() {
                    break;
                }

                if let Some(bar) = pb_ref {
                    bar.set_message(format!(
                        "{} [{} parallel ×{}]",
                        pf.rel_path,
                        mode.label(),
                        batch.len()
                    ));
                }

                let results: Vec<Result<([u8; 32], CodecId, Vec<u8>, usize)>> =
                    std::thread::scope(|s| {
                        let handles: Vec<_> = batch
                            .iter()
                            .map(|slice| {
                                s.spawn(move || {
                                    let chash = *blake3::hash(slice).as_bytes();
                                    let (codec, payload) = if mode == Mode::Max {
                                        encode_max_iterative(
                                            slice,
                                            pf.class,
                                            1,
                                            deadline,
                                            None,
                                            &pf.rel_path,
                                        )?
                                    } else {
                                        encode_chunk(
                                            slice,
                                            pf.class,
                                            mode,
                                            1,
                                            None,
                                            &pf.rel_path,
                                        )?
                                    };
                                    Ok((chash, codec, payload.into_owned(), slice.len()))
                                })
                            })
                            .collect();
                        handles
                            .into_iter()
                            .map(|h| h.join().unwrap())
                            .collect()
                    });

                // 嚴格依原始區塊順序寫入，確保位元組決定性一致
                for (slice, res) in batch.iter().zip(results.into_iter()) {
                    let (chunk_hash, codec, payload, raw_len) = res?;
                    file_hasher.update(slice);
                    file_raw += raw_len as u64;
                    used_codecs.insert(codec.label());
                    let (cref, next_off) = write_chunk_enc(
                        &mut writer,
                        offset,
                        codec,
                        raw_len as u64,
                        &chunk_hash,
                        &payload,
                        crypto_ctx.as_ref(),
                    )?;
                    offset = next_off;
                    comp_total += cref.comp_len;
                    chunks.push(cref);
                    pb.inc(raw_len as u64);
                }
            }
        } else {
            let mut buf = vec![0u8; chunk_cap];
            loop {
                let mut filled = 0usize;
                while filled < chunk_cap {
                    let n = reader.read(&mut buf[filled..])?;
                    if n == 0 {
                        break;
                    }
                    filled += n;
                }
                if filled == 0 {
                    break;
                }
                let block = &buf[..filled];

                let use_cdc = enable_dedup
                    && !whole_single
                    && !matches!(mode, Mode::Ultra | Mode::Max)
                    && !matches!(
                        pf.class,
                        FileClass::Jpeg
                            | FileClass::Csv
                            | FileClass::StructuredJsonl
                            | FileClass::RawMediaBmpWav
                    );
                let sub_ranges = if use_cdc {
                    dedup::split_ranges(block)
                } else {
                    vec![0..block.len()]
                };

                for range in sub_ranges {
                    let slice = &block[range];
                    file_hasher.update(slice);
                    let chunk_hash = *blake3::hash(slice).as_bytes();
                    file_raw += slice.len() as u64;

                    if enable_dedup && !whole_single {
                        if let Some(existing) = seen_chunks.get(&chunk_hash) {
                            if existing.raw_len == slice.len() as u64 {
                                used_codecs.insert("dedup");
                                dedup_saved += existing.comp_len;
                                dedup_chunks += 1;
                                chunks.push(existing.clone());
                                pb.inc(slice.len() as u64);
                                continue;
                            }
                        }
                    }

                    let (codec, payload) = if mode == Mode::Max {
                        encode_max_iterative(
                            slice,
                            pf.class,
                            threads,
                            deadline,
                            if show_progress { Some(&pb) } else { None },
                            &pf.rel_path,
                        )?
                    } else {
                        encode_chunk(
                            slice,
                            pf.class,
                            mode,
                            threads,
                            if show_progress { Some(&pb) } else { None },
                            &pf.rel_path,
                        )?
                    };
                    used_codecs.insert(codec.label());

                    let (cref, next_off) = write_chunk_enc(
                        &mut writer,
                        offset,
                        codec,
                        slice.len() as u64,
                        &chunk_hash,
                        &payload,
                        crypto_ctx.as_ref(),
                    )?;
                    offset = next_off;
                    comp_total += cref.comp_len;
                    if enable_dedup && !whole_single {
                        seen_chunks.insert(chunk_hash, cref.clone());
                    }
                    chunks.push(cref);
                    pb.inc(slice.len() as u64);
                }
            }
        }

        let summary = summarize_codecs(&used_codecs, mode);
        *codec_tally.entry(summary.clone()).or_insert(0) += 1;
        raw_total += file_raw;
        let full_hex = file_hasher.finalize().to_hex().to_string();
        let entry_comp_sum: u64 = chunks.iter().map(|c| c.comp_len).sum();
        if enable_dedup && !chunks.is_empty() {
            seen_whole_files
                .entry(full_hex.clone())
                .or_insert_with(|| (chunks.clone(), 0, entry_comp_sum, None));
        }
        if let Some(fp) = pending_fp {
            delta_pool.push((
                pf.rel_path.clone(),
                pf.path.clone(),
                file_raw,
                entry_comp_sum,
                fp,
            ));
        }

        entries.push(FileEntry {
            rel_path: pf.rel_path.clone(),
            orig_size: file_raw,
            full_blake3: full_hex,
            mtime_secs: pf.mtime_secs,
            lossy: false,
            codec_summary: summary,
            chunks,
            solid_offset: 0,
            delta_base: None,
        });
    }

    let index = ArchiveIndex::with_app(entries, app_meta);
    write_index_and_footer_enc(&mut writer, offset, &index, threads, crypto_ctx.as_ref())?;
    writer.flush()?;
    drop(writer);

    if recovery_percent > 0 {
        let _ = append_recovery_section(output, recovery_percent)?;
    }

    let archive_bytes = fs::metadata(output)?.len();
    pb.finish_and_clear();

    Ok(PackStats {
        files: raw_files.len(),
        raw_bytes: raw_total,
        comp_bytes: comp_total,
        archive_bytes,
        dedup_saved_bytes: dedup_saved,
        dedup_chunks,
        solid_blocks,
        solid_files,
        recovery_percent,
        elapsed_secs: t0.elapsed().as_secs_f64(),
        codec_counts: codec_tally.into_iter().collect(),
    })
}

/// 向後相容的完整封存入口（預設無限時間預算直到收斂）。
#[allow(clippy::too_many_arguments)]
pub fn pack_paths_ex(
    inputs: &[PathBuf],
    output: &Path,
    mode: Mode,
    threads: u32,
    enable_dedup: bool,
    enable_solid: bool,
    recovery_percent: u8,
    show_progress: bool,
) -> Result<PackStats> {
    pack_paths_budgeted(
        inputs,
        output,
        mode,
        threads,
        enable_dedup,
        enable_solid,
        recovery_percent,
        0,
        show_progress,
    )
}

/// 向後相容的選項封存入口（預設 solid = false）。
pub fn pack_paths_with_options(
    inputs: &[PathBuf],
    output: &Path,
    mode: Mode,
    threads: u32,
    enable_dedup: bool,
    recovery_percent: u8,
    show_progress: bool,
) -> Result<PackStats> {
    pack_paths_ex(
        inputs,
        output,
        mode,
        threads,
        enable_dedup,
        false,
        recovery_percent,
        show_progress,
    )
}

/// 向後相容的預設封存入口（開啟 FastCDC 去重、關閉 Solid 與恢復記錄）。
pub fn pack_paths(
    inputs: &[PathBuf],
    output: &Path,
    mode: Mode,
    threads: u32,
    show_progress: bool,
) -> Result<PackStats> {
    pack_paths_ex(inputs, output, mode, threads, true, false, 0, show_progress)
}

/// 跨平台串流封存：邊讀邊壓寫入任意 `Write`（如 `stdout`），完全不需 seek。
pub fn pack_stream<W: Write>(
    inputs: &[PathBuf],
    writer: &mut W,
    mode: Mode,
    threads: u32,
) -> Result<PackStats> {
    let t0 = Instant::now();
    let files = collect_inputs(inputs)?;
    if files.is_empty() {
        bail!("沒有可封存的檔案");
    }

    write_header_with_flags(writer, FLAG_STREAM)?;

    let mut raw_total = 0u64;
    let mut comp_total = 0u64;
    let mut codec_tally: BTreeMap<String, usize> = BTreeMap::new();
    let mut buf = vec![0u8; CHUNK_SIZE];

    for (path, rel_path) in &files {
        let meta = fs::metadata(path)?;
        let orig_size = meta.len();
        let mtime_secs = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64);

        write_stream_file_start(writer, rel_path, orig_size, mtime_secs)?;

        let f = File::open(path).with_context(|| format!("開啟檔案失敗: {}", path.display()))?;
        let mut reader = BufReader::new(f);
        let mut file_hasher = blake3::Hasher::new();
        let mut used_codecs = BTreeSet::new();
        let mut first_class: Option<FileClass> = None;

        loop {
            let mut filled = 0usize;
            while filled < CHUNK_SIZE {
                let n = reader.read(&mut buf[filled..])?;
                if n == 0 {
                    break;
                }
                filled += n;
            }
            if filled == 0 {
                break;
            }
            let slice = &buf[..filled];
            let class = *first_class.get_or_insert_with(|| {
                let probe_len = slice.len().min(PROBE_SIZE);
                classify_file(path, &slice[..probe_len])
            });

            file_hasher.update(slice);
            let chunk_hash = *blake3::hash(slice).as_bytes();
            let (codec, payload) = encode_chunk(slice, class, mode, threads, None, rel_path)?;
            used_codecs.insert(codec.label());
            write_stream_chunk(writer, codec, slice.len() as u64, &chunk_hash, &payload)?;
            raw_total += slice.len() as u64;
            comp_total += payload.len() as u64;
        }

        write_stream_file_end(writer, file_hasher.finalize().as_bytes())?;
        let summary = summarize_codecs(&used_codecs, mode);
        *codec_tally.entry(summary).or_insert(0) += 1;
    }

    write_stream_eof(writer)?;
    writer.flush()?;

    Ok(PackStats {
        files: files.len(),
        raw_bytes: raw_total,
        comp_bytes: comp_total,
        archive_bytes: comp_total,
        dedup_saved_bytes: 0,
        dedup_chunks: 0,
        solid_blocks: 0,
        solid_files: 0,
        recovery_percent: 0,
        elapsed_secs: t0.elapsed().as_secs_f64(),
        codec_counts: codec_tally.into_iter().collect(),
    })
}

/// 跨平台串流解壓：從任意 `Read`（如 `stdin`）邊讀、邊解、邊驗證、邊寫檔。
pub fn unpack_stream<R: Read>(reader: &mut R, out_dir: &Path) -> Result<(usize, u64, f64)> {
    let t0 = Instant::now();
    let (_ver, flags) = read_header(reader)?;
    if (flags & FLAG_STREAM) == 0 {
        bail!("此輸入不是串流格式（缺少 FLAG_STREAM），請改用一般 unpack 模式");
    }
    fs::create_dir_all(out_dir)?;

    let mut files_done = 0usize;
    let mut bytes_done = 0u64;
    let mut tag = [0u8; 1];

    loop {
        reader.read_exact(&mut tag).context("串流意外中斷")?;
        match tag[0] {
            STREAM_FRAME_EOF => break,
            STREAM_FRAME_FILE_START => {
                let mut plen_b = [0u8; 4];
                reader.read_exact(&mut plen_b)?;
                let plen = u32::from_le_bytes(plen_b) as usize;
                let mut pbuf = vec![0u8; plen];
                reader.read_exact(&mut pbuf)?;
                let rel_path = std::str::from_utf8(&pbuf)?;

                let mut sz_b = [0u8; 8];
                reader.read_exact(&mut sz_b)?;
                let orig_size = u64::from_le_bytes(sz_b);

                let mut mflag = [0u8; 1];
                reader.read_exact(&mut mflag)?;
                if mflag[0] == 1 {
                    let mut mbuf = [0u8; 8];
                    reader.read_exact(&mut mbuf)?;
                }

                let dest = safe_join(out_dir, rel_path)?;
                if let Some(parent) = dest.parent() {
                    fs::create_dir_all(parent)?;
                }
                let mut out_f = BufWriter::new(File::create(&dest)?);
                let mut file_hasher = blake3::Hasher::new();
                let mut got_file = 0u64;

                loop {
                    reader.read_exact(&mut tag)?;
                    match tag[0] {
                        STREAM_FRAME_CHUNK => {
                            let mut codec_b = [0u8; 1];
                            let mut raw_len_b = [0u8; 8];
                            let mut comp_len_b = [0u8; 8];
                            let mut hash_b = [0u8; 32];
                            reader.read_exact(&mut codec_b)?;
                            reader.read_exact(&mut raw_len_b)?;
                            reader.read_exact(&mut comp_len_b)?;
                            reader.read_exact(&mut hash_b)?;

                            let codec = CodecId::from_u8(codec_b[0])?;
                            let raw_len = u64::from_le_bytes(raw_len_b) as usize;
                            let comp_len = u64::from_le_bytes(comp_len_b) as usize;
                            let mut payload = vec![0u8; comp_len];
                            reader.read_exact(&mut payload)?;

                            let decoded = decode_chunk_bytes(codec, &payload, raw_len)?;
                            let actual_hash = *blake3::hash(&decoded).as_bytes();
                            if actual_hash != hash_b {
                                bail!("串流區塊 BLAKE3 校驗失敗：{rel_path}");
                            }
                            out_f.write_all(&decoded)?;
                            file_hasher.update(&decoded);
                            got_file += decoded.len() as u64;
                        }
                        STREAM_FRAME_FILE_END => {
                            let mut expected = [0u8; 32];
                            reader.read_exact(&mut expected)?;
                            out_f.flush()?;
                            let actual = *file_hasher.finalize().as_bytes();
                            if actual != expected {
                                bail!("串流檔案 BLAKE3 校驗失敗：{rel_path}");
                            }
                            if got_file != orig_size {
                                bail!(
                                    "串流檔案長度不符：{rel_path}（預期 {orig_size}，實際 {got_file}）"
                                );
                            }
                            files_done += 1;
                            bytes_done += got_file;
                            break;
                        }
                        other => bail!("串流檔案內遇到未知 frame 標籤: {other}"),
                    }
                }
            }
            other => bail!("串流遇到未知頂層 frame 標籤: {other}"),
        }
    }

    Ok((files_done, bytes_done, t0.elapsed().as_secs_f64()))
}

/// 快速檢查 `.xce` 封存檔檔頭是否設有 `FLAG_ENCRYPTED`。
pub fn is_encrypted_archive(archive: &Path) -> Result<bool> {
    let f = File::open(archive)
        .with_context(|| format!("無法開啟封存檔: {}", archive.display()))?;
    let mut r = BufReader::new(f);
    let (_ver, flags) = read_header(&mut r)?;
    Ok((flags & FLAG_ENCRYPTED) != 0)
}

pub fn list_archive(archive: &Path) -> Result<ArchiveIndex> {
    list_archive_with_password(archive, None)
}

pub fn list_archive_with_password(archive: &Path, password: Option<&str>) -> Result<ArchiveIndex> {
    let f = File::open(archive)
        .with_context(|| format!("無法開啟封存檔: {}", archive.display()))?;
    let mut reader = BufReader::new(f);
    read_index_with_password(&mut reader, password).map(|(idx, _)| idx)
}

/// 讀取並驗證指定偏移的 Chunk（含單區塊 Solid 解壓快取與選填 AEAD 解密）。
fn load_verified_chunk<'a>(
    reader: &mut BufReader<File>,
    cref: &ChunkRef,
    entry_path: &str,
    cache: &'a mut Option<(u64, Vec<u8>)>,
    crypto: Option<&CryptoContext>,
) -> Result<&'a [u8]> {
    let cache_hit = cache
        .as_ref()
        .map(|(off, _)| *off == cref.offset)
        .unwrap_or(false);
    if !cache_hit {
        let chunk = read_chunk_enc(reader, cref.offset, crypto)?;
        if chunk.raw_len != cref.raw_len {
            bail!("{entry_path} 的區塊長度紀錄不一致");
        }
        let decoded = decode_chunk_bytes(chunk.codec, &chunk.payload, chunk.raw_len as usize)?;
        let actual_hash = *blake3::hash(&decoded).as_bytes();
        if actual_hash != chunk.raw_blake3 {
            bail!(
                "區塊校驗失敗：{entry_path}（偏移 {}），資料可能已毀損",
                cref.offset
            );
        }
        *cache = Some((cref.offset, decoded));
    }
    Ok(cache.as_ref().unwrap().1.as_slice())
}

/// 讀取單一非 Delta 條目的完整已驗證位元組（供 Delta 還原基準檔使用）。
fn read_non_delta_entry_bytes(
    reader: &mut BufReader<File>,
    entry: &FileEntry,
    cache: &mut Option<(u64, Vec<u8>)>,
    crypto: Option<&CryptoContext>,
) -> Result<Vec<u8>> {
    if entry.delta_base.is_some() {
        bail!("偵測到循環 Delta 參照：{}", entry.rel_path);
    }
    let mut out = Vec::with_capacity(entry.orig_size as usize);
    if entry.solid_offset > 0 || (entry.chunks.len() == 1 && entry.chunks[0].raw_len > entry.orig_size) {
        if entry.chunks.len() != 1 {
            bail!("Solid 項目 chunk 數量異常：{}", entry.rel_path);
        }
        let block = load_verified_chunk(reader, &entry.chunks[0], &entry.rel_path, cache, crypto)?;
        let start = entry.solid_offset as usize;
        let end = start
            .checked_add(entry.orig_size as usize)
            .ok_or_else(|| anyhow::anyhow!("Solid 偏移量溢位：{}", entry.rel_path))?;
        if end > block.len() {
            bail!("Solid 切片越界：{}", entry.rel_path);
        }
        out.extend_from_slice(&block[start..end]);
    } else {
        for cref in &entry.chunks {
            let decoded = load_verified_chunk(reader, cref, &entry.rel_path, cache, crypto)?;
            out.extend_from_slice(decoded);
        }
    }
    if out.len() as u64 != entry.orig_size {
        bail!("Delta 基準檔長度不符：{}", entry.rel_path);
    }
    let hex = blake3::hash(&out).to_hex().to_string();
    if hex != entry.full_blake3 {
        bail!("Delta 基準檔 BLAKE3 驗證失敗：{}", entry.rel_path);
    }
    Ok(out)
}

fn decode_delta_entry(
    reader: &mut BufReader<File>,
    entry: &FileEntry,
    base_rel: &str,
    entry_map: &HashMap<&str, &FileEntry>,
    cache: &mut Option<(u64, Vec<u8>)>,
    crypto: Option<&CryptoContext>,
) -> Result<Vec<u8>> {
    if entry.chunks.len() != 1 {
        bail!("Delta 項目 chunk 數量異常：{}", entry.rel_path);
    }
    let base_entry = entry_map
        .get(base_rel)
        .copied()
        .ok_or_else(|| anyhow::anyhow!("找不到 Delta 基準檔：{base_rel}"))?;
    let base_bytes = read_non_delta_entry_bytes(reader, base_entry, cache, crypto)?;
    let cref = &entry.chunks[0];
    let chunk = read_chunk_enc(reader, cref.offset, crypto)?;
    let decoded = codec_delta::decode_delta(&base_bytes, &chunk.payload, entry.orig_size as usize)?;
    let actual_hash = *blake3::hash(&decoded).as_bytes();
    if actual_hash != chunk.raw_blake3 {
        bail!("Delta 區塊校驗失敗：{}", entry.rel_path);
    }
    Ok(decoded)
}

pub fn verify_archive(archive: &Path) -> Result<(usize, u64, f64)> {
    verify_archive_with_password(archive, None)
}

pub fn verify_archive_with_password(
    archive: &Path,
    password: Option<&str>,
) -> Result<(usize, u64, f64)> {
    let t0 = Instant::now();
    let f = File::open(archive)
        .with_context(|| format!("無法開啟封存檔: {}", archive.display()))?;
    let mut reader = BufReader::new(f);
    let (index, crypto) = read_index_with_password(&mut reader, password)?;
    let entry_map: HashMap<&str, &FileEntry> = index
        .entries
        .iter()
        .map(|e| (e.rel_path.as_str(), e))
        .collect();

    let mut total_bytes = 0u64;
    let mut cache: Option<(u64, Vec<u8>)> = None;

    for entry in &index.entries {
        let mut file_hasher = blake3::Hasher::new();
        let mut got_len = 0u64;

        if let Some(base_rel) = &entry.delta_base {
            let decoded = decode_delta_entry(
                &mut reader,
                entry,
                base_rel,
                &entry_map,
                &mut cache,
                crypto.as_ref(),
            )?;
            file_hasher.update(&decoded);
            got_len = decoded.len() as u64;
        } else if entry.solid_offset > 0 || (entry.chunks.len() == 1 && entry.chunks[0].raw_len > entry.orig_size) {
            if entry.chunks.len() != 1 {
                bail!("Solid 項目 chunk 數量異常：{}", entry.rel_path);
            }
            let block = load_verified_chunk(
                &mut reader,
                &entry.chunks[0],
                &entry.rel_path,
                &mut cache,
                crypto.as_ref(),
            )?;
            let start = entry.solid_offset as usize;
            let end = start
                .checked_add(entry.orig_size as usize)
                .ok_or_else(|| anyhow::anyhow!("Solid 偏移量溢位：{}", entry.rel_path))?;
            if end > block.len() {
                bail!("Solid 切片越界：{}", entry.rel_path);
            }
            let slice = &block[start..end];
            file_hasher.update(slice);
            got_len = slice.len() as u64;
        } else {
            for cref in &entry.chunks {
                let decoded = load_verified_chunk(
                    &mut reader,
                    cref,
                    &entry.rel_path,
                    &mut cache,
                    crypto.as_ref(),
                )?;
                file_hasher.update(decoded);
                got_len += decoded.len() as u64;
            }
        }

        if got_len != entry.orig_size {
            bail!(
                "檔案總長度不符：{}（預期 {}，實際 {}）",
                entry.rel_path,
                entry.orig_size,
                got_len
            );
        }
        let hex = file_hasher.finalize().to_hex().to_string();
        if hex != entry.full_blake3 {
            bail!("檔案 BLAKE3 校驗失敗：{}", entry.rel_path);
        }
        total_bytes += got_len;
    }

    Ok((index.entries.len(), total_bytes, t0.elapsed().as_secs_f64()))
}

pub fn unpack_archive(archive: &Path, out_dir: &Path, show_progress: bool) -> Result<(usize, u64, f64)> {
    unpack_archive_with_password(archive, out_dir, show_progress, None)
}

pub fn unpack_archive_with_password(
    archive: &Path,
    out_dir: &Path,
    show_progress: bool,
    password: Option<&str>,
) -> Result<(usize, u64, f64)> {
    let t0 = Instant::now();
    let f = File::open(archive)
        .with_context(|| format!("無法開啟封存檔: {}", archive.display()))?;
    let mut reader = BufReader::new(f);
    let (index, crypto) = read_index_with_password(&mut reader, password)?;
    let entry_map: HashMap<&str, &FileEntry> = index
        .entries
        .iter()
        .map(|e| (e.rel_path.as_str(), e))
        .collect();

    fs::create_dir_all(out_dir)?;
    let total_raw: u64 = index.entries.iter().map(|e| e.orig_size).sum();

    let pb = if show_progress {
        let b = ProgressBar::new(total_raw);
        b.set_style(
            ProgressStyle::with_template(
                "[{elapsed_precise}] {bar:32.green/blue} {bytes}/{total_bytes} ({bytes_per_sec}) {msg}",
            )
            .unwrap(),
        );
        b
    } else {
        ProgressBar::hidden()
    };

    let mut cache: Option<(u64, Vec<u8>)> = None;

    for entry in &index.entries {
        pb.set_message(entry.rel_path.clone());
        let dest = safe_join(out_dir, &entry.rel_path)?;
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out_f = BufWriter::new(File::create(&dest)?);
        let mut file_hasher = blake3::Hasher::new();

        if let Some(base_rel) = &entry.delta_base {
            let decoded = decode_delta_entry(
                &mut reader,
                entry,
                base_rel,
                &entry_map,
                &mut cache,
                crypto.as_ref(),
            )?;
            out_f.write_all(&decoded)?;
            file_hasher.update(&decoded);
            pb.inc(decoded.len() as u64);
        } else if entry.solid_offset > 0 || (entry.chunks.len() == 1 && entry.chunks[0].raw_len > entry.orig_size) {
            if entry.chunks.len() != 1 {
                bail!("Solid 項目 chunk 數量異常：{}", entry.rel_path);
            }
            let block = load_verified_chunk(
                &mut reader,
                &entry.chunks[0],
                &entry.rel_path,
                &mut cache,
                crypto.as_ref(),
            )?;
            let start = entry.solid_offset as usize;
            let end = start
                .checked_add(entry.orig_size as usize)
                .ok_or_else(|| anyhow::anyhow!("Solid 偏移量溢位：{}", entry.rel_path))?;
            if end > block.len() {
                bail!("Solid 切片越界：{}", entry.rel_path);
            }
            let slice = &block[start..end];
            out_f.write_all(slice)?;
            file_hasher.update(slice);
            pb.inc(slice.len() as u64);
        } else {
            for cref in &entry.chunks {
                let decoded = load_verified_chunk(
                    &mut reader,
                    cref,
                    &entry.rel_path,
                    &mut cache,
                    crypto.as_ref(),
                )?;
                out_f.write_all(decoded)?;
                file_hasher.update(decoded);
                pb.inc(decoded.len() as u64);
            }
        }
        out_f.flush()?;

        let hex = file_hasher.finalize().to_hex().to_string();
        if hex != entry.full_blake3 {
            bail!("解壓後檔案 BLAKE3 不符：{}", entry.rel_path);
        }
    }

    pb.finish_and_clear();
    Ok((index.entries.len(), total_raw, t0.elapsed().as_secs_f64()))
}

/// 以 Reed-Solomon 恢復記錄修復損壞的封存檔，並自動執行完整 verify。
pub fn repair_and_verify(damaged: &Path, repaired: &Path) -> Result<(usize, u64, usize)> {
    repair_and_verify_with_password(damaged, repaired, None)
}

/// 支援修復加密封存檔（先修復密文再依是否有提供密碼決定是否重驗內容）。
pub fn repair_and_verify_with_password(
    damaged: &Path,
    repaired: &Path,
    password: Option<&str>,
) -> Result<(usize, u64, usize)> {
    let (repaired_shards, main_len) = recovery::repair_file(damaged, repaired)?;
    let encrypted = is_encrypted_archive(repaired).unwrap_or(false);
    if encrypted && password.is_none() {
        return Ok((repaired_shards, main_len, 0));
    }
    let (files, _bytes, _secs) = verify_archive_with_password(repaired, password)?;
    Ok((repaired_shards, main_len, files))
}
