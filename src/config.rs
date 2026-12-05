//! Persistent configuration.
//!
//! We intentionally persist *only* the wallpaper directory. The active daemon
//! is NEVER stored — it is always detected live from the running system so the
//! app can never contradict what is already displayed (see `daemon::detect`).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::daemon::Fit;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    /// Directory wallpapers are picked from.
    pub wallpaper_dir: PathBuf,
    /// Pin the window to the bottom-center of the screen via wlr-layer-shell.
    #[serde(default = "default_true")]
    pub pin_bottom_center: bool,
    /// Animate wallpaper transitions (awww picks a random animation).
    ///
    /// Off by default = instant transitions, which is how the app has always
    /// behaved. The Random button animates regardless of this flag.
    #[serde(default)]
    pub animations: bool,
    /// How the image is fitted onto the screen (Crop / Fit / Stretch).
    ///
    /// Persisted so a chosen mode survives restarts; defaults to Crop.
    #[serde(default)]
    pub fit: Fit,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            wallpaper_dir: default_wallpaper_dir(),
            pin_bottom_center: true,
            animations: false,
            fit: Fit::default(),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_config_without_animations_still_parses() {
        // Config files written before the toggle existed must keep loading,
        // defaulting animations to off (the app's historic behaviour).
        let text = "wallpaper_dir = \"/home/u/Pictures/Wallpapers\"\npin_bottom_center = true";
        let cfg: Config = toml::from_str(text).expect("old config must parse");
        assert!(!cfg.animations);
        assert!(cfg.pin_bottom_center);
    }

    #[test]
    fn animations_round_trips() {
        let text = "wallpaper_dir = \"/x\"\nanimations = true";
        let mut cfg: Config = toml::from_str(text).unwrap();
        assert!(cfg.animations);
        cfg.animations = false;
        let out = toml::to_string(&cfg).unwrap();
        assert!(out.contains("animations = false"));
    }

    #[test]
    fn fit_survives_restarts() {
        // A config written before the fit field existed still loads…
        let old: Config = toml::from_str("wallpaper_dir = \"/x\"").unwrap();
        assert_eq!(old.fit, Fit::Crop);

        // …a chosen mode is stored under its variant name…
        let cfg: Config = toml::from_str("wallpaper_dir = \"/x\"\nfit = \"Stretch\"").unwrap();
        assert_eq!(cfg.fit, Fit::Stretch);

        // …and writes back out, so the next launch picks it up again.
        let out = toml::to_string(&cfg).unwrap();
        assert!(out.contains("fit = \"Stretch\""));
        let reloaded: Config = toml::from_str(&out).unwrap();
        assert_eq!(reloaded.fit, Fit::Stretch);
    }
}
