use crate::silk::macros::*;

pub const SILK_RESAMPLER_1_3_COEFS: [i16; 20] = [
    16102, -15162, -13, 0, 20, 26, 5, -31, -43, -4, 65, 90, 7, -157, -248, -44, 593, 1583, 2612,
    3271,
];
const RESAMPLER_DOWN_ORDER_FIR2: usize = 36;
const RESAMPLER_DOWN_BATCH_48K: usize = 480;

#[derive(Clone)]
pub struct SilkResamplerDown1_3 {
    pub ar2: [i32; 2],
    pub fir: [i32; RESAMPLER_DOWN_ORDER_FIR2],
}

impl Default for SilkResamplerDown1_3 {
    fn default() -> Self {
        Self {
            ar2: [0; 2],
            fir: [0; RESAMPLER_DOWN_ORDER_FIR2],
        }
    }
}

pub fn silk_resampler_down_1_3(
    state: &mut SilkResamplerDown1_3,
    output: &mut [i16],
    input: &[i16],
) {
    let total_in = input.len();
    const BUF_SIZE: usize = RESAMPLER_DOWN_BATCH_48K + RESAMPLER_DOWN_ORDER_FIR2;
    let a0 = SILK_RESAMPLER_1_3_COEFS[0];
    let a1 = SILK_RESAMPLER_1_3_COEFS[1];
    let fir_coefs = &SILK_RESAMPLER_1_3_COEFS[2..];

    let mut in_pos = 0usize;
    let mut out_pos = 0usize;

    while in_pos < total_in {
        let n = (total_in - in_pos).min(RESAMPLER_DOWN_BATCH_48K);

        let mut buf = [0i32; BUF_SIZE];
        buf[..RESAMPLER_DOWN_ORDER_FIR2].copy_from_slice(&state.fir);

        let buf_out = &mut buf[RESAMPLER_DOWN_ORDER_FIR2..RESAMPLER_DOWN_ORDER_FIR2 + n];
        for k in 0..n {
            let out32 = state.ar2[0].wrapping_add((input[in_pos + k] as i32) << 8);
            buf_out[k] = out32;
            let out_q10 = out32 << 2;
            state.ar2[0] = state.ar2[1].wrapping_add(silk_smulwb(out_q10, a0 as i32));
            state.ar2[1] = silk_smulwb(out_q10, a1 as i32);
        }

        let n_out = n / 3;
        for j in 0..n_out {
            let bp = j * 3;
            let mut res_q6 = 0i32;

            let mut i = 0;
            while i < 18 {
                let coef0 = fir_coefs[i] as i32;
                let sym0 = buf[bp + i].wrapping_add(buf[bp + 35 - i]);
                res_q6 = res_q6.wrapping_add(silk_smulwb(sym0, coef0));

                if i + 1 < 18 {
                    let coef1 = fir_coefs[i + 1] as i32;
                    let sym1 = buf[bp + i + 1].wrapping_add(buf[bp + 35 - i - 1]);
                    res_q6 = res_q6.wrapping_add(silk_smulwb(sym1, coef1));
                }
                i += 2;
            }

            if out_pos < output.len() {
                output[out_pos] = silk_sat16(silk_rshift_round(res_q6, 6)) as i16;
                out_pos += 1;
            }
        }

        state
            .fir
            .copy_from_slice(&buf[n..n + RESAMPLER_DOWN_ORDER_FIR2]);

        in_pos += n;
    }
}

#[derive(Clone, Default)]
pub struct SilkResamplerDown1_6 {
    pub stage1: SilkResamplerDown1_3,
    pub stage2: [i32; 2],
}

pub fn silk_resampler_down_1_6(
    state: &mut SilkResamplerDown1_6,
    output: &mut [i16],
    input: &[i16],
) {
    const BATCH_IN: usize = RESAMPLER_DOWN_BATCH_48K;
    const BATCH_MID: usize = BATCH_IN / 3;

    let mut in_pos = 0usize;
    let mut out_pos = 0usize;

    while in_pos < input.len() {
        let n_in = (input.len() - in_pos).min(BATCH_IN);
        let n_mid = n_in / 3;
        let n_out = n_mid / 2;

        let mut mid = [0i16; BATCH_MID];
        silk_resampler_down_1_3(
            &mut state.stage1,
            &mut mid[..n_mid],
            &input[in_pos..in_pos + n_in],
        );
        silk_resampler_down2(
            &mut state.stage2,
            &mut output[out_pos..out_pos + n_out],
            &mid[..n_mid],
            n_mid as i32,
        );

        in_pos += n_in;
        out_pos += n_out;
    }
}

pub const SILK_RESAMPLER_DOWN2_0: i32 = 9872;
pub const SILK_RESAMPLER_DOWN2_1: i32 = 39809 - 65536;

pub const SILK_RESAMPLER_2_3_COEFS_LQ: [i16; 6] = [-2797, -6507, 4697, 10739, 1567, 8276];

const SILK_RESAMPLER_UP2_HQ_0: [i16; 3] = [1746, 14986, (39083 - 65536) as i16];
const SILK_RESAMPLER_UP2_HQ_1: [i16; 3] = [6854, 25769, (55542 - 65536) as i16];

const SILK_RESAMPLER_FRAC_FIR_12: [[i16; 4]; 12] = [
    [189, -600, 617, 30567],
    [117, -159, -1070, 29704],
    [52, 221, -2392, 28276],
    [-4, 529, -3350, 26341],
    [-48, 758, -3956, 23973],
    [-80, 905, -4235, 21254],
    [-99, 972, -4222, 18278],
    [-107, 967, -3957, 15143],
    [-103, 896, -3487, 11950],
    [-91, 773, -2865, 8798],
    [-71, 611, -2143, 5784],
    [-46, 425, -1375, 2996],
];

const RESAMPLER_MAX_BATCH_SIZE_MS: i32 = 10;
const RESAMPLER_ORDER_FIR_12: usize = 8;

