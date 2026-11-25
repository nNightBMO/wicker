use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub wallpaper_dir: Option<PathBuf>,
    pub active_manager: Manager,
    pub last_wallpaper: Option<PathBuf>,
    pub selected_monitors: Vec<String>,
    pub scale_mode: ScaleMode,
    pub audio_enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Manager {
    Awww,
    Mpvpaper,
}

impl Manager {
    pub fn as_str(&self) -> &'static str {
        match self {
            Manager::Awww => "awww",
            Manager::Mpvpaper => "mpvpaper",
        }
    }

    pub fn supported_extensions(&self) -> &'static [&'static str] {
        match self {
            Manager::Awww => &["jpg", "jpeg", "png", "webp", "gif", "bmp", "avif"],
            Manager::Mpvpaper => &["mp4", "mkv", "avi", "webm", "mov"],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum ScaleMode {
    Fill,
    Fit,
    Center,
}

impl ScaleMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            ScaleMode::Fill => "fill",
            ScaleMode::Fit => "fit",
            ScaleMode::Center => "center",
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            wallpaper_dir: None,
            active_manager: Manager::Awww,
            last_wallpaper: None,
            selected_monitors: Vec::new(),
            scale_mode: ScaleMode::Fill,
            audio_enabled: false,
        }
    }
}

fn config_path() -> PathBuf {
    let mut path = dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("~/.config"));
    path.push("wicker");
    path.push("config.json");
    path
}

pub fn load_config() -> Config {
    let path = config_path();
    if path.exists() {
        if let Ok(data) = std::fs::read_to_string(&path) {
            if let Ok(cfg) = serde_json::from_str::<Config>(&data) {
                return cfg;
            }
        }
    }
    Config::default()
}

pub fn save_config(cfg: &Config) {
    let path = config_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(data) = serde_json::to_string_pretty(cfg) {
        let _ = std::fs::write(&path, data);
    }
}
