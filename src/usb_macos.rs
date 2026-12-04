// SPDX-License-Identifier: GPL-2.0-or-later
use super::{BulkStream, DeviceInfo, Transport};
use anyhow::{bail, Context, Result};
use std::{
    cell::RefCell,
    collections::VecDeque,
    ffi::{c_char, c_void, CStr, CString},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

type IoReturn = i32;
type IoObject = u32;
type CfRef = *const c_void;
type Callback = extern "C" fn(*mut c_void, IoReturn, *mut c_void);

#[repr(C)]
#[derive(Clone, Copy)]
struct UuidBytes([u8; 16]);

#[repr(C)]
struct PlugIn {
    reserved: *mut c_void,
    query_interface: unsafe extern "C" fn(*mut c_void, UuidBytes, *mut *mut c_void) -> i32,
    add_ref: unsafe extern "C" fn(*mut c_void) -> u32,
    release: unsafe extern "C" fn(*mut c_void) -> u32,
    version: u16,
    revision: u16,
    probe: *const c_void,
    start: *const c_void,
    stop: *const c_void,
}

#[repr(C)]
struct DeviceRequest {
    request_type: u8,
    request: u8,
    value: u16,
    index: u16,
    length: u16,
    data: *mut c_void,
    done: u32,
    no_data_timeout: u32,
    completion_timeout: u32,
}

#[repr(C)]
struct FindInterface {
    class: u16,
    subclass: u16,
    protocol: u16,
    alternate: u16,
}

type Unused = *const c_void;

#[repr(C)]
struct DeviceInterface {
    reserved: *mut c_void,
    query_interface: unsafe extern "C" fn(*mut c_void, UuidBytes, *mut *mut c_void) -> i32,
    add_ref: unsafe extern "C" fn(*mut c_void) -> u32,
    release: unsafe extern "C" fn(*mut c_void) -> u32,
    create_async_event_source: Unused,
    get_async_event_source: Unused,
    create_async_port: Unused,
    get_async_port: Unused,
    open: unsafe extern "C" fn(*mut c_void) -> IoReturn,
    close: unsafe extern "C" fn(*mut c_void) -> IoReturn,
    get_class: Unused,
    get_subclass: Unused,
    get_protocol: Unused,
    get_vendor: Unused,
    get_product: Unused,
    get_release: Unused,
    get_address: Unused,
    get_bus_power: Unused,
    get_speed: Unused,
    get_configuration_count: unsafe extern "C" fn(*mut c_void, *mut u8) -> IoReturn,
    get_location: Unused,
    get_configuration_descriptor: unsafe extern "C" fn(*mut c_void, u8, *mut *const u8) -> IoReturn,
    get_configuration: unsafe extern "C" fn(*mut c_void, *mut u8) -> IoReturn,
    set_configuration: unsafe extern "C" fn(*mut c_void, u8) -> IoReturn,
    get_bus_frame: Unused,
    reset: Unused,
    request: Unused,
    request_async: Unused,
    create_interface_iterator:
        unsafe extern "C" fn(*mut c_void, *mut FindInterface, *mut IoObject) -> IoReturn,
    open_seize: Unused,
    request_timeout: unsafe extern "C" fn(*mut c_void, *mut DeviceRequest) -> IoReturn,
}

#[repr(C)]
struct InterfaceInterface {
    reserved: *mut c_void,
    query_interface: unsafe extern "C" fn(*mut c_void, UuidBytes, *mut *mut c_void) -> i32,
    add_ref: unsafe extern "C" fn(*mut c_void) -> u32,
    release: unsafe extern "C" fn(*mut c_void) -> u32,
    create_async_event_source: unsafe extern "C" fn(*mut c_void, *mut CfRef) -> IoReturn,
    get_async_event_source: unsafe extern "C" fn(*mut c_void) -> CfRef,
    create_async_port: Unused,
    get_async_port: Unused,
    open: unsafe extern "C" fn(*mut c_void) -> IoReturn,
    close: unsafe extern "C" fn(*mut c_void) -> IoReturn,
    get_class: Unused,
    get_subclass: Unused,
    get_protocol: Unused,
    get_vendor: Unused,
    get_product: Unused,
    get_release: Unused,
    get_configuration_value: Unused,
    get_interface_number: Unused,
    get_alternate_setting: Unused,
    get_endpoint_count: unsafe extern "C" fn(*mut c_void, *mut u8) -> IoReturn,
    get_location: Unused,
    get_device: Unused,
    set_alternate_interface: Unused,
    get_bus_frame: Unused,
    control_request: Unused,
    control_request_async: Unused,
    get_pipe_properties: unsafe extern "C" fn(
        *mut c_void,
        u8,
        *mut u8,
        *mut u8,
        *mut u8,
        *mut u16,
        *mut u8,
    ) -> IoReturn,
    get_pipe_status: Unused,
    abort_pipe: unsafe extern "C" fn(*mut c_void, u8) -> IoReturn,
    reset_pipe: Unused,
    clear_pipe_stall: unsafe extern "C" fn(*mut c_void, u8) -> IoReturn,
    read_pipe: Unused,
    write_pipe: Unused,
    read_pipe_async:
        unsafe extern "C" fn(*mut c_void, u8, *mut c_void, u32, Callback, *mut c_void) -> IoReturn,
    write_pipe_async: Unused,
    read_isoch_async: Unused,
    write_isoch_async: Unused,
    control_request_timeout: Unused,
    control_request_async_timeout: Unused,
    read_pipe_timeout:
        unsafe extern "C" fn(*mut c_void, u8, *mut c_void, *mut u32, u32, u32) -> IoReturn,
}

const RETURN_SUCCESS: IoReturn = 0;
const RETURN_EXCLUSIVE_ACCESS: IoReturn = 0xe000_02c5_u32 as i32;
const RETURN_ABORTED: IoReturn = 0xe000_02eb_u32 as i32;
const RETURN_UNDERRUN: IoReturn = 0xe000_02e8_u32 as i32;
const RETURN_NO_DEVICE: IoReturn = 0xe000_02c0_u32 as i32;
const UTF8: u32 = 0x0800_0100;
const NUMBER_SINT32: i32 = 3;

const DEVICE_USER_CLIENT: [u8; 16] = [
    0x9d, 0xc7, 0xb7, 0x80, 0x9e, 0xc0, 0x11, 0xd4, 0xa5, 0x4f, 0x00, 0x0a, 0x27, 0x05, 0x28, 0x61,
];
const INTERFACE_USER_CLIENT: [u8; 16] = [
    0x2d, 0x97, 0x86, 0xc6, 0x9e, 0xf3, 0x11, 0xd4, 0xad, 0x51, 0x00, 0x0a, 0x27, 0x05, 0x28, 0x61,
];
const CF_PLUGIN: [u8; 16] = [
    0xc2, 0x44, 0xe8, 0x58, 0x10, 0x9c, 0x11, 0xd4, 0x91, 0xd4, 0x00, 0x50, 0xe4, 0xc6, 0x42, 0x6f,
];
const DEVICE_INTERFACE_182: [u8; 16] = [
    0x15, 0x2f, 0xc4, 0x96, 0x48, 0x91, 0x11, 0xd5, 0x9d, 0x52, 0x00, 0x0a, 0x27, 0x80, 0x1e, 0x86,
];
const INTERFACE_INTERFACE_182: [u8; 16] = [
    0x49, 0x23, 0xac, 0x4c, 0x48, 0x96, 0x11, 0xd5, 0x92, 0x08, 0x00, 0x0a, 0x27, 0x80, 0x1e, 0x86,
];

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOServiceMatching(name: *const c_char) -> CfRef;
    fn IOServiceGetMatchingServices(
        port: u32,
        matching: CfRef,
        iterator: *mut IoObject,
    ) -> IoReturn;
    fn IOServiceGetMatchingService(port: u32, matching: CfRef) -> IoObject;
    fn IORegistryEntryIDMatching(id: u64) -> CfRef;
    fn IOIteratorNext(iterator: IoObject) -> IoObject;
    fn IOObjectRelease(object: IoObject) -> IoReturn;
    fn IORegistryEntryCreateCFProperty(
        entry: IoObject,
        key: CfRef,
        allocator: CfRef,
        options: u32,
    ) -> CfRef;
    fn IORegistryEntryGetRegistryEntryID(entry: IoObject, id: *mut u64) -> IoReturn;
    fn IOCreatePlugInInterfaceForService(
        service: IoObject,
        plugin_type: CfRef,
        interface_type: CfRef,
        out: *mut *mut *mut PlugIn,
        score: *mut i32,
    ) -> IoReturn;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFRunLoopDefaultMode: CfRef;
    fn CFUUIDGetConstantUUIDWithBytes(
        allocator: CfRef,
        b0: u8,
        b1: u8,
        b2: u8,
        b3: u8,
        b4: u8,
        b5: u8,
        b6: u8,
        b7: u8,
        b8: u8,
        b9: u8,
        b10: u8,
        b11: u8,
        b12: u8,
        b13: u8,
        b14: u8,
        b15: u8,
    ) -> CfRef;
    fn CFStringCreateWithCString(allocator: CfRef, text: *const c_char, encoding: u32) -> CfRef;
    fn CFStringGetCString(string: CfRef, buffer: *mut c_char, size: isize, encoding: u32) -> u8;
    fn CFStringGetTypeID() -> usize;
    fn CFNumberGetValue(number: CfRef, kind: i32, out: *mut c_void) -> u8;
    fn CFNumberGetTypeID() -> usize;
    fn CFGetTypeID(object: CfRef) -> usize;
    fn CFRelease(object: CfRef);
    fn CFRunLoopGetCurrent() -> CfRef;
    fn CFRunLoopAddSource(run_loop: CfRef, source: CfRef, mode: CfRef);
    fn CFRunLoopRemoveSource(run_loop: CfRef, source: CfRef, mode: CfRef);
    fn CFRunLoopRunInMode(mode: CfRef, seconds: f64, return_after_source: u8) -> i32;
}

