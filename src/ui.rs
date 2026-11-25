use crate::config::{load_config, save_config, Config, Manager, ScaleMode};
use crate::monitors::get_monitors;
use crate::thumbnail::{load_thumbnail_async, new_cache, ThumbCache, ThumbResult};
use crate::wallpaper::{
    new_state, preview_wallpaper, restore_wallpaper, SharedState,
};
use gdk4::Key;
use gdk_pixbuf::Pixbuf;
use gtk::prelude::*;
use gtk::{
    Application, ApplicationWindow, Box as GtkBox, Button, CheckButton, DrawingArea,
    EventControllerKey, EventControllerScroll, EventControllerScrollFlags, GestureClick,
    Label, MenuButton, Orientation, Popover, ScrolledWindow, ToggleButton,
};
use gtk4_layer_shell::{Edge, Layer, LayerShell};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use log::{info, warn};

const THUMB_CENTER_W: i32 = 224;
const THUMB_CENTER_H: i32 = 126;
const THUMB_SIDE_W: i32 = 160;
const THUMB_SIDE_H: i32 = 90;
const PRELOAD_AHEAD: usize = 3;

// CSS for the dark terminal aesthetic
const CSS: &str = r#"
* {
    box-sizing: border-box;
}
window, .wicker-panel {
    background-color: #171719;
    border-top: 1px solid #333338;
}
.header {
    background-color: #171719;
    border-bottom: 1px solid #333338;
    padding: 8px 14px;
}
.app-name {
    font-family: "IBM Plex Mono", "Fira Mono", monospace;
    font-size: 13px;
    font-weight: 500;
    color: #a396f9;
    letter-spacing: 2px;
}
.folder-path {
    font-family: "IBM Plex Mono", "Fira Mono", monospace;
    font-size: 11px;
    color: #5a5a66;
}
.wicker-btn {
    font-family: "IBM Plex Mono", "Fira Mono", monospace;
    font-size: 11px;
    background-color: #1e1e21;
    color: #9898a4;
    border: 1px solid #333338;
    border-radius: 4px;
    padding: 3px 9px;
    min-height: 0;
    box-shadow: none;
}
.wicker-btn:hover {
    background-color: #26262a;
    color: #e8e8ec;
    border-color: #45454c;
}
.wicker-btn:focus {
    outline: none;
    box-shadow: none;
}
.manager-tab {
    font-family: "IBM Plex Mono", "Fira Mono", monospace;
    font-size: 11px;
    background-color: #0e0e0f;
    color: #5a5a66;
    border: 1px solid #333338;
    border-radius: 0;
    padding: 3px 11px;
    min-height: 0;
    box-shadow: none;
}
.manager-tab:first-child {
    border-radius: 4px 0 0 4px;
}
.manager-tab:last-child {
    border-radius: 0 4px 4px 0;
    border-left: none;
}
.manager-tab:checked, .manager-tab.active {
    background-color: #1e1a3a;
    color: #a396f9;
    font-weight: 500;
}
.manager-tab:focus {
    outline: none;
    box-shadow: none;
}
.thumb-area {
    background-color: #0e0e0f;
    padding: 12px 16px 10px;
}
.thumb-center {
    border: 2px solid #7c6af7;
    border-radius: 6px;
}
.thumb-side {
    border: 1px solid #333338;
    border-radius: 5px;
    opacity: 0.55;
}
.thumb-side:hover {
    opacity: 0.8;
}
.active-name {
    font-family: "IBM Plex Mono", "Fira Mono", monospace;
    font-size: 10px;
    color: #a396f9;
    background-color: rgba(14,14,15,0.88);
    border: 1px solid #7c6af7;
    border-radius: 3px;
    padding: 1px 6px;
}
.statusbar {
    background-color: #171719;
    border-top: 1px solid #333338;
    padding: 5px 14px;
}
.status-text {
    font-family: "IBM Plex Mono", "Fira Mono", monospace;
    font-size: 11px;
    color: #5a5a66;
}
.hint-text {
    font-family: "IBM Plex Mono", "Fira Mono", monospace;
    font-size: 11px;
    color: #a396f9;
    opacity: 0.7;
}
.settings-popover {
    background-color: #1e1e21;
    border: 1px solid #45454c;
    border-radius: 8px;
    padding: 4px;
}
.scale-btn {
    font-family: "IBM Plex Mono", "Fira Mono", monospace;
    font-size: 11px;
    background-color: #26262a;
    color: #9898a4;
    border: 1px solid #333338;
    border-radius: 4px;
    padding: 3px 9px;
    min-height: 0;
    box-shadow: none;
}
.scale-btn:checked {
    background-color: #1e1a3a;
    color: #a396f9;
    border-color: #7c6af7;
}
.scale-btn:focus {
    outline: none;
    box-shadow: none;
}
.popover-label {
    font-family: "IBM Plex Mono", "Fira Mono", monospace;
    font-size: 10px;
    color: #5a5a66;
    letter-spacing: 1px;
}
.monitor-check {
    font-family: "IBM Plex Mono", "Fira Mono", monospace;
    font-size: 12px;
    color: #9898a4;
}
button:focus {
    outline: none;
    box-shadow: none;
}
"#;