/// Contiguous 8-tap coefficients per fractional phase, `[phase][tap]`, laid out
/// exactly as the scalar interpolator consumes them:
/// `[t[ti][0..3], t[11-ti][3], t[11-ti][2], t[11-ti][1], t[11-ti][0]]`.
/// This makes the per-sample interpolation a single 8-wide dot product.
const fn build_fir12_8() -> [[i16; 8]; 12] {
    let mut o = [[0i16; 8]; 12];
    let mut ti = 0;
    while ti < 12 {
        o[ti][0] = SILK_RESAMPLER_FRAC_FIR_12[ti][0];
        o[ti][1] = SILK_RESAMPLER_FRAC_FIR_12[ti][1];
        o[ti][2] = SILK_RESAMPLER_FRAC_FIR_12[ti][2];
        o[ti][3] = SILK_RESAMPLER_FRAC_FIR_12[ti][3];
        o[ti][4] = SILK_RESAMPLER_FRAC_FIR_12[11 - ti][3];
        o[ti][5] = SILK_RESAMPLER_FRAC_FIR_12[11 - ti][2];
        o[ti][6] = SILK_RESAMPLER_FRAC_FIR_12[11 - ti][1];
        o[ti][7] = SILK_RESAMPLER_FRAC_FIR_12[11 - ti][0];
        ti += 1;
    }
    o
}
const FIR_COEFS_12_8: [[i16; 8]; 12] = build_fir12_8();

/// Bit-exact 8-tap fractional-FIR dot product: `Σ buf[bi+j] * coef[ti][j]` in
/// wrapping i32. Matches the scalar `silk_smlabb` chain exactly (i32 addition is
/// associative under wrapping, so `madd`'s pairwise sum is identical). SSE2
/// `_mm_madd_epi16` on x86, scalar elsewhere.
#[inline]
fn resampler_fir12_8(buf: &[i16], bi: usize, ti: usize, sse2: bool) -> i32 {
    let c = &FIR_COEFS_12_8[ti];
    #[cfg(not(target_arch = "x86_64"))]
    let _ = sse2;
    #[cfg(target_arch = "x86_64")]
    {
        if sse2 {
            // SAFETY: `sse2` is the caller's `crate::isa::sse2()` (read once per
            // call rather than once per output sample), matching the
            // kernel's `#[target_feature(enable = "sse2")]`. The kernel's only
            // memory requirement, `buf8.len() >= 8`, is guaranteed by the
            // bounds-checked slice `&buf[bi..bi + 8]` (exactly 8 elements, or a
            // panic); `c` is a `&[i16; 8]`.
            return unsafe { resampler_fir12_8_sse2(&buf[bi..bi + 8], c) };
        }
    }
    let mut r = 0i32;
    for j in 0..8 {
        r = r.wrapping_add((buf[bi + j] as i32) * (c[j] as i32));
    }
    r
}

/// SSE2 twin of the 8-tap fractional-FIR dot product in `resampler_fir12_8`.
///
/// # Safety
///
/// - The CPU must support SSE2 (the kernel is compiled with
///   `#[target_feature(enable = "sse2")]`; check `crate::isa::sse2()`).
/// - `buf8.len() >= 8`: the first 8 elements are read with one unaligned
///   16-byte load. (`c` is a `&[i16; 8]`, always valid for that load.)
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse2")]
unsafe fn resampler_fir12_8_sse2(buf8: &[i16], c: &[i16; 8]) -> i32 {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;
    let b = _mm_loadu_si128(buf8.as_ptr() as *const __m128i);
    let cc = _mm_loadu_si128(c.as_ptr() as *const __m128i);
    let m = _mm_madd_epi16(b, cc); // 4x i32: pairwise products summed
    // Horizontal sum the 4 lanes (i32 add is associative under wrapping).
    let t = _mm_add_epi32(m, _mm_shuffle_epi32(m, 0b01_00_11_10)); // [2,3,0,1]
    let t = _mm_add_epi32(t, _mm_shuffle_epi32(t, 0b00_00_00_01)); // + lane 1
    _mm_cvtsi128_si32(t)
}

const DELAY_MATRIX_DEC: [[i8; 6]; 3] =
    [[4, 0, 2, 0, 0, 0], [0, 9, 4, 7, 4, 4], [0, 3, 12, 7, 7, 7]];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResamplerMode {
    Copy,
    Up2HQ,
    IirFir,
    DownFir,
}

/// `SilkResampler`'s 2x-upsampled batch: 10 ms at 48 kHz plus the FIR history.
const FIR_BUF_LEN: usize = 2 * 480 + RESAMPLER_ORDER_FIR_12;

#[derive(Clone)]
pub struct SilkResampler {
    s_iir: [i32; 6],

    s_fir: [i16; RESAMPLER_ORDER_FIR_12],

    /// Batch scratch: the history copy and the upsampler write every cell a
    /// batch reads, so it is kept here instead of being zeroed per batch.
    fir_buf: [i16; FIR_BUF_LEN],

    delay_buf: [i16; 48],

    input_delay: i32,

    fs_in_khz: i32,

    fs_out_khz: i32,

    batch_size: i32,

    inv_ratio_q16: i32,

    mode: ResamplerMode,

    /// DOWN_FIR state (output rate below the SILK rate: 16->8/12, 12->8).
    down: Option<SilkDownFirResampler>,
}

impl Default for SilkResampler {
    fn default() -> Self {
        Self {
            s_iir: [0; 6],
            s_fir: [0; RESAMPLER_ORDER_FIR_12],
            fir_buf: [0; FIR_BUF_LEN],
            delay_buf: [0; 48],
            input_delay: 0,
            fs_in_khz: 0,
            fs_out_khz: 0,
            batch_size: 0,
            inv_ratio_q16: 0,
            mode: ResamplerMode::Copy,
            down: None,
        }
    }
}

