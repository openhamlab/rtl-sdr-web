//! Receiver TCP service. The USB device is owned exclusively by the acquisition worker.
use crate::{
    device::{Device, DirectSampling},
    dsp::{iq_from_u8, spectrum, Complex, Demodulator, Simulator},
    usb,
};
use anyhow::{Context, Result};
use rtl_sdr_protocol::{receive, send, Command, Event, Mode, Settings, AUDIO_RATE, VERSION};
use std::{
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{broadcast, mpsc, oneshot, watch},
};

pub fn log(message: impl std::fmt::Display) {
    let stamp =
        crate::tools::common::local_time(crate::tools::common::unix_time(), "%Y-%m-%d %H:%M:%S");
    eprintln!("[{stamp}] {message}");
}

fn mhz(hz: u32) -> String {
    format!("{:.4} MHz", f64::from(hz) / 1e6)
}

fn khz(hz: u32) -> String {
    format!("{} kHz", f64::from(hz) / 1e3)
}

fn mode_name(mode: Mode) -> &'static str {
    match mode {
        Mode::Wbfm => "WBFM",
        Mode::Fm => "NFM",
        Mode::Am => "AM",
        Mode::Usb => "USB",
        Mode::Lsb => "LSB",
    }
}

fn gain_text(gain: Option<i32>) -> String {
    gain.map_or("auto".into(), |g| format!("{:.1} dB", f64::from(g) / 10.))
}

fn squelch_text(db: f32) -> String {
    if db <= -100. {
        "off".into()
    } else {
        format!("{db} dBFS")
    }
}

pub fn describe(s: &Settings) -> String {
    format!(
        "tune {} ({} {}), center {}, {:.3} MS/s, gain {}, ppm {}, bias tee {}, squelch {}",
        mhz(s.tune_hz),
        mode_name(s.mode),
        khz(s.bandwidth),
        mhz(s.center_hz),
        f64::from(s.sample_rate) / 1e6,
        gain_text(s.gain),
        s.ppm,
        if s.bias_tee { "on" } else { "off" },
        squelch_text(s.squelch_db)
    )
}

pub fn changes(old: &Settings, new: &Settings) -> String {
    let mut parts = Vec::new();
    let mut field = |name: &str, a: String, b: String| {
        if a != b {
            parts.push(format!("{name} {a} -> {b}"));
        }
    };
    field("tune", mhz(old.tune_hz), mhz(new.tune_hz));
    field("center", mhz(old.center_hz), mhz(new.center_hz));
    field(
        "mode",
        mode_name(old.mode).into(),
        mode_name(new.mode).into(),
    );
    field("bandwidth", khz(old.bandwidth), khz(new.bandwidth));
    field(
        "sample rate",
        format!("{:.3} MS/s", f64::from(old.sample_rate) / 1e6),
        format!("{:.3} MS/s", f64::from(new.sample_rate) / 1e6),
    );
    field("gain", gain_text(old.gain), gain_text(new.gain));
    field("ppm", old.ppm.to_string(), new.ppm.to_string());
    field(
        "bias tee",
        old.bias_tee.to_string(),
        new.bias_tee.to_string(),
    );
    field(
        "squelch",
        squelch_text(old.squelch_db),
        squelch_text(new.squelch_db),
    );
    if parts.is_empty() {
        "no change".into()
    } else {
        parts.join(", ")
    }
}

pub struct Hardware {
    stream: Option<usb::Stream>,
    device: Device<usb::Usb>,
    buffers: usize,
    length: usize,
    origin: Option<(String, bool)>,
}
impl std::ops::Deref for Hardware {
    type Target = Device<usb::Usb>;
    fn deref(&self) -> &Self::Target {
        &self.device
    }
}
impl std::ops::DerefMut for Hardware {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.device
    }
}
impl Hardware {
    pub fn streaming(&self) -> bool {
        self.stream.is_some()
    }
    fn read(&mut self, count: usize) -> Result<Vec<u8>> {
        if self.stream.is_none() {
            let length = if self.length > 0 {
                self.length
            } else {
                (count * 2)
                    .next_multiple_of(512)
                    .clamp(16384, usb::DEFAULT_BUFFER_LENGTH)
            };
            let buffers = if self.buffers > 0 {
                self.buffers
            } else {
                ((4 << 20) / length).clamp(usb::DEFAULT_BUFFERS, 128)
            };
            let bulk = self
                .device
                .stream(buffers, length)?
                .context("this USB backend cannot stream")?;
            self.device.reset_buffer()?;
            self.stream = Some(usb::Stream::start(bulk, (32 << 20) / length)?);
        }
        let stream = self.stream.as_mut().expect("stream started above");
        let block = stream.recv(Duration::from_secs(3))?;
        anyhow::ensure!(
            !block.is_empty() && block.len() % 2 == 0,
            "USB returned an empty or incomplete IQ sample"
        );
        Ok(block)
    }
}

