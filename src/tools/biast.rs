// Copyright (C) 2012 by Steve Markgraf <steve@steve-m.de>
// Rust port: 2026 rtl-sdr-rust contributors.
// SPDX-License-Identifier: GPL-2.0-or-later
use super::common::*;

fn usage() -> ! {
    eprint!(
        "rtl_biast, a tool for turning the RTL-SDR.com \n\
         bias tee or any GPIO ON and OFF. Example to turn on the \n\
         bias tee: rtl_biast -d 0 -b 1\n\
         Any GPIO: rtl_biast -d 0 -g 1 -b 1\n\n\
         Usage:\n\
         \t[-d device_index (default: 0)]\n\
         \t[-b bias_on (default: 0)]\n\
         \t[-g GPIO select (default: 0)]\n"
    );
    std::process::exit(1);
}

pub fn main(args: Vec<String>) -> i32 {
    let (options, _) = getopt("rtl_biast", &args[1..], "d:b:g:h?");
    let mut device = None;
    let mut on = 0;
    let mut pin = 0;
    for o in options {
        let arg = o.arg.as_deref().unwrap_or("");
        match o.flag {
            'd' => device = Some(device_search(arg)),
            'b' => on = atoi(arg),
            'g' => pin = atoi(arg),
            _ => usage(),
        }
    }
    let index = select_device(device);
    let mut d = open_or_exit(index);
    let Ok(pin) = u8::try_from(pin) else {
        return 1;
    };
    let result = d
        .bus
        .gpio_output(pin)
        .and_then(|()| d.bus.gpio_level(pin, on != 0));
    i32::from(result.is_err())
}