fn uuid(b: [u8; 16]) -> CfRef {
    unsafe {
        CFUUIDGetConstantUUIDWithBytes(
            std::ptr::null(),
            b[0],
            b[1],
            b[2],
            b[3],
            b[4],
            b[5],
            b[6],
            b[7],
            b[8],
            b[9],
            b[10],
            b[11],
            b[12],
            b[13],
            b[14],
            b[15],
        )
    }
}

fn kern(code: IoReturn, what: &str) -> Result<()> {
    if code == RETURN_SUCCESS {
        Ok(())
    } else {
        bail!("{what} failed (IOKit error 0x{:08x})", code as u32)
    }
}

fn property(entry: IoObject, key: &str) -> Option<CfRef> {
    let key = CString::new(key).ok()?;
    let name = unsafe { CFStringCreateWithCString(std::ptr::null(), key.as_ptr(), UTF8) };
    if name.is_null() {
        return None;
    }
    let value = unsafe { IORegistryEntryCreateCFProperty(entry, name, std::ptr::null(), 0) };
    unsafe { CFRelease(name) };
    (!value.is_null()).then_some(value)
}

fn string_property(entry: IoObject, keys: &[&str]) -> String {
    for key in keys {
        let Some(value) = property(entry, key) else {
            continue;
        };
        let mut buffer = [0 as c_char; 256];
        let ok = unsafe {
            CFGetTypeID(value) == CFStringGetTypeID()
                && CFStringGetCString(value, buffer.as_mut_ptr(), 256, UTF8) != 0
        };
        unsafe { CFRelease(value) };
        if ok {
            return unsafe { CStr::from_ptr(buffer.as_ptr()) }
                .to_string_lossy()
                .into_owned();
        }
    }
    String::new()
}