struct AppState {
    config: Config,
    wallpapers: Vec<PathBuf>,
    current_index: usize,
    monitors: Vec<crate::monitors::Monitor>,
    thumb_cache: ThumbCache,
    wallpaper_state: SharedState,
    original_wallpaper: Option<PathBuf>,
    applied: bool,
    last_enter_time: Option<std::time::Instant>,
}

pub fn build_ui(app: &Application) {
    // Load CSS
    let provider = gtk::CssProvider::new();
    provider.load_from_data(CSS);
    gtk::style_context_add_provider_for_display(
        &gdk4::Display::default().expect("No display"),
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );

    let config = load_config();
    let monitors = get_monitors();
    let wallpaper_state = new_state();
    let thumb_cache = new_cache();

    // Save original wallpaper for cancel/restore
    let original_wallpaper = crate::wallpaper::get_current_awww_wallpaper(
        monitors.first().map(|m| m.name.as_str()),
    )
    .map(PathBuf::from);

    let wallpapers = load_wallpapers(&config);

    // Find index of last wallpaper
    let current_index = config.last_wallpaper.as_ref()
        .and_then(|last| wallpapers.iter().position(|p| p == last))
        .unwrap_or(0);

    let state = Rc::new(RefCell::new(AppState {
        config: config.clone(),
        wallpapers,
        current_index,
        monitors,
        thumb_cache,
        wallpaper_state,
        original_wallpaper,
        applied: false,
        last_enter_time: None,
    }));

    // Create window
    let window = ApplicationWindow::builder()
        .application(app)
        .title("wicker")
        .build();

    // Layer shell setup
    window.init_layer_shell();
    window.set_layer(Layer::Top);
    window.set_anchor(Edge::Bottom, true);
    window.set_anchor(Edge::Left, true);
    window.set_anchor(Edge::Right, true);
    window.auto_exclusive_zone_enable();

    // Main vertical container
    let vbox = GtkBox::new(Orientation::Vertical, 0);
    vbox.add_css_class("wicker-panel");

    // ── Header ──────────────────────────────────────────────────────────────
    let header = build_header(&state, &window, app);
    vbox.append(&header);

    // ── Thumbnail grid ───────────────────────────────────────────────────────
    let (thumb_area, thumb_left, thumb_center, thumb_right, name_label) =
        build_thumb_area();
    vbox.append(&thumb_area);

    // ── Status bar ───────────────────────────────────────────────────────────
    let (statusbar, status_label, count_label) = build_statusbar(&state);
    vbox.append(&statusbar);

    window.set_child(Some(&vbox));

    // Initial thumbnail load
    refresh_thumbs(
        &state,
        &thumb_left,
        &thumb_center,
        &thumb_right,
        &name_label,
        &status_label,
        &count_label,
    );

    // ── Keyboard navigation ──────────────────────────────────────────────────
    let key_ctrl = EventControllerKey::new();
    {
        let state = Rc::clone(&state);
        let thumb_left = thumb_left.clone();
        let thumb_center = thumb_center.clone();
        let thumb_right = thumb_right.clone();
        let name_label = name_label.clone();
        let status_label = status_label.clone();
        let count_label = count_label.clone();
        let window = window.clone();

        key_ctrl.connect_key_pressed(move |_, key, _, _| {
            let handled = match key {
                Key::Left => { navigate(&state, -1); true }
                Key::Right => { navigate(&state, 1); true }
                Key::Up => { navigate(&state, -3); true }
                Key::Down => { navigate(&state, 3); true }
                Key::Return | Key::KP_Enter => {
                    handle_enter(&state, &window);
                    true
                }
                Key::Escape => {
                    handle_cancel(&state, &window);
                    true
                }
                _ => false,
            };

            if handled {
                refresh_thumbs(
                    &state,
                    &thumb_left,
                    &thumb_center,
                    &thumb_right,
                    &name_label,
                    &status_label,
                    &count_label,
                );
            }

            gtk::glib::Propagation::Proceed
        });
    }
    window.add_controller(key_ctrl);

    // ── Mouse scroll ─────────────────────────────────────────────────────────
    let scroll_ctrl = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
    {
        let state = Rc::clone(&state);
        let thumb_left = thumb_left.clone();
        let thumb_center = thumb_center.clone();
        let thumb_right = thumb_right.clone();
        let name_label = name_label.clone();
        let status_label = status_label.clone();
        let count_label = count_label.clone();

        scroll_ctrl.connect_scroll(move |_, _dx, dy| {
            let dir = if dy > 0.0 { 1 } else { -1 };
            navigate(&state, dir);
            refresh_thumbs(
                &state,
                &thumb_left,
                &thumb_center,
                &thumb_right,
                &name_label,
                &status_label,
                &count_label,
            );
            gtk::glib::Propagation::Stop
        });
    }
    window.add_controller(scroll_ctrl);

    // ── Double-click center thumb to apply ───────────────────────────────────
    {
        let state = Rc::clone(&state);
        let window = window.clone();
        let gesture = GestureClick::new();
        gesture.set_button(1);

        gesture.connect_released(move |_, n_press, _, _| {
            if n_press == 2 {
                handle_apply(&state, &window);
            }
        });
        thumb_center.add_controller(gesture);
    }

    // ── Side thumb click navigation ──────────────────────────────────────────
    {
        let state = Rc::clone(&state);
        let tl = thumb_left.clone();
        let tc = thumb_center.clone();
        let tr = thumb_right.clone();
        let nl = name_label.clone();
        let sl = status_label.clone();
        let cl = count_label.clone();
        let g = GestureClick::new();
        g.set_button(1);
        g.connect_released(move |_, _, _, _| {
            navigate(&state, -1);
            refresh_thumbs(&state, &tl, &tc, &tr, &nl, &sl, &cl);
        });
        thumb_left.add_controller(g);
    }
    {
        let state = Rc::clone(&state);
        let tl = thumb_left.clone();
        let tc = thumb_center.clone();
        let tr = thumb_right.clone();
        let nl = name_label.clone();
        let sl = status_label.clone();
        let cl = count_label.clone();
        let g = GestureClick::new();
        g.set_button(1);
        g.connect_released(move |_, _, _, _| {
            navigate(&state, 1);
            refresh_thumbs(&state, &tl, &tc, &tr, &nl, &sl, &cl);
        });
        thumb_right.add_controller(g);
    }

    // Connect close (ESC / window close = cancel)
    {
        let state = Rc::clone(&state);
        window.connect_close_request(move |win| {
            handle_cancel(&state, win);
            gtk::glib::Propagation::Proceed
        });
    }

    window.present();

    // Kick off initial preview
    {
        let st = state.borrow();
        if let Some(path) = st.wallpapers.get(st.current_index) {
            let manager = st.config.active_manager;
            let monitors: Vec<String> = st.config.selected_monitors.clone();
            let scale = st.config.scale_mode;
            let audio = st.config.audio_enabled;
            let wp_state = Arc::clone(&st.wallpaper_state);
            let path = path.clone();
            drop(st);
            preview_wallpaper(&path, manager, &monitors, scale, audio, &wp_state);
        }
    }
}

