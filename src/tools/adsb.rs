// Copyright (C) 2012 by Steve Markgraf <steve@steve-m.de>
// Copyright (C) 2012 by Hoernchen <la@tfc-server.de>
// Copyright (C) 2012 by Kyle Keen <keenerd@gmail.com>
// Copyright (C) 2012 by Youssef Touil <youssef@sdrsharp.com>
// Copyright (C) 2012 by Ian Gilmour <ian@sdrsharp.com>
// Rust port: 2026 rtl-sdr-rust contributors.
// SPDX-License-Identifier: GPL-2.0-or-later
use super::common::*;
use std::{
    fmt::Write as _,
    io::Write,
    sync::{atomic::Ordering, mpsc},
    time::Duration,
};

const ADSB_RATE: u32 = 2_000_000;
const ADSB_FREQ: u32 = 1_090_000_000;
const DEFAULT_ASYNC_BUF_NUMBER: usize = 12;
pub const DEFAULT_BUF_LENGTH: usize = 16 * 16384;
const AUTO_GAIN: i32 = -100;
const MESSAGEGO: u16 = 253;
const OVERWRITE: u16 = 254;
const BADSAMPLE: u16 = 255;
const PREAMBLE_LEN: usize = 16;
const LONG_FRAME: usize = 112;
const SHORT_FRAME: usize = 56;

fn usage() -> ! {
    eprint!(
        "rtl_adsb, a simple ADS-B decoder\n\n\
         Use:\trtl_adsb [-R] [-g gain] [-p ppm] [output file]\n\
         \t[-d device_index (default: 0)]\n\
         \t[-V verbove output (default: off)]\n\
         \t[-S show short frames (default: off)]\n\
         \t[-Q quality (0: no sanity checks, 0.5: half bit, 1: one bit (default), 2: two bits)]\n\
         \t[-e allowed_errors (default: 5)]\n\
         \t[-g tuner_gain (default: automatic)]\n\
         \t[-p ppm_error (default: 0)]\n\
         \t[-T enable bias-T on GPIO PIN 0 (works for rtl-sdr.com v3/v4 dongles)]\n\
         \tfilename (a '-' dumps samples to stdout)\n\
         \t (omitting the filename also uses stdout)\n\n\
         Streaming with netcat:\n\
         \trtl_adsb | netcat -lp 8080\n\
         \twhile true; do rtl_adsb | nc -lp 8080; done\n\
         Streaming with socat:\n\
         \trtl_adsb | socat -u - TCP4:sdrsharp.com:47806\n\
         \n"
    );
    std::process::exit(1);
}

pub struct Demod {
    pub quality: i32,
    pub allowed_errors: i32,
    pub short_output: bool,
    pub verbose: bool,
    squares: [u16; 256],
}

impl Default for Demod {
    fn default() -> Self {
        let mut squares = [0; 256];
        for (i, s) in squares.iter_mut().enumerate() {
            let j = (i as i32 - 127).abs();
            *s = (j * j) as u16;
        }
        Self {
            quality: 10,
            allowed_errors: 5,
            short_output: false,
            verbose: false,
            squares,
        }
    }
}

