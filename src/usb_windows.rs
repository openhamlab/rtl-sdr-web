// SPDX-License-Identifier: GPL-2.0-or-later
use super::{BulkStream, DeviceInfo, Transport};
use anyhow::{bail, Context, Result};
use std::{
    ffi::c_void,
    io,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

type Handle = *mut c_void;
type Bool = i32;

#[repr(C)]
#[derive(Clone, Copy)]
struct Guid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

const USB_DEVICE_INTERFACE: Guid = Guid {
    data1: 0xa5dc_bf10,
    data2: 0x6530,
    data3: 0x11d2,
    data4: [0x90, 0x1f, 0x00, 0xc0, 0x4f, 0xb9, 0x51, 0xed],
};

#[repr(C)]
struct InterfaceData {
    size: u32,
    class: Guid,
    flags: u32,
    reserved: usize,
}

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct SetupPacket {
    request_type: u8,
    request: u8,
    value: u16,
    index: u16,
    length: u16,
}

#[repr(C)]
struct Overlapped {
    internal: usize,
    internal_high: usize,
    offset: u32,
    offset_high: u32,
    event: Handle,
}

const INVALID_HANDLE: Handle = -1_isize as Handle;
const DIGCF_PRESENT: u32 = 2;
const DIGCF_DEVICEINTERFACE: u32 = 0x10;
const GENERIC_READ_WRITE: u32 = 0xc000_0000;
const FILE_SHARE_READ_WRITE: u32 = 3;
const OPEN_EXISTING: u32 = 3;
const FILE_FLAG_OVERLAPPED_NORMAL: u32 = 0x4000_0080;
const PIPE_TRANSFER_TIMEOUT: u32 = 3;
const ERROR_IO_PENDING: u32 = 997;
const ERROR_OPERATION_ABORTED: u32 = 995;
const ERROR_ACCESS_DENIED: u32 = 5;
const WAIT_OBJECT_0: u32 = 0;
const IN_ENDPOINT: u8 = 0x81;

#[link(name = "setupapi", kind = "raw-dylib")]
unsafe extern "system" {
    fn SetupDiGetClassDevsW(
        class: *const Guid,
        enumerator: *const u16,
        parent: Handle,
        flags: u32,
    ) -> Handle;
    fn SetupDiEnumDeviceInterfaces(
        set: Handle,
        info: *mut c_void,
        class: *const Guid,
        index: u32,
        data: *mut InterfaceData,
    ) -> Bool;
    fn SetupDiGetDeviceInterfaceDetailW(
        set: Handle,
        data: *mut InterfaceData,
        detail: *mut c_void,
        size: u32,
        required: *mut u32,
        info: *mut c_void,
    ) -> Bool;
    fn SetupDiDestroyDeviceInfoList(set: Handle) -> Bool;
}

#[link(name = "winusb", kind = "raw-dylib")]
unsafe extern "system" {
    fn WinUsb_Initialize(device: Handle, out: *mut Handle) -> Bool;
    fn WinUsb_Free(handle: Handle) -> Bool;
    fn WinUsb_GetDescriptor(
        handle: Handle,
        kind: u8,
        index: u8,
        language: u16,
        buffer: *mut u8,
        length: u32,
        transferred: *mut u32,
    ) -> Bool;
    fn WinUsb_ControlTransfer(
        handle: Handle,
        setup: SetupPacket,
        buffer: *mut u8,
        length: u32,
        transferred: *mut u32,
        overlapped: *mut Overlapped,
    ) -> Bool;
    fn WinUsb_ReadPipe(
        handle: Handle,
        pipe: u8,
        buffer: *mut u8,
        length: u32,
        transferred: *mut u32,
        overlapped: *mut Overlapped,
    ) -> Bool;
    fn WinUsb_SetPipePolicy(
        handle: Handle,
        pipe: u8,
        policy: u32,
        length: u32,
        value: *const c_void,
    ) -> Bool;
    fn WinUsb_AbortPipe(handle: Handle, pipe: u8) -> Bool;
    fn WinUsb_GetOverlappedResult(
        handle: Handle,
        overlapped: *mut Overlapped,
        transferred: *mut u32,
        wait: Bool,
    ) -> Bool;
}

#[link(name = "kernel32", kind = "raw-dylib")]
unsafe extern "system" {
    fn CreateFileW(
        name: *const u16,
        access: u32,
        share: u32,
        security: *mut c_void,
        disposition: u32,
        flags: u32,
        template: Handle,
    ) -> Handle;
    fn CloseHandle(handle: Handle) -> Bool;
    fn CreateEventW(security: *mut c_void, manual: Bool, initial: Bool, name: *const u16)
        -> Handle;
    fn ResetEvent(event: Handle) -> Bool;
    fn WaitForSingleObject(handle: Handle, milliseconds: u32) -> u32;
    fn GetLastError() -> u32;
}

fn last_error() -> io::Error {
    io::Error::from_raw_os_error(unsafe { GetLastError() } as i32)
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

fn hex_after(path: &str, key: &str) -> Option<u16> {
    let lower = path.to_ascii_lowercase();
    let start = lower.find(key)? + key.len();
    u16::from_str_radix(lower.get(start..start + 4)?, 16).ok()
}

fn interface_paths() -> Vec<String> {
    let mut paths = Vec::new();
    let set = unsafe {
        SetupDiGetClassDevsW(
            &USB_DEVICE_INTERFACE,
            std::ptr::null(),
            std::ptr::null_mut(),
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        )
    };
    if set == INVALID_HANDLE {
        return paths;
    }
    for index in 0.. {
        let mut data = InterfaceData {
            size: size_of::<InterfaceData>() as u32,
            class: USB_DEVICE_INTERFACE,
            flags: 0,
            reserved: 0,
        };
        if unsafe {
            SetupDiEnumDeviceInterfaces(
                set,
                std::ptr::null_mut(),
                &USB_DEVICE_INTERFACE,
                index,
                &mut data,
            )
        } == 0
        {
            break;
        }
        let mut required = 0;
        unsafe {
            SetupDiGetDeviceInterfaceDetailW(
                set,
                &mut data,
                std::ptr::null_mut(),
                0,
                &mut required,
                std::ptr::null_mut(),
            )
        };
        if required < 8 {
            continue;
        }
        let mut detail = vec![0_u32; (required as usize).div_ceil(4)];
        detail[0] = if size_of::<usize>() == 8 { 8 } else { 6 };
        if unsafe {
            SetupDiGetDeviceInterfaceDetailW(
                set,
                &mut data,
                detail.as_mut_ptr().cast(),
                required,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        } == 0
        {
            continue;
        }
        let units = unsafe {
            std::slice::from_raw_parts(
                detail.as_ptr().cast::<u8>().add(4).cast::<u16>(),
                (required as usize - 4) / 2,
            )
        };
        let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
        paths.push(String::from_utf16_lossy(&units[..end]));
    }
    unsafe { SetupDiDestroyDeviceInfoList(set) };
    paths
}

pub fn enumerate() -> Result<Vec<DeviceInfo>> {
    let mut found = Vec::new();
    for path in interface_paths() {
        let (Some(vendor_id), Some(product_id)) =
            (hex_after(&path, "vid_"), hex_after(&path, "pid_"))
        else {
            continue;
        };
        if !super::is_known(vendor_id, product_id) {
            continue;
        }
        let instance = path.split('#').nth(2).unwrap_or_default().to_string();
        let (manufacturer, product, serial) = Inner::open(&path)
            .map(|inner| (inner.string(14), inner.string(15), inner.string(16)))
            .unwrap_or_else(|_| (String::new(), String::new(), instance));
        found.push(DeviceInfo {
            index: 0,
            vendor_id,
            product_id,
            manufacturer,
            product,
            serial,
            path: path.into(),
        });
    }
    Ok(found)
}

struct Inner {
    file: Handle,
    usb: Handle,
}
unsafe impl Send for Inner {}
unsafe impl Sync for Inner {}

impl Inner {
    fn open(path: &str) -> io::Result<Self> {
        let name = wide(path);
        let file = unsafe {
            CreateFileW(
                name.as_ptr(),
                GENERIC_READ_WRITE,
                FILE_SHARE_READ_WRITE,
                std::ptr::null_mut(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED_NORMAL,
                std::ptr::null_mut(),
            )
        };
        if file == INVALID_HANDLE {
            return Err(last_error());
        }
        let mut usb = std::ptr::null_mut();
        if unsafe { WinUsb_Initialize(file, &mut usb) } == 0 {
            let error = last_error();
            unsafe { CloseHandle(file) };
            return Err(error);
        }
        Ok(Self { file, usb })
    }
    fn descriptor(&self, kind: u8, index: u8, language: u16) -> Option<Vec<u8>> {
        let mut buffer = vec![0_u8; 255];
        let mut length = 0;
        let ok = unsafe {
            WinUsb_GetDescriptor(
                self.usb,
                kind,
                index,
                language,
                buffer.as_mut_ptr(),
                255,
                &mut length,
            )
        };
        (ok != 0).then(|| {
            buffer.truncate(length as usize);
            buffer
        })
    }
    fn string(&self, offset: usize) -> String {
        let Some(device) = self.descriptor(1, 0, 0) else {
            return String::new();
        };
        let Some(&index) = device.get(offset).filter(|&&i| i != 0) else {
            return String::new();
        };
        let Some(text) = self.descriptor(3, index, 0x0409) else {
            return String::new();
        };
        let units: Vec<u16> = text
            .get(2..)
            .unwrap_or_default()
            .chunks_exact(2)
            .map(|p| u16::from_le_bytes([p[0], p[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    }
    fn timeout(&self, pipe: u8, milliseconds: u32) {
        unsafe {
            WinUsb_SetPipePolicy(
                self.usb,
                pipe,
                PIPE_TRANSFER_TIMEOUT,
                4,
                (&milliseconds as *const u32).cast(),
            )
        };
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        unsafe {
            WinUsb_Free(self.usb);
            CloseHandle(self.file);
        }
    }
}

pub struct Usb {
    inner: Arc<Inner>,
}

impl Usb {
    pub fn open(info: &DeviceInfo, _detach: bool) -> Result<Self> {
        let path = info.path.to_string_lossy();
        let inner = Inner::open(&path).map_err(|error| {
            let hint = if error.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) {
                "the receiver is in use by another program"
            } else {
                "install the WinUSB driver for the receiver (for example with Zadig)"
            };
            anyhow::Error::new(error).context(format!("cannot open {path}; {hint}"))
        })?;
        inner.timeout(0, 300);
        inner.timeout(IN_ENDPOINT, 5000);
        Ok(Self {
            inner: Arc::new(inner),
        })
    }
}

impl Transport for Usb {
    fn control(&mut self, input: bool, value: u16, index: u16, data: &mut [u8]) -> Result<usize> {
        let length = u16::try_from(data.len()).context("USB control payload too large")?;
        let setup = SetupPacket {
            request_type: if input { 0xc0 } else { 0x40 },
            request: 0,
            value,
            index,
            length,
        };
        let mut transferred = 0;
        let ok = unsafe {
            WinUsb_ControlTransfer(
                self.inner.usb,
                setup,
                data.as_mut_ptr(),
                u32::from(length),
                &mut transferred,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(last_error().into());
        }
        Ok(transferred as usize)
    }
    fn bulk(&mut self, data: &mut [u8]) -> Result<usize> {
        if data.is_empty() || !data.len().is_multiple_of(512) {
            bail!("USB buffer must be a nonzero multiple of 512 bytes");
        }
        let length = u32::try_from(data.len()).context("USB buffer too large")?;
        let mut transferred = 0;
        let ok = unsafe {
            WinUsb_ReadPipe(
                self.inner.usb,
                IN_ENDPOINT,
                data.as_mut_ptr(),
                length,
                &mut transferred,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(anyhow::Error::new(last_error()).context("USB IQ transfer"));
        }
        Ok(transferred as usize)
    }
    fn stream(&self, buffers: usize, length: usize) -> Result<Option<Box<dyn BulkStream>>> {
        anyhow::ensure!(
            buffers > 0
                && length > 0
                && length.is_multiple_of(512)
                && u32::try_from(length).is_ok(),
            "USB stream needs at least one buffer of a nonzero multiple of 512 bytes"
        );
        let mut transfers = Vec::with_capacity(buffers);
        for _ in 0..buffers {
            let event = unsafe { CreateEventW(std::ptr::null_mut(), 1, 0, std::ptr::null()) };
            if event.is_null() {
                return Err(last_error().into());
            }
            transfers.push(Transfer {
                buffer: vec![0; length],
                overlapped: Box::new(Overlapped {
                    internal: 0,
                    internal_high: 0,
                    offset: 0,
                    offset_high: 0,
                    event,
                }),
                pending: false,
            });
        }
        Ok(Some(Box::new(WindowsStream {
            inner: self.inner.clone(),
            transfers,
        })))
    }
}

struct Transfer {
    buffer: Vec<u8>,
    overlapped: Box<Overlapped>,
    pending: bool,
}

struct WindowsStream {
    inner: Arc<Inner>,
    transfers: Vec<Transfer>,
}
unsafe impl Send for WindowsStream {}

impl WindowsStream {
    fn submit(&mut self, i: usize) -> io::Result<()> {
        let usb = self.inner.usb;
        let t = &mut self.transfers[i];
        let event = t.overlapped.event;
        *t.overlapped = Overlapped {
            internal: 0,
            internal_high: 0,
            offset: 0,
            offset_high: 0,
            event,
        };
        unsafe { ResetEvent(event) };
        let ok = unsafe {
            WinUsb_ReadPipe(
                usb,
                IN_ENDPOINT,
                t.buffer.as_mut_ptr(),
                t.buffer.len() as u32,
                std::ptr::null_mut(),
                &mut *t.overlapped,
            )
        };
        if ok == 0 && unsafe { GetLastError() } != ERROR_IO_PENDING {
            return Err(last_error());
        }
        t.pending = true;
        Ok(())
    }
    fn finish(&mut self, i: usize, wait: bool) -> io::Result<usize> {
        let usb = self.inner.usb;
        let t = &mut self.transfers[i];
        let mut transferred = 0;
        let ok = unsafe {
            WinUsb_GetOverlappedResult(usb, &mut *t.overlapped, &mut transferred, i32::from(wait))
        };
        t.pending = false;
        if ok == 0 {
            return Err(last_error());
        }
        Ok(transferred as usize)
    }
    fn cancel_all(&mut self) {
        unsafe { WinUsb_AbortPipe(self.inner.usb, IN_ENDPOINT) };
        for i in 0..self.transfers.len() {
            if self.transfers[i].pending {
                let _ = self.finish(i, true);
            }
        }
    }
}

impl BulkStream for WindowsStream {
    fn run(&mut self, cancel: &AtomicBool, sink: &mut dyn FnMut(&mut [u8]) -> bool) -> Result<()> {
        for i in 0..self.transfers.len() {
            if let Err(error) = self.submit(i) {
                self.cancel_all();
                return Err(anyhow::Error::new(error).context("submit USB transfer"));
            }
        }
        let mut next = 0;
        let mut last_data = Instant::now();
        let result = loop {
            if cancel.load(Ordering::Acquire) {
                break Ok(());
            }
            let event = self.transfers[next].overlapped.event;
            if unsafe { WaitForSingleObject(event, 100) } != WAIT_OBJECT_0 {
                if last_data.elapsed() > Duration::from_secs(5) {
                    break Err(anyhow::anyhow!("USB transfers stalled for 5 seconds"));
                }
                continue;
            }
            match self.finish(next, false) {
                Ok(n) => {
                    last_data = Instant::now();
                    if !sink(&mut self.transfers[next].buffer[..n]) {
                        break Ok(());
                    }
                }
                Err(error) if error.raw_os_error() == Some(ERROR_OPERATION_ABORTED as i32) => {
                    break Ok(())
                }
                Err(error) => break Err(anyhow::Error::new(error).context("USB device lost")),
            }
            if let Err(error) = self.submit(next) {
                break Err(anyhow::Error::new(error).context("resubmit USB transfer"));
            }
            next = (next + 1) % self.transfers.len();
        };
        self.cancel_all();
        result
    }
}

impl Drop for WindowsStream {
    fn drop(&mut self) {
        if self.transfers.iter().any(|t| t.pending) {
            self.cancel_all();
        }
        for t in &self.transfers {
            unsafe { CloseHandle(t.overlapped.event) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_ids_and_matches_winapi_layouts() {
        let path = r"\\?\usb#vid_0bda&pid_2838#00000001#{a5dcbf10-6530-11d2-901f-00c04fb951ed}";
        assert_eq!(hex_after(path, "vid_"), Some(0x0bda));
        assert_eq!(hex_after(path, "pid_"), Some(0x2838));
        assert_eq!(size_of::<SetupPacket>(), 8);
        if size_of::<usize>() == 8 {
            assert_eq!(size_of::<InterfaceData>(), 32);
            assert_eq!(size_of::<Overlapped>(), 32);
        }
    }
}
