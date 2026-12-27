use std::sync::OnceLock;

use anyhow::{bail, Result};

// 真正的 PAQ8 / CMix 核心三件套（純 Rust、全整數零浮點、固定安全 RAM 上限 ~67 MiB）：
// 1. 256-state (n0, n1) 位元歷史狀態機（每槽僅 1 byte，相同記憶體容納 2× 上下文）+ StateMap
// 2. 12 模型（O0/O1/O2/O3/O4/O5/O6/O8/O12 + Gap2/Gap3 + 4 槽位 16 MiB Match）
// 3. 128 組自適應整數 Logistic Mixer + 雙層線性內插 APM（Adaptive Probability Map）

const HASH2_SIZE: usize = 1 << 19; // 512 KiB
const HASH3_SIZE: usize = 1 << 21; // 2 MiB
const HASH4_SIZE: usize = 1 << 22; // 4 MiB
const HASH5_SIZE: usize = 1 << 22; // 4 MiB
const HASH6_SIZE: usize = 1 << 23; // 8 MiB
const HASH8_SIZE: usize = 1 << 23; // 8 MiB
const HASH12_SIZE: usize = 1 << 23; // 8 MiB

const RING_SIZE: usize = 1 << 24; // 16 MiB 歷史環形視窗
const RING_MASK: usize = RING_SIZE - 1;
const MATCH_BUCKETS: usize = 1 << 20; // 1M buckets × 4 slots × 4B = 16 MiB
const MATCH_SLOTS: usize = 4;
const NUM_MODELS: usize = 12;

// 32-bit Witten-Neal-Cleary Arithmetic Coder 常數（具完整 E3 處理，零溢位／零下溢）。
const HALF: u64 = 0x8000_0000;
const QUARTER: u64 = 0x4000_0000;
const THREE_Q: u64 = 0xC000_0000;
const TOP: u64 = 0xFFFF_FFFF;

struct BitWriter {
    buf: Vec<u8>,
    cur: u8,
    bits: u8,
}

impl BitWriter {
    fn new(cap: usize) -> Self {
        Self {
            buf: Vec::with_capacity(cap),
            cur: 0,
            bits: 0,
        }
    }

    #[inline]
    fn write_bit(&mut self, b: u8) {
        self.cur = (self.cur << 1) | (b & 1);
        self.bits += 1;
        if self.bits == 8 {
            self.buf.push(self.cur);
            self.cur = 0;
            self.bits = 0;
        }
    }

    fn finish(mut self) -> Vec<u8> {
        if self.bits > 0 {
            self.cur <<= 8 - self.bits;
            self.buf.push(self.cur);
        }
        self.buf
    }
}

struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
    cur: u8,
    bits_left: u8,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            cur: 0,
            bits_left: 0,
        }
    }

    #[inline]
    fn read_bit(&mut self) -> u64 {
        if self.bits_left == 0 {
            self.cur = if self.pos < self.data.len() {
                let b = self.data[self.pos];
                self.pos += 1;
                b
            } else {
                0
            };
            self.bits_left = 8;
        }
        self.bits_left -= 1;
        u64::from((self.cur >> self.bits_left) & 1)
    }
}

struct ArithEncoder {
    low: u64,
    high: u64,
    pending: u64,
    out: BitWriter,
}

impl ArithEncoder {
    fn new(cap: usize) -> Self {
        Self {
            low: 0,
            high: TOP,
            pending: 0,
            out: BitWriter::new(cap),
        }
    }

    #[inline]
    fn emit_bit_plus_pending(&mut self, bit: u8) {
        self.out.write_bit(bit);
        let opp = bit ^ 1;
        while self.pending > 0 {
            self.out.write_bit(opp);
            self.pending -= 1;
        }
    }

