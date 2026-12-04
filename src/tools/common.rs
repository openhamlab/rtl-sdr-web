// Copyright (C) 2014 by Kyle Keen <keenerd@gmail.com>
// Rust port: 2026 rtl-sdr-rust contributors.
// SPDX-License-Identifier: GPL-2.0-or-later
use crate::{
    device::{Device, DirectSampling, Model},
    tuners::TunerKind,
    usb::{self, BulkStream, Usb},
};
use anyhow::{Context, Result};
use std::sync::atomic::{AtomicBool, Ordering};

pub type Dongle = Device<Usb>;

pub struct Opt {
    pub flag: char,
    pub arg: Option<String>,
}

pub fn getopt(program: &str, args: &[String], spec: &str) -> (Vec<Opt>, Vec<String>) {
    let spec: Vec<char> = spec.chars().collect();
    let kind = |c: char| -> Option<usize> {
        let i = spec.iter().position(|&s| s == c && s != ':')?;
        Some(
            spec[i + 1..]
                .iter()
                .take(2)
                .take_while(|&&s| s == ':')
                .count(),
        )
    };
    let (mut options, mut operands) = (Vec::new(), Vec::new());
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        i += 1;
        if arg == "--" {
            operands.extend(args[i..].iter().cloned());
            break;
        }
        if !arg.starts_with('-') || arg == "-" {
            operands.push(arg.clone());
            continue;
        }
        let chars: Vec<char> = arg.chars().skip(1).collect();
        let mut j = 0;
        while j < chars.len() {
            let flag = chars[j];
            j += 1;
            match kind(flag) {
                None => {
                    eprintln!("{program}: invalid option -- '{flag}'");
                    options.push(Opt {
                        flag: '?',
                        arg: None,
                    });
                }
                Some(0) => options.push(Opt { flag, arg: None }),
                Some(colons) => {
                    let rest: String = chars[j..].iter().collect();
                    j = chars.len();
                    if !rest.is_empty() {
                        options.push(Opt {
                            flag,
                            arg: Some(rest),
                        });
                    } else if colons == 2 {
                        options.push(Opt { flag, arg: None });
                    } else if let Some(value) = args.get(i) {
                        i += 1;
                        options.push(Opt {
                            flag,
                            arg: Some(value.clone()),
                        });
                    } else {
                        eprintln!("{program}: option requires an argument -- '{flag}'");
                        options.push(Opt {
                            flag: '?',
                            arg: None,
                        });
                    }
                }
            }
        }
    }
    (options, operands)
}

fn number_prefix(s: &str) -> &str {
    let s = s.trim_start();
    let b = s.as_bytes();
    let mut i = 0;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        i += 1;
    }
    let digits = |i: &mut usize| {
        let start = *i;
        while *i < b.len() && b[*i].is_ascii_digit() {
            *i += 1;
        }
        *i - start
    };
    let mut count = digits(&mut i);
    if i < b.len() && b[i] == b'.' {
        i += 1;
        count += digits(&mut i);
    }
    if count == 0 {
        return "";
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        let mut k = i + 1;
        if k < b.len() && (b[k] == b'+' || b[k] == b'-') {
            k += 1;
        }
        if digits(&mut k) > 0 {
            i = k;
        }
    }
    &s[..i]
}

pub fn atof(s: &str) -> f64 {
    number_prefix(s).parse().unwrap_or(0.)
}

pub fn atoi(s: &str) -> i32 {
    let s = s.trim_start();
    let end = s
        .char_indices()
        .find(|&(i, c)| !(c.is_ascii_digit() || (i == 0 && (c == '+' || c == '-'))))
        .map_or(s.len(), |(i, _)| i);
    s[..end]
        .parse::<i64>()
        .map_or(0, |v| v.clamp(i32::MIN.into(), i32::MAX.into()) as i32)
}

fn suffixed(s: &str, table: &[(char, f64)]) -> f64 {
    let Some(last) = s.chars().last() else {
        return 0.;
    };
    for &(suffix, scale) in table {
        if last == suffix || last == suffix.to_ascii_uppercase() {
            return scale * atof(&s[..s.len() - last.len_utf8()]);
        }
    }
    atof(s)
}