fn number_property(entry: IoObject, key: &str) -> Option<u16> {
    let value = property(entry, key)?;
    let mut number = 0_i32;
    let ok = unsafe {
        CFGetTypeID(value) == CFNumberGetTypeID()
            && CFNumberGetValue(value, NUMBER_SINT32, (&mut number as *mut i32).cast()) != 0
    };
    unsafe { CFRelease(value) };
    ok.then_some(number as u16)
}

fn services(class: &str) -> Vec<IoObject> {
    let class = CString::new(class).unwrap();
    let mut iterator = 0;
    let mut found = Vec::new();
    unsafe {
        let matching = IOServiceMatching(class.as_ptr());
        if matching.is_null()
            || IOServiceGetMatchingServices(0, matching, &mut iterator) != RETURN_SUCCESS
        {
            return found;
        }
        loop {
            let service = IOIteratorNext(iterator);
            if service == 0 {
                break;
            }
            found.push(service);
        }
        IOObjectRelease(iterator);
    }
    found
}

pub fn enumerate() -> Result<Vec<DeviceInfo>> {
    let mut list = services("IOUSBHostDevice");
    if list.is_empty() {
        list = services("IOUSBDevice");
    }
    let mut found = Vec::new();
    for service in list {
        let ids = (
            number_property(service, "idVendor"),
            number_property(service, "idProduct"),
        );
        let mut id = 0;
        unsafe { IORegistryEntryGetRegistryEntryID(service, &mut id) };
        if let (Some(vendor_id), Some(product_id)) = ids {
            if super::is_known(vendor_id, product_id) {
                found.push(DeviceInfo {
                    index: 0,
                    vendor_id,
                    product_id,
                    manufacturer: string_property(
                        service,
                        &["USB Vendor Name", "kUSBVendorString"],
                    ),
                    product: string_property(service, &["USB Product Name", "kUSBProductString"]),
                    serial: string_property(
                        service,
                        &["USB Serial Number", "kUSBSerialNumberString"],
                    ),
                    path: format!("IOService:{id:016x}").into(),
                });
            }
        }
        unsafe { IOObjectRelease(service) };
    }
    Ok(found)
}