pub enum Source {
    Hardware(Box<Hardware>),
    Demo(Simulator),
}
impl Source {
    pub fn open(selector: &str, detach: bool, demo: bool) -> Result<Self> {
        if demo {
            Ok(Self::Demo(Simulator::default()))
        } else {
            let mut source =
                Self::from_device(Device::open(&usb::select(selector)?, detach)?, 0, 0);
            if let Self::Hardware(h) = &mut source {
                h.origin = Some((selector.to_string(), detach));
            }
            Ok(source)
        }
    }
    pub fn suspend(self) -> Suspended {
        let Self::Hardware(mut h) = self else {
            return Suspended::Kept(self);
        };
        h.stream = None;
        if !h.bus.forced_bias {
            let _ = h.device.set_bias(false);
        }
        match h.origin.clone() {
            Some((selector, detach)) => {
                let state = Suspended::Reopen {
                    selector,
                    detach,
                    direct: h.device.direct_policy(),
                    dither: h.device.tuner.dithering,
                    buffers: h.buffers,
                    length: h.length,
                };
                drop(h);
                state
            }
            None => Suspended::Kept(Self::Hardware(h)),
        }
    }
    pub fn from_device(device: Device<usb::Usb>, buffers: usize, length: usize) -> Self {
        Self::Hardware(Box::new(Hardware {
            stream: None,
            device,
            buffers,
            length,
            origin: None,
        }))
    }
    pub fn name(&self) -> String {
        match self {
            Self::Hardware(d) => format!("RTL-SDR {:?} ({:?})", d.tuner.kind, d.model),
            Self::Demo(_) => "SIMULATOR · synthetic RF, not a connected dongle".into(),
        }
    }
    pub fn gains(&self) -> &'static [i32] {
        match self {
            Self::Hardware(d) => d.tuner.kind.gains(),
            Self::Demo(_) => crate::tuner::GAINS,
        }
    }
    pub fn configure(&mut self, settings: &mut Settings) -> Result<()> {
        settings.validate().map_err(anyhow::Error::msg)?;
        if let Self::Hardware(d) = self {
            if let Some(requested) = settings.gain {
                settings.gain = d
                    .tuner
                    .kind
                    .gains()
                    .iter()
                    .copied()
                    .min_by_key(|g| g.abs_diff(requested));
            }
            let correction_changed = d.ppm != settings.ppm;
            // Apply only changed rates/centres during subsequent tuning.
            if d.ppm != settings.ppm {
                d.set_ppm(settings.ppm)?;
            }
            if d.sample_rate != settings.sample_rate {
                settings.sample_rate = d.set_sample_rate(settings.sample_rate)?;
            }
            if d.center_hz != settings.center_hz || correction_changed {
                d.set_frequency(settings.center_hz)?;
            }
            d.set_gain(settings.gain)?;
            d.set_bias(settings.bias_tee)?;
            settings.bias_tee |= d.bus.forced_bias;
            match &d.stream {
                Some(stream) => stream.flush(),
                None => d.reset_buffer()?,
            }
        }
        Ok(())
    }
    pub fn stop_stream(&mut self) {
        if let Self::Hardware(d) = self {
            d.stream = None;
        }
    }
    pub fn dropped_bytes(&self) -> u64 {
        match self {
            Self::Hardware(d) => d.stream.as_ref().map_or(0, usb::Stream::dropped),
            Self::Demo(_) => 0,
        }
    }
    pub fn read(&mut self, settings: &Settings, count: usize) -> Result<Vec<Complex>> {
        match self {
            Self::Demo(generator) => Ok(generator.generate(settings, count)),
            Self::Hardware(d) => Ok(iq_from_u8(&d.read(count)?)),
        }
    }
    pub fn read_bytes(&mut self, settings: &Settings, count: usize) -> Result<Vec<u8>> {
        match self {
            Self::Demo(generator) => Ok(generator.bytes(settings, count)),
            Self::Hardware(d) => d.read(count),
        }
    }
}