    #[inline]
    fn encode(&mut self, bit: u8, p1: u16) {
        let p = u64::from(p1.clamp(1, 4095));
        let range = self.high - self.low + 1;
        let split = self.low + ((range * p) >> 12);
        if bit == 1 {
            self.high = split.saturating_sub(1).max(self.low);
        } else {
            self.low = split.min(self.high);
        }

        loop {
            if self.high < HALF {
                self.emit_bit_plus_pending(0);
            } else if self.low >= HALF {
                self.emit_bit_plus_pending(1);
                self.low -= HALF;
                self.high -= HALF;
            } else if self.low >= QUARTER && self.high < THREE_Q {
                self.pending += 1;
                self.low -= QUARTER;
                self.high -= QUARTER;
            } else {
                break;
            }
            self.low <<= 1;
            self.high = (self.high << 1) | 1;
        }
    }

    fn finish(mut self) -> Vec<u8> {
        self.pending += 1;
        if self.low < QUARTER {
            self.emit_bit_plus_pending(0);
        } else {
            self.emit_bit_plus_pending(1);
        }
        self.out.finish()
    }
}

struct ArithDecoder<'a> {
    low: u64,
    high: u64,
    value: u64,
    inp: BitReader<'a>,
}

impl<'a> ArithDecoder<'a> {
    fn new(data: &'a [u8]) -> Self {
        let mut inp = BitReader::new(data);
        let mut value = 0u64;
        for _ in 0..32 {
            value = (value << 1) | inp.read_bit();
        }
        Self {
            low: 0,
            high: TOP,
            value,
            inp,
        }
    }

    #[inline]
    fn decode(&mut self, p1: u16) -> u8 {
        let p = u64::from(p1.clamp(1, 4095));
        let range = self.high - self.low + 1;
        let split = self.low + ((range * p) >> 12);
        let bit = if self.value < split {
            self.high = split.saturating_sub(1).max(self.low);
            1u8
        } else {
            self.low = split.min(self.high);
            0u8
        };

        loop {
            if self.high < HALF {
                // nothing
            } else if self.low >= HALF {
                self.value -= HALF;
                self.low -= HALF;
                self.high -= HALF;
            } else if self.low >= QUARTER && self.high < THREE_Q {
                self.value -= QUARTER;
                self.low -= QUARTER;
                self.high -= QUARTER;
            } else {
                break;
            }
            self.low <<= 1;
            self.high = (self.high << 1) | 1;
            self.value = (self.value << 1) | self.inp.read_bit();
        }
        bit
    }
}

/// 純整數決定性 Logit/Sigmoid 與學習率倒數表（零浮點 libm，全平台 100% 一致）。
struct LutTables {
    stretch: [i16; 4096],
    squash: [u16; 4096],
    dt: [i32; 1024], // 1024 / (n + 2) 定點更新係數
}

fn luts() -> &'static LutTables {
    static TABLES: OnceLock<LutTables> = OnceLock::new();
    TABLES.get_or_init(|| {
        // 真正的 sigmoid(x / 512) 整數平滑曲線：
        // x = 0 -> 2048 (50%)；x = +512 -> ~2994 (73.1%)；x = +1024 -> ~3608 (88.1%)
        // 使用 Padé 級數逼近 e^(-x)（純整數零浮點），避免 logit 過度飽和。
        let mut squash = [2048u16; 4096];
        for (i, slot) in squash.iter_mut().enumerate() {
            let x = (i as i64) - 2048; // [-2048, 2047]
            let t = x.abs(); // 對應 x / 512 ∈ [0, 4.0)
            // exp(+t/512) ≈ 1 + u + u^2/2 + u^3/6 + u^4/24（以 Q12 = 4096 計算，保證平滑單調）
            let u = t * 8; // t / 512 in Q12 (0..32768)
            // 分半縮放防止高次項溢位：u = 8 * (u/8)，exp(u) = exp(u/8)^8
            let v = u >> 3; // ∈ [0, 4096) (<= 1.0)
            let v2 = (v * v) >> 12;
            let v3 = (v2 * v) >> 12;
            let v4 = (v3 * v) >> 12;
            let mut e = 4096 + v + (v2 >> 1) + (v3 / 6) + (v4 / 24);
            // 平方 3 次得到 exp(t/512)（以 Q12 表示，限制範圍避免 u128 需求）
            for _ in 0..3 {
                e = ((e * e) >> 12).min(1 << 24);
            }
            // sigmoid(t) = e / (e + 4096)
            let p_pos = (e * 4096) / (e + 4096);
            let p = if x >= 0 { p_pos } else { 4096 - p_pos };
            *slot = p.clamp(1, 4095) as u16;
        }

        let mut stretch = [0i16; 4096];
        let mut q = 0usize;
        for (p, slot) in stretch.iter_mut().enumerate() {
            while q < 4095 && squash[q] < (p as u16) {
                q += 1;
            }
            *slot = (q as i16) - 2048;
        }

        let mut dt = [0i32; 1024];
        for (i, slot) in dt.iter_mut().enumerate() {
            *slot = 16_384 / ((i as i32) + 2);
        }

        LutTables {
            stretch,
            squash,
            dt,
        }
    })
}