// ─── Navigation ─────────────────────────────────────────────────────────────

fn navigate(state: &Rc<RefCell<AppState>>, delta: i32) {
    let mut st = state.borrow_mut();
    let n = st.wallpapers.len();
    if n == 0 {
        return;
    }
    let new_idx = ((st.current_index as i64 + delta as i64).rem_euclid(n as i64)) as usize;
    st.current_index = new_idx;

    // Preview immediately
    if let Some(path) = st.wallpapers.get(new_idx) {
        let path = path.clone();
        let manager = st.config.active_manager;
        let monitors = st.config.selected_monitors.clone();
        let scale = st.config.scale_mode;
        let audio = st.config.audio_enabled;
        let wp_state = Arc::clone(&st.wallpaper_state);
        drop(st);
        preview_wallpaper(&path, manager, &monitors, scale, audio, &wp_state);
    }
}

fn handle_enter(state: &Rc<RefCell<AppState>>, window: &ApplicationWindow) {
    let now = std::time::Instant::now();
    let should_apply = {
        let st = state.borrow();
        st.last_enter_time
            .map(|t| now.duration_since(t).as_millis() < 500)
            .unwrap_or(false)
    };

    state.borrow_mut().last_enter_time = Some(now);

    if should_apply {
        handle_apply(state, window);
    }
}

