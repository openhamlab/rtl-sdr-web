//! Rafael Micro R820T/R828D driver, ported from rtl-sdr-blog/tuner_r82xx.c.
// Copyright (C) 2013 Mauro Carvalho Chehab and Steve Markgraf.
// Rust port and validation: 2026 rtl-sdr-rust contributors.
// SPDX-License-Identifier: GPL-2.0-or-later
use crate::device::Model;
use anyhow::{ensure, Result};

pub trait TunerBus {
    fn i2c_write(&mut self, addr: u8, data: &[u8]) -> Result<()>;
    fn i2c_read(&mut self, addr: u8, data: &mut [u8]) -> Result<()>;
    fn gpio(&mut self, pin: u8, high: bool) -> Result<()>;
}

const INITIAL: [u8; 30] = [
    0x83, 0x30, 0x75, 0xc0, 0x40, 0xd6, 0x6c, 0xf5, 0x63, 0x75, 0x68, 0x6c, 0x83, 0x80, 0, 0x0f, 0,
    0xc0, 0x30, 0x48, 0xcc, 0x60, 0, 0x54, 0xae, 0x4a, 0xc0, 0, 0, 0,
];
const RANGES: &[(u32, u8, u8, u8, u8)] = &[
    (0, 8, 2, 0xdf, 2),
    (50, 8, 2, 0xbe, 2),
    (55, 8, 2, 0x8b, 2),
    (60, 8, 2, 0x7b, 2),
    (65, 8, 2, 0x69, 2),
    (70, 8, 2, 0x58, 2),
    (75, 0, 2, 0x44, 2),
    (80, 0, 2, 0x44, 2),
    (90, 0, 2, 0x34, 1),
    (100, 0, 2, 0x34, 1),
    (110, 0, 2, 0x24, 1),
    (120, 0, 2, 0x24, 1),
    (140, 0, 2, 0x14, 1),
    (180, 0, 2, 0x13, 0),
    (220, 0, 2, 0x13, 0),
    (250, 0, 2, 0x11, 0),
    (280, 0, 2, 0, 0),
    (310, 0, 0x41, 0, 0),
    (450, 0, 0x41, 0, 0),
    (588, 0, 0x40, 0, 0),
    (650, 0, 0x40, 0, 0),
];
pub const GAINS: &[i32] = &[
    0, 9, 14, 27, 37, 77, 87, 125, 144, 157, 166, 197, 207, 229, 254, 280, 297, 328, 338, 364, 372,
    386, 402, 421, 434, 439, 445, 480, 496,
];