fn rate_id(rate_hz: i32) -> usize {
    match rate_hz {
        8000 => 0,
        12000 => 1,
        16000 => 2,
        24000 => 3,
        48000 => 4,
        _ => 5,
    }
}

impl SilkResampler {
    pub fn init(&mut self, fs_hz_in: i32, fs_hz_out: i32) -> i32 {
        *self = Self::default();

        let in_id = rate_id(fs_hz_in);
        let out_id = rate_id(fs_hz_out);

        if in_id > 2 || out_id > 5 {
            return -1;
        }

        self.input_delay = DELAY_MATRIX_DEC[in_id][out_id] as i32;
        self.fs_in_khz = fs_hz_in / 1000;
        self.fs_out_khz = fs_hz_out / 1000;
        self.batch_size = self.fs_in_khz * RESAMPLER_MAX_BATCH_SIZE_MS;

        if fs_hz_out == fs_hz_in {
            self.mode = ResamplerMode::Copy;
        } else if fs_hz_out == fs_hz_in * 2 {
            self.mode = ResamplerMode::Up2HQ;
        } else if fs_hz_out > fs_hz_in {
            self.mode = ResamplerMode::IirFir;
        } else {
            // silk_resampler_init: any downsampling ratio is DOWN_FIR (it used to
            // fall into IIR_FIR, garbling every 8/12 kHz decode of WB/MB SILK).
            self.mode = ResamplerMode::DownFir;
            self.down = SilkDownFirResampler::new(fs_hz_in, fs_hz_out)
                .map(|r| r.with_input_delay(self.input_delay as usize));
            if self.down.is_none() {
                return -1;
            }
        }

        let up2x = i32::from(self.mode == ResamplerMode::IirFir);
        self.inv_ratio_q16 = ((((fs_hz_in as i64) << (14 + up2x)) / fs_hz_out as i64) << 2) as i32;

        while silk_smulww(self.inv_ratio_q16, fs_hz_out) < (fs_hz_in << up2x) {
            self.inv_ratio_q16 += 1;
        }

        0
    }

    pub fn process(&mut self, out: &mut [i16], input: &[i16], in_len: i32) -> i32 {
        if in_len < self.fs_in_khz {
            return -1;
        }
        if let Some(down) = self.down.as_mut() {
            // Owns its own 1 ms delay-buffer stage (same silk_resampler() top level).
            down.process(out, &input[..in_len as usize]);
            return 0;
        }

        let n_samples = self.fs_in_khz - self.input_delay;

        self.delay_buf[self.input_delay as usize..self.fs_in_khz as usize]
            .copy_from_slice(&input[..n_samples as usize]);

        match self.mode {
            // DownFir returned through `down` above; nothing reaches here.
            ResamplerMode::DownFir => {}
            ResamplerMode::Copy => {
                out[..self.fs_in_khz as usize]
                    .copy_from_slice(&self.delay_buf[..self.fs_in_khz as usize]);
                let remaining = (in_len - self.fs_in_khz) as usize;
                out[self.fs_out_khz as usize..self.fs_out_khz as usize + remaining]
                    .copy_from_slice(&input[n_samples as usize..n_samples as usize + remaining]);
            }
            ResamplerMode::Up2HQ => {
                silk_resampler_private_up2_hq(
                    &mut self.s_iir,
                    &mut out[..],
                    &self.delay_buf[..self.fs_in_khz as usize],
                    self.fs_in_khz,
                );
                silk_resampler_private_up2_hq(
                    &mut self.s_iir,
                    &mut out[self.fs_out_khz as usize..],
                    &input[n_samples as usize..],
                    in_len - self.fs_in_khz,
                );
            }
            ResamplerMode::IirFir => {
                self.iir_fir_resample(
                    out,
                    &self.delay_buf.clone(),
                    self.fs_in_khz,
                    &input[n_samples as usize..],
                    in_len - self.fs_in_khz,
                );
            }
        }

        let delay = self.input_delay as usize;
        if delay > 0 {
            let src_start = (in_len as usize).saturating_sub(delay);
            self.delay_buf[..delay].copy_from_slice(&input[src_start..src_start + delay]);
        }

        0
    }

