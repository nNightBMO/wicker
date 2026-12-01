//! Thumbnail generation.
//!
//! Both images and videos are reduced to a uniform 640px cached JPEG using
//! `ffmpegthumbnailer`. This keeps memory low (no full 4K decodes) and makes
//! scrolling snappy after the first pass, while still looking crisp when
//! Cover-cropped into the 16:9 tiles.
//!
//! [`ensure`] is safe to call concurrently for the same file: it writes to a
//! unique temp file and atomically renames it into place, so racing workers
//! can never observe a half-written thumbnail.

use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

fn cache_root() -> PathBuf {
    let base = dirs::cache_dir().unwrap_or_else(|| PathBuf::from("/tmp"));
    let dir = base.join("wicker").join("thumbs");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn cache_key(file: &Path) -> String {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    file.hash(&mut h);
    if let Ok(meta) = std::fs::metadata(file) {
        if let Ok(mtime) = meta.modified() {
            if let Ok(dur) = mtime.duration_since(UNIX_EPOCH) {
                dur.as_nanos().hash(&mut h);
            }
        }
        meta.len().hash(&mut h);
    }
    format!("{:016x}", h.finish())
}

/// Deterministic cache path for `file`. Does not generate anything.
pub fn thumb_path(file: &Path) -> PathBuf {
    cache_root().join(format!("{}.jpg", cache_key(file)))
}

/// Return the cached 640px JPEG for `file`, generating it if missing.
/// Returns `None` only if generation failed. Safe under concurrency.
pub fn ensure(file: &Path) -> Option<PathBuf> {
    let out = thumb_path(file);
    if out.exists() {
        return Some(out);
    }

    // Unique temp name so concurrent workers don't clobber each other.
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = cache_root().join(format!(".{}-{nanos}.tmp.jpg", cache_key(file)));

    let status = Command::new("ffmpegthumbnailer")
        .arg("-i")
        .arg(file)
        .arg("-o")
        .arg(&tmp)
        .args(["-s", "640", "-q", "8", "-c", "jpeg"])
        .stderr(Stdio::null())
        .stdout(Stdio::null())
        .status();

    match status {
        Ok(s) if s.success() && tmp.exists() => {
            // Atomic within the same directory/filesystem.
            let _ = std::fs::rename(&tmp, &out);
        }
        _ => {
            let _ = std::fs::remove_file(&tmp);
        }
    }

    out.exists().then_some(out)
}

/// A bounded pool of worker threads that generate thumbnails. Callers push
/// source paths into the returned sender; results (`(source, Some(thumb))` or
/// `(source, None)` on failure) arrive on the receiver. Bounding the worker
/// count keeps fast scrolling from spawning dozens of `ffmpegthumbnailer`
/// processes at once.
pub type Job = PathBuf;
pub type Done = (PathBuf, Option<PathBuf>);

pub fn spawn_pool() -> (async_channel::Sender<Job>, async_channel::Receiver<Done>) {
    let (job_tx, job_rx) = async_channel::unbounded::<Job>();
    let (res_tx, res_rx) = async_channel::unbounded::<Done>();

    // Leave a core for the compositor/UI; 4K thumbnails are CPU-heavy.
    let workers = std::thread::available_parallelism()
        .map(|n| n.get().saturating_sub(1))
        .unwrap_or(1)
        .clamp(1, 4);

    for _ in 0..workers {
        let job_rx = job_rx.clone();
        let res_tx = res_tx.clone();
        std::thread::spawn(move || {
            while let Ok(file) = job_rx.recv_blocking() {
                let thumb = ensure(&file);
                if res_tx.send_blocking((file, thumb)).is_err() {
                    break;
                }
            }
        });
    }

    (job_tx, res_rx)
}
