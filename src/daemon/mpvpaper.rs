//! `mpvpaper` backend: live wallpapers (gif + video).
//!
//! Unlike awww there is no persistent daemon with a query socket — mpvpaper is
//! one `mpv` process per output. So:
//!   * "current wallpaper" is recovered by parsing running mpvpaper cmdlines
//!     from `/proc`.
//!   * changing a wallpaper = kill the mpvpaper(s) for the target output(s),
//!     then spawn fresh ones.
//!
//! ## Transitions
//!
//! mpvpaper itself has **no** transition animations — its own options only
//! cover playback, layer and slideshow behaviour. Animated changes are
//! synthesized instead by handing mpv a libavfilter graph through `-o`
//! (see [`Style`]): the new process fades/wipes in *over* the still-running
//! old one (a newly mapped layer surface stacks above the previous one), and
//! the old process is retired once the effect has played out.
//!
//! One wrinkle: mpv rebuilds its filter chain whenever a file loops, which
//! would replay the effect on every cycle of a gif/video. To prevent that,
//! the spawned instance is given an `input-ipc-server` socket and the effect
//! is replaced with a no-op `null` graph right after the first play-through
//! (an *empty* `vf` set is silently ignored by mpv, and unlike an empty set
//! the `null` graph also sticks across the loop's filter rebuild).

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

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

/// Effects mpv's libavfilter can synthesize for mpvpaper, standing in for the
/// transition animations mpvpaper doesn't have. All of them are expressed as
/// a single-space-free graph string so they survive mpvpaper's `-o` parsing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Style {
    /// Crossfade: alpha ramps in while the old wallpaper stays underneath.
    Crossfade,
    /// Cut to black, then ramp the new wallpaper in.
    FadeBlack,
    /// Cut to white, then ramp the new wallpaper in.
    FadeWhite,
    /// The new wallpaper is revealed from the left edge rightwards.
    WipeLeft,
    /// …from the right edge leftwards.
    WipeRight,
    /// …from the top edge downwards.
    WipeTop,
    /// …from the bottom edge upwards.
    WipeBottom,
    /// …growing out of the centre in a circle.
    Circle,
}

const STYLES: [Style; 8] = [
    Style::Crossfade,
    Style::FadeBlack,
    Style::FadeWhite,
    Style::WipeLeft,
    Style::WipeRight,
    Style::WipeTop,
    Style::WipeBottom,
    Style::Circle,
];

/// Render a duration the way ffmpeg expressions like it (`1`, `0.5`, …).
fn secs(duration: f64) -> String {
    format!("{duration}")
}

/// A reveal-wipe as an mpv filter graph: split the frame, build a luminance
/// mask with `geq` (fully white where the new wallpaper should already show),
/// then merge it in as the alpha channel.
fn wipe(expr: String) -> String {
    format!("split[a][b];[b]format=gray,geq=lum='{expr}'[m];[a][m]alphamerge")
}

impl Style {
    /// The libavfilter graph for this style, `duration` seconds long.
    fn graph(self, duration: f64) -> String {
        let d = secs(duration);
        match self {
            Style::Crossfade => format!("fade=in:duration={d}:alpha=true"),
            Style::FadeBlack => format!("fade=in:duration={d}"),
            Style::FadeWhite => format!("fade=in:duration={d}:color=white"),
            Style::WipeLeft => wipe(format!("255*lt(X,W*T/{d})")),
            Style::WipeRight => wipe(format!("255*gt(X,W*(1-T/{d}))")),
            Style::WipeTop => wipe(format!("255*lt(Y,H*T/{d})")),
            Style::WipeBottom => wipe(format!("255*gt(Y,H*(1-T/{d}))")),
            Style::Circle => wipe(format!(
                "255*lt(hypot(X-W/2,Y-H/2),hypot(W/2,H/2)*T/{d})"
            )),
        }
    }
}

/// Pick a style without dragging in an rng dependency: one round of
/// splitmix64 over the clock plus a process-wide sequence counter.
fn random_style() -> Style {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let mut x = nanos ^ SEQ.fetch_add(0x9e37_79b9_7f4a_7c15, Ordering::Relaxed);
    x ^= x >> 30;
    x = x.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^= x >> 31;
    STYLES[(x as usize) % STYLES.len()]
}

/// A unique IPC socket path per spawned instance (overlapping transitions
/// must not steal each other's socket).
fn socket_path() -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    PathBuf::from(format!(
        "/tmp/wicker-mpv-{nanos}-{}.sock",
        N.fetch_add(1, Ordering::Relaxed)
    ))
}