impl Demod {
    fn single_manchester(&self, a: u16, b: u16, c: u16, d: u16) -> u16 {
        let bit_p = a > b;
        let bit = c > d;
        match self.quality {
            0 => return u16::from(bit),
            5 => {
                if (bit && bit_p && b > c) || (!bit && !bit_p && b < c) {
                    return BADSAMPLE;
                }
                return u16::from(bit);
            }
            10 => {
                return match (bit, bit_p) {
                    (true, true) if c > b => 1,
                    (true, false) if d < b => 1,
                    (false, true) if d > b => 0,
                    (false, false) if c < b => 0,
                    _ => BADSAMPLE,
                }
            }
            _ => {}
        }
        match (bit, bit_p) {
            (true, true) if c > b && d < a => 1,
            (true, false) if c > a && d < b => 1,
            (false, true) if c < a && d > b => 0,
            (false, false) if c < b && d > a => 0,
            _ => BADSAMPLE,
        }
    }
    fn preamble(buf: &[u16], i: usize) -> bool {
        let (mut low, mut high) = (0_u16, 65535_u16);
        for i2 in 0..PREAMBLE_LEN {
            match i2 {
                0 | 2 | 7 | 9 => high = buf[i + i2],
                _ => low = buf[i + i2],
            }
            if high <= low {
                return false;
            }
        }
        true
    }
    fn manchester(&self, buf: &mut [u16]) {
        let len = buf.len();
        let (mut a, mut b) = (0_u16, 0_u16);
        let maximum_i = len as i64 - 1;
        let mut i = 0_usize;
        while (i as i64) < maximum_i {
            while (i as i64) < len as i64 - PREAMBLE_LEN as i64 {
                if !Self::preamble(buf, i) {
                    i += 1;
                    continue;
                }
                a = buf[i];
                b = buf[i + 1];
                buf[i..i + PREAMBLE_LEN].fill(MESSAGEGO);
                i += PREAMBLE_LEN;
                break;
            }
            let mut i2 = i;
            let mut errors = 0;
            while (i as i64) < maximum_i {
                let mut bit = self.single_manchester(a, b, buf[i], buf[i + 1]);
                a = buf[i];
                b = buf[i + 1];
                if bit == BADSAMPLE {
                    errors += 1;
                    if errors > self.allowed_errors {
                        buf[i2] = BADSAMPLE;
                        break;
                    }
                    bit = u16::from(a > b);
                    a = 0;
                    b = 65535;
                }
                buf[i] = OVERWRITE;
                buf[i + 1] = OVERWRITE;
                buf[i2] = bit;
                i += 2;
                i2 += 1;
            }
        }
    }
    fn display(&self, frame: &[i32; 14], len: usize, out: &mut String) {
        if !self.short_output && len <= SHORT_FRAME {
            return;
        }
        let df = (frame[0] >> 3) & 0x1f;
        if self.quality == 0 && !matches!(df, 11 | 17 | 18 | 19) {
            return;
        }
        out.push('*');
        for byte in &frame[..len.div_ceil(8)] {
            let _ = write!(out, "{byte:02x}");
        }
        out.push_str(";\r\n");
        if !self.verbose {
            return;
        }
        let _ = writeln!(out, "DF={df} CA={}", frame[0] & 7);
        let _ = writeln!(
            out,
            "ICAO Address={:06x}",
            frame[1] << 16 | frame[2] << 8 | frame[3]
        );
        if len <= SHORT_FRAME {
            return;
        }
        let _ = writeln!(
            out,
            "PI=0x{:06x}",
            frame[11] << 16 | frame[12] << 8 | frame[13]
        );
        let _ = writeln!(
            out,
            "Type Code={} S.Type/Ant.={:x}",
            (frame[4] >> 3) & 0x1f,
            frame[4] & 7
        );
        let _ = writeln!(out, "--------------");
    }
    fn messages(&self, buf: &[u16], out: &mut String) {
        let len = buf.len();
        let mut i = 0;
        while i < len {
            if buf[i] > 1 {
                i += 1;
                continue;
            }
            let mut frame_len = LONG_FRAME;
            let mut data_i = 0;
            let mut frame = [0_i32; 14];
            while i < len && buf[i] <= 1 && data_i < frame_len {
                if buf[i] != 0 {
                    frame[data_i / 8] |= i32::from(1_u8 << (7 - data_i % 8));
                }
                if data_i == 7 {
                    if frame[0] == 0 {
                        break;
                    }
                    frame_len = if frame[0] & 0x80 != 0 {
                        LONG_FRAME
                    } else {
                        SHORT_FRAME
                    };
                }
                i += 1;
                data_i += 1;
            }
            if data_i >= frame_len - 1 {
                self.display(&frame, frame_len, out);
            }
            i += 1;
        }
    }
    pub fn process(&self, iq: &[u8]) -> String {
        let mut magnitudes: Vec<u16> = iq
            .chunks_exact(2)
            .map(|p| self.squares[usize::from(p[0])].wrapping_add(self.squares[usize::from(p[1])]))
            .collect();
        self.manchester(&mut magnitudes);
        let mut out = String::new();
        self.messages(&magnitudes, &mut out);
        out
    }
}

