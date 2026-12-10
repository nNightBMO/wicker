//! `xwww` backend — the front engine: an `awww` fork that also plays videos
//! (decoded with FFmpeg and streamed to the daemon like an animated gif), so
//! one daemon covers pictures, gifs and videos alike.
//!
//! Which files the app *lists* is narrowed by the [`Category`] the engine
//! button selected; applying a wallpaper is category-independent — `xwww img`
//! takes any file xwww can display. The CLI is identical to awww's, so the
//! command runners live in [`super::awww`].

use std::path::PathBuf;
use std::process::Command;

use super::awww::{current_from_json, current_from_text, ensure_up, query, query_json, run_img};
use super::{process_running, Category, Fit, Kind, Target, Transition, WallpaperDaemon};

const DAEMON: &str = "xwww-daemon";
const CLIENT: &str = "xwww";

/// Still images — gifs too: xwww animates them natively, like awww.
const PIC: &[&str] = &["png", "jpg", "jpeg", "webp", "bmp", "gif"];
/// Videos, decoded through FFmpeg.
const VID: &[&str] = &["mp4", "mkv", "webm", "mov", "avi", "m4v"];
/// Everything xwww can display — the union of the two categories.
const ALL: &[&str] = &[
    "png", "jpg", "jpeg", "webp", "bmp", "gif", "mp4", "mkv", "webm", "mov", "avi", "m4v",
];

pub struct Xwww {
    /// Which files the strip lists; irrelevant for applying a wallpaper.
    category: Category,
}

impl Xwww {
    pub fn new(category: Category) -> Self {
        Self { category }
    }
}

impl WallpaperDaemon for Xwww {
    fn kind(&self) -> Kind {
        Kind::Xwww
    }

    fn is_running(&self) -> bool {
        process_running(DAEMON)
    }

    fn ensure_running(&self) -> anyhow::Result<()> {
        ensure_up(DAEMON, CLIENT)
    }

    fn stop(&self) {
        let _ = Command::new(CLIENT).arg("kill").status();
    }

    fn set(
        &self,
        target: &Target,
        path: &std::path::Path,
        fit: Fit,
        transition: Transition,
    ) -> anyhow::Result<()> {
        run_img(CLIENT, target, path, fit, transition)
    }

    fn current(&self, output: &str) -> Option<PathBuf> {
        if let Some(text) = query_json(CLIENT) {
            if let Some(path) = current_from_json(&text, output) {
                return Some(path);
            }
        }
        current_from_text(&query(CLIENT)?, output)
    }

    fn extensions(&self) -> &'static [&'static str] {
        match self.category {
            Category::Pic => PIC,
            Category::Vid => VID,
            Category::All => ALL,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn categories_narrow_the_list() {
        let pic = Xwww::new(Category::Pic);
        let vid = Xwww::new(Category::Vid);
        let all = Xwww::new(Category::All);

        // Pictures never list videos and vice versa…
        assert!(pic.accepts(std::path::Path::new("/w/a.png")));
        assert!(pic.accepts(std::path::Path::new("/w/anim.gif")));
        assert!(!pic.accepts(std::path::Path::new("/w/movie.mp4")));
        assert!(vid.accepts(std::path::Path::new("/w/movie.mp4")));
        assert!(!vid.accepts(std::path::Path::new("/w/a.png")));
        // …while `all` accepts everything either category does.
        for file in ["/w/a.png", "/w/anim.gif", "/w/movie.mp4", "/w/clip.webm"] {
            assert!(all.accepts(std::path::Path::new(file)), "{file}");
        }
    }

    #[test]
    fn button_cycle_and_labels() {
        assert_eq!(Category::Pic.label(), "pic");
        assert_eq!(Category::Vid.label(), "vid");
        assert_eq!(Category::All.label(), "all");

        let mut c = Category::Pic;
        c = c.next();
        assert_eq!(c, Category::Vid);
        c = c.next();
        assert_eq!(c, Category::All);
        c = c.next();
        assert_eq!(c, Category::Pic);
    }
}
