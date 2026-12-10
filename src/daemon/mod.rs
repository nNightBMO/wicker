//! Wallpaper daemon abstraction.
//!
//! Three backends, in two groups:
//!   * [`xwww`]      — the front engine: an awww fork that displays pictures,
//!                     gifs *and* videos with one daemon. Its file list is
//!                     narrowed to a [`Category`] (pic / vid / all).
//!   * [`awww`]      — classic pair member: static images, own transitions.
//!   * [`mpvpaper`]  — classic pair member: live gif + video, one mpv process
//!                     per output.
//!
//! The engine group and, inside the classic pair, the active daemon are
//! restored from config when the user has chosen them, and otherwise
//! determined from the live system state ([`detect`]) — so a fresh config
//! never contradicts whatever is already displayed. No backend binary is
//! required: a missing one simply fails when used.

pub mod awww;
pub mod mpvpaper;
pub mod xwww;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};

use serde::{Deserialize, Serialize};

pub use awww::Awww;
pub use mpvpaper::Mpvpaper;
pub use xwww::Xwww;

/// Which outputs a wallpaper applies to.
#[derive(Debug, Clone)]
pub enum Target {
    /// Every connected output.
    All,
    /// A single output (e.g. `"DP-1"`).
    Output(String),
}

/// How an image is fitted onto the screen. Handy for wallpapers that aren't
/// 16:9 or are larger than the display.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Fit {
    /// Fill the whole screen at 16:9, cropping overflow (default).
    #[default]
    Crop,
    /// Show the whole image, letterboxing to preserve aspect ratio.
    Fit,
    /// Stretch to fill, ignoring aspect ratio.
    Stretch,
}

impl Fit {
    pub fn label(self) -> &'static str {
        match self {
            Fit::Crop => "Crop",
            Fit::Fit => "Fit",
            Fit::Stretch => "Stretch",
        }
    }

    pub fn next(self) -> Fit {
        match self {
            Fit::Crop => Fit::Fit,
            Fit::Fit => Fit::Stretch,
            Fit::Stretch => Fit::Crop,
        }
    }
}

/// Identifies a backend without holding one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Awww,
    Mpvpaper,
    /// The front engine (pictures, gifs and videos through one daemon).
    Xwww,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Awww => "awww",
            Kind::Mpvpaper => "mpvpaper",
            Kind::Xwww => "xwww",
        }
    }

    /// The other backend — used by the toggle button of the classic pair.
    /// `Xwww` lives in its own engine group and never toggles here.
    pub fn toggled(self) -> Kind {
        match self {
            Kind::Awww => Kind::Mpvpaper,
            Kind::Mpvpaper => Kind::Awww,
            Kind::Xwww => Kind::Xwww,
        }
    }
}

/// Which files the front engine (xwww) lists: the three states its button
/// cycles through, mirroring how the classic pair toggles its backends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Category {
    /// Still images — gifs too, xwww animates them natively.
    Pic,
    /// Videos (mp4, mkv, webm, …), decoded through FFmpeg.
    Vid,
    /// Everything xwww can display.
    #[default]
    All,
}

impl Category {
    pub fn label(self) -> &'static str {
        match self {
            Category::Pic => "pic",
            Category::Vid => "vid",
            Category::All => "all",
        }
    }

    /// The next category in the button's cycle: pic → vid → all → pic.
    pub fn next(self) -> Category {
        match self {
            Category::Pic => Category::Vid,
            Category::Vid => Category::All,
            Category::All => Category::Pic,
        }
    }
}

/// How a wallpaper change should be presented.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Transition {
    /// Switch instantly, with no animation at all.
    Instant,
    /// Animate the change with a randomly chosen effect whose `duration` (in
    /// seconds) matches awww's `--transition-type random`. mpvpaper has no
    /// transitions of its own and always switches instantly.
    Random { duration: f64 },
}

pub trait WallpaperDaemon {
    fn kind(&self) -> Kind;

