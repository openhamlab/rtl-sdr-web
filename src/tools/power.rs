// Copyright (C) 2012 by Steve Markgraf <steve@steve-m.de>
// Copyright (C) 2012 by Hoernchen <la@tfc-server.de>
// Copyright (C) 2012 by Kyle Keen <keenerd@gmail.com>
// Rust port: 2026 rtl-sdr-rust contributors.
// SPDX-License-Identifier: GPL-2.0-or-later
use super::common::*;
use std::{f64::consts::PI, io::Write, time::Duration};

const DEFAULT_BUF_LENGTH: usize = 16384;
const AUTO_GAIN: i32 = -100;
const BUFFER_DUMP: usize = 1 << 12;
const MAXIMUM_RATE: i32 = 2_800_000;
const MINIMUM_RATE: i32 = 1_000_000;
const MAX_TUNES: usize = 3000;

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
        "rtl_power, a simple FFT logger for RTL2832 based DVB-T receivers\n\n\
         Use:\trtl_power -f freq_range [-options] [filename]\n\
         \t-f lower:upper:bin_size [Hz]\n\
         \t (bin size is a maximum, smaller more convenient bins\n\
         \t  will be used.  valid range 1Hz - 2.8MHz)\n\
         \t[-i integration_interval (default: 10 seconds)]\n\
         \t (buggy if a full sweep takes longer than the interval)\n\
         \t[-1 enables single-shot mode (default: off)]\n\
         \t[-e exit_timer (default: off/0)]\n\
         \t[-d device_index (default: 0)]\n\
         \t[-g tuner_gain (default: automatic)]\n\
         \t[-p ppm_error (default: 0)]\n\
         \t[-T enable bias-T on GPIO PIN 0 (works for rtl-sdr.com v3/v4 dongles)]\n\
         \tfilename (a '-' dumps samples to stdout)\n\
         \t (omitting the filename also uses stdout)\n\
         \n\
         Experimental options:\n\
         \t[-w window (default: rectangle)]\n\
         \t (hamming, blackman, blackman-harris, hann-poisson, bartlett, youssef)\n\
         \t[-c crop_percent (default: 0%, recommended: 20%-50%)]\n\
         \t (discards data at the edges, 100% discards everything)\n\
         \t (has no effect for bins larger than 1MHz)\n\
         \t[-F fir_size (default: disabled)]\n\
         \t (enables low-leakage downsample filter,\n\
         \t  fir_size can be 0 or 9.  0 has bad roll off,\n\
         \t  try with '-c 50%')\n\
         \t[-P enables peak hold (default: off)]\n\
         \t[-D enable direct sampling (default: off)]\n\
         \t[-O enable offset tuning (default: off)]\n\
         \n\
         CSV FFT output columns:\n\
         \tdate, time, Hz low, Hz high, Hz step, samples, dbm, dbm, ...\n\n\
         Examples:\n\
         \trtl_power -f 88M:108M:125k fm_stations.csv\n\
         \t (creates 160 bins across the FM band,\n\
         \t  individual stations should be visible)\n\
         \trtl_power -f 100M:1G:1M -i 5m -1 survey.csv\n\
         \t (a five minute low res scan of nearly everything)\n\
         \trtl_power -f ... -i 15m -1 log.csv\n\
         \t (integrate for 15 minutes and exit afterwards)\n\
         \trtl_power -f ... -e 1h | gzip > log.csv.gz\n\
         \t (collect data for one hour and compress it on the fly)\n\n\
         Convert CSV to a waterfall graphic with:\n\
         \t http://kmkeen.com/tmp/heatmap.py.txt \n"
    );
    std::process::exit(1);
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Window {
    Rectangle,
    Hamming,
    Blackman,
    BlackmanHarris,
    HannPoisson,
    Youssef,
    Kaiser,
    Bartlett,
}
impl Window {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "rectangle" => Self::Rectangle,
            "hamming" => Self::Hamming,
            "blackman" => Self::Blackman,
            "blackman-harris" => Self::BlackmanHarris,
            "hann-poisson" => Self::HannPoisson,
            "youssef" => Self::Youssef,
            "kaiser" => Self::Kaiser,
            "bartlett" => Self::Bartlett,
            _ => return None,
        })
    }
    pub fn value(self, i: i32, length: i32) -> f64 {
        let n1 = f64::from(length - 1);
        let x = f64::from(i);
        let harris = || {
            0.35875 - 0.48829 * (2. * x * PI / n1).cos() + 0.14128 * (4. * x * PI / n1).cos()
                - 0.01168 * (6. * x * PI / n1).cos()
        };
        let poisson = |a: f64| {
            std::f64::consts::E.powf(-a * f64::from(((n1 - 1. - 2. * x) as i32).abs()) / n1)
        };
        match self {
            Self::Rectangle | Self::Kaiser => 1.,
            Self::Hamming => 25. / 46. - 21. / 46. * (2. * x * PI / n1).cos(),
            Self::Blackman => {
                7938. / 18608. - 9240. / 18608. * (2. * x * PI / n1).cos()
                    + 1430. / 18608. * (4. * x * PI / n1).cos()
            }
            Self::BlackmanHarris => harris(),
            Self::HannPoisson => 0.5 * (1. - (2. * PI * x / n1).cos()) * poisson(2.),
            Self::Youssef => harris() * poisson(0.0025),
            Self::Bartlett => {
                let l = f64::from(length);
                1. - ((x - n1 / 2.) / (l / 2.)).abs()
            }
        }
    }
}

