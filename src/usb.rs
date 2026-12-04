//! Linux usbfs transport. No librtlsdr, libusb, or compiled C sources.
// SPDX-License-Identifier: GPL-2.0-or-later
use anyhow::{bail, Result};
use serde::Serialize;
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc, Arc,
    },
    thread::JoinHandle,
    time::Duration,
};

pub const DEFAULT_BUFFERS: usize = 15;
pub const DEFAULT_BUFFER_LENGTH: usize = 16 * 32 * 512;

pub trait Transport: Send {
    fn control(&mut self, input: bool, value: u16, index: u16, data: &mut [u8]) -> Result<usize>;
    fn bulk(&mut self, data: &mut [u8]) -> Result<usize>;
    fn stream(&self, _buffers: usize, _length: usize) -> Result<Option<Box<dyn BulkStream>>> {
        Ok(None)
    }
}
impl<T: Transport + ?Sized> Transport for Box<T> {
    fn control(&mut self, input: bool, value: u16, index: u16, data: &mut [u8]) -> Result<usize> {
        (**self).control(input, value, index, data)
    }
    fn bulk(&mut self, data: &mut [u8]) -> Result<usize> {
        (**self).bulk(data)
    }
    fn stream(&self, buffers: usize, length: usize) -> Result<Option<Box<dyn BulkStream>>> {
        (**self).stream(buffers, length)
    }
}

pub trait BulkStream: Send {
    fn run(&mut self, cancel: &AtomicBool, sink: &mut dyn FnMut(&mut [u8]) -> bool) -> Result<()>;
}

