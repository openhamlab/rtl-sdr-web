// Copyright (C) 2012-2014 by Steve Markgraf <steve@steve-m.de>
// Copyright (C) 2012-2014 by Kyle Keen <keenerd@gmail.com>
// Copyright (C) 2014 by Michael Tatarinov <kukabu@gmail.com>
// Rust port: 2026 rtl-sdr-rust contributors.
// SPDX-License-Identifier: GPL-2.0-or-later
use super::common::*;
use crate::tuners::TunerKind;
use std::time::{Duration, Instant};

const DEFAULT_SAMPLE_RATE: u32 = 2_048_000;
const DEFAULT_BUF_LENGTH: u32 = 16 * 16384;
const MINIMAL_BUF_LENGTH: u32 = 512;
const MAXIMAL_BUF_LENGTH: u32 = 256 * 16384;
const PPM_DUMP_TIME: u64 = 5;

fn usage() -> ! {
    eprint!(
        "rtl_test, a benchmark tool for RTL2832 based DVB-T receivers\n\n\
         Usage:\n\
         \t[-s samplerate (default: 2048000 Hz)]\n\
         \t[-d device_index (default: 0)]\n\
         \t[-t enable Elonics E4000 tuner benchmark]\n\
         \t[-p[seconds] enable PPM error measurement (default: 10 seconds)]\n\
         \t[-b output_block_size (default: 16 * 16384)]\n\
         \t[-S force sync output (default: async)]\n"
    );
    std::process::exit(1);
}

#[derive(Default)]
pub struct Underrun {
    counter: Option<u8>,
    pub total: u64,
    pub dropped: u64,
}
impl Underrun {
    pub fn check(&mut self, data: &[u8]) -> u32 {
        let mut expected = *self
            .counter
            .get_or_insert(data.first().copied().unwrap_or(0));
        let mut lost = 0_u32;
        for &b in data {
            if expected != b {
                lost += u32::from(b.abs_diff(expected));
                expected = b;
            }
            expected = expected.wrapping_add(1);
        }
        self.counter = Some(expected);
        self.total += data.len() as u64;
        self.dropped += u64::from(lost);
        lost
    }
}

struct Ppm {
    rate: u32,
    duration: u64,
    start: Option<Instant>,
    recent: Option<Instant>,
    samples: u64,
    samples_total: u64,
    interval_total: u128,
}
impl Ppm {
    fn report(samples: u64, nanos: u128, rate: u32) -> i32 {
        let real = samples as f64 * 1e9 / nanos as f64;
        (1e6 * (real / f64::from(rate) - 1.)).round() as i32
    }
    fn update(&mut self, length: usize) {
        let now = Instant::now();
        let Some(recent) = self.recent else {
            let start = *self.start.get_or_insert(now);
            if now.duration_since(start) > Duration::from_secs(PPM_DUMP_TIME) {
                self.recent = Some(now);
            }
            return;
        };
        self.samples += length as u64 / 2;
        let elapsed = now.duration_since(recent);
        if elapsed.as_secs() < self.duration {
            return;
        }
        let nanos = elapsed.as_nanos();
        self.samples_total += self.samples;
        self.interval_total += nanos;
        println!(
            "real sample rate: {} current PPM: {} cumulative PPM: {}",
            (1_000_000_000u128 * u128::from(self.samples) / nanos) as i32,
            Self::report(self.samples, nanos, self.rate),
            Self::report(self.samples_total, self.interval_total, self.rate)
        );
        self.recent = Some(now);
        self.samples = 0;
    }
}

fn e4k_benchmark(d: &mut Dongle) {
    const MHZ: u32 = 1_000_000;
    eprintln!("Benchmarking E4000 PLL...");
    let mut fails = |freqs: Vec<u32>| {
        freqs
            .into_iter()
            .find(|&f| d.set_frequency(f * MHZ).is_err())
            .map_or(0, |f| f * MHZ)
    };
    let range_start = fails((2..=70).rev().collect());
    let range_end = fails((2000..2300).collect());
    let gap_start = fails((1000..1300).collect());
    let gap_end = fails((1001..=1300).rev().collect());
    eprintln!(
        "E4K range: {} to {} MHz",
        (range_start / MHZ) as i32 + 1,
        (range_end / MHZ) as i32 - 1
    );
    eprintln!(
        "E4K L-band gap: {} to {} MHz",
        gap_start / MHZ,
        gap_end / MHZ
    );
}

