// Copyright (C) 2012 by Steve Markgraf <steve@steve-m.de>
// Copyright (C) 2012 by Hoernchen <la@tfc-server.de>
// Copyright (C) 2012 by Kyle Keen <keenerd@gmail.com>
// Copyright (C) 2013 by Elias Oenal <EliasOenal@gmail.com>
// Rust port: 2026 rtl-sdr-rust contributors.
// SPDX-License-Identifier: GPL-2.0-or-later
use super::common::*;
use std::{
    io::Write,
    sync::{atomic::Ordering, mpsc},
    time::Duration,
};

const DEFAULT_SAMPLE_RATE: i32 = 24000;
const DEFAULT_BUF_LENGTH: usize = 16384;
const MAXIMUM_OVERSAMPLE: i32 = 16;
const MAXIMUM_BUF_LENGTH: usize = MAXIMUM_OVERSAMPLE as usize * DEFAULT_BUF_LENGTH;
const AUTO_GAIN: i32 = -100;
const BUFFER_DUMP: usize = 4096;
const FREQUENCIES_LIMIT: usize = 1000;
const LCM_POST: [usize; 17] = [1, 1, 1, 3, 1, 5, 3, 7, 1, 9, 5, 11, 3, 13, 7, 15, 1];
#[allow(clippy::approx_constant)]
const UPSTREAM_PI: f64 = 3.14159;
const ATAN_LUT_SIZE: i32 = 131072;
const ATAN_LUT_COEF: i32 = 8;
const CIC_9_TABLES: [[i32; 10]; 11] = [
    [0; 10],
    [9, -156, -97, 2798, -15489, 61019, -15489, 2798, -97, -156],
    [9, -128, -568, 5593, -24125, 74126, -24125, 5593, -568, -128],
    [9, -129, -639, 6187, -26281, 77511, -26281, 6187, -639, -129],
    [9, -122, -612, 6082, -26353, 77818, -26353, 6082, -612, -122],
    [9, -120, -602, 6015, -26269, 77757, -26269, 6015, -602, -120],
    [9, -120, -582, 5951, -26128, 77542, -26128, 5951, -582, -120],
    [9, -119, -580, 5931, -26094, 77505, -26094, 5931, -580, -119],
    [9, -119, -578, 5921, -26077, 77484, -26077, 5921, -578, -119],
    [9, -119, -577, 5917, -26067, 77473, -26067, 5917, -577, -119],
    [9, -199, -362, 5303, -25505, 77489, -25505, 5303, -362, -199],
];

fn usage() -> ! {
    eprint!(
        "rtl_fm, a simple narrow band FM demodulator for RTL2832 based DVB-T receivers\n\n\
         Use:\trtl_fm -f freq [-options] [filename]\n\
         \t-f frequency_to_tune_to [Hz]\n\
         \t    use multiple -f for scanning (requires squelch)\n\
         \t    ranges supported, -f 118M:137M:25k\n\
         \t[-M modulation (default: fm)]\n\
         \t    fm, wbfm, raw, am, usb, lsb\n\
         \t    wbfm == -M fm -s 170k -o 4 -A fast -r 32k -l 0 -E deemp\n\
         \t    raw mode outputs 2x16 bit IQ pairs\n\
         \t[-s sample_rate (default: 24k)]\n\
         \t[-d device_index (default: 0)]\n\
         \t[-T enable bias-T on GPIO PIN 0 (works for rtl-sdr.com v3/v4 dongles)]\n\
         \t[-g tuner_gain (default: automatic)]\n\
         \t[-l squelch_level (default: 0/off)]\n\
         \t[-p ppm_error (default: 0)]\n\
         \t[-E enable_option (default: none)]\n\
         \t    use multiple -E to enable multiple options\n\
         \t    edge:    enable lower edge tuning\n\
         \t    dc:      enable dc blocking filter\n\
         \t    deemp:   enable de-emphasis filter\n\
         \t    direct:  enable direct sampling 1 (usually I)\n\
         \t    direct2: enable direct sampling 2 (usually Q)\n\
         \t    offset:  enable offset tuning\n\
         \tfilename ('-' means stdout)\n\
         \t    omitting the filename also uses stdout\n\n\
         Experimental options:\n\
         \t[-r resample_rate (default: none / same as -s)]\n\
         \t[-t squelch_delay (default: 10)]\n\
         \t    +values will mute/scan, -values will exit\n\
         \t[-F fir_size (default: off)]\n\
         \t    enables low-leakage downsample filter\n\
         \t    size can be 0 or 9.  0 has bad roll off\n\
         \t[-A std/fast/lut choose atan math (default: std)]\n\
         \n\
         Produces signed 16 bit ints, use Sox or aplay to hear them.\n\
         \trtl_fm ... | play -t raw -r 24k -es -b 16 -c 1 -V1 -\n\
         \t           | aplay -r 24k -f S16_LE -t raw -c 1\n\
         \t  -M wbfm  | play -r 32k ... \n\
         \t  -s 22050 | multimon -t raw /dev/stdin\n\n"
    );
    std::process::exit(1);
}