pub struct Stream {
    blocks: mpsc::Receiver<Vec<u8>>,
    cancel: Arc<AtomicBool>,
    dropped: Arc<AtomicU64>,
    worker: Option<JoinHandle<Result<()>>>,
}
impl Stream {
    pub fn start(mut stream: Box<dyn BulkStream>, queue: usize) -> Result<Self> {
        let (tx, blocks) = mpsc::sync_channel(queue.max(1));
        let cancel = Arc::new(AtomicBool::new(false));
        let dropped = Arc::new(AtomicU64::new(0));
        let (stop, lost) = (cancel.clone(), dropped.clone());
        let worker = std::thread::Builder::new()
            .name("usb-stream".into())
            .spawn(move || {
                stream.run(&stop, &mut |data| match tx.try_send(data.to_vec()) {
                    Ok(()) => true,
                    Err(mpsc::TrySendError::Full(_)) => {
                        lost.fetch_add(data.len() as u64, Ordering::Relaxed);
                        true
                    }
                    Err(mpsc::TrySendError::Disconnected(_)) => false,
                })
            })?;
        Ok(Self {
            blocks,
            cancel,
            dropped,
            worker: Some(worker),
        })
    }
    pub fn recv(&mut self, timeout: Duration) -> Result<Vec<u8>> {
        match self.blocks.recv_timeout(timeout) {
            Ok(block) => Ok(block),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                bail!("no IQ data from the receiver for {timeout:?}")
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                match self.worker.take().map(JoinHandle::join) {
                    Some(Ok(Err(error))) => Err(error.context("USB streaming stopped")),
                    Some(Err(_)) => bail!("USB streaming thread panicked"),
                    _ => bail!("USB streaming stopped"),
                }
            }
        }
    }
    pub fn flush(&self) {
        while self.blocks.try_recv().is_ok() {}
    }
    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
}
impl Drop for Stream {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct DeviceInfo {
    pub index: usize,
    pub vendor_id: u16,
    pub product_id: u16,
    pub manufacturer: String,
    pub product: String,
    pub serial: String,
    pub path: PathBuf,
}

pub fn devices() -> Result<Vec<DeviceInfo>> {
    let mut found: Vec<DeviceInfo> = enumerate()?
        .into_iter()
        .filter(|d| is_known(d.vendor_id, d.product_id))
        .collect();
    found.sort_by(|a, b| a.path.cmp(&b.path));
    for (i, d) in found.iter_mut().enumerate() {
        d.index = i;
    }
    Ok(found)
}

pub fn is_known(vendor: u16, product: u16) -> bool {
    KNOWN_DEVICES
        .iter()
        .any(|d| d.0 == vendor && d.1 == product)
}

#[cfg(target_os = "linux")]
fn enumerate() -> Result<Vec<DeviceInfo>> {
    use anyhow::Context;
    use std::fs;
    let mut found = Vec::new();
    for entry in
        fs::read_dir("/sys/bus/usb/devices").context("USB enumeration requires Linux sysfs")?
    {
        let path = entry?.path();
        let read = |key: &str| {
            fs::read_to_string(path.join(key))
                .unwrap_or_default()
                .trim()
                .to_owned()
        };
        let (Ok(vid), Ok(pid)) = (
            u16::from_str_radix(&read("idVendor"), 16),
            u16::from_str_radix(&read("idProduct"), 16),
        ) else {
            continue;
        };
        if !is_known(vid, pid) {
            continue;
        }
        let (Ok(bus), Ok(address)) = (read("busnum").parse::<u16>(), read("devnum").parse::<u16>())
        else {
            continue;
        };
        found.push(DeviceInfo {
            index: 0,
            vendor_id: vid,
            product_id: pid,
            manufacturer: read("manufacturer"),
            product: read("product"),
            serial: read("serial"),
            path: format!("/dev/bus/usb/{bus:03}/{address:03}").into(),
        });
    }
    Ok(found)
}

#[cfg(target_os = "windows")]
#[path = "usb_windows.rs"]
mod windows;
#[cfg(target_os = "windows")]
use windows::enumerate;
#[cfg(target_os = "windows")]
pub use windows::Usb;

#[cfg(target_os = "macos")]
#[path = "usb_macos.rs"]
mod macos;
#[cfg(target_os = "macos")]
use macos::enumerate;
#[cfg(target_os = "macos")]
pub use macos::Usb;

#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
mod unsupported {
    use super::*;
    pub struct Usb;
    impl Usb {
        pub fn open(_: &DeviceInfo, _: bool) -> Result<Self> {
            bail!("no USB backend for this operating system")
        }
    }
    impl Transport for Usb {
        fn control(&mut self, _: bool, _: u16, _: u16, _: &mut [u8]) -> Result<usize> {
            bail!("no USB backend for this operating system")
        }
        fn bulk(&mut self, _: &mut [u8]) -> Result<usize> {
            bail!("no USB backend for this operating system")
        }
    }
    pub fn enumerate() -> Result<Vec<DeviceInfo>> {
        Ok(Vec::new())
    }
}
#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
pub use unsupported::{enumerate, Usb};

pub fn select(selector: &str) -> Result<DeviceInfo> {
    let list = devices()?;
    if let Some(d) = list.iter().find(|d| d.serial == selector) {
        return Ok(d.clone());
    }
    if let Ok(index) = selector.parse::<usize>() {
        if let Some(d) = list.into_iter().find(|d| d.index == index) {
            return Ok(d);
        }
    }
    bail!("RTL-SDR {selector:?} not found; run `rtl-sdr list` to list connected receivers")
}

#[cfg(target_os = "linux")]
fn bulk_chunks(
    data: &mut [u8],
    mut transfer: impl FnMut(&mut [u8]) -> Result<usize>,
) -> Result<usize> {
    let mut total = 0;
    for chunk in data.chunks_mut(16384) {
        let received = transfer(chunk)?;
        anyhow::ensure!(
            received <= chunk.len(),
            "USB returned a length larger than its buffer"
        );
        total += received;
        if received < chunk.len() {
            break;
        }
    }
    Ok(total)
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use anyhow::Context;
    use std::{
        ffi::{c_int, c_long, c_ulong, c_void},
        fs::{File, OpenOptions},
        io,
        mem::size_of,
        os::fd::AsRawFd,
        time::Instant,
    };

    // Linux UAPI: include/uapi/linux/usbdevice_fs.h (Linux-syscall-note).
    #[repr(C)]
    struct Control {
        kind: u8,
        request: u8,
        value: u16,
        index: u16,
        length: u16,
        timeout: u32,
        data: *mut c_void,
    }
    #[repr(C)]
    struct Bulk {
        endpoint: u32,
        length: u32,
        timeout: u32,
        data: *mut c_void,
    }
    #[repr(C)]
    struct DisconnectClaim {
        interface: u32,
        flags: u32,
        driver: [u8; 256],
    }
    #[repr(C)]
    struct GetDriver {
        interface: u32,
        driver: [u8; 256],
    }
    #[repr(C)]
    struct Urb {
        kind: u8,
        endpoint: u8,
        status: c_int,
        flags: u32,
        buffer: *mut c_void,
        buffer_length: c_int,
        actual_length: c_int,
        start_frame: c_int,
        packets: c_int,
        error_count: c_int,
        signr: u32,
        context: *mut c_void,
    }
    #[repr(C)]
    struct PollFd {
        fd: c_int,
        events: i16,
        revents: i16,
    }
    #[repr(C)]
    struct InterfaceIoctl {
        interface: i32,
        code: i32,
        data: *mut c_void,
    }

    unsafe extern "C" {
        fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
        fn poll(fds: *mut PollFd, count: c_ulong, timeout: c_int) -> c_int;
        fn mmap(
            address: *mut c_void,
            length: usize,
            protection: c_int,
            flags: c_int,
            fd: c_int,
            offset: c_long,
        ) -> *mut c_void;
        fn munmap(address: *mut c_void, length: usize) -> c_int;
    }
    const URB_BULK: u8 = 3;
    const ENOENT: i32 = 2;
    const EAGAIN: i32 = 11;
    const ENOMEM: i32 = 12;
    const EINVAL: i32 = 22;
    const ENODEV: i32 = 19;
    const ECONNRESET: i32 = 104;
    const ESHUTDOWN: i32 = 108;
    const POLLOUT: i16 = 4;

    const fn request<T>(direction: u32, number: u32) -> c_ulong {
        ((direction << 30) | ((size_of::<T>() as u32) << 16) | (b'U' as u32) << 8 | number)
            as c_ulong
    }

    pub struct Usb {
        file: File,
        detached: bool,
    }
    impl Usb {
        pub fn open(info: &DeviceInfo, detach: bool) -> Result<Self> {
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .open(&info.path)
                .with_context(|| {
                    format!(
                        "cannot open {}; install the supplied udev rules and reconnect the dongle",
                        info.path.display()
                    )
                })?;
            let mut usb = Self {
                file,
                detached: false,
            };
            let mut interface = 0_u32;
            if detach {
                let mut driver = GetDriver {
                    interface: 0,
                    driver: [0; 256],
                };
                if usb.call(request::<GetDriver>(1, 8), &mut driver).is_ok() {
                    let name = driver.driver.split(|b| *b == 0).next().unwrap_or_default();
                    if name == b"usbfs" {
                        bail!("the receiver is already open in another program (another rtl-sdr or SDR application); close it first");
                    }
                    if name != b"dvb_usb_rtl28xxu" {
                        bail!("interface uses another driver; refusing to detach it");
                    }
                    let mut claim = DisconnectClaim {
                        interface: 0,
                        flags: 1,
                        driver: [0; 256],
                    };
                    claim.driver[..name.len()].copy_from_slice(name);
                    usb.call(request::<DisconnectClaim>(2, 27), &mut claim)
                        .context("detach DVB driver")?;
                    usb.detached = true;
                    return Ok(usb);
                }
            }
            usb.call(request::<u32>(2, 15), &mut interface)
                .context("claim USB interface (close other SDR applications, or pass --detach for the DVB driver)")?;
            Ok(usb)
        }

        fn call<T>(&self, request: c_ulong, value: &mut T) -> io::Result<usize> {
            call(&self.file, request, value)
        }
    }
    fn call<T>(file: &File, request: c_ulong, value: &mut T) -> io::Result<usize> {
        // SAFETY: each caller uses the matching repr(C) Linux UAPI struct,
        // valid writable storage, and a live fd. ioctl is synchronous.
        let result = unsafe { ioctl(file.as_raw_fd(), request, value as *mut T) };
        if result < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(result as usize)
        }
    }