pub struct Fft {
    sine: Vec<i16>,
    log2: u32,
}
impl Fft {
    pub fn new(log2: u32) -> Self {
        let n = 1usize << log2;
        let sine = (0..n * 3 / 4)
            .map(|i| (32767. * (i as f64 * 2. * PI / n as f64).sin()).round() as i32 as i16)
            .collect();
        Self { sine, log2 }
    }
    fn mpy(a: i16, b: i16) -> i16 {
        let c = (i32::from(a) * i32::from(b)) >> 14;
        ((c >> 1) + (c & 1)) as i16
    }
    pub fn transform(&self, iq: &mut [i16], m: u32) {
        let n = 1usize << m;
        let n_wave = 1usize << self.log2;
        if n > n_wave {
            return;
        }
        let mut mr = 0;
        let nn = n - 1;
        for m in 1..=nn {
            let mut l = n;
            loop {
                l >>= 1;
                if mr + l <= nn {
                    break;
                }
            }
            mr = (mr & (l - 1)) + l;
            if mr <= m {
                continue;
            }
            iq.swap(2 * m, 2 * mr);
            iq.swap(2 * m + 1, 2 * mr + 1);
        }
        let mut l = 1;
        let mut k = self.log2 as i32 - 1;
        while l < n {
            let istep = l << 1;
            for m in 0..l {
                let j = m << k;
                let wr = self.sine[j + n_wave / 4] >> 1;
                let wi = self.sine[j].wrapping_neg() >> 1;
                let mut i = m;
                while i < n {
                    let j = i + l;
                    let tr = Self::mpy(wr, iq[2 * j]).wrapping_sub(Self::mpy(wi, iq[2 * j + 1]));
                    let ti = Self::mpy(wr, iq[2 * j + 1]).wrapping_add(Self::mpy(wi, iq[2 * j]));
                    let qr = iq[2 * i] >> 1;
                    let qi = iq[2 * i + 1] >> 1;
                    iq[2 * j] = qr.wrapping_sub(tr);
                    iq[2 * j + 1] = qi.wrapping_sub(ti);
                    iq[2 * i] = qr.wrapping_add(tr);
                    iq[2 * i + 1] = qi.wrapping_add(ti);
                    i += istep;
                }
            }
            k -= 1;
            l = istep;
        }
    }
}

