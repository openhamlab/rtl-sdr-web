// Copyright (C) 2012 by Steve Markgraf <steve@steve-m.de>
// Rust port: 2026 rtl-sdr-rust contributors.
// SPDX-License-Identifier: GPL-2.0-or-later
use super::common::*;
use std::io::Write;

const DEFAULT_SAMPLE_RATE: u32 = 2_048_000;
const DEFAULT_BUF_LENGTH: u32 = 16 * 16384;
const MINIMAL_BUF_LENGTH: u32 = 512;
const MAXIMAL_BUF_LENGTH: u32 = 256 * 16384;

fn usage() -> ! {
    eprint!(
        "rtl_sdr, an I/Q recorder for RTL2832 based DVB-T receivers\n\n\
         Usage:\t -f frequency_to_tune_to [Hz]\n\
         \t[-s samplerate (default: 2048000 Hz)]\n\
         \t[-d device_index (default: 0)]\n\
         \t[-g gain (default: 0 for auto)]\n\
         \t[-p ppm_error (default: 0)]\n\
         \t[-b output_block_size (default: 16 * 16384)]\n\
         \t[-n number of samples to read (default: 0, infinite)]\n\
         \t[-S force sync output (default: async)]\n\
         \t[-D enable direct sampling (default: off)]\n\
         \tfilename (a '-' dumps samples to stdout)\n\n"
    );
    std::process::exit(1);
}

pub fn main(args: Vec<String>) -> i32 {
    let (options, operands) = getopt("rtl_sdr", &args[1..], "d:f:g:s:b:n:p:SD");
    let mut device = None;
    let mut frequency = 100_000_000_u32;
    let mut gain = 0;
    let mut rate = DEFAULT_SAMPLE_RATE;
    let mut ppm = 0;
    let mut block = DEFAULT_BUF_LENGTH;
    let mut bytes_to_read = 0_u32;
    let mut sync = false;
    let mut direct = false;
    for o in options {
        let arg = o.arg.as_deref().unwrap_or("");
        match o.flag {
            'd' => device = Some(device_search(arg)),
            'f' => frequency = atofs(arg) as u32,
            'g' => gain = (atof(arg) * 10.) as i32,
            's' => rate = atofs(arg) as u32,
            'p' => ppm = atoi(arg),
            'b' => block = atof(arg) as u32,
            'n' => bytes_to_read = (atof(arg) as u32).wrapping_mul(2),
            'S' => sync = true,
            'D' => direct = true,
            _ => usage(),
        }
    }
    let Some(filename) = operands.first() else {
        usage()
    };
    if !(MINIMAL_BUF_LENGTH..=MAXIMAL_BUF_LENGTH).contains(&block) {
        eprintln!("Output block size wrong value, falling back to default");
        eprintln!("Minimal length: {MINIMAL_BUF_LENGTH}");
        eprintln!("Maximal length: {MAXIMAL_BUF_LENGTH}");
        block = DEFAULT_BUF_LENGTH;
    }
    let index = select_device(device);
    let mut d = open_or_exit(index);
    install_signals();
    if direct {
        verbose_direct_sampling(&mut d, 2);
    }
    verbose_set_sample_rate(&mut d, rate);
    verbose_set_frequency(&mut d, frequency);
    if gain == 0 {
        verbose_auto_gain(&mut d);
    } else {
        let gain = nearest_gain(&mut d, gain);
        verbose_gain_set(&mut d, gain);
    }
    verbose_ppm_set(&mut d, ppm);
    let mut file = match output(filename) {
        Ok(file) => file,
        Err(_) => {
            eprintln!("Failed to open {filename}");
            return 0;
        }
    };
    verbose_reset_buffer(&mut d);
    let mut code = 0;
    if sync {
        eprintln!("Reading samples in sync mode...");
        let mut buffer = vec![0; block as usize];
        while !exiting() {
            let Ok(n) = d.read(&mut buffer) else {
                eprintln!("WARNING: sync read failed.");
                break;
            };
            let mut n = n as u32;
            if bytes_to_read > 0 && bytes_to_read < n {
                n = bytes_to_read;
                request_exit();
            }
            if file.write_all(&buffer[..n as usize]).is_err() {
                eprintln!("Short write, samples lost, exiting!");
                break;
            }
            if n < block {
                eprintln!("Short read, samples lost, exiting!");
                break;
            }
            if bytes_to_read > 0 {
                bytes_to_read -= n;
            }
        }
    } else {
        eprintln!("Reading samples in async mode...");
        let result = async_stream(&d, 0, block as usize).and_then(|mut stream| {
            stream.run(&EXIT, &mut |data| {
                if exiting() {
                    return false;
                }
                let mut length = data.len() as u32;
                if bytes_to_read > 0 && bytes_to_read < length {
                    length = bytes_to_read;
                    request_exit();
                }
                if file.write_all(&data[..length as usize]).is_err() {
                    eprintln!("Short write, samples lost, exiting!");
                    return false;
                }
                if bytes_to_read > 0 {
                    bytes_to_read -= length;
                }
                !exiting()
            })
        });
        if let Err(error) = result {
            eprintln!("{error:#}");
            code = 1;
        }
    }
    let _ = file.flush();
    if exiting() {
        eprintln!("\nUser cancel, exiting...");
    } else {
        eprintln!("\nLibrary error {}, exiting...", -code);
    }
    code
}