fn handle_apply(state: &Rc<RefCell<AppState>>, window: &ApplicationWindow) {
    let mut st = state.borrow_mut();
    if let Some(path) = st.wallpapers.get(st.current_index).cloned() {
        st.config.last_wallpaper = Some(path.clone());
        st.applied = true;
        save_config(&st.config);
        info!("Applied wallpaper: {:?}", path);
    }
    drop(st);
    window.close();
}

fn handle_cancel(state: &Rc<RefCell<AppState>>, window: &ApplicationWindow) {
    let st = state.borrow();
    if st.applied {
        // Already applied in this session, just close
        drop(st);
        window.close();
        return;
    }

    // Restore original wallpaper
    if let Some(original) = st.original_wallpaper.clone() {
        let manager = st.config.active_manager;
        let monitors = st.config.selected_monitors.clone();
        let scale = st.config.scale_mode;
        let audio = st.config.audio_enabled;
        let wp_state = Arc::clone(&st.wallpaper_state);
        drop(st);
        restore_wallpaper(&original, manager, &monitors, scale, audio, &wp_state);
    } else {
        drop(st);
    }

    window.close();
}

// ─── UI builders ────────────────────────────────────────────────────────────

fn build_header(
    state: &Rc<RefCell<AppState>>,
    window: &ApplicationWindow,
    app: &Application,
) -> GtkBox {
    let header = GtkBox::new(Orientation::Horizontal, 10);
    header.add_css_class("header");
    header.set_hexpand(true);

    // App name
    let name = Label::new(Some("wicker"));
    name.add_css_class("app-name");
    header.append(&name);

    // Folder path
    let path_str = {
        let st = state.borrow();
        st.config.wallpaper_dir.as_ref()
            .and_then(|p| p.to_str())
            .unwrap_or("~/Pictures/Wallpapers")
            .to_string()
    };
    let folder_label = Label::new(Some(&path_str));
    folder_label.add_css_class("folder-path");
    folder_label.set_hexpand(true);
    folder_label.set_xalign(0.0);
    folder_label.set_ellipsize(gtk::pango::EllipsizeMode::Start);
    header.append(&folder_label);

    // Folder picker button
    {
        let state = Rc::clone(state);
        let folder_label = folder_label.clone();
        let btn = Button::with_label("📁 папка");
        btn.add_css_class("wicker-btn");
        btn.set_can_focus(false);
        let win = window.clone();

        btn.connect_clicked(move |_| {
            let dialog = gtk::FileDialog::new();
            dialog.set_title("Выбрать папку с обоями");
            dialog.set_modal(true);
            let state2 = Rc::clone(&state);
            let fl = folder_label.clone();
            dialog.select_folder(Some(&win), gio::Cancellable::NONE, move |result| {
                if let Ok(file) = result {
                    if let Some(path) = file.path() {
                        fl.set_text(path.to_str().unwrap_or(""));
                        let mut st = state2.borrow_mut();
                        st.config.wallpaper_dir = Some(path);
                        st.wallpapers = load_wallpapers(&st.config);
                        st.current_index = 0;
                        save_config(&st.config);
                    }
                }
            });
        });
        header.append(&btn);
    }

    // Monitor selector
    let mon_menu = build_monitor_selector(state);
    header.append(&mon_menu);

    // Manager tabs
    let manager_box = build_manager_tabs(state);
    header.append(&manager_box);

    // Settings button
    let settings_btn = build_settings_button(state);
    header.append(&settings_btn);

    header
}