    fn iir_fir_resample(
        &mut self,
        out: &mut [i16],
        first_block: &[i16],
        first_len: i32,
        rest: &[i16],
        rest_len: i32,
    ) {
        let mut out_idx = 0usize;

        // One dispatch read per call (was one per output sample).
        let sse2 = crate::isa::sse2();
        let mut in_idx = 0usize;
        let mut remaining = first_len;

        while remaining > 0 {
            let n_samples_in = remaining.min(self.batch_size) as usize;

            let buf_len = 2 * n_samples_in + RESAMPLER_ORDER_FIR_12;
            let buf = &mut self.fir_buf[..buf_len];

            buf[..RESAMPLER_ORDER_FIR_12].copy_from_slice(&self.s_fir);

            silk_resampler_private_up2_hq(
                &mut self.s_iir,
                &mut buf[RESAMPLER_ORDER_FIR_12..],
                &first_block[in_idx..in_idx + n_samples_in],
                n_samples_in as i32,
            );

            let max_index_q16 = (n_samples_in as i32) << 17;
            let index_increment_q16 = self.inv_ratio_q16;

            let mut index_q16 = 0i32;
            while index_q16 < max_index_q16 {
                let table_index = silk_smulwb(index_q16 & 0xFFFF, 12) as usize;
                let buf_idx = (index_q16 >> 16) as usize;

                let res_q15 = resampler_fir12_8(buf, buf_idx, table_index, sse2);

                if out_idx < out.len() {
                    out[out_idx] = silk_sat16(silk_rshift_round(res_q15, 15)) as i16;
                    out_idx += 1;
                }
                index_q16 += index_increment_q16;
            }

            in_idx += n_samples_in;
            remaining -= n_samples_in as i32;

            self.s_fir
                .copy_from_slice(&buf[2 * n_samples_in..2 * n_samples_in + RESAMPLER_ORDER_FIR_12]);
        }

        // One dispatch read per call (was one per output sample).
        let sse2 = crate::isa::sse2();
        let mut in_idx = 0usize;
        let mut remaining = rest_len;

        while remaining > 0 {
            let n_samples_in = remaining.min(self.batch_size) as usize;

            let buf_len = 2 * n_samples_in + RESAMPLER_ORDER_FIR_12;
            let buf = &mut self.fir_buf[..buf_len];

            buf[..RESAMPLER_ORDER_FIR_12].copy_from_slice(&self.s_fir);

            silk_resampler_private_up2_hq(
                &mut self.s_iir,
                &mut buf[RESAMPLER_ORDER_FIR_12..],
                &rest[in_idx..in_idx + n_samples_in],
                n_samples_in as i32,
            );

            let max_index_q16 = (n_samples_in as i32) << 17;
            let index_increment_q16 = self.inv_ratio_q16;

            let mut index_q16 = 0i32;
            while index_q16 < max_index_q16 {
                let table_index = silk_smulwb(index_q16 & 0xFFFF, 12) as usize;
                let buf_idx = (index_q16 >> 16) as usize;

                let res_q15 = resampler_fir12_8(buf, buf_idx, table_index, sse2);

                if out_idx < out.len() {
                    out[out_idx] = silk_sat16(silk_rshift_round(res_q15, 15)) as i16;
                    out_idx += 1;
                }
                index_q16 += index_increment_q16;
            }

            in_idx += n_samples_in;
            remaining -= n_samples_in as i32;

            self.s_fir
                .copy_from_slice(&buf[2 * n_samples_in..2 * n_samples_in + RESAMPLER_ORDER_FIR_12]);
        }
    }
}

pub fn silk_resampler_private_up2_hq(s: &mut [i32], out: &mut [i16], input: &[i16], len: i32) {
    // The six all-pass states live in locals for the loop and the input is
    // zipped with output pairs: no bounds check on the state slice (twelve per
    // sample before), the input or the output. Same recurrence, same order.
    let n = len as usize;
    let [mut s0, mut s1, mut s2, mut s3, mut s4, mut s5]: [i32; 6] = s[..6].try_into().unwrap();
    for (&x_in, o) in input[..n].iter().zip(out[..2 * n].chunks_exact_mut(2)) {
        let in32 = (x_in as i32) << 10;

        let y = in32 - s0;
        let x = silk_smulwb(y, SILK_RESAMPLER_UP2_HQ_0[0] as i32);
        let out32_1 = s0 + x;
        s0 = in32 + x;

        let y = out32_1 - s1;
        let x = silk_smulwb(y, SILK_RESAMPLER_UP2_HQ_0[1] as i32);
        let out32_2 = s1 + x;
        s1 = out32_1 + x;

        let y = out32_2 - s2;
        let x = silk_smlawb(y, y, SILK_RESAMPLER_UP2_HQ_0[2] as i32);
        let out32_1 = s2 + x;
        s2 = out32_2 + x;

        o[0] = silk_sat16(silk_rshift_round(out32_1, 10)) as i16;

        let y = in32 - s3;
        let x = silk_smulwb(y, SILK_RESAMPLER_UP2_HQ_1[0] as i32);
        let out32_1 = s3 + x;
        s3 = in32 + x;

        let y = out32_1 - s4;
        let x = silk_smulwb(y, SILK_RESAMPLER_UP2_HQ_1[1] as i32);
        let out32_2 = s4 + x;
        s4 = out32_1 + x;

        let y = out32_2 - s5;
        let x = silk_smlawb(y, y, SILK_RESAMPLER_UP2_HQ_1[2] as i32);
        let out32_1 = s5 + x;
        s5 = out32_2 + x;

        o[1] = silk_sat16(silk_rshift_round(out32_1, 10)) as i16;
    }
    s[..6].copy_from_slice(&[s0, s1, s2, s3, s4, s5]);
}

pub fn silk_resampler_down2(s: &mut [i32], out: &mut [i16], input: &[i16], in_len: i32) {
    let len2 = (in_len >> 1) as usize;
    // The two all-pass states live in locals for the whole run (they went
    // through the slice twice per sample), and the input is walked in pairs
    // zipped with the output: one range check per call, not four per sample.
    let (mut s0, mut s1) = (s[0], s[1]);
    for (pair, o) in input[..2 * len2].chunks_exact(2).zip(&mut out[..len2]) {
        let in0 = (pair[0] as i32) << 10;
        let y = in0.wrapping_sub(s0);
        let x = silk_smlawb(y, y, SILK_RESAMPLER_DOWN2_1);
        let mut out32 = s0.wrapping_add(x);
        s0 = in0.wrapping_add(x);

        let in1 = (pair[1] as i32) << 10;
        let y = in1.wrapping_sub(s1);
        let x = silk_smulwb(y, SILK_RESAMPLER_DOWN2_0);
        out32 = out32.wrapping_add(s1);
        out32 = out32.wrapping_add(x);
        s1 = in1.wrapping_add(x);

        *o = silk_sat16(silk_rshift_round(out32, 11)) as i16;
    }
    s[0] = s0;
    s[1] = s1;
}

pub fn silk_resampler_private_ar2(
    s: &mut [i32],
    out_q8: &mut [i32],
    input: &[i16],
    a_q14: &[i16],
    len: i32,
) {
    let mut out32: i32;
    for k in 0..len as usize {
        out32 = s[0].wrapping_add((input[k] as i32) << 8);
        s[0] = s[1].wrapping_add(silk_smlawb(out32, out32, a_q14[0] as i32));
        s[1] = silk_smlawb(0, out32, a_q14[1] as i32);
        out_q8[k] = out32;
    }
}

