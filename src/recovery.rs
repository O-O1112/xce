use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

use anyhow::{bail, Context, Result};
use reed_solomon_erasure::galois_8::ReedSolomon;

use crate::constants::REC_MAGIC;

pub const REC_FOOTER_LEN: u64 = 36;
const DATA_SHARDS: usize = 16;

#[derive(Debug, Clone)]
pub struct RecoveryMeta {
    pub main_len: u64,
    pub shard_size: u64,
    pub data_shards: u16,
    pub parity_shards: u16,
    pub num_stripes: u32,
}

fn meta_digest8(m: &RecoveryMeta) -> [u8; 8] {
    let mut h = blake3::Hasher::new();
    h.update(&m.main_len.to_le_bytes());
    h.update(&m.shard_size.to_le_bytes());
    h.update(&m.data_shards.to_le_bytes());
    h.update(&m.parity_shards.to_le_bytes());
    h.update(&m.num_stripes.to_le_bytes());
    let full = h.finalize();
    let mut out = [0u8; 8];
    out.copy_from_slice(&full.as_bytes()[..8]);
    out
}

/// 檢查檔案尾端是否含有 `REC!` 恢復記錄區；若有則回傳驗證後的 RecoveryMeta。
pub fn try_read_recovery_meta<R: Read + Seek>(r: &mut R) -> Result<Option<RecoveryMeta>> {
    let file_len = r.seek(SeekFrom::End(0))?;
    if file_len < REC_FOOTER_LEN + 8 {
        return Ok(None);
    }
    r.seek(SeekFrom::End(-(REC_FOOTER_LEN as i64)))?;
    let mut buf = [0u8; REC_FOOTER_LEN as usize];
    r.read_exact(&mut buf)?;

    if &buf[32..36] != REC_MAGIC {
        return Ok(None);
    }

    let meta = RecoveryMeta {
        main_len: u64::from_le_bytes(buf[0..8].try_into()?),
        shard_size: u64::from_le_bytes(buf[8..16].try_into()?),
        data_shards: u16::from_le_bytes(buf[16..18].try_into()?),
        parity_shards: u16::from_le_bytes(buf[18..20].try_into()?),
        num_stripes: u32::from_le_bytes(buf[20..24].try_into()?),
    };
    let expected = meta_digest8(&meta);
    if buf[24..32] != expected {
        bail!("恢復記錄 Footer 校驗失敗，尾端 metadata 已嚴重損壞");
    }
    if meta.data_shards == 0 || meta.parity_shards == 0 || meta.shard_size == 0 {
        bail!("恢復記錄參數無效");
    }
    Ok(Some(meta))
}

/// 在已寫好的主封存檔尾端附加純 Rust Reed-Solomon 恢復記錄（GF(2^8)）。
pub fn append_recovery_section(archive_path: &Path, recovery_percent: u8) -> Result<RecoveryMeta> {
    if recovery_percent == 0 || recovery_percent > 50 {
        bail!("--recovery 百分比必須介於 1 到 50 之間");
    }

    let main_len = std::fs::metadata(archive_path)?.len();
    if main_len == 0 {
        bail!("無法對空檔案產生恢復記錄");
    }

    let parity_shards = (((DATA_SHARDS as u32) * (recovery_percent as u32) + 99) / 100)
        .clamp(1, 32) as usize;
    let rs = ReedSolomon::new(DATA_SHARDS, parity_shards)
        .context("初始化 Reed-Solomon 編碼器失敗")?;

    // 讓 shard_size 落在合理範圍（小檔動態縮放、大檔最大 256 KiB 且 64B 對齊）
    let raw_target = (main_len as usize).div_ceil(DATA_SHARDS);
    let shard_size = if raw_target <= 262_144 {
        raw_target.max(1)
    } else {
        262_144
    };
    let stripe_data_bytes = DATA_SHARDS * shard_size;
    let num_stripes = (main_len as usize).div_ceil(stripe_data_bytes);

    let meta = RecoveryMeta {
        main_len,
        shard_size: shard_size as u64,
        data_shards: DATA_SHARDS as u16,
        parity_shards: parity_shards as u16,
        num_stripes: num_stripes as u32,
    };

    // 讀取主檔並寫入恢復區
    let src_f = File::open(archive_path)?;
    let mut reader = BufReader::new(src_f);
    let mut stripe_data = vec![vec![0u8; shard_size]; DATA_SHARDS];
    let mut parity_buf = vec![vec![0u8; shard_size]; parity_shards];
    let mut rec_bytes = Vec::new();

    for _ in 0..num_stripes {
        for s in &mut stripe_data {
            s.fill(0);
            let mut got = 0usize;
            while got < shard_size {
                let n = reader.read(&mut s[got..])?;
                if n == 0 {
                    break;
                }
                got += n;
            }
        }
        for p in &mut parity_buf {
            p.fill(0);
        }

        let data_refs: Vec<&[u8]> = stripe_data.iter().map(|v| v.as_slice()).collect();
        let mut parity_refs: Vec<&mut [u8]> = parity_buf.iter_mut().map(|v| v.as_mut_slice()).collect();
        rs.encode_sep(&data_refs, &mut parity_refs)
            .context("Reed-Solomon 編碼失敗")?;

        for s in &stripe_data {
            rec_bytes.extend_from_slice(blake3::hash(s).as_bytes());
        }
        for p in &parity_buf {
            rec_bytes.extend_from_slice(blake3::hash(p).as_bytes());
        }
        for p in &parity_buf {
            rec_bytes.extend_from_slice(p);
        }
    }
    drop(reader);

    let mut out_f = BufWriter::new(
        File::options()
            .append(true)
            .open(archive_path)
            .context("開啟封存檔以附加恢復記錄失敗")?,
    );
    out_f.write_all(&rec_bytes)?;
    out_f.write_all(&meta.main_len.to_le_bytes())?;
    out_f.write_all(&meta.shard_size.to_le_bytes())?;
    out_f.write_all(&meta.data_shards.to_le_bytes())?;
    out_f.write_all(&meta.parity_shards.to_le_bytes())?;
    out_f.write_all(&meta.num_stripes.to_le_bytes())?;
    out_f.write_all(&meta_digest8(&meta))?;
    out_f.write_all(REC_MAGIC)?;
    out_f.flush()?;

    Ok(meta)
}

