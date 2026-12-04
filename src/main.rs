use anyhow::{bail, ensure, Context, Result};
use rtl_sdr_protocol::{Mode, Settings, AUDIO_RATE};
use rtl_sdr_rust::{
    device::{Device, DirectSampling},
    dsp::{iq_from_u8, spectrum, Demodulator},
    receiver::{log, Receiver, Source},
    usb,
};
use std::{
    fs::File,
    io::{self, Write},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

const HELP: &str = "rtl-sdr — native Rust RTL-SDR tools (GPL-2.0-or-later)

Usage: rtl-sdr COMMAND [OPTIONS]

Commands:
  list       List connected RTL2832U receivers
  serve      Receiver TCP service for the independent web-server package
  capture    Record unsigned 8-bit interleaved IQ (.cu8)
  fm         Demodulate WFM/NFM/AM/USB/LSB to signed 16-bit mono audio
  power      Sweep a frequency range and log FFT power to CSV
  test       Counter continuity / dropped-byte test and sample-clock estimate
  tcp        Compatible rtl_tcp IQ server (default port 1234)
  adsb       Decode CRC-valid 1090 MHz Mode S / ADS-B frames
  eeprom     Read/write raw EEPROM images or edit USB identity
  bias       Set bias tee or GPIO output
  gpio       Read a GPIO pin or configure its direction

Common options:
  --device SERIAL|INDEX   Receiver (default 0; serial takes precedence)
  --frequency HZ, -f     Center frequency; k/M/G suffixes accepted (default 100M)
  --rate HZ, -s          IQ sample rate (default 1.024M)
  --gain DB              Manual gain in dB; 'auto' enables AGC (default auto)
  --ppm N                Clock correction, -200..200
  --mode wbfm|fm|am|usb|lsb    Demodulator (default wbfm)
  --bandwidth HZ         Demodulator bandwidth (default follows mode)
  --direct auto|off|i|q  Direct sampling policy (default auto)
  --bias-tee             Enable bias tee
  --no-dither            Disable R82xx PLL dithering
  --no-detach            Leave the Linux DVB driver attached (it is detached by
                         default and restored on close)
  --demo                 Synthetic IQ test source; never opens USB
  --output PATH, -o      File, or '-' for stdout (default '-')
  --samples N            Capture/test sample limit (0 means continuous)
  --seconds N            Duration limit (default 10 seconds for fm/test)

Service: serve --listen 127.0.0.1:7355 [--demo]
Web UI:  cargo run -p rtl-sdr-web -- --receiver 127.0.0.1:7355
Sweep:   power --start 88M --end 108M --bin 10k --output band.csv
ADS-B:   adsb [--short] [--all-formats] [--verbose]
         --short adds 56-bit DF11 replies; --all-formats adds DF0/4/5/16/20/21
         replies whose address matches an aircraft confirmed by CRC
EEPROM:  eeprom --read backup.bin | --write backup.bin
         eeprom --manufacturer TEXT --product TEXT --serial TEXT
         eeprom --force-bias on|off
         eeprom --preset realtek|realtek_oem|noxon|terratec_black|terratec_plus
Upstream-compatible tools: rtl_sdr rtl_tcp rtl_test rtl_fm rtl_power rtl_adsb
         rtl_eeprom rtl_biast (same flags and output formats as librtlsdr)
GPIO:    bias --on|--off [--gpio 0] | gpio --gpio 0 --input|--output-pin
Use --help to show this help. The hardware backend currently targets Linux.
";

#[derive(Debug)]
struct Options {
    command: String,
    device: String,
    settings: Settings,
    demo: bool,
    detach: bool,
    direct: DirectSampling,
    no_dither: bool,
    listen: String,
    output: String,
    samples: u64,
    seconds: f64,
    start: u32,
    end: u32,
    bin: u32,
    gpio: u8,
    on: Option<bool>,
    input: bool,
    output_pin: bool,
    read: Option<String>,
    write: Option<String>,
    manufacturer: Option<String>,
    product: Option<String>,
    serial: Option<String>,
    force_bias: Option<bool>,
    preset: Option<String>,
    short_frames: bool,
    all_formats: bool,
    verbose: bool,
}
fn frequency(value: &str) -> Result<u32> {
    let (number, multiplier) = match value.as_bytes().last() {
        Some(b'k' | b'K') => (&value[..value.len() - 1], 1e3),
        Some(b'm' | b'M') => (&value[..value.len() - 1], 1e6),
        Some(b'g' | b'G') => (&value[..value.len() - 1], 1e9),
        _ => (value, 1.),
    };
    let hz = number.parse::<f64>().context("invalid frequency")? * multiplier;
    ensure!(
        hz.is_finite() && hz >= 0. && hz <= u32::MAX as f64,
        "frequency out of range"
    );
    Ok(hz.round() as u32)
}
fn boolean(value: &str) -> Result<bool> {
    match value {
        "on" | "1" => Ok(true),
        "off" | "0" => Ok(false),
        _ => bail!("expected on or off"),
    }
}
fn parse(args: impl Iterator<Item = String>) -> Result<Option<Options>> {
    let args: Vec<_> = args.collect();
    if args.is_empty() || args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{HELP}");
        return Ok(None);
    }
    let command = args[0].clone();
    ensure!(
        [
            "list", "serve", "capture", "fm", "power", "test", "tcp", "adsb", "eeprom", "bias",
            "gpio"
        ]
        .contains(&command.as_str()),
        "unknown command {command}; use --help"
    );
    let mut o = Options {
        command: command.clone(),
        device: "0".into(),
        settings: Settings::default(),
        demo: false,
        detach: true,
        direct: DirectSampling::Auto,
        no_dither: false,
        listen: if command == "tcp" {
            "127.0.0.1:1234"
        } else {
            "127.0.0.1:7355"
        }
        .into(),
        output: "-".into(),
        samples: 0,
        seconds: if ["test", "fm"].contains(&command.as_str()) {
            10.
        } else {
            0.
        },
        start: 88_000_000,
        end: 108_000_000,
        bin: 10000,
        gpio: 0,
        on: None,
        input: false,
        output_pin: false,
        read: None,
        write: None,
        manufacturer: None,
        product: None,
        serial: None,
        force_bias: None,
        preset: None,
        short_frames: false,
        all_formats: false,
        verbose: false,
    };
    let mut i = 1;
    let mut bandwidth = None;
    while i < args.len() {
        let arg = &args[i];
        let mut next = || -> Result<&str> {
            i += 1;
            args.get(i)
                .map(String::as_str)
                .with_context(|| format!("{arg} requires a value"))
        };
        match arg.as_str() {
            "--device" | "-d" => o.device = next()?.into(),
            "--frequency" | "-f" => {
                let hz = frequency(next()?)?;
                o.settings.center_hz = hz;
                o.settings.tune_hz = hz;
            }
            "--rate" | "--sample-rate" | "-s" => o.settings.sample_rate = frequency(next()?)?,
            "--gain" | "-g" => {
                let value = next()?;
                o.settings.gain = if value == "auto" {
                    None
                } else {
                    let gain = value.parse::<f64>()?;
                    ensure!(
                        gain.is_finite() && (-9.9..=49.6).contains(&gain),
                        "gain must be auto or -9.9..49.6 dB"
                    );
                    Some((gain * 10.).round() as i32)
                };
            }
            "--ppm" | "-p" => o.settings.ppm = next()?.parse()?,
            "--mode" | "-M" => {
                o.settings.mode = match next()? {
                    "wbfm" => Mode::Wbfm,
                    "fm" | "nfm" => Mode::Fm,
                    "am" => Mode::Am,
                    "usb" => Mode::Usb,
                    "lsb" => Mode::Lsb,
                    _ => bail!("unknown demodulation mode"),
                }
            }
            "--bandwidth" => bandwidth = Some(frequency(next()?)?),
            "--direct" => {
                o.direct = match next()? {
                    "auto" => DirectSampling::Auto,
                    "off" => DirectSampling::Off,
                    "i" => DirectSampling::I,
                    "q" => DirectSampling::Q,
                    _ => bail!("direct mode must be auto, off, i, or q"),
                }
            }
            "--demo" => o.demo = true,
            "--detach" => o.detach = true,
            "--no-detach" => o.detach = false,
            "--no-dither" => o.no_dither = true,
            "--bias-tee" => o.settings.bias_tee = true,
            "--listen" => o.listen = next()?.into(),
            "--output" | "-o" => o.output = next()?.into(),
            "--samples" | "-n" => o.samples = next()?.parse()?,
            "--seconds" => o.seconds = next()?.parse()?,
            "--start" => o.start = frequency(next()?)?,
            "--end" => o.end = frequency(next()?)?,
            "--bin" => o.bin = frequency(next()?)?,
            "--gpio" => o.gpio = next()?.parse()?,
            "--on" => o.on = Some(true),
            "--off" => o.on = Some(false),
            "--input" => o.input = true,
            "--output-pin" => o.output_pin = true,
            "--read" => o.read = Some(next()?.into()),
            "--write" => o.write = Some(next()?.into()),
            "--manufacturer" => o.manufacturer = Some(next()?.into()),
            "--product" => o.product = Some(next()?.into()),
            "--serial" => o.serial = Some(next()?.into()),
            "--force-bias" => o.force_bias = Some(boolean(next()?)?),
            "--preset" => {
                let name = next()?;
                ensure!(
                    rtl_sdr_rust::eeprom::Config::preset(name).is_some(),
                    "unknown EEPROM preset {name}"
                );
                o.preset = Some(name.into());
            }
            "--short" => o.short_frames = true,
            "--all-formats" => o.all_formats = true,
            "--verbose" => o.verbose = true,
            _ => bail!("unknown option {arg}; use --help"),
        }
        i += 1;
    }
    ensure!(
        o.seconds.is_finite() && o.seconds >= 0. && o.seconds <= 31_536_000.,
        "duration must be finite, between 0 and one year"
    );
    ensure!(o.gpio < 8, "GPIO must be 0..7");
    o.settings.bandwidth = bandwidth.unwrap_or(match o.settings.mode {
        Mode::Wbfm => 180000,
        Mode::Fm => 15000,
        Mode::Am => 12000,
        _ => 3000,
    });
    if matches!(
        o.command.as_str(),
        "capture" | "test" | "power" | "tcp" | "adsb"
    ) {
        o.settings.bandwidth = o.settings.bandwidth.min(o.settings.sample_rate / 2);
    }
    if o.command == "adsb" {
        o.settings.center_hz = 1_090_000_000;
        o.settings.tune_hz = 1_090_000_000;
        o.settings.sample_rate = 2_000_000;
    }
    o.settings.validate().map_err(anyhow::Error::msg)?;
    Ok(Some(o))
}
fn writer(path: &str) -> Result<Box<dyn Write>> {
    if path == "-" {
        Ok(Box::new(io::stdout()))
    } else {
        Ok(Box::new(File::create(path)?))
    }
}
fn source(o: &Options) -> Result<Source> {
    let mut source = Source::open(&o.device, o.detach, o.demo)?;
    if let Source::Hardware(d) = &mut source {
        d.set_direct_sampling(o.direct)?;
        d.set_dithering(!o.no_dither)?;
    }
    Ok(source)
}