    /// Human-readable name shown on the toggle button.
    fn label(&self) -> &'static str {
        self.kind().label()
    }

    /// Is the backend's process currently running?
    fn is_running(&self) -> bool;

    /// Ensure the backend is ready to receive commands. May start a daemon.
    fn ensure_running(&self) -> anyhow::Result<()>;

    /// Kill the backend's process(es).
    fn stop(&self);

    /// Display `path` on `target` using `fit`, presenting the change with
    /// `transition` (instant for scroll preview when animations are off, a
    /// random awww animation when they are on — and always animated for the
    /// Random button).
    fn set(
        &self,
        target: &Target,
        path: &Path,
        fit: Fit,
        transition: Transition,
    ) -> anyhow::Result<()>;

    /// The wallpaper currently shown on `output`, if the backend can report it.
    fn current(&self, output: &str) -> Option<PathBuf>;

    /// Lower-cased file extensions this backend can display.
    fn extensions(&self) -> &'static [&'static str];

    /// Does this file belong in the list for this backend?
    fn accepts(&self, path: &Path) -> bool {
        match path.extension().and_then(|e| e.to_str()) {
            Some(ext) => {
                let ext = ext.to_ascii_lowercase();
                self.extensions().iter().any(|e| *e == ext)
            }
            None => false,
        }
    }
}

/// Detect which backend is live right now. Order matters: a running mpvpaper
/// means we're in live-wallpaper mode; otherwise we default to awww (the
/// system default), starting its daemon if nothing is running at all.
pub fn detect() -> Box<dyn WallpaperDaemon> {
    let awww = Awww::new();
    let mpv = Mpvpaper::new();

    if mpv.is_running() && !awww.is_running() {
        return Box::new(mpv);
    }
    Box::new(awww)
}

/// Construct a backend by kind. The category only narrows xwww's *list*, not
/// what it can apply, so the applier (which never lists) uses `All`.
pub fn make(kind: Kind) -> Box<dyn WallpaperDaemon> {
    match kind {
        Kind::Awww => Box::new(Awww::new()),
        Kind::Mpvpaper => Box::new(Mpvpaper::new()),
        Kind::Xwww => Box::new(Xwww::new(Category::All)),
    }
}

/// Whether any process with this exact name is running (via `pgrep -x`).
pub(crate) fn process_running(name: &str) -> bool {
    std::process::Command::new("pgrep")
        .arg("-x")
        .arg(name)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

struct Req {
    kind: Kind,
    target: Target,
    path: PathBuf,
    fit: Fit,
    transition: Transition,
}

struct Shared {
    latest: Mutex<Option<Req>>,
    cv: Condvar,
}

/// Off-main-thread wallpaper applier. Setting a wallpaper spawns child
/// processes (awww/mpvpaper), which is too slow to do on the GTK thread while
/// scrolling. Requests are coalesced "latest wins": if several arrive while a
/// set is in flight, only the most recent is applied next, so fast scrolling
/// never queues up stale work.
#[derive(Clone)]
pub struct Applier {
    shared: Arc<Shared>,
}

impl Applier {
    pub fn new() -> Self {
        let shared = Arc::new(Shared {
            latest: Mutex::new(None),
            cv: Condvar::new(),
        });
        let worker = shared.clone();
        std::thread::spawn(move || loop {
            let req = {
                let mut guard = worker.latest.lock().unwrap();
                while guard.is_none() {
                    guard = worker.cv.wait(guard).unwrap();
                }
                guard.take().unwrap()
            };
            let daemon = make(req.kind);
            if daemon
                .set(&req.target, &req.path, req.fit, req.transition)
                .is_err()
            {
                // Self-heal: the daemon may have died. Restart it and retry once.
                let _ = daemon.ensure_running();
                if let Err(e) = daemon.set(&req.target, &req.path, req.fit, req.transition) {
                    eprintln!("wicker: failed to set wallpaper: {e:#}");
                }
            }
        });
        Applier { shared }
    }

    pub fn submit(&self, kind: Kind, target: Target, path: PathBuf, fit: Fit, transition: Transition) {
        *self.shared.latest.lock().unwrap() = Some(Req {
            kind,
            target,
            path,
            fit,
            transition,
        });
        self.shared.cv.notify_one();
    }
}
