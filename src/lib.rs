pub mod classifier;
pub mod codec_bcj;
pub mod codec_bcj2;
pub mod codec_cm;
pub mod codec_jsonl;
pub mod codec_lzma;
pub mod codec_precomp;
pub mod codec_zstd;
pub mod constants;
pub mod dedup;
pub mod format;
pub mod recovery;

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use indicatif::{ProgressBar, ProgressStyle};
use walkdir::WalkDir;

use crate::classifier::{classify_file, FileClass};
use crate::codec_zstd::Mode;
use crate::constants::{
    CHUNK_SIZE, FLAG_RECOVERY, FLAG_STREAM, PROBE_SIZE, STREAM_FRAME_CHUNK, STREAM_FRAME_EOF,
    STREAM_FRAME_FILE_END, STREAM_FRAME_FILE_START, ULTRA_CHUNK_SIZE,
};
use crate::format::{
    read_chunk, read_header, read_index, safe_join, write_chunk, write_header_with_flags,
    write_index_and_footer, write_stream_chunk, write_stream_eof, write_stream_file_end,
    write_stream_file_start, ArchiveIndex, ChunkRef, CodecId, FileEntry,
};
use crate::recovery::append_recovery_section;

pub struct PackStats {
    pub files: usize,
    pub raw_bytes: u64,
    pub comp_bytes: u64,
    pub archive_bytes: u64,
    pub dedup_saved_bytes: u64,
    pub dedup_chunks: usize,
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

fn format_short_size(b: usize) -> String {
    if b >= 1_000_000 {
        format!("{:.2} MB", b as f64 / 1e6)
    } else if b >= 1_000 {
        format!("{:.1} KB", b as f64 / 1e3)
    } else {
        format!("{b} B")
    }
}

fn encode_chunk<'a>(
    path: &Path,
    data: &'a [u8],
    class: FileClass,
    mode: Mode,
    threads: u32,
    pb: Option<&ProgressBar>,
    base_label: &str,
) -> Result<(CodecId, Cow<'a, [u8]>)> {
    if class == FileClass::HighEntropy && !matches!(mode, Mode::Ultra | Mode::Max) {
        return Ok((CodecId::Store, Cow::Borrowed(data)));
    }

    let zlevel = mode.zstd_level();

    if matches!(mode, Mode::Ultra | Mode::Max) {
        let is_max = mode == Mode::Max;
        let is_x86 = class == FileClass::General && codec_bcj::looks_like_x86_binary(path, data);
        let is_jsonl = class == FileClass::StructuredJsonl;
        let try_general = class != FileClass::HighEntropy;
        let try_precomp = class != FileClass::StructuredJsonl;
        let z_workers = (threads / 2).clamp(1, 4);

        let total_jobs = (if try_general { 2 } else { 0 })
            + (if try_general && is_jsonl { 1 } else { 0 })
            + (if try_general && is_x86 { 3 } else { 0 })
            + (if try_precomp { 1 } else { 0 })
            + (if is_max && try_general { 1 } else { 0 })
            + (if is_max && try_general && is_x86 { 2 } else { 0 });

        let done = AtomicUsize::new(0);
        let best: Mutex<(CodecId, usize, Option<Vec<u8>>)> =
            Mutex::new((CodecId::Store, data.len(), None));
        let first_err: Mutex<Option<anyhow::Error>> = Mutex::new(None);
        let mode_tag = mode.label();

        let report = |codec: CodecId, res: Result<Option<Vec<u8>>>| {
            let n = done.fetch_add(1, Ordering::Relaxed) + 1;
            match res {
                Ok(Some(candidate)) => {
                    let mut guard = best.lock().unwrap();
                    if candidate.len() < guard.1 {
                        guard.0 = codec;
                        guard.1 = candidate.len();
                        guard.2 = Some(candidate);
                    }
                    if let Some(bar) = pb {
                        bar.set_message(format!(
                            "{base_label} [{mode_tag} {n}/{total_jobs} | best: {} {}]",
                            guard.0.label(),
                            format_short_size(guard.1)
                        ));
                    }
                }
                Ok(None) => {
                    if let Some(bar) = pb {
                        let guard = best.lock().unwrap();
                        bar.set_message(format!(
                            "{base_label} [{mode_tag} {n}/{total_jobs} | best: {} {}]",
                            guard.0.label(),
                            format_short_size(guard.1)
                        ));
                    }
                }
                Err(e) => {
                    let mut err_g = first_err.lock().unwrap();
                    if err_g.is_none() {
                        *err_g = Some(e);
                    }
                }
            }
        };

        if let Some(bar) = pb {
            bar.set_message(format!("{base_label} [{mode_tag} 0/{total_jobs} racing...]"));
        }

        let bcj_buf = if try_general && is_x86 {
            Some(codec_bcj::encode_x86(data))
        } else {
            None
        };
        let bcj_ref = bcj_buf.as_deref();

        // 透過 std::thread::scope 全引擎並行飆跑，壓縮率不變、耗時大幅縮短
        std::thread::scope(|s| {
            if try_general {
                s.spawn(|| {
                    report(
                        CodecId::Zstd,
                        codec_zstd::compress_ultra_ldm(data, z_workers).map(Some),
                    );
                });
                s.spawn(|| {
                    report(CodecId::Lzma2, codec_lzma::compress_ultra(data).map(Some));
                });
                if is_jsonl {
                    s.spawn(|| {
                        report(
                            CodecId::ColumnarJsonl,
                            codec_jsonl::try_encode(data, 22, z_workers),
                        );
                    });
                }
                if let Some(filtered) = bcj_ref {
                    s.spawn(|| {
                        report(
                            CodecId::ZstdBcj,
                            codec_zstd::compress_ultra_ldm(filtered, z_workers).map(Some),
                        );
                    });
                    s.spawn(|| {
                        report(
                            CodecId::Lzma2Bcj,
                            codec_lzma::compress_ultra(filtered).map(Some),
                        );
                    });
                    s.spawn(|| {
                        report(CodecId::Lzma2Bcj2, codec_bcj2::encode_ultra(data).map(Some));
                    });
                }
                if is_max {
                    s.spawn(|| {
                        report(CodecId::Cm, codec_cm::compress(data).map(Some));
                    });
                    if let Some(filtered) = bcj_ref {
                        s.spawn(|| {
                            report(CodecId::CmBcj, codec_cm::compress(filtered).map(Some));
                        });
                        s.spawn(|| {
                            report(
                                CodecId::MaxBcj2,
                                codec_bcj2::encode_max_hybrid(data).map(Some),
                            );
                        });
                    }
                }
            }

            if try_precomp {
                s.spawn(|| {
                    report(
                        CodecId::PrecompLzma2,
                        codec_precomp::try_encode_ultra(data).map(|opt| opt.map(|(v, _)| v)),
                    );
                });
            }
        });

        if let Some(err) = first_err.into_inner().unwrap() {
            return Err(err);
        }
        let (win_codec, _win_len, win_payload) = best.into_inner().unwrap();
        return match win_payload {
            Some(payload) => Ok((win_codec, Cow::Owned(payload))),
            None => Ok((CodecId::Store, Cow::Borrowed(data))),
        };
    }

    let mut best_codec = CodecId::Store;
    let mut best_len = data.len();
    let mut best_owned: Option<Vec<u8>> = None;

    let mut consider = |codec: CodecId, candidate: Vec<u8>| {
        if candidate.len() < best_len {
            best_len = candidate.len();
            best_codec = codec;
            best_owned = Some(candidate);
        }
    };

    let zstd_payload = codec_zstd::compress(data, zlevel, threads)?;
    consider(CodecId::Zstd, zstd_payload);

    if class == FileClass::StructuredJsonl {
        if let Some(col_payload) = codec_jsonl::try_encode(data, zlevel, threads)? {
            consider(CodecId::ColumnarJsonl, col_payload);
        }
    }

    if class == FileClass::General && codec_bcj::looks_like_x86_binary(path, data) {
        let filtered = codec_bcj::encode_x86(data);
        let bcj_payload = codec_zstd::compress(&filtered, zlevel, threads)?;
        consider(CodecId::ZstdBcj, bcj_payload);
    }

    match best_owned {
        Some(payload) => Ok((best_codec, Cow::Owned(payload))),
        None => Ok((CodecId::Store, Cow::Borrowed(data))),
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

/// 一般隨機存取封存（預設啟用 FastCDC 跨檔去重 + 可選 Reed-Solomon 恢復記錄）。
pub fn pack_paths_with_options(
    inputs: &[PathBuf],
    output: &Path,
    mode: Mode,
    threads: u32,
    enable_dedup: bool,
    recovery_percent: u8,
    show_progress: bool,
) -> Result<PackStats> {
    let t0 = Instant::now();
    let files = collect_inputs(inputs)?;
    if files.is_empty() {
        bail!("沒有可封存的檔案");
    }

    if let Some(parent) = output.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }

    let total_raw: u64 = files
        .iter()
        .map(|(p, _)| fs::metadata(p).map(|m| m.len()).unwrap_or(0))
        .sum();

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

    let out_file = File::create(output)
        .with_context(|| format!("無法建立輸出檔: {}", output.display()))?;
    let mut writer = BufWriter::new(out_file);
    let flags = if recovery_percent > 0 { FLAG_RECOVERY } else { 0 };
    let mut offset = write_header_with_flags(&mut writer, flags)?;

    let mut entries = Vec::with_capacity(files.len());
    let mut raw_total = 0u64;
    let mut comp_total = 0u64;
    let mut dedup_saved = 0u64;
    let mut dedup_chunks = 0usize;
    let mut seen_chunks: HashMap<[u8; 32], ChunkRef> = HashMap::new();
    let mut codec_tally: BTreeMap<String, usize> = BTreeMap::new();

    let chunk_cap = match mode {
        Mode::Ultra => ULTRA_CHUNK_SIZE,
        Mode::Max => 32 * 1024 * 1024, // 鎖定 32 MiB 安全區塊上限，防止 OOM 當機
        _ => CHUNK_SIZE,
    };
    let mut buf = vec![0u8; chunk_cap];

    for (path, rel_path) in &files {
        pb.set_message(rel_path.clone());
        let meta = fs::metadata(path)?;
        let mtime_secs = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64);

        let f = File::open(path).with_context(|| format!("開啟檔案失敗: {}", path.display()))?;
        let mut reader = BufReader::new(f);

        let mut file_hasher = blake3::Hasher::new();
        let mut chunks = Vec::new();
        let mut used_codecs = BTreeSet::new();
        let mut file_raw = 0u64;
        let mut first_class: Option<FileClass> = None;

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
            let class = *first_class.get_or_insert_with(|| {
                let probe_len = block.len().min(PROBE_SIZE);
                classify_file(path, &block[..probe_len])
            });

            // 結構化 JSONL 或單檔 Ultra/Max 模式維持完整大視窗，其餘類型在開啟去重時走 FastCDC
            let use_cdc = enable_dedup
                && class != FileClass::StructuredJsonl
                && (!matches!(mode, Mode::Ultra | Mode::Max) || files.len() > 1);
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

                if enable_dedup {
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

                let (codec, payload) = encode_chunk(
                    path,
                    slice,
                    class,
                    mode,
                    threads,
                    if show_progress { Some(&pb) } else { None },
                    rel_path,
                )?;
                used_codecs.insert(codec.label());

                let (cref, next_off) = write_chunk(
                    &mut writer,
                    offset,
                    codec,
                    slice.len() as u64,
                    &chunk_hash,
                    &payload,
                )?;
                offset = next_off;
                comp_total += cref.comp_len;
                if enable_dedup {
                    seen_chunks.insert(chunk_hash, cref.clone());
                }
                chunks.push(cref);
                pb.inc(slice.len() as u64);
            }
        }

        let summary = summarize_codecs(&used_codecs, mode);
        *codec_tally.entry(summary.clone()).or_insert(0) += 1;
        raw_total += file_raw;

        entries.push(FileEntry {
            rel_path: rel_path.clone(),
            orig_size: file_raw,
            full_blake3: file_hasher.finalize().to_hex().to_string(),
            mtime_secs,
            lossy: false,
            codec_summary: summary,
            chunks,
        });
    }

    let index = ArchiveIndex::new(entries);
    write_index_and_footer(&mut writer, offset, &index, threads)?;
    writer.flush()?;
    drop(writer);

    if recovery_percent > 0 {
        let _ = append_recovery_section(output, recovery_percent)?;
    }

    let archive_bytes = fs::metadata(output)?.len();
    pb.finish_and_clear();

    Ok(PackStats {
        files: files.len(),
        raw_bytes: raw_total,
        comp_bytes: comp_total,
        archive_bytes,
        dedup_saved_bytes: dedup_saved,
        dedup_chunks,
        recovery_percent,
        elapsed_secs: t0.elapsed().as_secs_f64(),
        codec_counts: codec_tally.into_iter().collect(),
    })
}