/// 透過尾端 Reed-Solomon 恢復記錄修復損壞的 `.xce` 封存檔。
/// 回傳 `(修復的 shard 數, 修復後主檔大小)`。
pub fn repair_file(damaged_path: &Path, repaired_path: &Path) -> Result<(usize, u64)> {
    let mut f = File::open(damaged_path)
        .with_context(|| format!("無法開啟損壞封存檔: {}", damaged_path.display()))?;
    let meta = try_read_recovery_meta(&mut f)?
        .context("此封存檔未包含 REC! 恢復記錄，無法執行 Reed-Solomon 修復")?;

    let ds = meta.data_shards as usize;
    let ps = meta.parity_shards as usize;
    let ss = meta.shard_size as usize;
    let stripes = meta.num_stripes as usize;

    let rs = ReedSolomon::new(ds, ps).context("初始化 Reed-Solomon 解碼器失敗")?;
    let rec_start = meta.main_len;
    let per_stripe_rec = (ds + ps) * 32 + ps * ss;

    if let Some(parent) = repaired_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let mut out = BufWriter::new(File::create(repaired_path)?);
    let mut remaining = meta.main_len as usize;
    let mut repaired_shards_total = 0usize;

    for stripe_idx in 0..stripes {
        // 讀取資料 shard（未滿尾端以 0 補齊）
        f.seek(SeekFrom::Start((stripe_idx * ds * ss) as u64))?;
        let mut shards: Vec<Option<Vec<u8>>> = Vec::with_capacity(ds + ps);
        for _ in 0..ds {
            let mut s = vec![0u8; ss];
            let read_limit = remaining.min(ss);
            if read_limit > 0 {
                let mut got = 0usize;
                while got < read_limit {
                    let n = f.read(&mut s[got..read_limit])?;
                    if n == 0 {
                        break;
                    }
                    got += n;
                }
                remaining = remaining.saturating_sub(read_limit);
            }
            shards.push(Some(s));
        }

        // 讀取該 stripe 的 hash 表與 parity shards
        let rec_off = rec_start + (stripe_idx * per_stripe_rec) as u64;
        f.seek(SeekFrom::Start(rec_off))?;
        let mut expected_hashes = vec![[0u8; 32]; ds + ps];
        for h in &mut expected_hashes {
            f.read_exact(h)?;
        }
        for _ in 0..ps {
            let mut p = vec![0u8; ss];
            f.read_exact(&mut p)?;
            shards.push(Some(p));
        }

        // 以 BLAKE3 精準標記所有損壞 shard 為 Erasure (None)
        let mut erased = 0usize;
        for (idx, slot) in shards.iter_mut().enumerate() {
            let actual = *blake3::hash(slot.as_ref().unwrap()).as_bytes();
            if actual != expected_hashes[idx] {
                *slot = None;
                erased += 1;
            }
        }

        if erased > ps {
            bail!(
                "第 {stripe_idx} 個條帶損壞了 {erased} 個 shard，超過 parity 上限 {ps}，無法完全修復"
            );
        }
        if erased > 0 {
            rs.reconstruct(&mut shards)
                .with_context(|| format!("第 {stripe_idx} 個條帶 RS 重建失敗"))?;
            repaired_shards_total += erased;
        }

        // 寫回修復後的資料區（最後一條帶精確裁切回 main_len）
        let write_target = (meta.main_len as usize)
            .saturating_sub(stripe_idx * ds * ss)
            .min(ds * ss);
        let mut left = write_target;
        for s in shards.iter().take(ds) {
            if left == 0 {
                break;
            }
            let data = s.as_ref().unwrap();
            let take = left.min(ss);
            out.write_all(&data[..take])?;
            left -= take;
        }
    }
    out.flush()?;
    Ok((repaired_shards_total, meta.main_len))
}