#[tokio::main]
async fn main() -> Result<()> {
    let Some(o) = parse(std::env::args().skip(1))? else {
        return Ok(());
    };
    let stop = Arc::new(AtomicBool::new(false));
    let signal = stop.clone();
    tokio::spawn(async move {
        let _ = tokio::signal::ctrl_c().await;
        signal.store(true, Ordering::Relaxed);
    });
    if o.command == "list" {
        let devices = usb::devices()?;
        if devices.is_empty() {
            println!("No RTL-SDR receivers found. Use --demo to test without hardware.");
        }
        for d in devices {
            println!(
                "{}: {:04x}:{:04x} {} {} serial={} {}",
                d.index,
                d.vendor_id,
                d.product_id,
                d.manufacturer,
                d.product,
                d.serial,
                d.path.display()
            );
        }
        return Ok(());
    }
    if ["bias", "gpio", "eeprom"].contains(&o.command.as_str()) {
        return utility(&o);
    }
    let mut source = source(&o)?;
    let mut settings = o.settings.clone();
    source.configure(&mut settings)?;
    eprintln!("Source: {}", source.name());
    if o.command == "serve" {
        let receiver = Receiver::start(source, settings)?;
        let listener = tokio::net::TcpListener::bind(&o.listen).await?;
        log(format_args!(
            "Receiver protocol v1 listening on {}",
            listener.local_addr()?
        ));
        let service = receiver.clone().serve(listener);
        tokio::select! {result=service=>result?,_=async {while !stop.load(Ordering::Relaxed) {tokio::time::sleep(Duration::from_millis(100)).await;}}=>{}}
        log("shutting down");
        receiver.shutdown();
        return Ok(());
    }
    if o.command == "tcp" {
        let listener = std::net::TcpListener::bind(&o.listen)?;
        eprintln!(
            "rtl_tcp compatible server listening on {}",
            listener.local_addr()?
        );
        return tokio::task::spawn_blocking(move || {
            let (mut source, mut settings) = (source, settings);
            rtl_sdr_rust::tools::tcp::serve(
                &mut source,
                &mut settings,
                &listener,
                &Default::default(),
                &stop,
            )
        })
        .await?;
    }
    tokio::task::spawn_blocking(move || run_stream(source, settings, o, stop)).await?
}