unsafe fn plugin_interface(
    service: IoObject,
    client: [u8; 16],
    interface: [u8; 16],
) -> Result<*mut c_void> {
    let mut plugin: *mut *mut PlugIn = std::ptr::null_mut();
    let mut score = 0;
    let code = unsafe {
        IOCreatePlugInInterfaceForService(
            service,
            uuid(client),
            uuid(CF_PLUGIN),
            &mut plugin,
            &mut score,
        )
    };
    kern(code, "IOCreatePlugInInterfaceForService")?;
    anyhow::ensure!(!plugin.is_null(), "IOKit returned no plug-in");
    let mut out: *mut c_void = std::ptr::null_mut();
    let result =
        unsafe { ((**plugin).query_interface)(plugin.cast(), UuidBytes(interface), &mut out) };
    unsafe { ((**plugin).release)(plugin.cast()) };
    anyhow::ensure!(
        result == 0 && !out.is_null(),
        "IOKit USB interface query failed (0x{:08x})",
        result as u32
    );
    Ok(out)
}

struct Inner {
    device: *mut *mut DeviceInterface,
    interface: *mut *mut InterfaceInterface,
    pipe: u8,
}
unsafe impl Send for Inner {}
unsafe impl Sync for Inner {}

impl Drop for Inner {
    fn drop(&mut self) {
        unsafe {
            ((**self.interface).close)(self.interface.cast());
            ((**self.interface).release)(self.interface.cast());
            ((**self.device).close)(self.device.cast());
            ((**self.device).release)(self.device.cast());
        }
    }
}

pub struct Usb {
    inner: Arc<Inner>,
}