const RESAMPLER_MAX_BATCH_SIZE_IN: i32 = 480;
const ORDER_FIR: usize = 4;

pub fn silk_resampler_down2_3(s: &mut [i32], out: &mut [i16], input: &[i16], in_len: i32) {
    let mut n_samples_in: i32;
    let mut counter: i32;
    let mut res_q6: i32;
    let mut buf = [0i32; (RESAMPLER_MAX_BATCH_SIZE_IN as usize) + ORDER_FIR];
    let mut in_idx = 0;
    let mut out_idx = 0;
    let mut remaining_len = in_len;

    buf[0..ORDER_FIR].copy_from_slice(&s[0..ORDER_FIR]);

    while remaining_len > 0 {
        n_samples_in = remaining_len.min(RESAMPLER_MAX_BATCH_SIZE_IN);

        silk_resampler_private_ar2(
            &mut s[ORDER_FIR..ORDER_FIR + 2],
            &mut buf[ORDER_FIR..ORDER_FIR + n_samples_in as usize],
            &input[in_idx..in_idx + n_samples_in as usize],
            &SILK_RESAMPLER_2_3_COEFS_LQ,
            n_samples_in,
        );

        let mut buf_ptr = 0;
        counter = n_samples_in;
        while counter > 2 {
            res_q6 = silk_smulwb(buf[buf_ptr], SILK_RESAMPLER_2_3_COEFS_LQ[2] as i32);
            res_q6 = silk_smlawb(
                res_q6,
                buf[buf_ptr + 1],
                SILK_RESAMPLER_2_3_COEFS_LQ[3] as i32,
            );
            res_q6 = silk_smlawb(
                res_q6,
                buf[buf_ptr + 2],
                SILK_RESAMPLER_2_3_COEFS_LQ[5] as i32,
            );
            res_q6 = silk_smlawb(
                res_q6,
                buf[buf_ptr + 3],
                SILK_RESAMPLER_2_3_COEFS_LQ[4] as i32,
            );

            out[out_idx] = silk_sat16(silk_rshift_round(res_q6, 9)) as i16;
            out_idx += 1;

            res_q6 = silk_smulwb(buf[buf_ptr + 1], SILK_RESAMPLER_2_3_COEFS_LQ[4] as i32);
            res_q6 = silk_smlawb(
                res_q6,
                buf[buf_ptr + 2],
                SILK_RESAMPLER_2_3_COEFS_LQ[5] as i32,
            );
            res_q6 = silk_smlawb(
                res_q6,
                buf[buf_ptr + 3],
                SILK_RESAMPLER_2_3_COEFS_LQ[3] as i32,
            );
            res_q6 = silk_smlawb(
                res_q6,
                buf[buf_ptr + 4],
                SILK_RESAMPLER_2_3_COEFS_LQ[2] as i32,
            );

            out[out_idx] = silk_sat16(silk_rshift_round(res_q6, 8)) as i16;
            out_idx += 1;

            buf_ptr += 3;
            counter -= 3;
        }

        in_idx += n_samples_in as usize;
        remaining_len -= n_samples_in;

        if remaining_len > 0 {
            for i in 0..ORDER_FIR {
                buf[i] = buf[n_samples_in as usize + i];
            }
        } else {
            s[0..ORDER_FIR]
                .copy_from_slice(&buf[n_samples_in as usize..n_samples_in as usize + ORDER_FIR]);
            break;
        }
    }
}

// ---------------------------------------------------------------------------
// Encoder-side downsampling resampler (silk_resampler_private_down_FIR):
// 2nd-order AR filter followed by polyphase FIR interpolation. This is what
// silk_Encode uses internally for 48->16 (1:3, FIR2) and 24->16 (2:3, FIR0);
// the ad-hoc down_1_3/down2_3 decimators it replaces here have a different
// passband, which cost SILK quality at every >16 kHz API rate.

const RESAMPLER_DOWN_ORDER_FIR0: usize = 18;

static RESAMPLER_2_3_COEFS: [i16; 2 + 2 * (RESAMPLER_DOWN_ORDER_FIR0 / 2)] = [
    -14457, -14019, //
    64, 128, -122, 36, 310, -768, 584, 9267, 17733, //
    12, 128, 18, -142, 288, -117, -865, 4123, 14459,
];
static RESAMPLER_1_3_COEFS: [i16; 2 + RESAMPLER_DOWN_ORDER_FIR2 / 2] = [
    16102, -15162, //
    -13, 0, 20, 26, 5, -31, -43, -4, 65, 90, 7, -157, -248, -44, 593, 1583, 2612, 3271,
];

// The remaining silk_resampler_init downsampling ratios (resampler_rom.c),
// needed so SILK can run at its NB/MB/WB internal rate from ANY API rate:
// 16->12 (3:4), 16->8 / 24->12 (1:2), 48->12 (1:4), 48->8 (1:6). 12->8 and
// 24->8 reuse 2:3 and 1:3 above.
const RESAMPLER_DOWN_ORDER_FIR1: usize = 24;
static RESAMPLER_3_4_COEFS: [i16; 2 + 3 * (RESAMPLER_DOWN_ORDER_FIR0 / 2)] = [
    -20694, -13867, //
    -49, 64, 17, -157, 353, -496, 163, 11047, 22205, //
    -39, 6, 91, -170, 186, 23, -896, 6336, 19928, //
    -19, -36, 102, -89, -24, 328, -951, 2568, 15909,
];
static RESAMPLER_1_2_COEFS: [i16; 2 + RESAMPLER_DOWN_ORDER_FIR1 / 2] = [
    616, -14323, //
    -10, 39, 58, -46, -84, 120, 184, -315, -541, 1284, 5380, 9024,
];
static RESAMPLER_1_4_COEFS: [i16; 2 + RESAMPLER_DOWN_ORDER_FIR2 / 2] = [
    22500, -15099, //
    3, -14, -20, -15, 2, 25, 37, 25, -16, -71, -107, -79, 50, 292, 623, 982, 1288, 1464,
];
static RESAMPLER_1_6_COEFS: [i16; 2 + RESAMPLER_DOWN_ORDER_FIR2 / 2] = [
    27540, -15257, //
    17, 12, 8, 1, -10, -22, -30, -32, -22, 3, 44, 100, 168, 243, 317, 381, 429, 455,
];

