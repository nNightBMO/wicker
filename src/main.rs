mod config;
mod monitors;
mod thumbnail;
mod wallpaper;
mod ui;

use gtk::prelude::*;
use gtk::Application;

const APP_ID: &str = "io.github.wicker";

fn main() {
    env_logger::init();

    let app = Application::builder()
        .application_id(APP_ID)
        .build();

    app.connect_activate(|app| {
        ui::build_ui(app);
    });

    app.run();
}