pub struct R82xx {
    pub addr: u8,
    pub xtal: u32,
    pub if_hz: u32,
    pub dithering: bool,
    model: Model,
    regs: [u8; 30],
    input: u8,
    initialized: bool,
}
impl R82xx {
    pub fn new(addr: u8, model: Model) -> Self {
        Self {
            addr,
            xtal: if addr == 0x74 && model != Model::BlogV4 {
                16_000_000
            } else {
                28_800_000
            },
            if_hz: 3_570_000,
            dithering: true,
            model,
            regs: INITIAL,
            input: 0,
            initialized: false,
        }
    }
    fn write(&mut self, bus: &mut impl TunerBus, reg: u8, value: u8) -> Result<()> {
        ensure!((5..35).contains(&reg), "invalid R82xx shadow register");
        bus.i2c_write(self.addr, &[reg, value])?;
        self.regs[usize::from(reg - 5)] = value;
        Ok(())
    }
    fn mask(&mut self, bus: &mut impl TunerBus, reg: u8, value: u8, mask: u8) -> Result<()> {
        ensure!((5..35).contains(&reg), "invalid R82xx register mask");
        self.write(
            bus,
            reg,
            (self.regs[usize::from(reg - 5)] & !mask) | (value & mask),
        )
    }
    fn read(&self, bus: &mut impl TunerBus, len: usize) -> Result<Vec<u8>> {
        let mut data = vec![0; len];
        bus.i2c_write(self.addr, &[0])?;
        bus.i2c_read(self.addr, &mut data)?;
        for v in &mut data {
            *v = v.reverse_bits();
        }
        Ok(data)
    }
    pub fn init(&mut self, bus: &mut impl TunerBus) -> Result<()> {
        for (i, chunk) in INITIAL.chunks(7).enumerate() {
            let mut data = vec![5 + (i * 7) as u8];
            data.extend_from_slice(chunk);
            bus.i2c_write(self.addr, &data)?;
        }
        self.regs = INITIAL;
        self.mask(bus, 0x0c, 0, 0x0f)?;
        self.mask(bus, 0x13, 49, 0x3f)?;
        self.mask(bus, 0x1d, 0, 0x38)?;
        self.if_hz = 3_570_000;
        let mut calibration = 0;
        for _ in 0..2 {
            self.mask(bus, 0x0b, 0x6b, 0x60)?;
            self.mask(bus, 0x0f, 4, 4)?;
            self.mask(bus, 0x10, 0, 3)?;
            self.pll(bus, 56_000_000)?;
            self.mask(bus, 0x0b, 0x10, 0x10)?;
            self.mask(bus, 0x0b, 0, 0x10)?;
            self.mask(bus, 0x0f, 0, 4)?;
            calibration = self.read(bus, 5)?[4] & 15;
            if calibration != 0 && calibration != 15 {
                break;
            }
        }
        if calibration == 15 {
            calibration = 0;
        }
        for (reg, value, mask) in [
            (0x0a, 0x10 | calibration, 0x1f),
            (0x0b, 0x6b, 0xef),
            (7, 0, 0x80),
            (6, 0x30, 0x30),
            (0x1e, 0x60, 0x60),
            (5, 0x80, 0x80),
            (0x1f, 0, 0x80),
            (0x0f, 0, 0x80),
            (0x19, 0x60, 0x60),
            (0x1d, 0xe5, 0xc7),
            (0x1c, 0x24, 0xf8),
        ] {
            self.mask(bus, reg, value, mask)?;
        }
        self.write(bus, 0x0d, 0x53)?;
        self.write(bus, 0x0e, 0x75)?;
        for (reg, value, mask) in [
            (5, 0, 0x60),
            (6, 0, 8),
            (0x11, 0x38, 0x38),
            (0x17, 0xa0, 0x30),
            (0x0a, 0x40, 0x60),
            (0x1d, 0, 0x38),
            (0x1c, 0, 4),
            (6, 0, 0x40),
            (0x1a, 0x30, 0x30),
            (0x1d, 0x18, 0x38),
            (0x1c, 0x24, 4),
            (0x1e, 14, 0x1f),
            (0x1a, 0x20, 0x30),
        ] {
            self.mask(bus, reg, value, mask)?;
        }
        self.input = 0;
        self.initialized = true;
        Ok(())
    }
    fn mux(&mut self, bus: &mut impl TunerBus, freq: u32) -> Result<()> {
        let &(_, open, mux, filter, _) = RANGES
            .iter()
            .rev()
            .find(|r| freq / 1_000_000 >= r.0)
            .unwrap();
        for (reg, value, mask) in [
            (0x17, open, 8),
            (0x1a, mux, 0xc3),
            (0x10, 0, 0x0b),
            (8, 0, 0x3f),
            (9, 0, 0x3f),
        ] {
            self.mask(bus, reg, value, mask)?;
        }
        self.write(bus, 0x1b, filter)
    }
    fn pll(&mut self, bus: &mut impl TunerBus, freq: u32) -> Result<()> {
        let dither = if self.dithering { 0 } else { 0x10 };
        self.mask(bus, 0x10, 0, 0x10)?;
        self.mask(bus, 0x1a, 0, 0x0c)?;
        self.write(bus, 0x12, 6 | dither)?;
        let khz = (freq + 500) / 1000;
        let mix = (1u32..=6)
            .map(|n| 1 << n)
            .find(|m| (1_770_000..3_540_000).contains(&(khz * m)))
            .ok_or_else(|| anyhow::anyhow!("no PLL divider for {freq} Hz"))?;
        let power = if self.addr == 0x74 || self.model == Model::BlogV4Lite {
            1
        } else {
            2
        };
        let fine = (self.read(bus, 5)?[4] & 0x30) >> 4;
        let mut div = mix.trailing_zeros() as i32 - 1;
        if fine > power {
            div -= 1;
        } else if fine < power {
            div += 1;
        }
        self.mask(bus, 0x10, (div as u8).wrapping_shl(5), 0xe0)?;
        let vco = u64::from(freq) * u64::from(mix);
        let integer = (vco / (2 * u64::from(self.xtal))) as u8;
        ensure!(
            (13..=(128 / power) - 1).contains(&integer),
            "PLL integer divider out of range"
        );
        let ni = (integer - 13) / 4;
        let si = integer - 4 * ni - 13;
        self.write(bus, 0x14, ni + (si << 6))?;
        let mut fraction = ((vco - 2 * u64::from(self.xtal) * u64::from(integer)) / 1000) as u32;
        self.mask(
            bus,
            0x12,
            if fraction == 0 { 8 | dither } else { dither },
            0x18,
        )?;
        let reference = (self.xtal + 500) / 1000;
        let mut n = 2_u32;
        let mut sdm = 0_u16;
        while fraction > 1 && n <= 0x8000 {
            let step = 2 * reference / n;
            if fraction > step {
                sdm = sdm.wrapping_add((32768 / (n / 2)) as u16);
                fraction -= step;
            }
            n <<= 1;
        }
        self.write(bus, 0x16, (sdm >> 8) as u8)?;
        self.write(bus, 0x15, sdm as u8)?;
        for retry in 0..2 {
            if self.read(bus, 3)?[2] & 0x40 != 0 {
                self.mask(bus, 0x1a, 8, 8)?;
                return Ok(());
            }
            if retry == 0 {
                self.write(bus, 0x12, 6 | dither)?;
            }
        }
        anyhow::bail!("R82xx PLL did not lock at {freq} Hz")
    }
    pub fn tune(&mut self, bus: &mut impl TunerBus, hz: u32) -> Result<()> {
        let blog = matches!(self.model, Model::BlogV4 | Model::BlogV4Lite);
        let rf = if blog && hz < 28_800_000 {
            hz + 28_800_000
        } else {
            hz
        };
        let lo = rf
            .checked_add(self.if_hz)
            .ok_or_else(|| anyhow::anyhow!("tuner frequency overflow"))?;
        self.mux(bus, lo)?;
        self.mask(bus, 0x0c, 8, 0x9f)?;
        self.pll(bus, lo)?;
        if self.model == Model::BlogV4 {
            let notch = if hz <= 2_200_000
                || (85_000_000..=112_000_000).contains(&hz)
                || (172_000_000..=242_000_000).contains(&hz)
            {
                0
            } else {
                8
            };
            self.mask(bus, 0x17, notch, 8)?;
        }
        if blog {
            let band = if hz <= 28_800_000 {
                1
            } else if self.model == Model::BlogV4 && hz < 250_000_000 {
                2
            } else {
                3
            };
            if band == 1 {
                self.mask(bus, 0x1a, 0x40, 0xc3)?;
                self.write(bus, 0x1b, 0)?;
            }
            if band != self.input {
                if self.model == Model::BlogV4 {
                    self.mask(bus, 6, if band == 1 { 8 } else { 0 }, 8)?;
                    self.mask(bus, 5, if band == 2 { 0x40 } else { 0 }, 0x40)?;
                } else {
                    self.mask(bus, 5, if band == 1 { 0x40 } else { 0 }, 0x40)?;
                }
                bus.gpio(5, band != 1)?;
                self.mask(bus, 5, if band == 3 { 0 } else { 0x20 }, 0x20)?;
                self.input = band;
            }
        } else if self.addr == 0x74 {
            let input = if hz > 345_000_000 { 0 } else { 0x60 };
            self.mask(bus, 5, input, 0x60)?;
            self.input = input;
        }
        Ok(())
    }
    pub fn gain(&mut self, bus: &mut impl TunerBus, gain: Option<i32>) -> Result<()> {
        if let Some(gain) = gain {
            self.mask(bus, 5, 0x10, 0x10)?;
            self.mask(bus, 7, 0, 0x10)?;
            self.read(bus, 4)?;
            self.mask(bus, 0x0c, 8, 0x9f)?;
            const LNA: [i32; 16] = [0, 9, 13, 40, 38, 13, 31, 22, 26, 31, 26, 14, 19, 5, 35, 13];
            const MIX: [i32; 16] = [0, 5, 10, 10, 19, 9, 10, 25, 17, 10, 8, 16, 13, 6, 3, -8];
            let (mut lna, mut mix, mut total) = (0, 0, 0);
            for _ in 0..15 {
                if total >= gain {
                    break;
                }
                lna += 1;
                total += LNA[lna];
                if total >= gain {
                    break;
                }
                mix += 1;
                total += MIX[mix];
            }
            self.mask(bus, 5, lna as u8, 15)?;
            self.mask(bus, 7, mix as u8, 15)?;
        } else {
            self.mask(bus, 5, 0, 0x10)?;
            self.mask(bus, 7, 0x10, 0x10)?;
            self.mask(bus, 0x0c, 0x0b, 0x9f)?;
        }
        Ok(())
    }
    pub fn bandwidth(&mut self, bus: &mut impl TunerBus, mut bw: u32) -> Result<u32> {
        const LP: [u32; 10] = [
            1_700_000, 1_600_000, 1_550_000, 1_450_000, 1_200_000, 900_000, 700_000, 550_000,
            450_000, 350_000,
        ];
        let (a, b, if_hz) = if bw > 7_000_000 {
            (0x10, 0x0b, 4_570_000)
        } else if bw > 6_000_000 {
            (0x10, 0x2a, 4_570_000)
        } else if bw > 2_430_000 {
            (0x10, 0x6b, 3_570_000)
        } else {
            let mut b = 0x80;
            let (mut intermediate, mut real) = (2_300_000, 0);
            if bw > 2_050_000 {
                bw -= 380_000;
                intermediate += 380_000;
                real += 380_000;
            } else {
                b |= 0x20;
            }
            if bw > 1_700_000 {
                bw -= 350_000;
                intermediate += 350_000;
                real += 350_000;
            } else {
                b |= 0x40;
            }
            let index = LP
                .iter()
                .position(|&v| bw > v)
                .unwrap_or(LP.len())
                .saturating_sub(1);
            b |= (15 - index) as u8;
            real += LP[index];
            (0, b, intermediate - real / 2)
        };
        self.mask(bus, 0x0a, a, 0x10)?;
        self.mask(bus, 0x0b, b, 0xef)?;
        self.if_hz = if_hz;
        Ok(if_hz)
    }
    pub fn standby(&mut self, bus: &mut impl TunerBus) -> Result<()> {
        if !self.initialized {
            return Ok(());
        }
        for (reg, value) in [
            (6, 0xb1),
            (5, 0xa0),
            (7, 0x3a),
            (8, 0x40),
            (9, 0xc0),
            (0x0a, 0x36),
            (0x0c, 0x35),
            (0x0f, 0x68),
            (0x11, 3),
            (0x17, 0xf4),
            (0x19, 0x0c),
        ] {
            self.write(bus, reg, value)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Default)]
    struct Fake {
        writes: Vec<Vec<u8>>,
        gpio: Vec<(u8, bool)>,
        lock: bool,
    }
    impl TunerBus for Fake {
        fn i2c_write(&mut self, _: u8, b: &[u8]) -> Result<()> {
            self.writes.push(b.to_vec());
            Ok(())
        }
        fn i2c_read(&mut self, _: u8, b: &mut [u8]) -> Result<()> {
            b.fill(0);
            if b.len() > 2 && self.lock {
                b[2] = 0x40u8.reverse_bits();
            }
            if b.len() > 4 {
                b[4] = 0x11u8.reverse_bits();
            }
            Ok(())
        }
        fn gpio(&mut self, p: u8, v: bool) -> Result<()> {
            self.gpio.push((p, v));
            Ok(())
        }
    }
    #[test]
    fn v4_hf_switch_and_filter_reapplied_on_every_retune() {
        let mut bus = Fake {
            lock: true,
            ..Fake::default()
        };
        let mut tuner = R82xx::new(0x74, Model::BlogV4);
        tuner.init(&mut bus).unwrap();
        tuner.tune(&mut bus, 7_100_000).unwrap();
        assert!(bus.gpio.contains(&(5, false)));
        let count = bus.gpio.len();
        bus.writes.clear();
        tuner.tune(&mut bus, 7_200_000).unwrap();
        assert_eq!(bus.gpio.len(), count);
        assert!(bus.writes.contains(&vec![0x1b, 0]));
        tuner.tune(&mut bus, 100_000_000).unwrap();
        assert_eq!(bus.gpio.last(), Some(&(5, true)));
    }
    #[test]
    fn dither_bit_survives_pll_programming_and_lock_failure_is_error() {
        let mut bus = Fake {
            lock: true,
            ..Fake::default()
        };
        let mut tuner = R82xx::new(0x34, Model::Generic);
        tuner.dithering = false;
        tuner.pll(&mut bus, 103_570_000).unwrap();
        assert!(bus
            .writes
            .iter()
            .filter(|w| w.first() == Some(&0x12))
            .all(|w| w[1] & 0x10 != 0));
        bus.lock = false;
        assert!(tuner.pll(&mut bus, 103_570_000).is_err());
    }
    #[test]
    fn bandwidth_extremes_do_not_underflow() {
        let mut bus = Fake::default();
        let mut tuner = R82xx::new(0x34, Model::Generic);
        for bw in [0, 350000, 1700000, 2430000, 2430001, 8000000] {
            assert!(tuner.bandwidth(&mut bus, bw).is_ok());
        }
    }
}