fn build_monitor_selector(state: &Rc<RefCell<AppState>>) -> MenuButton {
    let btn = MenuButton::new();
    btn.add_css_class("wicker-btn");
    btn.set_can_focus(false);

    let st = state.borrow();
    let label_text = if st.config.selected_monitors.is_empty() {
        "все мониторы".to_string()
    } else {
        st.config.selected_monitors.join(", ")
    };
    btn.set_label(&label_text);

    let popover = Popover::new();
    let vbox = GtkBox::new(Orientation::Vertical, 4);
    vbox.set_margin_start(8);
    vbox.set_margin_end(8);
    vbox.set_margin_top(6);
    vbox.set_margin_bottom(6);

    for monitor in &st.monitors {
        let check = CheckButton::with_label(&format!("{} ({}×{})", monitor.name, monitor.width, monitor.height));
        check.add_css_class("monitor-check");
        check.set_can_focus(false);
        let is_selected = st.config.selected_monitors.contains(&monitor.name)
            || st.config.selected_monitors.is_empty();
        check.set_active(is_selected);

        let mon_name = monitor.name.clone();
        let state2 = Rc::clone(state);
        let btn2 = btn.clone();
        check.connect_toggled(move |c| {
            let mut st = state2.borrow_mut();
            if c.is_active() {
                if !st.config.selected_monitors.contains(&mon_name) {
                    st.config.selected_monitors.push(mon_name.clone());
                }
            } else {
                st.config.selected_monitors.retain(|m| m != &mon_name);
            }
            let lbl = if st.config.selected_monitors.is_empty() {
                "все мониторы".to_string()
            } else {
                st.config.selected_monitors.join(", ")
            };
            btn2.set_label(&lbl);
            save_config(&st.config);
        });

        vbox.append(&check);
    }

    drop(st);
    popover.set_child(Some(&vbox));
    btn.set_popover(Some(&popover));
    btn
}

fn build_manager_tabs(state: &Rc<RefCell<AppState>>) -> GtkBox {
    let hbox = GtkBox::new(Orientation::Horizontal, 0);

    let awww_btn = ToggleButton::with_label("awww");
    awww_btn.add_css_class("manager-tab");
    awww_btn.set_can_focus(false);

    let mpv_btn = ToggleButton::with_label("mpvpaper");
    mpv_btn.add_css_class("manager-tab");
    mpv_btn.set_can_focus(false);
    mpv_btn.set_group(Some(&awww_btn));

    {
        let st = state.borrow();
        match st.config.active_manager {
            Manager::Awww => awww_btn.set_active(true),
            Manager::Mpvpaper => mpv_btn.set_active(true),
        }
    }

    {
        let state2 = Rc::clone(state);
        awww_btn.connect_toggled(move |btn| {
            if btn.is_active() {
                let mut st = state2.borrow_mut();
                st.config.active_manager = Manager::Awww;
                // Reload wallpaper list for image formats
                st.wallpapers = load_wallpapers(&st.config);
                st.current_index = 0;
                save_config(&st.config);
            }
        });
    }
    {
        let state2 = Rc::clone(state);
        mpv_btn.connect_toggled(move |btn| {
            if btn.is_active() {
                let mut st = state2.borrow_mut();
                st.config.active_manager = Manager::Mpvpaper;
                st.wallpapers = load_wallpapers(&st.config);
                st.current_index = 0;
                save_config(&st.config);
            }
        });
    }

    hbox.append(&awww_btn);
    hbox.append(&mpv_btn);
    hbox
}