pub fn atofs(s: &str) -> f64 {
    suffixed(s, &[('g', 1e9), ('m', 1e6), ('k', 1e3)])
}

pub fn atoft(s: &str) -> f64 {
    suffixed(s, &[('h', 3600.), ('m', 60.), ('s', 1.)])
}

pub fn atofp(s: &str) -> f64 {
    suffixed(s, &[('%', 0.01)])
}

pub fn device_search(s: &str) -> Option<usize> {
    let devices = usb::devices().unwrap_or_default();
    if devices.is_empty() {
        eprintln!("No supported devices found.");
        return None;
    }
    eprintln!("Found {} device(s):", devices.len());
    for (i, d) in devices.iter().enumerate() {
        eprintln!(
            "  {i}:  {}, {}, SN: {}",
            d.manufacturer, d.product, d.serial
        );
    }
    eprintln!();
    let chosen = |i: usize| {
        let d = &devices[i];
        eprintln!(
            "Using device {i}: {}",
            usb::device_name(d.vendor_id, d.product_id)
        );
        Some(i)
    };
    let numeric = if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        i64::from_str_radix(hex, 16).ok()
    } else if s.len() > 1 && s.starts_with('0') {
        i64::from_str_radix(&s[1..], 8).ok()
    } else {
        s.parse::<i64>().ok()
    };
    if let Some(i) = numeric {
        if i >= 0 && (i as usize) < devices.len() {
            return chosen(i as usize);
        }
    }
    let matchers: [&dyn Fn(&str) -> bool; 3] = [
        &|serial| serial == s,
        &|serial| serial.starts_with(s),
        &|serial| serial.ends_with(s),
    ];
    for matcher in matchers {
        if let Some(i) = devices.iter().position(|d| matcher(&d.serial)) {
            return chosen(i);
        }
    }
    eprintln!("No matching devices found.");
    None
}

pub fn open(index: usize) -> Result<Dongle> {
    let info = usb::devices()?
        .into_iter()
        .nth(index)
        .context("device index out of range")?;
    let detach = std::env::var_os("RTLSDR_DETACH_KERNEL_DRIVER").is_some_and(|v| v != "0");
    let device = Device::open(&info, detach).inspect_err(|error| {
        let busy = error
            .chain()
            .filter_map(|e| e.downcast_ref::<std::io::Error>())
            .any(|e| e.raw_os_error() == Some(16));
        if busy {
            eprint!(
                "\nKernel driver is active, or device is claimed by second instance of librtlsdr.\n\
                 In the first case, please either detach or blacklist the kernel module\n\
                 (dvb_usb_rtl28xxu), or set RTLSDR_DETACH_KERNEL_DRIVER=1 to detach it automatically.\n\n"
            );
        }
    })?;
    if detach {
        eprintln!("Detached kernel driver");
    }
    match device.tuner.kind {
        TunerKind::E4000 => eprintln!("Found Elonics E4000 tuner"),
        TunerKind::Fc0013 => eprintln!("Found Fitipower FC0013 tuner"),
        TunerKind::R820T => {
            eprintln!("Found Rafael Micro R820T tuner");
            if device.model == Model::BlogV4Lite {
                eprintln!("RTL-SDR Blog V4 Lite Detected");
            }
        }
        TunerKind::R828D => {
            eprintln!("Found Rafael Micro R828D tuner");
            if device.model == Model::BlogV4 {
                eprintln!("RTL-SDR Blog V4 Detected");
            }
        }
        TunerKind::Fc2580 => eprintln!("Found FCI 2580 tuner"),
        TunerKind::Fc0012 => eprintln!("Found Fitipower FC0012 tuner"),
        TunerKind::Unknown => eprintln!("No supported tuner found"),
    }
    Ok(device)
}

pub fn open_or_exit(index: usize) -> Dongle {
    match open(index) {
        Ok(device) => device,
        Err(error) => {
            eprintln!("{error:#}");
            eprintln!("Failed to open rtlsdr device #{index}.");
            std::process::exit(1);
        }
    }
}