/// 向後相容的預設封存入口（開啟 FastCDC 去重、無恢復記錄）。
pub fn pack_paths(
    inputs: &[PathBuf],
    output: &Path,
    mode: Mode,
    threads: u32,
    show_progress: bool,
) -> Result<PackStats> {
    pack_paths_with_options(inputs, output, mode, threads, true, 0, show_progress)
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
            let (codec, payload) = encode_chunk(path, slice, class, mode, threads, None, rel_path)?;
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
                                bail!("串流檔案長度不符：{rel_path}（預期 {orig_size}，實際 {got_file}）");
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

pub fn list_archive(archive: &Path) -> Result<ArchiveIndex> {
    let f = File::open(archive)
        .with_context(|| format!("無法開啟封存檔: {}", archive.display()))?;
    let mut reader = BufReader::new(f);
    read_index(&mut reader)
}

pub fn verify_archive(archive: &Path) -> Result<(usize, u64, f64)> {
    let t0 = Instant::now();
    let f = File::open(archive)
        .with_context(|| format!("無法開啟封存檔: {}", archive.display()))?;
    let mut reader = BufReader::new(f);
    let index = read_index(&mut reader)?;

    let mut total_bytes = 0u64;
    for entry in &index.entries {
        let mut file_hasher = blake3::Hasher::new();
        let mut got_len = 0u64;
        for cref in &entry.chunks {
            let chunk = read_chunk(&mut reader, cref.offset)?;
            if chunk.raw_len != cref.raw_len {
                bail!("{} 的區塊長度紀錄不一致", entry.rel_path);
            }
            let decoded = decode_chunk_bytes(chunk.codec, &chunk.payload, chunk.raw_len as usize)?;
            let actual_hash = *blake3::hash(&decoded).as_bytes();
            if actual_hash != chunk.raw_blake3 {
                bail!(
                    "區塊校驗失敗：{}（偏移 {}），資料可能已毀損",
                    entry.rel_path,
                    cref.offset
                );
            }
            file_hasher.update(&decoded);
            got_len += decoded.len() as u64;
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
    let t0 = Instant::now();
    let f = File::open(archive)
        .with_context(|| format!("無法開啟封存檔: {}", archive.display()))?;
    let mut reader = BufReader::new(f);
    let index = read_index(&mut reader)?;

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

    for entry in &index.entries {
        pb.set_message(entry.rel_path.clone());
        let dest = safe_join(out_dir, &entry.rel_path)?;
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out_f = BufWriter::new(File::create(&dest)?);
        let mut file_hasher = blake3::Hasher::new();

        for cref in &entry.chunks {
            let chunk = read_chunk(&mut reader, cref.offset)?;
            let decoded = decode_chunk_bytes(chunk.codec, &chunk.payload, chunk.raw_len as usize)?;
            let actual_hash = *blake3::hash(&decoded).as_bytes();
            if actual_hash != chunk.raw_blake3 {
                bail!("區塊校驗失敗：{}（偏移 {}）", entry.rel_path, cref.offset);
            }
            out_f.write_all(&decoded)?;
            file_hasher.update(&decoded);
            pb.inc(decoded.len() as u64);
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
    let (repaired_shards, main_len) = recovery::repair_file(damaged, repaired)?;
    let (files, _bytes, _secs) = verify_archive(repaired)?;
    Ok((repaired_shards, main_len, files))
}
