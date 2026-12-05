//! librtlsdr C ABI, implemented in Rust. See include/rtl-sdr.h for contracts.
//!
//! # Safety
//! C callers must supply writable output buffers of the documented size and
//! readable NUL-terminated strings. Callback contexts must outlive read_async.
//! Device tokens are checked in a registry; callbacks never run under its
//! mutex or the device mutex. Panics are contained at the ABI boundary.
// SPDX-License-Identifier: GPL-2.0-or-later
#![deny(unsafe_op_in_unsafe_fn)]
#![allow(clippy::missing_safety_doc)] // Contracts are shared with the installed upstream C header.
use rtl_sdr_rust::{
    device::{Device, DirectSampling, Model},
    usb::{self, DeviceInfo, Transport},
};
use std::{
    collections::HashMap,
    ffi::{c_char, c_int, c_void, CStr, CString},
    panic::{catch_unwind, AssertUnwindSafe},
    ptr,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, OnceLock,
    },
};

type Driver = Device<Box<dyn Transport>>;
#[repr(C)]
pub struct RtlsdrDev {
    _opaque: u8,
}
pub type Callback = Option<unsafe extern "C" fn(*mut u8, u32, *mut c_void)>;
struct Handle {
    _token: Box<RtlsdrDev>,
    driver: Mutex<Driver>,
    info: DeviceInfo,
    cancel: AtomicBool,
    streaming: AtomicBool,
}
fn registry() -> &'static Mutex<HashMap<usize, Arc<Handle>>> {
    static TABLE: OnceLock<Mutex<HashMap<usize, Arc<Handle>>>> = OnceLock::new();
    TABLE.get_or_init(|| Mutex::new(HashMap::new()))
}
fn handle(dev: *mut RtlsdrDev) -> Option<Arc<Handle>> {
    if dev.is_null() {
        None
    } else {
        registry().lock().ok()?.get(&(dev as usize)).cloned()
    }
}
fn insert(driver: Driver, info: DeviceInfo) -> *mut RtlsdrDev {
    let mut storage = Box::new(RtlsdrDev { _opaque: 0 });
    let token = &mut *storage as *mut RtlsdrDev;
    registry().lock().unwrap().insert(
        token as usize,
        Arc::new(Handle {
            _token: storage,
            driver: Mutex::new(driver),
            info,
            cancel: AtomicBool::new(false),
            streaming: AtomicBool::new(false),
        }),
    );
    token
}
fn boundary<R: Copy>(fallback: R, f: impl FnOnce() -> R) -> R {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(fallback)
}
fn apply(dev: *mut RtlsdrDev, f: impl FnOnce(&mut Driver) -> anyhow::Result<()>) -> c_int {
    boundary(-1, || {
        let Some(h) = handle(dev) else { return -1 };
        let Ok(mut d) = h.driver.lock() else {
            return -1;
        };
        match f(&mut d) {
            Ok(()) => 0,
            Err(_) => -22,
        }
    })
}
fn value<R: Copy>(dev: *mut RtlsdrDev, fallback: R, f: impl FnOnce(&Driver) -> R) -> R {
    boundary(fallback, || {
        let Some(h) = handle(dev) else {
            return fallback;
        };
        let Ok(d) = h.driver.lock() else {
            return fallback;
        };
        f(&d)
    })
}
unsafe fn copy_string(out: *mut c_char, value: &str) {
    if !out.is_null() {
        let bytes = value.as_bytes();
        let n = bytes.len().min(255);
        unsafe {
            ptr::copy_nonoverlapping(bytes.as_ptr(), out.cast(), n);
            out.add(n).write(0);
        }
    }
}
unsafe fn copy_info(
    info: &DeviceInfo,
    manufacturer: *mut c_char,
    product: *mut c_char,
    serial: *mut c_char,
) {
    unsafe {
        copy_string(manufacturer, &info.manufacturer);
        copy_string(product, &info.product);
        copy_string(serial, &info.serial);
    }
}