    fn bulk_urb(file: &File, data: &mut [u8]) -> io::Result<usize> {
        let length =
            c_int::try_from(data.len()).map_err(|_| io::Error::from_raw_os_error(EINVAL))?;
        let mut urb = Box::new(Urb {
            kind: URB_BULK,
            endpoint: 0x81,
            status: 0,
            flags: 0,
            buffer: data.as_mut_ptr().cast(),
            buffer_length: length,
            actual_length: 0,
            start_frame: 0,
            packets: 0,
            error_count: 0,
            signr: 0,
            context: std::ptr::null_mut(),
        });
        call(file, request::<Urb>(2, 10), &mut *urb)?;
        let target: *mut Urb = &mut *urb;
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut discarded = false;
        loop {
            let mut done: *mut Urb = std::ptr::null_mut();
            match call(file, request::<*mut Urb>(1, 13), &mut done) {
                Ok(_) if done == target => break,
                Ok(_) => continue,
                Err(e) if e.raw_os_error() == Some(EAGAIN) => {}
                Err(e) => {
                    std::mem::forget(urb);
                    return Err(e);
                }
            }
            if !discarded && Instant::now() > deadline {
                let _ = call(file, request::<()>(0, 11), &mut *urb);
                discarded = true;
            }
            let mut fd = PollFd {
                fd: file.as_raw_fd(),
                events: POLLOUT,
                revents: 0,
            };
            unsafe { poll(&mut fd, 1, 100) };
        }
        match -urb.status {
            0 => Ok(urb.actual_length.max(0) as usize),
            ENOENT | ECONNRESET => Err(io::Error::from(io::ErrorKind::TimedOut)),
            status => Err(io::Error::from_raw_os_error(status)),
        }
    }