fn fifth_order(data: &mut [i16], start: usize, length: usize) {
    let at = |d: &[i16], i: usize| i32::from(d[start + i]);
    let (mut a, mut b, mut c, mut d, mut e, mut f) = (
        at(data, 0),
        at(data, 2),
        at(data, 4),
        at(data, 6),
        at(data, 8),
        at(data, 10),
    );
    data[start] = (((a + b) * 10 + (c + d) * 5 + d + f) >> 4) as i16;
    data[start + 2] = (((b + c) * 10 + (a + d) * 5 + e + f) >> 4) as i16;
    data[start + 4] = ((a + (b + e) * 5 + (c + d) * 10 + f) >> 4) as i16;
    let mut i = 12;
    while i < length {
        a = c;
        b = d;
        c = e;
        d = f;
        e = at(data, i - 2);
        f = at(data, i);
        data[start + i / 2] = ((a + (b + e) * 5 + (c + d) * 10 + f) >> 4) as i16;
        i += 4;
    }
}

fn remove_dc(data: &mut [i16], start: usize, length: usize) {
    let mut sum = 0_i64;
    let mut i = 0;
    while i < length {
        sum += i64::from(data[start + i]);
        i += 2;
    }
    let average = (sum / length as i64) as i16;
    if average == 0 {
        return;
    }
    let mut i = 0;
    while i < length {
        data[start + i] = data[start + i].wrapping_sub(average);
        i += 2;
    }
}

fn generic_fir(data: &mut [i16], start: usize, length: usize, fir: &[i32; 10]) {
    let mut hist = [0_i32; 9];
    for d in (0..18).step_by(2) {
        hist[d / 2] = i32::from(data[start + d]);
    }
    let mut d = 18;
    while d < length {
        let temp = i32::from(data[start + d]);
        let sum = (hist[0] + hist[8]) * fir[1]
            + (hist[1] + hist[7]) * fir[2]
            + (hist[2] + hist[6]) * fir[3]
            + (hist[3] + hist[5]) * fir[4]
            + hist[4] * fir[5];
        data[start + d] = (sum >> 15) as i16;
        hist.copy_within(1.., 0);
        hist[8] = temp;
        d += 2;
    }
}

#[derive(Debug, Clone)]
pub struct Tune {
    pub freq: i32,
    pub rate: i32,
    pub bin_e: u32,
    pub avg: Vec<i64>,
    pub samples: i32,
    pub downsample: i32,
    pub downsample_passes: i32,
    pub crop: f64,
    pub buf_len: usize,
}

#[derive(Debug)]
pub struct Plan {
    pub tunes: Vec<Tune>,
    pub bin_size: f64,
}

pub fn frequency_range(arg: &str, mut crop: f64, boxcar: bool) -> Result<Plan, String> {
    let parts: Vec<&str> = arg.splitn(3, ':').collect();
    if parts.len() < 3 {
        return Err(format!("Bad frequency range specification: {arg}"));
    }
    let lower = atofs(parts[0]) as i32;
    let upper = atofs(parts[1]) as i32;
    let max_size = atofs(parts[2]) as i32;
    let mut downsample = 1;
    let mut downsample_passes = 0;
    let mut tune_count = 0;
    let mut bw_seen = 0;
    let mut bw_used = 0;
    for i in 1..1500 {
        bw_seen = (upper - lower) / i;
        bw_used = (f64::from(bw_seen) / (1.0 - crop)) as i32;
        if bw_used > MAXIMUM_RATE {
            continue;
        }
        tune_count = i;
        break;
    }
    if bw_used < MINIMUM_RATE {
        tune_count = 1;
        downsample = MAXIMUM_RATE.checked_div(bw_used).unwrap_or(0);
        bw_used *= downsample;
    }
    if !boxcar && downsample > 1 {
        downsample_passes = f64::from(downsample).log2() as i32;
        downsample = 1 << downsample_passes;
        bw_used = (f64::from(bw_seen * downsample) / (1.0 - crop)) as i32;
    }
    let mut bin_e = 0;
    let mut bin_size = 0.;
    for i in 1..=21 {
        bin_e = i;
        bin_size = f64::from(bw_used) / f64::from((1 << i) * downsample);
        if bin_size <= f64::from(max_size) {
            break;
        }
    }
    if max_size >= MINIMUM_RATE {
        bw_seen = max_size;
        bw_used = max_size;
        tune_count = (upper - lower) / bw_seen;
        bin_e = 0;
        crop = 0.;
    }
    if tune_count < 0 || tune_count as usize > MAX_TUNES {
        return Err("Error: bandwidth too wide.".into());
    }
    let buf_len = (2 * (1usize << bin_e) * downsample.max(0) as usize).max(DEFAULT_BUF_LENGTH);
    let tunes = (0..tune_count)
        .map(|i| Tune {
            freq: lower + i * bw_seen + bw_seen / 2,
            rate: bw_used,
            bin_e,
            avg: vec![0; 1 << bin_e],
            samples: 0,
            downsample,
            downsample_passes,
            crop,
            buf_len,
        })
        .collect::<Vec<_>>();
    eprintln!("Number of frequency hops: {tune_count}");
    eprintln!("Dongle bandwidth: {bw_used}Hz");
    eprintln!("Downsampling by: {downsample}x");
    eprintln!("Cropping by: {:.2}%", crop * 100.);
    eprintln!("Total FFT bins: {}", tune_count * (1 << bin_e));
    eprintln!(
        "Logged FFT bins: {}",
        (f64::from(tune_count * (1 << bin_e)) * (1.0 - crop)) as i32
    );
    eprintln!("FFT bin size: {bin_size:.2}Hz");
    eprintln!(
        "Buffer size: {buf_len} bytes ({:.2}ms)",
        1000. * 0.5 * buf_len as f32 / bw_used as f32
    );
    Ok(Plan { tunes, bin_size })
}

