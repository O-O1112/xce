use std::ops::Range;
use std::sync::OnceLock;

/// FastCDC 分塊邊界（純 Rust，全平台決定性一致）。
pub const MIN_CHUNK: usize = 256 * 1024; // 256 KiB
pub const AVG_CHUNK: usize = 1024 * 1024; // 1 MiB
pub const MAX_CHUNK: usize = 4 * 1024 * 1024; // 4 MiB

// 雙層遮罩（Normalized FastCDC）：
// MASK_S 含 19 個高位元 1（期望間距 512 KiB），MASK_L 含 16 個高位元 1（期望間距 64 KiB）。
// 搭配 MIN_CHUNK=256 KiB、AVG_CHUNK=1 MiB，使切點完全由內容決定且對前綴位移具強對齊性。
const MASK_S: u64 = 0xFFFF_E000_0000_0000;
const MASK_L: u64 = 0xFFFF_0000_0000_0000;

fn gear_table() -> &'static [u64; 256] {
    static TABLE: OnceLock<[u64; 256]> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut t = [0u64; 256];
        let mut state: u64 = 0x517C_C1B7_2722_0A95;
        for slot in &mut t {
            state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = state;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            *slot = z ^ (z >> 31);
        }
        t
    })
}

/// 尋找從 `data[0..]` 開始的下一個 FastCDC 切點位置（不含尾端空區塊）。
fn next_cut_point(data: &[u8], table: &[u64; 256]) -> usize {
    let n = data.len();
    if n <= MIN_CHUNK {
        return n;
    }
    let normal_end = AVG_CHUNK.min(n);
    let max_end = MAX_CHUNK.min(n);

    let mut fp: u64 = 0;
    // 預熱 64 bytes 滾動視窗，確保在 MIN_CHUNK 檢查高位元時已與起始位置無關
    let warm_start = MIN_CHUNK.saturating_sub(64);
    for &b in &data[warm_start..MIN_CHUNK] {
        fp = (fp << 1).wrapping_add(table[b as usize]);
    }
    let mut i = MIN_CHUNK;
    while i < normal_end {
        fp = (fp << 1).wrapping_add(table[data[i] as usize]);
        if (fp & MASK_S) == 0 {
            return i + 1;
        }
        i += 1;
    }
    while i < max_end {
        fp = (fp << 1).wrapping_add(table[data[i] as usize]);
        if (fp & MASK_L) == 0 {
            return i + 1;
        }
        i += 1;
    }
    max_end
}

/// 將位元組切片依內容定義（FastCDC）切分為決定性區塊範圍。
pub fn split_ranges(data: &[u8]) -> Vec<Range<usize>> {
    let table = gear_table();
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos < data.len() {
        let len = next_cut_point(&data[pos..], table);
        out.push(pos..pos + len);
        pos += len;
    }
    out
}