#[no_mangle]
pub extern "C" fn rtlsdr_get_device_count() -> u32 {
    boundary(0, || usb::devices().map_or(0, |d| d.len() as u32))
}
#[no_mangle]
pub extern "C" fn rtlsdr_get_device_name(index: u32) -> *const c_char {
    boundary(c"".as_ptr(), || {
        let Some(info) = usb::devices()
            .ok()
            .and_then(|v| v.get(index as usize).cloned())
        else {
            return c"".as_ptr();
        };
        static NAMES: OnceLock<Mutex<HashMap<(u16, u16), &'static CStr>>> = OnceLock::new();
        let mut names = NAMES
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
            .unwrap();
        names
            .entry((info.vendor_id, info.product_id))
            .or_insert_with(|| {
                Box::leak(
                    CString::new(usb::device_name(info.vendor_id, info.product_id))
                        .unwrap()
                        .into_boxed_c_str(),
                )
            })
            .as_ptr()
    })
}
#[no_mangle]
pub unsafe extern "C" fn rtlsdr_get_device_usb_strings(
    index: u32,
    manufacturer: *mut c_char,
    product: *mut c_char,
    serial: *mut c_char,
) -> c_int {
    boundary(-1, || {
        let Some(info) = usb::devices()
            .ok()
            .and_then(|v| v.get(index as usize).cloned())
        else {
            return -1;
        };
        unsafe { copy_info(&info, manufacturer, product, serial) };
        0
    })
}
#[no_mangle]
pub unsafe extern "C" fn rtlsdr_get_index_by_serial(serial: *const c_char) -> c_int {
    boundary(-1, || {
        if serial.is_null() {
            return -1;
        }
        let Ok(serial) = unsafe { CStr::from_ptr(serial) }.to_str() else {
            return -3;
        };
        let list = usb::devices().unwrap_or_default();
        if list.is_empty() {
            return -2;
        }
        list.iter()
            .position(|d| d.serial == serial)
            .map_or(-3, |i| i as c_int)
    })
}
#[no_mangle]
pub unsafe extern "C" fn rtlsdr_open(out: *mut *mut RtlsdrDev, index: u32) -> c_int {
    boundary(-1, || {
        if out.is_null() {
            return -1;
        }
        unsafe { out.write(ptr::null_mut()) };
        let Some(info) = usb::devices()
            .ok()
            .and_then(|v| v.get(index as usize).cloned())
        else {
            return -1;
        };
        let detach = std::env::var_os("RTLSDR_DETACH_KERNEL_DRIVER").is_some_and(|v| v != "0");
        let transport = match usb::Usb::open(&info, detach) {
            Ok(t) => Box::new(t) as Box<dyn Transport>,
            Err(error) => {
                return error
                    .chain()
                    .find_map(|e| e.downcast_ref::<std::io::Error>())
                    .map_or(-1, |e| {
                        if e.kind() == std::io::ErrorKind::PermissionDenied {
                            -3
                        } else {
                            -1
                        }
                    });
            }
        };
        let Ok(driver) = Device::initialize(
            transport,
            Model::identify(&info.manufacturer, &info.product),
        ) else {
            return -1;
        };
        unsafe { out.write(insert(driver, info)) };
        0
    })
}
#[no_mangle]
pub extern "C" fn rtlsdr_close(dev: *mut RtlsdrDev) -> c_int {
    boundary(-1, || {
        let mut table = registry().lock().unwrap();
        let Some(h) = table.get(&(dev as usize)) else {
            return -1;
        };
        if h.streaming.load(Ordering::Acquire) {
            return -2;
        }
        let h = table.remove(&(dev as usize)).unwrap();
        drop(table);
        drop(h);
        0
    })
}
#[no_mangle]
pub unsafe extern "C" fn rtlsdr_get_usb_strings(
    dev: *mut RtlsdrDev,
    manufacturer: *mut c_char,
    product: *mut c_char,
    serial: *mut c_char,
) -> c_int {
    boundary(-1, || {
        let Some(h) = handle(dev) else { return -1 };
        unsafe { copy_info(&h.info, manufacturer, product, serial) };
        0
    })
}
#[no_mangle]
pub unsafe extern "C" fn rtlsdr_check_dongle_model(
    dev: *mut c_void,
    manufacturer: *mut c_char,
    product: *mut c_char,
) -> c_int {
    boundary(0, || {
        if manufacturer.is_null() || product.is_null() {
            return 0;
        }
        let Some(h) = handle(dev.cast()) else {
            return 0;
        };
        let m = unsafe { CStr::from_ptr(manufacturer) }.to_bytes();
        let p = unsafe { CStr::from_ptr(product) }.to_bytes();
        c_int::from(m == h.info.manufacturer.as_bytes() && p == h.info.product.as_bytes())
    })
}
#[no_mangle]
pub extern "C" fn rtlsdr_set_xtal_freq(dev: *mut RtlsdrDev, rtl: u32, tuner: u32) -> c_int {
    if handle(dev).is_none() {
        return -1;
    }
    if rtl != 0 && !(28_799_000..=28_801_000).contains(&rtl) {
        return -2;
    }
    apply(dev, |d| d.set_xtal_freq(rtl, tuner))
}
#[no_mangle]
pub unsafe extern "C" fn rtlsdr_get_xtal_freq(
    dev: *mut RtlsdrDev,
    rtl: *mut u32,
    tuner: *mut u32,
) -> c_int {
    boundary(-1, || {
        let Some(h) = handle(dev) else { return -1 };
        let Ok(d) = h.driver.lock() else { return -1 };
        let (a, b) = d.xtal_freq();
        unsafe {
            if !rtl.is_null() {
                rtl.write(a);
            }
            if !tuner.is_null() {
                tuner.write(b);
            }
        }
        0
    })
}
#[no_mangle]
pub extern "C" fn rtlsdr_set_center_freq(dev: *mut RtlsdrDev, hz: u32) -> c_int {
    apply(dev, |d| {
        let result = d.set_frequency(hz);
        if result.is_err() {
            d.center_hz = 0;
        }
        result
    })
}
#[no_mangle]
pub extern "C" fn rtlsdr_get_center_freq(dev: *mut RtlsdrDev) -> u32 {
    value(dev, 0, |d| d.center_hz)
}
#[no_mangle]
pub extern "C" fn rtlsdr_set_freq_correction(dev: *mut RtlsdrDev, ppm: c_int) -> c_int {
    if handle(dev).is_none() {
        return -1;
    }
    if value(dev, i32::MIN, |d| d.ppm) == ppm {
        return -2;
    }
    apply(dev, |d| d.set_ppm(ppm))
}
#[no_mangle]
pub extern "C" fn rtlsdr_get_freq_correction(dev: *mut RtlsdrDev) -> c_int {
    value(dev, 0, |d| d.ppm)
}
#[no_mangle]
pub extern "C" fn rtlsdr_get_tuner_type(dev: *mut RtlsdrDev) -> c_int {
    value(dev, 0, |d| d.tuner.kind as c_int)
}
#[no_mangle]
pub unsafe extern "C" fn rtlsdr_get_tuner_gains(dev: *mut RtlsdrDev, out: *mut c_int) -> c_int {
    boundary(-1, || {
        let Some(h) = handle(dev) else { return -1 };
        let Ok(d) = h.driver.lock() else { return -1 };
        let gains = d.tuner.kind.gains();
        if !out.is_null() {
            unsafe { ptr::copy_nonoverlapping(gains.as_ptr(), out, gains.len()) };
        }
        gains.len() as c_int
    })
}
#[no_mangle]
pub extern "C" fn rtlsdr_set_tuner_gain(dev: *mut RtlsdrDev, gain: c_int) -> c_int {
    apply(dev, |d| {
        let result = d.set_gain_value(gain);
        if result.is_err() {
            d.gain = 0;
        }
        result
    })
}
#[no_mangle]
pub extern "C" fn rtlsdr_get_tuner_gain(dev: *mut RtlsdrDev) -> c_int {
    value(dev, 0, |d| d.gain)
}
#[no_mangle]
pub extern "C" fn rtlsdr_set_tuner_gain_mode(dev: *mut RtlsdrDev, manual: c_int) -> c_int {
    apply(dev, |d| d.set_gain_mode(manual != 0))
}
#[no_mangle]
pub extern "C" fn rtlsdr_set_tuner_if_gain(
    dev: *mut RtlsdrDev,
    stage: c_int,
    gain: c_int,
) -> c_int {
    apply(dev, |d| {
        let stage = u8::try_from(stage)?;
        d.set_if_gain(stage, gain)
    })
}
#[no_mangle]
pub extern "C" fn rtlsdr_set_tuner_bandwidth(dev: *mut RtlsdrDev, hz: u32) -> c_int {
    apply(dev, |d| d.set_bandwidth(hz))
}
#[no_mangle]
pub extern "C" fn rtlsdr_set_sample_rate(dev: *mut RtlsdrDev, hz: u32) -> c_int {
    apply(dev, |d| d.set_sample_rate(hz).map(|_| ()))
}
#[no_mangle]
pub extern "C" fn rtlsdr_get_sample_rate(dev: *mut RtlsdrDev) -> u32 {
    value(dev, 0, |d| d.sample_rate)
}
#[no_mangle]
pub extern "C" fn rtlsdr_set_testmode(dev: *mut RtlsdrDev, on: c_int) -> c_int {
    apply(dev, |d| d.set_test_mode(on != 0))
}
#[no_mangle]
pub extern "C" fn rtlsdr_set_agc_mode(dev: *mut RtlsdrDev, on: c_int) -> c_int {
    apply(dev, |d| d.set_agc(on != 0))
}
#[no_mangle]
pub extern "C" fn rtlsdr_set_direct_sampling(dev: *mut RtlsdrDev, on: c_int) -> c_int {
    let policy = match on {
        0 => DirectSampling::Auto,
        1 => DirectSampling::I,
        2 => DirectSampling::Q,
        _ => return -1,
    };
    apply(dev, |d| d.set_direct_sampling(policy))
}
#[no_mangle]
pub extern "C" fn rtlsdr_get_direct_sampling(dev: *mut RtlsdrDev) -> c_int {
    value(dev, -1, |d| d.direct_sampling().into())
}
#[no_mangle]
pub extern "C" fn rtlsdr_set_offset_tuning(dev: *mut RtlsdrDev, on: c_int) -> c_int {
    if handle(dev).is_none() {
        return -1;
    }
    if value(dev, false, |d| d.tuner.kind.is_rafael()) {
        let result = apply(dev, |d| d.set_bias(on != 0));
        return if result == 0 { -2 } else { result };
    }
    if value(dev, 0, |d| d.direct_sampling()) != 0 {
        return -3;
    }
    apply(dev, |d| d.set_offset_tuning(on != 0))
}
#[no_mangle]
pub extern "C" fn rtlsdr_get_offset_tuning(dev: *mut RtlsdrDev) -> c_int {
    value(dev, -1, |d| c_int::from(d.offset_hz > 0))
}
#[no_mangle]
pub extern "C" fn rtlsdr_set_dithering(dev: *mut RtlsdrDev, on: c_int) -> c_int {
    if handle(dev).is_none() {
        return -1;
    }
    if !value(dev, false, |d| d.tuner.kind.is_rafael()) {
        return 1;
    }
    apply(dev, |d| d.set_dithering(on != 0))
}
#[no_mangle]
pub extern "C" fn rtlsdr_set_bias_tee(dev: *mut RtlsdrDev, on: c_int) -> c_int {
    apply(dev, |d| d.set_bias(on != 0))
}
#[no_mangle]
pub extern "C" fn rtlsdr_set_bias_tee_gpio(dev: *mut RtlsdrDev, gpio: c_int, on: c_int) -> c_int {
    apply(dev, |d| {
        let pin = u8::try_from(gpio)?;
        d.bus.gpio_output(pin)?;
        d.bus.gpio_level(pin, on != 0)
    })
}
#[no_mangle]
pub extern "C" fn rtlsdr_set_gpio_output(dev: *mut RtlsdrDev, pin: u8) -> c_int {
    apply(dev, |d| d.bus.gpio_output(pin))
}
#[no_mangle]
pub extern "C" fn rtlsdr_set_gpio_input(dev: *mut RtlsdrDev, pin: u8) -> c_int {
    apply(dev, |d| d.bus.gpio_input(pin))
}
#[no_mangle]
pub extern "C" fn rtlsdr_set_gpio_bit(dev: *mut RtlsdrDev, pin: u8, on: c_int) -> c_int {
    apply(dev, |d| d.bus.gpio_level(pin, on != 0))
}
#[no_mangle]
pub extern "C" fn rtlsdr_set_gpio_byte(dev: *mut RtlsdrDev, on: c_int) -> c_int {
    apply(dev, |d| d.bus.gpio_byte(on as u8))
}
#[no_mangle]
pub unsafe extern "C" fn rtlsdr_get_gpio_bit(
    dev: *mut RtlsdrDev,
    pin: u8,
    out: *mut c_int,
) -> c_int {
    if out.is_null() {
        return -1;
    }
    apply(dev, |d| {
        let result = d.bus.gpio_read(pin)?;
        unsafe { out.write(result.into()) };
        Ok(())
    })
}
#[no_mangle]
pub unsafe extern "C" fn rtlsdr_get_gpio_byte(dev: *mut RtlsdrDev, out: *mut c_int) -> c_int {
    if out.is_null() {
        return -1;
    }
    apply(dev, |d| {
        let result = d.bus.reg(2, 0x3002)?;
        unsafe { out.write(result.into()) };
        Ok(())
    })
}
#[no_mangle]
pub unsafe extern "C" fn rtlsdr_set_gpio_status(dev: *mut RtlsdrDev, out: *mut c_int) -> c_int {
    if out.is_null() {
        return -1;
    }
    apply(dev, |d| {
        let result = d.bus.reg(2, 0x3004)?;
        unsafe { out.write(result.into()) };
        Ok(())
    })
}
#[no_mangle]
pub unsafe extern "C" fn rtlsdr_read_eeprom(
    dev: *mut RtlsdrDev,
    out: *mut u8,
    offset: u8,
    len: u16,
) -> c_int {
    if handle(dev).is_none() || out.is_null() {
        return -1;
    }
    if usize::from(offset) + usize::from(len) > 256 {
        return -2;
    }
    let result = apply(dev, |d| {
        d.bus.eeprom_read(offset.into(), unsafe {
            std::slice::from_raw_parts_mut(out, len.into())
        })
    });
    if result < 0 {
        -3
    } else {
        0
    }
}
#[no_mangle]
pub unsafe extern "C" fn rtlsdr_write_eeprom(
    dev: *mut RtlsdrDev,
    data: *mut u8,
    offset: u8,
    len: u16,
) -> c_int {
    if handle(dev).is_none() || data.is_null() {
        return -1;
    }
    if usize::from(offset) + usize::from(len) > 256 {
        return -2;
    }
    let result = apply(dev, |d| {
        d.bus.eeprom_write(offset.into(), unsafe {
            std::slice::from_raw_parts(data, len.into())
        })
    });
    if result < 0 {
        -3
    } else {
        0
    }
}
#[no_mangle]
pub extern "C" fn rtlsdr_reset_buffer(dev: *mut RtlsdrDev) -> c_int {
    apply(dev, |d| d.reset_buffer())
}
#[no_mangle]
pub unsafe extern "C" fn rtlsdr_read_sync(
    dev: *mut RtlsdrDev,
    out: *mut c_void,
    len: c_int,
    n_read: *mut c_int,
) -> c_int {
    if !n_read.is_null() {
        unsafe { n_read.write(0) };
    }
    if out.is_null() || len <= 0 || len % 512 != 0 {
        return -1;
    }
    apply(dev, |d| {
        let size = d.read(unsafe { std::slice::from_raw_parts_mut(out.cast(), len as usize) })?;
        if !n_read.is_null() {
            unsafe { n_read.write(size as c_int) };
        }
        Ok(())
    })
}
#[no_mangle]
pub extern "C" fn rtlsdr_cancel_async(dev: *mut RtlsdrDev) -> c_int {
    boundary(-1, || {
        let Some(h) = handle(dev) else { return -1 };
        if !h.streaming.load(Ordering::Acquire) {
            return -2;
        }
        h.cancel.store(true, Ordering::Release);
        0
    })
}
struct StreamGuard(Arc<Handle>);
impl Drop for StreamGuard {
    fn drop(&mut self) {
        self.0.streaming.store(false, Ordering::Release);
    }
}
#[no_mangle]
pub unsafe extern "C" fn rtlsdr_read_async(
    dev: *mut RtlsdrDev,
    callback: Callback,
    ctx: *mut c_void,
    buf_num: u32,
    buf_len: u32,
) -> c_int {
    boundary(-1, || {
        let h = {
            let Ok(table) = registry().lock() else {
                return -1;
            };
            let Some(h) = table.get(&(dev as usize)).cloned() else {
                return -1;
            };
            if h.streaming.swap(true, Ordering::AcqRel) {
                return -2;
            }
            h.cancel.store(false, Ordering::Release);
            h
        };
        let _stream = StreamGuard(h.clone());
        let count = if buf_num == 0 { 15 } else { buf_num as usize };
        let length = if buf_len > 0 && buf_len.is_multiple_of(512) {
            buf_len as usize
        } else {
            262144
        };
        if count > 1024
            || length > 16 * 1024 * 1024
            || count.saturating_mul(length) > 256 * 1024 * 1024
        {
            return -22;
        }
        let queued = {
            let Ok(d) = h.driver.lock() else {
                return -1;
            };
            match d.stream(count, length) {
                Ok(stream) => stream,
                Err(_) => return -12,
            }
        };
        let mut deliver = |buffer: &mut [u8]| {
            if !h.cancel.load(Ordering::Acquire) {
                if let Some(callback) = callback {
                    unsafe { callback(buffer.as_mut_ptr(), buffer.len() as u32, ctx) };
                }
            }
            !h.cancel.load(Ordering::Acquire)
        };
        if let Some(mut queued) = queued {
            return match queued.run(&h.cancel, &mut deliver) {
                Ok(()) => 0,
                Err(_) => -1,
            };
        }
        let mut buffers = Vec::with_capacity(count);
        for _ in 0..count {
            let mut buffer = Vec::new();
            if buffer.try_reserve_exact(length).is_err() {
                return -12;
            }
            buffer.resize(length, 0);
            buffers.push(buffer);
        }
        let mut index = 0;
        while !h.cancel.load(Ordering::Acquire) {
            let buffer = &mut buffers[index];
            let n = {
                let Ok(mut d) = h.driver.lock() else {
                    return -1;
                };
                match d.read(buffer) {
                    Ok(n) => n,
                    Err(_) => return -1,
                }
            };
            if n == 0 {
                return -1;
            }
            deliver(&mut buffer[..n]);
            index = (index + 1) % count;
        }
        0
    })
}
#[no_mangle]
pub unsafe extern "C" fn rtlsdr_wait_async(
    dev: *mut RtlsdrDev,
    callback: Callback,
    ctx: *mut c_void,
) -> c_int {
    unsafe { rtlsdr_read_async(dev, callback, ctx, 0, 0) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::{bail, Result};
    struct Mock {
        register: [u8; 256],
    }
    impl Transport for Mock {
        fn control(
            &mut self,
            input: bool,
            value: u16,
            index: u16,
            data: &mut [u8],
        ) -> Result<usize> {
            if index == 0x610 && !data.is_empty() {
                self.register[value as usize] = data[0];
            }
            if input {
                data.fill(0);
                if index == 0x600 {
                    if value == 0xa0 {
                        bail!("mock has no EEPROM");
                    }
                    if value == 0x34 {
                        if data.len() == 1 && self.register[0x34] == 0 {
                            data[0] = 0x69;
                        }
                        if data.len() > 2 {
                            data[2] = 0x02;
                        }
                        if data.len() > 4 {
                            data[4] = 0x88;
                        }
                    }
                }
            }
            Ok(data.len())
        }
        fn bulk(&mut self, data: &mut [u8]) -> Result<usize> {
            for (i, v) in data.iter_mut().enumerate() {
                *v = i as u8;
            }
            Ok(data.len())
        }
    }
    fn fake() -> *mut RtlsdrDev {
        let bus = Box::new(Mock { register: [0; 256] }) as Box<dyn Transport>;
        let driver = Device::initialize(bus, Model::Generic).unwrap();
        insert(
            driver,
            DeviceInfo {
                index: 0,
                vendor_id: 0xbda,
                product_id: 0x2838,
                manufacturer: "RTLSDRBlog".into(),
                product: "Blog V3".into(),
                serial: "test".into(),
                path: "/mock".into(),
            },
        )
    }
    #[test]
    fn null_and_unknown_device_tokens_are_rejected() {
        let null = ptr::null_mut();
        assert_eq!(rtlsdr_close(null), -1);
        assert_eq!(rtlsdr_set_center_freq(null, 100000000), -1);
        assert_eq!(rtlsdr_get_tuner_type(null), 0);
        assert_eq!(rtlsdr_get_direct_sampling(null), -1);
        assert_eq!(rtlsdr_close(ptr::dangling_mut::<RtlsdrDev>()), -1);
        unsafe {
            assert_eq!(rtlsdr_open(ptr::null_mut(), 0), -1);
            assert_eq!(rtlsdr_read_async(null, None, ptr::null_mut(), 0, 0), -1);
        }
    }
    #[test]
    fn device_settings_strings_gains_and_sync_read_cross_the_c_boundary() {
        let dev = fake();
        assert_eq!(rtlsdr_get_tuner_type(dev), 5);
        assert_eq!(rtlsdr_set_center_freq(dev, 100000000), 0);
        assert_eq!(rtlsdr_get_center_freq(dev), 100000000);
        assert!(rtlsdr_set_center_freq(dev, 2_200_000_000) < 0);
        assert_eq!(rtlsdr_get_center_freq(dev), 0);
        assert_eq!(rtlsdr_set_center_freq(dev, 100000000), 0);
        assert_eq!(rtlsdr_set_sample_rate(dev, 400000), -22);
        assert_eq!(rtlsdr_set_sample_rate(dev, 2400000), 0);
        assert_eq!(rtlsdr_get_sample_rate(dev), 2400000);
        let mut gains = [0; 32];
        unsafe {
            assert_eq!(rtlsdr_get_tuner_gains(dev, ptr::null_mut()), 29);
            assert_eq!(rtlsdr_get_tuner_gains(dev, gains.as_mut_ptr()), 29);
        }
        assert_eq!(gains[28], 496);
        assert_eq!(rtlsdr_set_tuner_gain(dev, 280), 0);
        assert_eq!(rtlsdr_get_tuner_gain(dev), 280);
        let mut strings: [c_char; 256] = [0; 256];
        unsafe {
            assert_eq!(
                rtlsdr_get_usb_strings(dev, strings.as_mut_ptr(), ptr::null_mut(), ptr::null_mut()),
                0
            );
            assert_eq!(CStr::from_ptr(strings.as_ptr()).to_bytes(), b"RTLSDRBlog");
        }
        let mut buffer = [0_u8; 512];
        let mut n = 0;
        unsafe {
            assert_eq!(
                rtlsdr_read_sync(dev, buffer.as_mut_ptr().cast(), 512, &mut n),
                0
            );
        }
        assert_eq!(n, 512);
        assert_eq!(buffer[3], 3);
        assert_eq!(rtlsdr_set_gpio_output(dev, 8), -22);
        assert_eq!(rtlsdr_close(dev), 0);
        assert_eq!(rtlsdr_close(dev), -1);
    }
    struct CallbackState {
        dev: *mut RtlsdrDev,
        count: usize,
        len: u32,
        set_result: i32,
        close_result: i32,
        cancel_result: i32,
    }
    unsafe extern "C" fn callback(data: *mut u8, len: u32, ctx: *mut c_void) {
        let state = unsafe { &mut *ctx.cast::<CallbackState>() };
        state.count += 1;
        state.len = len;
        state.set_result = if unsafe { data.add(1).read() } == 1 {
            rtlsdr_set_center_freq(state.dev, 101000000)
        } else {
            -100
        };
        state.close_result = rtlsdr_close(state.dev);
        state.cancel_result = rtlsdr_cancel_async(state.dev);
    }
    #[test]
    fn callback_can_retune_and_cancel_without_deadlocking_and_close_cannot_free_active_stream() {
        let dev = fake();
        let mut state = CallbackState {
            dev,
            count: 0,
            len: 0,
            set_result: -1,
            close_result: 0,
            cancel_result: -1,
        };
        let result = unsafe {
            rtlsdr_read_async(
                dev,
                Some(callback),
                (&mut state as *mut CallbackState).cast(),
                2,
                512,
            )
        };
        assert_eq!(result, 0);
        assert_eq!(state.count, 1);
        assert_eq!(state.len, 512);
        assert_eq!(state.set_result, 0);
        assert_eq!(state.close_result, -2);
        assert_eq!(state.cancel_result, 0);
        assert_eq!(rtlsdr_cancel_async(dev), -2);
        assert_eq!(rtlsdr_get_center_freq(dev), 101000000);
        assert_eq!(rtlsdr_close(dev), 0);
    }
    #[test]
    fn default_async_buffer_length_and_eeprom_bound_errors_match_header_contract() {
        let dev = fake();
        let mut state = CallbackState {
            dev,
            count: 0,
            len: 0,
            set_result: -1,
            close_result: 0,
            cancel_result: -1,
        };
        assert_eq!(
            unsafe {
                rtlsdr_read_async(
                    dev,
                    Some(callback),
                    (&mut state as *mut CallbackState).cast(),
                    1,
                    3,
                )
            },
            0
        );
        assert_eq!(state.len, 262144);
        let mut data = [0; 2];
        assert_eq!(
            unsafe { rtlsdr_read_eeprom(dev, data.as_mut_ptr(), 255, 2) },
            -2
        );
        assert_eq!(
            unsafe { rtlsdr_write_eeprom(dev, data.as_mut_ptr(), 255, 2) },
            -2
        );
        assert_eq!(rtlsdr_close(dev), 0);
    }
}
