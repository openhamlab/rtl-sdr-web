use crate::{same_origin, Gateway};
use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use rtl_sdr_protocol::{Mode, Settings};
use serde::{Deserialize, Serialize};
use std::{io, path::PathBuf, sync::Arc};
use tokio::sync::Mutex;

const MAX_PRESETS: usize = 500;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Preset {
    pub name: String,
    pub tune_hz: u32,
    pub sample_rate: u32,
    pub mode: Mode,
    pub bandwidth: u32,
    pub gain: Option<i32>,
    pub squelch_db: f32,
}
impl Preset {
    fn validate(&mut self) -> Result<(), String> {
        self.name = self.name.trim().to_owned();
        if self.name.is_empty() || self.name.chars().count() > 40 {
            return Err("preset name must be 1–40 characters".into());
        }
        Settings {
            center_hz: self.tune_hz,
            tune_hz: self.tune_hz,
            sample_rate: self.sample_rate,
            mode: self.mode,
            bandwidth: self.bandwidth,
            gain: self.gain,
            ppm: 0,
            bias_tee: false,
            squelch_db: self.squelch_db,
        }
        .validate()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub presets: Vec<Preset>,
}

pub enum PresetError {
    Invalid(String),
    NotFound,
    Io(io::Error),
}

pub struct Store {
    path: Option<PathBuf>,
    config: Mutex<Config>,
}
impl Store {
    pub fn memory() -> Self {
        Self {
            path: None,
            config: Mutex::new(Config::default()),
        }
    }
    pub fn open(path: PathBuf) -> io::Result<Self> {
        let config = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|error| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("{}: {error}", path.display()),
                )
            })?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Config::default(),
            Err(error) => return Err(error),
        };
        Ok(Self {
            path: Some(path),
            config: Mutex::new(config),
        })
    }
    pub async fn presets(&self) -> Vec<Preset> {
        self.config.lock().await.presets.clone()
    }
    pub async fn save_preset(&self, mut preset: Preset) -> Result<Vec<Preset>, PresetError> {
        preset.validate().map_err(PresetError::Invalid)?;
        let mut config = self.config.lock().await;
        let mut next = config.presets.clone();
        match next.iter().position(|p| p.name == preset.name) {
            Some(index) => next[index] = preset,
            None if next.len() >= MAX_PRESETS => {
                return Err(PresetError::Invalid(format!(
                    "at most {MAX_PRESETS} presets can be saved"
                )))
            }
            None => next.push(preset),
        }
        self.commit(&mut config, next).await
    }
    pub async fn update_preset(
        &self,
        name: &str,
        mut preset: Preset,
    ) -> Result<Vec<Preset>, PresetError> {
        preset.validate().map_err(PresetError::Invalid)?;
        let mut config = self.config.lock().await;
        let mut next = config.presets.clone();
        let index = next
            .iter()
            .position(|p| p.name == name)
            .ok_or(PresetError::NotFound)?;
        if preset.name != name && next.iter().any(|p| p.name == preset.name) {
            return Err(PresetError::Invalid(format!(
                "a preset named \"{}\" already exists",
                preset.name
            )));
        }
        next[index] = preset;
        self.commit(&mut config, next).await
    }
    pub async fn delete_preset(&self, name: &str) -> Result<Vec<Preset>, PresetError> {
        let mut config = self.config.lock().await;
        let mut next = config.presets.clone();
        let before = next.len();
        next.retain(|p| p.name != name);
        if next.len() == before {
            return Err(PresetError::NotFound);
        }
        self.commit(&mut config, next).await
    }
    async fn commit(
        &self,
        config: &mut Config,
        presets: Vec<Preset>,
    ) -> Result<Vec<Preset>, PresetError> {
        let previous = std::mem::replace(&mut config.presets, presets);
        if let Err(error) = self.write(config).await {
            config.presets = previous;
            return Err(PresetError::Io(error));
        }
        Ok(config.presets.clone())
    }
    async fn write(&self, config: &Config) -> io::Result<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            tokio::fs::create_dir_all(parent).await?;
        }
        let json = serde_json::to_vec_pretty(config).map_err(io::Error::other)?;
        let temporary = path.with_extension("json.tmp");
        tokio::fs::write(&temporary, json).await?;
        tokio::fs::rename(&temporary, path).await
    }
}

pub(crate) async fn list_presets(State(gateway): State<Arc<Gateway>>) -> Json<Vec<Preset>> {
    Json(gateway.store.presets().await)
}

pub(crate) async fn save_preset(
    State(gateway): State<Arc<Gateway>>,
    headers: HeaderMap,
    Json(preset): Json<Preset>,
) -> Response {
    if !same_origin(&headers) {
        return forbidden();
    }
    let result = gateway.store.save_preset(preset).await;
    respond(&gateway, result)
}

pub(crate) async fn update_preset(
    State(gateway): State<Arc<Gateway>>,
    headers: HeaderMap,
    Path(name): Path<String>,
    Json(preset): Json<Preset>,
) -> Response {
    if !same_origin(&headers) {
        return forbidden();
    }
    let result = gateway.store.update_preset(&name, preset).await;
    respond(&gateway, result)
}

pub(crate) async fn delete_preset(
    State(gateway): State<Arc<Gateway>>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Response {
    if !same_origin(&headers) {
        return forbidden();
    }
    let result = gateway.store.delete_preset(&name).await;
    respond(&gateway, result)
}

fn forbidden() -> Response {
    (StatusCode::FORBIDDEN, "Request origin must match this server").into_response()
}

fn respond(gateway: &Gateway, result: Result<Vec<Preset>, PresetError>) -> Response {
    match result {
        Ok(presets) => {
            let event = serde_json::json!({"type": "presets", "presets": presets});
            let _ = gateway.events.send(Arc::new(event.to_string()));
            Json(presets).into_response()
        }
        Err(PresetError::Invalid(message)) => (StatusCode::BAD_REQUEST, message).into_response(),
        Err(PresetError::NotFound) => (StatusCode::NOT_FOUND, "Preset not found").into_response(),
        Err(PresetError::Io(error)) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Could not save presets: {error}"),
        )
            .into_response(),
    }
}
