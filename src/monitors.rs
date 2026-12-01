//! Monitor discovery.
//!
//! The monitor selector cycles: `All -> focused -> other monitors -> All`.
//! We therefore need the list of outputs with the *focused* one first. The
//! focused monitor is treated as "the monitor the app is open on", which under
//! Hyprland is reliably the focused output at launch time.

use serde::Deserialize;
use std::process::Command;

#[derive(Debug, Deserialize)]
struct HyprMonitor {
    name: String,
    #[serde(default)]
    focused: bool,
}

/// Returns output names, focused monitor first. Falls back to GDK when Hyprland
/// is not available.
pub fn detect() -> Vec<String> {
    if let Some(list) = from_hyprctl() {
        if !list.is_empty() {
            return list;
        }
    }
    from_gdk()
}

fn from_hyprctl() -> Option<Vec<String>> {
    let out = Command::new("hyprctl")
        .args(["monitors", "-j"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let mons: Vec<HyprMonitor> = serde_json::from_slice(&out.stdout).ok()?;
    let mut names = Vec::with_capacity(mons.len());
    if let Some(f) = mons.iter().find(|m| m.focused) {
        names.push(f.name.clone());
    }
    for m in &mons {
        if !m.focused {
            names.push(m.name.clone());
        }
    }
    Some(names)
}

/// GDK fallback (order as reported; no focus information available).
fn from_gdk() -> Vec<String> {
    use gtk::prelude::*;

    let mut names = Vec::new();
    if let Some(display) = gtk::gdk::Display::default() {
        let monitors = display.monitors();
        for i in 0..monitors.n_items() {
            if let Some(obj) = monitors.item(i) {
                if let Ok(monitor) = obj.downcast::<gtk::gdk::Monitor>() {
                    if let Some(conn) = monitor.connector() {
                        names.push(conn.to_string());
                    }
                }
            }
        }
    }
    names
}
