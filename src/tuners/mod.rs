//! Legacy tuner backends translated from rtl-sdr-blog.
// SPDX-License-Identifier: GPL-2.0-or-later
pub mod e4000;
pub mod fc001x;
pub mod fc2580;
use crate::tuner::TunerBus;
use crate::{device::Model, tuner::R82xx};
use anyhow::Result;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum TunerKind {
    Unknown = 0,
    E4000 = 1,
    Fc0012 = 2,
    Fc0013 = 3,
    Fc2580 = 4,
    R820T = 5,
    R828D = 6,
}
impl TunerKind {
    pub fn is_rafael(self) -> bool {
        matches!(self, Self::R820T | Self::R828D)
    }
    pub fn gains(self) -> &'static [i32] {
        match self {
            Self::E4000 => e4000::GAINS,
            Self::Fc0012 => fc001x::GAINS_12,
            Self::Fc0013 => fc001x::GAINS_13,
            Self::R820T | Self::R828D => crate::tuner::GAINS,
            _ => &[0],
        }
    }
}
pub struct Tuner {
    pub kind: TunerKind,
    pub addr: u8,
    pub xtal: u32,
    pub if_hz: u32,
    pub dithering: bool,
    rafael: Option<R82xx>,
}
impl Tuner {
    pub fn new(kind: TunerKind, model: Model) -> Self {
        let addr = match kind {
            TunerKind::E4000 => 0xc8,
            TunerKind::Fc0012 | TunerKind::Fc0013 => 0xc6,
            TunerKind::Fc2580 => 0xac,
            TunerKind::R820T => 0x34,
            TunerKind::R828D => 0x74,
            _ => 0,
        };
        let rafael = kind.is_rafael().then(|| R82xx::new(addr, model));
        Self {
            kind,
            addr,
            xtal: if kind == TunerKind::R828D && model != Model::BlogV4 {
                16_000_000
            } else {
                28_800_000
            },
            if_hz: if kind.is_rafael() { 3_570_000 } else { 0 },
            dithering: true,
            rafael,
        }
    }
    fn rafael(&mut self) -> &mut R82xx {
        let r = self.rafael.as_mut().unwrap();
        r.xtal = self.xtal;
        r.dithering = self.dithering;
        r
    }
    pub fn init(&mut self, bus: &mut impl TunerBus) -> Result<()> {
        match self.kind {
            TunerKind::E4000 => e4000::init(bus),
            TunerKind::Fc0012 | TunerKind::Fc0013 => {
                fc001x::init(bus, self.kind == TunerKind::Fc0013)
            }
            TunerKind::Fc2580 => fc2580::init(bus),
            TunerKind::R820T | TunerKind::R828D => {
                self.rafael().init(bus)?;
                self.if_hz = self.rafael.as_ref().unwrap().if_hz;
                Ok(())
            }
            _ => Ok(()),
        }
    }
    pub fn tune(&mut self, bus: &mut impl TunerBus, hz: u32) -> Result<()> {
        match self.kind {
            TunerKind::E4000 => e4000::tune(bus, hz, self.xtal),
            TunerKind::Fc0012 | TunerKind::Fc0013 => {
                fc001x::tune(bus, self.kind == TunerKind::Fc0013, hz, self.xtal)
            }
            TunerKind::Fc2580 => fc2580::tune(bus, hz),
            TunerKind::R820T | TunerKind::R828D => self.rafael().tune(bus, hz),
            _ => Ok(()),
        }
    }
    pub fn bandwidth(&mut self, bus: &mut impl TunerBus, hz: u32) -> Result<u32> {
        match self.kind {
            TunerKind::E4000 => e4000::bandwidth(bus, hz)?,
            TunerKind::Fc2580 => fc2580::filter(bus, 1)?,
            TunerKind::R820T | TunerKind::R828D => {
                self.if_hz = self.rafael().bandwidth(bus, hz)?;
            }
            _ => {}
        }
        Ok(self.if_hz)
    }
    pub fn gain_mode(&mut self, bus: &mut impl TunerBus, manual: bool) -> Result<()> {
        match self.kind {
            TunerKind::E4000 => e4000::gain_mode(bus, manual),
            TunerKind::Fc0012 | TunerKind::Fc0013 => {
                fc001x::gain_mode(bus, self.kind == TunerKind::Fc0013, manual)
            }
            TunerKind::R820T | TunerKind::R828D => self.rafael().gain(bus, manual.then_some(0)),
            _ => Ok(()),
        }
    }
    pub fn gain_value(&mut self, bus: &mut impl TunerBus, value: i32) -> Result<()> {
        match self.kind {
            TunerKind::E4000 => e4000::gain(bus, value),
            TunerKind::Fc0012 | TunerKind::Fc0013 => {
                fc001x::gain(bus, self.kind == TunerKind::Fc0013, value)
            }
            TunerKind::R820T | TunerKind::R828D => self.rafael().gain(bus, Some(value)),
            _ => Ok(()),
        }
    }
    pub fn gain(&mut self, bus: &mut impl TunerBus, gain: Option<i32>) -> Result<()> {
        self.gain_mode(bus, gain.is_some())?;
        if let Some(value) = gain {
            self.gain_value(bus, value)?;
        }
        Ok(())
    }
    pub fn if_gain(&mut self, bus: &mut impl TunerBus, stage: u8, value: i32) -> Result<()> {
        if self.kind == TunerKind::E4000 {
            e4000::if_gain(bus, stage, value / 10)
        } else {
            Ok(())
        }
    }
    pub fn standby(&mut self, bus: &mut impl TunerBus) -> Result<()> {
        match self.kind {
            TunerKind::E4000 => e4000::standby(bus),
            TunerKind::R820T | TunerKind::R828D => self.rafael().standby(bus),
            _ => Ok(()),
        }
    }
}

pub fn read(bus: &mut impl TunerBus, addr: u8, reg: u8) -> Result<u8> {
    bus.i2c_write(addr, &[reg])?;
    let mut value = [0];
    bus.i2c_read(addr, &mut value)?;
    Ok(value[0])
}
pub fn write(bus: &mut impl TunerBus, addr: u8, reg: u8, value: u8) -> Result<()> {
    bus.i2c_write(addr, &[reg, value])
}
pub fn mask(bus: &mut impl TunerBus, addr: u8, reg: u8, value: u8, mask: u8) -> Result<()> {
    let old = read(bus, addr, reg)?;
    write(bus, addr, reg, (old & !mask) | (value & mask))
}
pub fn sequence(bus: &mut impl TunerBus, addr: u8, values: &[(u8, u8)]) -> Result<()> {
    for &(reg, value) in values {
        write(bus, addr, reg, value)?;
    }
    Ok(())
}