fn run_stream(
    mut source: Source,
    mut settings: Settings,
    o: Options,
    stop: Arc<AtomicBool>,
) -> Result<()> {
    let mut out = writer(&o.output)?;
    let start = Instant::now();
    let mut samples = 0_u64;
    let mut demod = Demodulator::new(settings.clone());
    let mut previous = None;
    let mut lost = 0_u64;
    if o.command == "test" {
        if let Source::Hardware(d) = &mut source {
            d.set_test_mode(true)?;
            d.reset_buffer()?;
        }
    }
    if o.command == "power" {
        return sweep(&mut source, &mut settings, &o, &mut out, &stop);
    }
    let mut adsb = rtl_sdr_rust::adsb::Decoder::new(o.short_frames, o.all_formats);
    while !stop.load(Ordering::Relaxed) {
        if o.seconds > 0. && start.elapsed().as_secs_f64() >= o.seconds {
            break;
        }
        if o.samples > 0 && samples >= o.samples {
            break;
        }
        let mut data = source.read_bytes(&settings, 8192)?;
        if o.samples > 0 {
            data.truncate(((o.samples - samples).min(8192) * 2) as usize);
        }
        samples += data.len() as u64 / 2;
        match o.command.as_str() {
            "capture" => out.write_all(&data)?,
            "fm" => {
                let audio = demod.process(&iq_from_u8(&data));
                for value in audio {
                    out.write_all(&value.to_le_bytes())?;
                }
            }
            "test" => {
                if o.demo {
                    for value in &mut data {
                        *value = previous.map_or(0, |x: u8| x.wrapping_add(1));
                        previous = Some(*value);
                    }
                    previous = None;
                }
                for value in data {
                    if let Some(last) = previous {
                        lost += u64::from(value.wrapping_sub(last.wrapping_add(1)));
                    }
                    previous = Some(value);
                }
            }
            "adsb" => {
                for message in adsb.messages(&data) {
                    writeln!(
                        out,
                        "*{};",
                        message
                            .bytes
                            .iter()
                            .map(|b| format!("{b:02X}"))
                            .collect::<String>()
                    )?;
                    if o.verbose {
                        writeln!(out, "{}", message.describe())?;
                    }
                }
            }
            _ => bail!("unsupported stream command"),
        }
        if o.demo {
            std::thread::sleep(Duration::from_secs_f64(data_duration(
                8192,
                settings.sample_rate,
            )));
        }
    }
    if o.command == "test" {
        if let Source::Hardware(d) = &mut source {
            d.set_test_mode(false)?;
        }
        let measured = samples as f64 / start.elapsed().as_secs_f64();
        writeln!(out,"samples={samples} missing_bytes_modulo_256={lost} measured_samples_per_second={measured:.2}")?;
        if lost > 0 {
            bail!("sample continuity test detected at least {lost} missing bytes");
        }
    }
    out.flush()?;
    eprintln!("Processed {samples} IQ samples; audio format is {AUDIO_RATE} Hz mono s16le when demodulating.");
    Ok(())
}
fn data_duration(count: usize, rate: u32) -> f64 {
    count as f64 / f64::from(rate)
}

