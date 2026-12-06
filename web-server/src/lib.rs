//! HTTP/WebSocket gateway. This package has no USB or radio-driver dependency.
use axum::{
    extract::{
        ws::{Message, WebSocket},
        State, WebSocketUpgrade,
    },
    http::{header, HeaderMap, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::get,
    Json, Router,
};
use futures_util::{SinkExt, StreamExt};
use rtl_sdr_protocol::{receive, send, Command, Event};
use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, OnceLock,
    },
    time::{Duration, Instant},
};
use tokio::{
    net::TcpStream,
    sync::{broadcast, mpsc, watch, RwLock},
};

mod audio;
mod config;
use audio::{AudioChunk, PREROLL};
pub use config::{Preset, Store};

pub struct Gateway {
    commands: mpsc::Sender<Command>,
    events: broadcast::Sender<Arc<String>>,
    audio: broadcast::Sender<Arc<AudioChunk>>,
    recent: Mutex<VecDeque<Arc<AudioChunk>>>,
    shutdown: watch::Sender<bool>,
    hls: OnceLock<Arc<audio::Hls>>,
    store: Store,
    initial: RwLock<Option<Event>>,
    connected: AtomicBool,
}
impl Gateway {
    pub fn subscribe(&self) -> broadcast::Receiver<Arc<String>> {
        self.events.subscribe()
    }
    pub fn shutdown(&self) {
        self.shutdown.send_replace(true);
    }
    pub fn send_command(&self, command: Command) -> Result<(), String> {
        if let Command::Configure { settings, .. } = &command {
            settings.validate()?;
        }
        if !self.connected.load(Ordering::Relaxed) {
            return Err("Receiver is disconnected".into());
        }
        self.commands
            .try_send(command)
            .map_err(|_| "Receiver command queue is busy".into())
    }
    fn new(store: Store) -> (Arc<Self>, mpsc::Receiver<Command>) {
        let (commands, rx) = mpsc::channel(32);
        let (events, _) = broadcast::channel(12);
        let (audio, _) = broadcast::channel(32);
        let gateway = Arc::new(Self {
            commands,
            events,
            audio,
            recent: Mutex::new(VecDeque::new()),
            shutdown: watch::Sender::new(false),
            hls: OnceLock::new(),
            store,
            initial: RwLock::new(None),
            connected: AtomicBool::new(false),
        });
        (gateway, rx)
    }
    pub fn start(receiver: String) -> (Arc<Self>, tokio::task::JoinHandle<()>) {
        Self::start_with_store(receiver, Store::memory())
    }
    pub fn start_with_store(
        receiver: String,
        store: Store,
    ) -> (Arc<Self>, tokio::task::JoinHandle<()>) {
        let (gateway, rx) = Self::new(store);
        let state = gateway.clone();
        let task = tokio::spawn(async move {
            state.bridge(receiver, rx).await;
        });
        (gateway, task)
    }
    /// Alternate transport entry point for embedding and socket-independent tests.
    pub fn from_stream<S>(stream: S) -> (Arc<Self>, tokio::task::JoinHandle<()>)
    where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    {
        let (gateway, mut commands) = Self::new(Store::memory());
        let state = gateway.clone();
        let task = tokio::spawn(async move {
            state.forward(stream, &mut commands).await;
            state.connected.store(false, Ordering::Relaxed);
        });
        (gateway, task)
    }
    pub fn store(&self) -> &Store {
        &self.store
    }
    async fn emit(&self, event: &Event) {
        match event {
            Event::Hello { .. } => *self.initial.write().await = Some(event.clone()),
            Event::State { settings, .. } => {
                if let Some(Event::Hello {
                    settings: current, ..
                }) = &mut *self.initial.write().await
                {
                    if (current.tune_hz, current.center_hz, current.mode)
                        != (settings.tune_hz, settings.center_hz, settings.mode)
                    {
                        self.recent.lock().unwrap().clear();
                        if let Some(hls) = self.hls.get() {
                            hls.reset();
                        }
                    }
                    *current = settings.clone();
                }
            }
            Event::Running { running, .. } => {
                if let Some(Event::Hello {
                    running: current, ..
                }) = &mut *self.initial.write().await
                {
                    *current = *running;
                }
            }
            Event::Status {
                connected: false, ..
            } => *self.initial.write().await = None,
            Event::Frame {
                audio_rate, audio, ..
            } if !audio.is_empty() => {
                let chunk = Arc::new(AudioChunk {
                    at: Instant::now(),
                    rate: *audio_rate,
                    samples: audio.clone(),
                });
                let mut recent = self.recent.lock().unwrap();
                recent.push_back(chunk.clone());
                while recent.front().is_some_and(|c| c.at.elapsed() > PREROLL) {
                    recent.pop_front();
                }
                let _ = self.audio.send(chunk);
            }
            _ => {}
        }
        if let Ok(json) = serde_json::to_string(event) {
            let _ = self.events.send(Arc::new(json));
        }
    }
    async fn bridge(&self, address: String, mut commands: mpsc::Receiver<Command>) {
        loop {
            self.connected.store(false, Ordering::Relaxed);
            *self.initial.write().await = None;
            self.emit(&Event::Status {
                connected: false,
                message: format!("Connecting to receiver at {address}"),
            })
            .await;
            let socket =
                match tokio::time::timeout(Duration::from_secs(2), TcpStream::connect(&address))
                    .await
                {
                    Ok(Ok(socket)) => socket,
                    _ => {
                        tokio::time::sleep(Duration::from_secs(1)).await;
                        continue;
                    }
                };
            let _ = socket.set_nodelay(true);
            self.forward(socket, &mut commands).await;
            self.connected.store(false, Ordering::Relaxed);
            self.emit(&Event::Status {
                connected: false,
                message: "Receiver disconnected; reconnecting…".into(),
            })
            .await;
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
    async fn forward<S>(&self, socket: S, commands: &mut mpsc::Receiver<Command>)
    where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    {
        let (mut reader, mut writer) = tokio::io::split(socket);
        let (incoming, mut events) = mpsc::channel(8);
        let read_task = tokio::spawn(async move {
            while let Ok(event) = receive::<_, Event>(&mut reader).await {
                if incoming.send(event).await.is_err() {
                    break;
                }
            }
        });
        // No queued command from a previous connection is replayed to hardware.
        while commands.try_recv().is_ok() {}
        loop {
            tokio::select! {
                command=commands.recv()=>{
                    let Some(command)=command else {read_task.abort();return;};
                    match tokio::time::timeout(Duration::from_secs(3),send(&mut writer,&command)).await {
                        Ok(Ok(()))=>{}, _=>break,
                    }
                },
                event=events.recv()=>{
                    let Some(event)=event else {break;};
                    if let Event::Hello{version,..}=&event {
                        if *version!=rtl_sdr_protocol::VERSION {
                            self.emit(&Event::Error{id:None,message:"receiver protocol version mismatch".into()}).await;break;
                        }
                        self.connected.store(true,Ordering::Relaxed);
                    }
                    if let Event::Status{connected:false,..}=&event {self.connected.store(false,Ordering::Relaxed);}
                    self.emit(&event).await;
                }
            }
        }
        read_task.abort();
    }
}

pub fn app(gateway: Arc<Gateway>) -> Router {
    Router::new().route("/",get(||async {Html(include_str!("../web/index.html"))}))
        .route("/app.js",get(||async {asset("text/javascript; charset=utf-8",include_str!("../web/app.js"))}))
        .route("/style.css",get(||async {asset("text/css; charset=utf-8",include_str!("../web/style.css"))}))
        .route("/audio-worklet.js",get(||async {asset("text/javascript; charset=utf-8",include_str!("../web/audio-worklet.js"))}))
        .route("/fonts/dseg7.woff2",get(||async {([(header::CONTENT_TYPE,"font/woff2")],include_bytes!("../web/fonts/DSEG7Classic-Regular.woff2").as_slice())}))
        .route("/images/logo.svg",get(||async {asset("image/svg+xml",include_str!("../web/images/logo.svg"))}))
        .route("/audio.mp3",get(audio::mp3_stream)).route("/live.m3u8",get(audio::hls_playlist)).route("/live/{segment}",get(audio::hls_segment)).route("/presets",get(config::list_presets).post(config::save_preset)).route("/presets/{name}",axum::routing::put(config::update_preset).delete(config::delete_preset)).route("/health",get(health)).route("/ws",get(upgrade)).with_state(gateway)
        .layer(axum::middleware::map_response(|mut response:Response|async move {
            let headers=response.headers_mut();
            headers.insert(header::X_CONTENT_TYPE_OPTIONS,"nosniff".parse().unwrap());
            headers.insert(header::CACHE_CONTROL,"no-store".parse().unwrap());
            headers.insert(header::CONTENT_SECURITY_POLICY,"default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; connect-src 'self'; worker-src 'self'; frame-ancestors 'none'".parse().unwrap());
            response
        }))
}
fn asset(kind: &'static str, body: &'static str) -> impl IntoResponse {
    ([(header::CONTENT_TYPE, kind)], body)
}
async fn health(State(gateway): State<Arc<Gateway>>) -> Json<serde_json::Value> {
    Json(
        serde_json::json!({"service":"rtl-sdr-web","receiver_connected":gateway.connected.load(Ordering::Relaxed),"protocol":rtl_sdr_protocol::VERSION}),
    )
}
fn same_origin(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(header::ORIGIN) else {
        return true;
    };
    let (Ok(origin), Some(host)) = (
        origin.to_str(),
        headers.get(header::HOST).and_then(|v| v.to_str().ok()),
    ) else {
        return false;
    };
    let authority = origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"));
    authority.is_some_and(|value| value.eq_ignore_ascii_case(host))
}
async fn upgrade(
    State(state): State<Arc<Gateway>>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if !same_origin(&headers) {
        return (
            StatusCode::FORBIDDEN,
            "WebSocket origin must match this server",
        )
            .into_response();
    }
    ws.max_message_size(64 * 1024)
        .max_frame_size(64 * 1024)
        .on_upgrade(move |socket| browser(socket, state))
}
const KEEPALIVE: Duration = Duration::from_secs(20);
async fn browser(socket: WebSocket, state: Arc<Gateway>) {
    let (mut writer, mut reader) = socket.split();
    let mut events = state.events.subscribe();
    let initial = state
        .initial
        .read()
        .await
        .clone()
        .unwrap_or_else(|| Event::Status {
            connected: false,
            message: "Waiting for receiver…".into(),
        });
    if writer
        .send(Message::Text(
            serde_json::to_string(&initial).unwrap().into(),
        ))
        .await
        .is_err()
    {
        return;
    }
    let (responses, mut response_rx) = mpsc::channel::<String>(8);
    let controller = state.clone();
    let read_task = tokio::spawn(async move {
        let mut last = std::time::Instant::now();
        let mut requests = 0;
        while let Some(Ok(message)) = reader.next().await {
            let Message::Text(text) = message else {
                continue;
            };
            if last.elapsed() > Duration::from_secs(1) {
                last = std::time::Instant::now();
                requests = 0;
            }
            requests += 1;
            let error = if requests > 30 {
                Some("Too many tuning commands; wait a moment".into())
            } else {
                match serde_json::from_str::<Command>(&text) {
                    Ok(command) => controller.send_command(command).err(),
                    Err(error) => Some(format!("Invalid command: {error}")),
                }
            };
            if let Some(message) = error {
                let json = serde_json::to_string(&Event::Error { id: None, message }).unwrap();
                if responses.send(json).await.is_err() {
                    break;
                }
            }
        }
    });
    let mut keepalive =
        tokio::time::interval_at(tokio::time::Instant::now() + KEEPALIVE, KEEPALIVE);
    loop {
        let message = tokio::select! {
            event=events.recv()=>match event {
                Ok(json)=>Message::Text((*json).clone().into()),
                Err(broadcast::error::RecvError::Lagged(_))=>{
                    // Drop stale audio with old spectra; the browser keeps a short jitter buffer.
                    continue;
                },
                Err(_)=>break,
            },
            response=response_rx.recv()=>match response {Some(json)=>Message::Text(json.into()),None=>break},
            _=keepalive.tick()=>Message::Ping(Default::default()),
        };
        if !matches!(
            tokio::time::timeout(Duration::from_secs(2), writer.send(message)).await,
            Ok(Ok(()))
        ) {
            break;
        }
    }
    read_task.abort();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_cross_origin_control() {
        let mut h = HeaderMap::new();
        h.insert(header::HOST, "127.0.0.1:8080".parse().unwrap());
        h.insert(header::ORIGIN, "https://evil.example".parse().unwrap());
        assert!(!same_origin(&h));
        h.insert(header::ORIGIN, "http://127.0.0.1:8080".parse().unwrap());
        assert!(same_origin(&h));
        h.insert(header::ORIGIN, "null".parse().unwrap());
        assert!(!same_origin(&h));
    }
    #[tokio::test]
    async fn a_new_browser_receives_hello_with_current_settings_after_another_browser_retunes() {
        let (gateway, _) = Gateway::new(Store::memory());
        let mut settings = rtl_sdr_protocol::Settings::default();
        gateway
            .emit(&Event::Hello {
                version: 1,
                source: "test receiver".into(),
                gains: vec![],
                settings: settings.clone(),
                running: true,
            })
            .await;
        settings.tune_hz += 100000;
        gateway
            .emit(&Event::State {
                id: 5,
                settings: settings.clone(),
            })
            .await;
        assert!(
            matches!(&*gateway.initial.read().await,Some(Event::Hello{settings:current,..}) if *current==settings)
        );
        gateway
            .emit(&Event::Running {
                id: None,
                running: false,
            })
            .await;
        assert!(matches!(
            &*gateway.initial.read().await,
            Some(Event::Hello { running: false, .. })
        ));
        gateway
            .emit(&Event::Status {
                connected: false,
                message: "lost".into(),
            })
            .await;
        assert!(gateway.initial.read().await.is_none());
    }
    #[tokio::test]
    async fn http_assets_and_health_are_served_without_a_tcp_listener() {
        use tower::ServiceExt;
        let (a, _b) = tokio::io::duplex(4096);
        let (gateway, task) = Gateway::from_stream(a);
        for (path, kind) in [
            ("/", "text/html"),
            ("/app.js", "text/javascript"),
            ("/style.css", "text/css"),
            ("/images/logo.svg", "image/svg+xml"),
            ("/health", "application/json"),
        ] {
            let response = app(gateway.clone())
                .oneshot(
                    axum::http::Request::builder()
                        .uri(path)
                        .body(axum::body::Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            assert!(response.headers()[header::CONTENT_TYPE]
                .to_str()
                .unwrap()
                .starts_with(kind));
            assert!(response
                .headers()
                .contains_key(header::CONTENT_SECURITY_POLICY));
            assert!(!axum::body::to_bytes(response.into_body(), 100_000)
                .await
                .unwrap()
                .is_empty());
        }
        task.abort();
    }
    #[tokio::test]
    async fn framed_gateway_relays_commands_and_audio_without_network_sockets() {
        let (gateway_side, mut receiver) = tokio::io::duplex(1 << 20);
        let (gateway, task) = Gateway::from_stream(gateway_side);
        let mut browser = gateway.events.subscribe();
        let settings = rtl_sdr_protocol::Settings::default();
        send(
            &mut receiver,
            &Event::Hello {
                version: 1,
                source: "test".into(),
                gains: vec![],
                settings: settings.clone(),
                running: true,
            },
        )
        .await
        .unwrap();
        let hello = tokio::time::timeout(Duration::from_secs(2), browser.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            serde_json::from_str::<Event>(&hello).unwrap(),
            Event::Hello { version: 1, .. }
        ));
        gateway
            .commands
            .send(Command::Ping { id: 99 })
            .await
            .unwrap();
        assert!(matches!(
            receive::<_, Command>(&mut receiver).await.unwrap(),
            Command::Ping { id: 99 }
        ));
        send(
            &mut receiver,
            &Event::Frame {
                sequence: 1,
                settings,
                audio_rate: 48000,
                spectrum: vec![-30.; 2048],
                audio: vec![5000; 2400],
            },
        )
        .await
        .unwrap();
        let json = tokio::time::timeout(Duration::from_secs(2), browser.recv())
            .await
            .unwrap()
            .unwrap();
        let Event::Frame {
            audio, spectrum, ..
        } = serde_json::from_str::<Event>(&json).unwrap()
        else {
            panic!("expected frame")
        };
        assert_eq!(audio.len(), 2400);
        assert_eq!(audio[0], 5000);
        assert_eq!(spectrum.len(), 2048);
        task.abort();
    }
    #[tokio::test]
    async fn hls_playlist_is_ready_immediately_with_timestamped_mp3_segments() {
        use tower::ServiceExt;
        let (gateway, _) = Gateway::new(Store::memory());
        let get = |uri: String| {
            app(gateway.clone()).oneshot(
                axum::http::Request::builder()
                    .uri(uri)
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
        };
        let response = get("/live.m3u8".into()).await.unwrap();
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "application/vnd.apple.mpegurl"
        );
        let playlist = String::from_utf8(
            axum::body::to_bytes(response.into_body(), 10_000)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        let segments: Vec<_> = playlist.lines().filter(|l| l.starts_with("live/")).collect();
        assert!(segments.len() >= 3, "{playlist}");
        let response = get(format!("/{}", segments[1])).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let data = axum::body::to_bytes(response.into_body(), 100_000)
            .await
            .unwrap();
        assert_eq!(&data[..3], b"ID3");
        assert_eq!(&data[20..64], b"com.apple.streaming.transportStreamTimestamp");
        let pts = u64::from_be_bytes(data[65..73].try_into().unwrap());
        assert_eq!(pts, 42 * 1152 * 90_000 / 48_000);
        assert_eq!(data[73], 0xff);
        assert_eq!(data[74] & 0xe0, 0xe0);
        let missing = get("/live/999999.mp3".into()).await.unwrap();
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    }
    fn temporary_config(name: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir()
            .join(format!("rtl-sdr-web-test-{}-{name}", std::process::id()))
            .join("web.json");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        path
    }
    async fn request(
        gateway: &Arc<Gateway>,
        method: &str,
        uri: &str,
        body: Option<serde_json::Value>,
    ) -> (StatusCode, String) {
        use tower::ServiceExt;
        let mut builder = axum::http::Request::builder()
            .method(method)
            .uri(uri)
            .header(header::HOST, "127.0.0.1:8090");
        if body.is_some() {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
        }
        let body = body.map_or_else(axum::body::Body::empty, |b| b.to_string().into());
        let response = app(gateway.clone())
            .oneshot(builder.body(body).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 100_000)
            .await
            .unwrap();
        (status, String::from_utf8(bytes.to_vec()).unwrap())
    }
    #[tokio::test]
    async fn presets_are_created_replaced_deleted_and_persisted() {
        let path = temporary_config("presets");
        let (gateway, _) = Gateway::new(Store::open(path.clone()).unwrap());
        let mut events = gateway.subscribe();
        let preset = |name: &str, tune_hz: u32| {
            serde_json::json!({"name":name,"tune_hz":tune_hz,"sample_rate":1024000,"mode":"wbfm","bandwidth":180000,"gain":null,"squelch_db":-100.0})
        };
        let (status, body) = request(&gateway, "POST", "/presets", Some(preset("  Classic FM ", 100_800_000))).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(events.recv().await.unwrap().contains("\"type\":\"presets\""));
        request(&gateway, "POST", "/presets", Some(preset("News", 93_900_000))).await;
        let (_, body) = request(&gateway, "POST", "/presets", Some(preset("Classic FM", 101_000_000))).await;
        let list: Vec<Preset> = serde_json::from_str(&body).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!((list[0].name.as_str(), list[0].tune_hz), ("Classic FM", 101_000_000));
        let mut invalid = preset("Too wide", 100_000_000);
        invalid["bandwidth"] = 900_000.into();
        assert_eq!(request(&gateway, "POST", "/presets", Some(invalid)).await.0, StatusCode::BAD_REQUEST);
        assert_eq!(request(&gateway, "POST", "/presets", Some(preset(" ", 100_000_000))).await.0, StatusCode::BAD_REQUEST);
        assert_eq!(request(&gateway, "PUT", "/presets/News", Some(preset("Classic FM", 93_900_000))).await.0, StatusCode::BAD_REQUEST);
        assert_eq!(request(&gateway, "PUT", "/presets/Missing", Some(preset("Other", 93_900_000))).await.0, StatusCode::NOT_FOUND);
        let (status, body) = request(&gateway, "PUT", "/presets/News", Some(preset("Talk", 93_900_000))).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let list: Vec<Preset> = serde_json::from_str(&body).unwrap();
        assert_eq!(list.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Classic FM", "Talk"]);
        request(&gateway, "PUT", "/presets/Talk", Some(preset("News", 93_900_000))).await;
        assert_eq!(request(&gateway, "DELETE", "/presets/Missing", None).await.0, StatusCode::NOT_FOUND);
        let (status, body) = request(&gateway, "DELETE", "/presets/Classic%20FM", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(serde_json::from_str::<Vec<Preset>>(&body).unwrap()[0].name, "News");
        let reopened = Store::open(path.clone()).unwrap();
        assert_eq!(reopened.presets().await.len(), 1);
        assert_eq!(request(&gateway, "GET", "/presets", None).await.1, serde_json::to_string(&reopened.presets().await).unwrap());
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
    #[tokio::test]
    async fn preset_changes_require_same_origin() {
        use tower::ServiceExt;
        let (gateway, _) = Gateway::new(Store::memory());
        let response = app(gateway.clone())
            .oneshot(
                axum::http::Request::builder()
                    .method("DELETE")
                    .uri("/presets/x")
                    .header(header::HOST, "127.0.0.1:8090")
                    .header(header::ORIGIN, "https://evil.example")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }
    #[tokio::test]
    async fn shutdown_ends_open_mp3_streams() {
        use tower::ServiceExt;
        let (gateway, _) = Gateway::new(Store::memory());
        let response = app(gateway.clone())
            .oneshot(
                axum::http::Request::builder()
                    .uri("/audio.mp3")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let mut body = response.into_body().into_data_stream();
        body.next().await.unwrap().unwrap();
        gateway.shutdown();
        let end = tokio::time::timeout(Duration::from_millis(200), body.next())
            .await
            .unwrap();
        assert!(end.is_none());
    }
    #[tokio::test]
    async fn mp3_stream_starts_with_a_preroll_burst_then_encodes_receiver_audio() {
        use tower::ServiceExt;
        let (gateway_side, mut receiver) = tokio::io::duplex(1 << 20);
        let (gateway, task) = Gateway::from_stream(gateway_side);
        let response = app(gateway.clone())
            .oneshot(
                axum::http::Request::builder()
                    .uri("/audio.mp3")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.headers()[header::CONTENT_TYPE], "audio/mpeg");
        for sequence in 0..10 {
            send(
                &mut receiver,
                &Event::Frame {
                    sequence,
                    settings: rtl_sdr_protocol::Settings::default(),
                    audio_rate: 48000,
                    spectrum: vec![],
                    audio: vec![5000; 2400],
                },
            )
            .await
            .unwrap();
        }
        let mut body = response.into_body().into_data_stream();
        let preroll = tokio::time::timeout(Duration::from_millis(200), body.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(preroll.len() > 30_000);
        let mut mp3 = preroll.to_vec();
        while mp3.len() < preroll.len() + 4096 {
            let chunk = tokio::time::timeout(Duration::from_secs(3), body.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            mp3.extend_from_slice(&chunk);
        }
        assert_eq!(mp3[0], 0xff);
        assert_eq!(mp3[1] & 0xe0, 0xe0);
        task.abort();
    }
}