pub fn select_device(given: Option<Option<usize>>) -> usize {
    match given.unwrap_or_else(|| device_search("0")) {
        Some(index) => index,
        None => std::process::exit(1),
    }
}

pub fn nearest_gain(d: &mut Dongle, target: i32) -> i32 {
    if d.set_gain_mode(true).is_err() {
        eprintln!("WARNING: Failed to enable manual gain.");
        return -1;
    }
    let gains = d.tuner.kind.gains();
    let mut nearest = gains.first().copied().unwrap_or(0);
    for &g in gains {
        if (target - g).abs() < (target - nearest).abs() {
            nearest = g;
        }
    }
    nearest
}

pub fn verbose_set_frequency(d: &mut Dongle, hz: u32) -> bool {
    match d.set_frequency(hz) {
        Ok(()) => {
            eprintln!("Tuned to {hz} Hz.");
            true
        }
        Err(_) => {
            d.center_hz = 0;
            eprintln!("WARNING: Failed to set center freq.");
            false
        }
    }
}

pub fn verbose_set_sample_rate(d: &mut Dongle, rate: u32) -> bool {
    match d.set_sample_rate(rate) {
        Ok(_) => {
            eprintln!("Sampling at {rate} S/s.");
            true
        }
        Err(_) => {
            eprintln!("WARNING: Failed to set sample rate.");
            false
        }
    }
}

pub fn direct_policy(on: i32) -> DirectSampling {
    match on {
        1 => DirectSampling::I,
        2 => DirectSampling::Q,
        _ => DirectSampling::Auto,
    }
}

pub fn verbose_direct_sampling(d: &mut Dongle, on: i32) -> bool {
    if d.set_direct_sampling(direct_policy(on)).is_err() {
        eprintln!("WARNING: Failed to set direct sampling mode.");
        return false;
    }
    match on {
        0 => eprintln!("Direct sampling mode disabled."),
        1 => eprintln!("Enabled direct sampling mode, input 1/I."),
        2 => eprintln!("Enabled direct sampling mode, input 2/Q."),
        _ => {}
    }
    true
}

pub fn offset_tuning(d: &mut Dongle, on: bool) -> bool {
    if d.tuner.kind.is_rafael() {
        let _ = d.set_bias(on);
        return false;
    }
    d.direct_sampling() == 0 && d.set_offset_tuning(on).is_ok()
}

pub fn verbose_offset_tuning(d: &mut Dongle) -> bool {
    if offset_tuning(d, true) {
        eprintln!("Offset tuning mode enabled.");
        true
    } else {
        eprintln!("WARNING: Failed to set offset tuning.");
        false
    }
}

pub fn verbose_auto_gain(d: &mut Dongle) -> bool {
    match d.set_gain_mode(false) {
        Ok(()) => {
            eprintln!("Tuner gain set to automatic.");
            true
        }
        Err(_) => {
            eprintln!("WARNING: Failed to set tuner gain.");
            false
        }
    }
}

pub fn verbose_gain_set(d: &mut Dongle, gain: i32) -> bool {
    if d.set_gain_mode(true).is_err() {
        eprintln!("WARNING: Failed to enable manual gain.");
        return false;
    }
    match d.set_gain_value(gain) {
        Ok(()) => {
            eprintln!("Tuner gain set to {:.2} dB.", f64::from(gain) / 10.);
            true
        }
        Err(_) => {
            eprintln!("WARNING: Failed to set tuner gain.");
            false
        }
    }
}

pub fn verbose_ppm_set(d: &mut Dongle, ppm: i32) -> bool {
    if ppm == 0 {
        return true;
    }
    match d.set_ppm(ppm) {
        Ok(()) => {
            eprintln!("Tuner error set to {ppm} ppm.");
            true
        }
        Err(_) => {
            eprintln!("WARNING: Failed to set ppm error.");
            false
        }
    }
}

pub fn verbose_reset_buffer(d: &mut Dongle) -> bool {
    let ok = d.reset_buffer().is_ok();
    if !ok {
        eprintln!("WARNING: Failed to reset buffers.");
    }
    ok
}