fn c_i32(x: f64) -> i32 {
    if x.is_nan() || x >= 2_147_483_648.0 || x < -2_147_483_648.0 {
        i32::MIN
    } else {
        x as i32
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Fm,
    Am,
    Usb,
    Lsb,
    Raw,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Atan {
    Std,
    Fast,
    Lut,
}

fn multiply(ar: i32, aj: i32, br: i32, bj: i32) -> (i32, i32) {
    (
        ar.wrapping_mul(br).wrapping_sub(aj.wrapping_mul(bj)),
        aj.wrapping_mul(br).wrapping_add(ar.wrapping_mul(bj)),
    )
}

fn polar_discriminant(ar: i32, aj: i32, br: i32, bj: i32) -> i32 {
    let (cr, cj) = multiply(ar, aj, br, bj.wrapping_neg());
    let angle = f64::from(cj).atan2(f64::from(cr));
    c_i32(angle / UPSTREAM_PI * f64::from(1 << 14))
}

fn fast_atan2(y: i32, x: i32) -> i32 {
    let (pi4, pi34): (i32, i32) = (1 << 12, 3 * (1 << 12));
    if x == 0 && y == 0 {
        return 0;
    }
    let yabs = y.wrapping_abs();
    let div = |a: i32, b: i32| if b == 0 { 0 } else { a.wrapping_div(b) };
    let angle = if x >= 0 {
        pi4 - div(pi4.wrapping_mul(x.wrapping_sub(yabs)), x.wrapping_add(yabs))
    } else {
        pi34 - div(pi4.wrapping_mul(x.wrapping_add(yabs)), yabs.wrapping_sub(x))
    };
    if y < 0 {
        angle.wrapping_neg()
    } else {
        angle
    }
}

fn polar_disc_fast(ar: i32, aj: i32, br: i32, bj: i32) -> i32 {
    let (cr, cj) = multiply(ar, aj, br, bj.wrapping_neg());
    fast_atan2(cj, cr)
}

pub fn atan_lut() -> Vec<i32> {
    (0..ATAN_LUT_SIZE)
        .map(|i| {
            c_i32(
                (f64::from(i) / f64::from(1 << ATAN_LUT_COEF)).atan() / UPSTREAM_PI
                    * f64::from(1 << 14),
            )
        })
        .collect()
}

fn polar_disc_lut(lut: &[i32], ar: i32, aj: i32, br: i32, bj: i32) -> i32 {
    let (cr, cj) = multiply(ar, aj, br, bj.wrapping_neg());
    if cr == 0 || cj == 0 {
        if cr == 0 && cj == 0 {
            return 0;
        }
        if cr == 0 && cj > 0 {
            return 1 << 13;
        }
        if cr == 0 && cj < 0 {
            return -(1 << 13);
        }
        if cj == 0 && cr > 0 {
            return 0;
        }
        if cj == 0 && cr < 0 {
            return 1 << 14;
        }
    }
    let x = (cj.wrapping_shl(ATAN_LUT_COEF as u32)).wrapping_div(cr);
    let x_abs = x.wrapping_abs();
    if !(0..ATAN_LUT_SIZE).contains(&x_abs) {
        return if cj > 0 { 1 << 13 } else { -(1 << 13) };
    }
    if x > 0 {
        if cj > 0 {
            lut[x as usize]
        } else {
            lut[x as usize] - (1 << 14)
        }
    } else if cj > 0 {
        (1 << 14) - lut[(-x) as usize]
    } else {
        -lut[(-x) as usize]
    }
}

pub fn rotate_90(buf: &mut [u8]) {
    for c in buf.chunks_exact_mut(8) {
        let tmp = 255 - c[3];
        c[3] = c[2];
        c[2] = tmp;
        c[4] = 255 - c[4];
        c[5] = 255 - c[5];
        let tmp = 255 - c[6];
        c[6] = c[7];
        c[7] = tmp;
    }
}

pub struct Demod {
    pub lowpassed: Vec<i16>,
    pub lp_len: usize,
    lp_i_hist: [[i16; 6]; 10],
    lp_q_hist: [[i16; 6]; 10],
    pub result: Vec<i16>,
    droop_i_hist: [i16; 9],
    droop_q_hist: [i16; 9],
    pub result_len: usize,
    pub rate_in: i32,
    pub rate_out: i32,
    pub rate_out2: i32,
    now_r: i32,
    now_j: i32,
    pre_r: i32,
    pre_j: i32,
    prev_index: i32,
    pub downsample: i32,
    pub post_downsample: i32,
    pub output_scale: i32,
    pub squelch_level: i32,
    pub conseq_squelch: i32,
    pub squelch_hits: i32,
    pub terminate_on_squelch: bool,
    pub downsample_passes: i32,
    pub comp_fir_size: i32,
    pub custom_atan: Atan,
    pub deemph: bool,
    pub deemph_a: i32,
    deemph_avg: i32,
    now_lpr: i32,
    prev_lpr_index: i32,
    pub dc_block: bool,
    dc_avg: i32,
    pub mode: Mode,
    lut: Vec<i32>,
}

impl Default for Demod {
    fn default() -> Self {
        Self {
            lowpassed: vec![0; MAXIMUM_BUF_LENGTH],
            lp_len: 0,
            lp_i_hist: [[0; 6]; 10],
            lp_q_hist: [[0; 6]; 10],
            result: vec![0; MAXIMUM_BUF_LENGTH],
            droop_i_hist: [0; 9],
            droop_q_hist: [0; 9],
            result_len: 0,
            rate_in: DEFAULT_SAMPLE_RATE,
            rate_out: DEFAULT_SAMPLE_RATE,
            rate_out2: -1,
            now_r: 0,
            now_j: 0,
            pre_r: 0,
            pre_j: 0,
            prev_index: 0,
            downsample: 0,
            post_downsample: 1,
            output_scale: 0,
            squelch_level: 0,
            conseq_squelch: 10,
            squelch_hits: 11,
            terminate_on_squelch: false,
            downsample_passes: 0,
            comp_fir_size: 0,
            custom_atan: Atan::Std,
            deemph: false,
            deemph_a: 0,
            deemph_avg: 0,
            now_lpr: 0,
            prev_lpr_index: 0,
            dc_block: false,
            dc_avg: 0,
            mode: Mode::Fm,
            lut: Vec::new(),
        }
    }
}

fn fifth_order(data: &mut [i16], start: usize, length: usize, hist: &mut [i16; 6]) {
    let (mut a, mut b, mut c, mut d, mut e, mut f) =
        (hist[1], hist[2], hist[3], hist[4], hist[5], data[start]);
    let sum = |a: i16, b: i16, c: i16, d: i16, e: i16, f: i16| {
        ((i32::from(a)
            + (i32::from(b) + i32::from(e)) * 5
            + (i32::from(c) + i32::from(d)) * 10
            + i32::from(f))
            >> 4) as i16
    };
    data[start] = sum(a, b, c, d, e, f);
    let mut i = 4;
    while i < length {
        a = c;
        b = d;
        c = e;
        d = f;
        e = data[start + i - 2];
        f = data[start + i];
        data[start + i / 2] = sum(a, b, c, d, e, f);
        i += 4;
    }
    *hist = [a, b, c, d, e, f];
}

fn generic_fir(
    data: &mut [i16],
    start: usize,
    length: usize,
    fir: &[i32; 10],
    hist: &mut [i16; 9],
) {
    let h = |i: usize, hist: &[i16; 9]| i32::from(hist[i]);
    let mut d = 0;
    while d < length {
        let temp = data[start + d];
        let sum = (h(0, hist) + h(8, hist)) * fir[1]
            + (h(1, hist) + h(7, hist)) * fir[2]
            + (h(2, hist) + h(6, hist)) * fir[3]
            + (h(3, hist) + h(5, hist)) * fir[4]
            + h(4, hist) * fir[5];
        data[start + d] = (sum >> 15) as i16;
        hist.copy_within(1.., 0);
        hist[8] = temp;
        d += 2;
    }
}

fn rms(samples: &[i16], len: usize, step: usize) -> i32 {
    let (mut p, mut t) = (0_i64, 0_i64);
    let mut i = 0;
    while i < len {
        let s = i64::from(samples[i]);
        t += s;
        p += s * s;
        i += step;
    }
    let dc = (t * step as i64) as f64 / len as f64;
    let err = (t * 2) as f64 * dc - dc * dc * len as f64;
    c_i32(((p as f64 - err) / len as f64).sqrt())
}

impl Demod {
    pub fn enable_lut(&mut self) {
        self.lut = atan_lut();
        self.custom_atan = Atan::Lut;
    }
    fn low_pass(&mut self) {
        let (mut i, mut i2) = (0, 0);
        while i < self.lp_len {
            self.now_r += i32::from(self.lowpassed[i]);
            self.now_j += i32::from(self.lowpassed[i + 1]);
            i += 2;
            self.prev_index += 1;
            if self.prev_index < self.downsample {
                continue;
            }
            self.lowpassed[i2] = self.now_r as i16;
            self.lowpassed[i2 + 1] = self.now_j as i16;
            self.prev_index = 0;
            self.now_r = 0;
            self.now_j = 0;
            i2 += 2;
        }
        self.lp_len = i2;
    }
    fn low_pass_simple(&mut self) {
        let step = self.post_downsample as usize;
        let len = self.result_len;
        let signal = &mut self.result;
        let mut i = 0;
        while i < len {
            let sum: i32 = (0..step).map(|k| i32::from(signal[i + k])).sum();
            signal[i / step] = sum as i16;
            i += step;
        }
        signal[i / step + 1] = signal[i / step];
        self.result_len = len / step;
    }
    fn low_pass_real(&mut self) {
        let (fast, slow) = (self.rate_out, self.rate_out2);
        let ratio = (fast / slow).max(1);
        let (mut i, mut i2) = (0, 0);
        while i < self.result_len {
            self.now_lpr += i32::from(self.result[i]);
            i += 1;
            self.prev_lpr_index += slow;
            if self.prev_lpr_index < fast {
                continue;
            }
            self.result[i2] = (self.now_lpr / ratio) as i16;
            self.prev_lpr_index -= fast;
            self.now_lpr = 0;
            i2 += 1;
        }
        self.result_len = i2;
    }
    fn fm_demod(&mut self) {
        let lp = &self.lowpassed;
        let v = |i: usize| i32::from(lp[i]);
        self.result[0] = polar_discriminant(v(0), v(1), self.pre_r, self.pre_j) as i16;
        let mut i = 2;
        while i + 1 < self.lp_len {
            let pcm = match self.custom_atan {
                Atan::Std => polar_discriminant(v(i), v(i + 1), v(i - 2), v(i - 1)),
                Atan::Fast => polar_disc_fast(v(i), v(i + 1), v(i - 2), v(i - 1)),
                Atan::Lut => polar_disc_lut(&self.lut, v(i), v(i + 1), v(i - 2), v(i - 1)),
            };
            self.result[i / 2] = pcm as i16;
            i += 2;
        }
        if self.lp_len >= 2 {
            self.pre_r = v(self.lp_len - 2);
            self.pre_j = v(self.lp_len - 1);
        }
        self.result_len = self.lp_len / 2;
    }
    fn simple_demod(&mut self, f: impl Fn(i32, i32) -> i16) {
        let mut i = 0;
        while i < self.lp_len {
            let pcm = f(
                i32::from(self.lowpassed[i]),
                i32::from(self.lowpassed[i + 1]),
            );
            self.result[i / 2] = (i32::from(pcm).wrapping_mul(self.output_scale)) as i16;
            i += 2;
        }
        self.result_len = self.lp_len / 2;
    }
    fn deemph_filter(&mut self) {
        let a = self.deemph_a;
        for i in 0..self.result_len {
            let d = i32::from(self.result[i]) - self.deemph_avg;
            if d > 0 {
                self.deemph_avg += (d + a / 2) / a;
            } else {
                self.deemph_avg += (d - a / 2) / a;
            }
            self.result[i] = self.deemph_avg as i16;
        }
    }
    fn dc_block_filter(&mut self) {
        if self.result_len == 0 {
            return;
        }
        let sum: i64 = self.result[..self.result_len]
            .iter()
            .map(|&s| i64::from(s))
            .sum();
        let mut avg = (sum / self.result_len as i64) as i32;
        avg = (avg + self.dc_avg * 9) / 10;
        for s in &mut self.result[..self.result_len] {
            *s = (i32::from(*s) - avg) as i16;
        }
        self.dc_avg = avg;
    }
    pub fn full_demod(&mut self) {
        let ds_p = self.downsample_passes;
        if ds_p > 0 {
            for i in 0..ds_p as usize {
                fifth_order(
                    &mut self.lowpassed,
                    0,
                    self.lp_len >> i,
                    &mut self.lp_i_hist[i],
                );
                fifth_order(
                    &mut self.lowpassed,
                    1,
                    (self.lp_len >> i) - 1,
                    &mut self.lp_q_hist[i],
                );
            }
            self.lp_len >>= ds_p;
            if self.comp_fir_size == 9 && ds_p <= 10 {
                let table = &CIC_9_TABLES[ds_p as usize];
                generic_fir(
                    &mut self.lowpassed,
                    0,
                    self.lp_len,
                    table,
                    &mut self.droop_i_hist,
                );
                generic_fir(
                    &mut self.lowpassed,
                    1,
                    self.lp_len - 1,
                    table,
                    &mut self.droop_q_hist,
                );
            }
        } else {
            self.low_pass();
        }
        if self.squelch_level != 0 {
            let sr = rms(&self.lowpassed, self.lp_len, 1);
            if sr < self.squelch_level {
                self.squelch_hits += 1;
                self.lowpassed[..self.lp_len].fill(0);
            } else {
                self.squelch_hits = 0;
            }
        }
        match self.mode {
            Mode::Fm => self.fm_demod(),
            Mode::Am => self.simple_demod(|i, q| {
                c_i32(f64::from(i.wrapping_mul(i).wrapping_add(q.wrapping_mul(q))).sqrt()) as i16
            }),
            Mode::Usb => self.simple_demod(|i, q| (i + q) as i16),
            Mode::Lsb => self.simple_demod(|i, q| (i - q) as i16),
            Mode::Raw => {
                self.result[..self.lp_len].copy_from_slice(&self.lowpassed[..self.lp_len]);
                self.result_len = self.lp_len;
                return;
            }
        }
        if self.post_downsample > 1 {
            self.low_pass_simple();
        }
        if self.deemph {
            self.deemph_filter();
        }
        if self.dc_block {
            self.dc_block_filter();
        }
        if self.rate_out2 > 0 {
            self.low_pass_real();
        }
    }
    pub fn load(&mut self, buf: &mut [u8], mute: &mut usize, offset_tuning: bool) {
        let m = (*mute).min(buf.len());
        buf[..m].fill(127);
        *mute = 0;
        if !offset_tuning {
            rotate_90(buf);
        }
        let n = buf.len().min(MAXIMUM_BUF_LENGTH);
        for (o, &b) in self.lowpassed.iter_mut().zip(&buf[..n]) {
            *o = i16::from(b) - 127;
        }
        self.lp_len = n;
    }
    pub fn output(&self) -> Vec<u8> {
        self.result[..self.result_len]
            .iter()
            .flat_map(|s| s.to_le_bytes())
            .collect()
    }
}

pub struct Plan {
    pub capture_freq: u32,
    pub capture_rate: u32,
}

pub fn optimal_settings(demod: &mut Demod, freq: i32, offset_tuning: bool, edge: i32) -> Plan {
    demod.downsample = 1_000_000 / demod.rate_in + 1;
    if demod.downsample_passes > 0 {
        demod.downsample_passes = f64::from(demod.downsample).log2() as i32 + 1;
        demod.downsample = 1 << demod.downsample_passes;
    }
    let capture_rate = demod.downsample * demod.rate_in;
    let mut capture_freq = freq;
    if !offset_tuning {
        capture_freq += capture_rate / 4;
    }
    capture_freq += edge * demod.rate_in / 2;
    demod.output_scale = ((1 << 15) / (128 * demod.downsample)).max(1);
    if demod.mode == Mode::Fm {
        demod.output_scale = 1;
    }
    Plan {
        capture_freq: capture_freq as u32,
        capture_rate: capture_rate as u32,
    }
}

pub fn frequency_range(freqs: &mut Vec<u32>, arg: &str) {
    let parts: Vec<&str> = arg.splitn(3, ':').collect();
    match parts.len() {
        1 => freqs.push(atofs(parts[0]) as u32),
        2 => {
            freqs.push(atofs(parts[0]) as u32);
            freqs.push(atofs(parts[1]) as u32);
        }
        _ => {
            let (start, stop, step) = (
                atofs(parts[0]) as i32,
                atofs(parts[1]) as i32,
                atofs(parts[2]) as i32,
            );
            let mut i = start;
            while i <= stop {
                freqs.push(i as u32);
                if freqs.len() >= FREQUENCIES_LIMIT || step <= 0 {
                    break;
                }
                i += step;
            }
        }
    }
}

pub fn main(args: Vec<String>) -> i32 {
    let (options, operands) = getopt("rtl_fm", &args[1..], "d:f:g:s:b:l:o:t:r:p:E:F:A:M:hT");
    let mut demod = Demod::default();
    let mut device = None;
    let mut freqs = Vec::new();
    let mut gain = AUTO_GAIN;
    let mut output_rate = DEFAULT_SAMPLE_RATE;
    let mut ppm = 0;
    let mut edge = 0;
    let mut direct = 0;
    let mut offset_tuning = false;
    let mut wb_mode = false;
    let mut bias = false;
    for o in options {
        let arg = o.arg.clone().unwrap_or_default();
        match o.flag {
            'd' => device = Some(device_search(&arg)),
            'f' => {
                if freqs.len() >= FREQUENCIES_LIMIT {
                    continue;
                }
                if arg.contains(':') {
                    frequency_range(&mut freqs, &arg);
                } else {
                    freqs.push(atofs(&arg) as u32);
                }
            }
            'g' => gain = (atof(&arg) * 10.) as i32,
            'l' => demod.squelch_level = atof(&arg) as i32,
            's' => {
                demod.rate_in = atofs(&arg) as u32 as i32;
                demod.rate_out = demod.rate_in;
            }
            'r' => {
                output_rate = atofs(&arg) as i32;
                demod.rate_out2 = output_rate;
            }
            'o' => {
                eprintln!("Warning: -o is very buggy");
                demod.post_downsample = atof(&arg) as i32;
                if !(1..=MAXIMUM_OVERSAMPLE).contains(&demod.post_downsample) {
                    eprintln!("Oversample must be between 1 and {MAXIMUM_OVERSAMPLE}");
                }
            }
            't' => {
                demod.conseq_squelch = atof(&arg) as i32;
                if demod.conseq_squelch < 0 {
                    demod.conseq_squelch = -demod.conseq_squelch;
                    demod.terminate_on_squelch = true;
                }
            }
            'p' => ppm = atoi(&arg),
            'E' => match arg.as_str() {
                "edge" => edge = 1,
                "dc" => demod.dc_block = true,
                "deemp" => demod.deemph = true,
                "direct" => direct = 1,
                "direct2" => direct = 2,
                "offset" => offset_tuning = true,
                _ => {}
            },
            'F' => {
                demod.downsample_passes = 1;
                demod.comp_fir_size = atoi(&arg);
            }
            'A' => match arg.as_str() {
                "std" => demod.custom_atan = Atan::Std,
                "fast" => demod.custom_atan = Atan::Fast,
                "lut" => demod.enable_lut(),
                _ => {}
            },
            'M' => match arg.as_str() {
                "fm" => demod.mode = Mode::Fm,
                "raw" => demod.mode = Mode::Raw,
                "am" => demod.mode = Mode::Am,
                "usb" => demod.mode = Mode::Usb,
                "lsb" => demod.mode = Mode::Lsb,
                "wbfm" => {
                    wb_mode = true;
                    demod.mode = Mode::Fm;
                    demod.rate_in = 170_000;
                    demod.rate_out = 170_000;
                    demod.rate_out2 = 32000;
                    demod.custom_atan = Atan::Fast;
                    demod.deemph = true;
                    demod.squelch_level = 0;
                }
                _ => {}
            },
            'T' => bias = true,
            _ => usage(),
        }
    }
    if !(1..=MAXIMUM_OVERSAMPLE).contains(&demod.post_downsample) {
        demod.post_downsample = demod.post_downsample.clamp(1, MAXIMUM_OVERSAMPLE);
    }
    demod.rate_in *= demod.post_downsample;
    if output_rate == 0 {
        output_rate = demod.rate_out;
    }
    let _ = output_rate;
    if freqs.is_empty() {
        eprintln!("Please specify a frequency.");
        std::process::exit(1);
    }
    if freqs.len() >= FREQUENCIES_LIMIT {
        eprintln!("Too many channels, maximum {FREQUENCIES_LIMIT}.");
        std::process::exit(1);
    }
    if freqs.len() > 1 && demod.squelch_level == 0 {
        eprintln!("Please specify a squelch level.  Required for scanning multiple frequencies.");
        std::process::exit(1);
    }
    if demod.rate_in <= 0 {
        usage();
    }
    if freqs.len() > 1 {
        demod.terminate_on_squelch = false;
    }
    let filename = operands.first().cloned().unwrap_or_else(|| "-".into());
    let buf_len = LCM_POST[demod.post_downsample as usize] * DEFAULT_BUF_LENGTH;
    let index = select_device(device);
    let mut d = open_or_exit(index);
    install_signals();
    if demod.deemph {
        demod.deemph_a =
            (1.0 / (1.0 - (-1.0 / (f64::from(demod.rate_out) * 75e-6)).exp())).round() as i32;
    }
    if gain == AUTO_GAIN {
        verbose_auto_gain(&mut d);
    } else {
        let gain = nearest_gain(&mut d, gain);
        verbose_gain_set(&mut d, gain);
    }
    let _ = d.set_bias(bias);
    if bias {
        eprintln!("activated bias-T on GPIO PIN 0");
    }
    verbose_ppm_set(&mut d, ppm);
    let mut file = match output(&filename) {
        Ok(file) => file,
        Err(_) => {
            eprintln!("Failed to open {filename}");
            std::process::exit(1);
        }
    };
    verbose_reset_buffer(&mut d);
    if wb_mode {
        for f in &mut freqs {
            *f = f.wrapping_add(16000);
        }
    }
    let plan = optimal_settings(&mut demod, freqs[0] as i32, offset_tuning, edge);
    if direct != 0 {
        verbose_direct_sampling(&mut d, direct);
    }
    if offset_tuning {
        verbose_offset_tuning(&mut d);
    }
    verbose_set_frequency(&mut d, plan.capture_freq);
    eprintln!("Oversampling input by: {}x.", demod.downsample);
    eprintln!("Oversampling output by: {}x.", demod.post_downsample);
    eprintln!(
        "Buffer size: {:.2}ms",
        1000. * 0.5 * buf_len as f32 / plan.capture_rate as f32
    );
    verbose_set_sample_rate(&mut d, plan.capture_rate);
    eprintln!(
        "Output at {} Hz.",
        (demod.rate_in / demod.post_downsample) as u32
    );
    let stream = match async_stream(&d, 0, buf_len) {
        Ok(stream) => stream,
        Err(error) => {
            eprintln!("{error:#}");
            return 1;
        }
    };
    let (tx, blocks) = mpsc::sync_channel::<Vec<u8>>(64);
    let usb = std::thread::spawn(move || {
        let mut stream = stream;
        stream.run(&EXIT, &mut |data| {
            let _ = tx.try_send(data.to_vec());
            !exiting()
        })
    });
    let mut mute = 0;
    let mut now = 0;
    let mut code = 0;
    while !exiting() {
        let mut block = match blocks.recv_timeout(Duration::from_millis(100)) {
            Ok(block) => block,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        demod.load(&mut block, &mut mute, offset_tuning);
        demod.full_demod();
        if demod.squelch_level != 0 && demod.squelch_hits > demod.conseq_squelch {
            demod.squelch_hits = demod.conseq_squelch + 1;
            if demod.terminate_on_squelch {
                request_exit();
                break;
            }
            if freqs.len() > 1 {
                now = (now + 1) % freqs.len();
                let plan = optimal_settings(&mut demod, freqs[now] as i32, offset_tuning, edge);
                if d.set_frequency(plan.capture_freq).is_err() {
                    d.center_hz = 0;
                }
                while blocks.try_recv().is_ok() {}
                mute = BUFFER_DUMP;
            }
            continue;
        }
        if file.write_all(&demod.output()).is_err() {
            request_exit();
        }
    }
    EXIT.store(true, Ordering::Relaxed);
    if let Ok(Err(error)) = usb.join() {
        eprintln!("{error:#}");
        code = 1;
    }
    let _ = file.flush();
    if exiting() && code == 0 {
        eprintln!("\nUser cancel, exiting...");
    } else {
        eprintln!("\nLibrary error {}, exiting...", -code);
    }
    code
}

pub fn trace(args: &[String], data: &[u8], block: usize) -> Vec<u8> {
    let mut demod = Demod::default();
    let (mut offset_tuning, mut freq) = (false, 100_000_000);
    for pair in args.chunks(2) {
        let v = pair.get(1).map(String::as_str).unwrap_or("");
        match pair[0].as_str() {
            "-s" => {
                demod.rate_in = atofs(v) as i32;
                demod.rate_out = demod.rate_in;
            }
            "-r" => demod.rate_out2 = atofs(v) as i32,
            "-o" => demod.post_downsample = atoi(v),
            "-l" => demod.squelch_level = atoi(v),
            "-F" => {
                demod.downsample_passes = 1;
                demod.comp_fir_size = atoi(v);
            }
            "-A" => match v {
                "fast" => demod.custom_atan = Atan::Fast,
                "lut" => demod.enable_lut(),
                _ => {}
            },
            "-M" => {
                demod.mode = match v {
                    "am" => Mode::Am,
                    "usb" => Mode::Usb,
                    "lsb" => Mode::Lsb,
                    "raw" => Mode::Raw,
                    _ => Mode::Fm,
                }
            }
            "-E" => match v {
                "deemp" => demod.deemph = true,
                "dc" => demod.dc_block = true,
                "offset" => offset_tuning = true,
                _ => {}
            },
            "-f" => freq = atofs(v) as i32,
            _ => {}
        }
    }
    demod.rate_in *= demod.post_downsample;
    if demod.deemph {
        demod.deemph_a =
            (1.0 / (1.0 - (-1.0 / (f64::from(demod.rate_out) * 75e-6)).exp())).round() as i32;
    }
    optimal_settings(&mut demod, freq, offset_tuning, 0);
    let mut out = Vec::new();
    let mut mute = BUFFER_DUMP;
    for chunk in data.chunks_exact(block) {
        let mut buf = chunk.to_vec();
        demod.load(&mut buf, &mut mute, offset_tuning);
        demod.full_demod();
        if demod.squelch_level != 0 && demod.squelch_hits > demod.conseq_squelch {
            demod.squelch_hits = demod.conseq_squelch + 1;
            continue;
        }
        out.extend(demod.output());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn helpers_match_c_integer_semantics() {
        assert_eq!(fast_atan2(0, 0), 0);
        assert_eq!(fast_atan2(100, 100), 1 << 12);
        assert_eq!(fast_atan2(-100, 100), -(1 << 12));
        assert_eq!(fast_atan2(0, -5), 1 << 14);
        let lut = atan_lut();
        assert_eq!(polar_disc_lut(&lut, 0, 0, 1, 0), 0);
        assert_eq!(polar_disc_lut(&lut, 0, 1, 1, 0), 1 << 13);
        assert_eq!(c_i32(f64::NAN), i32::MIN);
        let mut b = [0, 1, 2, 3, 4, 5, 6, 7];
        rotate_90(&mut b);
        assert_eq!(b, [0, 1, 252, 2, 251, 250, 7, 249]);
        let mut freqs = Vec::new();
        frequency_range(&mut freqs, "118M:118.1M:25k");
        assert_eq!(
            freqs,
            vec![
                118_000_000,
                118_025_000,
                118_050_000,
                118_075_000,
                118_100_000
            ]
        );
        frequency_range(&mut freqs, "1M:2M");
        assert_eq!(freqs.len(), 7);
    }
    #[test]
    fn wbfm_plan_matches_upstream() {
        let mut d = Demod {
            rate_in: 170_000,
            ..Demod::default()
        };
        let plan = optimal_settings(&mut d, 100_016_000, false, 0);
        assert_eq!(d.downsample, 6);
        assert_eq!(plan.capture_rate, 1_020_000);
        assert_eq!(plan.capture_freq, 100_271_000);
    }
}
