//! RTL2832U configuration and acquisition, ported from rtl-sdr-blog/librtlsdr.c.
// Copyright (C) 2012–2014 Steve Markgraf; 2012 Dimitri Stolnikov.
// Rust port and error handling changes: 2026 rtl-sdr-rust contributors.
// SPDX-License-Identifier: GPL-2.0-or-later
use crate::{
    tuner::TunerBus,
    tuners::{Tuner, TunerKind},
    usb::{DeviceInfo, Transport},
};
use anyhow::{ensure, Context, Result};

pub const XTAL: u32 = 28_800_000;
pub const FIR: [i16; 16] = [
    -54, -36, -41, -40, -32, -14, 14, 53, 101, 156, 215, 273, 327, 372, 404, 421,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Model {
    Generic,
    BlogV4,
    BlogV4Lite,
}
impl Model {
    pub fn identify(manufacturer: &str, product: &str) -> Self {
        match (manufacturer, product) {
            ("RTLSDRBlog", "Blog V4") => Self::BlogV4,
            ("RTLSDRBlog", "Blog V4L") => Self::BlogV4Lite,
            _ => Self::Generic,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirectSampling {
    Auto,
    I,
    Q,
    Off,
}

pub struct Bus<T: Transport> {
    pub transport: T,
    pub forced_bias: bool,
}
impl<T: Transport> Bus<T> {
    pub fn read(&mut self, block: u8, address: u16, data: &mut [u8]) -> Result<()> {
        let n = self
            .transport
            .control(true, address, u16::from(block) << 8, data)?;
        ensure!(
            n == data.len(),
            "short USB read: expected {}, received {n}",
            data.len()
        );
        Ok(())
    }
    pub fn write(&mut self, block: u8, address: u16, data: &[u8]) -> Result<()> {
        let mut bytes = data.to_vec();
        let n =
            self.transport
                .control(false, address, (u16::from(block) << 8) | 0x10, &mut bytes)?;
        ensure!(
            n == bytes.len(),
            "short USB write: expected {}, received {n}",
            bytes.len()
        );
        Ok(())
    }
    pub fn reg(&mut self, block: u8, address: u16) -> Result<u8> {
        let mut v = [0];
        self.read(block, address, &mut v)?;
        Ok(v[0])
    }
    pub fn set_reg(&mut self, block: u8, address: u16, value: u16, width: u8) -> Result<()> {
        ensure!(width == 1 || width == 2, "register width must be 1 or 2");
        let bytes = value.to_be_bytes();
        self.write(
            block,
            address,
            if width == 1 { &bytes[1..] } else { &bytes },
        )
    }
    pub fn demod(&mut self, page: u8, address: u8, value: u16, width: u8) -> Result<()> {
        ensure!(width == 1 || width == 2, "demod width must be 1 or 2");
        let bytes = value.to_be_bytes();
        let bytes = if width == 1 { &bytes[1..] } else { &bytes[..] };
        let n = self.transport.control(
            false,
            (u16::from(address) << 8) | 0x20,
            0x10 | u16::from(page),
            &mut bytes.to_vec(),
        )?;
        ensure!(n == bytes.len(), "short demodulator register write");
        // Readback is mandatory for RTL2832U demodulator writes.
        let n = self.transport.control(true, 0x0120, 0x0a, &mut [0])?;
        ensure!(n == 1, "short demodulator readback");
        Ok(())
    }
    pub fn repeater(&mut self, enabled: bool) -> Result<()> {
        self.demod(1, 1, if enabled { 0x18 } else { 0x10 }, 1)
    }
    pub fn gpio_output(&mut self, pin: u8) -> Result<()> {
        ensure!(pin < 8, "GPIO pin must be 0..7");
        let mask = 1 << pin;
        let direction = self.reg(2, 0x3004)?;
        self.set_reg(2, 0x3004, u16::from(direction & !mask), 1)?;
        let enable = self.reg(2, 0x3003)?;
        self.set_reg(2, 0x3003, u16::from(enable | mask), 1)
    }
    pub fn gpio_input(&mut self, pin: u8) -> Result<()> {
        ensure!(pin < 8, "GPIO pin must be 0..7");
        ensure!(
            pin != 0 || !self.forced_bias,
            "EEPROM forces bias tee on; GPIO 0 cannot be released"
        );
        let mask = 1 << pin;
        let value = self.reg(2, 0x3004)?;
        self.set_reg(2, 0x3004, u16::from(value | mask), 1)?;
        let value = self.reg(2, 0x3003)?;
        self.set_reg(2, 0x3003, u16::from(value & !mask), 1)
    }
    pub fn gpio_level(&mut self, pin: u8, high: bool) -> Result<()> {
        ensure!(pin < 8, "GPIO pin must be 0..7");
        let value = self.reg(2, 0x3001)?;
        let high = high || (pin == 0 && self.forced_bias);
        self.set_reg(
            2,
            0x3001,
            u16::from(if high {
                value | (1 << pin)
            } else {
                value & !(1 << pin)
            }),
            1,
        )
    }
    pub fn gpio_read(&mut self, pin: u8) -> Result<bool> {
        ensure!(pin < 8, "GPIO pin must be 0..7");
        Ok(self.reg(2, 0x3002)? & (1 << pin) != 0)
    }
    pub fn gpio_byte(&mut self, value: u8) -> Result<()> {
        self.set_reg(2, 0x3001, u16::from(value | u8::from(self.forced_bias)), 1)
    }
    pub fn eeprom_read(&mut self, offset: u16, data: &mut [u8]) -> Result<()> {
        ensure!(
            usize::from(offset) + data.len() <= 256,
            "EEPROM range exceeds 256 bytes"
        );
        if data.is_empty() {
            return Ok(());
        }
        self.write(6, 0xa0, &[offset as u8])?;
        for byte in data {
            self.read(6, 0xa0, std::slice::from_mut(byte))?;
        }
        Ok(())
    }
    pub fn eeprom_write(&mut self, offset: u16, data: &[u8]) -> Result<()> {
        ensure!(
            usize::from(offset) + data.len() <= 256,
            "EEPROM range exceeds 256 bytes"
        );
        let mut old = vec![0; data.len()];
        self.eeprom_read(offset, &mut old)?;
        for (i, (&before, &after)) in old.iter().zip(data).enumerate() {
            if before != after {
                self.write(6, 0xa0, &[(offset as usize + i) as u8, after])?;
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        let mut actual = vec![0; data.len()];
        self.eeprom_read(offset, &mut actual)?;
        ensure!(actual == data, "EEPROM write verification failed");
        Ok(())
    }
}
impl<T: Transport> TunerBus for Bus<T> {
    fn i2c_write(&mut self, addr: u8, data: &[u8]) -> Result<()> {
        self.write(6, addr.into(), data)
    }
    fn i2c_read(&mut self, addr: u8, data: &mut [u8]) -> Result<()> {
        self.read(6, addr.into(), data)
    }
    fn gpio(&mut self, pin: u8, high: bool) -> Result<()> {
        self.gpio_output(pin)?;
        self.gpio_level(pin, high)
    }
}

pub struct Device<T: Transport> {
    pub bus: Bus<T>,
    pub tuner: Tuner,
    pub model: Model,
    pub center_hz: u32,
    pub sample_rate: u32,
    pub ppm: i32,
    pub rtl_xtal: u32,
    pub tuner_xtal: u32,
    pub gain: i32,
    pub manual_gain: bool,
    pub bandwidth: u32,
    pub offset_hz: u32,
    direct_policy: DirectSampling,
    direct_input: u8,
}

impl Device<crate::usb::Usb> {
    pub fn open(info: &DeviceInfo, detach: bool) -> Result<Self> {
        let transport = crate::usb::Usb::open(info, detach)?;
        Self::initialize(
            transport,
            Model::identify(&info.manufacturer, &info.product),
        )
    }
}

impl<T: Transport> Device<T> {
    /// Reapply every mode after a partially completed USB configuration.
    pub fn invalidate_configuration(&mut self) {
        self.center_hz = 0;
        self.sample_rate = 0;
        self.direct_input = u8::MAX;
    }
    pub fn initialize(transport: T, model: Model) -> Result<Self> {
        let mut bus = Bus {
            transport,
            forced_bias: false,
        };
        initialize_baseband(&mut bus)?;
        bus.repeater(true)?;
        let mut probe = |addr, reg| -> Result<u8> {
            bus.i2c_write(addr, &[reg])?;
            let mut byte = [0];
            bus.i2c_read(addr, &mut byte)?;
            Ok(byte[0])
        };
        let kind = if probe(0xc8, 2).unwrap_or(0) == 0x40 {
            TunerKind::E4000
        } else if probe(0xc6, 0).unwrap_or(0) == 0xa3 {
            TunerKind::Fc0013
        } else if probe(0x34, 0).unwrap_or(0) == 0x69 {
            TunerKind::R820T
        } else if probe(0x74, 0).unwrap_or(0) == 0x69 {
            TunerKind::R828D
        } else {
            bus.gpio(4, true)?;
            bus.gpio(4, false)?;
            let mut probe = |addr, reg| -> Result<u8> {
                bus.i2c_write(addr, &[reg])?;
                let mut b = [0];
                bus.i2c_read(addr, &mut b)?;
                Ok(b[0])
            };
            if probe(0xac, 1).unwrap_or(0) & 0x7f == 0x56 {
                TunerKind::Fc2580
            } else if probe(0xc6, 0).unwrap_or(0) == 0xa1 {
                bus.gpio_output(6)?;
                TunerKind::Fc0012
            } else {
                TunerKind::Unknown
            }
        };
        let mut tuner = Tuner::new(kind, model);
        tuner.init(&mut bus).context("initialize tuner")?;
        bus.repeater(false)?;
        if kind.is_rafael() {
            bus.demod(1, 0xb1, 0x1a, 1)?;
            bus.demod(0, 0x08, 0x4d, 1)?;
            bus.demod(1, 0x15, 1, 1)?;
        }
        let mut eeprom = [0; 8];
        // Never infer forced bias from an uninitialized or failed EEPROM read.
        if bus.eeprom_read(0, &mut eeprom).is_ok() && eeprom[..2] == [0x28, 0x32] {
            bus.forced_bias = eeprom[7] & 2 == 0;
            if bus.forced_bias {
                bus.gpio(0, true)?;
            }
        }
        let tuner_xtal = tuner.xtal;
        let mut device = Self {
            bus,
            tuner,
            model,
            center_hz: 0,
            sample_rate: 0,
            ppm: 0,
            rtl_xtal: XTAL,
            tuner_xtal,
            gain: 0,
            manual_gain: false,
            bandwidth: 0,
            offset_hz: 0,
            direct_policy: DirectSampling::Auto,
            direct_input: 0,
        };
        if kind == TunerKind::Unknown {
            device.switch_direct(1)?;
        }
        device.set_if(if kind.is_rafael() { 3_570_000 } else { 0 })?;
        Ok(device)
    }
    fn with_tuner<R>(&mut self, f: impl FnOnce(&mut Tuner, &mut Bus<T>) -> Result<R>) -> Result<R> {
        self.bus.repeater(true)?;
        let result = f(&mut self.tuner, &mut self.bus);
        let cleanup = self.bus.repeater(false);
        match result {
            Ok(v) => {
                cleanup?;
                Ok(v)
            }
            Err(e) => Err(e),
        }
    }
    pub fn set_sample_rate(&mut self, requested: u32) -> Result<u32> {
        let (ratio, actual) = sample_rate_plan(requested, self.rtl_xtal)?;
        let bandwidth = if self.bandwidth > 0 {
            self.bandwidth
        } else {
            requested
        };
        let if_hz = if self.direct_input == 0 {
            self.with_tuner(|t, b| t.bandwidth(b, bandwidth))?
        } else {
            self.tuner.if_hz
        };
        self.bus.demod(1, 0x9f, (ratio >> 16) as u16, 2)?;
        self.bus.demod(1, 0xa1, ratio as u16, 2)?;
        self.set_ppm(self.ppm)?;
        self.bus.demod(1, 1, 0x14, 1)?;
        self.bus.demod(1, 1, 0x10, 1)?;
        self.sample_rate = actual;
        if self.direct_input == 0 {
            self.set_if(if_hz)?;
        }
        if self.offset_hz > 0 {
            self.set_offset_tuning(true)?;
        }
        if self.center_hz != 0 {
            self.set_frequency(self.center_hz)?;
        }
        Ok(actual)
    }
    pub fn set_frequency(&mut self, hz: u32) -> Result<()> {
        let direct = match self.direct_policy {
            DirectSampling::I => 1,
            DirectSampling::Q => 2,
            DirectSampling::Off => 0,
            DirectSampling::Auto => {
                u8::from(
                    self.tuner.kind == TunerKind::R820T
                        && self.model != Model::BlogV4Lite
                        && hz < 24_000_000,
                ) * 2
                    + u8::from(self.tuner.kind == TunerKind::Unknown)
            }
        };
        if direct != self.direct_input {
            self.switch_direct(direct)?;
        }
        if direct > 0 {
            self.set_if(hz)?;
        } else {
            let tuned = hz
                .checked_sub(self.offset_hz)
                .ok_or_else(|| anyhow::anyhow!("frequency below offset"))?;
            self.with_tuner(|t, b| t.tune(b, tuned))?;
        }
        self.center_hz = hz;
        Ok(())
    }
    pub fn set_direct_sampling(&mut self, policy: DirectSampling) -> Result<()> {
        self.direct_policy = policy;
        if self.center_hz != 0 {
            self.set_frequency(self.center_hz)?;
        } else {
            let input = match policy {
                DirectSampling::I => 1,
                DirectSampling::Q => 2,
                _ => 0,
            };
            if input != self.direct_input {
                self.switch_direct(input)?;
            }
        }
        Ok(())
    }
    fn switch_direct(&mut self, input: u8) -> Result<()> {
        if input > 0 {
            self.with_tuner(|t, b| t.standby(b))?;
            self.bus.demod(1, 0xb1, 0x1a, 1)?;
            self.bus.demod(1, 0x15, 0, 1)?;
            self.bus.demod(0, 0x08, 0x4d, 1)?;
            self.bus
                .demod(0, 0x06, if input == 2 { 0x90 } else { 0x80 }, 1)?;
        } else {
            self.with_tuner(|t, b| t.init(b))?;
            if self.sample_rate > 0 {
                let rate = self.sample_rate;
                self.with_tuner(|t, b| t.bandwidth(b, rate))?;
            }
            self.set_if(self.tuner.if_hz)?;
            if self.tuner.kind.is_rafael() {
                self.bus.demod(1, 0x15, 1, 1)?;
            } else {
                self.bus.demod(0, 0x08, 0xcd, 1)?;
                self.bus.demod(1, 0xb1, 0x1b, 1)?;
            }
            self.bus.demod(0, 0x06, 0x80, 1)?;
        }
        self.direct_input = input;
        Ok(())
    }
    pub fn set_gain(&mut self, gain: Option<i32>) -> Result<()> {
        if self.direct_input > 0 {
            return Ok(());
        }
        self.with_tuner(|t, b| t.gain(b, gain))?;
        self.manual_gain = gain.is_some();
        if let Some(value) = gain {
            self.gain = value;
        }
        Ok(())
    }
    pub fn set_bandwidth(&mut self, hz: u32) -> Result<()> {
        let effective = if hz == 0 { self.sample_rate } else { hz };
        let if_hz = self.with_tuner(|t, b| t.bandwidth(b, effective))?;
        self.bandwidth = hz;
        if self.direct_input == 0 {
            self.set_if(if_hz)?;
        }
        if self.center_hz != 0 {
            self.set_frequency(self.center_hz)?;
        }
        Ok(())
    }
    pub fn set_ppm(&mut self, ppm: i32) -> Result<()> {
        ensure!((-200..=200).contains(&ppm), "PPM must be -200..200");
        let correction = (-i64::from(ppm) * (1 << 24) / 1_000_000) as i16;
        self.bus.demod(1, 0x3f, (correction as u16) & 0xff, 1)?;
        self.bus
            .demod(1, 0x3e, ((correction as u16) >> 8) & 0x3f, 1)?;
        self.ppm = ppm;
        self.tuner.xtal = (f64::from(self.tuner_xtal) * (1.0 + f64::from(ppm) / 1e6)) as u32;
        if self.center_hz > 0 {
            self.set_frequency(self.center_hz)?;
        }
        Ok(())
    }
    pub fn set_dithering(&mut self, enabled: bool) -> Result<()> {
        self.tuner.dithering = enabled;
        if self.tuner.kind.is_rafael() && self.center_hz != 0 && self.direct_input == 0 {
            self.set_frequency(self.center_hz)?;
        }
        Ok(())
    }
    pub fn direct_policy(&self) -> DirectSampling {
        self.direct_policy
    }
    pub fn direct_sampling(&self) -> u8 {
        self.direct_input
    }
    pub fn set_gain_mode(&mut self, manual: bool) -> Result<()> {
        self.with_tuner(|t, b| t.gain_mode(b, manual))?;
        self.manual_gain = manual;
        Ok(())
    }
    pub fn set_gain_value(&mut self, gain: i32) -> Result<()> {
        self.with_tuner(|t, b| t.gain_value(b, gain))?;
        self.gain = gain;
        Ok(())
    }
    pub fn set_if_gain(&mut self, stage: u8, gain: i32) -> Result<()> {
        self.with_tuner(|t, b| t.if_gain(b, stage, gain))
    }
    pub fn set_xtal_freq(&mut self, rtl: u32, tuner: u32) -> Result<()> {
        ensure!(
            rtl == 0 || (XTAL - 1000..=XTAL + 1000).contains(&rtl),
            "invalid RTL crystal frequency"
        );
        if rtl > 0 {
            self.rtl_xtal = rtl;
        }
        self.tuner_xtal = if tuner == 0 { self.rtl_xtal } else { tuner };
        self.tuner.xtal = self.xtal_freq().1;
        if self.sample_rate > 0 {
            self.set_sample_rate(self.sample_rate)?;
        }
        if self.center_hz > 0 {
            self.set_frequency(self.center_hz)?;
        }
        Ok(())
    }
    pub fn xtal_freq(&self) -> (u32, u32) {
        let correction = 1. + f64::from(self.ppm) / 1e6;
        (
            (f64::from(self.rtl_xtal) * correction) as u32,
            (f64::from(self.tuner_xtal) * correction) as u32,
        )
    }
    pub fn set_offset_tuning(&mut self, enabled: bool) -> Result<()> {
        if self.tuner.kind.is_rafael() {
            return self.set_bias(enabled);
        }
        ensure!(
            self.direct_input == 0,
            "offset tuning unavailable in direct sampling mode"
        );
        let offset = if enabled {
            (self.sample_rate / 2) * 170 / 100
        } else {
            0
        };
        self.set_if(offset)?;
        let bandwidth = if enabled {
            offset * 2
        } else if self.bandwidth > 0 {
            self.bandwidth
        } else {
            self.sample_rate
        };
        self.with_tuner(|t, b| t.bandwidth(b, bandwidth))?;
        self.offset_hz = offset;
        if self.center_hz > offset {
            self.set_frequency(self.center_hz)?;
        }
        Ok(())
    }
    pub fn set_bias(&mut self, enabled: bool) -> Result<()> {
        self.bus.gpio(0, enabled)
    }
    pub fn set_agc(&mut self, enabled: bool) -> Result<()> {
        self.bus
            .demod(0, 0x19, if enabled { 0x25 } else { 0x05 }, 1)
    }
    pub fn set_test_mode(&mut self, enabled: bool) -> Result<()> {
        self.bus.demod(0, 0x19, if enabled { 3 } else { 5 }, 1)
    }
    pub fn reset_buffer(&mut self) -> Result<()> {
        self.bus.set_reg(1, 0x2148, 0x1002, 2)?;
        self.bus.set_reg(1, 0x2148, 0, 2)
    }
    pub fn read(&mut self, buffer: &mut [u8]) -> Result<usize> {
        self.bus.transport.bulk(buffer)
    }
    pub fn stream(
        &self,
        buffers: usize,
        length: usize,
    ) -> Result<Option<Box<dyn crate::usb::BulkStream>>> {
        self.bus.transport.stream(buffers, length)
    }
    fn set_if(&mut self, hz: u32) -> Result<()> {
        let clock = (f64::from(self.rtl_xtal) * (1.0 + f64::from(self.ppm) / 1e6)) as u32;
        let shift = -(i64::from(hz) * (1 << 22) / i64::from(clock));
        for (address, value) in [
            (0x19, (shift >> 16) & 0x3f),
            (0x1a, (shift >> 8) & 0xff),
            (0x1b, shift & 0xff),
        ] {
            self.bus.demod(1, address, value as u16, 1)?;
        }
        Ok(())
    }
}
impl<T: Transport> Drop for Device<T> {
    fn drop(&mut self) {
        let _ = self.with_tuner(|t, b| t.standby(b));
        let _ = self.bus.set_reg(2, 0x3000, 0x20, 1);
    }
}

pub fn sample_rate_plan(requested: u32, clock: u32) -> Result<(u32, u32)> {
    ensure!(
        (225_001..=300_000).contains(&requested) || (900_001..=3_200_000).contains(&requested),
        "invalid RTL2832U sample rate"
    );
    ensure!(clock > 0, "clock cannot be zero");
    let ratio = ((u64::from(clock) << 22) / u64::from(requested)) as u32 & 0x0fff_fffc;
    let real = ratio | ((ratio & 0x0800_0000) << 1);
    ensure!(real != 0, "invalid resampling ratio");
    Ok((ratio, ((u64::from(clock) << 22) / u64::from(real)) as u32))
}

pub fn encode_fir(coeff: &[i16; 16]) -> Result<[u8; 20]> {
    let mut bytes = [0; 20];
    for i in 0..8 {
        ensure!(
            (-128..=127).contains(&coeff[i]),
            "8-bit FIR coefficient out of range"
        );
        bytes[i] = coeff[i] as u8;
    }
    for i in (0..8).step_by(2) {
        let (a, b) = (coeff[8 + i], coeff[9 + i]);
        ensure!(
            (-2048..=2047).contains(&a) && (-2048..=2047).contains(&b),
            "12-bit FIR coefficient out of range"
        );
        let j = 8 + i * 3 / 2;
        bytes[j] = (a >> 4) as u8;
        bytes[j + 1] = ((a << 4) | ((b >> 8) & 0x0f)) as u8;
        bytes[j + 2] = b as u8;
    }
    Ok(bytes)
}

fn initialize_baseband<T: Transport>(bus: &mut Bus<T>) -> Result<()> {
    for (block, address, value, width) in [
        (1, 0x2000, 9, 1),
        (1, 0x2158, 0x0002, 2),
        (1, 0x2148, 0x1002, 2),
        (2, 0x300b, 0x22, 1),
        (2, 0x3000, 0xe8, 1),
    ] {
        bus.set_reg(block, address, value, width)?;
    }
    for (page, address, value, width) in [
        (1, 1, 0x14, 1),
        (1, 1, 0x10, 1),
        (1, 0x15, 0, 1),
        (1, 0x16, 0, 2),
    ] {
        bus.demod(page, address, value, width)?;
    }
    for address in 0x16..0x1c {
        bus.demod(1, address, 0, 1)?;
    }
    for (i, value) in encode_fir(&FIR)?.into_iter().enumerate() {
        bus.demod(1, 0x1c + i as u8, value.into(), 1)?;
    }
    for (page, address, value) in [
        (0, 0x19, 5),
        (1, 0x93, 0xf0),
        (1, 0x94, 0x0f),
        (1, 0x11, 0),
        (1, 4, 0),
        (0, 0x61, 0x60),
        (0, 6, 0x80),
        (1, 0xb1, 0x1b),
        (0, 0x0d, 0x83),
    ] {
        bus.demod(page, address, value, 1)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Default)]
    struct Mock {
        calls: Vec<(bool, u16, u16, Vec<u8>)>,
        short: bool,
    }
    impl Transport for Mock {
        fn control(
            &mut self,
            input: bool,
            value: u16,
            index: u16,
            data: &mut [u8],
        ) -> Result<usize> {
            self.calls.push((input, value, index, data.to_vec()));
            if input {
                data.fill(0);
            }
            Ok(data.len() - usize::from(self.short))
        }
        fn bulk(&mut self, _: &mut [u8]) -> Result<usize> {
            Ok(0)
        }
    }
    #[test]
    fn register_endianness_and_demod_readback() {
        let mut bus = Bus {
            transport: Mock::default(),
            forced_bias: false,
        };
        bus.set_reg(1, 0x2158, 0x0002, 2).unwrap();
        bus.demod(1, 0x9f, 0x1234, 2).unwrap();
        assert_eq!(
            bus.transport.calls,
            vec![
                (false, 0x2158, 0x110, vec![0, 2]),
                (false, 0x9f20, 0x11, vec![0x12, 0x34]),
                (true, 0x120, 0xa, vec![0])
            ]
        );
    }
    #[test]
    fn rejects_short_transfers_and_eeprom_overflow_before_io() {
        let mut bus = Bus {
            transport: Mock {
                short: true,
                ..Mock::default()
            },
            forced_bias: false,
        };
        assert!(bus.read(2, 0, &mut [0]).is_err());
        let before = bus.transport.calls.len();
        assert!(bus.eeprom_read(255, &mut [0; 2]).is_err());
        assert!(bus.eeprom_write(256, &[1]).is_err());
        assert_eq!(bus.transport.calls.len(), before);
    }
    #[test]
    fn forced_bias_survives_gpio_controls() {
        let mut bus = Bus {
            transport: Mock::default(),
            forced_bias: true,
        };
        assert!(bus.gpio_input(0).is_err());
        bus.gpio_level(0, false).unwrap();
        assert_eq!(bus.transport.calls.last().unwrap().3, vec![1]);
        bus.gpio_byte(0).unwrap();
        assert_eq!(bus.transport.calls.last().unwrap().3, vec![1]);
        assert!(bus.gpio_output(8).is_err());
    }
    #[test]
    fn sample_rate_boundaries_and_fir_vectors() {
        for rate in [0, 225000, 300001, 900000, 3200001] {
            assert!(sample_rate_plan(rate, XTAL).is_err());
        }
        for rate in [225001, 300000, 900001, 1024000, 2400000, 3200000] {
            let (_, actual) = sample_rate_plan(rate, XTAL).unwrap();
            assert!(actual.abs_diff(rate) < 2);
        }
        assert_eq!(
            sample_rate_plan(2_400_000, XTAL).unwrap(),
            (0x0300_0000, 2_400_000)
        );
        assert_eq!(
            encode_fir(&FIR).unwrap(),
            [
                202, 220, 215, 216, 224, 242, 14, 53, 6, 80, 156, 13, 113, 17, 20, 113, 116, 25,
                65, 165
            ]
        );
        let mut bad = FIR;
        bad[0] = 128;
        assert!(encode_fir(&bad).is_err());
    }
}
