use gdk_pixbuf::{Colorspace, InterpType, Pixbuf};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use log::warn;

const THUMB_W: i32 = 320;
const THUMB_H: i32 = 180;

#[derive(Clone)]
pub enum ThumbResult {
    Loaded(Pixbuf),
    Failed,
}

pub type ThumbCache = Arc<Mutex<HashMap<PathBuf, ThumbResult>>>;

pub fn new_cache() -> ThumbCache {
    Arc::new(Mutex::new(HashMap::new()))
}

/// A thread-safe representation of a loaded thumbnail.
///
/// `Pixbuf` is not `Send`, so the worker thread sends the raw pixels and the
/// `Pixbuf` is reconstructed on the main thread.
enum ThumbData {
    Loaded {
        pixels: glib::Bytes,
        width: i32,
        height: i32,
        rowstride: i32,
        has_alpha: bool,
    },
    Failed,
}

impl ThumbData {
    fn from_pixbuf(pb: Pixbuf) -> Self {
        ThumbData::Loaded {
            pixels: pb.read_pixel_bytes(),
            width: pb.width(),
            height: pb.height(),
            rowstride: pb.rowstride(),
            has_alpha: pb.has_alpha(),
        }
    }

    fn into_result(self) -> ThumbResult {
        match self {
            ThumbData::Loaded {
                pixels,
                width,
                height,
                rowstride,
                has_alpha,
            } => ThumbResult::Loaded(Pixbuf::from_bytes(
                &pixels,
                Colorspace::Rgb,
                has_alpha,
                8,
                width,
                height,
                rowstride,
            )),
            ThumbData::Failed => ThumbResult::Failed,
        }
    }
}

/// Load a thumbnail on a background thread.
fn load_thumbnail(path: &Path) -> ThumbData {
    let ext = path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_lowercase())
        .unwrap_or_default();

    if is_video_ext(&ext) {
        load_video_thumb(path)
    } else {
        load_image_thumb(path)
    }
}

fn is_video_ext(ext: &str) -> bool {
    matches!(ext, "mp4" | "mkv" | "avi" | "webm" | "mov")
}

fn load_image_thumb(path: &Path) -> ThumbData {
    match Pixbuf::from_file_at_scale(path, THUMB_W, THUMB_H, true) {
        Ok(pb) => {
            // Center-crop to exact dimensions
            let pb = crop_to_fit(pb);
            ThumbData::from_pixbuf(pb)
        }
        Err(e) => {
            warn!("Failed to load image thumbnail {:?}: {}", path, e);
            ThumbData::Failed
        }
    }
}

fn load_video_thumb(path: &Path) -> ThumbData {
    // Use ffmpeg to extract first frame to stdout as PNG
    let output = std::process::Command::new("ffmpeg")
        .args([
            "-i", path.to_str().unwrap_or(""),
            "-vframes", "1",
            "-vf", &format!("scale={}:{},setsar=1", THUMB_W, THUMB_H),
            "-f", "image2pipe",
            "-vcodec", "png",
            "pipe:1",
        ])
        .stderr(std::process::Stdio::null())
        .output();

    match output {
        Ok(out) if out.status.success() && !out.stdout.is_empty() => {
            match pixbuf_from_bytes(&out.stdout) {
                Some(pb) => ThumbData::from_pixbuf(pb),
                None => ThumbData::Failed,
            }
        }
        _ => {
            warn!("ffmpeg failed for {:?}", path);
            ThumbData::Failed
        }
    }
}

fn pixbuf_from_bytes(data: &[u8]) -> Option<Pixbuf> {
    let bytes = glib::Bytes::from(data);
    let stream = gio::MemoryInputStream::from_bytes(&bytes);
    Pixbuf::from_stream(&stream, gio::Cancellable::NONE).ok()
}

fn crop_to_fit(pb: Pixbuf) -> Pixbuf {
    let src_w = pb.width();
    let src_h = pb.height();

    if src_w == THUMB_W && src_h == THUMB_H {
        return pb;
    }

    // Scale so that both dimensions are >= target
    let scale = f64::max(
        THUMB_W as f64 / src_w as f64,
        THUMB_H as f64 / src_h as f64,
    );
    let new_w = (src_w as f64 * scale) as i32;
    let new_h = (src_h as f64 * scale) as i32;

    let scaled = pb.scale_simple(new_w, new_h, InterpType::Bilinear)
        .unwrap_or(pb);

    let off_x = ((new_w - THUMB_W) / 2).max(0);
    let off_y = ((new_h - THUMB_H) / 2).max(0);

    scaled.new_subpixbuf(off_x, off_y, THUMB_W, THUMB_H)
}

/// Async thumbnail loader - loads on a background thread and posts the result
/// to the main loop.
pub fn load_thumbnail_async(
    path: PathBuf,
    cache: ThumbCache,
    callback: impl Fn(PathBuf, ThumbResult) + 'static,
) {
    // Check cache first
    {
        let c = cache.lock().unwrap();
        if c.contains_key(&path) {
            return;
        }
    }

    let (tx, rx) = std::sync::mpsc::channel();
    let worker_path = path.clone();

    std::thread::spawn(move || {
        let _ = tx.send(load_thumbnail(&worker_path));
    });

    // Poll the worker from the main loop. The callback runs on the main thread
    // and can therefore capture non-Send values such as GTK widgets.
    glib::timeout_add_local(Duration::from_millis(20), move || {
        match rx.try_recv() {
            Ok(data) => {
                let result = data.into_result();

                {
                    let mut c = cache.lock().unwrap();
                    c.insert(path.clone(), result.clone());
                }

                callback(path.clone(), result);
                glib::ControlFlow::Break
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => glib::ControlFlow::Break,
        }
    });
}