/// 經典 PAQ 256-state (n0, n1) 位元歷史狀態轉移（高 4 bit = n1、低 4 bit = n0，具自動折扣適應）。
#[inline]
fn next_state(state: u8, bit: u8) -> u8 {
    let mut n0 = state & 0x0F;
    let mut n1 = state >> 4;
    if bit == 0 {
        if n0 < 15 {
            n0 += 1;
        }
        // 當連續出現 0 時，對舊有 1 計數執行 PAQ 折扣，快速適應區段轉折
        if n1 > 1 {
            n1 = (n1 + 1) >> 1;
        } else if n0 >= 4 && n1 == 1 {
            n1 = 0;
        }
    } else {
        if n1 < 15 {
            n1 += 1;
        }
        if n0 > 1 {
            n0 = (n0 + 1) >> 1;
        } else if n1 >= 4 && n0 == 1 {
            n0 = 0;
        }
    }
    (n1 << 4) | n0
}

/// PAQ StateMap：22-bit 機率 + 10-bit 觀測計數，比固定 EMA 精準得多。
struct StateMap {
    t: Vec<u32>,
}

impl StateMap {
    fn new(size: usize) -> Self {
        // 初始皆為 50% (1 << 31) 且計數 = 0
        Self {
            t: vec![1u32 << 31; size],
        }
    }

    /// 對於 256-state `(n0, n1)` 使用 Laplace 先驗初始化。
    fn new_bayesian_256() -> Self {
        let mut t = vec![0u32; 256];
        for (s, slot) in t.iter_mut().enumerate() {
            let n0 = (s & 0x0F) as u32;
            let n1 = (s >> 4) as u32;
            let p12 = ((n1 * 2 + 1) * 4096) / ((n0 + n1) * 2 + 2);
            *slot = (p12.clamp(1, 4095) << 20) | 0;
        }
        Self { t }
    }

    #[inline]
    fn prob(&self, idx: usize) -> u16 {
        (self.t[idx] >> 20).clamp(1, 4095) as u16
    }

    #[inline]
    fn update(&mut self, idx: usize, bit: u8, limit: u32) {
        let entry = self.t[idx];
        let mut p = (entry >> 20) as i32; // 12-bit (1..=4095)
        let mut n = entry & 0x03FF; // 0..=1023
        if n < limit {
            n += 1;
        }
        let target = if bit == 1 { 4095i32 } else { 0i32 };
        let err = target - p;
        let k = luts().dt[n.min(1023) as usize]; // 16384 / (n + 2)
        p = (p + ((err * k) >> 14)).clamp(1, 4095);
        self.t[idx] = ((p as u32) << 20) | n;
    }
}

/// 經典 PAQ APM（Adaptive Probability Map）：對 logit 區間做 33 階線性內插二段校準。
struct Apm {
    t: Vec<u16>, // contexts * 33, 12-bit prob
    last_idx: usize,
    last_frac: u32, // 0..=127
}