impl Usb {
    pub fn open(info: &DeviceInfo, _detach: bool) -> Result<Self> {
        let text = info.path.to_string_lossy();
        let id = text
            .strip_prefix("IOService:")
            .and_then(|h| u64::from_str_radix(h, 16).ok())
            .context("invalid IOKit device path")?;
        let service = unsafe { IOServiceGetMatchingService(0, IORegistryEntryIDMatching(id)) };
        anyhow::ensure!(
            service != 0,
            "receiver disappeared; run `rtl-sdr list` again"
        );
        let device = unsafe { plugin_interface(service, DEVICE_USER_CLIENT, DEVICE_INTERFACE_182) };
        unsafe { IOObjectRelease(service) };
        let device = device? as *mut *mut DeviceInterface;
        let code = unsafe { ((**device).open)(device.cast()) };
        if code != RETURN_SUCCESS {
            unsafe { ((**device).release)(device.cast()) };
            if code == RETURN_EXCLUSIVE_ACCESS {
                bail!("the receiver is in use by another program");
            }
            kern(code, "USBDeviceOpen")?;
        }
        match unsafe { Self::claim(device) } {
            Ok((interface, pipe)) => Ok(Self {
                inner: Arc::new(Inner {
                    device,
                    interface,
                    pipe,
                }),
            }),
            Err(error) => {
                unsafe {
                    ((**device).close)(device.cast());
                    ((**device).release)(device.cast());
                }
                Err(error)
            }
        }
    }
    unsafe fn claim(
        device: *mut *mut DeviceInterface,
    ) -> Result<(*mut *mut InterfaceInterface, u8)> {
        let mut configuration = 0;
        unsafe { ((**device).get_configuration)(device.cast(), &mut configuration) };
        if configuration == 0 {
            let mut count = 0;
            unsafe { ((**device).get_configuration_count)(device.cast(), &mut count) };
            anyhow::ensure!(count > 0, "receiver has no USB configuration");
            let mut descriptor: *const u8 = std::ptr::null();
            kern(
                unsafe {
                    ((**device).get_configuration_descriptor)(device.cast(), 0, &mut descriptor)
                },
                "GetConfigurationDescriptorPtr",
            )?;
            let value = unsafe { *descriptor.add(5) };
            kern(
                unsafe { ((**device).set_configuration)(device.cast(), value) },
                "SetConfiguration",
            )?;
        }
        let mut request = FindInterface {
            class: 0xffff,
            subclass: 0xffff,
            protocol: 0xffff,
            alternate: 0xffff,
        };
        let mut iterator = 0;
        kern(
            unsafe {
                ((**device).create_interface_iterator)(device.cast(), &mut request, &mut iterator)
            },
            "CreateInterfaceIterator",
        )?;
        let service = unsafe { IOIteratorNext(iterator) };
        unsafe { IOObjectRelease(iterator) };
        anyhow::ensure!(service != 0, "receiver has no USB interface");
        let interface =
            unsafe { plugin_interface(service, INTERFACE_USER_CLIENT, INTERFACE_INTERFACE_182) };
        unsafe { IOObjectRelease(service) };
        let interface = interface? as *mut *mut InterfaceInterface;
        let code = unsafe { ((**interface).open)(interface.cast()) };
        if code != RETURN_SUCCESS {
            unsafe { ((**interface).release)(interface.cast()) };
            if code == RETURN_EXCLUSIVE_ACCESS {
                bail!("the receiver interface is in use by another program");
            }
            kern(code, "USBInterfaceOpen")?;
        }
        let mut endpoints = 0;
        unsafe { ((**interface).get_endpoint_count)(interface.cast(), &mut endpoints) };
        for pipe in 1..=endpoints {
            let (mut direction, mut number, mut kind, mut size, mut interval) = (0, 0, 0, 0, 0);
            let code = unsafe {
                ((**interface).get_pipe_properties)(
                    interface.cast(),
                    pipe,
                    &mut direction,
                    &mut number,
                    &mut kind,
                    &mut size,
                    &mut interval,
                )
            };
            if code == RETURN_SUCCESS && direction == 1 && number == 1 {
                return Ok((interface, pipe));
            }
        }
        unsafe {
            ((**interface).close)(interface.cast());
            ((**interface).release)(interface.cast());
        }
        bail!("receiver has no bulk IN endpoint 0x81")
    }
}