pub fn async_stream(d: &Dongle, buffers: usize, length: usize) -> Result<Box<dyn BulkStream>> {
    let buffers = if buffers == 0 {
        usb::DEFAULT_BUFFERS
    } else {
        buffers
    };
    let length = if length > 0 && length.is_multiple_of(512) {
        length
    } else {
        usb::DEFAULT_BUFFER_LENGTH
    };
    d.stream(buffers, length)?
        .context("this USB backend cannot stream")
}

pub static EXIT: AtomicBool = AtomicBool::new(false);

pub fn exiting() -> bool {
    EXIT.load(Ordering::Relaxed)
}

pub fn request_exit() {
    EXIT.store(true, Ordering::Relaxed);
}

pub static SIGNALS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

#[derive(Clone, Copy)]
pub enum SignalStyle {
    Exit = 0,
    Quiet = 1,
    ScanPass = 2,
}

#[cfg(unix)]
mod signals {
    use super::SignalStyle;
    use std::ffi::{c_int, c_void};
    use std::sync::atomic::{AtomicU8, Ordering};
    unsafe extern "C" {
        fn signal(signum: c_int, handler: usize) -> usize;
        fn write(fd: c_int, data: *const c_void, count: usize) -> isize;
    }
    static STYLE: AtomicU8 = AtomicU8::new(0);
    fn say(message: &[u8]) {
        unsafe { write(2, message.as_ptr().cast(), message.len()) };
    }
    extern "C" fn handler(_: c_int) {
        let count = super::SIGNALS.fetch_add(1, Ordering::Relaxed) + 1;
        match STYLE.load(Ordering::Relaxed) {
            0 => {
                super::EXIT.store(true, Ordering::Relaxed);
                say(b"Signal caught, exiting!\n");
            }
            2 => {
                super::EXIT.store(true, Ordering::Relaxed);
                if count == 1 {
                    say(b"Signal caught, finishing scan pass.\n");
                } else {
                    say(b"Signal caught, aborting immediately.\n");
                }
            }
            _ => super::EXIT.store(true, Ordering::Relaxed),
        }
    }
    pub fn install(style: SignalStyle) {
        STYLE.store(style as u8, Ordering::Relaxed);
        for signum in [2, 3, 15] {
            unsafe { signal(signum, handler as *const () as usize) };
        }
    }
}

#[cfg(unix)]
pub fn install_signal_style(style: SignalStyle) {
    signals::install(style);
}

#[cfg(windows)]
mod signals {
    use super::SignalStyle;
    use std::sync::atomic::{AtomicU8, Ordering};
    #[link(name = "kernel32", kind = "raw-dylib")]
    unsafe extern "system" {
        fn SetConsoleCtrlHandler(handler: extern "system" fn(u32) -> i32, add: i32) -> i32;
    }
    static STYLE: AtomicU8 = AtomicU8::new(0);
    extern "system" fn handler(event: u32) -> i32 {
        if event != 0 {
            return 0;
        }
        let count = super::SIGNALS.fetch_add(1, Ordering::Relaxed) + 1;
        super::EXIT.store(true, Ordering::Relaxed);
        match STYLE.load(Ordering::Relaxed) {
            0 => eprintln!("Signal caught, exiting!"),
            2 if count == 1 => eprintln!("Signal caught, finishing scan pass."),
            2 => eprintln!("Signal caught, aborting immediately."),
            _ => {}
        }
        1
    }
    pub fn install(style: SignalStyle) {
        STYLE.store(style as u8, Ordering::Relaxed);
        unsafe { SetConsoleCtrlHandler(handler, 1) };
    }
}

#[cfg(windows)]
pub fn install_signal_style(style: SignalStyle) {
    signals::install(style);
}

#[cfg(not(any(unix, windows)))]
pub fn install_signal_style(_: SignalStyle) {}

pub fn install_signals() {
    install_signal_style(SignalStyle::Exit);
}

pub fn install_quiet_signals() {
    install_signal_style(SignalStyle::Quiet);
}