impl Apm {
    fn new(contexts: usize) -> Self {
        let lut = luts();
        let mut t = vec![2048u16; contexts * 33];
        for c in 0..contexts {
            let base = c * 33;
            for i in 0..33 {
                // 均勻對應 logit [-2048, +2048]
                let s_idx = (i * 128).min(4095);
                t[base + i] = lut.squash[s_idx];
            }
        }
        Self {
            t,
            last_idx: 0,
            last_frac: 0,
        }
    }

    #[inline]
    fn map(&mut self, ctx: usize, p_in: u16) -> u16 {
        let lut = luts();
        let logit = (lut.stretch[p_in.clamp(1, 4095) as usize] as i32 + 2048).clamp(0, 4095) as u32;
        let bin = (logit >> 7).min(31) as usize; // 0..=31
        let frac = logit & 127;
        let idx = ctx * 33 + bin;
        self.last_idx = idx;
        self.last_frac = frac;

        let p0 = u32::from(self.t[idx]);
        let p1 = u32::from(self.t[idx + 1]);
        ((p0 * (128 - frac) + p1 * frac) >> 7).clamp(1, 4095) as u16
    }

    #[inline]
    fn update(&mut self, bit: u8, rate: i32) {
        let target = if bit == 1 { 4095i32 } else { 1i32 };
        let i = self.last_idx;
        let a = i32::from(self.t[i]);
        let b = i32::from(self.t[i + 1]);
        self.t[i] = (a + ((target - a) >> rate)).clamp(1, 4095) as u16;
        self.t[i + 1] = (b + ((target - b) >> rate)).clamp(1, 4095) as u16;
    }
}

#[inline]
fn hash_ctx(h: u64, mask: usize) -> usize {
    let mut x = h.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    x ^= x >> 30;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= x >> 27;
    (x as usize) & mask
}

struct CmState {
    o0: [u8; 256],
    o1: Vec<u8>,
    o2: Vec<u8>,
    o3: Vec<u8>,
    o4: Vec<u8>,
    o5: Vec<u8>,
    o6: Vec<u8>,
    o8: Vec<u8>,
    o12: Vec<u8>,
    gap2: Vec<u8>,
    gap3: Vec<u8>,
    // 11 個 Context 模型的獨立 PAQ StateMap
    smaps: [StateMap; 11],
    // 4 槽位 16 MiB Match 模型 + 獨立自適應信心表
    ring: Vec<u8>,
    match_ht: Vec<u32>, // MATCH_BUCKETS * MATCH_SLOTS
    match_map: StateMap,
    pos: usize,
    match_pos: usize,
    match_len: usize,
    last_match_idx: usize,
    // 最近 12 bytes 歷史
    hist: [u8; 12],
    // 128 組自適應整數 Logistic Mixer 權重
    weights: [[i32; NUM_MODELS]; 128],
    // 雙層 APM 校準級聯
    apm1: Apm,
    apm2: Apm,
    // 預測快取
    last_logits: [i32; NUM_MODELS],
    last_slots: [usize; 11],
    last_states: [u8; 11],
    last_mix_idx: usize,
    last_p_mix: i32,
}

impl CmState {
    fn new() -> Self {
        Self {
            o0: [0u8; 256],
            o1: vec![0u8; 65_536],
            o2: vec![0u8; HASH2_SIZE],
            o3: vec![0u8; HASH3_SIZE],
            o4: vec![0u8; HASH4_SIZE],
            o5: vec![0u8; HASH5_SIZE],
            o6: vec![0u8; HASH6_SIZE],
            o8: vec![0u8; HASH8_SIZE],
            o12: vec![0u8; HASH12_SIZE],
            gap2: vec![0u8; 65_536],
            gap3: vec![0u8; 65_536],
            smaps: [
                StateMap::new_bayesian_256(),
                StateMap::new_bayesian_256(),
                StateMap::new_bayesian_256(),
                StateMap::new_bayesian_256(),
                StateMap::new_bayesian_256(),
                StateMap::new_bayesian_256(),
                StateMap::new_bayesian_256(),
                StateMap::new_bayesian_256(),
                StateMap::new_bayesian_256(),
                StateMap::new_bayesian_256(),
                StateMap::new_bayesian_256(),
            ],
            ring: vec![0u8; RING_SIZE],
            match_ht: vec![0u32; MATCH_BUCKETS * MATCH_SLOTS],
            match_map: StateMap::new(16 * 8 * 2), // len_bucket(8) * bit_pos(8) * exp_bit(2) * 2
            pos: 0,
            match_pos: 0,
            match_len: 0,
            last_match_idx: 0,
            hist: [0u8; 12],
            // 初始權重總和約 16,384 (1.0× in Q14)，避免初期預測過度自信導致交叉熵爆炸
            weights: [[256, 768, 1280, 1792, 2048, 2048, 1792, 1280, 1024, 512, 512, 3072]; 128],
            apm1: Apm::new(64),
            apm2: Apm::new(256),
            last_logits: [0; NUM_MODELS],
            last_slots: [0; 11],
            last_states: [0; 11],
            last_mix_idx: 0,
            last_p_mix: 2048,
        }
    }