pub fn main(args: Vec<String>) -> i32 {
    let (options, _) = getopt("rtl_test", &args[1..], "d:s:b:tp::Sh");
    let mut device = None;
    let mut rate = DEFAULT_SAMPLE_RATE;
    let mut block = DEFAULT_BUF_LENGTH;
    let mut tuner_benchmark = false;
    let mut ppm_duration = None;
    let mut sync = false;
    for o in options {
        let arg = o.arg.as_deref().unwrap_or("");
        match o.flag {
            'd' => device = Some(device_search(arg)),
            's' => rate = atof(arg) as u32,
            'b' => block = atof(arg) as u32,
            't' => tuner_benchmark = true,
            'p' => {
                ppm_duration = Some(o.arg.as_deref().map_or(10, |a| atoi(a).max(0) as u64));
            }
            'S' => sync = true,
            _ => usage(),
        }
    }
    if !(MINIMAL_BUF_LENGTH..=MAXIMAL_BUF_LENGTH).contains(&block) {
        eprintln!("Output block size wrong value, falling back to default");
        eprintln!("Minimal length: {MINIMAL_BUF_LENGTH}");
        eprintln!("Maximal length: {MAXIMAL_BUF_LENGTH}");
        block = DEFAULT_BUF_LENGTH;
    }
    let index = select_device(device);
    let mut d = open_or_exit(index);
    install_signals();
    let gains = d.tuner.kind.gains();
    eprint!("Supported gain values ({}): ", gains.len());
    for g in gains {
        eprint!("{:.1} ", f64::from(*g) / 10.);
    }
    eprintln!();
    verbose_set_sample_rate(&mut d, rate);
    if tuner_benchmark {
        if d.tuner.kind == TunerKind::E4000 {
            e4k_benchmark(&mut d);
        } else {
            eprintln!("No E4000 tuner found, aborting.");
        }
        return 0;
    }
    let _ = d.set_test_mode(true);
    verbose_reset_buffer(&mut d);
    if let (Some(seconds), false) = (ppm_duration, sync) {
        eprintln!("Reporting PPM error measurement every {seconds} seconds...");
        eprintln!("Press ^C after a few minutes.");
    }
    if ppm_duration.is_none() {
        eprint!(
            "\nInfo: This tool will continuously read from the device, and report if\n\
             samples get lost. If you observe no further output, everything is fine.\n\n"
        );
    }
    let mut underrun = Underrun::default();
    let mut code = 0;
    if sync {
        eprintln!("Reading samples in sync mode...");
        eprintln!("(Samples are being lost but not reported.)");
        let mut buffer = vec![0; block as usize];
        while !exiting() {
            let Ok(n) = d.read(&mut buffer) else {
                eprintln!("WARNING: sync read failed.");
                break;
            };
            if n < block as usize {
                eprintln!("Short read, samples lost, exiting!");
                break;
            }
            underrun.check(&buffer[..n]);
        }
    } else {
        eprintln!("Reading samples in async mode...");
        let mut ppm = ppm_duration.map(|duration| Ppm {
            rate,
            duration,
            start: None,
            recent: None,
            samples: 0,
            samples_total: 0,
            interval_total: 0,
        });
        let result = async_stream(&d, 0, block as usize).and_then(|mut stream| {
            stream.run(&EXIT, &mut |data| {
                let lost = underrun.check(data);
                if lost > 0 {
                    println!("lost at least {lost} bytes");
                }
                if let Some(ppm) = &mut ppm {
                    ppm.update(data.len());
                }
                !exiting()
            })
        });
        if let Err(error) = result {
            eprintln!("{error:#}");
            code = 1;
        }
    }
    let _ = d.set_test_mode(false);
    if exiting() {
        eprintln!("\nUser cancel, exiting...");
        eprintln!(
            "Samples per million lost (minimum): {}",
            (1_000_000 * underrun.dropped)
                .checked_div(underrun.total)
                .unwrap_or(0) as i32
        );
    } else {
        eprintln!("\nLibrary error {}, exiting...", -code);
    }
    code
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn underrun_counts_gaps_across_blocks() {
        let mut u = Underrun::default();
        assert_eq!(u.check(&[10, 11, 12]), 0);
        assert_eq!(u.check(&[13, 14]), 0);
        assert_eq!(u.check(&[20, 21]), 5);
        assert_eq!(u.check(&[255, 0, 1]), 233);
        assert_eq!(u.total, 10);
        assert_eq!(u.dropped, 238);
        assert_eq!(Ppm::report(2_048_000, 1_000_000_000, 2_048_000), 0);
        assert_eq!(Ppm::report(2_048_100, 1_000_000_000, 2_048_000), 49);
    }
}