    enum Memory {
        Heap(Vec<u8>),
        Mapped(*mut u8, usize),
    }
    impl Memory {
        fn pointer(&mut self) -> *mut u8 {
            match self {
                Self::Heap(v) => v.as_mut_ptr(),
                Self::Mapped(p, _) => *p,
            }
        }
    }
    impl Drop for Memory {
        fn drop(&mut self) {
            if let Self::Mapped(pointer, length) = *self {
                unsafe { munmap(pointer.cast(), length) };
            }
        }
    }
    fn mapped(file: &File, buffers: usize, length: usize) -> Option<Vec<Memory>> {
        let mut memory = Vec::with_capacity(buffers);
        for _ in 0..buffers {
            let pointer = unsafe { mmap(std::ptr::null_mut(), length, 3, 1, file.as_raw_fd(), 0) };
            if pointer as isize == -1 || pointer.is_null() {
                return None;
            }
            let block = Memory::Mapped(pointer.cast(), length);
            if unsafe { std::slice::from_raw_parts(pointer.cast::<u8>(), length) }
                .iter()
                .any(|&b| b != 0)
            {
                eprintln!("Detected kernel usbfs mmap() bug, falling back to buffers in userspace");
                return None;
            }
            memory.push(block);
        }
        Some(memory)
    }

