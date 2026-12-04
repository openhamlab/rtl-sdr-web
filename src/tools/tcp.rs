// Copyright (C) 2012 Steve Markgraf, 2012-2013 Hoernchen.
// Rust port: 2026 rtl-sdr-rust contributors.
// SPDX-License-Identifier: GPL-2.0-or-later
use crate::{device::DirectSampling, receiver::Source};
use anyhow::{bail, Context, Result};
use rtl_sdr_protocol::Settings;
use std::{
    collections::VecDeque,
    io::{ErrorKind, Read, Write},
    net::{Shutdown, TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Condvar, Mutex,
    },
    time::{Duration, Instant},
};

pub const DEFAULT_QUEUE: usize = 500;

pub struct Options {
    pub queue: usize,
    pub verbose: bool,
    pub block: usize,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            queue: DEFAULT_QUEUE,
            verbose: false,
            block: crate::usb::DEFAULT_BUFFER_LENGTH / 2,
        }
    }
}

struct Queue {
    blocks: Mutex<(VecDeque<Vec<u8>>, bool)>,
    ready: Condvar,
}
impl Queue {
    fn push(&self, block: Vec<u8>, limit: usize, verbose: bool, reported: &mut usize) {
        let mut state = self.blocks.lock().unwrap();
        if limit > 0 && state.0.len() >= limit + 2 {
            state.0.pop_front();
        }
        state.0.push_back(block);
        let queued = state.0.len() - 1;
        if verbose {
            if queued > *reported {
                println!("ll+, now {queued}");
            } else if queued < *reported {
                println!("ll-, now {queued}");
            }
        }
        *reported = queued;
        self.ready.notify_one();
    }
    fn close(&self) {
        self.blocks.lock().unwrap().1 = true;
        self.ready.notify_all();
    }
    fn take(&self, timeout: Duration) -> Option<VecDeque<Vec<u8>>> {
        let mut state = self.blocks.lock().unwrap();
        let deadline = Instant::now() + timeout;
        while state.0.is_empty() && !state.1 {
            let left = deadline.checked_duration_since(Instant::now())?;
            state = self.ready.wait_timeout(state, left).unwrap().0;
        }
        if state.1 {
            return None;
        }
        Some(std::mem::take(&mut state.0))
    }
}

fn usage() -> ! {
    print!(
        "rtl_tcp, an I/Q spectrum server for RTL2832 based DVB-T receivers\n\n\
         Usage:\t[-a listen address]\n\
         \t[-p listen port (default: 1234)]\n\
         \t[-f frequency to tune to [Hz]]\n\
         \t[-g gain (default: 0 for auto)]\n\
         \t[-s samplerate in Hz (default: 2048000 Hz)]\n\
         \t[-b number of buffers (default: 15, set by library)]\n\
         \t[-n max number of linked list buffers to keep (default: 500)]\n\
         \t[-d device index (default: 0)]\n\
         \t[-P ppm_error (default: 0)]\n\
         \t[-T enable bias-T on GPIO PIN 0 (works for rtl-sdr.com v3/v4 dongles)]\n\
         \t[-D enable direct sampling (default: off)]\n"
    );
    std::process::exit(1);
}