pub enum Suspended {
    Reopen {
        selector: String,
        detach: bool,
        direct: DirectSampling,
        dither: bool,
        buffers: usize,
        length: usize,
    },
    Kept(Source),
}
impl Suspended {
    pub fn resume(
        self,
        settings: &mut Settings,
    ) -> std::result::Result<Source, (Self, anyhow::Error)> {
        match self {
            Self::Reopen {
                ref selector,
                detach,
                direct,
                dither,
                buffers,
                length,
            } => {
                let opened = Source::open(selector, detach, false).and_then(|mut source| {
                    if let Source::Hardware(h) = &mut source {
                        h.buffers = buffers;
                        h.length = length;
                        h.device.set_direct_sampling(direct)?;
                        h.device.set_dithering(dither)?;
                    }
                    source.configure(settings)?;
                    Ok(source)
                });
                opened.map_err(|error| (self, error))
            }
            Self::Kept(mut source) => match source.configure(settings) {
                Ok(()) => Ok(source),
                Err(error) => Err((Self::Kept(source), error)),
            },
        }
    }
}

enum Action {
    Configure(Settings),
    Run(bool),
}

struct Request {
    id: u64,
    action: Action,
    reply: oneshot::Sender<Event>,
}

pub struct Receiver {
    commands: mpsc::Sender<Request>,
    events: broadcast::Sender<Arc<Event>>,
    state: watch::Receiver<Event>,
    stop: Arc<AtomicBool>,
    clients: AtomicUsize,
    worker: Option<std::thread::JoinHandle<()>>,
}
impl Receiver {
    pub fn start(mut source: Source, mut settings: Settings) -> Result<Arc<Self>> {
        source.configure(&mut settings)?;
        let name = source.name();
        log(format_args!("receiver running: {name}"));
        log(format_args!("settings: {}", describe(&settings)));
        let gains = source.gains().to_vec();
        let hello = move |settings: &Settings, running: bool| Event::Hello {
            version: VERSION,
            source: name.clone(),
            settings: settings.clone(),
            gains: gains.clone(),
            running,
        };
        let (state_tx, state) = watch::channel(hello(&settings, true));
        let (events, _) = broadcast::channel(8);
        let (commands, mut command_rx) = mpsc::channel::<Request>(16);
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let output = events.clone();
        let worker=std::thread::Builder::new().name("sdr-acquisition".into()).spawn(move|| {
            let mut active=Some(source);let mut parked:Option<Suspended>=None;
            let mut demod=Demodulator::new(settings.clone());
            let mut sequence=0;let mut spectrum_samples=Vec::new();let mut audio=Vec::new();
            let mut last_frame=Instant::now();let mut demo_deadline=Instant::now();
            let mut last_dropped_check=Instant::now();let mut reported_dropped=0;
            while !worker_stop.load(Ordering::Relaxed) {
                while let Ok(request)=command_rx.try_recv() {
                    let event=match request.action {
                        Action::Configure(mut next)=>match active.as_mut() {
                            Some(source)=>match next.validate().map_err(anyhow::Error::msg).and_then(|()|source.configure(&mut next)) {
                                Ok(())=>{
                                    log(format_args!("settings changed: {}",changes(&settings,&next)));
                                    settings=next;demod=Demodulator::new(settings.clone());audio.clear();spectrum_samples.clear();
                                    state_tx.send_replace(hello(&settings,true));
                                    let event=Event::State{id:request.id,settings:settings.clone()};
                                    let _=output.send(Arc::new(event.clone()));event
                                },
                                Err(error)=>{
                                    log(format_args!("settings rejected: {error:#}"));
                                    // Hardware writes may have partly succeeded; restore before emitting more data.
                                    if let Source::Hardware(d)=source {d.invalidate_configuration();}
                                    if let Err(rollback)=source.configure(&mut settings) {
                                        log(format_args!("could not restore previous settings, acquisition stopping: {rollback:#}"));
                                        let event=Event::Error{id:Some(request.id),message:format!("configuration failed: {error:#}; restore failed: {rollback:#}")};
                                        let _=request.reply.send(event.clone());let _=output.send(Arc::new(event));return;
                                    }
                                    Event::Error{id:Some(request.id),message:format!("{error:#}")}
                                }
                            },
                            None=>match next.validate() {
                                Ok(())=>{
                                    log(format_args!("settings stored while stopped: {}",changes(&settings,&next)));
                                    settings=next;state_tx.send_replace(hello(&settings,false));
                                    let event=Event::State{id:request.id,settings:settings.clone()};
                                    let _=output.send(Arc::new(event.clone()));event
                                },
                                Err(message)=>{log(format_args!("settings rejected: {message}"));Event::Error{id:Some(request.id),message}},
                            },
                        },
                        Action::Run(true)=>match parked.take() {
                            Some(state)=>match state.resume(&mut settings) {
                                Ok(source)=>{
                                    log(if matches!(source,Source::Hardware(_)) {"receiver started by request: USB dongle opened, streaming"} else {"receiver started by request"});
                                    log(format_args!("settings: {}",describe(&settings)));
                                    active=Some(source);demod=Demodulator::new(settings.clone());audio.clear();spectrum_samples.clear();demo_deadline=Instant::now();
                                    state_tx.send_replace(hello(&settings,true));
                                    let event=Event::Running{id:Some(request.id),running:true};
                                    let _=output.send(Arc::new(event.clone()));event
                                },
                                Err((state,error))=>{log(format_args!("start failed: {error:#}"));parked=Some(state);Event::Error{id:Some(request.id),message:format!("cannot start receiver: {error:#}")}},
                            },
                            None=>Event::Running{id:Some(request.id),running:true},
                        },
                        Action::Run(false)=>{
                            if let Some(source)=active.take() {
                                log(if matches!(source,Source::Hardware(_)) {"receiver stopped by request: USB dongle closed and idle"} else {"receiver stopped by request"});
                                parked=Some(source.suspend());
                            }
                            state_tx.send_replace(hello(&settings,false));
                            let event=Event::Running{id:Some(request.id),running:false};
                            let _=output.send(Arc::new(event.clone()));event
                        },
                    };
                    let _=request.reply.send(event);
                }
                let Some(source)=active.as_mut() else {
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                };
                let count=16384;
                let iq=match source.read(&settings,count) {
                    Ok(iq)=>iq,
                    Err(error)=>{
                        log(format_args!("receiver stopped by USB error: {error:#}"));
                        if let Some(source)=active.take() {parked=Some(source.suspend());}
                        state_tx.send_replace(hello(&settings,false));
                        let _=output.send(Arc::new(Event::Error{id:None,message:format!("receiver stopped: {error:#}")}));
                        let _=output.send(Arc::new(Event::Running{id:None,running:false}));
                        continue;
                    }
                };
                if last_dropped_check.elapsed()>=Duration::from_secs(5) {
                    let dropped=source.dropped_bytes();
                    if dropped>reported_dropped {log(format_args!("USB overflow: {} bytes dropped in the last {:.0} s (processing fell behind)",dropped-reported_dropped,last_dropped_check.elapsed().as_secs_f64()));}
                    reported_dropped=dropped;last_dropped_check=Instant::now();
                }
                audio.extend(demod.process(&iq));
                if spectrum_samples.len()<2048 {spectrum_samples.extend(iq.iter().take(2048-spectrum_samples.len()).copied());}
                if last_frame.elapsed()>=Duration::from_millis(45) && spectrum_samples.len()==2048 {
                    let event=Event::Frame{sequence,settings:settings.clone(),audio_rate:AUDIO_RATE,
                        spectrum:spectrum(&spectrum_samples,2048),audio:std::mem::take(&mut audio)};
                    let _=output.send(Arc::new(event));sequence+=1;spectrum_samples.clear();last_frame=Instant::now();
                }
                if matches!(source,Source::Demo(_)) {
                    demo_deadline+=Duration::from_secs_f64(iq.len() as f64/f64::from(settings.sample_rate));
                    let now=Instant::now();
                    if demo_deadline>now {std::thread::sleep(demo_deadline-now);} else if now.duration_since(demo_deadline)>Duration::from_millis(250) {demo_deadline=now;}
                }
            }
            worker_stop.store(true,Ordering::Relaxed);
            log("acquisition thread finished");
            let _=output.send(Arc::new(Event::Status{connected:false,message:"receiver acquisition stopped".into()}));
        })?;
        Ok(Arc::new(Self {
            commands,
            events,
            state,
            stop,
            clients: AtomicUsize::new(0),
            worker: Some(worker),
        }))
    }
    pub async fn handle(&self, command: Command) -> Event {
        match command {
            Command::Ping { id } => Event::Pong { id },
            Command::SetRunning { id, running } => {
                if self.stop.load(Ordering::Relaxed) {
                    return Event::Error {
                        id: Some(id),
                        message: "acquisition is stopped; restart receiver".into(),
                    };
                }
                let (reply, rx) = oneshot::channel();
                if self
                    .commands
                    .try_send(Request {
                        id,
                        action: Action::Run(running),
                        reply,
                    })
                    .is_err()
                {
                    return Event::Error {
                        id: Some(id),
                        message: "receiver command queue is busy".into(),
                    };
                }
                match tokio::time::timeout(Duration::from_secs(10), rx).await {
                    Ok(Ok(event)) => event,
                    _ => Event::Error {
                        id: Some(id),
                        message: "receiver did not respond".into(),
                    },
                }
            }
            Command::Configure { id, settings } => {
                if let Err(message) = settings.validate() {
                    log(format_args!("settings rejected: {message}"));
                    return Event::Error {
                        id: Some(id),
                        message,
                    };
                }
                if self.stop.load(Ordering::Relaxed) {
                    return Event::Error {
                        id: Some(id),
                        message: "acquisition is stopped; restart receiver".into(),
                    };
                }
                let (reply, rx) = oneshot::channel();
                if self
                    .commands
                    .try_send(Request {
                        id,
                        action: Action::Configure(settings),
                        reply,
                    })
                    .is_err()
                {
                    return Event::Error {
                        id: Some(id),
                        message: "receiver command queue is busy".into(),
                    };
                }
                match tokio::time::timeout(Duration::from_secs(10), rx).await {
                    Ok(Ok(event)) => event,
                    _ => Event::Error {
                        id: Some(id),
                        message: "receiver configuration did not complete".into(),
                    },
                }
            }
        }
    }
    pub async fn serve(self: Arc<Self>, listener: TcpListener) -> Result<()> {
        loop {
            let (socket, peer) = listener.accept().await?;
            let receiver = self.clone();
            tokio::spawn(async move {
                let count = receiver.clients.fetch_add(1, Ordering::Relaxed) + 1;
                log(format_args!("client {peer} connected ({count} connected)"));
                let result = receiver.clone().client(socket).await;
                let count = receiver.clients.fetch_sub(1, Ordering::Relaxed) - 1;
                match result {
                    Ok(()) => log(format_args!(
                        "client {peer} disconnected ({count} connected)"
                    )),
                    Err(e) => log(format_args!(
                        "client {peer} disconnected: {e:#} ({count} connected)"
                    )),
                }
            });
        }
    }
    async fn client(self: Arc<Self>, socket: TcpStream) -> Result<()> {
        socket.set_nodelay(true)?;
        self.serve_connection(socket).await
    }
    /// Serve the same framed protocol over any byte stream (TCP in production).
    pub async fn serve_connection<S>(self: Arc<Self>, socket: S) -> Result<()>
    where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    {
        let (mut reader, mut writer) = tokio::io::split(socket);
        let mut stream = self.events.subscribe();
        let hello = self.state.borrow().clone();
        send(&mut writer, &hello).await?;
        let (replies, mut reply_rx) = mpsc::channel(8);
        let controller = self.clone();
        let read_task = tokio::spawn(async move {
            // Keep framing reads outside select!: cancelling read_exact can lose bytes.
            while let Ok(command) = receive::<_, Command>(&mut reader).await {
                if replies
                    .send(controller.handle(command).await)
                    .await
                    .is_err()
                {
                    break;
                }
            }
        });
        let result=async {
            loop {
                let event=tokio::select! {
                    reply=reply_rx.recv()=>match reply {Some(event)=>Arc::new(event),None=>break},
                    event=stream.recv()=>match event {Ok(event)=>event,Err(broadcast::error::RecvError::Lagged(_))=>continue,Err(_)=>break},
                };
                tokio::time::timeout(Duration::from_secs(5),send(&mut writer,event.as_ref())).await.context("slow receiver client")??;
            }
            Ok::<_,anyhow::Error>(())
        }.await;
        read_task.abort();
        result
    }
    pub fn shutdown(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}
impl Drop for Receiver {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