    pub struct LinuxStream {
        file: File,
        memory: Vec<Memory>,
        urbs: Vec<Urb>,
        queued: Vec<bool>,
    }
    unsafe impl Send for LinuxStream {}
    impl LinuxStream {
        fn new(file: File, buffers: usize, length: usize) -> Result<Self> {
            anyhow::ensure!(
                buffers > 0
                    && length > 0
                    && length.is_multiple_of(512)
                    && length <= i32::MAX as usize,
                "USB stream needs at least one buffer of a nonzero multiple of 512 bytes"
            );
            let zero_copy = std::env::var_os("RTLSDR_ZEROCOPY").is_some_and(|v| v != "0");
            let mut memory = zero_copy
                .then(|| mapped(&file, buffers, length))
                .flatten()
                .inspect(|_| eprintln!("Allocating {buffers} zero-copy buffers"))
                .unwrap_or_else(|| {
                    (0..buffers)
                        .map(|_| Memory::Heap(vec![0; length]))
                        .collect()
                });
            let urbs = memory
                .iter_mut()
                .enumerate()
                .map(|(i, m)| Urb {
                    kind: URB_BULK,
                    endpoint: 0x81,
                    status: 0,
                    flags: 0,
                    buffer: m.pointer().cast(),
                    buffer_length: length as c_int,
                    actual_length: 0,
                    start_frame: 0,
                    packets: 0,
                    error_count: 0,
                    signr: 0,
                    context: i as *mut c_void,
                })
                .collect();
            Ok(Self {
                file,
                memory,
                urbs,
                queued: vec![false; buffers],
            })
        }
        fn submit(&mut self, i: usize) -> io::Result<()> {
            let urb = &mut self.urbs[i];
            urb.status = 0;
            urb.actual_length = 0;
            call(&self.file, request::<Urb>(2, 10), urb)?;
            self.queued[i] = true;
            Ok(())
        }
        fn discard(&mut self) {
            for i in 0..self.urbs.len() {
                if self.queued[i] {
                    let _ = call(&self.file, request::<()>(0, 11), &mut self.urbs[i]);
                }
            }
        }
        fn reap(&mut self, wait: Duration) -> io::Result<Option<usize>> {
            loop {
                let mut done: *mut Urb = std::ptr::null_mut();
                match call(&self.file, request::<*mut Urb>(1, 13), &mut done) {
                    Ok(_) => {
                        let i = unsafe { (*done).context } as usize;
                        self.queued[i] = false;
                        return Ok(Some(i));
                    }
                    Err(e) if e.raw_os_error() == Some(EAGAIN) => {}
                    Err(e) => return Err(e),
                }
                let mut fd = PollFd {
                    fd: self.file.as_raw_fd(),
                    events: POLLOUT,
                    revents: 0,
                };
                let ready = unsafe { poll(&mut fd, 1, wait.as_millis() as c_int) };
                if ready == 0 {
                    return Ok(None);
                }
                if ready < 0 {
                    let e = io::Error::last_os_error();
                    if e.kind() != io::ErrorKind::Interrupted {
                        return Err(e);
                    }
                }
            }
        }
    }
    impl Drop for LinuxStream {
        fn drop(&mut self) {
            if !self.queued.iter().any(|&q| q) {
                return;
            }
            self.discard();
            let deadline = Instant::now() + Duration::from_secs(1);
            while self.queued.iter().any(|&q| q) && Instant::now() < deadline {
                if self.reap(Duration::from_millis(100)).is_err() {
                    self.queued.clear();
                    return;
                }
            }
            if self.queued.iter().any(|&q| q) {
                std::mem::forget(std::mem::take(&mut self.memory));
                std::mem::forget(std::mem::take(&mut self.urbs));
            }
        }
    }
    impl BulkStream for LinuxStream {
        fn run(
            &mut self,
            cancel: &AtomicBool,
            sink: &mut dyn FnMut(&mut [u8]) -> bool,
        ) -> Result<()> {
            let mut result = Ok(());
            for i in 0..self.urbs.len() {
                if let Err(e) = self.submit(i) {
                    result = Err(anyhow::Error::new(e).context(
                        "submit USB transfer; raise /sys/module/usbcore/parameters/usbfs_memory_mb or use fewer/smaller buffers",
                    ));
                    break;
                }
            }
            let mut stopping = result.is_err();
            if stopping {
                self.discard();
            }
            let mut errors = 0;
            let mut last_data = Instant::now();
            let mut stopped_at = stopping.then(Instant::now);
            let mut last_discard = Instant::now();
            while self.queued.iter().any(|&q| q) {
                if !stopping && cancel.load(Ordering::Acquire) {
                    stopping = true;
                    self.discard();
                }
                if stopping {
                    let since = *stopped_at.get_or_insert_with(Instant::now);
                    if since.elapsed() > Duration::from_secs(3) {
                        std::mem::forget(std::mem::take(&mut self.memory));
                        std::mem::forget(std::mem::take(&mut self.urbs));
                        self.queued.clear();
                        return result.and(Err(anyhow::anyhow!(
                            "USB transfers did not cancel; buffers leaked to stay memory-safe"
                        )));
                    }
                    if last_discard.elapsed() > Duration::from_millis(500) {
                        last_discard = Instant::now();
                        self.discard();
                    }
                }
                let i = match self.reap(Duration::from_millis(100)) {
                    Ok(Some(i)) => i,
                    Ok(None) => {
                        if !stopping && last_data.elapsed() > Duration::from_secs(5) {
                            result = Err(anyhow::anyhow!("USB transfers stalled for 5 seconds"));
                            stopping = true;
                            self.discard();
                        }
                        continue;
                    }
                    Err(e) => {
                        self.queued.fill(false);
                        return Err(anyhow::Error::new(e).context("USB device lost"));
                    }
                };
                if stopping {
                    continue;
                }
                let status = -self.urbs[i].status;
                match status {
                    0 => {
                        errors = 0;
                        last_data = Instant::now();
                        let length = self.urbs[i].actual_length.max(0) as usize;
                        let pointer = self.memory[i].pointer();
                        let data = unsafe { std::slice::from_raw_parts_mut(pointer, length) };
                        if !sink(data) {
                            stopping = true;
                            self.discard();
                            continue;
                        }
                    }
                    ENOENT | ECONNRESET => continue,
                    ENODEV | ESHUTDOWN => {
                        result = Err(anyhow::anyhow!("USB device lost (status {status})"));
                        stopping = true;
                        self.discard();
                        continue;
                    }
                    _ => {
                        errors += 1;
                        if errors >= self.urbs.len() {
                            result = Err(anyhow::anyhow!(
                                "repeated USB transfer errors (last status {status})"
                            ));
                            stopping = true;
                            self.discard();
                            continue;
                        }
                    }
                }
                if let Err(e) = self.submit(i) {
                    result = Err(anyhow::Error::new(e).context("resubmit USB transfer"));
                    stopping = true;
                    self.discard();
                }
            }
            result
        }
    }
    impl Transport for Usb {
        fn control(
            &mut self,
            input: bool,
            value: u16,
            index: u16,
            data: &mut [u8],
        ) -> Result<usize> {
            let length = data
                .len()
                .try_into()
                .context("USB control payload too large")?;
            let mut ctl = Control {
                kind: if input { 0xc0 } else { 0x40 },
                request: 0,
                value,
                index,
                length,
                timeout: 300,
                data: data.as_mut_ptr().cast(),
            };
            Ok(self.call(request::<Control>(3, 0), &mut ctl)?)
        }
        fn bulk(&mut self, data: &mut [u8]) -> Result<usize> {
            if data.is_empty() || !data.len().is_multiple_of(512) {
                bail!("USB buffer must be a nonzero multiple of 512 bytes");
            }
            match bulk_urb(&self.file, data) {
                Ok(n) => return Ok(n),
                Err(e) if !matches!(e.raw_os_error(), Some(ENOMEM | EINVAL)) => {
                    return Err(anyhow::Error::new(e).context("USB IQ transfer"));
                }
                Err(_) => {}
            }
            // Keep kernel requests bounded while honoring large C ABI buffers.
            bulk_chunks(data, |chunk| {
                let mut transfer = Bulk {
                    endpoint: 0x81,
                    length: chunk.len() as u32,
                    timeout: 1000,
                    data: chunk.as_mut_ptr().cast(),
                };
                self.call(request::<Bulk>(3, 2), &mut transfer)
                    .context("USB IQ transfer")
            })
        }
        fn stream(&self, buffers: usize, length: usize) -> Result<Option<Box<dyn BulkStream>>> {
            let file = self.file.try_clone().context("duplicate usbfs handle")?;
            Ok(Some(Box::new(LinuxStream::new(file, buffers, length)?)))
        }
    }
    impl Drop for Usb {
        fn drop(&mut self) {
            let _ = self.call(request::<u32>(2, 16), &mut 0_u32);
            if self.detached {
                let mut cmd = InterfaceIoctl {
                    interface: 0,
                    code: ((b'U' as i32) << 8) | 23,
                    data: std::ptr::null_mut(),
                };
                let _ = self.call(request::<InterfaceIoctl>(3, 18), &mut cmd);
            }
        }
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn ioctl_layouts_match_linux_uapi() {
            if size_of::<usize>() == 8 {
                assert_eq!(size_of::<Control>(), 24);
                assert_eq!(size_of::<Bulk>(), 24);
                assert_eq!(request::<Control>(3, 0), 0xc0185500);
                assert_eq!(request::<Bulk>(3, 2), 0xc0185502);
            }
            assert_eq!(request::<u32>(2, 15), 0x8004550f);
            assert_eq!(request::<()>(0, 11), 0x550b);
            if size_of::<usize>() == 8 {
                assert_eq!(size_of::<Urb>(), 56);
                assert_eq!(request::<Urb>(2, 10), 0x8038550a);
                assert_eq!(request::<*mut Urb>(1, 13), 0x4008550d);
            }
        }
        #[test]
        fn large_buffers_are_split_and_short_packets_end_the_read() {
            let mut bytes = vec![0; 262144];
            let mut sizes = Vec::new();
            assert_eq!(
                bulk_chunks(&mut bytes, |b| {
                    sizes.push(b.len());
                    b.fill(42);
                    Ok(b.len())
                })
                .unwrap(),
                262144
            );
            assert_eq!(sizes, vec![16384; 16]);
            assert!(bytes.iter().all(|&b| b == 42));
            let mut calls = 0;
            assert_eq!(
                bulk_chunks(&mut bytes, |b| {
                    calls += 1;
                    Ok(if calls == 2 { 1024 } else { b.len() })
                })
                .unwrap(),
                17408
            );
            assert_eq!(calls, 2);
            assert!(bulk_chunks(&mut bytes, |b| Ok(b.len() + 1)).is_err());
        }
    }
}
#[cfg(target_os = "linux")]
pub use linux::Usb;

