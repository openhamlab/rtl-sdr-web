//! RTL2832U EEPROM USB string descriptors, following rtl-sdr-blog/rtl_eeprom.c.
// Copyright (C) 2013 Steve Markgraf (upstream).
// Rust port: 2026 rtl-sdr-rust contributors.
// SPDX-License-Identifier: GPL-2.0-or-later
use anyhow::{ensure, Result};

pub fn strings(image: &[u8; 256]) -> Result<[String; 3]> {
    ensure!(image[..2] == [0x28, 0x32], "EEPROM has no RTL2832U header");
    let mut position = 9;
    let mut strings = [String::new(), String::new(), String::new()];
    for text in &mut strings {
        ensure!(position + 2 <= 78, "truncated EEPROM string header");
        let length = usize::from(image[position]);
        ensure!(
            length >= 2 && length % 2 == 0 && position + length <= 78 && image[position + 1] == 3,
            "invalid EEPROM USB string descriptor"
        );
        let utf16: Vec<_> = image[position + 2..position + length]
            .chunks_exact(2)
            .map(|p| u16::from_le_bytes([p[0], p[1]]))
            .collect();
        *text = String::from_utf16(&utf16)?;
        position += length;
    }
    Ok(strings)
}
pub fn edit(
    image: &mut [u8; 256],
    manufacturer: Option<&str>,
    product: Option<&str>,
    serial: Option<&str>,
    force_bias: Option<bool>,
) -> Result<()> {
    let old = strings(image)?;
    let values = [
        manufacturer.unwrap_or(&old[0]),
        product.unwrap_or(&old[1]),
        serial.unwrap_or(&old[2]),
    ];
    let mut updated = *image;
    let mut position = 9;
    for value in values {
        let units: Vec<_> = value.encode_utf16().collect();
        let length = units.len() * 2 + 2;
        ensure!(length<=254&&position+length<=78,"USB identity strings exceed the 69-byte descriptor area (IR configuration starts at byte 78)");
        updated[position] = length as u8;
        updated[position + 1] = 3;
        for (i, unit) in units.into_iter().enumerate() {
            updated[position + 2 + i * 2..position + 4 + i * 2]
                .copy_from_slice(&unit.to_le_bytes());
        }
        position += length;
    }
    updated[6] = if values[2].is_empty() { 0 } else { 0xa5 };
    if let Some(forced) = force_bias {
        if forced {
            updated[7] &= !2;
        } else {
            updated[7] |= 2;
        }
    }
    *image = updated;
    Ok(())
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub vendor_id: u16,
    pub product_id: u16,
    pub manufacturer: String,
    pub product: String,
    pub serial: String,
    pub have_serial: bool,
    pub enable_bt: bool,
    pub remote_wakeup: bool,
}

pub const PRESETS: [(&str, &str); 5] = [
    ("realtek", "Realtek default (as without EEPROM)"),
    ("realtek_oem", "Realtek default OEM with EEPROM"),
    ("noxon", "Terratec NOXON DAB Stick"),
    ("terratec_black", "Terratec T Stick Black"),
    ("terratec_plus", "Terratec T Stick+ (DVB-T/DAB)"),
];