    #[inline]
    fn match_prediction(&mut self, c0: u8, bit_pos: u8) -> u16 {
        if self.match_len == 0 {
            self.last_match_idx = 0;
            return 2048;
        }
        let expected = self.ring[self.match_pos & RING_MASK];
        let shift = 8 - bit_pos;
        if bit_pos > 0 && ((expected >> shift) != (c0 & ((1u8 << bit_pos) - 1))) {
            self.last_match_idx = 0;
            return 2048;
        }
        let exp_bit = ((expected >> (7 - bit_pos)) & 1) as usize;
        let len_b = match self.match_len {
            1 => 0usize,
            2 => 1,
            3 => 2,
            4 => 3,
            5..=7 => 4,
            8..=15 => 5,
            16..=31 => 6,
            _ => 7,
        };
        let idx = (len_b << 4) | ((bit_pos as usize) << 1) | exp_bit;
        self.last_match_idx = idx + 1;
        let p = self.match_map.prob(idx);
        // 若剛初始化（接近 50%），給予合理強先驗避免前期浪費
        if (self.match_map.t[idx] & 0x03FF) < 2 {
            let prior = match len_b {
                0 => 2560u16,
                1 => 3072,
                2 => 3456,
                3 => 3712,
                4 => 3872,
                5 => 3968,
                6 => 4032,
                _ => 4064,
            };
            if exp_bit == 1 {
                prior
            } else {
                4096 - prior
            }
        } else {
            p
        }
    }