// USB IDs from rtl-sdr-blog's librtlsdr.c. Copyright upstream contributors.
pub fn device_name(vendor: u16, product: u16) -> &'static str {
    KNOWN_DEVICES
        .iter()
        .find(|d| d.0 == vendor && d.1 == product)
        .map_or("", |d| d.2)
}
const KNOWN_DEVICES: &[(u16, u16, &str)] = &[
    (0x0bda, 0x2832, "Generic RTL2832U"),
    (0x0bda, 0x2838, "Generic RTL2832U OEM"),
    (0x0413, 0x6680, "DigitalNow Quad DVB-T PCI-E card"),
    (0x0413, 0x6f0f, "Leadtek WinFast DTV Dongle mini D"),
    (0x0458, 0x707f, "Genius TVGo DVB-T03 USB dongle (Ver. B)"),
    (0x0ccd, 0x00a9, "Terratec Cinergy T Stick Black (rev 1)"),
    (0x0ccd, 0x00b3, "Terratec NOXON DAB/DAB+ USB dongle (rev 1)"),
    (0x0ccd, 0x00b4, "Terratec Deutschlandradio DAB Stick"),
    (0x0ccd, 0x00b5, "Terratec NOXON DAB Stick - Radio Energy"),
    (0x0ccd, 0x00b7, "Terratec Media Broadcast DAB Stick"),
    (0x0ccd, 0x00b8, "Terratec BR DAB Stick"),
    (0x0ccd, 0x00b9, "Terratec WDR DAB Stick"),
    (0x0ccd, 0x00c0, "Terratec MuellerVerlag DAB Stick"),
    (0x0ccd, 0x00c6, "Terratec Fraunhofer DAB Stick"),
    (0x0ccd, 0x00d3, "Terratec Cinergy T Stick RC (Rev.3)"),
    (0x0ccd, 0x00d7, "Terratec T Stick PLUS"),
    (0x0ccd, 0x00e0, "Terratec NOXON DAB/DAB+ USB dongle (rev 2)"),
    (0x1554, 0x5020, "PixelView PV-DT235U(RN)"),
    (0x15f4, 0x0131, "Astrometa DVB-T/DVB-T2"),
    (0x15f4, 0x0133, "HanfTek DAB+FM+DVB-T"),
    (0x185b, 0x0620, "Compro Videomate U620F"),
    (0x185b, 0x0650, "Compro Videomate U650F"),
    (0x185b, 0x0680, "Compro Videomate U680F"),
    (0x1b80, 0xd393, "GIGABYTE GT-U7300"),
    (0x1b80, 0xd394, "DIKOM USB-DVBT HD"),
    (0x1b80, 0xd395, "Peak 102569AGPK"),
    (0x1b80, 0xd397, "KWorld KW-UB450-T USB DVB-T Pico TV"),
    (0x1b80, 0xd398, "Zaapa ZT-MINDVBZP"),
    (0x1b80, 0xd39d, "SVEON STV20 DVB-T USB & FM"),
    (0x1b80, 0xd3a4, "Twintech UT-40"),
    (0x1b80, 0xd3a8, "ASUS U3100MINI_PLUS_V2"),
    (0x1b80, 0xd3af, "SVEON STV27 DVB-T USB & FM"),
    (0x1b80, 0xd3b0, "SVEON STV21 DVB-T USB & FM"),
    (0x1d19, 0x1101, "Dexatek DK DVB-T Dongle (Logilink VG0002A)"),
    (
        0x1d19,
        0x1102,
        "Dexatek DK DVB-T Dongle (MSI DigiVox mini II V3.0)",
    ),
    (
        0x1d19,
        0x1103,
        "Dexatek Technology Ltd. DK 5217 DVB-T Dongle",
    ),
    (0x1d19, 0x1104, "MSI DigiVox Micro HD"),
    (0x1f4d, 0xa803, "Sweex DVB-T USB"),
    (0x1f4d, 0xb803, "GTek T803"),
    (0x1f4d, 0xc803, "Lifeview LV5TDeluxe"),
    (0x1f4d, 0xd286, "MyGica TD312"),
    (0x1f4d, 0xd803, "PROlectrix DV107669"),
];