impl Config {
    pub fn parse(image: &[u8; 256]) -> (Self, Vec<&'static str>) {
        let mut warnings = Vec::new();
        if image[..2] != [0x28, 0x32] {
            warnings.push("Error: invalid RTL2832 EEPROM header!");
        }
        let mut position = 9;
        let mut text = || {
            let length = usize::from(image[position % 256]);
            if image[(position + 1) % 256] != 3 {
                warnings.push("Error: invalid string descriptor!");
            }
            let mut value = String::new();
            let mut i = 2;
            while i < length {
                value.push(char::from(image[(position + i) % 256]));
                i += 2;
            }
            position += i;
            value
        };
        let manufacturer = text();
        let product = text();
        let serial = text();
        (
            Self {
                vendor_id: u16::from_le_bytes([image[2], image[3]]),
                product_id: u16::from_le_bytes([image[4], image[5]]),
                manufacturer,
                product,
                serial,
                have_serial: image[6] == 0xa5,
                remote_wakeup: image[7] & 1 != 0,
                enable_bt: image[7] & 2 != 0,
            },
            warnings,
        )
    }
    pub fn generate(&self, image: &mut [u8; 256]) -> Result<()> {
        let mut updated = *image;
        updated[..2].copy_from_slice(&[0x28, 0x32]);
        updated[2..4].copy_from_slice(&self.vendor_id.to_le_bytes());
        updated[4..6].copy_from_slice(&self.product_id.to_le_bytes());
        updated[6] = if self.have_serial { 0xa5 } else { 0 };
        updated[7] = 0x14 | u8::from(self.remote_wakeup) | (u8::from(self.enable_bt) << 1);
        updated[8] = 2;
        let mut position = 9;
        for value in [&self.manufacturer, &self.product, &self.serial] {
            let units: Vec<_> = value.encode_utf16().collect();
            let length = units.len() * 2 + 2;
            ensure!(
                units.is_empty() || position + length - 2 < 78,
                "Error: string too long, truncated!"
            );
            updated[position] = length as u8;
            updated[position + 1] = 3;
            for (i, unit) in units.into_iter().enumerate() {
                updated[position + 2 + i * 2..position + 4 + i * 2]
                    .copy_from_slice(&unit.to_le_bytes());
            }
            position += length;
        }
        updated[78] = 0;
        *image = updated;
        Ok(())
    }
    pub fn preset(name: &str) -> Option<Self> {
        let (vendor_id, product_id, manufacturer, product, serial, enable_bt, remote_wakeup) =
            match name {
                "realtek" => (
                    0x0bda,
                    0x2832,
                    "Generic",
                    "RTL2832U DVB-T",
                    "0",
                    false,
                    true,
                ),
                "realtek_oem" => (
                    0x0bda,
                    0x2838,
                    "Realtek",
                    "RTL2838UHIDIR",
                    "00000001",
                    true,
                    false,
                ),
                "noxon" => (0x0ccd, 0x00b3, "NOXON", "DAB Stick", "0", false, true),
                "terratec_black" => (
                    0x0ccd,
                    0x00a9,
                    "Realtek",
                    "RTL2838UHIDIR",
                    "00000001",
                    true,
                    false,
                ),
                "terratec_plus" => (
                    0x0ccd,
                    0x00d7,
                    "Realtek",
                    "RTL2838UHIDIR",
                    "00000001",
                    true,
                    false,
                ),
                _ => return None,
            };
        Some(Self {
            vendor_id,
            product_id,
            manufacturer: manufacturer.into(),
            product: product.into(),
            serial: serial.into(),
            have_serial: true,
            enable_bt,
            remote_wakeup,
        })
    }
    pub fn dump(&self) -> String {
        let yes = |b: bool| if b { "yes" } else { "no" };
        format!(
            "__________________________________________\n\
             Vendor ID:\t\t0x{:04x}\n\
             Product ID:\t\t0x{:04x}\n\
             Manufacturer:\t\t{}\n\
             Product:\t\t{}\n\
             Serial number:\t\t{}\n\
             Serial number enabled:\t{}\n\
             Bias Tee always on:\t{}\n\
             Remote wakeup enabled:\t{}\n\
             __________________________________________\n",
            self.vendor_id,
            self.product_id,
            self.manufacturer,
            self.product,
            self.serial,
            yes(self.have_serial),
            yes(!self.enable_bt),
            yes(self.remote_wakeup)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn image() -> [u8; 256] {
        let mut b = [0; 256];
        b[..2].copy_from_slice(&[0x28, 0x32]);
        for i in [9, 11, 13] {
            b[i] = 2;
            b[i + 1] = 3;
        }
        b
    }
    #[test]
    fn unicode_identity_round_trip_and_transactional_overflow() {
        let mut b = image();
        edit(
            &mut b,
            Some("RTLSDRBlog"),
            Some("Blog V4"),
            Some("📻01"),
            Some(true),
        )
        .unwrap();
        assert_eq!(strings(&b).unwrap(), ["RTLSDRBlog", "Blog V4", "📻01"]);
        assert_eq!(b[7] & 2, 0);
        assert_eq!(b[6], 0xa5);
        let old = b;
        assert!(edit(&mut b, Some(&"a".repeat(128)), None, None, None).is_err());
        assert_eq!(b, old);
    }
    #[test]
    fn presets_generate_upstream_images() {
        let mut b = [0xff; 256];
        let realtek = Config::preset("realtek").unwrap();
        realtek.generate(&mut b).unwrap();
        assert_eq!(
            &b[..9],
            &[0x28, 0x32, 0xda, 0x0b, 0x32, 0x28, 0xa5, 0x15, 0x02]
        );
        assert_eq!(&b[9..13], &[16, 3, b'G', 0]);
        assert_eq!(b[78], 0);
        assert_eq!(b[79], 0xff);
        let (parsed, warnings) = Config::parse(&b);
        assert!(warnings.is_empty());
        assert_eq!(parsed, realtek);
        assert_eq!(strings(&b).unwrap(), ["Generic", "RTL2832U DVB-T", "0"]);
        for (name, _) in PRESETS {
            Config::preset(name).unwrap().generate(&mut b).unwrap();
        }
        let oem = Config::preset("realtek_oem").unwrap();
        assert!(oem.dump().contains("Bias Tee always on:\tno\n"));
        assert!(Config::preset("unknown").is_none());
        let mut long = oem;
        long.product = "x".repeat(40);
        assert!(long.generate(&mut b).is_err());
    }
    #[test]
    fn corrupt_descriptors_are_rejected() {
        let mut b = image();
        b[9] = 255;
        assert!(strings(&b).is_err());
    }
}