pub struct Analyzer {
    pub fft: Fft,
    pub window: Vec<i32>,
    pub peak_hold: bool,
    pub boxcar: bool,
    pub fir_size: i32,
    fft_buf: Vec<i16>,
}
impl Analyzer {
    pub fn new(plan: &Plan, window: Window, peak_hold: bool, boxcar: bool, fir_size: i32) -> Self {
        let bin_e = plan.tunes.first().map_or(0, |t| t.bin_e);
        let length = 1 << bin_e;
        Self {
            fft: Fft::new(bin_e),
            window: (0..length)
                .map(|i| (256. * window.value(i, length)) as i32)
                .collect(),
            peak_hold,
            boxcar,
            fir_size,
            fft_buf: vec![0; plan.tunes.first().map_or(0, |t| t.buf_len)],
        }
    }
    fn rms(&self, ts: &mut Tune, buf: &[u8]) {
        let (mut p, mut t) = (0_i64, 0_i64);
        for &b in buf {
            let s = i64::from(b) - 127;
            t += s;
            p += s * s;
        }
        let dc = t as f64 / buf.len() as f64;
        let err = (t * 2) as f64 * dc - dc * dc * buf.len() as f64;
        p -= err.round() as i64;
        if self.peak_hold {
            ts.avg[0] = ts.avg[0].max(p);
        } else {
            ts.avg[0] += p;
        }
        ts.samples += 1;
    }
    pub fn process(&mut self, ts: &mut Tune, buf: &[u8]) {
        let buf_len = buf.len();
        let bin_len = 1usize << ts.bin_e;
        if bin_len == 1 {
            self.rms(ts, buf);
            return;
        }
        let fft_buf = &mut self.fft_buf;
        fft_buf.resize(buf_len, 0);
        for (o, &b) in fft_buf.iter_mut().zip(buf) {
            *o = i16::from(b) - 127;
        }
        let ds = ts.downsample.max(1) as usize;
        let ds_p = ts.downsample_passes;
        if self.boxcar && ds > 1 {
            let (mut j, mut j2) = (2, 0);
            while j < buf_len {
                fft_buf[j2] = fft_buf[j2].wrapping_add(fft_buf[j]);
                fft_buf[j2 + 1] = fft_buf[j2 + 1].wrapping_add(fft_buf[j + 1]);
                fft_buf[j] = 0;
                fft_buf[j + 1] = 0;
                j += 2;
                if j % (ds * 2) == 0 {
                    j2 += 2;
                }
            }
        } else if ds_p > 0 {
            let mut j = 0;
            while j < ds_p {
                let length = buf_len >> j;
                fifth_order(fft_buf, 0, length);
                fifth_order(fft_buf, 1, length - 1);
                j += 1;
            }
            if self.fir_size == 9 && ds_p <= 10 {
                let length = buf_len >> j;
                generic_fir(fft_buf, 0, length, &CIC_9_TABLES[ds_p as usize]);
                generic_fir(fft_buf, 1, length - 1, &CIC_9_TABLES[ds_p as usize]);
            }
        }
        remove_dc(fft_buf, 0, buf_len / ds);
        remove_dc(fft_buf, 1, buf_len / ds - 1);
        let mut offset = 0;
        while offset < buf_len / ds {
            for (j, &w) in self.window.iter().enumerate().take(bin_len) {
                for k in 0..2 {
                    let index = offset + j * 2 + k;
                    fft_buf[index] = (i32::from(fft_buf[index]) * w) as i16;
                }
            }
            self.fft.transform(&mut fft_buf[offset..], ts.bin_e);
            for j in 0..bin_len {
                let re = i64::from(fft_buf[offset + j * 2]);
                let im = i64::from(fft_buf[offset + j * 2 + 1]);
                let power = re * re + im * im;
                if self.peak_hold {
                    ts.avg[j] = ts.avg[j].max(power);
                } else {
                    ts.avg[j] += power;
                }
            }
            ts.samples += ds as i32;
            offset += 2 * bin_len;
        }
    }
}