pub fn main(args: Vec<String>) -> i32 {
    use super::common::*;
    let (options, _) = getopt("rtl_tcp", &args[1..], "a:p:f:g:s:b:n:d:P:TD");
    let mut address = "127.0.0.1".to_string();
    let mut port = "1234".to_string();
    let mut frequency = 100_000_000_u32;
    let mut rate = 2_048_000_u32;
    let mut buffers = 0;
    let mut queue = DEFAULT_QUEUE as i32;
    let mut device = None;
    let mut gain = 0;
    let mut ppm = 0;
    let mut bias = false;
    let mut direct = false;
    for o in options {
        let arg = o.arg.clone().unwrap_or_default();
        match o.flag {
            'd' => device = Some(device_search(&arg)),
            'f' => frequency = atofs(&arg) as u32,
            'g' => gain = (atof(&arg) * 10.) as i32,
            's' => rate = atofs(&arg) as u32,
            'a' => address = arg,
            'p' => port = arg,
            'b' => buffers = atoi(&arg).max(0) as usize,
            'n' => queue = atoi(&arg),
            'P' => ppm = atoi(&arg),
            'T' => bias = true,
            'D' => direct = true,
            _ => usage(),
        }
    }
    let index = select_device(device);
    let mut d = open_or_exit(index);
    install_signals();
    if direct {
        verbose_direct_sampling(&mut d, 2);
    }
    verbose_ppm_set(&mut d, ppm);
    if d.set_sample_rate(rate).is_err() {
        eprintln!("WARNING: Failed to set sample rate.");
    }
    if d.set_frequency(frequency).is_err() {
        d.center_hz = 0;
        eprintln!("WARNING: Failed to set center freq.");
    } else {
        eprintln!("Tuned to {} Hz.", frequency as i32);
    }
    if gain == 0 {
        if d.set_gain_mode(false).is_err() {
            eprintln!("WARNING: Failed to enable automatic gain.");
        }
    } else {
        if d.set_gain_mode(true).is_err() {
            eprintln!("WARNING: Failed to enable manual gain.");
        }
        if d.set_gain_value(gain).is_err() {
            eprintln!("WARNING: Failed to set tuner gain.");
        } else {
            eprintln!("Tuner gain set to {:.6} dB.", f64::from(gain) / 10.);
        }
    }
    let _ = d.set_bias(bias);
    if bias {
        eprintln!("activated bias-T on GPIO PIN 0");
    }
    if d.reset_buffer().is_err() {
        eprintln!("WARNING: Failed to reset buffers.");
    }
    let host = if address.contains(':') && !address.starts_with('[') {
        format!("[{address}]:{port}")
    } else {
        format!("{address}:{port}")
    };
    let listener = match TcpListener::bind(&host) {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("rtl_tcp bind error: {error}");
            return 1;
        }
    };
    let mut settings = Settings {
        center_hz: frequency,
        tune_hz: frequency,
        sample_rate: d.sample_rate,
        bandwidth: (d.sample_rate / 2).clamp(1000, 200_000),
        gain: (gain != 0).then_some(gain),
        ppm,
        bias_tee: bias || d.bus.forced_bias,
        ..Settings::default()
    };
    let mut source = Source::from_device(d, buffers, 0);
    let options = Options {
        queue: queue.max(0) as usize,
        verbose: true,
        ..Options::default()
    };
    let result = serve(&mut source, &mut settings, &listener, &options, &EXIT);
    drop(source);
    println!("bye!");
    match result {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("{error:#}");
            1
        }
    }
}

pub fn header(source: &Source) -> [u8; 12] {
    let (tuner, gains) = match source {
        Source::Hardware(d) => (d.tuner.kind as u32, d.tuner.kind.gains().len()),
        Source::Demo(_) => (5, crate::tuner::GAINS.len()),
    };
    let mut header = [0; 12];
    header[..4].copy_from_slice(b"RTL0");
    header[4..8].copy_from_slice(&tuner.to_be_bytes());
    header[8..].copy_from_slice(&(gains as u32).to_be_bytes());
    header
}

pub fn serve(
    source: &mut Source,
    settings: &mut Settings,
    listener: &TcpListener,
    options: &Options,
    stop: &AtomicBool,
) -> Result<()> {
    listener.set_nonblocking(true)?;
    let local = listener.local_addr()?;
    while !stop.load(Ordering::Relaxed) {
        if options.verbose {
            println!("listening...");
            println!(
                "Use the device argument 'rtl_tcp={}:{}' in OsmoSDR (gr-osmosdr) source\n\
                 to receive samples in GRC and control rtl_tcp parameters (frequency, gain, ...).",
                local.ip(),
                local.port()
            );
        }
        let socket = loop {
            if stop.load(Ordering::Relaxed) {
                return Ok(());
            }
            match listener.accept() {
                Ok(client) => break client,
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(e) => return Err(e.into()),
            }
        };
        let (socket, remote) = socket;
        if options.verbose {
            println!("client accepted! {} {}", remote.ip(), remote.port());
        }
        let result = client(source, settings, socket, options, stop);
        source.stop_stream();
        if options.verbose {
            println!("all threads dead..");
        }
        result?;
    }
    Ok(())
}

