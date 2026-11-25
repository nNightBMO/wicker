use crate::config::{Manager, ScaleMode};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use log::{info, warn};

pub struct WallpaperState {
    pub mpv_processes: Vec<Child>,
}

impl WallpaperState {
    pub fn new() -> Self {
        Self {
            mpv_processes: Vec::new(),
        }
    }
}

pub type SharedState = Arc<Mutex<WallpaperState>>;

pub fn new_state() -> SharedState {
    Arc::new(Mutex::new(WallpaperState::new()))
}

/// Kill all awww daemon instances
pub fn kill_awww() {
    let _ = Command::new("pkill").args(["-x", "swww-daemon"]).status();
    let _ = Command::new("pkill").args(["-x", "awww"]).status();
    // Give it a moment to clean up
    std::thread::sleep(std::time::Duration::from_millis(200));
}

/// Kill all mpvpaper instances
pub fn kill_mpvpaper(state: &SharedState) {
    let _ = Command::new("pkill").args(["-x", "mpvpaper"]).status();
    let mut st = state.lock().unwrap();
    st.mpv_processes.clear();
    std::thread::sleep(std::time::Duration::from_millis(200));
}

/// Kill whichever manager is currently running
pub fn kill_current_manager(state: &SharedState) {
    kill_awww();
    kill_mpvpaper(state);
}

/// Ensure awww daemon is running
pub fn ensure_awww_daemon() {
    // Check if swww-daemon is already running
    let status = Command::new("pgrep")
        .args(["-x", "swww-daemon"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();

    match status {
        Ok(s) if s.success() => {
            info!("swww-daemon already running");
            return;
        }
        _ => {}
    }

    info!("Starting swww-daemon");
    let _ = Command::new("swww-daemon")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();

    // Wait for daemon to be ready
    for _ in 0..10 {
        std::thread::sleep(std::time::Duration::from_millis(100));
        let ok = Command::new("swww")
            .args(["query"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if ok {
            break;
        }
    }
}

/// Apply wallpaper via awww/swww
pub fn apply_awww(
    path: &Path,
    monitors: &[String],
    scale: ScaleMode,
    state: &SharedState,
) {
    kill_mpvpaper(state);
    ensure_awww_daemon();

    let resize_arg = match scale {
        ScaleMode::Fill => "crop",
        ScaleMode::Fit => "fit",
        ScaleMode::Center => "no",
    };

    let path_str = match path.to_str() {
        Some(s) => s,
        None => return,
    };

    if monitors.is_empty() {
        run_swww_img(path_str, None, resize_arg);
    } else {
        for monitor in monitors {
            run_swww_img(path_str, Some(monitor.as_str()), resize_arg);
        }
    }
}

fn run_swww_img(path: &str, monitor: Option<&str>, resize: &str) {
    let mut cmd = Command::new("swww");
    cmd.arg("img");

    if let Some(m) = monitor {
        cmd.args(["-o", m]);
    }

    cmd.args([
        "--resize", resize,
        "--transition-type", "fade",
        "--transition-duration", "0.5",
        path,
    ]);

    cmd.stdout(Stdio::null()).stderr(Stdio::null());

    match cmd.status() {
        Ok(s) if s.success() => info!("swww img applied: {}", path),
        Ok(s) => warn!("swww img exited with: {}", s),
        Err(e) => warn!("swww img failed: {}", e),
    }
}

/// Apply wallpaper via mpvpaper
pub fn apply_mpvpaper(
    path: &Path,
    monitors: &[String],
    audio: bool,
    state: &SharedState,
) {
    kill_awww();
    kill_mpvpaper(state);

    let path_str = match path.to_str() {
        Some(s) => s,
        None => return,
    };

    let mut mpv_opts = vec!["--loop"];
    if !audio {
        mpv_opts.push("--no-audio");
    }

    let monitors_to_use: Vec<String> = if monitors.is_empty() {
        get_all_monitor_names()
    } else {
        monitors.to_vec()
    };

    let mut st = state.lock().unwrap();

    for monitor in &monitors_to_use {
        let mut cmd = Command::new("mpvpaper");
        cmd.arg(monitor);
        cmd.args(["-o", &mpv_opts.join(" ")]);
        cmd.arg(path_str);
        cmd.stdout(Stdio::null()).stderr(Stdio::null());

        match cmd.spawn() {
            Ok(child) => {
                info!("mpvpaper started on {}", monitor);
                st.mpv_processes.push(child);
            }
            Err(e) => warn!("mpvpaper failed on {}: {}", monitor, e),
        }
    }
}

fn get_all_monitor_names() -> Vec<String> {
    crate::monitors::get_monitors()
        .into_iter()
        .map(|m| m.name)
        .collect()
}

/// Preview wallpaper (same as apply, but called during navigation)
pub fn preview_wallpaper(
    path: &Path,
    manager: Manager,
    monitors: &[String],
    scale: ScaleMode,
    audio: bool,
    state: &SharedState,
) {
    match manager {
        Manager::Awww => apply_awww(path, monitors, scale, state),
        Manager::Mpvpaper => apply_mpvpaper(path, monitors, audio, state),
    }
}

/// Get the currently active wallpaper path (from swww query)
pub fn get_current_awww_wallpaper(monitor: Option<&str>) -> Option<String> {
    let output = Command::new("swww")
        .args(["query"])
        .output()
        .ok()?;

    let text = String::from_utf8_lossy(&output.stdout);

    for line in text.lines() {
        if let Some(mon) = monitor {
            if !line.starts_with(mon) {
                continue;
            }
        }
        // Format: "monitor: image: /path/to/file"
        if let Some(pos) = line.find("image: ") {
            let path = line[pos + 7..].trim().to_string();
            if !path.is_empty() && path != "color: 000000" {
                return Some(path);
            }
        }
    }

    None
}

/// Restore a previously saved wallpaper
pub fn restore_wallpaper(
    path: &Path,
    manager: Manager,
    monitors: &[String],
    scale: ScaleMode,
    audio: bool,
    state: &SharedState,
) {
    if path.exists() {
        preview_wallpaper(path, manager, monitors, scale, audio, state);
    }
}