    #[inline]
    fn predict(&mut self, c0: u8, bit_pos: u8) -> u16 {
        let lut = luts();
        let h = &self.hist;
        let i0 = c0 as usize;
        let i1 = ((h[0] as usize) << 8) | i0;
        let ig2 = ((h[1] as usize) << 8) | i0;
        let ig3 = ((h[2] as usize) << 8) | i0;

        let k2 = (u64::from(h[1]) << 16) | (u64::from(h[0]) << 8) | u64::from(c0);
        let k3 = (k2 << 8) | u64::from(h[2]);
        let k4 = (k3 << 8) | u64::from(h[3]);
        let k5 = k4.rotate_left(11) ^ (u64::from(h[4]) << 7);
        let k6 = (k4 << 16) | (u64::from(h[4]) << 8) | u64::from(h[5]);
        let k8 = k6
            .rotate_left(17)
            .wrapping_add((u64::from(h[6]) << 8) | u64::from(h[7]));
        let k12 = k8
            .rotate_left(13)
            .wrapping_mul(0x9E37_79B1)
            .wrapping_add(
                (u64::from(h[8]) << 24)
                    | (u64::from(h[9]) << 16)
                    | (u64::from(h[10]) << 8)
                    | u64::from(h[11]),
            );

        let i2 = hash_ctx(k2, HASH2_SIZE - 1);
        let i3 = hash_ctx(k3, HASH3_SIZE - 1);
        let i4 = hash_ctx(k4, HASH4_SIZE - 1);
        let i5 = hash_ctx(k5, HASH5_SIZE - 1);
        let i6 = hash_ctx(k6, HASH6_SIZE - 1);
        let i8 = hash_ctx(k8, HASH8_SIZE - 1);
        let i12 = hash_ctx(k12, HASH12_SIZE - 1);

        let st = [
            self.o0[i0],
            self.o1[i1],
            self.o2[i2],
            self.o3[i3],
            self.o4[i4],
            self.o5[i5],
            self.o6[i6],
            self.o8[i8],
            self.o12[i12],
            self.gap2[ig2],
            self.gap3[ig3],
        ];

        let mut logits = [0i32; NUM_MODELS];
        let h0 = h[0];
        for m in 0..11 {
            let p = self.smaps[m].prob(st[m] as usize);
            logits[m] = lut.stretch[p as usize] as i32;
        }
        let pm = self.match_prediction(c0, bit_pos);
        logits[11] = lut.stretch[pm as usize] as i32;

        let mix_idx = (((h0 >> 4) as usize) << 3) | (bit_pos as usize);
        let w = &self.weights[mix_idx];
        let mut sum: i64 = 0;
        for k in 0..NUM_MODELS {
            sum += i64::from(w[k]) * i64::from(logits[k]);
        }
        let s_idx = ((sum >> 14) + 2048).clamp(0, 4095) as usize;
        let p_mix = lut.squash[s_idx];

        // 雙層 APM 校準級聯
        let apm1_ctx = (((h0 >> 5) as usize) << 3) | (bit_pos as usize);
        let p_a1 = self.apm1.map(apm1_ctx, p_mix);
        let match_active = usize::from(self.last_match_idx > 0);
        let apm2_ctx = ((((h0 >> 4) as usize) << 4) | ((bit_pos as usize) << 1) | match_active) & 255;
        let p_a2 = self.apm2.map(apm2_ctx, p_a1);

        let p_final = ((u32::from(p_mix) + u32::from(p_a1) + u32::from(p_a2) * 2) >> 2)
            .clamp(1, 4095) as u16;

        self.last_logits = logits;
        self.last_slots = [i0, i1, i2, i3, i4, i5, i6, i8, i12, ig2, ig3];
        self.last_states = st;
        self.last_mix_idx = mix_idx;
        self.last_p_mix = p_mix as i32;

        p_final
    }

    #[inline]
    fn update_bit(&mut self, bit: u8) {
        let sl = self.last_slots;
        let st = self.last_states;

        for m in 0..11 {
            self.smaps[m].update(st[m] as usize, bit, 1023);
        }
        self.o0[sl[0]] = next_state(st[0], bit);
        self.o1[sl[1]] = next_state(st[1], bit);
        self.o2[sl[2]] = next_state(st[2], bit);
        self.o3[sl[3]] = next_state(st[3], bit);
        self.o4[sl[4]] = next_state(st[4], bit);
        self.o5[sl[5]] = next_state(st[5], bit);
        self.o6[sl[6]] = next_state(st[6], bit);
        self.o8[sl[7]] = next_state(st[7], bit);
        self.o12[sl[8]] = next_state(st[8], bit);
        self.gap2[sl[9]] = next_state(st[9], bit);
        self.gap3[sl[10]] = next_state(st[10], bit);

        if self.last_match_idx > 0 {
            self.match_map.update(self.last_match_idx - 1, bit, 255);
        }

        self.apm1.update(bit, 6);
        self.apm2.update(bit, 5);

        // Logistic Mixer 溫和穩健梯度更新（Q14 權重，防震盪）
        let target = if bit == 1 { 4095i32 } else { 0i32 };
        let err = i64::from(target - self.last_p_mix);
        let w = &mut self.weights[self.last_mix_idx];
        for k in 0..NUM_MODELS {
            let step = (err * i64::from(self.last_logits[k])) >> 18;
            w[k] = (w[k] + step as i32).clamp(-32_768, 32_768);
        }
    }