pub fn csv_dbm(ts: &mut Tune) -> String {
    let len = 1usize << ts.bin_e;
    let ds = ts.downsample;
    if ts.bin_e > 0 {
        ts.avg[0] = ts.avg[1];
        let (low, high) = ts.avg.split_at_mut(len / 2);
        low.swap_with_slice(high);
    }
    let bin_count = (len as f64 * (1.0 - ts.crop)) as i32;
    let bw2 =
        ((f64::from(ts.rate) * f64::from(bin_count)) / (len as f64 * 2. * f64::from(ds))) as i32;
    let mut line = format!(
        "{}, {}, {}, {}, ",
        ts.freq - bw2,
        ts.freq + bw2,
        cfloat(f64::from(ts.rate) / (len as f64 * f64::from(ds)), 2),
        ts.samples
    );
    let dbm = |avg: i64| 10. * (avg as f64 / f64::from(ts.rate) / f64::from(ts.samples)).log10();
    let i1 = (len as f64 * ts.crop * 0.5) as usize;
    let i2 = (len - 1) as i64 - (len as f64 * ts.crop * 0.5) as i64;
    let mut i = i1 as i64;
    while i <= i2 {
        line.push_str(&cfloat(dbm(ts.avg[i as usize]), 2));
        line.push_str(", ");
        i += 1;
    }
    let last = if ts.bin_e == 0 {
        ts.avg[0]
    } else {
        ts.avg[i2.max(0) as usize]
    };
    let value = 10. * (last as f64 / (f64::from(ts.rate) * f64::from(ts.samples))).log10();
    line.push_str(&cfloat(value, 2));
    line.push('\n');
    ts.avg.fill(0);
    ts.samples = 0;
    line
}

#[allow(clippy::too_many_arguments)]
pub fn trace(
    range: &str,
    crop: f64,
    boxcar: bool,
    fir_size: i32,
    window: Window,
    peak_hold: bool,
    passes: usize,
    data: &[u8],
) -> Result<String, String> {
    let plan = frequency_range(range, crop, boxcar)?;
    let mut analyzer = Analyzer::new(&plan, window, peak_hold, boxcar, fir_size);
    let mut tunes = plan.tunes.clone();
    let mut position = 0;
    let mut read = |buf: &mut [u8]| {
        for b in buf {
            *b = data[position % data.len()];
            position += 1;
        }
    };
    let mut center = 0;
    let mut out = String::new();
    let mut buf = vec![0; tunes.first().map_or(0, |t| t.buf_len)];
    for pass in 0..passes {
        for ts in tunes.iter_mut() {
            if center != ts.freq {
                center = ts.freq;
                read(&mut [0; BUFFER_DUMP]);
            }
            read(&mut buf);
            analyzer.process(ts, &buf);
        }
        if pass % 2 == 1 || pass == passes - 1 {
            for ts in tunes.iter_mut() {
                out.push_str(&csv_dbm(ts));
            }
        }
    }
    Ok(out)
}

