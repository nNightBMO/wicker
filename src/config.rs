//! Persistent configuration.
//!
//! We persist the wallpaper directory, the animations/fit toggles and the
//! chosen daemon. The daemon is stored only once the user has explicitly
//! picked one (`None` = detect live from the running system, so a fresh
//! config can never contradict what is already displayed).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::daemon::{Fit, Kind};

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
    /// The wallpaper daemon the user chose (awww / mpvpaper).
    ///
    /// `None` means "no explicit choice yet" — the daemon is then detected
    /// live from the running system. Persisted so the toggle survives
    /// restarts.
    #[serde(default)]
    pub daemon: Option<Kind>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            wallpaper_dir: default_wallpaper_dir(),
            pin_bottom_center: true,
            animations: false,
            fit: Fit::default(),
            daemon: None,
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
        // …and with no explicit daemon choice, detection stays live.
        assert!(cfg.daemon.is_none());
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

    #[test]
    fn daemon_choice_survives_restarts() {
        // A config written before the field existed still loads…
        let old: Config = toml::from_str("wallpaper_dir = \"/x\"").unwrap();
        assert!(old.daemon.is_none());

        // …the toggle is stored by variant name…
        let cfg: Config =
            toml::from_str("wallpaper_dir = \"/x\"\ndaemon = \"Mpvpaper\"").unwrap();
        assert_eq!(cfg.daemon, Some(Kind::Mpvpaper));

        // …and writes back out, so the next launch picks it up again.
        let out = toml::to_string(&cfg).unwrap();
        assert!(out.contains("daemon = \"Mpvpaper\""));
        let reloaded: Config = toml::from_str(&out).unwrap();
        assert_eq!(reloaded.daemon, Some(Kind::Mpvpaper));

        // An untouched daemon choice must serialize cleanly too — saving the
        // config after any other toggle (fit, animations) hits this path.
        let none = Config {
            daemon: None,
            ..Config::default()
        };
        let out = toml::to_string(&none).unwrap();
        let reloaded: Config = toml::from_str(&out).unwrap();
        assert!(reloaded.daemon.is_none());
    }
}