/// silk_resampler_private_AR2, exact port. (The older silk_resampler_private_ar2
/// above has a different state recurrence and is kept for its down2_3 caller.)
fn ar2_q14_exact(s: &mut [i32; 2], out_q8: &mut [i32], input: &[i16], a_q14: &[i16]) {
    // Coefficients and state in locals, input zipped with the output: no
    // per-sample bounds check on `out_q8` or `a_q14`. Same recurrence.
    let (a0, a1) = (a_q14[0] as i32, a_q14[1] as i32);
    let (mut s0, mut s1) = (s[0], s[1]);
    for (&x, o) in input.iter().zip(out_q8[..input.len()].iter_mut()) {
        let mut out32 = s0.wrapping_add((x as i32) << 8);
        *o = out32;
        out32 = out32.wrapping_shl(2);
        s0 = silk_smlawb(s1, out32, a0);
        s1 = silk_smulwb(out32, a1);
    }
    s[0] = s0;
    s[1] = s1;
}

#[inline]
/// The symmetric 36-tap down-FIR (`RESAMPLER_DOWN_ORDER_FIR2`), scalar: the
/// oracle for [`interpol_fir2_avx2`] and the path on other CPUs.
fn interpol_fir2_scalar(
    buf: &[i32],
    out: &mut [i16],
    max_index_q16: i32,
    inc: i32,
    c: &[i16; 18],
) -> usize {
    let mut n_out = 0usize;
    let mut index_q16 = 0i32;
    while index_q16 < max_index_q16 {
        let b = (index_q16 >> 16) as usize;
        // Fixed-size window and coefficients: one range check per output.
        let w: &[i32; 36] = buf[b..b + 36].try_into().unwrap();
        let mut res = 0i32;
        for j in 0..18 {
            let sum = w[j].wrapping_add(w[35 - j]);
            res = silk_smlawb(res, sum, c[j] as i32);
        }
        out[n_out] = sat16_round_q6(res);
        n_out += 1;
        index_q16 += inc;
    }
    n_out
}

/// `silk_SMULWB` on eight lanes, in 32-bit arithmetic: with `a = hi * 2^16 +
/// lo` (`lo` in `0..65536`), `floor(a * c / 2^16) = hi * c + floor(lo * c /
/// 2^16)` exactly, and neither product leaves `i32` for an `i16` `c`.
///
/// # Safety
///
/// The CPU must support AVX2 (`crate::isa::avx2()`). Register operations only:
/// no memory is touched.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[inline]
unsafe fn smulwb_x8(
    a: std::arch::x86_64::__m256i,
    c: std::arch::x86_64::__m256i,
) -> std::arch::x86_64::__m256i {
    use std::arch::x86_64::*;
    let hi = _mm256_mullo_epi32(_mm256_srai_epi32(a, 16), c);
    let lo = _mm256_and_si256(a, _mm256_set1_epi32(0xFFFF));
    _mm256_add_epi32(hi, _mm256_srai_epi32(_mm256_mullo_epi32(lo, c), 16))
}

/// AVX2 twin of [`interpol_fir2_scalar`], bit-identical: the taps' products
/// are summed in `i32` with wrapping adds, which give the same result in any
/// order, so 16 of the 18 symmetric pairs go through two 8-lane vectors and
/// the last two stay scalar. The whole output loop is inside the
/// `#[target_feature]` function, so no call is made per output.
///
/// # Safety
///
/// The CPU must support AVX2 (`crate::isa::avx2()`). All memory is read
/// through `&[i32; 36]` windows taken with a bounds-checked slice.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn interpol_fir2_avx2(
    buf: &[i32],
    out: &mut [i16],
    max_index_q16: i32,
    inc: i32,
    c: &[i16; 18],
) -> usize {
    use std::arch::x86_64::*;
    let cv = |k: usize| {
        _mm256_setr_epi32(
            c[k] as i32,
            c[k + 1] as i32,
            c[k + 2] as i32,
            c[k + 3] as i32,
            c[k + 4] as i32,
            c[k + 5] as i32,
            c[k + 6] as i32,
            c[k + 7] as i32,
        )
    };
    let (c0, c1) = (cv(0), cv(8));
    let rev = _mm256_setr_epi32(7, 6, 5, 4, 3, 2, 1, 0);
    let mut n_out = 0usize;
    let mut index_q16 = 0i32;
    while index_q16 < max_index_q16 {
        let b = (index_q16 >> 16) as usize;
        let w: &[i32; 36] = buf[b..b + 36].try_into().unwrap();
        let p = w.as_ptr();
        // SAFETY: every load is 8 lanes at offset 0, 8, 20 or 28 of a
        // 36-element array.
        let (s0, s1) = unsafe {
            let ld = |o: usize| _mm256_loadu_si256(p.add(o) as *const __m256i);
            (
                _mm256_add_epi32(ld(0), _mm256_permutevar8x32_epi32(ld(28), rev)),
                _mm256_add_epi32(ld(8), _mm256_permutevar8x32_epi32(ld(20), rev)),
            )
        };
        let t = _mm256_add_epi32(smulwb_x8(s0, c0), smulwb_x8(s1, c1));
        let h = _mm_add_epi32(_mm256_castsi256_si128(t), _mm256_extracti128_si256(t, 1));
        let h = _mm_add_epi32(h, _mm_shuffle_epi32(h, 0b01_00_11_10));
        let h = _mm_add_epi32(h, _mm_shuffle_epi32(h, 0b00_00_00_01));
        let mut res = _mm_cvtsi128_si32(h);
        res = silk_smlawb(res, w[16].wrapping_add(w[19]), c[16] as i32);
        res = silk_smlawb(res, w[17].wrapping_add(w[18]), c[17] as i32);
        out[n_out] = sat16_round_q6(res);
        n_out += 1;
        index_q16 += inc;
    }
    n_out
}