fn sweep(
    source: &mut Source,
    settings: &mut Settings,
    o: &Options,
    out: &mut dyn Write,
    stop: &AtomicBool,
) -> Result<()> {
    ensure!(
        o.start < o.end && o.end <= 2_200_000_000,
        "sweep requires start < end within tuner range"
    );
    ensure!(o.bin > 0, "bin size must be positive");
    let bins = (settings.sample_rate.div_ceil(o.bin) as usize)
        .next_power_of_two()
        .clamp(256, 16384);
    let usable = settings.sample_rate * 3 / 4;
    let mut low = o.start;
    writeln!(out, "unix_seconds,frequency_hz,power_dbfs")?;
    while low < o.end && !stop.load(Ordering::Relaxed) {
        settings.center_hz = low.saturating_add(usable / 2).min(o.end);
        settings.tune_hz = settings.center_hz;
        source.configure(settings)?;
        let _ = source.read(settings, 8192)?; // discard settling samples
        let mut iq = Vec::with_capacity(bins);
        while iq.len() < bins {
            iq.extend(source.read(settings, 8192)?);
        }
        let powers = spectrum(&iq[..bins], bins);
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs();
        for (i, power) in powers.iter().enumerate() {
            let hz = f64::from(settings.center_hz)
                + (i as f64 / bins as f64 - 0.5) * f64::from(settings.sample_rate);
            if hz >= f64::from(low) && hz < f64::from((low + usable).min(o.end)) {
                writeln!(out, "{timestamp},{hz:.3},{power:.3}")?;
            }
        }
        low = low.saturating_add(usable);
    }
    out.flush()?;
    Ok(())
}

