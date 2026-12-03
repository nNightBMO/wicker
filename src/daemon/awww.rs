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

use super::{process_running, Fit, Kind, Target, Transition, WallpaperDaemon};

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

    /// `awww query --json` — machine-readable variant, preferred for parsing.
    fn query_json(&self) -> Option<String> {
        let out = Command::new(CLIENT)
            .args(["query", "--json"])
            .output()
            .ok()?;
        if out.status.success() {
            Some(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            None
        }
    }
}

/// Parse the plain-text `awww query` output, e.g.
/// `: eDP-1: 1920x1080, scale: 1, currently displaying: image: /path/x.png`.
///
/// The output name is one of the colon-separated fields *before* the status
/// section; a leading empty field is the daemon namespace and must not be
/// mistaken for the output name.
fn current_from_text(text: &str, output: &str) -> Option<PathBuf> {
    for line in text.lines() {
        let head = line.split("currently displaying").next().unwrap_or(line);
        if !head.split(':').any(|f| f.trim() == output) {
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

/// Parse `awww query --json`, which looks like:
///
/// ```json
/// { "": [ { "name": "eDP-1", "displaying": { "image": "/path/x.png" } } ] }
/// ```
///
/// The outer key is the daemon namespace (empty by default), so we look through
/// every namespace instead of guessing the text layout.
fn current_from_json(text: &str, output: &str) -> Option<PathBuf> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    let namespaces = value.as_object()?;
    for list in namespaces.values() {
        let Some(items) = list.as_array() else { continue };
        for item in items {
            if item.get("name").and_then(|n| n.as_str()) != Some(output) {
                continue;
            }
            let path = item
                .get("displaying")
                .and_then(|d| d.get("image"))
                .and_then(|p| p.as_str())?;
            if !path.is_empty() {
                return Some(PathBuf::from(path));
            }
        }
    }
    None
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

    fn set(
        &self,
        target: &Target,
        path: &Path,
        fit: Fit,
        transition: Transition,
    ) -> anyhow::Result<()> {
        // The daemon is guaranteed running by the caller (startup / toggle); we
        // deliberately don't re-query here to keep the hot preview path fast.
        let resize = match fit {
            Fit::Crop => "crop",
            Fit::Fit => "fit",
            Fit::Stretch => "stretch",
        };

        let mut cmd = Command::new(CLIENT);
        cmd.arg("img");
        match transition {
            // Instant switch: keeps scrolling fast while animations are off.
            Transition::Instant => {
                cmd.args(["--transition-type", "none"]);
            }
            // `random` makes awww pick one of its own transition types; the
            // ease-out bezier (fast then slow) keeps it snappy-yet-smooth.
            Transition::Random { duration } => {
                let dur = duration.to_string();
                cmd.args(["--transition-type", "random"]);
                cmd.args(["--transition-duration", dur.as_str()]);
                cmd.args(["--transition-bezier", "0.16,1.0,0.3,1.0"]);
            }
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
        // Preferred: JSON, so we don't depend on the text layout (which puts a
        // namespace field in front: `: eDP-1: 1920x1080, ...`).
        if let Some(text) = self.query_json() {
            if let Some(path) = current_from_json(&text, output) {
                return Some(path);
            }
        }
        // Fallback: plain text, e.g.
        //   : eDP-1: 1920x1080, scale: 1, currently displaying: image: /path/x.png
        current_from_text(&self.query()?, output)
    }

    fn extensions(&self) -> &'static [&'static str] {
        EXTS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINE: &str =
        ": eDP-1: 1920x1080, scale: 1, currently displaying: image: /home/u/pic/a.png";

    #[test]
    fn text_finds_output_after_namespace_field() {
        assert_eq!(
            current_from_text(LINE, "eDP-1"),
            Some(PathBuf::from("/home/u/pic/a.png"))
        );
    }

    #[test]
    fn text_handles_named_namespace() {
        let line = "main: DP-1: 2560x1440, scale: 1, currently displaying: image: /x/y.jpg";
        assert_eq!(
            current_from_text(line, "DP-1"),
            Some(PathBuf::from("/x/y.jpg"))
        );
        // The other monitor's line must not match, and neither must a substring.
        assert_eq!(current_from_text(line, "eDP-1"), None);
    }

    #[test]
    fn text_ignores_lines_without_a_match() {
        let line = ": DP-1: 2560x1440, scale: 1, currently displaying: color: 000000";
        assert_eq!(current_from_text(line, "eDP-1"), None);
    }

    #[test]
    fn json_finds_output_in_any_namespace() {
        let text = r#"{ "": [ { "name": "eDP-1", "displaying": { "image": "/p/q.png" } } ] }"#;
        assert_eq!(
            current_from_json(text, "eDP-1"),
            Some(PathBuf::from("/p/q.png"))
        );
        assert_eq!(current_from_json(text, "DP-1"), None);
    }

    #[test]
    fn json_tolerates_color_and_garbage() {
        assert_eq!(
            current_from_json(r#"{ "": [ { "name": "eDP-1", "displaying": { "color": "ff0000" } } ] }"#, "eDP-1"),
            None
        );
        assert_eq!(current_from_json("not json at all", "eDP-1"), None);
    }
}