impl Transport for Usb {
    fn control(&mut self, input: bool, value: u16, index: u16, data: &mut [u8]) -> Result<usize> {
        let length = u16::try_from(data.len()).context("USB control payload too large")?;
        let device = self.inner.device;
        let mut request = DeviceRequest {
            request_type: if input { 0xc0 } else { 0x40 },
            request: 0,
            value,
            index,
            length,
            data: data.as_mut_ptr().cast(),
            done: 0,
            no_data_timeout: 300,
            completion_timeout: 300,
        };
        kern(
            unsafe { ((**device).request_timeout)(device.cast(), &mut request) },
            "USB control transfer",
        )?;
        Ok(request.done as usize)
    }
    fn bulk(&mut self, data: &mut [u8]) -> Result<usize> {
        if data.is_empty() || !data.len().is_multiple_of(512) {
            bail!("USB buffer must be a nonzero multiple of 512 bytes");
        }
        let interface = self.inner.interface;
        let mut size = u32::try_from(data.len()).context("USB buffer too large")?;
        let code = unsafe {
            ((**interface).read_pipe_timeout)(
                interface.cast(),
                self.inner.pipe,
                data.as_mut_ptr().cast(),
                &mut size,
                5000,
                5000,
            )
        };
        if code != RETURN_SUCCESS && code != RETURN_UNDERRUN {
            unsafe { ((**interface).clear_pipe_stall)(interface.cast(), self.inner.pipe) };
            kern(code, "USB IQ transfer")?;
        }
        Ok(size as usize)
    }
    fn stream(&self, buffers: usize, length: usize) -> Result<Option<Box<dyn BulkStream>>> {
        anyhow::ensure!(
            buffers > 0
                && length > 0
                && length.is_multiple_of(512)
                && u32::try_from(length).is_ok(),
            "USB stream needs at least one buffer of a nonzero multiple of 512 bytes"
        );
        Ok(Some(Box::new(MacStream {
            inner: self.inner.clone(),
            buffers: (0..buffers).map(|_| vec![0; length]).collect(),
        })))
    }
}

struct Completions {
    done: RefCell<VecDeque<(usize, IoReturn, usize)>>,
}

struct Refcon {
    shared: *const Completions,
    index: usize,
}

extern "C" fn completed(refcon: *mut c_void, result: IoReturn, arg: *mut c_void) {
    let context = unsafe { &*(refcon as *const Refcon) };
    let shared = unsafe { &*context.shared };
    shared
        .done
        .borrow_mut()
        .push_back((context.index, result, arg as usize));
}

struct MacStream {
    inner: Arc<Inner>,
    buffers: Vec<Vec<u8>>,
}
unsafe impl Send for MacStream {}