#[cfg(unix)]
pub fn local_time(seconds: i64, format: &str) -> String {
    use std::ffi::{c_char, c_int, c_long};
    #[repr(C)]
    struct Tm {
        sec: c_int,
        min: c_int,
        hour: c_int,
        mday: c_int,
        mon: c_int,
        year: c_int,
        wday: c_int,
        yday: c_int,
        isdst: c_int,
        gmtoff: c_long,
        zone: *const c_char,
    }
    unsafe extern "C" {
        fn localtime_r(time: *const c_long, out: *mut Tm) -> *mut Tm;
        fn strftime(out: *mut c_char, max: usize, format: *const c_char, tm: *const Tm) -> usize;
    }
    let mut tm: Tm = unsafe { std::mem::zeroed() };
    if unsafe { localtime_r(&(seconds as c_long), &mut tm) }.is_null() {
        return String::new();
    }
    let Ok(format) = std::ffi::CString::new(format) else {
        return String::new();
    };
    let mut out = [0_u8; 128];
    let n = unsafe { strftime(out.as_mut_ptr().cast(), out.len(), format.as_ptr(), &tm) };
    String::from_utf8_lossy(&out[..n]).into_owned()
}

#[cfg(windows)]
pub fn local_time(seconds: i64, format: &str) -> String {
    use std::ffi::{c_char, c_int};
    #[repr(C)]
    struct Tm {
        fields: [c_int; 9],
    }
    unsafe extern "C" {
        fn _localtime64_s(out: *mut Tm, time: *const i64) -> c_int;
        fn strftime(out: *mut c_char, max: usize, format: *const c_char, tm: *const Tm) -> usize;
    }
    let mut tm = Tm { fields: [0; 9] };
    if unsafe { _localtime64_s(&mut tm, &seconds) } != 0 {
        return String::new();
    }
    let Ok(format) = std::ffi::CString::new(format) else {
        return String::new();
    };
    let mut out = [0_u8; 128];
    let n = unsafe { strftime(out.as_mut_ptr().cast(), out.len(), format.as_ptr(), &tm) };
    String::from_utf8_lossy(&out[..n]).into_owned()
}

pub fn unix_time() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

pub fn cfloat(value: f64, precision: usize) -> String {
    if value.is_nan() {
        if value.is_sign_negative() {
            "-nan"
        } else {
            "nan"
        }
        .into()
    } else {
        format!("{value:.precision$}")
    }
}

pub fn output(path: &str) -> std::io::Result<Box<dyn std::io::Write + Send>> {
    if path == "-" {
        Ok(Box::new(std::io::stdout()))
    } else {
        Ok(Box::new(std::fs::File::create(path)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }
    #[test]
    fn getopt_permutes_and_handles_attached_and_optional_arguments() {
        let (o, rest) = getopt(
            "t",
            &strings(&["out.bin", "-f", "100M", "-Ss2.4M", "-p", "-p5", "-x", "-"]),
            "f:s:Sp::",
        );
        let flat: Vec<(char, Option<&str>)> =
            o.iter().map(|o| (o.flag, o.arg.as_deref())).collect();
        assert_eq!(
            flat,
            vec![
                ('f', Some("100M")),
                ('S', None),
                ('s', Some("2.4M")),
                ('p', None),
                ('p', Some("5")),
                ('?', None)
            ]
        );
        assert_eq!(rest, strings(&["out.bin", "-"]));
        let (o, rest) = getopt("t", &strings(&["-f"]), "f:");
        assert_eq!(o[0].flag, '?');
        assert!(rest.is_empty());
    }
    #[test]
    fn c_number_parsing_matches_libc_prefix_rules() {
        assert_eq!(atofs("100.1M"), 100.1e6);
        assert_eq!(atofs("1.2G"), 1.2e9);
        assert_eq!(atofs("12k"), 12e3);
        assert_eq!(atofs("2048000"), 2048000.);
        assert_eq!(atoft("15m"), 900.);
        assert_eq!(atoft("1h"), 3600.);
        assert_eq!(atoft("10"), 10.);
        assert_eq!(atofp("20%"), 0.2);
        assert_eq!(atof("3.5dB"), 3.5);
        assert_eq!(atof("x"), 0.);
        assert_eq!(atof("1e3"), 1000.);
        assert_eq!(atoi("-42abc"), -42);
        assert_eq!(atoi("abc"), 0);
    }
}