/// Ask the instance at `socket` to replace its video filters with a no-op,
/// so the loop-rebuild built into mpv can never replay the transition.
///
/// The `vf set` *command* is used rather than the `vf` property: mpv ignores
/// an empty property/command value, while `lavfi=[null]` rebuilds the chain
/// for real and — being a normal filter now — survives every later loop
/// instead of the transition coming back.
fn ipc_strip_effect(socket: &Path) {
    let Ok(mut stream) = UnixStream::connect(socket) else {
        return;
    };
    let request = b"{\"command\":[\"vf\",\"set\",\"lavfi=[null]\"]}\n";
    if stream.write_all(request).is_err() {
        return;
    }
    // Drain the reply so mpv never sees a half-read request.
    let mut reply = String::new();
    let _ = BufReader::new(stream).read_line(&mut reply);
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

    /// Animated set: the new instance is spawned with a one-shot transition
    /// graph while the current one keeps covering the screen underneath, then
    /// the old one is retired and the effect is stripped from the survivor.
    fn set_animated(&self, target: &Target, path: &Path, fit: Fit, duration: f64) -> anyhow::Result<()> {
        let outputs = match target {
            Target::Output(o) => vec![o.clone()],
            Target::All => {
                let outputs = crate::monitors::detect();
                if outputs.is_empty() {
                    anyhow::bail!("no outputs detected for mpvpaper");
                }
                outputs
            }
        };

        let graph = random_style().graph(duration);
        for output in outputs {
            // The newest instance is the one on screen: it stays alive as the
            // layer the new wallpaper plays its effect over; anything older
            // for this output is retired immediately (rapid scrolling must
            // never stack more than two live instances per output).
            let mut ordered: Vec<Instance> = Self::instances()
                .into_iter()
                .filter(|i| i.output == output)
                .collect();
            ordered.sort_by_key(|i| i.starttime);
            let base = ordered.pop();

            let socket = socket_path();
            let opts = format!(
                "{} input-ipc-server={} vf=lavfi=[{graph}]",
                mpv_opts(fit),
                socket.display()
            );

            // Spawn first: the base keeps the screen covered until the new
            // surface maps, so the transition never shows a black gap.
            let mut child = Self::spawn(&output, path, &opts)?;
            for stale in ordered {
                Self::kill_pid(stale.pid);
            }

            // Retire the base and strip the effect once it has played out.
            // Stripping is what keeps mpv's loop-rebuild from replaying the
            // transition on every cycle of a gif/video.
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs_f64(duration));
                let alive = matches!(child.try_wait(), Ok(None));
                if let (Some(base), true) = (base, alive) {
                    Self::kill_pid(base.pid);
                }
                // A beat past the end so the last frames finish with the
                // effect still applied.
                std::thread::sleep(Duration::from_millis(300));
                if alive {
                    ipc_strip_effect(&socket);
                }
                let _ = std::fs::remove_file(&socket);
            });
        }
        Ok(())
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
        transition: Transition,
    ) -> anyhow::Result<()> {
        match transition {
            // Instant = the historic mpvpaper behaviour: kill, then respawn.
            Transition::Instant => {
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
            // Animated: a synthesized mpv effect at the requested duration.
            Transition::Random { duration } => {
                self.set_animated(target, path, fit, duration)
            }
        }
    }

    fn current(&self, output: &str) -> Option<PathBuf> {
        // During a transition up to two instances share an output; the newest
        // one is mapped on top, so it is the wallpaper actually displayed.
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Graphs travel through mpvpaper's `-o` string and mpv's config-file
    /// parser: they must be a single token (no spaces) with balanced brackets.
    fn assert_clean(graph: &str) {
        assert!(!graph.contains(' '), "graph must not contain spaces: {graph}");
        assert_eq!(
            graph.matches('[').count(),
            graph.matches(']').count(),
            "unbalanced brackets: {graph}"
        );
        assert!(!graph.contains('{') && !graph.contains('}'));
    }

    #[test]
    fn every_style_builds_a_clean_graph() {
        for style in STYLES {
            for duration in [0.5, 1.0, 1.5, 2.0] {
                let graph = style.graph(duration);
                assert_clean(&graph);
                assert!(graph.contains(&secs(duration)), "missing duration in {graph}");
            }
        }
    }

    #[test]
    fn crossfade_ramps_alpha() {
        assert_eq!(
            Style::Crossfade.graph(1.0),
            "fade=in:duration=1:alpha=true"
        );
    }

    #[test]
    fn wipes_use_the_duration_in_their_expressions() {
        for style in [
            Style::WipeLeft,
            Style::WipeRight,
            Style::WipeTop,
            Style::WipeBottom,
            Style::Circle,
        ] {
            let graph = style.graph(1.5);
            assert!(graph.contains("/1.5"), "{style:?} ignores duration: {graph}");
            assert!(graph.contains("alphamerge"), "{style:?} has no alpha mask");
            assert!(graph.contains("geq"), "{style:?} has no mask generator");
        }
    }

    #[test]
    fn random_style_stays_within_the_catalogue() {
        for _ in 0..64 {
            assert!(STYLES.contains(&random_style()));
        }
    }

    #[test]
    fn durations_render_without_decimal_noise() {
        assert_eq!(secs(1.0), "1");
        assert_eq!(secs(0.5), "0.5");
        assert_eq!(secs(1.5), "1.5");
    }
}