impl BulkStream for MacStream {
    fn run(&mut self, cancel: &AtomicBool, sink: &mut dyn FnMut(&mut [u8]) -> bool) -> Result<()> {
        let interface = self.inner.interface;
        let pipe = self.inner.pipe;
        let mut source = unsafe { ((**interface).get_async_event_source)(interface.cast()) };
        if source.is_null() {
            kern(
                unsafe { ((**interface).create_async_event_source)(interface.cast(), &mut source) },
                "CreateInterfaceAsyncEventSource",
            )?;
        }
        let run_loop = unsafe { CFRunLoopGetCurrent() };
        let mode = unsafe { kCFRunLoopDefaultMode };
        unsafe { CFRunLoopAddSource(run_loop, source, mode) };
        let shared = Completions {
            done: RefCell::new(VecDeque::new()),
        };
        let contexts: Vec<Refcon> = (0..self.buffers.len())
            .map(|index| Refcon {
                shared: &shared,
                index,
            })
            .collect();
        let mut pending = vec![false; self.buffers.len()];
        let submit = |buffers: &mut Vec<Vec<u8>>, pending: &mut Vec<bool>, i: usize| -> IoReturn {
            let buffer = &mut buffers[i];
            let code = unsafe {
                ((**interface).read_pipe_async)(
                    interface.cast(),
                    pipe,
                    buffer.as_mut_ptr().cast(),
                    buffer.len() as u32,
                    completed,
                    (&contexts[i] as *const Refcon).cast_mut().cast(),
                )
            };
            pending[i] = code == RETURN_SUCCESS;
            code
        };
        let mut result = Ok(());
        for i in 0..self.buffers.len() {
            let code = submit(&mut self.buffers, &mut pending, i);
            if code != RETURN_SUCCESS {
                result = kern(code, "submit USB transfer");
                break;
            }
        }
        let mut stopping = result.is_err();
        let mut stopped_at = None;
        let mut last_data = Instant::now();
        if stopping {
            unsafe { ((**interface).abort_pipe)(interface.cast(), pipe) };
        }
        while pending.iter().any(|&p| p) {
            if !stopping && cancel.load(Ordering::Acquire) {
                stopping = true;
                unsafe { ((**interface).abort_pipe)(interface.cast(), pipe) };
            }
            if stopping {
                let since = *stopped_at.get_or_insert_with(Instant::now);
                if since.elapsed() > Duration::from_secs(3) {
                    std::mem::forget(std::mem::take(&mut self.buffers));
                    std::mem::forget(contexts);
                    std::mem::forget(shared);
                    unsafe { CFRunLoopRemoveSource(run_loop, source, mode) };
                    return result.and(Err(anyhow::anyhow!(
                        "USB transfers did not cancel; buffers leaked to stay memory-safe"
                    )));
                }
            }
            unsafe { CFRunLoopRunInMode(mode, 0.1, 0) };
            loop {
                let next = shared.done.borrow_mut().pop_front();
                let Some((i, code, length)) = next else {
                    break;
                };
                pending[i] = false;
                if stopping {
                    continue;
                }
                match code {
                    RETURN_SUCCESS | RETURN_UNDERRUN => {
                        last_data = Instant::now();
                        let length = length.min(self.buffers[i].len());
                        if !sink(&mut self.buffers[i][..length]) {
                            stopping = true;
                            unsafe { ((**interface).abort_pipe)(interface.cast(), pipe) };
                            continue;
                        }
                    }
                    RETURN_ABORTED => continue,
                    code => {
                        result = if code == RETURN_NO_DEVICE {
                            Err(anyhow::anyhow!("USB device lost"))
                        } else {
                            kern(code, "USB transfer")
                        };
                        stopping = true;
                        unsafe { ((**interface).abort_pipe)(interface.cast(), pipe) };
                        continue;
                    }
                }
                let code = submit(&mut self.buffers, &mut pending, i);
                if code != RETURN_SUCCESS {
                    result = kern(code, "resubmit USB transfer");
                    stopping = true;
                    unsafe { ((**interface).abort_pipe)(interface.cast(), pipe) };
                }
            }
            if !stopping && last_data.elapsed() > Duration::from_secs(5) {
                result = Err(anyhow::anyhow!("USB transfers stalled for 5 seconds"));
                stopping = true;
                unsafe { ((**interface).abort_pipe)(interface.cast(), pipe) };
            }
        }
        unsafe {
            ((**interface).clear_pipe_stall)(interface.cast(), pipe);
            CFRunLoopRemoveSource(run_loop, source, mode);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn iokit_layouts() {
        if size_of::<usize>() == 8 {
            assert_eq!(size_of::<DeviceRequest>(), 32);
            assert_eq!(std::mem::offset_of!(DeviceInterface, open), 8 * 8);
            assert_eq!(
                std::mem::offset_of!(DeviceInterface, request_timeout),
                30 * 8
            );
            assert_eq!(
                std::mem::offset_of!(InterfaceInterface, get_pipe_properties),
                26 * 8
            );
            assert_eq!(
                std::mem::offset_of!(InterfaceInterface, read_pipe_async),
                33 * 8
            );
            assert_eq!(
                std::mem::offset_of!(InterfaceInterface, read_pipe_timeout),
                39 * 8
            );
        }
    }
}
