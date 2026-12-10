//! GTK UI and application wiring.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::gdk;
use gtk::gio;
use gtk::glib;
use gtk::pango;
use gtk::prelude::*;
use gtk::{
    Align, Application, ApplicationWindow, Box as GtkBox, Button, ContentFit, EventControllerKey,
    EventControllerScroll, EventControllerScrollFlags, FileDialog, GestureClick, Label, Orientation,
    Overflow, Picture, PropagationPhase,
};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::config::Config;
use crate::daemon::{self, Applier, Category, Fit, Kind, Target, Transition, WallpaperDaemon};
use crate::thumbs;

// Three 16:9 tiles across an 850px window, with breathing room below the strip.
const TILE_W: i32 = 228;
const TILE_H: i32 = 128;
const WIN_W: i32 = 850;
const WIN_H: i32 = 200;
const DOUBLE_ENTER: Duration = Duration::from_millis(350);

/// Length of an ordinary (navigated) transition while animations are on.
/// Kept short so scrolling through the strip stays snappy.
const TRANSITION_NAV: f64 = 0.5;
/// Length of the showy transitions: the Random button, the roulette landing
/// and the daemon switch — these animate regardless of the toggle.
const TRANSITION_SHOWY: f64 = 1.5;

struct State {
    config: Config,
    files: Vec<PathBuf>,
    selected: usize,
    daemon: Box<dyn WallpaperDaemon>,
    /// Output names, focused monitor first.
    monitors: Vec<String>,
    /// 0 == All; otherwise `monitors[target_idx - 1]`.
    target_idx: usize,
    /// How images are fitted to the screen.
    fit: Fit,
}

struct Ui {
    window: ApplicationWindow,
    path_label: Label,
    daemon_btn: Button,
    monitor_btn: Button,
    fit_btn: Button,
    tiles: [Picture; 3],
}

/// Small FIFO-evicting cache of decoded textures, keyed by source file path.
/// Bounds memory on huge folders (each 640px texture is a few MB decoded).
struct TexCache {
    map: HashMap<PathBuf, gdk::Texture>,
    order: VecDeque<PathBuf>,
    cap: usize,
}

impl TexCache {
    fn new(cap: usize) -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
            cap,
        }
    }

    fn get(&self, key: &Path) -> Option<&gdk::Texture> {
        self.map.get(key)
    }

    fn insert(&mut self, key: PathBuf, tex: gdk::Texture) {
        if self.map.insert(key.clone(), tex).is_none() {
            self.order.push_back(key);
            while self.order.len() > self.cap {
                if let Some(old) = self.order.pop_front() {
                    self.map.remove(&old);
                }
            }
        }
    }

    fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
    }
}

struct App {
    state: RefCell<State>,
    ui: Ui,
    applier: Applier,
    /// True when the window is pinned via layer-shell (keyboard is grabbed).
    pinned: bool,
    /// Sender feeding the bounded thumbnail worker pool.
    thumb_tx: async_channel::Sender<thumbs::Job>,
    /// Decoded textures keyed by *source* file path.
    tex_cache: RefCell<TexCache>,
    /// Files whose thumbnail is being generated, with the tiles awaiting them.
    pending: RefCell<HashMap<PathBuf, Vec<(Picture, u64)>>>,
    /// Bumped on every `refresh` so stale async loads can't touch the strip.
    gen: Cell<u64>,
    /// Timestamp of the last Enter press, for double-press detection.
    last_enter: Cell<Option<Instant>>,
    /// A roulette spin is currently running.
    spinning: Cell<bool>,
    /// A single Random click is waiting to see if a double-click follows.
    pending_random: Cell<bool>,
}