fn utility(o: &Options) -> Result<()> {
    ensure!(
        !o.demo,
        "EEPROM and GPIO commands require a real dongle; --demo does not simulate writes"
    );
    let mut device = Device::open(&usb::select(&o.device)?, o.detach)?;
    match o.command.as_str() {
        "bias" => {
            let high = o.on.context("bias requires --on or --off")?;
            device.bus.gpio_output(o.gpio)?;
            device.bus.gpio_level(o.gpio, high)?;
        }
        "gpio" => {
            ensure!(!(o.input && o.output_pin), "choose --input or --output-pin");
            if o.input {
                device.bus.gpio_input(o.gpio)?;
            } else if o.output_pin {
                device.bus.gpio_output(o.gpio)?;
            }
            println!("{}", u8::from(device.bus.gpio_read(o.gpio)?));
        }
        "eeprom" => {
            ensure!(
                !(o.read.is_some() && o.write.is_some()),
                "choose --read or --write"
            );
            let mut image = [0; 256];
            device.bus.eeprom_read(0, &mut image)?;
            if let Some(path) = &o.read {
                std::fs::write(path, image)?;
                return Ok(());
            }
            let editing = o.manufacturer.is_some()
                || o.product.is_some()
                || o.serial.is_some()
                || o.force_bias.is_some()
                || o.preset.is_some();
            if let Some(path) = &o.write {
                let bytes = std::fs::read(path)?;
                ensure!(
                    bytes.len() == 256,
                    "EEPROM image must contain exactly 256 bytes"
                );
                image.copy_from_slice(&bytes);
            } else if editing {
                if let Some(name) = &o.preset {
                    rtl_sdr_rust::eeprom::Config::preset(name)
                        .context("unknown EEPROM preset")?
                        .generate(&mut image)?;
                }
                rtl_sdr_rust::eeprom::edit(
                    &mut image,
                    o.manufacturer.as_deref(),
                    o.product.as_deref(),
                    o.serial.as_deref(),
                    o.force_bias,
                )?;
            } else {
                println!(
                    "{}",
                    image.iter().map(|b| format!("{b:02x}")).collect::<String>()
                );
                return Ok(());
            }
            device.bus.eeprom_write(0, &image)?;
            println!("EEPROM written and verified. Reconnect the receiver for identity changes to take effect.");
        }
        _ => unreachable!(),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn frequency_parser_and_cli_validation() {
        assert_eq!(frequency("100.1M").unwrap(), 100100000);
        assert_eq!(frequency("12k").unwrap(), 12000);
        assert!(frequency("NaN").is_err());
        assert!(frequency("-1").is_err());
        let parse_args = |args: &[&str]| parse(args.iter().map(|s| s.to_string()));
        assert!(parse_args(&["capture", "--rate", "400k"]).is_err());
        assert!(parse_args(&["serve", "--wat"]).is_err());
        assert!(parse_args(&["serve", "--seconds", "NaN"]).is_err());
        assert!(parse_args(&["bias", "--gpio", "8"]).is_err());
        let am = parse_args(&["fm", "--mode", "am", "--demo"])
            .unwrap()
            .unwrap();
        assert_eq!(am.settings.bandwidth, 12000);
        assert!(parse_args(&["capture", "--rate", "225001", "--demo"]).is_ok());
        assert!(parse_args(&["capture", "--gain", "-9.9", "--demo"]).is_ok());
    }
}