fn sat16_round_q6(a: i32) -> i16 {
    let r = ((a >> 5) + 1) >> 1;
    r.clamp(-32768, 32767) as i16
}

#[derive(Clone)]
pub struct SilkDownFirResampler {
    s_iir: [i32; 2],
    s_fir: [i32; RESAMPLER_DOWN_ORDER_FIR2],
    delay_buf: [i16; 48],
    input_delay: usize,
    fir_order: usize,
    fir_fracs: i32,
    batch_size: usize,
    inv_ratio_q16: i32,
    fs_in_khz: usize,
    fs_out_khz: usize,
    coefs: &'static [i16],
}

impl SilkDownFirResampler {
    /// Every silk_resampler_init downsampling ratio, in libopus's test order:
    /// 3:4, 2:3, 1:2, 1:3, 1:4, 1:6 (resampler.c). `None` for anything else
    /// (equal rates are the caller's copy path).
    pub fn new(fs_hz_in: i32, fs_hz_out: i32) -> Option<Self> {
        let (coefs, fir_order, fir_fracs): (&'static [i16], usize, i32) =
            if fs_hz_out * 4 == fs_hz_in * 3 {
                (&RESAMPLER_3_4_COEFS, RESAMPLER_DOWN_ORDER_FIR0, 3)
            } else if fs_hz_out * 3 == fs_hz_in * 2 {
                (&RESAMPLER_2_3_COEFS, RESAMPLER_DOWN_ORDER_FIR0, 2)
            } else if fs_hz_out * 2 == fs_hz_in {
                (&RESAMPLER_1_2_COEFS, RESAMPLER_DOWN_ORDER_FIR1, 1)
            } else if fs_hz_out * 3 == fs_hz_in {
                (&RESAMPLER_1_3_COEFS, RESAMPLER_DOWN_ORDER_FIR2, 1)
            } else if fs_hz_out * 4 == fs_hz_in {
                (&RESAMPLER_1_4_COEFS, RESAMPLER_DOWN_ORDER_FIR2, 1)
            } else if fs_hz_out * 6 == fs_hz_in {
                (&RESAMPLER_1_6_COEFS, RESAMPLER_DOWN_ORDER_FIR2, 1)
            } else {
                return None;
            };
        // delay_matrix_enc[rateID(in)][rateID(out)] (resampler.c:53).
        const DELAY_MATRIX_ENC: [[i8; 3]; 5] =
            [[6, 0, 3], [0, 7, 3], [0, 1, 10], [0, 2, 6], [18, 10, 12]];
        let rid_in = match fs_hz_in {
            8000 => 0,
            12000 => 1,
            16000 => 2,
            24000 => 3,
            48000 => 4,
            _ => return None,
        };
        let rid_out = match fs_hz_out {
            8000 => 0,
            12000 => 1,
            16000 => 2,
            _ => return None,
        };
        let input_delay = DELAY_MATRIX_ENC[rid_in][rid_out] as usize;
        let mut inv_ratio_q16 = ((((fs_hz_in as i64) << 14) / fs_hz_out as i64) << 2) as i32;
        while (((inv_ratio_q16 as i64) * fs_hz_out as i64) >> 16) < fs_hz_in as i64 {
            inv_ratio_q16 += 1;
        }
        Some(Self {
            s_iir: [0; 2],
            s_fir: [0; RESAMPLER_DOWN_ORDER_FIR2],
            delay_buf: [0; 48],
            input_delay,
            fir_order,
            fir_fracs,
            batch_size: (fs_hz_in / 1000) as usize * 10, // RESAMPLER_MAX_BATCH_SIZE_MS
            inv_ratio_q16,
            fs_in_khz: (fs_hz_in / 1000) as usize,
            fs_out_khz: (fs_hz_out / 1000) as usize,
            coefs,
        })
    }

    /// Decoder use: silk_resampler_init(forEnc=0) takes the delay from
    /// delay_matrix_dec instead of delay_matrix_enc.
    #[must_use]
    pub fn with_input_delay(mut self, input_delay: usize) -> Self {
        self.input_delay = input_delay;
        self
    }

    fn interpol(&self, buf: &[i32], out: &mut [i16], max_index_q16: i32) -> usize {
        let inc = self.inv_ratio_q16;
        let fir_coefs = &self.coefs[2..];
        let mut n_out = 0usize;
        let mut index_q16 = 0i32;
        if self.fir_order == RESAMPLER_DOWN_ORDER_FIR0 {
            while index_q16 < max_index_q16 {
                let b = (index_q16 >> 16) as usize;
                let interpol_ind =
                    (((index_q16 & 0xffff) as i64 * self.fir_fracs as i64) >> 16) as usize;
                let p = &fir_coefs[RESAMPLER_DOWN_ORDER_FIR0 / 2 * interpol_ind..];
                let mut res = 0i32;
                for j in 0..9 {
                    res = silk_smlawb(res, buf[b + j], p[j] as i32);
                }
                let p2 = &fir_coefs[RESAMPLER_DOWN_ORDER_FIR0 / 2
                    * (self.fir_fracs as usize - 1 - interpol_ind)..];
                for j in 0..9 {
                    res = silk_smlawb(res, buf[b + 17 - j], p2[j] as i32);
                }
                out[n_out] = sat16_round_q6(res);
                n_out += 1;
                index_q16 += inc;
            }
        } else if self.fir_order == RESAMPLER_DOWN_ORDER_FIR1 {
            // RESAMPLER_DOWN_ORDER_FIR1 (symmetric 24-tap, 1:2)
            while index_q16 < max_index_q16 {
                let b = (index_q16 >> 16) as usize;
                // One range check per output: a fixed-size window and a
                // fixed-size coefficient array make every tap index provably in
                // range (was three bounds checks per tap).
                let w: &[i32; 24] = buf[b..b + 24].try_into().unwrap();
                let c: &[i16; 12] = fir_coefs[..12].try_into().unwrap();
                let mut res = 0i32;
                for j in 0..12 {
                    let sum = w[j].wrapping_add(w[23 - j]);
                    res = silk_smlawb(res, sum, c[j] as i32);
                }
                out[n_out] = sat16_round_q6(res);
                n_out += 1;
                index_q16 += inc;
            }
        } else {
            // RESAMPLER_DOWN_ORDER_FIR2 (symmetric 36-tap)
            let c: &[i16; 18] = fir_coefs[..18].try_into().unwrap();
            #[cfg(target_arch = "x86_64")]
            if crate::isa::avx2() {
                // SAFETY: `avx2()` is the kernel's `#[target_feature]`; the
                // kernel reads only through bounds-checked fixed-size windows.
                return n_out + unsafe { interpol_fir2_avx2(buf, out, max_index_q16, inc, c) };
            }
            n_out += interpol_fir2_scalar(buf, out, max_index_q16, inc, c);
        }
        n_out
    }

    fn down_fir(&mut self, input: &[i16], out: &mut [i16]) -> usize {
        let mut buf = [0i32; 480 + RESAMPLER_DOWN_ORDER_FIR2];
        buf[..self.fir_order].copy_from_slice(&self.s_fir[..self.fir_order]);
        let mut in_pos = 0usize;
        let mut out_pos = 0usize;
        let mut n_in;
        loop {
            n_in = (input.len() - in_pos).min(self.batch_size);
            {
                let fir_order = self.fir_order;
                let mut s = self.s_iir;
                ar2_q14_exact(
                    &mut s,
                    &mut buf[fir_order..fir_order + n_in],
                    &input[in_pos..in_pos + n_in],
                    &self.coefs[..2],
                );
                self.s_iir = s;
            }
            let max_index_q16 = (n_in as i32) << 16;
            out_pos += self.interpol(&buf, &mut out[out_pos..], max_index_q16);
            in_pos += n_in;
            if input.len() - in_pos > 1 {
                buf.copy_within(n_in..n_in + self.fir_order, 0);
            } else {
                break;
            }
        }
        self.s_fir[..self.fir_order].copy_from_slice(&buf[n_in..n_in + self.fir_order]);
        out_pos
    }

    /// silk_resampler() top level: 1 ms through the delay buffer, the rest
    /// direct, and the last input_delay samples buffered for the next call.
    /// input.len() must be a whole number of ms (10/20 ms frames are).
    pub fn process(&mut self, out: &mut [i16], input: &[i16]) {
        let in_len = input.len();
        let n = self.fs_in_khz - self.input_delay;
        self.delay_buf[self.input_delay..self.fs_in_khz].copy_from_slice(&input[..n]);
        let first_ms: [i16; 48] = self.delay_buf;
        let produced = self.down_fir(&first_ms[..self.fs_in_khz], &mut out[..self.fs_out_khz]);
        debug_assert_eq!(produced, self.fs_out_khz);
        self.down_fir(
            &input[n..in_len - self.input_delay],
            &mut out[self.fs_out_khz..],
        );
        self.delay_buf[..self.input_delay].copy_from_slice(&input[in_len - self.input_delay..]);
    }
}

/// SIMD-vs-scalar oracle: integer kernel, so the gate is bit-identity.
#[cfg(test)]
mod isa_oracle {
    use super::*;
    use crate::isa::oracle::{Rng, both};

