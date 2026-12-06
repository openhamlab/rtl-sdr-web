use crate::Gateway;
use axum::{
    body::{Body, Bytes},
    extract::{Path, RawQuery, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
};
use mp3lame_encoder::{max_required_buffer_size, Bitrate, Builder, Encoder, MonoPcm, Quality};
use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tokio::sync::{broadcast, watch};

pub(crate) const PREROLL: Duration = Duration::from_millis(4000);
const MP3_PREROLL: Duration = Duration::from_millis(3000);
const SEGMENT_SECONDS: u32 = 1;
const PLAYLIST_SEGMENTS: usize = 6;
const KEPT_SEGMENTS: usize = 20;

pub(crate) struct AudioChunk {
    pub at: Instant,
    pub rate: u32,
    pub samples: Vec<i16>,
}

struct Mp3Encoder {
    rate: u32,
    encoder: Option<Encoder>,
}
impl Mp3Encoder {
    fn encode(&mut self, rate: u32, samples: &[i16]) -> Option<Vec<u8>> {
        if self.encoder.is_none() || rate != self.rate {
            let mut builder = Builder::new()?;
            builder.set_num_channels(1).ok()?;
            builder.set_sample_rate(rate).ok()?;
            builder.set_brate(Bitrate::Kbps96).ok()?;
            builder.set_quality(Quality::Good).ok()?;
            builder.set_to_write_vbr_tag(false).ok()?;
            self.encoder = Some(builder.build().ok()?);
            self.rate = rate;
        }
        let mut output = Vec::with_capacity(max_required_buffer_size(samples.len()));
        self.encoder
            .as_mut()?
            .encode_to_vec(MonoPcm(samples), &mut output)
            .ok()?;
        Some(output)
    }
}

struct AudioSource {
    audio: broadcast::Receiver<Arc<AudioChunk>>,
    shutdown: watch::Receiver<bool>,
    rate: u32,
}
impl AudioSource {
    fn open(gateway: &Gateway, length: Duration, pad: bool) -> (Self, Vec<i16>) {
        let (audio, recent) = {
            let recent = gateway.recent.lock().unwrap();
            let fresh: Vec<_> = recent
                .iter()
                .filter(|c| c.at.elapsed() <= length)
                .cloned()
                .collect();
            (gateway.audio.subscribe(), fresh)
        };
        let rate = recent.last().map_or(48000, |c| c.rate);
        let mut preroll = Vec::new();
        for chunk in recent.iter().filter(|c| c.rate == rate) {
            preroll.extend_from_slice(&chunk.samples);
        }
        let target = if pad {
            (rate as u128 * length.as_millis() / 1000) as usize
        } else {
            0
        };
        preroll.splice(0..0, std::iter::repeat_n(0, target.saturating_sub(preroll.len())));
        let source = Self {
            audio,
            shutdown: gateway.shutdown.subscribe(),
            rate,
        };
        (source, preroll)
    }
    async fn next(&mut self) -> Option<Arc<AudioChunk>> {
        loop {
            let next = tokio::select! {
                _ = self.shutdown.wait_for(|stop| *stop) => return None,
                next = tokio::time::timeout(Duration::from_millis(250), self.audio.recv()) => next,
            };
            return match next {
                Ok(Ok(chunk)) => {
                    self.rate = chunk.rate;
                    Some(chunk)
                }
                Ok(Err(broadcast::error::RecvError::Lagged(_))) => continue,
                Ok(Err(broadcast::error::RecvError::Closed)) => None,
                Err(_) => Some(Arc::new(AudioChunk {
                    at: Instant::now(),
                    rate: self.rate,
                    samples: vec![0; self.rate as usize / 4],
                })),
            };
        }
    }
}

pub(crate) async fn mp3_stream(
    State(gateway): State<Arc<Gateway>>,
    RawQuery(query): RawQuery,
) -> Response {
    let retune = query.is_some_and(|q| q.split('&').any(|p| p == "retune"));
    let (source, preroll) = AudioSource::open(&gateway, MP3_PREROLL, !retune);
    let encoder = Mp3Encoder {
        rate: source.rate,
        encoder: None,
    };
    let body = futures_util::stream::unfold(
        (source, encoder, Some(preroll)),
        |(mut source, mut encoder, mut preroll)| async move {
            if let Some(samples) = preroll.take() {
                let bytes = encoder.encode(source.rate, &samples)?;
                return Some((Ok::<_, std::convert::Infallible>(bytes), (source, encoder, preroll)));
            }
            loop {
                let chunk = source.next().await?;
                let bytes = encoder.encode(chunk.rate, &chunk.samples)?;
                if !bytes.is_empty() {
                    return Some((Ok(bytes), (source, encoder, preroll)));
                }
            }
        },
    );
    ([(header::CONTENT_TYPE, "audio/mpeg")], Body::from_stream(body)).into_response()
}

struct Segment {
    sequence: u64,
    duration: f64,
    data: Bytes,
}
#[derive(Default)]
pub(crate) struct Hls {
    segments: Mutex<VecDeque<Segment>>,
    epoch: AtomicU64,
}
impl Hls {
    pub(crate) fn reset(&self) {
        self.segments.lock().unwrap().clear();
        self.epoch.fetch_add(1, Ordering::Relaxed);
    }
    fn push(&self, segment: Segment) {
        let mut segments = self.segments.lock().unwrap();
        segments.push_back(segment);
        while segments.len() > KEPT_SEGMENTS {
            segments.pop_front();
        }
    }
    fn playlist(&self) -> String {
        let segments = self.segments.lock().unwrap();
        let live: Vec<_> = segments
            .iter()
            .skip(segments.len().saturating_sub(PLAYLIST_SEGMENTS))
            .collect();
        let target = live
            .iter()
            .map(|s| s.duration.round() as u64)
            .max()
            .unwrap_or(1)
            .max(1);
        let mut text = format!(
            "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:{target}\n#EXT-X-MEDIA-SEQUENCE:{}\n",
            live.first().map_or(0, |s| s.sequence)
        );
        for segment in live {
            text += &format!("#EXTINF:{:.3},\nlive/{}.mp3\n", segment.duration, segment.sequence);
        }
        text
    }
}

struct Segmenter {
    encoder: Mp3Encoder,
    pending: Vec<u8>,
    current: Vec<u8>,
    current_samples: u32,
    start_sample: u64,
    sequence: u64,
    epoch: u64,
}
impl Segmenter {
    fn push(&mut self, rate: u32, samples: &[i16], hls: &Hls) -> Option<()> {
        let epoch = hls.epoch.load(Ordering::Relaxed);
        if epoch != self.epoch {
            self.epoch = epoch;
            self.start_sample += self.current_samples as u64;
            self.current_samples = 0;
            self.current.clear();
            self.pending.clear();
        }
        let bytes = self.encoder.encode(rate, samples)?;
        self.pending.extend_from_slice(&bytes);
        let mut offset = 0;
        while self.pending.len() - offset >= 4 {
            let Some((length, frame_samples, frame_rate)) = frame_header(&self.pending[offset..]) else {
                offset += 1;
                continue;
            };
            if offset + length > self.pending.len() {
                break;
            }
            self.current
                .extend_from_slice(&self.pending[offset..offset + length]);
            offset += length;
            self.current_samples += frame_samples;
            if self.current_samples >= frame_rate * SEGMENT_SECONDS {
                self.cut(frame_rate, hls);
            }
        }
        self.pending.drain(..offset);
        Some(())
    }
    fn cut(&mut self, rate: u32, hls: &Hls) {
        let pts = (self.start_sample * 90_000 / rate as u64) & ((1 << 33) - 1);
        let mut data = timestamp_tag(pts);
        data.append(&mut self.current);
        hls.push(Segment {
            sequence: self.sequence,
            duration: self.current_samples as f64 / rate as f64,
            data: data.into(),
        });
        self.start_sample += self.current_samples as u64;
        self.current_samples = 0;
        self.sequence += 1;
    }
}

fn frame_header(bytes: &[u8]) -> Option<(usize, u32, u32)> {
    if bytes.len() < 4 || bytes[0] != 0xff || bytes[1] & 0xe0 != 0xe0 || (bytes[1] >> 1) & 3 != 1 {
        return None;
    }
    let version = (bytes[1] >> 3) & 3;
    let bitrate_index = (bytes[2] >> 4) as usize;
    let rate_index = ((bytes[2] >> 2) & 3) as usize;
    if version == 1 || bitrate_index == 0 || bitrate_index == 15 || rate_index == 3 {
        return None;
    }
    let padding = ((bytes[2] >> 1) & 1) as usize;
    const MPEG1: [u32; 15] = [0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320];
    const MPEG2: [u32; 15] = [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];
    let rate = match version {
        3 => [44100, 48000, 32000][rate_index],
        2 => [22050, 24000, 16000][rate_index],
        _ => [11025, 12000, 8000][rate_index],
    };
    let (bitrate, samples) = if version == 3 {
        (MPEG1[bitrate_index], 1152)
    } else {
        (MPEG2[bitrate_index], 576)
    };
    let length = (samples / 8 * bitrate * 1000 / rate) as usize + padding;
    Some((length, samples, rate))
}

fn timestamp_tag(pts: u64) -> Vec<u8> {
    let owner = b"com.apple.streaming.transportStreamTimestamp\0";
    let frame = owner.len() + 8;
    let syncsafe = |n: usize| [(n >> 21) as u8 & 0x7f, (n >> 14) as u8 & 0x7f, (n >> 7) as u8 & 0x7f, n as u8 & 0x7f];
    let mut tag = b"ID3\x04\x00\x00".to_vec();
    tag.extend_from_slice(&syncsafe(frame + 10));
    tag.extend_from_slice(b"PRIV");
    tag.extend_from_slice(&syncsafe(frame));
    tag.extend_from_slice(&[0, 0]);
    tag.extend_from_slice(owner);
    tag.extend_from_slice(&pts.to_be_bytes());
    tag
}

fn hls(gateway: &Arc<Gateway>) -> Arc<Hls> {
    gateway
        .hls
        .get_or_init(|| {
            let hls = Arc::new(Hls::default());
            let (mut source, preroll) = AudioSource::open(gateway, PREROLL, true);
            let mut segmenter = Segmenter {
                encoder: Mp3Encoder {
                    rate: source.rate,
                    encoder: None,
                },
                pending: Vec::new(),
                current: Vec::new(),
                current_samples: 0,
                start_sample: 0,
                sequence: 0,
                epoch: 0,
            };
            segmenter.push(source.rate, &preroll, &hls);
            let state = hls.clone();
            tokio::spawn(async move {
                while let Some(chunk) = source.next().await {
                    if segmenter.push(chunk.rate, &chunk.samples, &state).is_none() {
                        break;
                    }
                }
            });
            hls
        })
        .clone()
}

pub(crate) async fn hls_playlist(State(gateway): State<Arc<Gateway>>) -> Response {
    let playlist = hls(&gateway).playlist();
    ([(header::CONTENT_TYPE, "application/vnd.apple.mpegurl")], playlist).into_response()
}

pub(crate) async fn hls_segment(
    State(gateway): State<Arc<Gateway>>,
    Path(name): Path<String>,
) -> Response {
    let hls = hls(&gateway);
    let segments = hls.segments.lock().unwrap();
    let segment = name
        .strip_suffix(".mp3")
        .and_then(|n| n.parse::<u64>().ok())
        .and_then(|n| segments.iter().find(|s| s.sequence == n));
    match segment {
        Some(segment) => ([(header::CONTENT_TYPE, "audio/mpeg")], segment.data.clone()).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}