fn build_settings_button(state: &Rc<RefCell<AppState>>) -> MenuButton {
    let btn = MenuButton::new();
    btn.set_label("⚙");
    btn.add_css_class("wicker-btn");
    btn.set_can_focus(false);

    let popover = Popover::new();
    let vbox = GtkBox::new(Orientation::Vertical, 12);
    vbox.set_margin_start(10);
    vbox.set_margin_end(10);
    vbox.set_margin_top(10);
    vbox.set_margin_bottom(10);

    // Scale section
    let scale_label = Label::new(Some("МАСШТАБ"));
    scale_label.add_css_class("popover-label");
    scale_label.set_xalign(0.0);
    vbox.append(&scale_label);

    let scale_box = GtkBox::new(Orientation::Horizontal, 4);

    let fill_btn = ToggleButton::with_label("fill");
    fill_btn.add_css_class("scale-btn");
    fill_btn.set_can_focus(false);

    let fit_btn = ToggleButton::with_label("fit");
    fit_btn.add_css_class("scale-btn");
    fit_btn.set_can_focus(false);
    fit_btn.set_group(Some(&fill_btn));

    let center_btn = ToggleButton::with_label("center");
    center_btn.add_css_class("scale-btn");
    center_btn.set_can_focus(false);
    center_btn.set_group(Some(&fill_btn));

    {
        let st = state.borrow();
        match st.config.scale_mode {
            ScaleMode::Fill => fill_btn.set_active(true),
            ScaleMode::Fit => fit_btn.set_active(true),
            ScaleMode::Center => center_btn.set_active(true),
        }
    }

    {
        let state2 = Rc::clone(state);
        fill_btn.connect_toggled(move |b| {
            if b.is_active() {
                let mut st = state2.borrow_mut();
                st.config.scale_mode = ScaleMode::Fill;
                save_config(&st.config);
            }
        });
    }
    {
        let state2 = Rc::clone(state);
        fit_btn.connect_toggled(move |b| {
            if b.is_active() {
                let mut st = state2.borrow_mut();
                st.config.scale_mode = ScaleMode::Fit;
                save_config(&st.config);
            }
        });
    }
    {
        let state2 = Rc::clone(state);
        center_btn.connect_toggled(move |b| {
            if b.is_active() {
                let mut st = state2.borrow_mut();
                st.config.scale_mode = ScaleMode::Center;
                save_config(&st.config);
            }
        });
    }

    scale_box.append(&fill_btn);
    scale_box.append(&fit_btn);
    scale_box.append(&center_btn);
    vbox.append(&scale_box);

    // Audio section (for mpvpaper)
    let audio_label = Label::new(Some("ВИДЕО"));
    audio_label.add_css_class("popover-label");
    audio_label.set_xalign(0.0);
    vbox.append(&audio_label);

    let audio_row = GtkBox::new(Orientation::Horizontal, 8);
    let audio_text = Label::new(Some("звук"));
    audio_text.add_css_class("status-text");
    audio_text.set_xalign(0.0);
    audio_text.set_hexpand(true);

    let audio_check = CheckButton::new();
    audio_check.set_can_focus(false);
    {
        let st = state.borrow();
        audio_check.set_active(st.config.audio_enabled);
    }
    {
        let state2 = Rc::clone(state);
        audio_check.connect_toggled(move |c| {
            let mut st = state2.borrow_mut();
            st.config.audio_enabled = c.is_active();
            save_config(&st.config);
        });
    }

    audio_row.append(&audio_text);
    audio_row.append(&audio_check);
    vbox.append(&audio_row);

    popover.set_child(Some(&vbox));
    btn.set_popover(Some(&popover));
    btn
}

