//! Elonics E4000, translated from rtl-sdr-blog/tuner_e4k.c.
// Copyright (C) 2011–2012 Harald Welte and Sylvain Munaut (upstream).
// Copyright (C) 2012 Hoernchen (upstream).
// Rust translation: 2026 rtl-sdr-rust contributors. GPL-2.0-or-later.
use super::{read, sequence, write};
use crate::tuner::TunerBus;
use anyhow::{ensure, Result};
const ADDR: u8 = 0xc8;
pub const GAINS: &[i32] = &[
    -10, 15, 40, 65, 90, 115, 140, 165, 190, 215, 240, 290, 340, 420,
];
fn mask(bus: &mut impl TunerBus, reg: u8, value: u8, mask: u8) -> Result<()> {
    let old = read(bus, ADDR, reg)?;
    if old & mask == value {
        return Ok(());
    }
    write(bus, ADDR, reg, (old & !mask) | (value & mask))
}
fn field(bus: &mut impl TunerBus, reg: u8, value: u8, shift: u8, width: u8) -> Result<()> {
    let _ = read(bus, ADDR, reg)?;
    mask(bus, reg, value << shift, ((1 << width) - 1) << shift)
}
fn nearest(values: &[u32], value: u32) -> usize {
    values
        .iter()
        .enumerate()
        .min_by_key(|(_, x)| x.abs_diff(value))
        .unwrap()
        .0
}
pub fn init(bus: &mut impl TunerBus) -> Result<()> {
    let _ = read(bus, ADDR, 0)?;
    sequence(
        bus,
        ADDR,
        &[
            (0, 7),
            (5, 0),
            (6, 0),
            (0x7a, 0x96),
            (0x7e, 1),
            (0x7f, 0xfe),
            (0x82, 0),
            (0x86, 0x50),
            (0x87, 0x20),
            (0x88, 1),
            (0x9f, 0x7f),
            (0xa0, 7),
            (0x1d, 0x10),
            (0x1e, 4),
            (0x1f, 0x1a),
        ],
    )?;
    mask(bus, 0x1a, 0, 15)?;
    mask(bus, 0x20, 0, 1)?;
    gain_mode(bus, false)?;
    for (stage, gain) in [(1, 6), (2, 0), (3, 0), (4, 0), (5, 9), (6, 9)] {
        if_gain(bus, stage, gain)?;
    }
    filter(bus, 0, 1_900_000)?;
    filter(bus, 2, 1_000_000)?;
    filter(bus, 1, 2_150_000)?;
    mask(bus, 0x12, 0, 0x20)?;
    for reg in [0x2d, 0x70, 0x71] {
        mask(bus, reg, 0, 3)?;
    }
    Ok(())
}
pub fn standby(bus: &mut impl TunerBus) -> Result<()> {
    mask(bus, 0, 0, 2)
}
pub fn pll(clock: u32, hz: u32) -> Result<(u8, u8, u16, u32)> {
    ensure!(
        (16_000_000..=30_000_000).contains(&clock),
        "E4000 clock must be 16–30 MHz"
    );
    let table = &[
        (72_400_000, 15, 48),
        (81_200_000, 14, 40),
        (108_300_000, 13, 32),
        (162_500_000, 12, 24),
        (216_600_000, 11, 16),
        (325_000_000, 10, 12),
        (350_000_000, 9, 8),
        (432_000_000, 3, 8),
        (667_000_000, 2, 6),
        (1_200_000_000, 1, 4),
    ];
    let &(_, register, multiplier) = table.iter().find(|r| hz < r.0).unwrap_or(&(u32::MAX, 0, 2));
    let vco = u64::from(hz) * multiplier;
    let z = vco / u64::from(clock);
    ensure!(z <= 255, "E4000 PLL integer exceeds 8 bits");
    let x = ((vco % u64::from(clock)) * 65536 / u64::from(clock)) as u16;
    let actual =
        ((u64::from(clock) * z + u64::from(clock) * u64::from(x) / 65536) / multiplier) as u32;
    Ok((register, z as u8, x, actual))
}
pub fn tune(bus: &mut impl TunerBus, hz: u32, clock: u32) -> Result<()> {
    let (register, z, x, actual) = pll(clock, hz)?;
    sequence(
        bus,
        ADDR,
        &[
            (0xd, register),
            (9, z),
            (0xa, x as u8),
            (0xb, (x >> 8) as u8),
        ],
    )?;
    let band = if actual < 140_000_000 {
        0
    } else if actual < 350_000_000 {
        1
    } else if actual < 1_135_000_000 {
        2
    } else {
        3
    };
    write(bus, ADDR, 0x78, if band == 3 { 0 } else { 3 })?;
    mask(bus, 7, 0, 6)?;
    mask(bus, 7, band << 1, 6)?;
    let index = match band {
        2 => nearest(
            &[
                360, 380, 405, 425, 450, 475, 505, 540, 575, 615, 670, 720, 760, 840, 890, 970,
            ]
            .map(|x| x * 1_000_000),
            actual,
        ),
        3 => nearest(
            &[
                1300, 1320, 1360, 1410, 1445, 1460, 1490, 1530, 1560, 1590, 1640, 1660, 1680, 1700,
                1720, 1750,
            ]
            .map(|x| x * 1_000_000),
            actual,
        ),
        _ => 0,
    };
    mask(bus, 0x10, index as u8, 15)?;
    ensure!(
        read(bus, ADDR, 7)? & 1 != 0,
        "E4000 PLL did not lock at {hz} Hz"
    );
    Ok(())
}
pub fn gain_mode(bus: &mut impl TunerBus, manual: bool) -> Result<()> {
    mask(bus, 0x1a, if manual { 0 } else { 9 }, 15)?;
    mask(bus, 0x20, u8::from(!manual), 1)?;
    if !manual {
        mask(bus, 0x24, 0, 7)?;
    }
    Ok(())
}
pub fn gain(bus: &mut impl TunerBus, gain: i32) -> Result<()> {
    let mixer = if gain > 340 { 12 } else { 4 };
    let lna = gain
        .checked_sub(mixer * 10)
        .ok_or_else(|| anyhow::anyhow!("gain overflow"))?
        .min(300);
    let table = &[
        (-50, 0),
        (-25, 1),
        (0, 4),
        (25, 5),
        (50, 6),
        (75, 7),
        (100, 8),
        (125, 9),
        (150, 10),
        (175, 11),
        (200, 12),
        (250, 13),
        (300, 14),
    ];
    let value = table
        .iter()
        .find(|r| r.0 == lna)
        .ok_or_else(|| anyhow::anyhow!("unsupported E4000 gain {gain}"))?
        .1;
    mask(bus, 0x14, value, 15)?;
    mask(bus, 0x15, u8::from(mixer == 12), 1)
}
pub fn if_gain(bus: &mut impl TunerBus, stage: u8, value: i32) -> Result<()> {
    let (values, reg, shift, width): (&[i32], u8, u8, u8) = match stage {
        1 => (&[-3, 6], 0x16, 0, 1),
        2 => (&[0, 3, 6, 9], 0x16, 1, 2),
        3 => (&[0, 3, 6, 9], 0x16, 3, 2),
        4 => (&[0, 1, 2, 2], 0x16, 5, 2),
        5 => (&[3, 6, 9, 12, 15, 15, 15, 15], 0x17, 0, 3),
        6 => (&[3, 6, 9, 12, 15, 15, 15, 15], 0x17, 3, 3),
        _ => anyhow::bail!("E4000 IF stage must be 1..6"),
    };
    let index = values
        .iter()
        .position(|&x| x == value)
        .ok_or_else(|| anyhow::anyhow!("unsupported IF gain"))?;
    mask(
        bus,
        reg,
        (index as u8) << shift,
        ((1 << width) - 1) << shift,
    )
}
fn filter(bus: &mut impl TunerBus, filter: u8, hz: u32) -> Result<()> {
    let (values, reg, shift, width): (&[u32], u8, u8, u8) = match filter {
        0 => (
            &[
                27000, 27000, 27000, 27000, 27000, 27000, 27000, 27000, 4600, 4200, 3800, 3400,
                3300, 2700, 2300, 1900,
            ],
            0x11,
            4,
            4,
        ),
        1 => (
            &[
                5500, 5300, 5000, 4800, 4600, 4400, 4300, 4100, 3900, 3800, 3700, 3600, 3400, 3300,
                3200, 3100, 3000, 2950, 2900, 2800, 2750, 2700, 2600, 2550, 2500, 2450, 2400, 2300,
                2280, 2240, 2200, 2150,
            ],
            0x12,
            0,
            5,
        ),
        _ => (
            &[
                21400, 21000, 17600, 14700, 12400, 10600, 9000, 7700, 6400, 5300, 4400, 3400, 2600,
                1800, 1200, 1000,
            ],
            0x11,
            0,
            4,
        ),
    };
    let values: Vec<_> = values.iter().map(|x| x * 1000).collect();
    field(bus, reg, nearest(&values, hz) as u8, shift, width)
}
pub fn bandwidth(bus: &mut impl TunerBus, hz: u32) -> Result<()> {
    for index in [0, 2, 1] {
        filter(bus, index, hz)?;
    }
    Ok(())
}
