//! Persistent configuration.
//!
//! We intentionally persist *only* the wallpaper directory. The active daemon
//! is NEVER stored — it is always detected live from the running system so the
//! app can never contradict what is already displayed (see `daemon::detect`).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    /// Directory wallpapers are picked from.
    pub wallpaper_dir: PathBuf,
    /// Pin the window to the bottom-center of the screen via wlr-layer-shell.
    #[serde(default = "default_true")]
    pub pin_bottom_center: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            wallpaper_dir: default_wallpaper_dir(),
            pin_bottom_center: true,
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_wallpaper_dir() -> PathBuf {
    // Prefer the XDG pictures dir, fall back to ~/Pictures, then $HOME.
    dirs::picture_dir()
        .map(|p| p.join("Wallpapers"))
        .filter(|p| p.exists())
        .or_else(dirs::picture_dir)
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn config_path() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("wicker").join("config.toml"))
}

impl Config {
    pub fn load() -> Self {
        let Some(path) = config_path() else {
            return Self::default();
        };
        match std::fs::read_to_string(&path) {
            Ok(text) => toml::from_str(&text).unwrap_or_default(),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self) {
        let Some(path) = config_path() else { return };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(text) = toml::to_string_pretty(self) {
            let _ = std::fs::write(&path, text);
        }
    }

    pub fn set_dir(&mut self, dir: &Path) {
        self.wallpaper_dir = dir.to_path_buf();
        self.save();
    }
}
