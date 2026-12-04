// Copyright (C) 2013 by Steve Markgraf <steve@steve-m.de>
// Rust port: 2026 rtl-sdr-rust contributors.
// SPDX-License-Identifier: GPL-2.0-or-later
use super::common::*;
use crate::{eeprom::Config, usb};
use std::io::Read;

fn usage() -> ! {
    eprint!(
        "rtl_eeprom, an EEPROM programming tool for RTL2832 based DVB-T receivers\n\n\
         Usage:\n\
         \t[-d device_index (default: 0)]\n\
         \t[-m <str> set manufacturer string]\n\
         \t[-p <str> set product string]\n\
         \t[-s <str> set serial number string]\n\
         \t[-b <0,1> disable/enable force bias tee always on (0: OFF, 1: ON)]\n\
         \t[-g <conf> generate default config and write to device]\n\
         \t[   <conf> can be one of:]\n\
         \t[   realtek\t\tRealtek default (as without EEPROM)]\n\
         \t[   realtek_oem\t\tRealtek default OEM with EEPROM]\n\
         \t[   noxon\t\tTerratec NOXON DAB Stick]\n\
         \t[   terratec_black\tTerratec T Stick Black]\n\
         \t[   terratec_plus\tTerratec T Stick+ (DVB-T/DAB)]\n\
         \t[-w <filename> write dumped file to device]\n\
         \t[-r <filename> dump EEPROM to file]\n\
         \t[-h display this help text]\n\
         \nUse on your own risk, especially -w!\n"
    );
    std::process::exit(1);
}

fn parse(image: &[u8; 256]) -> Config {
    let (config, warnings) = Config::parse(image);
    for warning in warnings {
        eprintln!("{warning}");
    }
    config
}

pub fn main(args: Vec<String>) -> i32 {
    let (options, _) = getopt("rtl_eeprom", &args[1..], "d:m:p:s:b:g:w:r:h?");
    let mut index = 0;
    let (mut manufacturer, mut product, mut serial) = (None, None, None);
    let mut enable_bt = 0;
    let mut preset = None;
    let mut filename = None;
    let mut flash = false;
    let mut change = false;
    for o in options {
        let arg = o.arg.clone().unwrap_or_default();
        match o.flag {
            'd' => index = atoi(&arg).max(0) as usize,
            'm' => (manufacturer, change) = (Some(arg), true),
            'p' => (product, change) = (Some(arg), true),
            's' => (serial, change) = (Some(arg), true),
            'b' => {
                enable_bt = if atoi(&arg) > 0 { -1 } else { 1 };
                change = true;
            }
            'g' => {
                if let Some(config) = Config::preset(&arg) {
                    preset = Some((arg, config));
                    change = true;
                }
            }
            'w' => {
                flash = true;
                change = true;
                filename = Some(arg);
            }
            'r' => filename = Some(arg),
            _ => usage(),
        }
    }
    let devices = usb::devices().unwrap_or_default();
    if devices.is_empty() {
        eprintln!("No supported devices found.");
        std::process::exit(1);
    }
    let name = |i: usize| {
        devices
            .get(i)
            .map_or("", |d| usb::device_name(d.vendor_id, d.product_id))
    };
    eprintln!("Found {} device(s):", devices.len());
    for i in 0..devices.len() {
        eprintln!("  {i}:  {}", name(i));
    }
    eprintln!();
    eprintln!("Using device {index}: {}", name(index));
    let mut d = open_or_exit(index);
    eprintln!();
    let mut image = [0; 256];
    if d.bus.eeprom_read(0, &mut image).is_err() {
        eprintln!("No EEPROM has been found.");
        return 3;
    }
    eprintln!("Current configuration:");
    let mut config = parse(&image);
    eprint!("{}", config.dump());
    if let Some(path) = &filename {
        if flash {
            match std::fs::File::open(path) {
                Ok(mut file) => {
                    if file.read_exact(&mut image).is_err() {
                        eprintln!("Error reading file!");
                    }
                }
                Err(_) => {
                    eprintln!("Error opening file!");
                    return 0;
                }
            }
        } else {
            match std::fs::write(path, image) {
                Ok(()) => eprintln!("\nDump to {path} successful."),
                Err(_) => eprintln!("Short write, exiting!"),
            }
        }
    }
    if let Some(m) = manufacturer {
        config.manufacturer = m;
    }
    if let Some(p) = product {
        config.product = p;
    }
    if let Some(s) = serial {
        config.have_serial = true;
        config.serial = s;
    }
    if enable_bt != 0 {
        config.enable_bt = enable_bt > 0;
    }
    if !change {
        return 0;
    }
    eprintln!("\nNew configuration:");
    if let Some((name, preset)) = preset {
        let description = crate::eeprom::PRESETS
            .iter()
            .find(|p| p.0 == name)
            .map_or("", |p| p.1);
        eprintln!(
            "{}",
            if name == "terratec_plus" {
                "Terratec ran T Stick+"
            } else {
                description
            }
        );
        config = preset;
    }
    if !flash {
        if let Err(error) = config.generate(&mut image) {
            eprintln!("{error}");
            return 0;
        }
    }
    eprint!("{}", parse(&image).dump());
    eprint!("Write new configuration to device [y/n]? ");
    let mut answer = [0];
    if std::io::stdin().read_exact(&mut answer).is_err() || answer[0] != b'y' {
        return 0;
    }
    let length = if flash { 256 } else { 128 };
    match d.bus.eeprom_write(0, &image[..length]) {
        Ok(()) => {
            eprintln!("\nConfiguration successfully written.\nPlease replug the device for changes to take effect.");
            0
        }
        Err(error) => {
            eprintln!("Error while writing EEPROM: {error:#}");
            3
        }
    }
}