    #[inline]
    fn update_byte(&mut self, byte: u8) {
        if self.match_len > 0 {
            if self.ring[self.match_pos & RING_MASK] == byte {
                self.match_pos = self.match_pos.wrapping_add(1);
                self.match_len = self.match_len.saturating_add(1).min(255);
            } else {
                self.match_len = 0;
            }
        }

        let cur_pos = self.pos;
        self.ring[cur_pos & RING_MASK] = byte;
        self.pos = cur_pos.wrapping_add(1);

        // 更新最近 12 bytes 歷史
        for k in (1..12).rev() {
            self.hist[k] = self.hist[k - 1];
        }
        self.hist[0] = byte;

        if self.pos >= 4 {
            let h4 = (u64::from(self.hist[0]) << 24)
                | (u64::from(self.hist[1]) << 16)
                | (u64::from(self.hist[2]) << 8)
                | u64::from(self.hist[3]);
            let base = hash_ctx(h4, MATCH_BUCKETS - 1) * MATCH_SLOTS;

            // 若目前未在 Match 中，掃描 4 個歷史候選槽位挑選「最長吻合」
            if self.match_len == 0 {
                let mut best_len = 0usize;
                let mut best_p = 0usize;
                for s in 0..MATCH_SLOTS {
                    let prev_pos = self.match_ht[base + s] as usize;
                    if prev_pos == 0 || self.pos.wrapping_sub(prev_pos) >= RING_SIZE {
                        continue;
                    }
                    let mut mlen = 0usize;
                    let max_check = self.pos.min(12);
                    while mlen < max_check
                        && self.ring[prev_pos.wrapping_sub(mlen + 1) & RING_MASK]
                            == self.hist[mlen]
                    {
                        mlen += 1;
                    }
                    if mlen >= 4 && mlen > best_len {
                        best_len = mlen;
                        best_p = prev_pos;
                    }
                }
                if best_len >= 4 {
                    self.match_pos = best_p;
                    self.match_len = best_len;
                }
            }

            // 以滑動槽位更新 4 候選歷史（保留最新 4 筆）
            self.match_ht[base + 3] = self.match_ht[base + 2];
            self.match_ht[base + 2] = self.match_ht[base + 1];
            self.match_ht[base + 1] = self.match_ht[base];
            self.match_ht[base] = self.pos as u32;
        }
    }
}

/// 純 Rust PAQ8 核心級 12 模型 Context Mixing 壓縮（~67 MiB RAM 上限，全整數零浮點）。
pub fn compress(data: &[u8]) -> Result<Vec<u8>> {
    let mut state = CmState::new();
    let mut enc = ArithEncoder::new(data.len() / 2 + 16);

    for &b in data {
        let mut c0: u8 = 1;
        for bit_pos in 0..8u8 {
            let p = state.predict(c0, bit_pos);
            let bit = (b >> (7 - bit_pos)) & 1;
            enc.encode(bit, p);
            state.update_bit(bit);
            c0 = (c0 << 1) | bit;
        }
        state.update_byte(b);
    }

    let coded = enc.finish();
    let mut out = Vec::with_capacity(8 + coded.len());
    out.extend_from_slice(&(data.len() as u64).to_le_bytes());
    out.extend_from_slice(&coded);
    Ok(out)
}

/// 解碼 Context Mixing 區塊，保證全平台 100% 位元級一致還原。
pub fn decompress(encoded: &[u8], expected_len: usize) -> Result<Vec<u8>> {
    if encoded.len() < 8 {
        bail!("CM 區塊長度不足");
    }
    let orig_len = u64::from_le_bytes(encoded[..8].try_into()?) as usize;
    if orig_len != expected_len {
        bail!("CM 原始長度不符（預期 {expected_len}，實際 {orig_len}）");
    }

    let mut state = CmState::new();
    let mut dec = ArithDecoder::new(&encoded[8..]);
    let mut out = Vec::with_capacity(orig_len);

    for _ in 0..orig_len {
        let mut c0: u8 = 1;
        for bit_pos in 0..8u8 {
            let p = state.predict(c0, bit_pos);
            let bit = dec.decode(p);
            state.update_bit(bit);
            c0 = (c0 << 1) | bit;
        }
        out.push(c0);
        state.update_byte(c0);
    }

    Ok(out)
}