fn build_thumb_area() -> (GtkBox, DrawingArea, DrawingArea, DrawingArea, Label) {
    let hbox = GtkBox::new(Orientation::Horizontal, 12);
    hbox.add_css_class("thumb-area");
    hbox.set_halign(gtk::Align::Center);

    // Left thumbnail
    let left = DrawingArea::new();
    left.set_size_request(THUMB_SIDE_W, THUMB_SIDE_H);
    left.add_css_class("thumb-side");
    left.set_cursor_from_name(Some("pointer"));

    // Center container with name overlay
    let center_wrap = GtkBox::new(Orientation::Vertical, 4);
    center_wrap.set_halign(gtk::Align::Center);

    let center = DrawingArea::new();
    center.set_size_request(THUMB_CENTER_W, THUMB_CENTER_H);
    center.add_css_class("thumb-center");

    let name_label = Label::new(Some(""));
    name_label.add_css_class("active-name");
    name_label.set_halign(gtk::Align::Center);

    center_wrap.append(&center);
    center_wrap.append(&name_label);

    // Right thumbnail
    let right = DrawingArea::new();
    right.set_size_request(THUMB_SIDE_W, THUMB_SIDE_H);
    right.add_css_class("thumb-side");
    right.set_cursor_from_name(Some("pointer"));

    hbox.append(&left);
    hbox.append(&center_wrap);
    hbox.append(&right);

    (hbox, left, center, right, name_label)
}

fn build_statusbar(state: &Rc<RefCell<AppState>>) -> (GtkBox, Label, Label) {
    let hbox = GtkBox::new(Orientation::Horizontal, 0);
    hbox.add_css_class("statusbar");

    let left = GtkBox::new(Orientation::Horizontal, 12);
    left.set_hexpand(true);

    let status_label = Label::new(Some("● awww running"));
    status_label.add_css_class("status-text");
    left.append(&status_label);

    let st = state.borrow();
    let count_text = format!(
        "{} / {} файлов",
        st.current_index + 1,
        st.wallpapers.len()
    );
    let count_label = Label::new(Some(&count_text));
    count_label.add_css_class("status-text");
    left.append(&count_label);

    hbox.append(&left);

    let hint = Label::new(Some("↵↵ применить · esc отмена"));
    hint.add_css_class("hint-text");
    hbox.append(&hint);

    (hbox, status_label, count_label)
}

// ─── Thumbnail rendering ─────────────────────────────────────────────────────

fn refresh_thumbs(
    state: &Rc<RefCell<AppState>>,
    left: &DrawingArea,
    center: &DrawingArea,
    right: &DrawingArea,
    name_label: &Label,
    status_label: &Label,
    count_label: &Label,
) {
    let st = state.borrow();
    let n = st.wallpapers.len();
    if n == 0 {
        name_label.set_text("нет файлов");
        count_label.set_text("0 / 0 файлов");
        return;
    }

    let idx = st.current_index;
    let left_idx = idx.checked_sub(1).unwrap_or(n - 1);
    let right_idx = (idx + 1) % n;

    let left_path = st.wallpapers[left_idx].clone();
    let center_path = st.wallpapers[idx].clone();
    let right_path = st.wallpapers[right_idx].clone();

    let center_name = center_path.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_string();

    name_label.set_text(&center_name);

    let manager_str = format!("● {} running", st.config.active_manager.as_str());
    status_label.set_text(&manager_str);
    count_label.set_text(&format!("{} / {} файлов", idx + 1, n));

    // Preload ahead
    for i in 1..=PRELOAD_AHEAD {
        let ahead_path = st.wallpapers[(idx + i) % n].clone();
        let cache = Arc::clone(&st.thumb_cache);
        load_thumbnail_async(ahead_path, cache, |_, _| {});
    }

    drop(st);

    // Draw each area
    set_drawing_area_pixbuf(left, left_path, THUMB_SIDE_W, THUMB_SIDE_H, Rc::clone(state));
    set_drawing_area_pixbuf(center, center_path, THUMB_CENTER_W, THUMB_CENTER_H, Rc::clone(state));
    set_drawing_area_pixbuf(right, right_path, THUMB_SIDE_W, THUMB_SIDE_H, Rc::clone(state));
}

