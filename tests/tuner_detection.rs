//! Exercise real RTL2832U probe/configuration paths with each supported I2C chip.
use anyhow::{bail, Result};
use rtl_sdr_rust::{
    device::{Device, Model},
    tuners::TunerKind,
    usb::Transport,
};
struct Chip {
    kind: TunerKind,
    pointer: [u8; 256],
    registers: Vec<[u8; 256]>,
}
impl Transport for Chip {
    fn control(&mut self, input: bool, value: u16, index: u16, data: &mut [u8]) -> Result<usize> {
        let addr = value as usize;
        if index == 0x610 && !data.is_empty() {
            self.pointer[addr] = data[0];
            for (i, &v) in data.iter().enumerate().skip(1) {
                self.registers[addr][data[0].wrapping_add((i - 1) as u8) as usize] = v;
            }
        }
        if input {
            data.fill(0);
            if index == 0x600 {
                if addr == 0xa0 {
                    bail!("no EEPROM in this mock");
                }
                for (i, out) in data.iter_mut().enumerate() {
                    let reg = self.pointer[addr].wrapping_add(i as u8);
                    *out = self.registers[addr][reg as usize];
                    match (self.kind, addr, reg) {
                        (TunerKind::E4000, 0xc8, 2) => *out = 0x40,
                        (TunerKind::E4000, 0xc8, 7) => *out |= 1,
                        (TunerKind::Fc0013, 0xc6, 0) => *out = 0xa3,
                        (TunerKind::Fc0012, 0xc6, 0) => *out = 0xa1,
                        (TunerKind::Fc0012 | TunerKind::Fc0013, 0xc6, 14) => *out = 0x20,
                        (TunerKind::Fc2580, 0xac, 1) => *out = 0x56,
                        (TunerKind::Fc2580, 0xac, 0x2f) => *out = 0xc0,
                        (TunerKind::R820T, 0x34, 0) | (TunerKind::R828D, 0x74, 0) => *out = 0x69,
                        (TunerKind::R820T, 0x34, 2) | (TunerKind::R828D, 0x74, 2) => *out = 2,
                        (TunerKind::R820T, 0x34, 4) | (TunerKind::R828D, 0x74, 4) => *out = 0x88,
                        _ => {}
                    }
                }
            }
        }
        Ok(data.len())
    }
    fn bulk(&mut self, data: &mut [u8]) -> Result<usize> {
        data.fill(128);
        Ok(data.len())
    }
}
#[test]
fn detects_and_configures_all_six_tuners_and_unknown_direct_sampling() {
    for kind in [
        TunerKind::E4000,
        TunerKind::Fc0012,
        TunerKind::Fc0013,
        TunerKind::Fc2580,
        TunerKind::R820T,
        TunerKind::R828D,
        TunerKind::Unknown,
    ] {
        let chip = Chip {
            kind,
            pointer: [0; 256],
            registers: vec![[0; 256]; 256],
        };
        let mut device = Device::initialize(chip, Model::Generic).unwrap();
        assert_eq!(device.tuner.kind, kind);
        assert_eq!(device.set_sample_rate(2_400_000).unwrap(), 2_400_000);
        device
            .set_frequency(if kind == TunerKind::Unknown {
                7_100_000
            } else {
                100_000_000
            })
            .unwrap();
        device.set_gain(Some(kind.gains()[0])).unwrap();
        device.set_gain(None).unwrap();
        if !kind.is_rafael() && kind != TunerKind::Unknown {
            device.set_offset_tuning(true).unwrap();
            assert_eq!(device.offset_hz, 2_040_000);
            device.set_offset_tuning(false).unwrap();
            assert_eq!(device.offset_hz, 0);
        }
        if kind == TunerKind::Unknown {
            assert_eq!(device.direct_sampling(), 1);
            assert!(device.set_offset_tuning(true).is_err());
        }
        device.set_ppm(30).unwrap();
        device.set_xtal_freq(28_801_000, 0).unwrap();
        assert_eq!(device.xtal_freq().0, 28_801_864);
        assert_eq!(device.xtal_freq().1, 28_801_864);
    }
}
