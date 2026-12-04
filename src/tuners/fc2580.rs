//! FCI FC2580, translated from rtl-sdr-blog/tuner_fc2580.c.
// Upstream's driver derives from the Terratec Linux kernel driver.
// Rust translation: 2026 rtl-sdr-rust contributors. GPL-2.0-or-later.
use super::{read, sequence, write};
use crate::tuner::TunerBus;
use anyhow::Result;
const ADDR: u8 = 0xac;
const XTAL: u32 = 16384; // kHz; upstream uses this dedicated fixed tuner crystal.
pub fn init(bus: &mut impl TunerBus) -> Result<()> {
    sequence(
        bus,
        ADDR,
        &[
            (0, 0),
            (0x12, 0x86),
            (0x14, 0x5c),
            (0x16, 0x3c),
            (0x1f, 0xd2),
            (9, 0xd7),
            (0xb, 0xd5),
            (0xc, 0x32),
            (0xe, 0x43),
            (0x21, 0xa),
            (0x22, 0x82),
            (0x45, 0x20),
            (0x4c, 2),
            (0x3f, 0x88),
            (2, 0xe),
            (0x58, 0x14),
        ],
    )?;
    filter(bus, 8)
}
pub fn filter(bus: &mut impl TunerBus, bw: u8) -> Result<()> {
    let (r36, scale, r39) = match bw {
        1 => (0x1c, 4151, 0),
        6 => (0x18, 4400, 0),
        7 => (0x18, 3910, 0x80),
        _ => (0x18, 3300, 0x80),
    };
    sequence(
        bus,
        ADDR,
        &[
            (0x36, r36),
            (0x37, (scale * XTAL / 1_000_000) as u8),
            (0x39, r39),
            (0x2e, 9),
        ],
    )?;
    for _ in 0..5 {
        if read(bus, ADDR, 0x2f)? & 0xc0 == 0xc0 {
            break;
        }
        sequence(bus, ADDR, &[(0x2e, 1), (0x2e, 9)])?;
    }
    write(bus, ADDR, 0x2e, 1)
}
pub fn tune(bus: &mut impl TunerBus, hz: u32) -> Result<()> {
    let khz = (hz + 500) / 1000;
    let band = if khz > 1_000_000 {
        2
    } else if khz > 400_000 {
        1
    } else {
        0
    };
    let vco = khz
        * match band {
            2 => 2,
            1 => 4,
            _ => 12,
        };
    let divider = if vco >= 2 * 76 * XTAL {
        1
    } else if vco >= 76 * XTAL {
        2
    } else {
        4
    };
    let reference = XTAL / divider;
    let integer = (vco / 2) / reference;
    let difference = vco - 2 * reference * integer;
    let shifted = difference << 16;
    let denominator = (2 * reference) >> 4;
    let mut fraction = shifted / denominator;
    if shifted - fraction * denominator >= reference >> 4 {
        fraction += 1;
    }
    let mut control = if vco >= 2_600_000 { 0x0e } else { 6 };
    match band {
        1 => {
            sequence(
                bus,
                ADDR,
                &[
                    (0x25, 0xf0),
                    (0x27, 0x77),
                    (0x28, 0x53),
                    (0x29, 0x60),
                    (0x30, 9),
                    (0x50, 0x8c),
                    (0x53, 0x50),
                    (0x5f, if khz < 538000 { 0x13 } else { 0x15 }),
                ],
            )?;
            let values = if khz < 538000 {
                [7, 6, 6, 8, 0x10, 0x12]
            } else if khz < 794000 {
                [3, 3, 3, 5, 0xc, 0xe]
            } else {
                [7, 6, 7, 9, 0x10, 0x12]
            };
            for (reg, value) in [0x61, 0x62, 0x67, 0x68, 0x69, 0x6a].into_iter().zip(values) {
                write(bus, ADDR, reg, value)?;
            }
            sequence(
                bus,
                ADDR,
                &[
                    (0x63, 0x15),
                    (0x6b, 0xb),
                    (0x6c, 0xc),
                    (0x6d, 0x78),
                    (0x6e, 0x32),
                    (0x6f, 0x14),
                ],
            )?;
            filter(bus, 8)?;
        }
        0 => {
            control |= 0x80;
            sequence(
                bus,
                ADDR,
                &[
                    (0x27, 0x77),
                    (0x28, 0x33),
                    (0x29, 0x40),
                    (0x30, 9),
                    (0x50, 0x8c),
                    (0x53, 0x50),
                    (0x5f, 0xf),
                    (0x61, 7),
                    (0x62, 0),
                    (0x63, 0x15),
                    (0x67, 3),
                    (0x68, 5),
                    (0x69, 0x10),
                    (0x6a, 0x12),
                    (0x6b, 8),
                    (0x6c, 0xa),
                    (0x6d, 0x78),
                    (0x6e, 0x32),
                    (0x6f, 0x54),
                ],
            )?;
            filter(bus, 7)?;
        }
        _ => {
            control |= 0x40;
            sequence(
                bus,
                ADDR,
                &[
                    (0x2b, 0x70),
                    (0x2c, 0x37),
                    (0x2d, 0xe7),
                    (0x30, 9),
                    (0x44, 0x20),
                    (0x50, 0x8c),
                    (0x53, 0x50),
                    (0x5f, 0xf),
                    (0x61, 0xf),
                    (0x62, 0),
                    (0x63, 0x13),
                    (0x67, 0),
                    (0x68, 2),
                    (0x69, 0xc),
                    (0x6a, 0xe),
                    (0x6b, 8),
                    (0x6c, 0xa),
                    (0x6d, 0xa0),
                    (0x6e, 0x50),
                    (0x6f, 0x14),
                ],
            )?;
            filter(bus, 1)?;
        }
    }
    sequence(
        bus,
        ADDR,
        &[
            (2, control),
            (
                0x18,
                (if divider == 1 {
                    0
                } else if divider == 2 {
                    0x10
                } else {
                    0x20
                }) + (fraction >> 16) as u8,
            ),
            (0x1a, (fraction >> 8) as u8),
            (0x1b, fraction as u8),
            (0x1c, integer as u8),
        ],
    )?;
    if band == 1 {
        write(bus, ADDR, 0x2d, if khz <= 794000 { 0x9f } else { 0x8f })?;
    }
    Ok(())
}