pub fn main(args: Vec<String>) -> i32 {
    let (options, operands) = getopt("rtl_adsb", &args[1..], "d:g:p:e:Q:VST");
    let mut demod = Demod::default();
    let mut device = None;
    let mut gain = AUTO_GAIN;
    let mut ppm = 0;
    let mut bias = false;
    for o in options {
        let arg = o.arg.clone().unwrap_or_default();
        match o.flag {
            'd' => device = Some(device_search(&arg)),
            'g' => gain = (atof(&arg) * 10.) as i32,
            'p' => ppm = atoi(&arg),
            'V' => demod.verbose = true,
            'S' => demod.short_output = true,
            'e' => demod.allowed_errors = atoi(&arg),
            'Q' => demod.quality = (atof(&arg) * 10.) as i32,
            'T' => bias = true,
            _ => usage(),
        }
    }
    let filename = operands.first().cloned().unwrap_or_else(|| "-".into());
    let index = select_device(device);
    let mut d = open_or_exit(index);
    install_signals();
    let mut file = match output(&filename) {
        Ok(file) => file,
        Err(_) => {
            eprintln!("Failed to open {filename}");
            std::process::exit(1);
        }
    };
    if gain == AUTO_GAIN {
        verbose_auto_gain(&mut d);
    } else {
        let gain = nearest_gain(&mut d, gain);
        verbose_gain_set(&mut d, gain);
    }
    verbose_ppm_set(&mut d, ppm);
    let _ = d.set_agc(true);
    verbose_set_frequency(&mut d, ADSB_FREQ);
    verbose_set_sample_rate(&mut d, ADSB_RATE);
    let _ = d.set_bias(bias);
    if bias {
        eprintln!("activated bias-T on GPIO PIN 0");
    }
    verbose_reset_buffer(&mut d);
    let stream = match async_stream(&d, DEFAULT_ASYNC_BUF_NUMBER, DEFAULT_BUF_LENGTH) {
        Ok(stream) => stream,
        Err(error) => {
            eprintln!("{error:#}");
            return 1;
        }
    };
    let (tx, blocks) = mpsc::sync_channel::<Vec<u8>>(32);
    let usb = std::thread::spawn(move || {
        let mut stream = stream;
        stream.run(&EXIT, &mut |data| {
            let _ = tx.try_send(data.to_vec());
            !exiting()
        })
    });
    while !exiting() {
        match blocks.recv_timeout(Duration::from_millis(100)) {
            Ok(block) => {
                let text = demod.process(&block);
                if !text.is_empty()
                    && (file.write_all(text.as_bytes()).is_err() || file.flush().is_err())
                {
                    request_exit();
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    EXIT.store(true, Ordering::Relaxed);
    let mut code = 0;
    if let Ok(Err(error)) = usb.join() {
        eprintln!("{error:#}");
        code = 1;
    }
    if exiting() && code == 0 {
        eprintln!("\nUser cancel, exiting...");
    } else {
        eprintln!("\nLibrary error {}, exiting...", -code);
    }
    code
}

#[cfg(test)]
mod tests {
    use super::*;
    fn modulate(frame: &[u8]) -> Vec<u8> {
        let mut magnitude = vec![0_u8; 400];
        for index in [0, 2, 7, 9] {
            magnitude[100 + index] = 100;
        }
        for bit in 0..frame.len() * 8 {
            let one = frame[bit / 8] & (1 << (7 - bit % 8)) != 0;
            magnitude[116 + bit * 2 + usize::from(!one)] = 100;
        }
        magnitude.into_iter().flat_map(|a| [127 + a, 127]).collect()
    }
    #[test]
    fn upstream_text_format_short_frames_and_verbose_fields() {
        let long = [
            0x8d, 0x40, 0x62, 0x1d, 0x58, 0xc3, 0x82, 0xd6, 0x90, 0xc8, 0xac, 0x28, 0x63, 0xa7,
        ];
        let mut demod = Demod {
            verbose: true,
            ..Demod::default()
        };
        let text = demod.process(&modulate(&long));
        assert!(text.starts_with("*8d40621d58c382d690c8ac2863a7;\r\nDF=17 CA=5\nICAO Address=40621d\nPI=0x2863a7\nType Code=11 S.Type/Ant.=0\n--------------\n"), "{text:?}");
        let short = [0x5d, 0x40, 0x62, 0x1d, 0x00, 0x00, 0x00];
        assert_eq!(Demod::default().process(&modulate(&short)), "");
        demod.short_output = true;
        demod.verbose = false;
        assert!(demod
            .process(&modulate(&short))
            .starts_with("*5d40621d000000;\r\n"));
    }
}