/// Load global CSS once at startup.
pub fn load_css() {
    let provider = gtk::CssProvider::new();
    provider.load_from_string(
        "
        window { background-color: #1e1e2e; }
        .header { padding: 6px 10px; }
        .app-title { font-weight: bold; color: #cdd6f4; margin-right: 4px; }
        .path { color: #a6adc8; font-size: 0.9em; }
        button { min-height: 0; padding: 2px 10px; }
        .tile { border-radius: 8px; background-color: #313244; }
        .tile.selected { box-shadow: inset 0 0 0 3px #89b4fa; }
        ",
    );
    if let Some(display) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

pub fn build_ui(gapp: &Application) {
    // ---- initial state ------------------------------------------------------
    let config = Config::load();
    let pinned = config.pin_bottom_center;
    // The front engine (xwww) opens by default; the classic pair restores the
    // user's choice and falls back to live detection for configs written
    // before the field existed. Missing binaries are not an error here — they
    // simply fail when first used.
    let daemon: Box<dyn WallpaperDaemon> = if config.video_mode {
        Box::new(daemon::Xwww::new(config.category))
    } else {
        match config.daemon {
            Some(kind) => daemon::make(kind),
            None => daemon::detect(),
        }
    };
    if let Err(e) = daemon.ensure_running() {
        eprintln!("wicker: {} not ready: {e:#}", daemon.label());
    }
    let monitors = crate::monitors::detect();
    let files = scan(&config.wallpaper_dir, daemon.as_ref());
    let selected = initial_selection(&files, daemon.as_ref(), &monitors);

    let window = ApplicationWindow::builder()
        .application(gapp)
        .title("Wicker")
        .default_width(WIN_W)
        .default_height(WIN_H)
        .resizable(false)
        .build();

    // ---- pin to the very bottom-center of the screen via wlr-layer-shell ----
    if pinned {
        window.init_layer_shell();
        window.set_layer(Layer::Top);
        // Anchoring only the bottom edge keeps the surface horizontally centered.
        window.set_anchor(Edge::Bottom, true);
        window.set_margin(Edge::Bottom, 0);
        window.set_keyboard_mode(KeyboardMode::Exclusive);
        window.set_size_request(WIN_W, WIN_H);
    }

    // ---- header widgets -----------------------------------------------------
    let title = Label::new(Some("Wicker"));
    title.add_css_class("app-title");

    let path_label = Label::new(None);
    path_label.set_ellipsize(pango::EllipsizeMode::Start);
    path_label.set_max_width_chars(48);
    path_label.set_xalign(0.0);
    path_label.add_css_class("path");

    let random_btn = Button::with_label("Random");
    let fit_btn = Button::with_label(config.fit.label());
    let anim_btn = Button::with_label(anim_label(config.animations));
    let browse_btn = Button::with_label("Browse");
    let monitor_btn = Button::with_label("All");
    let daemon_btn = Button::with_label(engine_label(
        config.video_mode,
        config.category,
        daemon.label(),
    ));

    let header = GtkBox::new(Orientation::Horizontal, 8);
    header.add_css_class("header");
    header.append(&title);
    header.append(&path_label);
    header.append(&random_btn);
    let spacer = GtkBox::new(Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    header.append(&spacer);
    // Right group, left-to-right: Fit, Anim, Browse, Monitor, Daemon.
    header.append(&fit_btn);
    header.append(&anim_btn);
    header.append(&browse_btn);
    header.append(&monitor_btn);
    header.append(&daemon_btn);

    // ---- wallpaper strip ----------------------------------------------------
    let strip = GtkBox::new(Orientation::Horizontal, 8);
    strip.set_halign(Align::Center);
    strip.set_valign(Align::Center);
    strip.set_vexpand(true);
    strip.set_margin_top(4);
    strip.set_margin_bottom(16); // breathing room under the list
    strip.set_margin_start(8);
    strip.set_margin_end(8);

    let tiles: [Picture; 3] = std::array::from_fn(|_| {
        let p = Picture::new();
        p.set_content_fit(ContentFit::Cover);
        p.set_size_request(TILE_W, TILE_H);
        p.set_overflow(Overflow::Hidden);
        p.add_css_class("tile");
        p
    });
    tiles[1].add_css_class("selected");
    for t in &tiles {
        strip.append(t);
    }

    let root = GtkBox::new(Orientation::Vertical, 0);
    root.append(&header);
    root.append(&strip);
    window.set_child(Some(&root));

    let (thumb_tx, thumb_rx) = thumbs::spawn_pool();

    let app = Rc::new(App {
        state: RefCell::new(State {
            // Read from the config before it is moved in below.
            fit: config.fit,
            config,
            files,
            selected,
            daemon,
            monitors,
            target_idx: 0,
        }),
        ui: Ui {
            window: window.clone(),
            path_label,
            daemon_btn,
            monitor_btn,
            fit_btn,
            tiles,
        },
        applier: Applier::new(),
        pinned,
        thumb_tx,
        tex_cache: RefCell::new(TexCache::new(96)),
        pending: RefCell::new(HashMap::new()),
        gen: Cell::new(0),
        last_enter: Cell::new(None),
        spinning: Cell::new(false),
        pending_random: Cell::new(false),
    });

    // ---- drive thumbnail results back onto the strip (single main-thread loop)
    glib::spawn_future_local({
        let weak = Rc::downgrade(&app);
        async move {
            while let Ok((file, thumb)) = thumb_rx.recv().await {
                let Some(app) = weak.upgrade() else { break };
                app.on_thumb_ready(file, thumb);
                // Yield so a burst of ready thumbnails can't monopolise the loop.
                glib::timeout_future(Duration::from_millis(0)).await;
            }
        }
    });

    // ---- button signals -----------------------------------------------------
    random_btn.connect_clicked({
        let app = app.clone();
        move |_| app.on_random_click()
    });
    app.ui.monitor_btn.connect_clicked({
        let app = app.clone();
        move |_| app.cycle_monitor()
    });
    // The engine button: a plain click cycles inside the current engine group
    // (the xwww category up front, the classic pair otherwise), while
    // Shift+click swaps the groups. Captured on press so the held Shift is
    // still part of the event's modifier state.
    let engine_gesture = GestureClick::new();
    engine_gesture.set_propagation_phase(PropagationPhase::Capture);
    engine_gesture.connect_released({
        let app = app.clone();
        move |gesture, n_press, _, _| {
            if n_press != 1 {
                return;
            }
            let shift = gesture
                .current_event_state()
                .contains(gdk::ModifierType::SHIFT_MASK);
            app.on_engine_click(shift);
        }
    });
    app.ui.daemon_btn.add_controller(engine_gesture);
    app.ui.fit_btn.connect_clicked({
        let app = app.clone();
        move |_| app.cycle_fit()
    });
    anim_btn.connect_clicked({
        let app = app.clone();
        let btn = anim_btn.clone();
        move |_| btn.set_label(anim_label(app.toggle_animations()))
    });
    browse_btn.connect_clicked({
        let app = app.clone();
        move |_| app.browse()
    });

    // ---- tile clicks: sides swipe; double-click center previews (mpv) -------
    for (i, tile) in app.ui.tiles.iter().enumerate() {
        let gesture = GestureClick::new();
        let app = app.clone();
        gesture.connect_released(move |_, n_press, _, _| match i {
            0 if n_press == 1 => app.navigate(-1),
            2 if n_press == 1 => app.navigate(1),
            1 if n_press >= 2 => app.preview(),
            _ => {}
        });
        tile.add_controller(gesture);
    }

    // ---- mouse wheel: down -> next (right), up -> previous (left) -----------
    let scroll = EventControllerScroll::new(EventControllerScrollFlags::BOTH_AXES);
    scroll.connect_scroll({
        let app = app.clone();
        move |_, dx, dy| {
            let delta = if dy != 0.0 { dy } else { dx };
            if delta > 0.0 {
                app.navigate(1);
            } else if delta < 0.0 {
                app.navigate(-1);
            }
            glib::Propagation::Stop
        }
    });
    window.add_controller(scroll);

    // ---- keyboard navigation (capture phase so arrows never move focus) -----
    let keys = EventControllerKey::new();
    keys.set_propagation_phase(PropagationPhase::Capture);
    keys.connect_key_pressed({
        let app = app.clone();
        move |_, key, _, _| {
            match key {
                gdk::Key::Left => app.navigate(-1),
                gdk::Key::Right => app.navigate(1),
                gdk::Key::Up => app.navigate(-3),
                gdk::Key::Down => app.navigate(3),
                gdk::Key::Return | gdk::Key::KP_Enter => app.on_enter(),
                // Match the physical R key across layouts (Latin r / Cyrillic к).
                gdk::Key::r | gdk::Key::R | gdk::Key::Cyrillic_ka | gdk::Key::Cyrillic_KA => {
                    app.start_roulette()
                }
                gdk::Key::Escape => app.ui.window.close(),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        }
    });
    window.add_controller(keys);

    app.refresh();
    window.present();
}

impl App {
    fn target(&self, st: &State) -> Target {
        if st.target_idx == 0 {
            Target::All
        } else {
            st.monitors
                .get(st.target_idx - 1)
                .cloned()
                .map(Target::Output)
                .unwrap_or(Target::All)
        }
    }

    /// Redraw the strip and header labels from current state.
    fn refresh(self: &Rc<Self>) {
        let st = self.state.borrow();

        self.ui
            .path_label
            .set_text(&display_dir(&st.config.wallpaper_dir));
        self.ui.daemon_btn.set_label(engine_label(
            st.config.video_mode,
            st.config.category,
            st.daemon.label(),
        ));
        self.ui.fit_btn.set_label(st.fit.label());
        let mon = if st.target_idx == 0 {
            "All".to_string()
        } else {
            st.monitors
                .get(st.target_idx - 1)
                .cloned()
                .unwrap_or_else(|| "All".to_string())
        };
        self.ui.monitor_btn.set_label(&mon);

        let gen = self.gen.get().wrapping_add(1);
        self.gen.set(gen);

        let len = st.files.len();
        if len == 0 {
            for t in &self.ui.tiles {
                t.set_paintable(None::<&gdk::Texture>);
            }
            return;
        }

        let sel = st.selected as isize;
        let n = len as isize;
        // Visible tiles, wrapping around the ends so there are no empty slots.
        for (i, tile) in self.ui.tiles.iter().enumerate() {
            let idx = (sel - 1 + i as isize).rem_euclid(n) as usize;
            self.request(Some(tile.clone()), st.files[idx].clone(), gen);
        }
        // Prefetch the next tiles on each side to stay ahead of scrolling.
        for d in [-2isize, 2] {
            let idx = (sel + d).rem_euclid(n) as usize;
            self.request(None, st.files[idx].clone(), gen);
        }
    }

    /// Show `file` on `tile` (or just warm the cache when `tile` is `None`).
    /// Cache hits are instant; misses are queued to the worker pool and swapped
    /// in by [`Self::on_thumb_ready`] when the thumbnail is generated.
    fn request(&self, tile: Option<Picture>, file: PathBuf, gen: u64) {
        if let Some(tex) = self.tex_cache.borrow().get(&file) {
            if let Some(t) = &tile {
                t.set_paintable(Some(tex));
            }
            return;
        }
        if let Some(t) = &tile {
            t.set_paintable(None::<&gdk::Texture>);
        }

        // Coalesce: queue a file for generation only once; extra requests just
        // register another waiting tile. The `pending` borrow is released before
        // touching the channel so nothing can possibly re-enter it.
        let queue = {
            let mut pending = self.pending.borrow_mut();
            match pending.get_mut(&file) {
                Some(waiters) => {
                    if let Some(t) = tile {
                        waiters.push((t, gen));
                    }
                    false
                }
                None => {
                    pending.insert(file.clone(), tile.map(|t| vec![(t, gen)]).unwrap_or_default());
                    true
                }
            }
        };
        if queue {
            let _ = self.thumb_tx.send_blocking(file);
        }
    }

    /// A thumbnail finished generating: decode it once, cache it, and hand it to
    /// every tile still waiting for it (whose `gen` is still current).
    fn on_thumb_ready(&self, file: PathBuf, thumb: Option<PathBuf>) {
        let waiters = self.pending.borrow_mut().remove(&file).unwrap_or_default();
        let Some(path) = thumb else { return };
        let Ok(tex) = gdk::Texture::from_filename(&path) else {
            return;
        };
        self.tex_cache.borrow_mut().insert(file, tex.clone());
        let cur = self.gen.get();
        for (tile, g) in waiters {
            if g == cur {
                tile.set_paintable(Some(&tex));
            }
        }
    }

    /// Queue the selected wallpaper for the current target (non-blocking).
    fn apply(&self, transition: Transition) {
        let st = self.state.borrow();
        if st.files.is_empty() {
            return;
        }
        let kind = st.daemon.kind();
        let target = self.target(&st);
        let file = st.files[st.selected].clone();
        self.applier.submit(kind, target, file, st.fit, transition);
    }

    /// How an ordinary wallpaper change is presented: a random awww animation
    /// while the toggle is on, an instant switch otherwise.
    fn nav_transition(&self) -> Transition {
        if self.state.borrow().config.animations {
            Transition::Random {
                duration: TRANSITION_NAV,
            }
        } else {
            Transition::Instant
        }
    }

    /// The showy transition used by Random / roulette / daemon switch: always
    /// animated, never affected by the animations toggle.
    fn showy_transition() -> Transition {
        Transition::Random {
            duration: TRANSITION_SHOWY,
        }
    }

    /// Move the selection by `delta` (cyclically). Image wallpapers preview
    /// live; live (mpv) wallpapers only preview on demand (Enter /
    /// double-click) — unless animations are on, which opts them into the
    /// same live preview (mpvpaper itself always switches instantly).
    fn navigate(self: &Rc<Self>, delta: isize) {
        if self.spinning.get() || !self.shift_selection(delta) {
            return;
        }
        self.refresh();
        let st = self.state.borrow();
        // Both awww-family engines preview live; mpvpaper waits for Enter —
        // unless animations are on, which opts it into live preview too.
        let previews = matches!(st.daemon.kind(), Kind::Awww | Kind::Xwww)
            || st.config.animations;
        drop(st);
        if previews {
            self.apply(self.nav_transition());
        }
    }

    /// Explicitly preview the centered wallpaper (Enter / center double-click).
    fn preview(&self) {
        self.apply(self.nav_transition());
    }

    /// Enter previews; a quick second Enter closes (keeping the wallpaper).
    fn on_enter(self: &Rc<Self>) {
        if self.spinning.get() {
            return;
        }
        let now = Instant::now();
        if self
            .last_enter
            .get()
            .is_some_and(|t| now.duration_since(t) < DOUBLE_ENTER)
        {
            self.ui.window.close();
        } else {
            self.last_enter.set(Some(now));
            self.preview();
        }
    }

    /// Cyclically move the selection; returns true if it actually changed.
    fn shift_selection(&self, delta: isize) -> bool {
        let mut st = self.state.borrow_mut();
        let n = st.files.len() as isize;
        if n == 0 {
            return false;
        }
        let next = (st.selected as isize + delta).rem_euclid(n) as usize;
        if next == st.selected {
            return false;
        }
        st.selected = next;
        true
    }

    fn random(self: &Rc<Self>) {
        if self.spinning.get() {
            return;
        }
        {
            let mut st = self.state.borrow_mut();
            if st.files.is_empty() {
                return;
            }
            st.selected = rand_index(st.files.len());
        }
        self.refresh();
        self.apply(Self::showy_transition());
    }

    /// Random button click: a lone click picks a random wallpaper, a quick
    /// double-click starts the roulette spin. We defer the single action briefly
    /// to see whether a second click arrives.
    fn on_random_click(self: &Rc<Self>) {
        if self.spinning.get() {
            return;
        }
        if self.pending_random.replace(false) {
            // Second click within the window → roulette.
            self.start_roulette();
        } else {
            self.pending_random.set(true);
            let app = self.clone();
            glib::timeout_add_local_once(Duration::from_millis(280), move || {
                if app.pending_random.replace(false) {
                    app.random();
                }
            });
        }
    }

    /// Spin the strip for 3s, decelerating (ease-out), landing on a random
    /// wallpaper. The spin starts from a random index so the landing — reached
    /// after a fixed number of steps — is uniformly random.
    fn start_roulette(self: &Rc<Self>) {
        if self.spinning.get() {
            return;
        }
        let len = self.state.borrow().files.len();
        if len < 2 {
            self.random();
            return;
        }
        self.state.borrow_mut().selected = rand_index(len);
        self.spinning.set(true);
        self.tick_roulette(Instant::now());
    }

    fn tick_roulette(self: &Rc<Self>, start: Instant) {
        self.shift_selection(1);
        self.refresh();

        const DUR_MS: f64 = 3000.0;
        let elapsed = start.elapsed().as_secs_f64() * 1000.0;
        if elapsed >= DUR_MS {
            self.spinning.set(false);
            self.apply(Self::showy_transition()); // land: set the wallpaper with a nice transition
            return;
        }
        // Step delay grows quadratically with progress: fast start, slow finish.
        let f = elapsed / DUR_MS;
        let delay = 24.0 + (330.0 - 24.0) * f * f;
        let app = self.clone();
        glib::timeout_add_local_once(Duration::from_millis(delay as u64), move || {
            app.tick_roulette(start);
        });
    }

    fn cycle_monitor(self: &Rc<Self>) {
        {
            let mut st = self.state.borrow_mut();
            let count = (st.monitors.len() + 1) as isize;
            st.target_idx = ((st.target_idx as isize + 1).rem_euclid(count)) as usize;
        }
        self.refresh();
    }

    fn cycle_fit(self: &Rc<Self>) {
        let fit = {
            let mut st = self.state.borrow_mut();
            st.fit = st.fit.next();
            // Persist, so the chosen mode is still there on the next launch.
            st.config.fit = st.fit;
            st.config.save();
            st.fit
        };
        self.ui.fit_btn.set_label(fit.label());
        // Re-apply so the new fit takes effect immediately.
        self.apply(self.nav_transition());
    }

    /// Flip the animations toggle (persisted), returning its new state so the
    /// caller can update the button label — the same pattern as `cycle_fit`.
    fn toggle_animations(&self) -> bool {
        let mut st = self.state.borrow_mut();
        st.config.animations = !st.config.animations;
        st.config.save();
        st.config.animations
    }

    fn toggle_daemon(self: &Rc<Self>) {
        {
            let mut st = self.state.borrow_mut();
            let new_kind = st.daemon.kind().toggled();
            st.daemon.stop();
            let nd = daemon::make(new_kind);
            if let Err(e) = nd.ensure_running() {
                eprintln!("wicker: failed to start {}: {e:#}", new_kind.label());
            }
            st.daemon = nd;
            // Persist the choice so the next launch opens on this daemon.
            st.config.daemon = Some(new_kind);
            st.config.save();
            st.files = scan(&st.config.wallpaper_dir, st.daemon.as_ref());
            st.selected = initial_selection(&st.files, st.daemon.as_ref(), &st.monitors);
        }
        self.refresh();
        // Start showing something with the freshly-started daemon.
        self.apply(Self::showy_transition());
    }

    /// The engine button: a plain click cycles within the current engine
    /// group — the xwww category up front, the classic pair otherwise —
    /// while Shift+click swaps the groups.
    fn on_engine_click(self: &Rc<Self>, shift: bool) {
        if shift {
            self.toggle_engine();
        } else if self.state.borrow().config.video_mode {
            self.cycle_category();
        } else {
            self.toggle_daemon();
        }
    }

    /// Cycle xwww's file category (pic → vid → all) exactly like the classic
    /// pair cycles its backends. The daemon keeps running — only the list
    /// changes, so no stop/start is involved.
    fn cycle_category(self: &Rc<Self>) {
        {
            let mut st = self.state.borrow_mut();
            st.config.category = st.config.category.next();
            st.config.save();
            st.daemon = Box::new(daemon::Xwww::new(st.config.category));
            st.files = scan(&st.config.wallpaper_dir, st.daemon.as_ref());
            st.selected = initial_selection(&st.files, st.daemon.as_ref(), &st.monitors);
        }
        self.refresh();
        self.apply(Self::showy_transition());
    }

    /// Swap between the two engine groups: the front xwww (pic/vid/all) and
    /// the classic awww ⇄ mpvpaper pair. The running daemon is stopped first,
    /// exactly like the classic toggle does — a missing backend binary is not
    /// special-cased, it simply fails when used.
    fn toggle_engine(self: &Rc<Self>) {
        {
            let mut st = self.state.borrow_mut();
            st.config.video_mode = !st.config.video_mode;
            st.daemon.stop();
            st.daemon = if st.config.video_mode {
                Box::new(daemon::Xwww::new(st.config.category))
            } else {
                match st.config.daemon {
                    Some(kind) => daemon::make(kind),
                    None => daemon::detect(),
                }
            };
            if let Err(e) = st.daemon.ensure_running() {
                eprintln!("wicker: failed to start {}: {e:#}", st.daemon.label());
            }
            st.config.save();
            st.files = scan(&st.config.wallpaper_dir, st.daemon.as_ref());
            st.selected = initial_selection(&st.files, st.daemon.as_ref(), &st.monitors);
        }
        self.refresh();
        self.apply(Self::showy_transition());
    }

    fn browse(self: &Rc<Self>) {
        // A layer-shell surface with an exclusive keyboard grab starves the file
        // chooser of focus, so release the grab while the dialog is open.
        if self.pinned {
            self.ui.window.set_keyboard_mode(KeyboardMode::None);
        }
        let dialog = FileDialog::builder()
            .title("Select wallpaper directory")
            .build();
        let app = self.clone();
        // No parent window: without an xdg-desktop-portal the GTK fallback chooser
        // can't parent to a layer-shell surface, so it must be a standalone toplevel.
        dialog.select_folder(gtk::Window::NONE, gio::Cancellable::NONE, move |res| {
            if app.pinned {
                app.ui.window.set_keyboard_mode(KeyboardMode::Exclusive);
            }
            if let Ok(folder) = res {
                if let Some(path) = folder.path() {
                    app.set_directory(&path);
                }
            }
        });
    }

    fn set_directory(self: &Rc<Self>, dir: &Path) {
        {
            let mut st = self.state.borrow_mut();
            st.config.set_dir(dir);
            st.files = scan(dir, st.daemon.as_ref());
            st.selected = initial_selection(&st.files, st.daemon.as_ref(), &st.monitors);
        }
        self.tex_cache.borrow_mut().clear();
        self.refresh();
    }
}

/// Label for the animations toggle. Like the other buttons (Fit, Monitor,
/// Daemon) it shows the state it would apply.
fn anim_label(on: bool) -> &'static str {
    if on { "Anim: On" } else { "Anim: Off" }
}

/// What the engine button shows: the xwww category in the front mode, the
/// classic backend name otherwise.
fn engine_label(video_mode: bool, category: Category, daemon: &'static str) -> &'static str {
    if video_mode {
        category.label()
    } else {
        daemon
    }
}

/// Render a path for the UI with the home directory shortened to `~`, the way
/// file managers do. Besides looking tidier, this keeps the user name out of
/// screenshots and shared screen recordings.
fn display_dir(path: &Path) -> String {
    let Some(home) = dirs::home_dir() else {
        return path.display().to_string();
    };
    match path.strip_prefix(&home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".to_string(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

/// List displayable files in `dir` for the given backend, sorted by name.
fn scan(dir: &Path, daemon: &dyn WallpaperDaemon) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && daemon.accepts(p))
        .collect();
    files.sort();
    files
}

/// Pick the index of the wallpaper currently shown on the focused monitor, so
/// the app opens centered on whatever is already displayed.
fn initial_selection(files: &[PathBuf], daemon: &dyn WallpaperDaemon, monitors: &[String]) -> usize {
    if files.is_empty() {
        return 0;
    }
    if let Some(output) = monitors.first() {
        if let Some(current) = daemon.current(output) {
            if let Some(i) = files.iter().position(|f| path_eq(f, &current)) {
                return i;
            }
        }
    }
    0
}

fn path_eq(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_dir_hides_the_user_name() {
        let Some(home) = dirs::home_dir() else { return };
        // Home itself and anything under it renders as `~`…
        assert_eq!(display_dir(&home), "~");
        assert_eq!(
            display_dir(&home.join("Pictures").join("Wallpapers")),
            "~/Pictures/Wallpapers"
        );
        // …while unrelated absolute paths stay untouched.
        assert_eq!(display_dir(Path::new("/var/data")), "/var/data");
    }
}

/// Tiny, dependency-free RNG for random wallpaper choice.
fn rand_index(n: usize) -> usize {
    use std::time::{SystemTime, UNIX_EPOCH};
    let seed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let mut x = seed ^ 0x9e37_79b9_7f4a_7c15;
    x ^= x >> 30;
    x = x.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x ^= x >> 27;
    (x as usize) % n.max(1)
}
