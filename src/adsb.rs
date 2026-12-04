//! Streaming 2 MS/s Mode S pulse-position decoder with CRC verification.
// Framing derived from rtl-sdr-blog/rtl_adsb.c (GPL-2.0-or-later).
// Copyright (C) 2012 Steve Markgraf, Hoernchen, Kyle Keen, Youssef Touil, Ian Gilmour.
#[derive(Default)]
pub struct Decoder {
    magnitudes: Vec<f32>,
    pub short_frames: bool,
    pub all_formats: bool,
    known: std::collections::HashMap<u32, u64>,
    consumed: u64,
}

const ICAO_LIFETIME: u64 = 60 * 2_000_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub bytes: Vec<u8>,
    pub df: u8,
    pub icao: u32,
}

impl Message {
    pub fn describe(&self) -> String {
        let b = &self.bytes;
        let mut text = format!("DF={} ICAO={:06x}", self.df, self.icao);
        if matches!(self.df, 11 | 17 | 18) {
            text += &format!(" CA={}", b[0] & 7);
        }
        if matches!(self.df, 0 | 4 | 16 | 20) {
            if let Some(feet) = altitude13(u16::from(b[2] & 0x1f) << 8 | u16::from(b[3])) {
                text += &format!(" altitude={feet}ft");
            }
        }
        if matches!(self.df, 17 | 18) && b.len() == 14 {
            let tc = b[4] >> 3;
            text += &format!(" TC={tc}");
            match tc {
                1..=4 => text += &format!(" callsign={}", callsign(&b[5..11])),
                9..=18 => {
                    if let Some(feet) = altitude12(u16::from(b[5]) << 4 | u16::from(b[6] >> 4)) {
                        text += &format!(" altitude={feet}ft");
                    }
                }
                19 => {
                    let sub = b[4] & 7;
                    if sub == 1 || sub == 2 {
                        let ew = (i32::from(b[5] & 3) << 8 | i32::from(b[6])) - 1;
                        let ns = (i32::from(b[7] & 0x7f) << 3 | i32::from(b[8] >> 5)) - 1;
                        let east = if b[5] & 4 != 0 { -ew } else { ew };
                        let north = if b[7] & 0x80 != 0 { -ns } else { ns };
                        if ew >= 0 && ns >= 0 {
                            let speed = f64::from(east).hypot(f64::from(north));
                            let track = f64::from(east)
                                .atan2(f64::from(north))
                                .to_degrees()
                                .rem_euclid(360.);
                            text += &format!(" groundspeed={speed:.0}kt track={track:.0}");
                        }
                    }
                }
                _ => {}
            }
        }
        text
    }
}

fn callsign(bytes: &[u8]) -> String {
    const CHARS: &[u8; 64] = b"#ABCDEFGHIJKLMNOPQRSTUVWXYZ##### ###############0123456789######";
    let bits = bytes.iter().fold(0_u64, |acc, &b| acc << 8 | u64::from(b));
    (0..8)
        .map(|i| char::from(CHARS[((bits >> (42 - i * 6)) & 0x3f) as usize]))
        .collect::<String>()
        .trim_end()
        .to_string()
}

fn altitude12(code: u16) -> Option<i32> {
    if code & 0x10 == 0 || code == 0 {
        return None;
    }
    let n = i32::from((code >> 5) << 4 | (code & 0xf));
    Some(n * 25 - 1000)
}

fn altitude13(code: u16) -> Option<i32> {
    if code & 0x40 != 0 || code & 0x10 == 0 || code == 0 {
        return None;
    }
    let n = i32::from((code >> 7) << 5 | ((code >> 5) & 1) << 4 | (code & 0xf));
    Some(n * 25 - 1000)
}

pub fn crc(frame: &[u8]) -> u32 {
    let mut remainder = 0_u32;
    for byte in frame {
        for bit in (0..8).rev() {
            let top = remainder & 0x800000 != 0;
            remainder = ((remainder << 1) | u32::from((byte >> bit) & 1)) & 0xffffff;
            if top {
                remainder ^= 0xfff409;
            }
        }
    }
    remainder
}

