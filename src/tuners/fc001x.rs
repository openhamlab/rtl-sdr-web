//! Fitipower FC0012/FC0013, translated from tuner_fc0012.c and tuner_fc0013.c.
// Copyright (C) 2012 Hans-Frieder Vogt, Steve Markgraf.
// Copyright (C) 2010 Fitipower Integrated Technology Inc.
// Rust translation: 2026 rtl-sdr-rust contributors. GPL-2.0-or-later.
use super::{mask, read, write};
use crate::tuner::TunerBus;
use anyhow::{ensure, Result};
const ADDR: u8 = 0xc6;
pub const GAINS_12: &[i32] = &[-99, -40, 71, 179, 192];
pub const GAINS_13: &[i32] = &[
    -99, -73, -65, -63, -60, -58, -54, 58, 61, 63, 65, 67, 68, 70, 71, 179, 181, 182, 184, 186,
    188, 191, 197,
];
pub fn init(bus: &mut impl TunerBus, fc13: bool) -> Result<()> {
    let values = if fc13 {
        [
            0, 9, 0x16, 0, 0, 0x17, 2, 0x2a, 0xff, 0x6e, 0xb8, 0x82, 0xfe, 1, 0, 0, 0, 0, 0, 0,
            0x50, 1,
        ]
    } else {
        [
            0, 5, 0x10, 0, 0, 0x0f, 0, 0x20, 0xff, 0x6e, 0xb8, 0x82, 0xfe, 2, 0, 0, 0, 0, 0x1f, 8,
            0, 4,
        ]
    };
    for (reg, &value) in values.iter().enumerate().skip(1) {
        write(bus, ADDR, reg as u8, value)?;
    }
    Ok(())
}
pub fn tune(bus: &mut impl TunerBus, fc13: bool, frequency: u32, clock: u32) -> Result<()> {
    if fc13 {
        let track = match frequency {
            0..=177_500_000 => 0x1c,
            177_500_001..=184_500_000 => 0x18,
            184_500_001..=191_500_000 => 0x14,
            191_500_001..=198_500_000 => 0x10,
            198_500_001..=205_500_000 => 0x0c,
            205_500_001..=219_500_000 => 8,
            219_500_001..300_000_000 => 4,
            _ => 0x1c,
        };
        mask(bus, ADDR, 0x1d, track, 0x1c)?;
        mask(
            bus,
            ADDR,
            7,
            if frequency < 300_000_000 { 0x10 } else { 0 },
            0x10,
        )?;
        mask(
            bus,
            ADDR,
            0x14,
            if frequency < 300_000_000 { 0 } else { 0x40 },
            0xe0,
        )?;
    } else {
        bus.gpio(6, frequency > 300_000_000)?;
    }
    let table = &[
        (37_084_000, 96, 0x82, 0),
        (55_625_000, 64, if fc13 { 2 } else { 0x82 }, 2),
        (74_167_000, 48, 0x42, 0),
        (111_250_000, 32, if fc13 { 0x82 } else { 0x42 }, 2),
        (148_334_000, 24, 0x22, 0),
        (222_500_000, 16, if fc13 { 0x42 } else { 0x22 }, 2),
        (296_667_000, 12, 0x12, 0),
        (445_000_000, 8, if fc13 { 0x22 } else { 0x12 }, 2),
        (593_334_000, 6, 0x0a, 0),
        (
            if fc13 { 950_000_000 } else { u32::MAX },
            4,
            if fc13 { 0x12 } else { 0x0a },
            2,
        ),
        (u32::MAX, 2, 0x0a, 2),
    ];
    let &(_, multi, r5, mut r6) = table
        .iter()
        .find(|r| frequency < r.0)
        .ok_or_else(|| anyhow::anyhow!("FC001x frequency out of range"))?;
    let vco = u64::from(frequency) * multi;
    let high = vco >= 3_060_000_000;
    if high {
        r6 |= 8;
    }
    let reference = u64::from(clock / 2);
    ensure!(reference >= 1000, "invalid FC001x clock");
    let divider = (vco + reference / 2) / reference;
    let mut pm = divider / 8;
    let mut am = divider % 8;
    if am < 2 {
        am += 8;
        ensure!(pm > 0, "invalid PLL divider");
        pm -= 1;
    }
    let (a, p) = if pm > 31 {
        (am + 8 * (pm - 31), 31)
    } else {
        (am, pm)
    };
    ensure!(
        a <= 15 && p >= 11,
        "no FC001x PLL combination for {frequency} Hz"
    );
    let fraction = (vco % reference) / 1000;
    let mut xin = ((fraction << 15) / (reference / 1000)) as u16;
    if xin >= 16384 {
        xin = xin.wrapping_add(32768);
    }
    r6 = (r6 | 0x20) & 0x3f;
    r6 |= 0x80; // 6 MHz filter, as in upstream's librtlsdr wrapper.
    let values = [a as u8, p as u8, (xin >> 8) as u8, xin as u8, r5 | 7, r6];
    for (i, value) in values.into_iter().enumerate() {
        write(bus, ADDR, i as u8 + 1, value)?;
    }
    if fc13 {
        mask(bus, ADDR, 0x11, if multi == 64 { 4 } else { 0 }, 4)?;
    }
    for value in [0x80, 0, 0] {
        write(bus, ADDR, 0x0e, value)?;
    }
    let control = read(bus, ADDR, 0x0e)? & 0x3f;
    if (high && control > 0x3c) || (!high && control < 2) {
        if high {
            r6 &= !8;
        } else {
            r6 |= 8;
        }
        write(bus, ADDR, 6, r6)?;
        write(bus, ADDR, 0x0e, 0x80)?;
        write(bus, ADDR, 0x0e, 0)?;
    }
    Ok(())
}
pub fn gain_mode(bus: &mut impl TunerBus, fc13: bool, manual: bool) -> Result<()> {
    if fc13 {
        mask(bus, ADDR, 0x0d, if manual { 8 } else { 0 }, 8)?;
        write(bus, ADDR, 0x13, 0x0a)?;
    }
    Ok(())
}
pub fn gain(bus: &mut impl TunerBus, fc13: bool, gain: i32) -> Result<()> {
    if fc13 {
        let table = &[
            (-99, 2),
            (-73, 3),
            (-65, 5),
            (-63, 4),
            (-63, 0),
            (-60, 7),
            (-58, 1),
            (-54, 6),
            (58, 15),
            (61, 14),
            (63, 13),
            (65, 12),
            (67, 11),
            (68, 10),
            (70, 9),
            (71, 8),
            (179, 23),
            (181, 22),
            (182, 21),
            (184, 20),
            (186, 19),
            (188, 18),
            (191, 17),
            (197, 16),
        ];
        let value = table
            .iter()
            .find(|r| r.0 >= gain)
            .unwrap_or(table.last().unwrap())
            .1;
        mask(bus, ADDR, 0x14, value, 0x1f)
    } else {
        let value = match gain {
            -99 => 2,
            -40 => 0,
            71 => 8,
            179 => 23,
            _ => 16,
        };
        mask(bus, ADDR, 0x13, value, 0x1f)
    }
}