fn client(
    source: &mut Source,
    settings: &mut Settings,
    mut socket: TcpStream,
    options: &Options,
    stop: &AtomicBool,
) -> Result<()> {
    socket.set_nonblocking(false)?;
    socket.set_nodelay(true)?;
    if socket.write_all(&header(source)).is_err() && options.verbose {
        println!("failed to send dongle information");
    }
    let done = Arc::new(AtomicBool::new(false));
    let queue = Arc::new(Queue {
        blocks: Mutex::new((VecDeque::new(), false)),
        ready: Condvar::new(),
    });
    let (commands, pending) = mpsc::channel::<[u8; 5]>();
    let mut reader = socket.try_clone()?;
    reader.set_read_timeout(Some(Duration::from_secs(1)))?;
    let reader_done = done.clone();
    let verbose = options.verbose;
    let command_thread = std::thread::spawn(move || {
        let mut command = [0; 5];
        let mut filled = 0;
        while !reader_done.load(Ordering::Relaxed) {
            match reader.read(&mut command[filled..]) {
                Ok(0) => break,
                Ok(n) => {
                    filled += n;
                    if filled == 5 {
                        filled = 0;
                        if commands.send(command).is_err() {
                            break;
                        }
                    }
                }
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        if verbose {
            println!("comm recv bye");
        }
        reader_done.store(true, Ordering::Relaxed);
    });
    let mut writer = socket.try_clone()?;
    let (writer_done, writer_queue) = (done.clone(), queue.clone());
    let worker_thread = std::thread::spawn(move || {
        while let Some(blocks) = writer_queue.take(Duration::from_secs(5)) {
            for block in blocks {
                if writer_done.load(Ordering::Relaxed) || writer.write_all(&block).is_err() {
                    if verbose {
                        println!("worker socket bye");
                    }
                    writer_done.store(true, Ordering::Relaxed);
                    return;
                }
            }
        }
        if verbose && !writer_done.load(Ordering::Relaxed) {
            println!("worker cond timeout");
        }
        writer_done.store(true, Ordering::Relaxed);
    });
    let mut reported = 0;
    let mut deadline = Instant::now();
    let mut result = Ok(());
    while !stop.load(Ordering::Relaxed) && !done.load(Ordering::Relaxed) {
        while let Ok(command) = pending.try_recv() {
            let value = u32::from_be_bytes(command[1..].try_into().unwrap());
            if let Err(error) = apply(source, settings, command[0], value, verbose) {
                eprintln!("rtl_tcp command rejected: {error:#}");
            }
        }
        let block = match source.read_bytes(settings, options.block) {
            Ok(block) => block,
            Err(error) => {
                result = Err(error);
                break;
            }
        };
        let samples = block.len() / 2;
        queue.push(block, options.queue, verbose, &mut reported);
        if matches!(source, Source::Demo(_)) {
            deadline += Duration::from_secs_f64(samples as f64 / f64::from(settings.sample_rate));
            let now = Instant::now();
            if deadline > now {
                std::thread::sleep(deadline - now);
            } else if now - deadline > Duration::from_millis(250) {
                deadline = now;
            }
        }
    }
    done.store(true, Ordering::Relaxed);
    queue.close();
    let _ = socket.shutdown(Shutdown::Both);
    let _ = command_thread.join();
    let _ = worker_thread.join();
    result
}

pub fn apply(
    source: &mut Source,
    settings: &mut Settings,
    command: u8,
    value: u32,
    verbose: bool,
) -> Result<()> {
    if verbose {
        let signed = value as i32;
        match command {
            1 => println!("set freq {signed}"),
            2 => println!("set sample rate {signed}"),
            3 => println!("set gain mode {signed}"),
            4 => println!("set gain {signed}"),
            5 => println!("set freq correction {signed}"),
            6 => println!("set if stage {} gain {}", value >> 16, value as i16),
            7 => println!("set test mode {signed}"),
            8 => println!("set agc mode {signed}"),
            9 => println!("set direct sampling {signed}"),
            10 => println!("set offset tuning {signed}"),
            11 => println!("set rtl xtal {signed}"),
            12 => println!("set tuner xtal {signed}"),
            13 => println!("set tuner gain by index {signed}"),
            14 => println!("set bias tee {signed}"),
            _ => {}
        }
    }
    let Source::Hardware(d) = source else {
        let mut next = settings.clone();
        match command {
            1 => {
                next.center_hz = value;
                next.tune_hz = value;
            }
            2 => {
                next.sample_rate = value;
                next.bandwidth = next.bandwidth.min(value / 2);
            }
            3 => next.gain = (value != 0).then_some(next.gain.unwrap_or(0)),
            4 => next.gain = Some(value as i32),
            5 => next.ppm = value as i32,
            13 => {
                next.gain = Some(
                    *crate::tuner::GAINS
                        .get(value as usize)
                        .context("gain index out of range")?,
                )
            }
            14 => next.bias_tee = value != 0,
            6..=12 => return Ok(()),
            _ => bail!("unsupported rtl_tcp command {command}"),
        }
        next.validate().map_err(anyhow::Error::msg)?;
        *settings = next;
        return Ok(());
    };
    match command {
        1 => {
            d.set_frequency(value).inspect_err(|_| d.center_hz = 0)?;
            settings.center_hz = value;
            settings.tune_hz = value;
        }
        2 => {
            settings.sample_rate = d.set_sample_rate(value)?;
            settings.bandwidth = settings.bandwidth.min(value / 2).max(1000);
        }
        3 => {
            d.set_gain_mode(value != 0)?;
            settings.gain = (value != 0).then_some(d.gain);
        }
        4 => {
            d.set_gain_value(value as i32).inspect_err(|_| d.gain = 0)?;
            settings.gain = Some(value as i32);
        }
        5 => {
            d.set_ppm(value as i32)?;
            settings.ppm = value as i32;
        }
        6 => d.set_if_gain((value >> 16) as u8, i32::from(value as i16))?,
        7 => d.set_test_mode(value != 0)?,
        8 => d.set_agc(value != 0)?,
        9 => {
            let policy = match value {
                0 => DirectSampling::Auto,
                1 => DirectSampling::I,
                2 => DirectSampling::Q,
                _ => bail!("invalid direct sampling input"),
            };
            d.set_direct_sampling(policy)?;
        }
        10 => {
            if d.tuner.kind.is_rafael() {
                d.set_bias(value != 0)?;
                settings.bias_tee = value != 0 || d.bus.forced_bias;
            } else {
                anyhow::ensure!(
                    d.direct_sampling() == 0,
                    "offset tuning unavailable in direct sampling mode"
                );
                d.set_offset_tuning(value != 0)?;
            }
        }
        11 | 12 => {
            let (rtl, tuner) = if command == 11 {
                (value, 0)
            } else {
                (0, value)
            };
            d.set_xtal_freq(rtl, tuner)?;
            settings.sample_rate = d.sample_rate;
        }
        13 => {
            let gain = *d
                .tuner
                .kind
                .gains()
                .get(value as usize)
                .context("gain index out of range")?;
            d.set_gain_value(gain)?;
            settings.gain = Some(gain);
        }
        14 => {
            d.set_bias(value != 0)?;
            settings.bias_tee = value != 0 || d.bus.forced_bias;
        }
        _ => bail!("unsupported rtl_tcp command {command}"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn queue_drops_oldest_blocks_beyond_limit() {
        let queue = Queue {
            blocks: Mutex::new((VecDeque::new(), false)),
            ready: Condvar::new(),
        };
        let mut reported = 0;
        for i in 0..10 {
            queue.push(vec![i], 3, false, &mut reported);
        }
        let kept: Vec<u8> = queue
            .take(Duration::from_millis(1))
            .unwrap()
            .into_iter()
            .map(|b| b[0])
            .collect();
        assert_eq!(kept, vec![5, 6, 7, 8, 9]);
        queue.close();
        assert!(queue.take(Duration::from_millis(1)).is_none());
    }
    #[test]
    fn demo_header_and_commands_match_rtl_tcp_protocol() {
        let mut source = Source::open("0", false, true).unwrap();
        let mut settings = Settings::default();
        assert_eq!(&header(&source)[..4], b"RTL0");
        assert_eq!(
            u32::from_be_bytes(header(&source)[4..8].try_into().unwrap()),
            5
        );
        apply(&mut source, &mut settings, 1, 99_500_000, false).unwrap();
        assert_eq!(settings.center_hz, 99_500_000);
        apply(&mut source, &mut settings, 13, 3, false).unwrap();
        assert_eq!(settings.gain, Some(crate::tuner::GAINS[3]));
        apply(&mut source, &mut settings, 3, 0, false).unwrap();
        assert_eq!(settings.gain, None);
        apply(&mut source, &mut settings, 2, 2_400_000, false).unwrap();
        assert_eq!(settings.sample_rate, 2_400_000);
        assert!(apply(&mut source, &mut settings, 2, 500_000, false).is_err());
        assert!(apply(&mut source, &mut settings, 13, 1000, false).is_err());
        assert!(apply(&mut source, &mut settings, 99, 0, false).is_err());
    }
}
