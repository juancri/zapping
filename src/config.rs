//! Lo que se guarda en disco, en ~/.config/zapping/:
//! - session.json: el loginToken, el uuid del equipo y con qué variante de la
//!   API se obtuvo (Android TV si se vinculó con código, web si no).
//! - settings.json: ajustes, volumen, favoritos y el último canal visto.

use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Settings {
    /// "auto", "high" o "low", como en la app.
    pub quality: String,
    pub subtitles: bool,
    pub low_latency: bool,
    pub hevc: bool,
    pub clock24: bool,
    pub volume: i64,
    pub favorites: Vec<i64>,
    pub last_channel: Option<i64>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            quality: "auto".into(),
            subtitles: false,
            low_latency: false,
            hevc: false,
            clock24: true,
            volume: 100,
            favorites: Vec::new(),
            last_channel: None,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Session {
    pub login_token: Option<String>,
    pub uuid: Option<String>,
    pub device: crate::api::Device,
    /// User-Agent de la sesión web (queda ligada a él).
    pub user_agent: Option<String>,
}

pub fn config_dir() -> PathBuf {
    gtk::glib::user_config_dir().join("zapping")
}

pub fn cache_dir() -> PathBuf {
    gtk::glib::user_cache_dir().join("zapping")
}

pub fn load<T: DeserializeOwned + Default>(name: &str) -> T {
    std::fs::read_to_string(config_dir().join(name))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

/// Escritura atómica: un archivo a medio escribir no debe borrar la sesión.
pub fn save<T: Serialize>(name: &str, value: &T) {
    let dir = config_dir();
    let file = dir.join(name);
    let tmp = dir.join(format!("{name}.tmp"));
    let result = std::fs::create_dir_all(&dir)
        .and_then(|_| std::fs::write(&tmp, format!("{}\n", serde_json::to_string_pretty(value).unwrap_or_default())))
        .and_then(|_| std::fs::rename(&tmp, &file));
    if let Err(e) = result {
        eprintln!("No se pudo guardar {}: {e}", file.display());
    }
}
