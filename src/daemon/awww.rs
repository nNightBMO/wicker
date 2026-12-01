//! `awww` backend (swww-compatible CLI): static images and gifs.
//!
//! We restrict its accepted extensions to still images per spec (gif/video go
//! to mpvpaper). Transitions: `none` for instant scroll preview, `random` for
//! the Random button.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread::sleep;
use std::time::Duration;

use anyhow::{bail, Context};

use super::{process_running, Fit, Kind, Target, WallpaperDaemon};

const DAEMON: &str = "awww-daemon";
const CLIENT: &str = "awww";
const EXTS: &[&str] = &["png", "jpg", "jpeg", "webp", "bmp"];

pub struct Awww;

impl Awww {
    pub fn new() -> Self {
        Awww
    }

    fn query(&self) -> Option<String> {
        let out = Command::new(CLIENT).arg("query").output().ok()?;
        if out.status.success() {
            Some(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            None
        }
    }
}

impl WallpaperDaemon for Awww {
    fn kind(&self) -> Kind {
        Kind::Awww
    }

    fn is_running(&self) -> bool {
        process_running(DAEMON)
    }

    fn ensure_running(&self) -> anyhow::Result<()> {
        if self.query().is_some() {
            return Ok(());
        }
        Command::new(DAEMON)
            .spawn()
            .with_context(|| format!("failed to spawn {DAEMON}"))?;
        // Wait for the daemon socket to become responsive.
        for _ in 0..25 {
            if self.query().is_some() {
                return Ok(());
            }
            sleep(Duration::from_millis(100));
        }
        bail!("{DAEMON} did not become ready in time")
    }

    fn stop(&self) {
        let _ = Command::new(CLIENT).arg("kill").status();
    }

    fn set(&self, target: &Target, path: &Path, fit: Fit, animate: bool) -> anyhow::Result<()> {
        // The daemon is guaranteed running by the caller (startup / toggle); we
        // deliberately don't re-query here to keep the hot preview path fast.
        let resize = match fit {
            Fit::Crop => "crop",
            Fit::Fit => "fit",
            Fit::Stretch => "stretch",
        };

        let mut cmd = Command::new(CLIENT);
        cmd.arg("img");
        if animate {
            // Random button: a random transition, 1.5s, with an ease-out bezier
            // (fast then slow) for a snappy-yet-smooth feel.
            cmd.args(["--transition-type", "random"]);
            cmd.args(["--transition-duration", "1.5"]);
            cmd.args(["--transition-bezier", "0.16,1.0,0.3,1.0"]);
        } else {
            // Instant switch while scrolling for speed.
            cmd.args(["--transition-type", "none"]);
        }
        cmd.args(["--resize", resize]);
        if let Target::Output(o) = target {
            cmd.args(["-o", o]);
        }
        cmd.arg(path);

        let status = cmd.status().context("failed to run `awww img`")?;
        if !status.success() {
            bail!("`awww img` exited with {status}");
        }
        Ok(())
    }

    fn current(&self, output: &str) -> Option<PathBuf> {
        // Lines look like:
        //   DP-1: 2560x1440, scale: 1, currently displaying: image: /path/x.png
        let text = self.query()?;
        for line in text.lines() {
            let name = line.split(':').next().unwrap_or("").trim();
            if name != output {
                continue;
            }
            if let Some(idx) = line.find("image: ") {
                let p = line[idx + "image: ".len()..].trim();
                if !p.is_empty() {
                    return Some(PathBuf::from(p));
                }
            }
        }
        None
    }

    fn extensions(&self) -> &'static [&'static str] {
        EXTS
    }
}