pub fn main(args: Vec<String>) -> i32 {
    let (options, operands) = getopt("rtl_power", &args[1..], "f:i:s:t:d:g:p:e:w:c:F:1PDOhT");
    let mut range = None;
    let mut device = None;
    let mut gain = AUTO_GAIN;
    let mut crop = 0.0;
    let mut interval = 10;
    let mut exit_after = 0_i64;
    let mut window = Window::Rectangle;
    let mut ppm = 0;
    let mut single = false;
    let mut peak_hold = false;
    let mut direct = false;
    let mut offset = false;
    let mut boxcar = true;
    let mut fir_size = 0;
    let mut bias = false;
    for o in options {
        let arg = o.arg.clone().unwrap_or_default();
        match o.flag {
            'f' => range = Some(arg),
            'd' => device = Some(device_search(&arg)),
            'g' => gain = (atof(&arg) * 10.) as i32,
            'c' => crop = atofp(&arg),
            'i' => interval = atoft(&arg).round() as i32,
            'e' => exit_after = atoft(&arg).round() as i64,
            's' | 't' => {}
            'w' => {
                if let Some(w) = Window::parse(&arg) {
                    window = w;
                }
            }
            'p' => ppm = atoi(&arg),
            '1' => single = true,
            'P' => peak_hold = true,
            'D' => direct = true,
            'O' => offset = true,
            'F' => {
                boxcar = false;
                fir_size = atoi(&arg);
            }
            'T' => bias = true,
            _ => usage(),
        }
    }
    let Some(range) = range else {
        eprintln!("No frequency range provided.");
        std::process::exit(1);
    };
    if !(0.0..=1.0).contains(&crop) {
        eprintln!("Crop value outside of 0 to 1.");
        std::process::exit(1);
    }
    let plan = match frequency_range(&range, crop, boxcar) {
        Ok(plan) => plan,
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(1);
        }
    };
    if plan.tunes.is_empty() {
        usage();
    }
    let filename = operands.first().cloned().unwrap_or_else(|| "-".into());
    interval = interval.max(1);
    eprintln!("Reporting every {interval} seconds");
    let index = select_device(device);
    let mut d = open_or_exit(index);
    install_signal_style(SignalStyle::ScanPass);
    if direct {
        verbose_direct_sampling(&mut d, 1);
    }
    if offset {
        verbose_offset_tuning(&mut d);
    }
    if gain == AUTO_GAIN {
        verbose_auto_gain(&mut d);
    } else {
        let gain = nearest_gain(&mut d, gain);
        verbose_gain_set(&mut d, gain);
    }
    verbose_ppm_set(&mut d, ppm);
    let _ = d.set_bias(bias);
    if bias {
        eprintln!("activated bias-T on GPIO PIN 0");
    }
    let mut file = match output(&filename) {
        Ok(file) => file,
        Err(_) => {
            eprintln!("Failed to open {filename}");
            std::process::exit(1);
        }
    };
    verbose_reset_buffer(&mut d);
    let mut tunes = plan.tunes.clone();
    let _ = d.set_sample_rate(tunes[0].rate as u32);
    let mut analyzer = Analyzer::new(&plan, window, peak_hold, boxcar, fir_size);
    let mut next_tick = unix_time() + i64::from(interval);
    let exit_time = (exit_after != 0).then(|| unix_time() + exit_after);
    let buf_len = tunes[0].buf_len;
    let mut buf = vec![0_u8; buf_len];
    let mut dump = vec![0_u8; BUFFER_DUMP];
    let aborted = || SIGNALS.load(std::sync::atomic::Ordering::Relaxed) >= 2;
    let mut code = 0;
    'run: while !exiting() {
        for ts in tunes.iter_mut() {
            if aborted() {
                break 'run;
            }
            if d.center_hz as i32 != ts.freq {
                if d.set_frequency(ts.freq as u32).is_err() {
                    d.center_hz = 0;
                }
                std::thread::sleep(Duration::from_millis(5));
                if d.read(&mut dump).ok() != Some(BUFFER_DUMP) {
                    eprintln!("Error: bad retune.");
                }
            }
            let n = match d.read(&mut buf) {
                Ok(n) => n,
                Err(error) => {
                    eprintln!("{error:#}");
                    code = 1;
                    break 'run;
                }
            };
            if n != buf_len {
                eprintln!("Error: dropped samples.");
            }
            analyzer.process(ts, &buf[..n]);
        }
        let now = unix_time();
        if now < next_tick {
            continue;
        }
        let stamp = local_time(now, "%Y-%m-%d, %H:%M:%S");
        for ts in tunes.iter_mut() {
            let line = csv_dbm(ts);
            if file
                .write_all(format!("{stamp}, {line}").as_bytes())
                .is_err()
            {
                request_exit();
            }
        }
        let _ = file.flush();
        while unix_time() >= next_tick {
            next_tick += i64::from(interval);
        }
        if single || exit_time.is_some_and(|t| unix_time() >= t) {
            request_exit();
        }
    }
    if exiting() {
        eprintln!("\nUser cancel, exiting...");
    } else {
        eprintln!("\nLibrary error {}, exiting...", -code);
    }
    code
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn frequency_plan_matches_upstream_examples() {
        let plan = frequency_range("88M:108M:125k", 0., true).unwrap();
        assert_eq!(plan.tunes.len(), 8);
        assert_eq!(plan.tunes[0].rate, 2_500_000);
        assert_eq!(plan.tunes[0].bin_e, 5);
        assert_eq!(plan.tunes[0].freq, 89_250_000);
        assert_eq!(plan.tunes[0].buf_len, DEFAULT_BUF_LENGTH);
        let narrow = frequency_range("100M:100.2M:1k", 0., true).unwrap();
        assert_eq!(narrow.tunes.len(), 1);
        assert_eq!(narrow.tunes[0].downsample, 14);
        assert_eq!(narrow.tunes[0].rate, 2_800_000);
        let fir = frequency_range("100M:100.2M:1k", 0., false).unwrap();
        assert_eq!(fir.tunes[0].downsample, 8);
        assert_eq!(fir.tunes[0].downsample_passes, 3);
        let rms = frequency_range("100M:1G:1M", 0., true).unwrap();
        assert_eq!(rms.tunes.len(), 900);
        assert_eq!(rms.tunes[0].bin_e, 0);
        assert!(frequency_range("100M", 0., true).is_err());
    }
    #[test]
    fn fixed_point_fft_finds_a_tone_and_csv_has_upstream_columns() {
        let fft = Fft::new(5);
        let mut iq = vec![0_i16; 64];
        for n in 0..32 {
            let phase = 2. * PI * 4. * n as f64 / 32.;
            iq[2 * n] = (8000. * phase.cos()) as i16;
            iq[2 * n + 1] = (8000. * phase.sin()) as i16;
        }
        fft.transform(&mut iq, 5);
        let power: Vec<i64> = iq
            .chunks(2)
            .map(|c| i64::from(c[0]).pow(2) + i64::from(c[1]).pow(2))
            .collect();
        let peak = (0..32).max_by_key(|&i| power[i]).unwrap();
        assert_eq!(peak, 4);
        let plan = frequency_range("99M:101M:100k", 0., true).unwrap();
        let mut analyzer = Analyzer::new(&plan, Window::Hamming, false, true, 0);
        let mut tune = plan.tunes[0].clone();
        let samples: Vec<u8> = (0..tune.buf_len)
            .map(|i| (127.5 + 60. * ((i / 2) as f64 * 0.7 + (i % 2) as f64 * PI / 2.).cos()) as u8)
            .collect();
        analyzer.process(&mut tune, &samples);
        let line = csv_dbm(&mut tune);
        let fields: Vec<&str> = line.trim_end().split(", ").collect();
        assert_eq!(fields.len(), 4 + 32 + 1);
        assert_eq!(fields[0], "99000000");
        assert_eq!(fields[2], "62500.00");
        assert!(fields[4..].iter().all(|f| f.parse::<f64>().is_ok()));
        assert_eq!(Window::parse("youssef"), Some(Window::Youssef));
        assert!((Window::Hamming.value(0, 32) - 4. / 46.).abs() < 1e-12);
        assert!((Window::Bartlett.value(0, 33) - (1. - 16. / 16.5)).abs() < 1e-12);
    }
}