fn set_drawing_area_pixbuf(
    area: &DrawingArea,
    path: PathBuf,
    w: i32,
    h: i32,
    state: Rc<RefCell<AppState>>,
) {
    // Check cache
    let maybe_pixbuf = {
        let st = state.borrow();
        let cache = st.thumb_cache.lock().unwrap();
        cache.get(&path).cloned()
    };

    match maybe_pixbuf {
        Some(ThumbResult::Loaded(pb)) => {
            draw_pixbuf_on_area(area, pb);
        }
        Some(ThumbResult::Failed) => {
            draw_placeholder(area, w, h);
        }
        None => {
            // Schedule async load
            let area_clone = area.clone();
            let cache = {
                let st = state.borrow();
                Arc::clone(&st.thumb_cache)
            };

            load_thumbnail_async(path.clone(), cache, move |loaded_path, result| {
                match result {
                    ThumbResult::Loaded(pb) => draw_pixbuf_on_area(&area_clone, pb),
                    ThumbResult::Failed => draw_placeholder(&area_clone, w, h),
                }
            });

            draw_placeholder(area, w, h);
        }
    }
}

fn draw_pixbuf_on_area(area: &DrawingArea, pb: Pixbuf) {
    area.set_draw_func(move |_, cr, width, height| {
        let pb_w = pb.width() as f64;
        let pb_h = pb.height() as f64;
        let scale_x = width as f64 / pb_w;
        let scale_y = height as f64 / pb_h;
        let scale = f64::max(scale_x, scale_y);

        let draw_w = pb_w * scale;
        let draw_h = pb_h * scale;
        let off_x = (width as f64 - draw_w) / 2.0;
        let off_y = (height as f64 - draw_h) / 2.0;

        cr.save().unwrap();
        cr.rectangle(0.0, 0.0, width as f64, height as f64);
        cr.clip();
        cr.scale(scale, scale);
        cr.set_source_pixbuf(&pb, off_x / scale, off_y / scale);
        let _ = cr.paint();
        cr.restore().unwrap();
    });
    area.queue_draw();
}

fn draw_placeholder(area: &DrawingArea, _w: i32, _h: i32) {
    area.set_draw_func(move |_, cr, width, height| {
        cr.set_source_rgb(0.12, 0.12, 0.13);
        let _ = cr.paint();

        cr.set_source_rgb(0.35, 0.35, 0.40);
        cr.set_line_width(1.0);
        let cx = width as f64 / 2.0;
        let cy = height as f64 / 2.0;
        let r = 10.0f64;
        cr.arc(cx, cy, r, 0.0, std::f64::consts::TAU);
        let _ = cr.stroke();
    });
    area.queue_draw();
}

// ─── File loading ─────────────────────────────────────────────────────────────

pub fn load_wallpapers(config: &Config) -> Vec<PathBuf> {
    let dir = match &config.wallpaper_dir {
        Some(d) => d.clone(),
        None => {
            // Default to ~/Pictures/Wallpapers
            let mut p = dirs::picture_dir().unwrap_or_else(|| PathBuf::from("."));
            p.push("Wallpapers");
            p
        }
    };

    let exts = config.active_manager.supported_extensions();

    let mut files = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() {
                if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
                    if exts.iter().any(|&e| e.eq_ignore_ascii_case(ext)) {
                        files.push(path);
                    }
                }
            }
        }
    }

    files.sort();
    files
}
