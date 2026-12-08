//! Versioned, length-prefixed JSON protocol shared by the receiver and web gateway.
use serde::{Deserialize, Serialize};
use std::io;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const VERSION: u32 = 1;
pub const MAX_MESSAGE: usize = 2 * 1024 * 1024;
pub const AUDIO_RATE: u32 = 48_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Wbfm,
    Fm,
    Am,
    Usb,
    Lsb,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub center_hz: u32,
    pub tune_hz: u32,
    pub sample_rate: u32,
    pub mode: Mode,
    pub bandwidth: u32,
    /// None selects tuner automatic gain; otherwise tenths of a dB.
    pub gain: Option<i32>,
    pub ppm: i32,
    pub bias_tee: bool,
    pub squelch_db: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            center_hz: 100_000_000,
            tune_hz: 100_000_000,
            sample_rate: 1_024_000,
            mode: Mode::Wbfm,
            bandwidth: 180_000,
            gain: None,
            ppm: 0,
            bias_tee: false,
            squelch_db: -100.0,
        }
    }
}

impl Settings {
    pub fn validate(&self) -> Result<(), String> {
        if !(1..=2_200_000_000).contains(&self.center_hz)
            || !(1..=2_200_000_000).contains(&self.tune_hz)
        {
            return Err(
                "frequency must be between 1 Hz and 2.2 GHz (hardware limits also apply)".into(),
            );
        }
        if !((225_001..=300_000).contains(&self.sample_rate)
            || (900_001..=3_200_000).contains(&self.sample_rate))
        {
            return Err("sample rate must be 225001–300000 or 900001–3200000 Hz".into());
        }
        if self.bandwidth < 1_000
            || self.bandwidth > 200_000
            || self.bandwidth > self.sample_rate / 2
        {
            return Err(
                "channel bandwidth must be 1000–200000 Hz and at most half the sample rate".into(),
            );
        }
        if !(-200..=200).contains(&self.ppm) || self.gain.is_some_and(|g| !(-99..=496).contains(&g))
        {
            return Err("PPM must be -200..200 and gain -99..496 tenths of a dB".into());
        }
        if !self.squelch_db.is_finite() || !(-120.0..=0.0).contains(&self.squelch_db) {
            return Err("squelch must be -120..0 dBFS".into());
        }
        Ok(())
    }

    pub fn channel_in_span(&self) -> bool {
        let offset = i64::from(self.tune_hz) - i64::from(self.center_hz);
        let (left, right) = match self.mode {
            Mode::Usb => (0, i64::from(self.bandwidth)),
            Mode::Lsb => (i64::from(self.bandwidth), 0),
            _ => (i64::from(self.bandwidth / 2), i64::from(self.bandwidth / 2)),
        };
        offset - left >= -i64::from(self.sample_rate / 2)
            && offset + right <= i64::from(self.sample_rate / 2)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Configure { id: u64, settings: Settings },
    SetRunning { id: u64, running: bool },
    Ping { id: u64 },
}

fn running_by_default() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    Hello {
        version: u32,
        source: String,
        settings: Settings,
        #[serde(default)]
        gains: Vec<i32>,
        #[serde(default = "running_by_default")]
        running: bool,
    },
    Running {
        id: Option<u64>,
        running: bool,
    },
    State {
        id: u64,
        settings: Settings,
    },
    Error {
        id: Option<u64>,
        message: String,
    },
    Frame {
        sequence: u64,
        settings: Settings,
        audio_rate: u32,
        spectrum: Vec<f32>,
        audio: Vec<i16>,
    },
    Pong {
        id: u64,
    },
    Status {
        connected: bool,
        message: String,
    },
}

pub async fn send<W: AsyncWrite + Unpin, T: Serialize>(
    writer: &mut W,
    message: &T,
) -> io::Result<()> {
    let bytes = serde_json::to_vec(message).map_err(io::Error::other)?;
    if bytes.len() > MAX_MESSAGE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "message too large",
        ));
    }
    writer.write_u32(bytes.len() as u32).await?;
    writer.write_all(&bytes).await
}

pub async fn receive<R: AsyncRead + Unpin, T: serde::de::DeserializeOwned>(
    reader: &mut R,
) -> io::Result<T> {
    let len = reader.read_u32().await? as usize;
    if len == 0 || len > MAX_MESSAGE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid message length",
        ));
    }
    let mut bytes = vec![0; len];
    reader.read_exact(&mut bytes).await?;
    serde_json::from_slice(&bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validation_rejects_bad_rates_and_allows_out_of_span_channels() {
        let mut s = Settings::default();
        assert!(s.validate().is_ok());
        assert!(s.channel_in_span());
        s.sample_rate = 400_000;
        assert!(s.validate().is_err());
        s.sample_rate = 1_024_000;
        s.tune_hz += 500_000;
        assert!(s.validate().is_ok());
        assert!(!s.channel_in_span());
        s.tune_hz = s.center_hz;
        s.ppm = i32::MIN;
        assert!(s.validate().is_err());
    }
    #[tokio::test]
    async fn framing_round_trip_and_length_limit() {
        let (mut a, mut b) = tokio::io::duplex(4096);
        send(&mut a, &Command::Ping { id: 7 }).await.unwrap();
        assert!(matches!(
            receive::<_, Command>(&mut b).await.unwrap(),
            Command::Ping { id: 7 }
        ));
        send(
            &mut a,
            &Command::SetRunning {
                id: 8,
                running: false,
            },
        )
        .await
        .unwrap();
        assert!(matches!(
            receive::<_, Command>(&mut b).await.unwrap(),
            Command::SetRunning {
                id: 8,
                running: false
            }
        ));
        let old: Event = serde_json::from_str(
            r#"{"type":"hello","version":1,"source":"x","settings":{"center_hz":100000000,"tune_hz":100000000,"sample_rate":1024000,"mode":"wbfm","bandwidth":180000,"gain":null,"ppm":0,"bias_tee":false,"squelch_db":-100.0}}"#,
        )
        .unwrap();
        assert!(matches!(old, Event::Hello { running: true, .. }));
        a.write_u32((MAX_MESSAGE + 1) as u32).await.unwrap();
        assert!(receive::<_, Command>(&mut b).await.is_err());
    }
}