    /// The 36-tap down-FIR: whole output runs, every window and coefficient
    /// drawn over the full `i32` / `i16` ranges (wrapping sums included).
    #[test]
    #[cfg(target_arch = "x86_64")]
    fn interpol_fir2_avx2_matches_scalar() {
        if !crate::isa::avx2() {
            return;
        }
        let mut r = Rng(0x36f1_2d0f_a11e_5eed);
        for _ in 0..crate::isa::oracle::iters(2000) {
            let n = 36 + r.below(200);
            let buf: Vec<i32> = (0..n)
                .map(|_| match r.below(8) {
                    0 => i32::MAX,
                    1 => i32::MIN,
                    2 => r.u64() as i32 & 0xFFFF,
                    _ => r.u64() as i32,
                })
                .collect();
            let c: [i16; 18] = core::array::from_fn(|_| match r.below(6) {
                0 => i16::MIN,
                1 => i16::MAX,
                _ => r.u64() as i16,
            });
            // A down-sampler steps at least one input sample per output.
            let inc = (1 << 16) + r.below(5 << 16) as i32;
            let max = ((n - 36) as i32) << 16;
            let (mut a, mut b) = (vec![0i16; n * 2 + 2], vec![0i16; n * 2 + 2]);
            let na = interpol_fir2_scalar(&buf, &mut a, max, inc, &c);
            // SAFETY: AVX2 checked above.
            let nb = unsafe { interpol_fir2_avx2(&buf, &mut b, max, inc, &c) };
            assert_eq!((na, &a), (nb, &b), "n={n} inc={inc}");
        }
    }

    #[test]
    fn resampler_fir12_8_matches_scalar() {
        let mut r = Rng(0x0051_1c0d_e0f1_2a8b);
        for _ in 0..crate::isa::oracle::iters(20000) {
            let buf = r.i16s(64, 32767);
            let bi = r.below(56);
            let ti = r.below(12);
            let (s, c) = both(|| resampler_fir12_8(&buf, bi, ti, crate::isa::sse2()));
            assert_eq!(s, c, "resampler_fir12_8 bi={bi} ti={ti}");
        }
    }
}
