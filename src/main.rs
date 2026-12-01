//! Wicker — a tiny GTK wallpaper picker for Hyprland.
//!
//! Launch it via a Hyprland keybind; it detects the live wallpaper daemon
//! (awww or mpvpaper), lets you scroll a 16:9 strip of previews (applied live),
//! pick a random one, switch daemon, and target one or all monitors.

mod app;
mod config;
mod daemon;
mod monitors;
mod thumbs;

use gtk::glib;
use gtk::prelude::*;
use gtk::Application;

const APP_ID: &str = "dev.wicker.Wicker";

fn main() -> glib::ExitCode {
    let app = Application::builder().application_id(APP_ID).build();
    app.connect_startup(|_| app::load_css());
    app.connect_activate(app::build_ui);
    // We handle our own CLI (none); don't let GTK choke on stray args.
    app.run_with_args::<&str>(&[])
}