impl Decoder {
    pub fn new(short_frames: bool, all_formats: bool) -> Self {
        Self {
            short_frames,
            all_formats,
            ..Self::default()
        }
    }
    pub fn push(&mut self, iq: &[u8]) -> Vec<Vec<u8>> {
        self.messages(iq).into_iter().map(|m| m.bytes).collect()
    }
    fn verify(&mut self, frame: &[u8], at: u64) -> Option<u32> {
        let df = frame[0] >> 3;
        let remainder = crc(frame);
        let address = |f: &[u8]| u32::from(f[1]) << 16 | u32::from(f[2]) << 8 | u32::from(f[3]);
        let icao = match df {
            17 | 18 if remainder == 0 => address(frame),
            11 if remainder & !0x7f == 0 => address(frame),
            0 | 4 | 5 | 16 | 20 | 21 => {
                let seen = self.known.get(&remainder)?;
                if at.saturating_sub(*seen) > ICAO_LIFETIME {
                    return None;
                }
                return Some(remainder);
            }
            _ => return None,
        };
        self.known.insert(icao, at);
        Some(icao)
    }
    pub fn messages(&mut self, iq: &[u8]) -> Vec<Message> {
        self.magnitudes.extend(iq.chunks_exact(2).map(|p| {
            let i = f32::from(p[0]) - 127.5;
            let q = f32::from(p[1]) - 127.5;
            i * i + q * q
        }));
        let mut frames = Vec::new();
        let mut position = 0;
        while position + 16 + 224 <= self.magnitudes.len() {
            let p = &self.magnitudes[position..];
            let high = [0, 2, 7, 9].iter().map(|&i| p[i]).sum::<f32>() / 4.;
            let low = [1, 3, 4, 5, 6, 8, 10, 11, 12, 13, 14, 15]
                .iter()
                .map(|&i| p[i])
                .sum::<f32>()
                / 12.;
            if high < low * 3. || [0, 2, 7, 9].iter().any(|&i| p[i] < high * 0.4) {
                position += 1;
                continue;
            }
            let mut frame = vec![0; 14];
            let mut bits = 112;
            let mut valid = true;
            let mut bit = 0;
            while bit < bits {
                let a = p[16 + bit * 2];
                let b = p[17 + bit * 2];
                if (a - b).abs() < high * 0.08 {
                    valid = false;
                    break;
                }
                if a > b {
                    frame[bit / 8] |= 1 << (7 - bit % 8);
                }
                if bit == 7 && frame[0] & 0x80 == 0 {
                    bits = 56;
                }
                bit += 1;
            }
            frame.truncate(bits / 8);
            let at = self.consumed + position as u64;
            let wanted = match frame[0] >> 3 {
                17 | 18 => true,
                11 => self.short_frames || self.all_formats,
                _ => self.all_formats,
            };
            let icao = if valid { self.verify(&frame, at) } else { None };
            match icao {
                Some(icao) if wanted && (bits == 112 || self.short_frames) => {
                    let df = frame[0] >> 3;
                    frames.push(Message {
                        bytes: frame,
                        df,
                        icao,
                    });
                    position += 16 + bits * 2;
                }
                Some(_) => position += 16 + bits * 2,
                None => position += 1,
            }
        }
        self.magnitudes.drain(..position);
        self.consumed += position as u64;
        let now = self.consumed;
        self.known.retain(|_, seen| now - *seen <= ICAO_LIFETIME);
        frames
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn standard_adsb_crc_and_chunked_pulse_decode() {
        let frame = [
            0x8d, 0x40, 0x62, 0x1d, 0x58, 0xc3, 0x82, 0xd6, 0x90, 0xc8, 0xac, 0x28, 0x63, 0xa7,
        ];
        assert_eq!(crc(&frame), 0);
        let mut samples = vec![0_u8; 16 + 224 + 240];
        for index in [0, 2, 7, 9] {
            samples[index] = 100;
        }
        for bit in 0..112 {
            let one = frame[bit / 8] & (1 << (7 - bit % 8)) != 0;
            samples[16 + bit * 2 + usize::from(!one)] = 100;
        }
        let iq: Vec<u8> = samples.into_iter().flat_map(|a| [128 + a, 128]).collect();
        let mut decoder = Decoder::default();
        let decoded: Vec<_> = iq
            .chunks(74)
            .flat_map(|chunk| decoder.push(chunk))
            .collect();
        assert_eq!(decoded, vec![frame.to_vec()]);
        let mut corrupted = frame;
        corrupted[6] ^= 1;
        assert_ne!(crc(&corrupted), 0);
    }
    fn modulate(frame: &[u8]) -> Vec<u8> {
        let mut samples = vec![0_u8; 16 + 224 + 240];
        for index in [0, 2, 7, 9] {
            samples[index] = 100;
        }
        for bit in 0..frame.len() * 8 {
            let one = frame[bit / 8] & (1 << (7 - bit % 8)) != 0;
            samples[16 + bit * 2 + usize::from(!one)] = 100;
        }
        samples.into_iter().flat_map(|a| [128 + a, 128]).collect()
    }
    fn with_parity(mut frame: Vec<u8>, ap: u32) -> Vec<u8> {
        let n = frame.len();
        frame[n - 3..].fill(0);
        let parity = crc(&frame) ^ ap;
        frame[n - 3..].copy_from_slice(&parity.to_be_bytes()[1..]);
        frame
    }
    #[test]
    fn short_and_address_parity_formats_need_a_confirmed_aircraft() {
        let df11 = with_parity(vec![0x5d, 0x40, 0x62, 0x1d, 0, 0, 0], 0);
        let df4 = with_parity(vec![0x20, 0x00, 0x0c, 0x38, 0, 0, 0], 0x40621d);
        let stranger = with_parity(vec![0x20, 0x00, 0x0c, 0x38, 0, 0, 0], 0x123456);
        let mut decoder = Decoder::new(true, true);
        assert!(decoder.messages(&modulate(&df4)).is_empty());
        let got = decoder.messages(&modulate(&df11));
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].describe(), "DF=11 ICAO=40621d CA=5");
        let got = decoder.messages(&modulate(&df4));
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].icao, 0x40621d);
        assert_eq!(got[0].describe(), "DF=4 ICAO=40621d altitude=18800ft");
        assert!(decoder.messages(&modulate(&stranger)).is_empty());
        let mut plain = Decoder::default();
        assert!(plain.messages(&modulate(&df11)).is_empty());
    }
    #[test]
    fn extended_squitter_metadata() {
        let ident = Message {
            bytes: vec![
                0x8d, 0x48, 0x40, 0xd6, 0x20, 0x2c, 0xc3, 0x71, 0xc3, 0x2c, 0xe0, 0x57, 0x60, 0x98,
            ],
            df: 17,
            icao: 0x4840d6,
        };
        assert_eq!(
            ident.describe(),
            "DF=17 ICAO=4840d6 CA=5 TC=4 callsign=KLM1023"
        );
        let position = Message {
            bytes: vec![
                0x8d, 0x40, 0x62, 0x1d, 0x58, 0xc3, 0x82, 0xd6, 0x90, 0xc8, 0xac, 0x28, 0x63, 0xa7,
            ],
            df: 17,
            icao: 0x40621d,
        };
        assert_eq!(
            position.describe(),
            "DF=17 ICAO=40621d CA=5 TC=11 altitude=38000ft"
        );
        let velocity = Message {
            bytes: vec![
                0x8d, 0x48, 0x50, 0x20, 0x99, 0x44, 0x09, 0x94, 0x08, 0x38, 0x17, 0x5b, 0x28, 0x4f,
            ],
            df: 17,
            icao: 0x485020,
        };
        assert_eq!(
            velocity.describe(),
            "DF=17 ICAO=485020 CA=5 TC=19 groundspeed=159kt track=183"
        );
    }
}
