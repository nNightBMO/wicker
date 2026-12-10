//! `mpvpaper` backend: live wallpapers (gif + video).
//!
//! Unlike awww there is no persistent daemon with a query socket — mpvpaper is
//! one `mpv` process per output. So:
//!   * "current wallpaper" is recovered by parsing running mpvpaper cmdlines
//!     from `/proc`.
//!   * changing a wallpaper = kill the mpvpaper(s) for the target output(s),
//!     then spawn fresh ones.
//!
//! mpvpaper itself has **no** transition animations (its options only cover
//! playback, layer and slideshow behaviour), so every change is applied
//! instantly regardless of the requested [`Transition`].

use std::path::{Path, PathBuf};
use std::process::{Child, Command};

use anyhow::Context;

use super::{process_running, Fit, Kind, Target, Transition, WallpaperDaemon};

const BIN: &str = "mpvpaper";
const EXTS: &[&str] = &["gif", "mp4", "mkv", "webm", "mov", "avi", "m4v"];

/// mpv options for a given fit mode: always silent + looping.
fn mpv_opts(fit: Fit) -> String {
    let fitting = match fit {
        Fit::Crop => "panscan=1.0 keepaspect=yes",   // fill, crop overflow
        Fit::Fit => "panscan=0.0 keepaspect=yes",    // whole image, letterbox
        Fit::Stretch => "panscan=0.0 keepaspect=no", // stretch to fill
    };
    format!("no-audio loop {fitting}")
}

pub struct Mpvpaper;

/// One running mpvpaper instance.
struct Instance {
    pid: i32,
    output: String,
    file: PathBuf,
    /// `/proc/<pid>/stat` field 22 — lets us order instances by age.
    starttime: u64,
}

impl Mpvpaper {
    pub fn new() -> Self {
        Mpvpaper
    }

    /// Scan `/proc` for running mpvpaper processes. The two trailing positional
    /// arguments of mpvpaper are always `<output> <file>`.
    fn instances() -> Vec<Instance> {
        let mut out = Vec::new();
        let Ok(entries) = std::fs::read_dir("/proc") else {
            return out;
        };
        for entry in entries.flatten() {
            let Ok(pid) = entry.file_name().to_string_lossy().parse::<i32>() else {
                continue;
            };
            let Ok(raw) = std::fs::read(entry.path().join("cmdline")) else {
                continue;
            };
            let args: Vec<String> = raw
                .split(|b| *b == 0)
                .filter(|s| !s.is_empty())
                .map(|s| String::from_utf8_lossy(s).into_owned())
                .collect();
            if args.is_empty() {
                continue;
            }
            let is_mpvpaper = Path::new(&args[0])
                .file_name()
                .map(|n| n == BIN)
                .unwrap_or(false);
            if !is_mpvpaper || args.len() < 3 {
                continue;
            }
            let file = PathBuf::from(&args[args.len() - 1]);
            let output = args[args.len() - 2].clone();
            let starttime = Self::starttime(pid);
            out.push(Instance {
                pid,
                output,
                file,
                starttime,
            });
        }
        out
    }

    /// `/proc/<pid>/stat` field 22 (starttime). The comm field may contain
    /// spaces and parens, so it is located from the *last* `)`.
    fn starttime(pid: i32) -> u64 {
        let Ok(raw) = std::fs::read(format!("/proc/{pid}/stat")) else {
            return 0;
        };
        let text = String::from_utf8_lossy(&raw);
        text.rsplit(')')
            .next()
            .and_then(|after| after.split_whitespace().nth(19))
            .and_then(|field| field.parse().ok())
            .unwrap_or(0)
    }

    fn kill_pid(pid: i32) {
        let _ = Command::new("kill").arg(pid.to_string()).status();
    }

    fn kill_output(output: &str) {
        for inst in Self::instances() {
            if inst.output == output {
                Self::kill_pid(inst.pid);
            }
        }
    }

    fn kill_all() {
        let _ = Command::new("pkill").arg("-x").arg(BIN).status();
    }

    fn spawn(output: &str, file: &Path, opts: &str) -> anyhow::Result<Child> {
        Command::new(BIN)
            .args(["-o", opts])
            .arg(output)
            .arg(file)
            .spawn()
            .with_context(|| format!("failed to spawn {BIN} on {output}"))
    }
}

impl WallpaperDaemon for Mpvpaper {
    fn kind(&self) -> Kind {
        Kind::Mpvpaper
    }

    fn is_running(&self) -> bool {
        process_running(BIN)
    }

    fn ensure_running(&self) -> anyhow::Result<()> {
        // Nothing to pre-start: mpvpaper only exists while showing a file.
        Ok(())
    }

    fn stop(&self) {
        Self::kill_all();
    }

    fn set(
        &self,
        target: &Target,
        path: &Path,
        fit: Fit,
        _transition: Transition,
    ) -> anyhow::Result<()> {
        // mpvpaper has no transitions: always kill, then respawn fresh.
        let opts = mpv_opts(fit);
        match target {
            Target::Output(o) => {
                Self::kill_output(o);
                Self::spawn(o, path, &opts)?;
            }
            Target::All => {
                Self::kill_all();
                let outputs = crate::monitors::detect();
                if outputs.is_empty() {
                    anyhow::bail!("no outputs detected for mpvpaper");
                }
                for o in outputs {
                    Self::spawn(&o, path, &opts)?;
                }
            }
        }
        Ok(())
    }

    fn current(&self, output: &str) -> Option<PathBuf> {
        // The newest instance is the one actually displayed.
        Self::instances()
            .into_iter()
            .filter(|i| i.output == output)
            .max_by_key(|i| i.starttime)
            .map(|i| i.file)
    }

    fn extensions(&self) -> &'static [&'static str] {
        EXTS
    }
}