#[cfg(test)]
mod stream_tests {
    use super::*;
    struct Counter {
        blocks: u8,
        fail: bool,
    }
    impl BulkStream for Counter {
        fn run(
            &mut self,
            cancel: &AtomicBool,
            sink: &mut dyn FnMut(&mut [u8]) -> bool,
        ) -> Result<()> {
            for i in 0..self.blocks {
                if cancel.load(Ordering::Acquire) || !sink(&mut [i; 512]) {
                    return Ok(());
                }
            }
            if self.fail {
                bail!("device lost");
            }
            while !cancel.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(1));
            }
            Ok(())
        }
    }
    #[test]
    fn full_queue_drops_blocks_without_blocking_usb() {
        let mut stream = Stream::start(
            Box::new(Counter {
                blocks: 10,
                fail: false,
            }),
            4,
        )
        .unwrap();
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(stream.dropped(), 6 * 512);
        for i in 0..4 {
            assert_eq!(stream.recv(Duration::from_secs(1)).unwrap(), vec![i; 512]);
        }
        assert!(stream.recv(Duration::from_millis(20)).is_err());
    }
    #[test]
    fn worker_errors_reach_the_consumer() {
        let mut stream = Stream::start(
            Box::new(Counter {
                blocks: 1,
                fail: true,
            }),
            4,
        )
        .unwrap();
        assert!(stream.recv(Duration::from_secs(1)).is_ok());
        let error = format!("{:#}", stream.recv(Duration::from_secs(1)).unwrap_err());
        assert!(error.contains("device lost"), "{error}");
    }
    #[test]
    fn flush_discards_queued_blocks_and_drop_stops_worker() {
        let mut stream = Stream::start(
            Box::new(Counter {
                blocks: 3,
                fail: false,
            }),
            8,
        )
        .unwrap();
        std::thread::sleep(Duration::from_millis(50));
        stream.flush();
        assert!(stream.recv(Duration::from_millis(20)).is_err());
        drop(stream);
    }
}
