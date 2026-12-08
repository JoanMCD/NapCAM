//! The window: multiview grid, single (full) view, zoom, context menu, settings, tray, MQTT.

use crate::config::{self, CameraConfig, Config, DecoderChoice, FitMode, RtspTransport, SourceKind, MAX_CAMERAS};
use crate::i18n::{tf, tr};
use crate::layout::{self, LayoutDef};
use crate::mqtt::ButtonSpec;
use crate::mqtt::{MqttHandle, RemoteCmd};
use crate::onvif;
use crate::platform;
use crate::stream::{Demand, RecordRequest, StreamHandle, StreamParams};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, Event, FontId, ImageData, Key, MouseWheelUnit, Pos2, Rect, Sense, Stroke,
    TextureHandle, TextureOptions, Ui, Vec2, ViewportCommand,
};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub struct StartOptions {
    pub screenshot: Option<std::path::PathBuf>,
    pub config: Config,
    pub config_existed: bool,
    pub start_hidden: bool,
}

struct CamRt {
    cfg: CameraConfig,
    hires: StreamHandle,
    lores: Option<StreamHandle>,
    globals: (DecoderChoice, String, bool),
    /// Delivered by Home Assistant for one doorbell event; not saved.
    temp: bool,
}

impl CamRt {
    /// The stream used for `hires` (true) or for the multiview (false).
    fn handle(&self, hires: bool) -> &StreamHandle {
        if hires {
            &self.hires
        } else {
            self.usable_lores().unwrap_or(&self.hires)
        }
    }
    /// The small stream, unless missing or not decodable here (then the main stream is used).
    fn usable_lores(&self) -> Option<&StreamHandle> {
        self.lores.as_ref().filter(|l| !l.unusable() && !(l.failing() && !self.hires.failing()))
    }
    /// How long this camera delivered nothing (all its streams).
    fn offline_for(&self) -> Duration {
        match &self.lores {
            Some(l) => self.hires.offline_for().min(l.offline_for()),
            None => self.hires.offline_for(),
        }
    }
    fn key_flag(&self, hires: bool) -> bool {
        hires || self.usable_lores().is_none()
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum View {
    Grid,
    Single(usize),
    /// Several cameras large (e.g. two doors requested by Home Assistant).
    Multi(Vec<usize>),
}

impl View {
    fn shows(&self, i: usize) -> bool {
        match self {
            View::Grid => false,
            View::Single(f) => *f == i,
            View::Multi(v) => v.contains(&i),
        }
    }
}

/// A Home Assistant button on a picture.
#[derive(Clone)]
struct HaButton {
    spec: ButtonSpec,
    bg: Color32,
    fg: Color32,
}

fn parse_color(s: &str, default: Color32) -> Color32 {
    let t = s.trim().trim_start_matches('#').to_lowercase();
    if t.len() == 6 {
        if let Ok(v) = u32::from_str_radix(&t, 16) {
            return Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8);
        }
    }
    match t.as_str() {
        "red" | "rot" => Color32::from_rgb(198, 40, 40),
        "green" | "gruen" | "grün" => Color32::from_rgb(46, 125, 50),
        "blue" | "blau" => Color32::from_rgb(21, 101, 192),
        "orange" => Color32::from_rgb(239, 108, 0),
        "yellow" | "gelb" => Color32::from_rgb(249, 168, 37),
        "grey" | "gray" | "grau" => Color32::from_gray(97),
        "black" | "schwarz" => Color32::from_gray(20),
        "white" | "weiss" | "weiß" => Color32::from_gray(240),
        "purple" | "lila" => Color32::from_rgb(106, 27, 154),
        _ => default,
    }
}

fn ha_button(spec: ButtonSpec) -> HaButton {
    let bg = parse_color(&spec.color, Color32::from_rgb(21, 101, 192));
    let lum = 0.299 * bg.r() as f32 + 0.587 * bg.g() as f32 + 0.114 * bg.b() as f32;
    let fg = parse_color(&spec.text_color, if lum > 150.0 { Color32::BLACK } else { Color32::WHITE });
    HaButton { spec, bg, fg }
}

/// How a tile is shown.
#[derive(Clone, Copy)]
struct TileMode {
    /// Full view (one or several cameras large): arrows, hires.
    single: bool,
    /// Use the main stream.
    hires: bool,
    /// Position in the multiview.
    slot: Option<usize>,
    /// A small tile in a layout that has big ones (click moves it into the big one).
    small_of_big: bool,
}

#[derive(Clone, Copy, Debug)]
struct Zoom {
    z: f32,
    c: Vec2,
}

impl Default for Zoom {
    fn default() -> Self {
        Self { z: 1.0, c: Vec2::splat(0.5) }
    }
}

impl Zoom {
    fn clamp(&mut self) {
        self.z = self.z.clamp(1.0, 24.0);
        let half = 0.5 / self.z;
        self.c.x = self.c.x.clamp(half, 1.0 - half);
        self.c.y = self.c.y.clamp(half, 1.0 - half);
    }
    fn uv(&self) -> Rect {
        let half = 0.5 / self.z;
        Rect::from_min_max(Pos2::new(self.c.x - half, self.c.y - half), Pos2::new(self.c.x + half, self.c.y + half))
    }
}

struct TexSlot {
    tex: TextureHandle,
    seq: u64,
}

enum Action {
    SetView(View),
    ToggleView(usize),
    ResetZoom(usize, bool),
    ToggleRecord(usize),
    RecordAll(bool),
    Snapshot(usize),
    OpenSettings(Option<usize>),
    ToggleFullscreen,
    HideToTray,
    Quit,
    OpenRecordFolder,
    SetLayout(String),
    ViewFlag(fn(&mut config::ViewConfig) -> &mut bool),
    SetFit(bool, FitMode),
    Nav(i32),
    SwapSlots(usize, usize),
    ToggleArrange,
    ToggleTour,
    HaPress(usize, usize),
    OpenSettingsTab(Option<usize>, Tab),
    OpenWeb(usize),
    FillBig(usize),
    OpenLayoutDialog,
    About,
    Help,
    Lock,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Cameras,
    View,
    Layouts,
    Record,
    Mqtt,
    Onvif,
    Import,
}

#[derive(Default)]
struct OnvifShared {
    busy: bool,
    message: String,
    devices: Vec<onvif::Device>,
    profiles: Vec<onvif::Profile>,
    profiles_for: String,
}

struct SettingsState {
    draft: Config,
    tab: Tab,
    sel: usize,
    autostart: bool,
    autostart_initial: bool,
    error: Option<String>,
    show_passwords: bool,
    onvif_user: String,
    onvif_pass: String,
    onvif_addr: String,
    onvif: Arc<Mutex<OnvifShared>>,
    import_text: String,
    import_cands: Vec<crate::import::Candidate>,
    import_replace_demo: bool,
    import_job: Arc<Mutex<ImportJob>>,
    layout_sel: usize,
    layout_drag: Option<(u8, u8)>,
    pw_entry: [String; 2],
}

#[derive(Default)]
struct ImportJob {
    busy: bool,
    message: String,
    result: Option<Vec<crate::import::Candidate>>,
}

struct Screenshot {
    path: std::path::PathBuf,
    frames: u32,
    requested: bool,
    done: Arc<AtomicBool>,
}

pub struct CamApp {
    cfg: Config,
    rt: tokio::runtime::Runtime,
    cams: Vec<CamRt>,
    view: View,
    zoom: HashMap<(usize, bool), Zoom>,
    tex: HashMap<(usize, bool), TexSlot>,
    cmd_tx: Sender<RemoteCmd>,
    cmd_rx: Receiver<RemoteCmd>,
    mqtt: Option<MqttHandle>,
    tray: Option<tray_icon::TrayIcon>,
    settings: Option<SettingsState>,
    shot: Option<Screenshot>,
    quitting: bool,
    fullscreen: bool,
    auto_return: Option<(Instant, bool)>,
    toast: Option<(String, Instant)>,
    hint_until: Instant,
    last_state: String,
    actions: Vec<Action>,
    /// Drag & drop arranging of the multiview.
    arrange: bool,
    drag_src: Option<usize>,
    tile_rects: Vec<Rect>,
    /// Tour: next switch.
    tour: Option<Instant>,
    /// Home Assistant buttons per camera id (with expiry).
    ha_buttons: HashMap<String, (Vec<HaButton>, Option<Instant>)>,
    start_hidden_pending: bool,
    /// Next big tile to fill when a small one is clicked (alternating).
    next_big: usize,
    layout_dialog: bool,
    about: bool,
    /// Locked by the view password.
    locked: bool,
    /// Showing a doorbell camera although locked; locks again afterwards.
    lock_bypass: bool,
    unlock_input: String,
    unlock_error: bool,
    was_hidden: bool,
    /// Settings password prompt (camera to preselect).
    settings_prompt: Option<(Option<usize>, String, bool)>,
    settings_unlocked_until: Option<Instant>,
    pending_tab: Option<Tab>,
    /// Ask whether the Cisco decoder should be downloaded.
    /// The strip with mini pictures of the cameras that do not fit the layout is shown.
    strip_open: bool,
    decoder_prompt: bool,
    decoder_dismissed: bool,
    decoder_was_running: bool,
    ctx: egui::Context,
}

impl CamApp {
    pub fn new(cc: &eframe::CreationContext<'_>, opts: StartOptions) -> Self {
        let ctx = cc.egui_ctx.clone();
        ctx.set_theme(egui::Theme::Dark);
        let mut style = (*ctx.global_style()).clone();
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(8.0, 4.0);
        ctx.set_global_style(style);

        // Native window handle for show/hide while egui is idle.
        {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            if let Ok(h) = cc.window_handle() {
                if let RawWindowHandle::Win32(w) = h.as_raw() {
                    platform::set_hwnd(w.hwnd.get());
                }
            }
        }
        if opts.start_hidden {
            platform::set_hidden_flag(true);
        }

        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("net")
            .enable_all()
            .build()
            .expect("tokio runtime");
        let (cmd_tx, cmd_rx) = std::sync::mpsc::channel();

        let screenshot = opts.screenshot.is_some();
        let mut app = Self {
            cfg: opts.config.clone(),
            rt,
            cams: Vec::new(),
            view: View::Grid,
            zoom: HashMap::new(),
            tex: HashMap::new(),
            cmd_tx,
            cmd_rx,
            mqtt: None,
            tray: None,
            settings: None,
            shot: opts.screenshot.map(|path| Screenshot { path, frames: 0, requested: false, done: Arc::new(AtomicBool::new(false)) }),
            quitting: false,
            fullscreen: false,
            auto_return: None,
            toast: None,
            hint_until: Instant::now() + Duration::from_secs(8),
            last_state: String::new(),
            actions: Vec::new(),
            arrange: false,
            drag_src: None,
            tile_rects: Vec::new(),
            tour: None,
            ha_buttons: HashMap::new(),
            start_hidden_pending: opts.start_hidden,
            next_big: 0,
            layout_dialog: false,
            about: false,
            locked: !opts.config.security.view_password.is_empty() && !screenshot,
            lock_bypass: false,
            unlock_input: String::new(),
            unlock_error: false,
            was_hidden: opts.start_hidden,
            settings_prompt: None,
            settings_unlocked_until: None,
            pending_tab: None,
            strip_open: false,
            decoder_prompt: false,
            decoder_dismissed: false,
            decoder_was_running: false,
            ctx: ctx.clone(),
        };
        if screenshot {
            // Check runs can show other states: NAPCAM_SHOT_CAMS=n, NAPCAM_SHOT_LAYOUT=id,
            // NAPCAM_SHOT_VIEW=single|multi, NAPCAM_SHOT_BUTTONS=1.
            if let Some(n) = std::env::var("NAPCAM_SHOT_CAMS").ok().and_then(|v| v.parse::<usize>().ok()) {
                let names = [tr("Haustür"), tr("Garten"), tr("Garage"), tr("Einfahrt"), tr("Hof"), tr("Terrasse"), tr("Keller"), tr("Carport"), tr("Weg"), tr("Tor"), tr("Dach"), tr("Pool")];
                app.cfg.cameras = (0..n.min(MAX_CAMERAS))
                    .map(|i| {
                        let name = names.get(i).map(|s| s.to_string()).unwrap_or(format!("Kamera {}", i + 1));
                        let id = config::slug(&name);
                        CameraConfig { kind: SourceKind::Test, hires_url: format!("test:{id}"), name, id, ..CameraConfig::default() }
                    })
                    .collect();
            }
            if std::env::var("NAPCAM_SHOT_BROKEN").is_ok() && app.cfg.cameras.len() >= 3 {
                app.cfg.cameras[1].kind = SourceKind::Rtsp;
                app.cfg.cameras[1].hires_url = "rtsp://127.0.0.1:1/x".into();
                app.cfg.cameras[2].kind = SourceKind::Auto;
                app.cfg.cameras[2].hires_url = String::new();
            }
            if let Ok(l) = std::env::var("NAPCAM_SHOT_LAYOUT") {
                app.cfg.view.layout = l;
            }
        }
        app.rebuild_cameras();
        if screenshot {
            match std::env::var("NAPCAM_SHOT_VIEW").as_deref() {
                Ok("single") => app.view = View::Single(0),
                Ok("multi") => app.view = View::Multi(vec![0, 1]),
                _ => {}
            }
            if let Ok(l) = std::env::var("NAPCAM_SHOT_LANG") {
                app.cfg.view.language = l;
            }
            // Texts created below must already be in the shown language.
            crate::i18n::set_language(&app.cfg.view.language);
            if std::env::var("NAPCAM_SHOT_BUTTONS").is_ok() {
                let b = |id: &str, label: &str, color: &str| ButtonSpec { id: id.into(), label: label.into(), color: color.into(), ..Default::default() };
                let id = app.cams.first().map(|c| c.cfg.id.clone()).unwrap_or_default();
                app.set_ha_buttons(&id, vec![b("auf", &tr("Tür öffnen"), "#2e7d32"), b("licht", &tr("Licht an"), "orange"), b("ruf", &tr("Sprechen"), "blue")], None);
            }
            if std::env::var("NAPCAM_SHOT_STRIP").is_ok() {
                app.strip_open = true;
            }
            if let Ok(l) = std::env::var("NAPCAM_SHOT_LANG") {
                app.cfg.view.language = l;
            }
            match std::env::var("NAPCAM_SHOT_DIALOG").as_deref() {
                Ok("layout") => app.layout_dialog = true,
                Ok("about") => app.about = true,
                Ok("decoder") => app.decoder_prompt = true,
                Ok("lock") => {
                    app.cfg.security.view_password = crate::secret::hash_password("x");
                    app.locked = true;
                }
                Ok("settings") => app.open_settings(Some(0)),
                Ok("view") => {
                    app.open_settings(None);
                    if let Some(s) = &mut app.settings {
                        s.tab = Tab::View;
                    }
                }
                _ => {}
            }
            if app.view != View::Grid || std::env::var("NAPCAM_SHOT_DIALOG").is_ok() {
                app.hint_until = Instant::now();
            }
        }
        crate::i18n::set_language(&app.cfg.view.language);
        if !screenshot {
            crate::docs::ensure_files();
            // Recordings left over from a crash or an older version: make them playable.
            let folder = app.cfg.record.folder.clone();
            std::thread::spawn(move || crate::record::repair_folder(&folder));
            crate::i18n::ensure_files();
            if !opts.config_existed {
                let _ = app.cfg.save();
            }
            app.build_tray();
            app.restart_mqtt();
            if app.cfg.view.always_on_top {
                ctx.send_viewport_cmd(ViewportCommand::WindowLevel(egui::WindowLevel::AlwaysOnTop));
            }
        }
        app
    }

    // ------------------------------------------------------------------ cameras

    fn stream_params(&self, i: usize, cam: &CameraConfig, url: &str, hires: bool) -> StreamParams {
        let v = &self.cfg.view;
        StreamParams {
            label: format!("{}-{}", cam.id, if hires { "hd" } else { "sd" }),
            url: url.trim().to_string(),
            kind: cam.kind,
            username: cam.username.clone(),
            password: cam.password.clone(),
            transport: cam.transport,
            snapshot_interval_ms: cam.snapshot_interval_ms,
            decoder: v.decoder,
            ffmpeg_path: v.ffmpeg_path.clone(),
            ffmpeg_hwaccel: v.ffmpeg_hwaccel,
            rotate_180: cam.rotate_180,
            test_seed: i as u32,
            test_hires: hires,
        }
    }

    /// Start streams for enabled cameras; unchanged cameras keep running.
    fn rebuild_cameras(&mut self) {
        let globals = (self.cfg.view.decoder, self.cfg.view.ffmpeg_path.clone(), self.cfg.view.ffmpeg_hwaccel);
        let mut old: Vec<Option<CamRt>> = std::mem::take(&mut self.cams).into_iter().map(Some).collect();
        let enabled: Vec<CameraConfig> = self.cfg.cameras.iter().filter(|c| c.enabled).take(MAX_CAMERAS).cloned().collect();
        let mut new = Vec::new();
        for (i, cam) in enabled.iter().enumerate() {
            if let Some(pos) = old.iter().position(|o| o.as_ref().map(|o| o.cfg == *cam && o.globals == globals).unwrap_or(false)) {
                new.push(old[pos].take().unwrap());
                continue;
            }
            let hires_url = if cam.hires_url.trim().is_empty() { cam.lores_url.clone() } else { cam.hires_url.clone() };
            let hires = StreamHandle::spawn(self.stream_params(i, cam, &hires_url, true), self.rt.handle(), &self.ctx);
            let lores = if cam.has_separate_lores() && !cam.hires_url.trim().is_empty() {
                Some(StreamHandle::spawn(self.stream_params(i, cam, &cam.lores_url, false), self.rt.handle(), &self.ctx))
            } else {
                None
            };
            new.push(CamRt { cfg: cam.clone(), hires, lores, globals: globals.clone(), temp: false });
        }
        drop(old);
        self.cams = new;
        self.tex.clear();
        let n = self.cams.len();
        let ok = match &self.view {
            View::Grid => true,
            View::Single(i) => *i < n,
            View::Multi(v) => v.iter().all(|i| *i < n),
        };
        if !ok {
            self.view = View::Grid;
        }
    }

    fn spawn_cam(&self, i: usize, cam: &CameraConfig, temp: bool) -> CamRt {
        let globals = (self.cfg.view.decoder, self.cfg.view.ffmpeg_path.clone(), self.cfg.view.ffmpeg_hwaccel);
        let hires = StreamHandle::spawn(self.stream_params(i, cam, &cam.hires_url, true), self.rt.handle(), &self.ctx);
        let lores = if cam.has_separate_lores() {
            Some(StreamHandle::spawn(self.stream_params(i, cam, &cam.lores_url, false), self.rt.handle(), &self.ctx))
        } else {
            None
        };
        CamRt { cfg: cam.clone(), hires, lores, globals, temp }
    }

    /// Change the view; cameras delivered only for a doorbell event go away with it.
    fn set_view(&mut self, v: View) {
        self.view = v;
        // A doorbell view shown while locked: back to the overview means locked again.
        if self.lock_bypass && matches!(self.view, View::Grid) {
            self.lock_bypass = false;
        }
        let keep = |i: usize, view: &View| view.shows(i);
        let first_temp = self.cams.iter().position(|c| c.temp);
        if let Some(ft) = first_temp {
            if !(ft..self.cams.len()).any(|i| keep(i, &self.view)) {
                self.cams.truncate(ft);
                let n = self.cams.len();
                self.tex.retain(|(i, _), _| *i < n);
                self.zoom.retain(|(i, _), _| *i < n);
            }
        }
    }

    /// Permanent cameras in multiview order.
    /// The saved order (drag & drop), without the offline sorting.
    fn order_base(&self) -> Vec<usize> {
        let ids: Vec<String> = self.cams.iter().filter(|c| !c.temp).map(|c| c.cfg.id.clone()).collect();
        self.cfg.ordered(&ids)
    }

    /// Order of the tiles: the saved order; with "sort offline cameras" those without a
    /// picture for a while are moved to the end and working ones move up.
    fn order(&self) -> Vec<usize> {
        let base = self.order_base();
        if !self.cfg.view.sink_offline || self.cfg.view.offline_minutes == 0 {
            return base;
        }
        let limit = Duration::from_secs(self.cfg.view.offline_minutes as u64 * 60);
        Config::stable_sink(base, |i| self.cams.get(i).map(|c| c.offline_for() > limit).unwrap_or(false))
    }

    fn layout(&self) -> LayoutDef {
        let n = self.cams.iter().filter(|c| !c.temp).count();
        layout::resolve(&self.cfg.view.layout, &self.cfg.view.own_layouts, n)
    }

    /// Next / previous camera in the full view.
    fn nav(&mut self, dir: i32) {
        let order = self.order();
        if order.is_empty() {
            return;
        }
        let cur = match &self.view {
            View::Single(i) => *i,
            View::Multi(v) => v.first().copied().unwrap_or(0),
            View::Grid => order[0],
        };
        let pos = order.iter().position(|x| *x == cur);
        let next = match pos {
            Some(p) => order[((p as i32 + dir).rem_euclid(order.len() as i32)) as usize],
            None => order[0],
        };
        self.set_view(View::Single(next));
    }

    fn find_cam(&self, key: &str) -> Option<usize> {
        let k = key.trim().trim_matches('"').to_lowercase();
        if k.is_empty() {
            return None;
        }
        let cams = &self.cams;
        cams.iter()
            .position(|c| c.cfg.id.to_lowercase() == k)
            .or_else(|| cams.iter().position(|c| c.cfg.name.to_lowercase() == k))
            .or_else(|| k.parse::<usize>().ok().filter(|n| *n >= 1 && *n <= cams.len()).map(|n| n - 1))
            .or_else(|| cams.iter().position(|c| config::slug(&c.cfg.name) == config::slug(&k)))
            .or_else(|| cams.iter().position(|c| !c.cfg.id.is_empty() && k.contains(&c.cfg.id.to_lowercase())))
    }

    /// Decide per stream: decode (visible), park (connected, idle) or disconnect.
    fn update_demands(&self, hidden: bool) {
        let v = &self.cfg.view;
        let order = self.order();
        let lay = self.layout();
        let (slots, bigs) = (lay.slots(), lay.big_count());
        for (i, c) in self.cams.iter().enumerate() {
            let bg_hi = if c.cfg.keep_hires_connected && (!hidden || v.keep_connected_in_tray) { Demand::Parked } else { Demand::Off };
            // Shown large: main stream; keep the small one running until the big one has its picture.
            let big = || {
                let lo = if c.usable_lores().is_some() && c.hires.has_fresh_frame() { Demand::Parked } else { Demand::Active };
                (lo, Demand::Active)
            };
            let (lo, hi) = if hidden {
                (if v.keep_connected_in_tray { Demand::Parked } else { Demand::Off }, bg_hi)
            } else {
                match &self.view {
                    View::Grid => match order.iter().position(|x| *x == i) {
                        Some(p) if p < bigs => big(),
                        Some(p) if p < slots => (Demand::Active, bg_hi),
                        // Mini picture strip open: those cameras show live pictures.
                        Some(_) if self.strip_open => (Demand::Active, bg_hi),
                        _ => (Demand::Parked, bg_hi),
                    },
                    view if view.shows(i) => big(),
                    _ => (Demand::Parked, bg_hi),
                }
            };
            match (&c.lores, c.usable_lores()) {
                (_, Some(l)) => {
                    l.set_demand(lo);
                    c.hires.set_demand(hi);
                }
                (Some(l), None) => {
                    // Small stream not decodable: disconnect it. Not reachable yet: keep trying
                    // in the background. Meanwhile the main stream does both jobs.
                    l.set_demand(if l.unusable() { Demand::Off } else { Demand::Parked });
                    c.hires.set_demand(lo.max(hi));
                }
                (None, None) => c.hires.set_demand(lo.max(hi)),
            }
        }
    }

    fn texture(&mut self, i: usize, hires: bool) -> Option<(egui::TextureId, Vec2)> {
        let cam = self.cams.get(i)?;
        let key = (i, cam.key_flag(hires));
        let h = cam.handle(hires);
        let seq = h.seq();
        if seq == 0 {
            return None;
        }
        if let Some(slot) = self.tex.get(&key) {
            if slot.seq == seq {
                let s = slot.tex.size_vec2();
                return Some((slot.tex.id(), s));
            }
        }
        let f = h.frame()?;
        let data = ImageData::Color(f.image.clone());
        match self.tex.get_mut(&key) {
            Some(slot) => {
                slot.tex.set(data, TextureOptions::LINEAR);
                slot.seq = seq;
            }
            None => {
                let tex = self.ctx.load_texture(format!("cam{i}-{}", key.1), data, TextureOptions::LINEAR);
                self.tex.insert(key, TexSlot { tex, seq });
            }
        }
        let slot = self.tex.get(&key)?;
        Some((slot.tex.id(), slot.tex.size_vec2()))
    }

    // ------------------------------------------------------------------ tray & mqtt

    fn build_tray(&mut self) {
        use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
        use tray_icon::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
        let menu = Menu::new();
        let _ = menu.append(&MenuItem::with_id("show", tr("Anzeigen"), true, None));
        let _ = menu.append(&MenuItem::with_id("grid", tr("Übersicht"), true, None));
        let _ = menu.append(&PredefinedMenuItem::separator());
        for (i, c) in self.cams.iter().enumerate() {
            let _ = menu.append(&MenuItem::with_id(format!("cam:{i}"), format!("{}  ({})", c.cfg.name, i + 1), true, None));
        }
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&MenuItem::with_id("settings", tr("Einstellungen …"), true, None));
        let _ = menu.append(&MenuItem::with_id("quit", tr("Beenden"), true, None));

        if let Some(tray) = &self.tray {
            tray.set_menu(Some(Box::new(menu)));
            return;
        }
        let icon = tray_icon::Icon::from_rgba(platform::icon_rgba(32), 32, 32).ok();
        let mut b = TrayIconBuilder::new().with_tooltip("NapCam").with_menu(Box::new(menu)).with_menu_on_left_click(false);
        if let Some(icon) = icon {
            b = b.with_icon(icon);
        }
        match b.build() {
            Ok(t) => self.tray = Some(t),
            Err(e) => log::error!("tray: {e}"),
        }

        let tx = self.cmd_tx.clone();
        let ctx = self.ctx.clone();
        MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
            let id = e.id.0.as_str();
            let cmd = match id {
                "show" => Some(RemoteCmd::Restore),
                "grid" => Some(RemoteCmd::Grid),
                "settings" => Some(RemoteCmd::Settings),
                "quit" => Some(RemoteCmd::Quit),
                other => other
                    .strip_prefix("cam:")
                    .and_then(|n| n.parse::<usize>().ok())
                    .map(|n| RemoteCmd::Show { camera: (n + 1).to_string(), timeout_s: None, was_hidden: false, extra: None }),
            };
            if let Some(cmd) = cmd {
                if !matches!(cmd, RemoteCmd::Quit) {
                    platform::bring_to_front();
                }
                let _ = tx.send(cmd);
                ctx.request_repaint();
            }
        }));
        let tx = self.cmd_tx.clone();
        let ctx = self.ctx.clone();
        TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
            let toggle = matches!(
                e,
                TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. }
            );
            if toggle {
                if !platform::is_visible() || platform::is_minimized() || !platform::is_foreground() {
                    platform::bring_to_front();
                    let _ = tx.send(RemoteCmd::Restore);
                } else {
                    platform::hide();
                }
                ctx.request_repaint();
            }
        }));
    }

    fn restart_mqtt(&mut self) {
        self.mqtt = None;
        if self.cfg.mqtt.enabled && !self.cfg.mqtt.host.trim().is_empty() {
            let cams = self.cams.iter().map(|c| (c.cfg.id.clone(), c.cfg.name.clone())).collect();
            self.mqtt = Some(MqttHandle::start(&self.cfg.mqtt, cams, self.cmd_tx.clone(), self.ctx.clone()));
            self.last_state.clear();
        }
    }

    fn apply_config(&mut self, new: Config) {
        let mqtt_changed = new.mqtt != self.cfg.mqtt || new.cameras.iter().map(|c| (&c.id, &c.name, c.enabled)).ne(self.cfg.cameras.iter().map(|c| (&c.id, &c.name, c.enabled)));
        let top_changed = new.view.always_on_top != self.cfg.view.always_on_top;
        if new.view.language != self.cfg.view.language {
            crate::i18n::set_language(&new.view.language);
        }
        self.cfg = new;
        self.rebuild_cameras();
        if self.shot.is_none() {
            if let Err(e) = self.cfg.save() {
                self.toast(tf("Speichern fehlgeschlagen: {e}", &[("e", &e as &dyn std::fmt::Display)]));
            }
            self.build_tray();
            if mqtt_changed {
                self.restart_mqtt();
            }
        }
        if top_changed {
            let lvl = if self.cfg.view.always_on_top { egui::WindowLevel::AlwaysOnTop } else { egui::WindowLevel::Normal };
            self.ctx.send_viewport_cmd(ViewportCommand::WindowLevel(lvl));
        }
    }

    fn toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
        self.ctx.request_repaint();
    }

    // ------------------------------------------------------------------ commands

    fn handle_remote(&mut self, cmd: RemoteCmd) {
        match cmd {
            RemoteCmd::Show { camera, timeout_s, was_hidden, extra } => {
                platform::bring_to_front();
                self.tour = None;
                let extra = extra.map(|b| *b).unwrap_or_default();
                // A stream delivered by Home Assistant (camera not set up here).
                let first = match &extra.stream {
                    Some(st) => {
                        let existing = self.find_cam(&camera).filter(|i| {
                            let c = &self.cams[*i].cfg;
                            c.hires_url.trim() == st.url.trim() || st.url.contains(c.hires_url.trim()) && !c.hires_url.trim().is_empty()
                        });
                        match existing {
                            Some(i) => Some(i),
                            None => {
                                let name = if st.name.is_empty() { camera.clone() } else { st.name.clone() };
                                let mut cfg = CameraConfig {
                                    id: { let s = config::slug(&camera); if s.is_empty() { "ha_stream".into() } else { s } },
                                    name,
                                    hires_url: st.url.clone(),
                                    lores_url: st.lores_url.clone(),
                                    username: st.username.clone(),
                                    password: st.password.clone(),
                                    ..CameraConfig::default()
                                };
                                cfg.normalize_credentials();
                                // Replace an earlier temporary camera with the same id.
                                if let Some(old) = self.cams.iter().position(|c| c.temp && c.cfg.id == cfg.id) {
                                    let rt = self.spawn_cam(old, &cfg, true);
                                    self.cams[old] = rt;
                                    self.tex.retain(|(i, _), _| *i != old);
                                    Some(old)
                                } else {
                                    let rt = self.spawn_cam(self.cams.len(), &cfg, true);
                                    self.cams.push(rt);
                                    Some(self.cams.len() - 1)
                                }
                            }
                        }
                    }
                    None => self.find_cam(&camera),
                };
                let mut list: Vec<usize> = first.into_iter().collect();
                for m in &extra.more {
                    if let Some(i) = self.find_cam(m) {
                        if !list.contains(&i) {
                            list.push(i);
                        }
                    }
                }
                match list.len() {
                    0 => {
                        self.set_view(View::Grid);
                        self.toast(tf("Unbekannte Kamera: {camera}", &[("camera", &camera as &dyn std::fmt::Display)]));
                    }
                    n => {
                        let names: Vec<String> = list.iter().map(|i| self.cams[*i].cfg.name.clone()).collect();
                        if let Some(b) = extra.buttons {
                            let id = self.cams[list[0]].cfg.id.clone();
                            self.set_ha_buttons(&id, b, timeout_s);
                        }
                        self.set_view(if n == 1 { View::Single(list[0]) } else { View::Multi(list) });
                        if self.locked && self.cfg.security.doorbell_bypasses_lock {
                            self.lock_bypass = true;
                        }
                        let t = timeout_s.unwrap_or(self.cfg.mqtt.return_after_s);
                        self.auto_return = if t > 0 { Some((Instant::now() + Duration::from_secs(t as u64), was_hidden)) } else { None };
                        self.toast(format!("🔔 {}", names.join(" + ")));
                    }
                }
            }
            RemoteCmd::Buttons { camera, buttons, timeout_s } => {
                let id = self.find_cam(&camera).map(|i| self.cams[i].cfg.id.clone()).unwrap_or(camera);
                self.set_ha_buttons(&id, buttons, timeout_s);
            }
            RemoteCmd::Grid => self.set_view(View::Grid),
            RemoteCmd::Restore => platform::bring_to_front(),
            RemoteCmd::Hide => platform::hide(),
            RemoteCmd::Toggle => {
                if !platform::is_visible() || platform::is_minimized() {
                    platform::bring_to_front()
                } else {
                    platform::hide()
                }
            }
            RemoteCmd::RecordStart(c) => self.record_by_name(&c, true),
            RemoteCmd::RecordStop(c) => self.record_by_name(&c, false),
            RemoteCmd::Snapshot(c) => {
                if let Some(i) = self.find_cam(&c).or(match &self.view {
                    View::Single(i) => Some(*i),
                    _ => None,
                }) {
                    self.snapshot(i);
                }
            }
            RemoteCmd::Settings => {
                platform::bring_to_front();
                self.request_settings(None, None);
            }
            RemoteCmd::Quit => self.quit(),
        }
    }

    fn set_ha_buttons(&mut self, cam_id: &str, buttons: Vec<ButtonSpec>, timeout_s: Option<u32>) {
        if buttons.is_empty() {
            self.ha_buttons.remove(cam_id);
        } else {
            let until = timeout_s.filter(|t| *t > 0).map(|t| Instant::now() + Duration::from_secs(t as u64));
            self.ha_buttons.insert(cam_id.to_string(), (buttons.into_iter().take(3).map(ha_button).collect(), until));
        }
        self.ctx.request_repaint();
    }

    fn record_by_name(&mut self, c: &str, on: bool) {
        let c = c.trim();
        if c.is_empty() || c.eq_ignore_ascii_case("all") || c.eq_ignore_ascii_case("alle") {
            for i in 0..self.cams.len() {
                self.set_record(i, on);
            }
        } else if let Some(i) = self.find_cam(c) {
            self.set_record(i, on);
        }
    }

    fn quit(&mut self) {
        self.quitting = true;
        self.save_window_state();
        self.ctx.send_viewport_cmd(ViewportCommand::Close);
        self.ctx.request_repaint();
    }

    fn save_window_state(&mut self) {
        if self.shot.is_some() {
            return;
        }
        let (outer, inner) = self.ctx.input(|i| (i.viewport().outer_rect, i.viewport().inner_rect));
        if let (Some(o), Some(inr)) = (outer, inner) {
            if !self.fullscreen && inr.width() > 100.0 {
                self.cfg.window.x = Some(o.min.x);
                self.cfg.window.y = Some(o.min.y);
                self.cfg.window.w = Some(inr.width());
                self.cfg.window.h = Some(inr.height());
                let _ = self.cfg.save();
            }
        }
    }

    fn set_record(&mut self, i: usize, on: bool) {
        let Some(c) = self.cams.get(i) else { return };
        if on {
            if !c.hires.record_requested() {
                c.hires.start_recording(RecordRequest {
                    folder: self.cfg.record.folder.clone(),
                    prefix: if c.cfg.id.is_empty() { format!("kamera{}", i + 1) } else { c.cfg.id.clone() },
                    split_minutes: self.cfg.record.split_minutes,
                });
                let n = c.cfg.name.clone();
                self.toast(tf("Aufnahme gestartet: {n}", &[("n", &n as &dyn std::fmt::Display)]));
            }
        } else if c.hires.record_requested() {
            c.hires.stop_recording();
            let n = c.cfg.name.clone();
            self.toast(tf("Aufnahme beendet: {n}", &[("n", &n as &dyn std::fmt::Display)]));
        }
    }

    fn snapshot(&mut self, i: usize) {
        let Some(c) = self.cams.get(i) else { return };
        let frame = if c.hires.has_fresh_frame() || c.usable_lores().is_none() { c.hires.frame() } else { c.handle(false).frame() }
            .or_else(|| c.hires.frame());
        let Some(f) = frame else {
            self.toast(tr("Noch kein Bild für einen Schnappschuss"));
            return;
        };
        let path = crate::record::record_path(&self.cfg.record.folder, &format!("{}_bild", c.cfg.id), "png");
        let img = f.image.clone();
        let ctx = self.ctx.clone();
        let tx = self.cmd_tx.clone();
        let _ = tx;
        std::thread::spawn(move || {
            let _ = save_png(&img, &path);
            ctx.request_repaint();
        });
        self.toast(tr("Schnappschuss gespeichert"));
    }

    /// Open the settings, asking for the settings password first if one is set.
    fn request_settings(&mut self, cam: Option<usize>, tab: Option<Tab>) {
        let unlocked = self.settings_unlocked_until.map(|t| Instant::now() < t).unwrap_or(false);
        if self.cfg.security.settings_password.is_empty() || unlocked {
            self.open_settings(cam);
            if let (Some(t), Some(s)) = (tab, &mut self.settings) {
                s.tab = t;
            }
        } else {
            self.settings_prompt = Some((cam, String::new(), false));
            self.pending_tab = tab;
        }
    }

    fn open_settings(&mut self, cam: Option<usize>) {
        let sel = cam
            .and_then(|i| self.cams.get(i))
            .and_then(|c| {
                self.cfg
                    .cameras
                    .iter()
                    .position(|cc| *cc == c.cfg)
                    .or_else(|| self.cfg.cameras.iter().position(|cc| cc.id == c.cfg.id && cc.name == c.cfg.name))
                    .or_else(|| self.cfg.cameras.iter().position(|cc| cc.id == c.cfg.id))
            })
            .unwrap_or(0);
        let auto = platform::autostart_enabled();
        self.settings = Some(SettingsState {
            draft: self.cfg.clone(),
            tab: Tab::Cameras,
            sel,
            autostart: auto,
            autostart_initial: auto,
            error: None,
            show_passwords: false,
            onvif_user: String::new(),
            onvif_pass: String::new(),
            onvif_addr: String::new(),
            onvif: Arc::new(Mutex::new(OnvifShared::default())),
            import_text: String::new(),
            import_cands: Vec::new(),
            import_replace_demo: true,
            import_job: Arc::new(Mutex::new(ImportJob::default())),
            layout_sel: 0,
            layout_drag: None,
            pw_entry: [String::new(), String::new()],
        });
    }

    fn run_actions(&mut self) {
        let actions = std::mem::take(&mut self.actions);
        for a in actions {
            match a {
                Action::SetView(v) => {
                    self.tour = None;
                    self.set_view(v)
                }
                Action::ToggleView(i) => {
                    self.tour = None;
                    let v = match &self.view {
                        View::Single(_) => View::Grid,
                        View::Grid | View::Multi(_) => View::Single(i),
                    };
                    self.set_view(v)
                }
                Action::Nav(d) => self.nav(d),
                Action::FillBig(slot) => {
                    let bigs = self.layout().big_count().max(1);
                    let target = self.next_big % bigs;
                    self.next_big = (self.next_big + 1) % bigs;
                    self.actions.push(Action::SwapSlots(slot, target));
                }
                Action::OpenLayoutDialog => self.layout_dialog = true,
                Action::About => self.about = true,
                Action::Help => crate::docs::open_help(&self.cfg.view.language),
                Action::Lock => {
                    if !self.cfg.security.view_password.is_empty() {
                        self.locked = true;
                        self.unlock_input.clear();
                    }
                }
                Action::SwapSlots(a, b) => {
                    // a, b are positions on screen; the saved order changes, not the offline sorting.
                    let shown = self.order();
                    let mut ids: Vec<String> = self.order_base().iter().map(|i| self.cams[*i].cfg.id.clone()).collect();
                    let id_at = |p: usize| shown.get(p).map(|i| self.cams[*i].cfg.id.clone());
                    let (ia, ib) = (id_at(a).and_then(|x| ids.iter().position(|y| *y == x)), id_at(b).and_then(|x| ids.iter().position(|y| *y == x)));
                    if let (Some(ia), Some(ib)) = (ia, ib) {
                        ids.swap(ia, ib);
                        self.cfg.view.order = ids;
                        if self.shot.is_none() {
                            let _ = self.cfg.save();
                        }
                    }
                }
                Action::ToggleArrange => {
                    self.arrange = !self.arrange;
                    self.drag_src = None;
                    if self.arrange {
                        self.toast(tr("Anordnen: Kamera mit der Maus auf einen anderen Platz ziehen"));
                    }
                }
                Action::ToggleTour => {
                    if self.tour.is_some() {
                        self.tour = None;
                        self.toast(tr("Rundgang beendet"));
                    } else {
                        self.tour = Some(Instant::now() + Duration::from_secs(self.cfg.view.tour_seconds.max(2) as u64));
                        if matches!(self.view, View::Grid) {
                            if let Some(first) = self.order().first().copied() {
                                self.set_view(View::Single(first));
                            }
                        }
                        self.toast(format!("Rundgang: alle {} s nächste Kamera", self.cfg.view.tour_seconds.max(2)));
                    }
                }
                Action::HaPress(i, b) => {
                    if let Some(c) = self.cams.get(i) {
                        let id = c.cfg.id.clone();
                        let hit = self.ha_buttons.get(&id).and_then(|(v, _)| v.get(b)).cloned();
                        if let Some(btn) = hit {
                            if let Some(m) = &self.mqtt {
                                m.publish_event(&id, &btn.spec.id, &btn.spec.label);
                            }
                            self.toast(format!("{} gesendet", btn.spec.label));
                            if btn.spec.hide_on_press {
                                self.ha_buttons.remove(&id);
                            }
                        }
                    }
                }
                Action::OpenSettingsTab(c, t) => self.request_settings(c, Some(t)),
                Action::OpenWeb(i) => {
                    if let Some(url) = self.cams.get(i).and_then(|c| c.cfg.web_page()) {
                        platform::open_url(&url);
                    }
                }
                Action::SetFit(single, m) => {
                    let mut c = self.cfg.clone();
                    if single {
                        c.view.fit_single = m;
                    } else {
                        c.view.fit_grid = m;
                    }
                    self.apply_config(c);
                }
                Action::ResetZoom(i, s) => {
                    self.zoom.remove(&(i, s));
                }
                Action::ToggleRecord(i) => {
                    let on = self.cams.get(i).map(|c| !c.hires.record_requested()).unwrap_or(false);
                    self.set_record(i, on);
                }
                Action::RecordAll(on) => {
                    for i in 0..self.cams.len() {
                        self.set_record(i, on);
                    }
                }
                Action::Snapshot(i) => self.snapshot(i),
                Action::OpenSettings(c) => self.request_settings(c, None),
                Action::ToggleFullscreen => {
                    self.fullscreen = !self.fullscreen;
                    self.ctx.send_viewport_cmd(ViewportCommand::Fullscreen(self.fullscreen));
                }
                Action::HideToTray => {
                    if self.tray.is_some() {
                        platform::hide()
                    } else {
                        self.ctx.send_viewport_cmd(ViewportCommand::Minimized(true))
                    }
                }
                Action::Quit => self.quit(),
                Action::OpenRecordFolder => platform::open_folder(&self.cfg.record.folder),
                Action::SetLayout(l) => {
                    let mut c = self.cfg.clone();
                    c.view.layout = l;
                    self.apply_config(c);
                    self.set_view(View::Grid);
                }
                Action::ViewFlag(f) => {
                    let mut c = self.cfg.clone();
                    let b = f(&mut c.view);
                    *b = !*b;
                    self.apply_config(c);
                }
            }
        }
    }

    // ------------------------------------------------------------------ drawing

    fn context_menu(&mut self, ui: &mut Ui, cam: Option<usize>) {
        ui.set_min_width(240.0);
        let single = !matches!(self.view, View::Grid);
        if let Some(i) = cam {
            let name = self.cams[i].cfg.name.clone();
            if single {
                if ui.button(tr("Zurück zur Übersicht")).clicked() {
                    self.actions.push(Action::SetView(View::Grid));
                    ui.close();
                }
                if matches!(self.view, View::Multi(_)) && ui.button(tf("Nur {name} groß", &[("name", &name as &dyn std::fmt::Display)])).clicked() {
                    self.actions.push(Action::SetView(View::Single(i)));
                    ui.close();
                }
            } else if ui.button(tf("Vollbild: {name}", &[("name", &name as &dyn std::fmt::Display)])).clicked() {
                self.actions.push(Action::SetView(View::Single(i)));
                ui.close();
            }
            let zkey = (i, single);
            let zoomed = self.zoom.get(&zkey).map(|z| z.z > 1.01).unwrap_or(false);
            if ui.add_enabled(zoomed, egui::Button::new(tr("Zoom zurücksetzen"))).clicked() {
                self.actions.push(Action::ResetZoom(i, single));
                ui.close();
            }
            let rec = self.cams[i].hires.record_requested();
            if ui.button(if rec { tr("⏹ Aufnahme beenden") } else { tr("⏺ Aufnahme starten") }).clicked() {
                self.actions.push(Action::ToggleRecord(i));
                ui.close();
            }
            if ui.button(tr("Schnappschuss speichern")).clicked() {
                self.actions.push(Action::Snapshot(i));
                ui.close();
            }
            if !self.cams[i].temp {
                if ui.button(tf("Kamera „{name}“ bearbeiten …", &[("name", &name as &dyn std::fmt::Display)])).clicked() {
                    self.actions.push(Action::OpenSettings(Some(i)));
                    ui.close();
                }
            }
            if self.cams[i].cfg.web_page().is_some() && ui.button(tr("Webseite der Kamera öffnen")).clicked() {
                self.actions.push(Action::OpenWeb(i));
                ui.close();
            }
            ui.separator();
        }
        if !self.cams.is_empty() {
            ui.menu_button(tr("Kamera anzeigen"), |ui| {
                if ui.button(tr("Übersicht (alle)")).clicked() {
                    self.actions.push(Action::SetView(View::Grid));
                    ui.close();
                }
                ui.separator();
                for i in self.order() {
                    let c = &self.cams[i];
                    if ui.button(c.cfg.name.clone()).clicked() {
                        self.actions.push(Action::SetView(View::Single(i)));
                        ui.close();
                    }
                }
            });
            ui.menu_button(tr("Aufnahme"), |ui| {
                if ui.button(tr("Alle aufnehmen")).clicked() {
                    self.actions.push(Action::RecordAll(true));
                    ui.close();
                }
                if ui.button(tr("Alle Aufnahmen beenden")).clicked() {
                    self.actions.push(Action::RecordAll(false));
                    ui.close();
                }
                if ui.button(tr("Aufnahmeordner öffnen")).clicked() {
                    self.actions.push(Action::OpenRecordFolder);
                    ui.close();
                }
            });
        }
        if ui.button(tr("Layout …")).clicked() {
            self.actions.push(Action::OpenLayoutDialog);
            ui.close();
        }
        if ui.button(if self.tour.is_some() { tr("Rundgang beenden") } else { tr("Rundgang starten (Kameras nacheinander)") }).clicked() {
            self.actions.push(Action::ToggleTour);
            ui.close();
        }
        ui.menu_button(tr("Bildanpassung"), |ui| {
            ui.label(egui::RichText::new(tr("Übersicht")).strong());
            for m in FitMode::ALL {
                if ui.radio(self.cfg.view.fit_grid == m, tr(m.label())).clicked() {
                    self.actions.push(Action::SetFit(false, m));
                    ui.close();
                }
            }
            ui.separator();
            ui.label(egui::RichText::new(tr("Vollansicht")).strong());
            for m in FitMode::ALL {
                if ui.radio(self.cfg.view.fit_single == m, tr(m.label())).clicked() {
                    self.actions.push(Action::SetFit(true, m));
                    ui.close();
                }
            }
        });
        ui.menu_button(tr("Ansicht"), |ui| {
            let v = &self.cfg.view;
            let flags: [(String, bool, fn(&mut config::ViewConfig) -> &mut bool); 7] = [
                (tr("Werkzeugleiste"), v.show_toolbar, |v| &mut v.show_toolbar),
                (tr("Statusleiste"), v.show_statusbar, |v| &mut v.show_statusbar),
                (tr("Kameranamen"), v.show_names, |v| &mut v.show_names),
                (tr("Uhrzeit"), v.show_clock, |v| &mut v.show_clock),
                (tr("Bildinfo (Auflösung, fps)"), v.show_info, |v| &mut v.show_info),
                (tr("Offline-Kameras nach hinten sortieren"), v.sink_offline, |v| &mut v.sink_offline),
                (tr("Immer im Vordergrund"), v.always_on_top, |v| &mut v.always_on_top),
            ];
            for (label, on, f) in flags {
                if ui.checkbox(&mut on.clone(), label).clicked() {
                    self.actions.push(Action::ViewFlag(f));
                    ui.close();
                }
            }
            ui.separator();
            if ui.button(if self.fullscreen { tr("Vollbild beenden  (F11)") } else { tr("Fenster-Vollbild  (F11)") }).clicked() {
                self.actions.push(Action::ToggleFullscreen);
                ui.close();
            }
        });
        ui.separator();
        if ui.button(tr("⚙ Einstellungen …")).clicked() {
            // Opened on a camera: that camera is preselected.
            let target = cam.filter(|i| !self.cams[*i].temp).or(match &self.view {
                View::Single(i) => Some(*i),
                _ => None,
            });
            self.actions.push(Action::OpenSettings(target));
            ui.close();
        }
        ui.menu_button(tr("Hilfe"), |ui| {
            if ui.button(tr("Anleitung öffnen")).clicked() {
                self.actions.push(Action::Help);
                ui.close();
            }
            if ui.button(tr("Über NapCam …")).clicked() {
                self.actions.push(Action::About);
                ui.close();
            }
        });
        if !self.cfg.security.view_password.is_empty() && ui.button(tr("Sperren")).clicked() {
            self.actions.push(Action::Lock);
            ui.close();
        }
        if self.tray.is_some() && ui.button(tr("In den Infobereich (Tray)")).clicked() {
            self.actions.push(Action::HideToTray);
            ui.close();
        }
        if ui.button(tr("Beenden")).clicked() {
            self.actions.push(Action::Quit);
            ui.close();
        }
    }

    fn draw_tile(&mut self, ui: &mut Ui, rect: Rect, i: usize, mode: TileMode) {
        let single = mode.single;
        let id = ui.scope_id().with(("tile", i, single, mode.slot));
        let resp = ui.interact(rect, id, Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, CornerRadius::ZERO, Color32::from_gray(14));

        // Home Assistant buttons: below the picture or on its lower edge.
        let buttons: Vec<HaButton> = self.ha_buttons.get(&self.cams[i].cfg.id).map(|(v, _)| v.clone()).unwrap_or_default();
        let bar_h = if rect.height() > 160.0 { 40.0 } else { 30.0 };
        let pic_rect = if !buttons.is_empty() && self.cfg.view.ha_buttons_below {
            Rect::from_min_max(rect.min, Pos2::new(rect.max.x, rect.max.y - bar_h))
        } else {
            rect
        };

        // Which picture: the main stream when shown large and live, the small one until then.
        let (want_hires, hd_loading) = if mode.hires {
            let c = &self.cams[i];
            if c.hires.has_fresh_frame() || c.usable_lores().is_none() {
                (true, false)
            } else {
                (false, true)
            }
        } else {
            (false, false)
        };
        let mut tex = self.texture(i, want_hires);
        if tex.is_none() && mode.hires {
            tex = self.texture(i, !want_hires);
        }

        let zkey = (i, single);
        let mut zoom = self.zoom.get(&zkey).copied().unwrap_or_default();
        let fit = self.cams[i].cfg.fit_or(if single { self.cfg.view.fit_single } else { self.cfg.view.fit_grid });

        // Arrows to page through the cameras in the full view.
        let pointer = ui.input(|inp| inp.pointer.hover_pos());
        let zone_w = (pic_rect.width() * 0.12).clamp(40.0, 110.0);
        let nav_zone = if single && self.cfg.view.nav_arrows && resp.hovered() {
            pointer.and_then(|p| {
                if !pic_rect.contains(p) {
                    None
                } else if p.x < pic_rect.min.x + zone_w {
                    Some(-1)
                } else if p.x > pic_rect.max.x - zone_w {
                    Some(1)
                } else {
                    None
                }
            })
        } else {
            None
        };

        if let Some((tid, size)) = tex {
            let img_rect = fit_rect(pic_rect, size, fit);
            // Scroll wheel zoom at the cursor.
            if resp.hovered() {
                let (scroll, pinch) = ui.input(|inp| {
                    let mut s = 0.0;
                    for e in &inp.events {
                        if let Event::MouseWheel { unit, delta, .. } = e {
                            s += match unit {
                                MouseWheelUnit::Point => delta.y,
                                MouseWheelUnit::Line => delta.y * 40.0,
                                MouseWheelUnit::Page => delta.y * 400.0,
                            };
                        }
                    }
                    (s, inp.zoom_delta())
                });
                let factor = if scroll != 0.0 { (scroll * 0.0025).exp() } else { pinch };
                if (factor - 1.0).abs() > 1e-4 {
                    if let Some(p) = resp.hover_pos() {
                        let uv0 = zoom.uv();
                        let rel = ((p - img_rect.min) / img_rect.size()).clamp(Vec2::ZERO, Vec2::splat(1.0));
                        let uv_p = uv0.min.to_vec2() + rel * uv0.size();
                        zoom.z = (zoom.z * factor).clamp(1.0, 24.0);
                        let min = uv_p - rel / zoom.z;
                        zoom.c = min + Vec2::splat(0.5 / zoom.z);
                        zoom.clamp();
                        self.auto_return = None;
                    }
                }
            }
            // Move the zoomed picture: middle mouse button anywhere, left button in the full view.
            // (In the overview the left button drags the tile to another place instead.)
            let panning = resp.dragged_by(egui::PointerButton::Middle) || (single && resp.dragged_by(egui::PointerButton::Primary));
            if panning && zoom.z > 1.0 {
                let d = resp.drag_delta();
                zoom.c -= d / img_rect.size() / zoom.z;
                zoom.clamp();
            }
            if zoom.z > 1.0 && resp.hovered() && nav_zone.is_none() && (single || panning) {
                ui.ctx().set_cursor_icon(if resp.dragged() { CursorIcon::Grabbing } else { CursorIcon::Grab });
            }
            let pic_painter = ui.painter_at(pic_rect);
            pic_painter.image(tid, img_rect, zoom.uv(), Color32::WHITE);
        } else {
            // Symbol + short text; the full message is shown when hovering the tile.
            let st = self.cams[i].handle(want_hires).status();
            let (kind, short) = status_short(&st);
            let size = (pic_rect.width().min(pic_rect.height()) * 0.22).clamp(22.0, 70.0);
            let c = pic_rect.center() - Vec2::new(0.0, size * 0.25);
            draw_camera_symbol(&painter, c, size, kind);
            let col = match kind {
                CamState::Unavailable => Color32::from_rgb(225, 120, 105),
                CamState::Problem => Color32::from_rgb(235, 175, 90),
                _ => Color32::from_gray(160),
            };
            painter.text(c + Vec2::new(0.0, size * 0.62 + 8.0), Align2::CENTER_TOP, short, FontId::proportional(14.0), col);
            if kind != CamState::Connecting && resp.hovered() {
                egui::Tooltip::always_open(ui.ctx().clone(), ui.layer_id(), id.with("err"), egui::PopupAnchor::Pointer)
                    .show(|ui| ui.label(crate::i18n::tr_status(&st.text)));
            }
        }

        if resp.middle_clicked() {
            zoom = Zoom::default();
        }
        if zoom.z <= 1.0001 {
            self.zoom.remove(&zkey);
        } else {
            self.zoom.insert(zkey, zoom);
        }

        // Overlays
        let cam = &self.cams[i];
        if self.cfg.view.show_names {
            badge(&painter, rect.min + Vec2::new(6.0, 6.0), Align2::LEFT_TOP, &cam.cfg.name, Color32::WHITE, Color32::from_black_alpha(140));
        }
        let mut right_y = 6.0;
        if cam.hires.record_requested() {
            // Drawn, not a font character: a red dot (blinking while recording) + "REC".
            let recording = cam.hires.is_recording();
            let col = if recording { Color32::from_rgb(235, 40, 40) } else { Color32::from_rgb(240, 160, 60) };
            let txt = if recording { "REC".to_string() } else { tr("REC wartet …") };
            let galley = painter.layout_no_wrap(txt, FontId::proportional(13.0), Color32::WHITE);
            let h = galley.size().y + 6.0;
            let w = galley.size().x + h + 10.0;
            let r = Rect::from_min_size(Pos2::new(rect.max.x - 6.0 - w, rect.min.y + right_y), Vec2::new(w, h));
            painter.rect_filled(r, CornerRadius::same(4), Color32::from_black_alpha(160));
            let t = ui.input(|i| i.time);
            let on = !recording || (t * 1.25).fract() < 0.7;
            let c = Pos2::new(r.min.x + 4.0 + h / 2.0 - 2.0, r.center().y);
            if on {
                painter.circle_filled(c, h * 0.3, col);
            } else {
                painter.circle_stroke(c, h * 0.3, Stroke::new(1.5, col));
            }
            painter.galley(Pos2::new(c.x + h * 0.3 + 6.0, r.min.y + 3.0), galley, Color32::WHITE);
            if recording {
                ui.ctx().request_repaint_after(Duration::from_millis(200));
            }
            right_y += h + 6.0;
        }
        if hd_loading {
            badge(&painter, Pos2::new(rect.max.x - 6.0, rect.min.y + right_y), Align2::RIGHT_TOP, tr("HD lädt …"), Color32::from_gray(200), Color32::from_black_alpha(140));
        }
        let bottom_y = if !buttons.is_empty() && !self.cfg.view.ha_buttons_below { bar_h + 4.0 } else { 0.0 };
        if zoom.z > 1.01 {
            badge(&painter, pic_rect.left_bottom() + Vec2::new(6.0, -6.0 - bottom_y), Align2::LEFT_BOTTOM, &format!("{:.1}×", zoom.z), Color32::WHITE, Color32::from_black_alpha(140));
        }
        let st = cam.handle(want_hires).status();
        if self.cfg.view.show_info && st.width > 0 {
            let txt = format!("{}×{} · {:.0} fps · {}", st.width, st.height, st.fps, st.codec);
            let y = if single && self.cfg.view.show_clock { 34.0 } else { 6.0 };
            badge(&painter, pic_rect.right_bottom() + Vec2::new(-6.0, -y - bottom_y), Align2::RIGHT_BOTTOM, &txt, Color32::from_gray(220), Color32::from_black_alpha(140));
        }
        if tex.is_some() && !st.ok {
            // Old picture still shown: small symbol + short text instead of the long message.
            let (kind, short) = status_short(&st);
            if kind != CamState::Connecting {
                let galley = painter.layout_no_wrap(short, FontId::proportional(13.0), Color32::WHITE);
                let h = galley.size().y + 8.0;
                let w = galley.size().x + h + 14.0;
                let r = Rect::from_center_size(pic_rect.center_bottom() + Vec2::new(0.0, -6.0 - bottom_y - h / 2.0), Vec2::new(w, h));
                painter.rect_filled(r, CornerRadius::same(4), Color32::from_black_alpha(170));
                draw_camera_symbol(&painter, Pos2::new(r.min.x + 6.0 + h / 2.0, r.center().y), h * 0.8, kind);
                painter.galley(Pos2::new(r.min.x + h + 10.0, r.min.y + 4.0), galley, Color32::WHITE);
            }
        }
        if !single && resp.hovered() && self.drag_src.is_none() {
            painter.rect_stroke(rect.shrink(0.5), CornerRadius::ZERO, Stroke::new(1.0, Color32::from_gray(90)), egui::StrokeKind::Inside);
        }
        if self.drag_src.is_some() && !single {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        }

        // Paging arrows.
        if single && self.cfg.view.nav_arrows && resp.hovered() && self.order().len() > 1 {
            for dir in [-1i32, 1] {
                let zr = if dir < 0 {
                    Rect::from_min_max(pic_rect.min, Pos2::new(pic_rect.min.x + zone_w, pic_rect.max.y))
                } else {
                    Rect::from_min_max(Pos2::new(pic_rect.max.x - zone_w, pic_rect.min.y), pic_rect.max)
                };
                let active = nav_zone == Some(dir);
                if active {
                    painter.rect_filled(zr, CornerRadius::ZERO, Color32::from_black_alpha(70));
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                }
                let c = zr.center();
                let s = if active { 22.0 } else { 16.0 };
                let a = if active { 230 } else { 90 };
                let pts = if dir < 0 {
                    vec![Pos2::new(c.x + s * 0.5, c.y - s), Pos2::new(c.x - s * 0.6, c.y), Pos2::new(c.x + s * 0.5, c.y + s)]
                } else {
                    vec![Pos2::new(c.x - s * 0.5, c.y - s), Pos2::new(c.x + s * 0.6, c.y), Pos2::new(c.x - s * 0.5, c.y + s)]
                };
                painter.circle_filled(c, s * 1.5, Color32::from_black_alpha(if active { 120 } else { 60 }));
                painter.add(egui::Shape::convex_polygon(pts, Color32::from_white_alpha(a), Stroke::NONE));
            }
        }

        // Home Assistant buttons (registered after the tile, so they get the clicks).
        if !buttons.is_empty() {
            let bar = if self.cfg.view.ha_buttons_below {
                Rect::from_min_max(Pos2::new(rect.min.x, rect.max.y - bar_h), rect.max)
            } else {
                Rect::from_min_max(Pos2::new(rect.min.x, rect.max.y - bar_h - 6.0), Pos2::new(rect.max.x, rect.max.y - 6.0))
            };
            if self.cfg.view.ha_buttons_below {
                painter.rect_filled(bar, CornerRadius::ZERO, Color32::from_gray(22));
            }
            let n = buttons.len() as f32;
            let gap = 8.0;
            let bw = ((bar.width() - 16.0 - gap * (n - 1.0)) / n).min(200.0);
            let bh = bar_h - 8.0;
            let total = bw * n + gap * (n - 1.0);
            let mut x = bar.center().x - total / 2.0;
            for (k, b) in buttons.iter().enumerate() {
                let r = Rect::from_min_size(Pos2::new(x, bar.center().y - bh / 2.0), Vec2::new(bw, bh));
                x += bw + gap;
                let br = ui.interact(r, id.with(("ha", k)), Sense::click());
                let bg = if br.hovered() { b.bg.gamma_multiply(1.25) } else { b.bg };
                painter.rect_filled(r, CornerRadius::same(5), bg);
                if br.hovered() {
                    painter.rect_stroke(r, CornerRadius::same(5), Stroke::new(1.5, Color32::WHITE), egui::StrokeKind::Inside);
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                }
                let font = FontId::proportional(if bh > 28.0 { 15.0 } else { 13.0 });
                let galley = painter.layout(b.spec.label.clone(), font, b.fg, bw - 8.0);
                painter.galley(r.center() - galley.size() / 2.0, galley, b.fg);
                if br.clicked() {
                    self.actions.push(Action::HaPress(i, k));
                    self.auto_return = None;
                }
            }
        }

        // Clicks
        if let (Some(dir), true) = (nav_zone, resp.clicked()) {
            self.actions.push(Action::Nav(dir));
            self.auto_return = None;
            self.tour = None;
        } else if resp.double_clicked() && nav_zone.is_none() && !self.arrange {
            self.actions.push(Action::ToggleView(i));
            self.auto_return = None;
        } else if resp.clicked() && mode.small_of_big {
            if let Some(slot) = mode.slot {
                self.actions.push(Action::FillBig(slot));
            }
        }
        // Drag & drop: drop a tile on another one to swap them (left button, also when zoomed in).
        if !single {
            if resp.drag_started_by(egui::PointerButton::Primary) {
                self.drag_src = mode.slot;
            }
            if resp.drag_stopped_by(egui::PointerButton::Primary) {
                if let (Some(src), Some(p)) = (self.drag_src.take(), ui.input(|inp| inp.pointer.interact_pos())) {
                    if let Some(dst) = self.tile_rects.iter().position(|r| r.contains(p)) {
                        self.actions.push(Action::SwapSlots(src, dst));
                    }
                }
            }
        }
        resp.context_menu(|ui| self.context_menu(ui, Some(i)));
    }

    /// More cameras than places in the layout: the extra ones show up as mini pictures at
    /// the lower edge when the mouse touches it. Click = full view, drag onto a tile = swap.
    fn draw_overflow_strip(&mut self, ui: &mut Ui, full: Rect, order: &[usize], slots: usize) {
        let extra: Vec<(usize, usize)> = order.iter().copied().enumerate().skip(slots).collect();
        if extra.is_empty() {
            self.strip_open = false;
            return;
        }
        let n = extra.len();
        let strip_h = (full.height() * 0.17).clamp(76.0, 140.0);
        let strip = Rect::from_min_max(Pos2::new(full.min.x, full.max.y - strip_h), full.max);
        let trigger = Rect::from_min_max(Pos2::new(full.min.x, full.max.y - 34.0), full.max);
        let ptr = ui.input(|i| i.pointer.hover_pos());
        let dragging_thumb = self.drag_src.map(|s| s >= slots).unwrap_or(false);
        let inside = ptr.map(|p| if self.strip_open { strip.expand2(Vec2::new(0.0, 8.0)).contains(p) } else { trigger.contains(p) }).unwrap_or(false);
        let was_open = self.strip_open;
        let forced = self.shot.is_some() && std::env::var("NAPCAM_SHOT_STRIP").is_ok();
        self.strip_open = inside || dragging_thumb || forced;
        if self.strip_open != was_open {
            ui.ctx().request_repaint();
        }
        if !self.strip_open {
            // small hint at the lower edge
            let txt = tf("+{n} Kameras", &[("n", &n as &dyn std::fmt::Display)]);
            badge(ui.painter(), Pos2::new(full.center().x, full.max.y - 4.0), Align2::CENTER_BOTTOM, txt, Color32::from_gray(210), Color32::from_black_alpha(150));
            return;
        }
        ui.painter().rect_filled(strip, CornerRadius::ZERO, Color32::from_black_alpha(225));
        let gap = 8.0;
        let avail = strip.width() - 16.0;
        let mut th = strip_h - 30.0;
        let mut tw = th * 16.0 / 9.0;
        if n as f32 * tw + gap * (n as f32 - 1.0) > avail {
            tw = ((avail - gap * (n as f32 - 1.0)) / n as f32).max(36.0);
            th = tw * 9.0 / 16.0;
        }
        let total = n as f32 * tw + gap * (n as f32 - 1.0);
        let mut x = strip.center().x - total / 2.0;
        let y = strip.min.y + 8.0;
        for (pos, cam_i) in extra {
            let r = Rect::from_min_size(Pos2::new(x, y), Vec2::new(tw, th));
            x += tw + gap;
            let resp = ui.interact(r, ui.scope_id().with(("thumb", cam_i)), Sense::click_and_drag());
            let p = ui.painter_at(r.expand(2.0));
            p.rect_filled(r, CornerRadius::same(3), Color32::from_gray(18));
            let st = self.cams[cam_i].handle(false).status();
            match self.texture(cam_i, false) {
                Some((tid, size)) => {
                    p.image(tid, fit_rect(r, size, FitMode::Fit), Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                }
                None => {
                    let (kind, _) = status_short(&st);
                    if kind != CamState::Connecting {
                        draw_camera_symbol(&p, r.center(), th * 0.55, kind);
                    }
                }
            }
            let offline = !st.ok && self.texture_age_secs(cam_i) > 5.0;
            if offline {
                p.rect_filled(r, CornerRadius::same(3), Color32::from_black_alpha(110));
            }
            let hot = resp.hovered() || self.drag_src == Some(pos);
            p.rect_stroke(r, CornerRadius::same(3), Stroke::new(if hot { 2.0 } else { 1.0 }, if hot { Color32::from_rgb(110, 180, 250) } else { Color32::from_gray(70) }), egui::StrokeKind::Outside);
            let max_chars = ((tw / 6.8) as usize).max(4);
            let name: String = self.cams[cam_i].cfg.name.chars().take(max_chars).collect();
            ui.painter().text(Pos2::new(r.center().x, r.max.y + 4.0), Align2::CENTER_TOP, name, FontId::proportional(12.0), Color32::from_gray(215));
            if resp.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }
            if resp.drag_started_by(egui::PointerButton::Primary) {
                self.drag_src = Some(pos);
            }
            if resp.drag_stopped_by(egui::PointerButton::Primary) {
                if let (Some(src), Some(pt)) = (self.drag_src.take(), ui.input(|inp| inp.pointer.interact_pos())) {
                    if let Some(dst) = self.tile_rects.iter().position(|t| t.contains(pt)) {
                        self.actions.push(Action::SwapSlots(src, dst));
                    }
                }
            } else if resp.clicked() {
                self.actions.push(Action::SetView(View::Single(cam_i)));
            }
        }
    }

    /// Age of the newest picture of a camera in seconds (large when there is none).
    fn texture_age_secs(&self, i: usize) -> f32 {
        self.cams.get(i).and_then(|c| c.handle(false).frame()).map(|f| f.at.elapsed().as_secs_f32()).unwrap_or(1e6)
    }

    fn draw_views(&mut self, ui: &mut Ui) {
        let full = ui.max_rect();
        ui.painter().rect_filled(full, CornerRadius::ZERO, Color32::from_gray(6));
        if self.cams.is_empty() {
            let resp = ui.interact(full, ui.scope_id().with("empty"), Sense::click());
            ui.painter().text(
                full.center(),
                Align2::CENTER_CENTER,
                tr("Keine Kamera eingerichtet – Rechtsklick > Einstellungen"),
                FontId::proportional(16.0),
                Color32::from_gray(170),
            );
            if resp.double_clicked() {
                self.actions.push(Action::OpenSettings(None));
            }
            resp.context_menu(|ui| self.context_menu(ui, None));
            return;
        }
        let big_mode = TileMode { single: true, hires: true, slot: None, small_of_big: false };
        match self.view.clone() {
            View::Single(i) if i < self.cams.len() => self.draw_tile(ui, full, i, big_mode),
            View::Multi(list) if list.iter().all(|i| *i < self.cams.len()) => {
                let def = layout::auto_for(list.len());
                let rects = def.rects(full, self.cfg.view.tile_gap.max(0.0));
                for (k, r) in rects.iter().enumerate() {
                    match list.get(k) {
                        Some(i) => self.draw_tile(ui, *r, *i, big_mode),
                        None => {
                            ui.painter().rect_filled(*r, CornerRadius::ZERO, Color32::from_gray(11));
                        }
                    }
                }
            }
            _ => {
                let def = self.layout();
                let gap = self.cfg.view.tile_gap.max(0.0);
                let rects = def.rects(full, gap);
                self.tile_rects = rects.clone();
                let order = self.order();
                let bigs = def.big_count();
                for (slot, r) in rects.iter().enumerate() {
                    match order.get(slot) {
                        Some(i) => {
                            let mode = TileMode { single: false, hires: slot < bigs, slot: Some(slot), small_of_big: bigs > 0 && slot >= bigs };
                            self.draw_tile(ui, *r, *i, mode)
                        }
                        None => {
                            let resp = ui.interact(*r, ui.scope_id().with(("free", slot)), Sense::click());
                            ui.painter().rect_filled(*r, CornerRadius::ZERO, Color32::from_gray(11));
                            resp.context_menu(|ui| self.context_menu(ui, None));
                        }
                    }
                }
                self.draw_overflow_strip(ui, full, &order, rects.len());
                // Drag & drop feedback.
                if let (Some(src), Some(p)) = (self.drag_src, ui.input(|inp| inp.pointer.hover_pos())) {
                    if let Some(dst) = rects.iter().position(|r| r.contains(p)) {
                        ui.painter().rect_stroke(rects[dst].shrink(2.0), CornerRadius::same(3), Stroke::new(3.0, Color32::from_rgb(90, 170, 250)), egui::StrokeKind::Inside);
                    }
                    if let Some(i) = order.get(src) {
                        if let Some(r) = rects.get(src) {
                            ui.painter().rect_filled(*r, CornerRadius::ZERO, Color32::from_black_alpha(120));
                        }
                        badge(ui.painter(), p + Vec2::new(12.0, 12.0), Align2::LEFT_TOP, &self.cams[*i].cfg.name, Color32::WHITE, Color32::from_rgb(40, 90, 140));
                    }
                }
            }
        }
        if self.cfg.view.show_clock {
            let now = chrono::Local::now();
            const DAYS: [&str; 7] = ["Mo", "Di", "Mi", "Do", "Fr", "Sa", "So"];
            use chrono::Datelike;
            let txt = format!("{} {}", tr(DAYS[now.weekday().num_days_from_monday() as usize]), now.format("%d.%m.%Y  %H:%M:%S"));
            badge(ui.painter(), full.right_bottom() + Vec2::new(-6.0, -6.0), Align2::RIGHT_BOTTOM, &txt, Color32::from_gray(230), Color32::from_black_alpha(140));
            let ms = 1000 - now.timestamp_subsec_millis().min(999);
            ui.ctx().request_repaint_after(Duration::from_millis(ms as u64 + 5));
        }
        let hint_left = self.hint_until.saturating_duration_since(Instant::now());
        if !hint_left.is_zero() && !self.cfg.view.show_toolbar {
            let a = (hint_left.as_secs_f32().min(1.0) * 255.0) as u8;
            badge(
                ui.painter(),
                full.center_bottom() + Vec2::new(0.0, -34.0),
                Align2::CENTER_BOTTOM,
                tr("Doppelklick: Kamera groß / zurück   ·   Mausrad: Zoom   ·   Rechtsklick: Menü   ·   Pfeile am Rand: blättern"),
                Color32::from_white_alpha(a),
                Color32::from_black_alpha(a / 2 + a / 4),
            );
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
    }

    fn draw_toolbar(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            if ui.selectable_label(self.view == View::Grid, tr("Übersicht")).clicked() {
                self.actions.push(Action::SetView(View::Grid));
            }
            ui.separator();
            for i in self.order() {
                let c = &self.cams[i];
                let sel = self.view.shows(i);
                let rec = if c.hires.is_recording() { " ●" } else { "" };
                if ui.selectable_label(sel, format!("{}{}", c.cfg.name, rec)).clicked() {
                    self.actions.push(Action::SetView(View::Single(i)));
                }
            }
            ui.separator();
            match self.view.clone() {
                View::Single(i) => {
                    let rec = self.cams.get(i).map(|c| c.hires.record_requested()).unwrap_or(false);
                    if ui.button(if rec { tr("⏹ Stopp") } else { tr("⏺ Aufnahme") }).clicked() {
                        self.actions.push(Action::ToggleRecord(i));
                    }
                    if ui.button(tr("Schnappschuss")).clicked() {
                        self.actions.push(Action::Snapshot(i));
                    }
                }
                View::Grid | View::Multi(_) => {
                    let any = self.cams.iter().any(|c| c.hires.record_requested());
                    if ui.button(if any { tr("⏹ Alle stoppen") } else { tr("⏺ Alle aufnehmen") }).clicked() {
                        self.actions.push(Action::RecordAll(!any));
                    }
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("⚙").on_hover_text(tr("Einstellungen")).clicked() {
                    let cur = match &self.view {
                        View::Single(i) => Some(*i),
                        _ => None,
                    };
                    self.actions.push(Action::OpenSettings(cur));
                }
                if ui.button(tr("Layout …")).clicked() {
                    self.actions.push(Action::OpenLayoutDialog);
                }
                if ui.button("⛶").on_hover_text(tr("Fenster-Vollbild (F11)")).clicked() {
                    self.actions.push(Action::ToggleFullscreen);
                }
            });
        });
    }

    fn draw_statusbar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            for c in &self.cams {
                let shown = match &self.view {
                    View::Single(_) | View::Multi(_) if c.hires.demand() == Demand::Active && c.hires.has_fresh_frame() => &c.hires,
                    _ => c.handle(false),
                };
                let st = shown.status();
                let dot = match (st.ok, shown.demand()) {
                    (false, _) => Color32::from_rgb(230, 90, 80),
                    (true, Demand::Active) => Color32::from_rgb(90, 200, 110),
                    (true, Demand::Parked) => Color32::from_rgb(110, 150, 220),
                    (true, Demand::Off) => Color32::from_gray(110),
                };
                ui.colored_label(dot, "●");
                let detail = if st.width > 0 { format!("{}×{} {:.0} fps", st.width, st.height, st.fps) } else { crate::i18n::tr_status(&st.text) };
                ui.label(egui::RichText::new(format!("{} {}", c.cfg.name, detail)).small()).on_hover_text(format!(
                    "{}\n{} · {} · {:.0} kbit/s",
                    crate::i18n::tr_status(&st.text), st.codec, shown.params.url, st.kbps
                ));
                ui.add_space(6.0);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(m) = &self.mqtt {
                    ui.label(egui::RichText::new(format!("MQTT: {}", m.status())).small());
                }
                let recs = self.cams.iter().filter(|c| c.hires.is_recording()).count();
                if recs > 0 {
                    ui.colored_label(Color32::from_rgb(240, 70, 70), egui::RichText::new(tf("● {recs} Aufnahme(n)", &[("recs", &recs as &dyn std::fmt::Display)])).small());
                }
            });
        });
    }

    fn keyboard(&mut self, ctx: &egui::Context) {
        if ctx.egui_wants_keyboard_input() || self.settings.is_some() {
            return;
        }
        let keys: Vec<(Key, egui::Modifiers)> = ctx.input(|i| {
            i.events
                .iter()
                .filter_map(|e| match e {
                    Event::Key { key, pressed: true, repeat: false, modifiers, .. } => Some((*key, *modifiers)),
                    _ => None,
                })
                .collect()
        });
        for (k, m) in keys {
            let num = [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9];
            if let Some(n) = num.iter().position(|x| *x == k) {
                if let Some(i) = self.order().get(n).copied() {
                    self.actions.push(Action::SetView(View::Single(i)));
                }
                continue;
            }
            match k {
                Key::Num0 | Key::Backspace => self.actions.push(Action::SetView(View::Grid)),
                Key::ArrowLeft | Key::PageUp if !matches!(self.view, View::Grid) => self.actions.push(Action::Nav(-1)),
                Key::ArrowRight | Key::PageDown | Key::Space if !matches!(self.view, View::Grid) => self.actions.push(Action::Nav(1)),
                Key::Escape => {
                    if self.arrange {
                        self.actions.push(Action::ToggleArrange);
                    } else if self.tour.is_some() {
                        self.actions.push(Action::ToggleTour);
                    } else if !matches!(self.view, View::Grid) {
                        self.actions.push(Action::SetView(View::Grid));
                    } else if self.fullscreen {
                        self.actions.push(Action::ToggleFullscreen);
                    }
                }
                Key::F11 => self.actions.push(Action::ToggleFullscreen),
                Key::R if m.ctrl => {
                    if let View::Single(i) = self.view.clone() {
                        self.actions.push(Action::ToggleRecord(i));
                    }
                }
                Key::S if m.ctrl => {
                    if let View::Single(i) = self.view.clone() {
                        self.actions.push(Action::Snapshot(i));
                    }
                }
                Key::E if m.ctrl => self.actions.push(Action::OpenSettings(None)),
                Key::T if m.ctrl => self.actions.push(Action::ViewFlag(|v| &mut v.show_toolbar)),
                _ => {}
            }
        }
    }

    fn draw_lock(&mut self, ui: &mut Ui) {
        let full = ui.max_rect();
        ui.painter().rect_filled(full, CornerRadius::ZERO, Color32::from_gray(8));
        let size = Vec2::new(320.0, 170.0);
        let r = Rect::from_center_size(full.center(), size);
        ui.scope_builder(egui::UiBuilder::new().max_rect(r), |ui| {
            egui::Frame::new().fill(Color32::from_gray(24)).corner_radius(8.0).inner_margin(egui::Margin::same(16)).show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.label(egui::RichText::new(crate::i18n::tr("NapCam ist gesperrt")).size(18.0).strong());
                    ui.add_space(8.0);
                    let resp = ui.add(egui::TextEdit::singleline(&mut self.unlock_input).password(true).hint_text(crate::i18n::tr("Passwort")).desired_width(220.0));
                    resp.request_focus();
                    let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    ui.add_space(6.0);
                    if ui.button(crate::i18n::tr("Entsperren")).clicked() || enter {
                        if crate::secret::check_password(&self.unlock_input, &self.cfg.security.view_password) {
                            self.locked = false;
                            self.unlock_error = false;
                        } else {
                            self.unlock_error = true;
                        }
                        self.unlock_input.clear();
                    }
                    if self.unlock_error {
                        ui.colored_label(Color32::from_rgb(230, 110, 90), crate::i18n::tr("Falsches Passwort"));
                    }
                });
            });
        });
    }

    fn draw_settings_prompt(&mut self, ctx: &egui::Context) {
        let Some((cam, mut input, mut wrong)) = self.settings_prompt.take() else { return };
        let mut open = true;
        let mut done = false;
        egui::Window::new(crate::i18n::tr("Einstellungen"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.label(crate::i18n::tr("Passwort für die Einstellungen"));
                let resp = ui.add(egui::TextEdit::singleline(&mut input).password(true).desired_width(220.0));
                resp.request_focus();
                let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                if ui.button("OK").clicked() || enter {
                    if crate::secret::check_password(&input, &self.cfg.security.settings_password) {
                        done = true;
                    } else {
                        wrong = true;
                        input.clear();
                    }
                }
                if wrong {
                    ui.colored_label(Color32::from_rgb(230, 110, 90), crate::i18n::tr("Falsches Passwort"));
                }
            });
        if done {
            self.settings_unlocked_until = Some(Instant::now() + Duration::from_secs(300));
            let tab = self.pending_tab.take();
            self.request_settings(cam, tab);
        } else if open {
            self.settings_prompt = Some((cam, input, wrong));
        }
    }

    fn draw_layout_dialog(&mut self, ctx: &egui::Context) {
        if !self.layout_dialog {
            return;
        }
        let mut open = true;
        let n = self.cams.iter().filter(|c| !c.temp).count();
        let cur = self.cfg.view.layout.clone();
        let presets = layout::presets();
        let grids: Vec<LayoutDef> = std::iter::once(layout::auto_for(n)).chain(presets.iter().filter(|l| l.big.is_empty()).cloned()).collect();
        let bigs: Vec<LayoutDef> = presets.iter().filter(|l| !l.big.is_empty()).cloned().collect();
        let own = self.cfg.view.own_layouts.clone();
        let mut chosen: Option<String> = None;
        let mut edit = false;
        egui::Window::new(crate::i18n::tr("Layout wählen"))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_width(700.0)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().max_height(ui.ctx().content_rect().height() * 0.75).show(ui, |ui| {
                    for (title, list) in [(tr("Raster"), &grids), (tr("Große und kleine Kacheln"), &bigs), (tr("Eigene Ansichten"), &own)] {
                        ui.label(egui::RichText::new(crate::i18n::tr(&title)).strong());
                        if list.is_empty() {
                            ui.label(egui::RichText::new(crate::i18n::tr("Noch keine – unten „Eigene Ansichten bearbeiten …“")).weak());
                        }
                        ui.horizontal_wrapped(|ui| {
                            for l in list.iter() {
                                if layout_card(ui, l, l.id == cur).clicked() {
                                    chosen = Some(l.id.clone());
                                }
                            }
                        });
                        ui.add_space(8.0);
                    }
                });
                ui.separator();
                if ui.button(crate::i18n::tr("Eigene Ansichten bearbeiten …")).clicked() {
                    edit = true;
                }
            });
        if let Some(id) = chosen {
            self.actions.push(Action::SetLayout(id));
            open = false;
        }
        if edit {
            self.actions.push(Action::OpenSettingsTab(None, Tab::Layouts));
            open = false;
        }
        self.layout_dialog = open;
    }

    fn draw_decoder_prompt(&mut self, ctx: &egui::Context) {
        if !self.decoder_prompt {
            return;
        }
        let state = crate::h264lib::download_state();
        let mut open = true;
        let mut later = false;
        egui::Window::new(tr("H.264-Decoder fehlt"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(480.0)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.label(tr("NapCam enthält aus Lizenzgründen keinen H.264-Decoder. Fast alle Kameras brauchen ihn. Er kommt direkt von Cisco (OpenH264, freie BSD-Lizenz) und wird nach dem Laden mit Ciscos Prüfsummen kontrolliert."));
                ui.add_space(4.0);
                ui.label(egui::RichText::new(format!("{}: {}", tr("Quelle"), crate::h264lib::url())).small().weak());
                ui.label(egui::RichText::new(tr("Größe: etwa 0,5 MB. Es wird nichts geladen, bevor Sie klicken.")).small().weak());
                ui.label(egui::RichText::new(tr("Mit ffmpeg im Ordner „ffmpeg“ neben NapCam läuft H.264 auch ohne diese Datei.")).small().weak());
                ui.add_space(8.0);
                match &state {
                    crate::h264lib::Download::Running => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(tr("Wird geladen …"));
                        });
                    }
                    crate::h264lib::Download::Failed(e) => {
                        ui.colored_label(Color32::from_rgb(230, 110, 90), tf("Download fehlgeschlagen: {e}", &[("e", e as &dyn std::fmt::Display)]));
                    }
                    _ => {}
                }
                ui.horizontal(|ui| {
                    let running = state == crate::h264lib::Download::Running;
                    if ui.add_enabled(!running, egui::Button::new(tr("Jetzt von Cisco laden"))).clicked() {
                        crate::h264lib::start_download(ui.ctx());
                    }
                    if ui.add_enabled(!running, egui::Button::new(tr("Datei selbst auswählen …"))).clicked() {
                        if let Some(f) = rfd::FileDialog::new().set_title(crate::h264lib::FILE).pick_file() {
                            match crate::h264lib::install_from(&f) {
                                Ok(_) => {
                                    for c in &self.cams {
                                        c.hires.retry_decoder();
                                        if let Some(l) = &c.lores {
                                            l.retry_decoder();
                                        }
                                    }
                                    self.decoder_prompt = false;
                                }
                                Err(e) => self.toast(e),
                            }
                        }
                    }
                    if ui.add_enabled(!running, egui::Button::new(tr("Später"))).clicked() {
                        later = true;
                    }
                });
            });
        if later || !open {
            self.decoder_prompt = false;
            self.decoder_dismissed = true;
        }
    }

    fn draw_about(&mut self, ctx: &egui::Context) {
        if !self.about {
            return;
        }
        let mut open = true;
        egui::Window::new(crate::i18n::tr("Über NapCam"))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_width(560.0)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("NapCam").size(22.0).strong());
                    ui.label(egui::RichText::new(format!("{} {}", crate::i18n::tr("Version"), env!("CARGO_PKG_VERSION"))).size(16.0));
                });
                ui.label(format!("{}: {}", crate::i18n::tr("Erstellt"), env!("NAPCAM_BUILD_DATE")));
                ui.label(crate::i18n::tr("Schlanker Viewer für bis zu 24 Netzwerkkameras mit Home-Assistant-Anbindung."));
                ui.add_space(6.0);
                egui::Grid::new("aboutgrid").num_columns(2).spacing([10.0, 4.0]).show(ui, |ui| {
                    ui.label(crate::i18n::tr("Einstellungen"));
                    ui.label(Config::path().display().to_string());
                    ui.end_row();
                    ui.label(crate::i18n::tr("Programm"));
                    ui.label(std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default());
                    ui.end_row();
                    ui.label("ffmpeg");
                    ui.label(crate::stream::ffmpeg_exe(&self.cfg.view.ffmpeg_path).map(|p| p.display().to_string()).unwrap_or_else(|| crate::i18n::tr("nicht gefunden")));
                    ui.end_row();
                });
                ui.add_space(6.0);
                ui.label(egui::RichText::new(crate::i18n::tr("Verwendete Komponenten und Lizenzen")).strong());
                egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                    egui::Grid::new("licgrid").num_columns(2).striped(true).spacing([12.0, 3.0]).show(ui, |ui| {
                        for (name, lic) in crate::docs::LICENSES {
                            ui.label(*name);
                            ui.label(*lic);
                            ui.end_row();
                        }
                    });
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.button(crate::i18n::tr("Anleitung öffnen")).clicked() {
                        crate::docs::open_help(&self.cfg.view.language);
                    }
                    if ui.button(crate::i18n::tr("Lizenztexte öffnen")).clicked() {
                        crate::docs::open_licenses();
                    }
                });
            });
        self.about = open;
    }

    fn draw_toast(&mut self, ctx: &egui::Context) {
        let Some((msg, at)) = self.toast.clone() else { return };
        let age = at.elapsed().as_secs_f32();
        if age > 3.5 {
            self.toast = None;
            return;
        }
        let a = ((3.5 - age).min(0.5) * 2.0).clamp(0.0, 1.0);
        egui::Area::new(egui::Id::unique("toast"))
            .anchor(Align2::CENTER_TOP, Vec2::new(0.0, 16.0))
            .interactable(false)
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(Color32::from_black_alpha((200.0 * a) as u8))
                    .corner_radius(6.0)
                    .inner_margin(egui::Margin::symmetric(14, 8))
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new(msg).size(16.0).color(Color32::from_white_alpha((255.0 * a) as u8)));
                    });
            });
        ctx.request_repaint_after(Duration::from_millis(50));
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CamState {
    Connecting,
    Unavailable,
    Problem,
}

/// Short text for a stream status (the long message stays available as tooltip).
fn status_short(st: &crate::stream::StreamStatus) -> (CamState, String) {
    let t = st.text.as_str();
    let has = |k: &str| t.contains(k);
    if st.ok || has("Verbinde") || has("warte auf Bild") || has("Geparkt") || has("Getrennt") {
        return (CamState::Connecting, tr("Verbinde …"));
    }
    if has("ffmpeg nicht gefunden") || has("ffmpeg nicht startbar") {
        return (CamState::Problem, tr("ffmpeg fehlt"));
    }
    if has("H.264-Decoder") {
        return (CamState::Problem, tr("Decoder fehlt"));
    }
    if has("Keine Adresse") {
        return (CamState::Problem, tr("Keine Adresse"));
    }
    if has("Anmeldung") || has("401") {
        return (CamState::Problem, tr("Anmeldung fehlgeschlagen"));
    }
    if has("ffmpeg") || has("Kein unterstützter") {
        return (CamState::Problem, tr("Format nicht unterstützt"));
    }
    if has("Bildfehler") || has("Dekodier") || has("JPEG-Fehler") {
        return (CamState::Problem, tr("Bildstörung"));
    }
    (CamState::Unavailable, tr("Nicht verfügbar"))
}

/// Drawn camera symbol; crossed out when the camera is not available.
fn draw_camera_symbol(p: &egui::Painter, c: Pos2, size: f32, state: CamState) {
    let col = match state {
        CamState::Connecting => Color32::from_gray(95),
        CamState::Unavailable => Color32::from_rgb(200, 90, 80),
        CamState::Problem => Color32::from_rgb(215, 155, 70),
    };
    let w = size;
    let h = size * 0.62;
    let body = Rect::from_center_size(c - Vec2::new(size * 0.1, 0.0), Vec2::new(w * 0.72, h));
    let sw = (size * 0.07).max(1.5);
    p.rect_stroke(body, CornerRadius::same((size * 0.12) as u8), Stroke::new(sw, col), egui::StrokeKind::Middle);
    p.circle_stroke(body.center(), h * 0.24, Stroke::new(sw, col));
    // lens cone on the right
    let x0 = body.max.x + sw * 0.6;
    let pts = vec![
        Pos2::new(x0, c.y - h * 0.16),
        Pos2::new(x0 + w * 0.22, c.y - h * 0.36),
        Pos2::new(x0 + w * 0.22, c.y + h * 0.36),
        Pos2::new(x0, c.y + h * 0.16),
    ];
    p.add(egui::Shape::convex_polygon(pts, Color32::TRANSPARENT, Stroke::new(sw, col)));
    match state {
        CamState::Unavailable => {
            // diagonal strike-through with a dark outline so it stays visible
            let a = Pos2::new(c.x - w * 0.55, c.y - h * 0.85);
            let b = Pos2::new(c.x + w * 0.55, c.y + h * 0.85);
            p.line_segment([a, b], Stroke::new(sw * 2.6, Color32::from_gray(14)));
            p.line_segment([a, b], Stroke::new(sw * 1.3, col));
        }
        CamState::Problem => {
            let d = Pos2::new(body.max.x - w * 0.02, body.min.y + h * 0.02);
            p.circle_filled(d, size * 0.17, col);
            p.text(d, Align2::CENTER_CENTER, "!", FontId::proportional(size * 0.26), Color32::from_gray(20));
        }
        CamState::Connecting => {}
    }
}

fn fit_rect(tile: Rect, img: Vec2, mode: FitMode) -> Rect {
    if img.x <= 0.0 || img.y <= 0.0 || mode == FitMode::Stretch {
        return tile;
    }
    let sx = tile.width() / img.x;
    let sy = tile.height() / img.y;
    let s = if mode == FitMode::Fill { sx.max(sy) } else { sx.min(sy) };
    Rect::from_center_size(tile.center(), img * s)
}

fn badge(painter: &egui::Painter, pos: Pos2, anchor: Align2, text: impl AsRef<str>, fg: Color32, bg: Color32) {
    let galley = painter.layout_no_wrap(text.as_ref().to_string(), FontId::proportional(13.0), fg);
    let pad = Vec2::new(6.0, 3.0);
    let size = galley.size() + pad * 2.0;
    let rect = anchor.anchor_size(pos, size);
    painter.rect_filled(rect, CornerRadius::same(4), bg);
    painter.galley(rect.min + pad, galley, fg);
}

pub fn save_png(img: &egui::ColorImage, path: &std::path::Path) -> Result<(), String> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let [w, h] = img.size;
    let mut bytes = Vec::with_capacity(w * h * 4);
    for p in &img.pixels {
        bytes.extend_from_slice(&p.to_srgba_unmultiplied());
    }
    let buf = image::RgbaImage::from_raw(w as u32, h as u32, bytes).ok_or(tr("bad image"))?;
    buf.save(path).map_err(|e| e.to_string())
}

impl eframe::App for CamApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Remote commands (tray, MQTT).
        while let Ok(cmd) = self.cmd_rx.try_recv() {
            self.handle_remote(cmd);
        }
        // X > tray.
        if ctx.input(|i| i.viewport().close_requested()) {
            if !self.quitting && self.shot.is_none() && self.cfg.view.close_to_tray && self.tray.is_some() {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                platform::hide();
            } else if !self.quitting {
                self.quitting = true;
                self.save_window_state();
            }
        }
        // Doorbell auto-return.
        if let Some((t, hide)) = self.auto_return {
            if ctx.input(|i| i.pointer.any_pressed()) {
                self.auto_return = None;
            } else if Instant::now() >= t {
                self.auto_return = None;
                self.set_view(View::Grid);
                if hide {
                    platform::hide();
                }
            } else {
                ctx.request_repaint_after(t - Instant::now());
            }
        }
        // H.264 decoder from Cisco: ask once when a stream needs it; retry after the download.
        if self.shot.is_none() {
            if crate::h264lib::was_missing() && !crate::h264lib::is_available() && !self.decoder_dismissed {
                self.decoder_prompt = true;
            }
            match crate::h264lib::download_state() {
                crate::h264lib::Download::Running => self.decoder_was_running = true,
                crate::h264lib::Download::Done if self.decoder_was_running || self.decoder_prompt => {
                    self.decoder_was_running = false;
                    self.decoder_prompt = false;
                    for c in &self.cams {
                        c.hires.retry_decoder();
                        if let Some(l) = &c.lores {
                            l.retry_decoder();
                        }
                    }
                    crate::h264lib::clear_state();
                    self.toast(tr("H.264-Decoder installiert"));
                }
                _ => {}
            }
        }
        // Tour: next camera every few seconds.
        if let Some(t) = self.tour {
            if Instant::now() >= t {
                self.nav(1);
                self.tour = Some(Instant::now() + Duration::from_secs(self.cfg.view.tour_seconds.max(2) as u64));
            }
            if let Some(t) = self.tour {
                ctx.request_repaint_after(t.saturating_duration_since(Instant::now()));
            }
        }
        // Expired Home Assistant buttons.
        let now = Instant::now();
        let before = self.ha_buttons.len();
        self.ha_buttons.retain(|_, (_, until)| until.map(|u| u > now).unwrap_or(true));
        if before != self.ha_buttons.len() {
            ctx.request_repaint();
        }
        if let Some(next) = self.ha_buttons.values().filter_map(|(_, u)| *u).min() {
            ctx.request_repaint_after(next.saturating_duration_since(now));
        }
        let minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false)) || platform::is_minimized();
        // Start in the tray: Windows may show the window anyway on the first frame.
        if self.start_hidden_pending {
            self.start_hidden_pending = false;
            platform::hide();
        }
        // Ask the OS whether the window is really visible (the flag alone can be stale).
        let hidden = self.shot.is_none() && (!platform::is_visible() || minimized);
        platform::set_hidden_flag(hidden);
        if hidden && !self.was_hidden && self.cfg.security.lock_on_restore && !self.cfg.security.view_password.is_empty() {
            self.locked = true;
            self.unlock_input.clear();
        }
        self.was_hidden = hidden;
        // Locked: nothing is decoded (unless a doorbell camera is shown).
        let hidden = hidden || (self.locked && !self.lock_bypass);
        self.update_demands(hidden);

        // State for Home Assistant.
        if let Some(m) = &self.mqtt {
            let view = match &self.view {
                View::Grid => "grid".to_string(),
                View::Single(i) => self.cams.get(*i).map(|c| c.cfg.id.clone()).unwrap_or_default(),
                View::Multi(v) => v.iter().filter_map(|i| self.cams.get(*i)).map(|c| c.cfg.id.clone()).collect::<Vec<_>>().join(","),
            };
            let recording: Vec<String> = self.cams.iter().filter(|c| c.hires.is_recording()).map(|c| c.cfg.id.clone()).collect();
            let json = serde_json::json!({ "view": view, "visible": !hidden, "recording": recording }).to_string();
            if json != self.last_state {
                m.publish_state(json.clone());
                self.last_state = json;
            }
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.keyboard(&ctx);

        if self.cfg.view.show_toolbar {
            egui::Panel::top("toolbar").show(ui, |ui| self.draw_toolbar(ui));
        }
        if self.cfg.view.show_statusbar {
            egui::Panel::bottom("statusbar").show(ui, |ui| self.draw_statusbar(ui));
        }
        if self.locked && !self.lock_bypass {
            egui::CentralPanel::no_frame().show(ui, |ui| self.draw_lock(ui));
        } else {
            egui::CentralPanel::no_frame().show(ui, |ui| self.draw_views(ui));
        }
        self.draw_layout_dialog(&ctx);
        self.draw_about(&ctx);
        self.draw_decoder_prompt(&ctx);
        self.draw_settings_prompt(&ctx);

        if let Some(mut s) = self.settings.take() {
            let mut open = true;
            let mut result = SettingsResult::None;
            egui::Window::new(tr("Einstellungen"))
                .open(&mut open)
                .collapsible(false)
                .resizable(true)
                .default_size([760.0, 540.0])
                .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                .show(&ctx, |ui| result = settings_ui(ui, &mut s, self.mqtt.as_ref().map(|m| m.status())));
            match result {
                SettingsResult::Ok | SettingsResult::Apply => {
                    if s.autostart != s.autostart_initial {
                        if let Err(e) = platform::set_autostart(s.autostart) {
                            s.error = Some(tf("Autostart: {e}", &[("e", &e as &dyn std::fmt::Display)]));
                        }
                        s.autostart_initial = s.autostart;
                    }
                    let draft = s.draft.clone();
                    self.apply_config(draft);
                    if matches!(result, SettingsResult::Apply) && open {
                        self.settings = Some(s);
                    }
                }
                SettingsResult::Cancel => {}
                SettingsResult::None => {
                    if open {
                        self.settings = Some(s);
                    }
                }
            }
        }
        self.draw_toast(&ctx);
        self.run_actions();

        // --screenshot: draw ~120 frames, save the window picture, exit.
        if let Some(s) = &mut self.shot {
            s.frames += 1;
            ctx.request_repaint();
            let wanted_frames: u32 = std::env::var("NAPCAM_SHOT_FRAMES").ok().and_then(|v| v.parse().ok()).unwrap_or(120);
            if s.frames >= wanted_frames && !s.requested {
                s.requested = true;
                let path = s.path.clone();
                let done = s.done.clone();
                let c2 = ctx.clone();
                ctx.request_screenshot(move |img| {
                    if let Err(e) = save_png(&img, &path) {
                        eprintln!("screenshot: {e}");
                    }
                    done.store(true, Ordering::SeqCst);
                    c2.request_repaint();
                });
            }
            if s.done.load(Ordering::SeqCst) || s.frames > 1200 {
                self.quitting = true;
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        for c in &self.cams {
            c.hires.stop_recording();
        }
        // Wait until the recordings are written as regular MP4 files (at most 30 s).
        let end = Instant::now() + Duration::from_secs(30);
        while self.cams.iter().any(|c| c.hires.is_recording()) && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(50));
        }
        self.mqtt = None;
        self.tray = None;
    }
}

// ====================================================================== settings

enum SettingsResult {
    None,
    Ok,
    Apply,
    Cancel,
}

fn settings_ui(ui: &mut Ui, s: &mut SettingsState, mqtt_status: Option<String>) -> SettingsResult {
    let mut result = SettingsResult::None;
    ui.horizontal(|ui| {
        for (t, label) in [
            (Tab::Cameras, tr("Kameras")),
            (Tab::View, tr("Ansicht & Verhalten")),
            (Tab::Layouts, tr("Eigene Ansichten")),
            (Tab::Record, tr("Aufnahme")),
            (Tab::Mqtt, tr("Home Assistant (MQTT)")),
            (Tab::Import, tr("Kameras übernehmen")),
            (Tab::Onvif, tr("ONVIF-Suche")),
        ] {
            ui.selectable_value(&mut s.tab, t, label);
        }
    });
    ui.separator();
    let avail = ui.available_height() - 40.0;
    egui::ScrollArea::vertical().max_height(avail.max(200.0)).auto_shrink([false, false]).show(ui, |ui| match s.tab {
        Tab::Cameras => cameras_tab(ui, s),
        Tab::View => view_tab(ui, s),
        Tab::Layouts => layouts_tab(ui, s),
        Tab::Record => record_tab(ui, s),
        Tab::Mqtt => mqtt_tab(ui, s, mqtt_status),
        Tab::Onvif => onvif_tab(ui, s),
        Tab::Import => import_tab(ui, s),
    });
    ui.separator();
    ui.horizontal(|ui| {
        if let Some(e) = &s.error {
            ui.colored_label(Color32::from_rgb(230, 110, 90), e);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button(tr("Abbrechen")).clicked() {
                result = SettingsResult::Cancel;
            }
            if ui.button(tr("Übernehmen")).clicked() {
                result = SettingsResult::Apply;
            }
            if ui.button(tr("  OK  ")).clicked() {
                result = SettingsResult::Ok;
            }
        });
    });
    result
}

fn cameras_tab(ui: &mut Ui, s: &mut SettingsState) {
    let cams = &mut s.draft.cameras;
    if s.sel >= cams.len() && !cams.is_empty() {
        s.sel = cams.len() - 1;
    }
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_width(190.0);
            ui.label(egui::RichText::new(tf("Kameras ({n}/{max})", &[("n", &cams.len() as &dyn std::fmt::Display), ("max", &MAX_CAMERAS as &dyn std::fmt::Display)])).strong());
            for (i, c) in cams.iter().enumerate() {
                let txt = format!("{}. {}{}", i + 1, c.name, if c.enabled { String::new() } else { tr("  (aus)") });
                if ui.selectable_label(s.sel == i, txt).clicked() {
                    s.sel = i;
                }
            }
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                if ui.add_enabled(cams.len() < MAX_CAMERAS, egui::Button::new(tr("+ Neu"))).clicked() {
                    let n = cams.len() + 1;
                    cams.push(CameraConfig { name: tf("Kamera {n}", &[("n", &n as &dyn std::fmt::Display)]), id: format!("kamera{n}"), ..Default::default() });
                    s.sel = cams.len() - 1;
                }
                if ui.add_enabled(!cams.is_empty(), egui::Button::new(tr("Entfernen"))).clicked() {
                    cams.remove(s.sel);
                    s.sel = s.sel.saturating_sub(1);
                }
                if ui.add_enabled(s.sel > 0, egui::Button::new(tr("Nach oben"))).clicked() {
                    cams.swap(s.sel, s.sel - 1);
                    s.sel -= 1;
                }
                if ui.add_enabled(s.sel + 1 < cams.len(), egui::Button::new(tr("Nach unten"))).clicked() {
                    cams.swap(s.sel, s.sel + 1);
                    s.sel += 1;
                }
            });
            ui.add_space(4.0);
            if ui.button(tr("Vorhandene Kameras übernehmen …")).on_hover_text(tr("Aus einem anderen Kamera-Programm oder einer Datei")).clicked() {
                s.tab = Tab::Import;
            }
        });
        ui.separator();
        ui.vertical(|ui| {
            let Some(c) = cams.get_mut(s.sel) else {
                ui.label(tr("Noch keine Kamera. „+ Neu“ anlegen oder die ONVIF-Suche benutzen."));
                return;
            };
            let w = 400.0;
            egui::Grid::new("camgrid").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                ui.label(tr("Name"));
                ui.add(egui::TextEdit::singleline(&mut c.name).desired_width(w));
                ui.end_row();
                ui.label(tr("Kürzel (MQTT)"));
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut c.id).desired_width(200.0));
                    if ui.small_button(tr("aus Name")).clicked() {
                        c.id = config::slug(&c.name);
                    }
                });
                ui.end_row();
                ui.label(tr("Aktiv"));
                ui.checkbox(&mut c.enabled, tr("Kamera anzeigen"));
                ui.end_row();
                ui.label(tr("Quelle"));
                egui::ComboBox::from_id_salt("kind").selected_text(tr(c.kind.label())).width(w).show_ui(ui, |ui| {
                    for k in SourceKind::ALL {
                        ui.selectable_value(&mut c.kind, k, tr(k.label()));
                    }
                });
                ui.end_row();
                ui.label(tr("Hauptstream (HD)"));
                ui.add(
                    egui::TextEdit::singleline(&mut c.hires_url)
                        .desired_width(w)
                        .hint_text("rtsp://benutzer:passwort@192.168.1.20:554/Streaming/Channels/101"),
                );
                ui.end_row();
                ui.label(tr("Substream (klein)"));
                ui.vertical(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut c.lores_url)
                            .desired_width(w)
                            .hint_text("rtsp://…/Streaming/Channels/102  (optional)"),
                    );
                    if c.lores_url.trim().is_empty() {
                        if let Some(sub) = config::suggest_substream(&c.hires_url) {
                            if ui.small_button(tr("Passenden Substream eintragen")).on_hover_text(&sub).clicked() {
                                c.lores_url = sub;
                            }
                        }
                    }
                });
                ui.end_row();
                ui.label(tr("Benutzer"));
                ui.add(egui::TextEdit::singleline(&mut c.username).desired_width(200.0));
                ui.end_row();
                ui.label(tr("Passwort"));
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut c.password).password(!s.show_passwords).desired_width(200.0));
                    ui.checkbox(&mut s.show_passwords, tr("zeigen"));
                });
                ui.end_row();
                ui.label(tr("RTSP-Übertragung"));
                ui.horizontal(|ui| {
                    ui.radio_value(&mut c.transport, RtspTransport::Tcp, tr("TCP (stabil)"));
                    ui.radio_value(&mut c.transport, RtspTransport::Udp, tr("UDP"));
                });
                ui.end_row();
                ui.label(tr("Hintergrund"));
                ui.checkbox(&mut c.keep_hires_connected, tr("HD-Stream verbunden halten (Vollbild sofort scharf)"));
                ui.end_row();
                ui.label(tr("Einzelbild-Takt"));
                ui.add(egui::DragValue::new(&mut c.snapshot_interval_ms).range(50..=60_000).suffix(tr(" ms")));
                ui.end_row();
                ui.label(tr("Bild"));
                ui.checkbox(&mut c.rotate_180, tr("um 180° drehen"));
                ui.end_row();
                ui.label(tr("Bildanpassung"));
                egui::ComboBox::from_id_salt("camfit")
                    .selected_text(match c.fit.as_str() {
                        "fit" => tr(FitMode::Fit.label()),
                        "fill" => tr(FitMode::Fill.label()),
                        "stretch" => tr(FitMode::Stretch.label()),
                        _ => tr("Wie in den Einstellungen (Ansicht)"),
                    })
                    .width(w)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut c.fit, String::new(), tr("Wie in den Einstellungen (Ansicht)"));
                        ui.selectable_value(&mut c.fit, "fit".to_string(), tr(FitMode::Fit.label()));
                        ui.selectable_value(&mut c.fit, "fill".to_string(), tr(FitMode::Fill.label()));
                        ui.selectable_value(&mut c.fit, "stretch".to_string(), tr(FitMode::Stretch.label()));
                    });
                ui.end_row();
                ui.label(tr("Webseite"));
                ui.horizontal(|ui| {
                    let derived = CameraConfig { web_url: String::new(), ..c.clone() }.web_page().unwrap_or_default();
                    ui.add(egui::TextEdit::singleline(&mut c.web_url).desired_width(300.0).hint_text(if derived.is_empty() { "http://192.168.1.20/".to_string() } else { derived }));
                    let page = c.web_page();
                    if ui.add_enabled(page.is_some(), egui::Button::new(tr("Webseite öffnen"))).clicked() {
                        if let Some(u) = page {
                            platform::open_url(&u);
                        }
                    }
                });
                ui.end_row();
            });
            ui.add_space(8.0);
            ui.label(
                egui::RichText::new(
                    tr("Übersicht zeigt den Substream, Vollbild und Aufnahme den Hauptstream. Ohne Substream wird überall der Hauptstream benutzt.\n\
                     Unterstützt: RTSP mit H.264 (eingebaut) und H.265 (über ffmpeg), MJPEG über HTTP, JPEG-Einzelbilder, Testbild (URL leer)."),
                )
                .small()
                .weak(),
            );
        });
    });
}

fn view_tab(ui: &mut Ui, s: &mut SettingsState) {
    let v = &mut s.draft.view;
    egui::Grid::new("viewgrid").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
        ui.label(tr("Layout"));
        {
            let n = s.draft.cameras.iter().filter(|c| c.enabled).count();
            let cur = layout::resolve(&v.layout, &v.own_layouts, n);
            let mut all = vec![layout::auto_for(n)];
            all.extend(layout::presets());
            all.extend(v.own_layouts.iter().cloned());
            egui::ComboBox::from_id_salt("layout").selected_text(tf("{name}  ({n} Plätze)", &[("name", &tr(&cur.name) as &dyn std::fmt::Display), ("n", &cur.slots() as &dyn std::fmt::Display)])).width(300.0).show_ui(ui, |ui| {
                for l in &all {
                    if layout::preview_button(ui, l, l.id == v.layout).clicked() {
                        v.layout = l.id.clone();
                    }
                }
            });
        }
        ui.end_row();
        ui.label(tr("Bildanpassung Übersicht"));
        egui::ComboBox::from_id_salt("fitgrid").selected_text(tr(v.fit_grid.label())).width(300.0).show_ui(ui, |ui| {
            for m in FitMode::ALL {
                ui.selectable_value(&mut v.fit_grid, m, tr(m.label()));
            }
        });
        ui.end_row();
        ui.label(tr("Bildanpassung Vollansicht"));
        egui::ComboBox::from_id_salt("fitsingle").selected_text(tr(v.fit_single.label())).width(300.0).show_ui(ui, |ui| {
            for m in FitMode::ALL {
                ui.selectable_value(&mut v.fit_single, m, tr(m.label()));
            }
        });
        ui.end_row();
        ui.label(tr("Reihenfolge"));
        ui.vertical(|ui| {
            ui.checkbox(&mut v.sink_offline, tr("Kameras, die länger offline sind, nach hinten sortieren (laufende rücken vor)"));
            ui.add_enabled(v.sink_offline, egui::DragValue::new(&mut v.offline_minutes).range(1..=240).suffix(tr(" min ohne Bild")));
        });
        ui.end_row();
        ui.label(tr("Rundgang"));
        ui.add(egui::DragValue::new(&mut v.tour_seconds).range(2..=600).suffix(tr(" s je Kamera")));
        ui.end_row();
        ui.label(tr("Vollansicht"));
        ui.checkbox(&mut v.nav_arrows, tr("Blätter-Pfeile am linken/rechten Rand (sonst ganz ausgeblendet)"));
        ui.end_row();
        ui.label(tr("Sprache / Language"));
        {
            let langs = crate::i18n::languages();
            let cur = langs.iter().find(|(c, _)| *c == v.language).map(|(_, n)| n.clone()).unwrap_or_else(|| v.language.clone());
            egui::ComboBox::from_id_salt("lang").selected_text(cur).show_ui(ui, |ui| {
                for (code, name) in &langs {
                    ui.selectable_value(&mut v.language, code.clone(), name);
                }
            });
        }
        ui.end_row();
        ui.label(tr("Home-Assistant-Tasten"));
        ui.horizontal(|ui| {
            ui.radio_value(&mut v.ha_buttons_below, false, tr("am unteren Bildrand"));
            ui.radio_value(&mut v.ha_buttons_below, true, tr("unter dem Bild"));
        });
        ui.end_row();
        ui.label(tr("Leisten"));
        ui.vertical(|ui| {
            ui.checkbox(&mut v.show_toolbar, tr("Werkzeugleiste oben"));
            ui.checkbox(&mut v.show_statusbar, tr("Statusleiste unten"));
        });
        ui.end_row();
        ui.label(tr("Einblendungen"));
        ui.vertical(|ui| {
            ui.checkbox(&mut v.show_names, tr("Kameranamen"));
            ui.checkbox(&mut v.show_clock, tr("Datum und Uhrzeit"));
            ui.checkbox(&mut v.show_info, tr("Bildinfo (Auflösung, fps, Codec)"));
        });
        ui.end_row();
        ui.label(tr("Abstand der Kacheln"));
        ui.add(egui::Slider::new(&mut v.tile_gap, 0.0..=12.0).suffix(tr(" px")));
        ui.end_row();
        ui.label(tr("Fenster"));
        ui.vertical(|ui| {
            ui.checkbox(&mut v.close_to_tray, tr("Schließen-Knopf (X) beendet nicht, sondern legt in den Infobereich (Tray)"));
            ui.checkbox(&mut v.start_in_tray, tr("Im Infobereich starten"));
            ui.checkbox(&mut s.autostart, tr("Mit Windows starten (im Infobereich)"));
            ui.checkbox(&mut v.always_on_top, tr("Immer im Vordergrund"));
        });
        ui.end_row();
        ui.label(tr("Ressourcen"));
        ui.vertical(|ui| {
            ui.checkbox(&mut v.keep_connected_in_tray, tr("Im Infobereich verbunden bleiben (Klingel zeigt sofort Bild)"));
            ui.label(
                egui::RichText::new(tr("Unsichtbare Kameras bleiben verbunden, werden aber nicht dekodiert (fast keine CPU)."))
                    .small()
                    .weak(),
            );
        });
        ui.end_row();
        ui.label(tr("Decoder"));
        ui.vertical(|ui| {
            ui.radio_value(&mut v.decoder, DecoderChoice::Auto, tr("Automatisch: H.264 eingebaut, H.265 über ffmpeg"));
            ui.radio_value(&mut v.decoder, DecoderChoice::Ffmpeg, tr("Alles über ffmpeg"));
        });
        ui.end_row();
        ui.label(tr("H.264-Decoder (Cisco)"));
        ui.vertical(|ui| {
            match crate::h264lib::find() {
                Some(p) => {
                    ui.label(egui::RichText::new(format!("{}: {}", tr("Vorhanden"), p.display())).small().weak());
                }
                None => {
                    ui.label(egui::RichText::new(tr("Nicht vorhanden – wird für H.264 gebraucht")).small().color(Color32::from_rgb(230, 160, 80)));
                    if crate::h264lib::download_state() == crate::h264lib::Download::Running {
                        ui.spinner();
                    } else if ui.button(tr("Jetzt von Cisco laden")).clicked() {
                        crate::h264lib::start_download(ui.ctx());
                    }
                    if let crate::h264lib::Download::Failed(e) = crate::h264lib::download_state() {
                        ui.colored_label(Color32::from_rgb(230, 110, 90), e);
                    }
                }
            }
        });
        ui.end_row();
        ui.label("ffmpeg");
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut v.ffmpeg_path).desired_width(300.0).hint_text(tr("ffmpeg  oder  C:\\ffmpeg\\bin\\ffmpeg.exe")));
                if ui.button(tr("Wählen …")).clicked() {
                    if let Some(f) = rfd::FileDialog::new().set_title("ffmpeg").pick_file() {
                        v.ffmpeg_path = f.display().to_string();
                    }
                }
            });
            ui.checkbox(&mut v.ffmpeg_hwaccel, tr("Grafikkarte zum Dekodieren nutzen"));
            let found = crate::stream::ffmpeg_exe(&v.ffmpeg_path);
            ui.label(
                egui::RichText::new(match &found {
                    Some(p) => format!("{}: {}", crate::i18n::tr("Gefunden"), p.display()),
                    None => crate::i18n::tr("Nicht gefunden – für H.265 ffmpeg installieren oder in den Ordner „ffmpeg“ neben NapCam legen."),
                })
                .small()
                .weak(),
            );
        });
        ui.end_row();
    });
    ui.add_space(10.0);
    ui.label(egui::RichText::new(tr("Zugriffsschutz")).strong());
    let sec = &mut s.draft.security;
    egui::Grid::new("secgrid").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
        for (k, label) in [(0, tr("Passwort für die Kameraansicht")), (1, tr("Passwort für die Einstellungen"))] {
            ui.label(label);
            ui.horizontal(|ui| {
                let stored = if k == 0 { &mut sec.view_password } else { &mut sec.settings_password };
                let entry = &mut s.pw_entry[k];
                ui.add(egui::TextEdit::singleline(entry).password(true).desired_width(160.0).hint_text(if stored.is_empty() { tr("neues Passwort") } else { tr("gesetzt – neues eingeben") }));
                if ui.add_enabled(entry.len() >= 3, egui::Button::new(tr("Setzen"))).clicked() {
                    *stored = crate::secret::hash_password(entry);
                    entry.clear();
                }
                if ui.add_enabled(!stored.is_empty(), egui::Button::new(tr("Entfernen"))).clicked() {
                    stored.clear();
                }
                ui.label(egui::RichText::new(if stored.is_empty() { "aus" } else { "aktiv" }).weak());
            });
            ui.end_row();
        }
        ui.label("");
        ui.vertical(|ui| {
            ui.checkbox(&mut sec.lock_on_restore, tr("Beim Hervorholen aus dem Tray erneut fragen"));
            ui.checkbox(&mut sec.doorbell_bypasses_lock, tr("Klingel-Ereignis zeigt die Kamera trotz Sperre"));
            ui.label(egui::RichText::new(tr("Passwort vergessen: NapCam beenden und in napcam.xml den Eintrag bei view_password bzw. settings_password leeren.")).small().weak());
        });
        ui.end_row();
    });
}

fn record_tab(ui: &mut Ui, s: &mut SettingsState) {
    let r = &mut s.draft.record;
    egui::Grid::new("recgrid").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
        ui.label(tr("Ordner"));
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut r.folder).desired_width(400.0));
            if ui.button(tr("Öffnen")).clicked() {
                platform::open_folder(&r.folder);
            }
        });
        ui.end_row();
        ui.label(tr("Neue Datei alle"));
        ui.add(egui::DragValue::new(&mut r.split_minutes).range(0..=1440).suffix(tr(" min")));
        ui.end_row();
    });
    ui.add_space(8.0);
    ui.label(
        egui::RichText::new(
            tr("Aufgenommen wird immer der Hauptstream, ohne Umrechnen (keine Extra-CPU).\n\
             H.264/H.265 > MP4 (bleibt auch bei Absturz abspielbar), MJPEG/Einzelbilder > .mjpeg (z. B. mit VLC abspielbar).\n\
             Starten/Stoppen: Rechtsklick auf die Kamera, Strg+R im Vollbild, oder per MQTT."),
        )
        .small()
        .weak(),
    );
}

fn mqtt_tab(ui: &mut Ui, s: &mut SettingsState, status: Option<String>) {
    let m = &mut s.draft.mqtt;
    egui::Grid::new("mqttgrid").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
        ui.label("MQTT");
        ui.horizontal(|ui| {
            ui.checkbox(&mut m.enabled, tr("eingeschaltet"));
            if let Some(st) = &status {
                ui.label(egui::RichText::new(tf("Status: {st}", &[("st", &st as &dyn std::fmt::Display)])).weak());
            }
        });
        ui.end_row();
        ui.label(tr("Server"));
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut m.host).desired_width(260.0));
            ui.label("Port");
            ui.add(egui::DragValue::new(&mut m.port).range(1..=65535));
        });
        ui.end_row();
        ui.label(tr("Benutzer"));
        ui.add(egui::TextEdit::singleline(&mut m.username).desired_width(200.0));
        ui.end_row();
        ui.label(tr("Passwort"));
        ui.add(egui::TextEdit::singleline(&mut m.password).password(true).desired_width(200.0));
        ui.end_row();
        ui.label(tr("Client-ID"));
        ui.add(egui::TextEdit::singleline(&mut m.client_id).desired_width(200.0));
        ui.end_row();
        ui.label(tr("Basis-Topic"));
        ui.add(egui::TextEdit::singleline(&mut m.base_topic).desired_width(200.0));
        ui.end_row();
        ui.label(tr("Home Assistant"));
        ui.horizontal(|ui| {
            ui.checkbox(&mut m.ha_discovery, tr("Geräte automatisch anlegen (Discovery), Präfix"));
            ui.add(egui::TextEdit::singleline(&mut m.discovery_prefix).desired_width(120.0));
        });
        ui.end_row();
        ui.label(tr("Nach Klingeln"));
        ui.horizontal(|ui| {
            ui.add(egui::DragValue::new(&mut m.return_after_s).range(0..=3600).suffix(tr(" s")));
            ui.label(tr("danach zurück zur Übersicht (und in den Tray, falls es dort war). 0 = bleibt."));
        });
        ui.end_row();
    });
    ui.add_space(8.0);
    let base = if m.base_topic.trim().is_empty() { "napcam".to_string() } else { m.base_topic.trim().to_string() };
    let ids: Vec<String> = s.draft.cameras.iter().map(|c| c.id.clone()).collect();
    let first = ids.first().cloned().unwrap_or_else(|| "haustuer".into());
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(tr("Beispiele für Home Assistant")).strong());
        if ui.button(tr("Vollständige Anleitung öffnen")).clicked() {
            crate::docs::open_help_at(&s.draft.view.language, "home-assistant");
        }
    });
    let mut ex = crate::docs::ha_examples(&base, &first, &ids);
    ui.add(egui::TextEdit::multiline(&mut ex).font(egui::TextStyle::Monospace).desired_width(f32::INFINITY).desired_rows(22));
}

fn onvif_tab(ui: &mut Ui, s: &mut SettingsState) {
    ui.label(
        egui::RichText::new(tr("Optional: Kameras im Netz finden und ihre Stream-Adressen automatisch übernehmen. Kameras lassen sich auch ohne ONVIF von Hand eintragen."))
            .small()
            .weak(),
    );
    ui.add_space(4.0);
    egui::Grid::new("onvifgrid").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
        ui.label(tr("Benutzer"));
        ui.add(egui::TextEdit::singleline(&mut s.onvif_user).desired_width(200.0));
        ui.end_row();
        ui.label(tr("Passwort"));
        ui.add(egui::TextEdit::singleline(&mut s.onvif_pass).password(true).desired_width(200.0));
        ui.end_row();
        ui.label(tr("Geräte-Adresse"));
        ui.add(egui::TextEdit::singleline(&mut s.onvif_addr).desired_width(400.0).hint_text("http://192.168.1.20/onvif/device_service (oder Suche benutzen)"));
        ui.end_row();
    });
    let busy = s.onvif.lock().unwrap().busy;
    ui.horizontal(|ui| {
        if ui.add_enabled(!busy, egui::Button::new(tr("Netzwerk durchsuchen"))).clicked() {
            let sh = s.onvif.clone();
            let ctx = ui.ctx().clone();
            {
                let mut g = sh.lock().unwrap();
                g.busy = true;
                g.message = tr("Suche läuft …").into();
            }
            std::thread::spawn(move || {
                let r = onvif::discover(Duration::from_secs(3));
                let mut g = sh.lock().unwrap();
                g.busy = false;
                match r {
                    Ok(d) => {
                        g.message = format!("{} Gerät(e) gefunden", d.len());
                        g.devices = d;
                    }
                    Err(e) => g.message = tf("Suche fehlgeschlagen: {e}", &[("e", &e as &dyn std::fmt::Display)]),
                }
                ctx.request_repaint();
            });
        }
        if ui.add_enabled(!busy && !s.onvif_addr.trim().is_empty(), egui::Button::new(tr("Streams dieser Adresse abrufen"))).clicked() {
            start_profiles(ui.ctx(), s, s.onvif_addr.trim().to_string());
        }
        if busy {
            ui.spinner();
        }
    });
    let g = s.onvif.lock().unwrap();
    ui.label(&g.message);
    let devices = g.devices.clone();
    let profiles = g.profiles.clone();
    let profiles_for = g.profiles_for.clone();
    drop(g);
    if !devices.is_empty() {
        ui.separator();
        for d in &devices {
            ui.horizontal(|ui| {
                ui.label(format!("{}  ({})", d.name, d.host));
                if ui.add_enabled(!busy, egui::Button::new(tr("Streams abrufen"))).clicked() {
                    s.onvif_addr = d.xaddr.clone();
                    start_profiles(ui.ctx(), s, d.xaddr.clone());
                }
            });
        }
    }
    if !profiles.is_empty() {
        ui.separator();
        ui.label(egui::RichText::new(tf("Streams von {profiles_for}", &[("profiles_for", &profiles_for as &dyn std::fmt::Display)])).strong());
        for p in &profiles {
            ui.label(format!("{}: {}×{}  {}", p.name, p.width, p.height, p.uri));
        }
        let can_add = s.draft.cameras.len() < MAX_CAMERAS;
        if ui.add_enabled(can_add, egui::Button::new(tr("Als neue Kamera übernehmen"))).clicked() {
            let hires = profiles.first().map(|p| p.uri.clone()).unwrap_or_default();
            let lores = if profiles.len() > 1 { profiles.last().map(|p| p.uri.clone()).unwrap_or_default() } else { String::new() };
            let n = s.draft.cameras.len() + 1;
            let host = url::Url::parse(&hires).ok().and_then(|u| u.host_str().map(|h| h.to_string())).unwrap_or_default();
            let name = devices.iter().find(|d| d.xaddr == profiles_for).map(|d| d.name.clone()).unwrap_or_else(|| tf("Kamera {n}", &[("n", &n as &dyn std::fmt::Display)]));
            s.draft.cameras.push(CameraConfig {
                name: name.clone(),
                id: {
                    let sl = config::slug(&name);
                    if sl.is_empty() { format!("kamera{n}") } else { sl }
                },
                kind: SourceKind::Rtsp,
                hires_url: hires,
                lores_url: lores,
                username: s.onvif_user.clone(),
                password: s.onvif_pass.clone(),
                ..Default::default()
            });
            let _ = host;
            s.sel = s.draft.cameras.len() - 1;
            s.tab = Tab::Cameras;
        }
    }
}

fn start_profiles(ctx: &egui::Context, s: &mut SettingsState, xaddr: String) {
    let sh = s.onvif.clone();
    let (u, p) = (s.onvif_user.clone(), s.onvif_pass.clone());
    let ctx = ctx.clone();
    {
        let mut g = sh.lock().unwrap();
        g.busy = true;
        g.message = tr("Frage Streams ab …").into();
    }
    std::thread::spawn(move || {
        let r = onvif::get_profiles(&xaddr, &u, &p);
        let mut g = sh.lock().unwrap();
        g.busy = false;
        match r {
            Ok(list) => {
                g.message = format!("{} Stream(s) gefunden", list.len());
                g.profiles = list;
                g.profiles_for = xaddr;
            }
            Err(e) => g.message = tf("Fehler: {e}", &[("e", &e as &dyn std::fmt::Display)]),
        }
        ctx.request_repaint();
    });
}

fn start_import(ctx: &egui::Context, job: &Arc<Mutex<ImportJob>>, paths: Vec<std::path::PathBuf>) {
    let job = job.clone();
    let ctx = ctx.clone();
    {
        let mut g = job.lock().unwrap();
        g.busy = true;
        g.message = tr("Suche Kameras …").into();
    }
    std::thread::spawn(move || {
        let (cands, files) = crate::import::scan_paths(&paths);
        let mut g = job.lock().unwrap();
        g.busy = false;
        g.message = if cands.is_empty() {
            tf("{files} Datei(en) durchsucht – keine Kamera-Adressen gefunden. Tipp: Adressen aus dem anderen Programm kopieren und unten einfügen.", &[("files", &files as &dyn std::fmt::Display)])
        } else {
            format!("{} Kamera(s) in {files} Datei(en) gefunden", cands.len())
        };
        g.result = Some(cands);
        ctx.request_repaint();
    });
}

fn import_tab(ui: &mut Ui, s: &mut SettingsState) {
    if let Some(r) = s.import_job.lock().unwrap().result.take() {
        s.import_cands = r;
    }
    ui.label(
        egui::RichText::new(
            tr("Kameras, die schon in einem anderen Programm eingerichtet sind, hier übernehmen. \
             Gesucht werden Kamera-Adressen (rtsp://, http://) samt Name, Benutzer und Passwort."),
        )
        .small()
        .weak(),
    );
    ui.add_space(4.0);
    let busy = s.import_job.lock().unwrap().busy;
    ui.horizontal_wrapped(|ui| {
        let folders = crate::import::known_folders();
        let tip = if folders.is_empty() {
            tr("Keine bekannten Einstellungsordner gefunden").to_string()
        } else {
            folders.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("\n")
        };
        if ui.add_enabled(!busy && !folders.is_empty(), egui::Button::new(tr("Automatisch suchen"))).on_hover_text(tip).clicked() {
            start_import(ui.ctx(), &s.import_job, folders);
        }
        if ui.add_enabled(!busy, egui::Button::new(tr("Datei wählen …"))).clicked() {
            if let Some(files) = rfd::FileDialog::new().set_title(tr("Einstellungsdatei mit Kameras wählen")).pick_files() {
                start_import(ui.ctx(), &s.import_job, files);
            }
        }
        if ui.add_enabled(!busy, egui::Button::new(tr("Ordner wählen …"))).clicked() {
            if let Some(dir) = rfd::FileDialog::new().set_title(tr("Ordner mit Einstellungen wählen")).pick_folder() {
                start_import(ui.ctx(), &s.import_job, vec![dir]);
            }
        }
        if busy {
            ui.spinner();
        }
    });
    let msg = s.import_job.lock().unwrap().message.clone();
    if !msg.is_empty() {
        ui.label(msg);
    }
    ui.add_space(4.0);
    ui.label(tr("Oder Adressen / Text einfügen (eine Kamera je Zeile, z. B. „Haustür rtsp://admin:pw@192.168.1.20/stream1“):"));
    ui.add(egui::TextEdit::multiline(&mut s.import_text).desired_rows(3).desired_width(f32::INFINITY));
    if ui.add_enabled(!s.import_text.trim().is_empty(), egui::Button::new(tr("Text auswerten"))).clicked() {
        let mut found = Vec::new();
        for line in s.import_text.lines() {
            let mut c = crate::import::scan_text(line, &tr("Eingabe"));
            // A word in front of the address is the camera name.
            let lower = line.to_lowercase();
            if let Some(i) = ["rtsp://", "rtsps://", "http://", "https://"].iter().filter_map(|k| lower.find(k)).min() {
                let before = line[..i].trim().trim_end_matches([':', '=', '-', ';']).trim();
                if !before.is_empty() && !before.contains('=') {
                    for cand in c.iter_mut() {
                        cand.name = before.to_string();
                    }
                }
            }
            found.extend(c);
        }
        let n = found.len();
        s.import_cands = crate::import::merge(found);
        s.import_job.lock().unwrap().message = tf("{n} Adresse(n) erkannt", &[("n", &n as &dyn std::fmt::Display)]);
    }

    if s.import_cands.is_empty() {
        return;
    }
    ui.separator();
    egui::Grid::new("importgrid").num_columns(5).spacing([8.0, 6.0]).striped(true).show(ui, |ui| {
        ui.label("");
        ui.label(egui::RichText::new(tr("Name")).strong());
        ui.label(egui::RichText::new(tr("Hauptstream / Substream")).strong());
        ui.label(egui::RichText::new(tr("Benutzer / Passwort")).strong());
        ui.label(egui::RichText::new(tr("Fundort")).strong());
        ui.end_row();
        for c in s.import_cands.iter_mut() {
            ui.checkbox(&mut c.selected, "");
            ui.add(egui::TextEdit::singleline(&mut c.name).desired_width(130.0));
            ui.vertical(|ui| {
                ui.add(egui::TextEdit::singleline(&mut c.hires).desired_width(300.0));
                ui.add(egui::TextEdit::singleline(&mut c.lores).desired_width(300.0).hint_text(tr("Substream (optional)")));
            });
            ui.vertical(|ui| {
                ui.add(egui::TextEdit::singleline(&mut c.username).desired_width(110.0));
                ui.add(egui::TextEdit::singleline(&mut c.password).password(true).desired_width(110.0));
            });
            ui.label(egui::RichText::new(&c.source).small().weak());
            ui.end_row();
        }
    });
    let only_demo = !s.draft.cameras.is_empty() && s.draft.cameras.iter().all(|c| c.kind == SourceKind::Test);
    if only_demo {
        ui.checkbox(&mut s.import_replace_demo, tr("Beispiel-Testbilder dabei entfernen"));
    }
    let chosen = s.import_cands.iter().filter(|c| c.selected).count();
    let free = MAX_CAMERAS - s.draft.cameras.len().min(MAX_CAMERAS) + if only_demo && s.import_replace_demo { s.draft.cameras.len() } else { 0 };
    if chosen > free {
        ui.colored_label(Color32::from_rgb(230, 160, 80), tf("Nur {free} Platz/Plätze frei (höchstens {MAX_CAMERAS} Kameras) – die ersten werden übernommen.", &[("free", &free as &dyn std::fmt::Display), ("MAX_CAMERAS", &MAX_CAMERAS as &dyn std::fmt::Display)]));
    }
    if ui.add_enabled(chosen > 0, egui::Button::new(tf("{chosen} Kamera(s) übernehmen", &[("chosen", &chosen as &dyn std::fmt::Display)]))).clicked() {
        if only_demo && s.import_replace_demo {
            s.draft.cameras.clear();
        }
        let picked: Vec<crate::import::Candidate> = s.import_cands.iter().filter(|c| c.selected).cloned().collect();
        for c in picked {
            if s.draft.cameras.len() >= MAX_CAMERAS {
                break;
            }
            let mut cam = c.to_camera(s.draft.cameras.len() + 1);
            // Unique MQTT id.
            let base = cam.id.clone();
            let mut k = 2;
            while s.draft.cameras.iter().any(|o| o.id == cam.id) {
                cam.id = format!("{base}{k}");
                k += 1;
            }
            s.draft.cameras.push(cam);
        }
        s.import_cands.clear();
        s.sel = 0;
        s.tab = Tab::Cameras;
        s.import_job.lock().unwrap().message = tr("Übernommen – mit „OK“ speichern.").into();
    }
}

/// Own layouts: grid size, then drag over the cells to make a big tile.
fn layouts_tab(ui: &mut Ui, s: &mut SettingsState) {
    let v = &mut s.draft.view;
    ui.label(
        egui::RichText::new(
            tr("Eigene Aufteilung der Übersicht: Spalten und Zeilen wählen, dann im Raster mit der Maus über mehrere Felder ziehen – \
             daraus wird eine große Kachel. Klick auf eine große Kachel entfernt sie. Große Kacheln zeigen den Hauptstream (HD)."),
        )
        .small()
        .weak(),
    );
    ui.add_space(4.0);
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_width(220.0);
            for (k, l) in v.own_layouts.iter().enumerate() {
                if layout::preview_button(ui, l, s.layout_sel == k).clicked() {
                    s.layout_sel = k;
                }
            }
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                if ui.button(tr("+ Neu")).clicked() {
                    let mut n = 1;
                    while v.own_layouts.iter().any(|l| l.id == format!("eigene{n}")) {
                        n += 1;
                    }
                    // Start from the current layout.
                    let cams = s.draft.cameras.iter().filter(|c| c.enabled).count();
                    let mut l = layout::resolve(&v.layout, &v.own_layouts, cams);
                    l.id = format!("eigene{n}");
                    l.name = tf("Eigene Ansicht {n}", &[("n", &n as &dyn std::fmt::Display)]);
                    v.own_layouts.push(l);
                    s.layout_sel = v.own_layouts.len() - 1;
                }
                if ui.add_enabled(!v.own_layouts.is_empty(), egui::Button::new(tr("Entfernen"))).clicked() && s.layout_sel < v.own_layouts.len() {
                    let gone = v.own_layouts.remove(s.layout_sel);
                    if v.layout == gone.id {
                        v.layout = layout::AUTO.into();
                    }
                    s.layout_sel = s.layout_sel.saturating_sub(1);
                }
            });
        });
        ui.separator();
        ui.vertical(|ui| {
            let Some(l) = v.own_layouts.get_mut(s.layout_sel) else {
                ui.label(tr("Noch keine eigene Ansicht. „+ Neu“ legt eine an (ausgehend vom aktuellen Layout)."));
                return;
            };
            egui::Grid::new("layoutedit").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                ui.label(tr("Name"));
                ui.add(egui::TextEdit::singleline(&mut l.name).desired_width(240.0));
                ui.end_row();
                ui.label(tr("Raster"));
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut l.cols).range(1..=8).suffix(tr(" Spalten")));
                    ui.add(egui::DragValue::new(&mut l.rows).range(1..=6).suffix(tr(" Zeilen")));
                    if ui.small_button(tr("Große Kacheln löschen")).clicked() {
                        l.big.clear();
                    }
                });
                ui.end_row();
            });
            l.big.retain(|b| b.x + b.w <= l.cols && b.y + b.h <= l.rows);
            ui.add_space(6.0);
            // Editor canvas
            let size = Vec2::new(480.0, 270.0);
            let (rect, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
            let p = ui.painter_at(rect);
            p.rect_filled(rect, CornerRadius::same(3), Color32::from_gray(20));
            let (cols, rows) = (l.cols.max(1), l.rows.max(1));
            let cw = rect.width() / cols as f32;
            let rh = rect.height() / rows as f32;
            let cell_at = |pos: Pos2| -> (u8, u8) {
                let x = ((pos.x - rect.min.x) / cw).floor().clamp(0.0, cols as f32 - 1.0) as u8;
                let y = ((pos.y - rect.min.y) / rh).floor().clamp(0.0, rows as f32 - 1.0) as u8;
                (x, y)
            };
            let tiles = l.rects(rect, 3.0);
            let nbig = l.big_count();
            for (k, r) in tiles.iter().enumerate() {
                let big = k < nbig;
                p.rect_filled(*r, CornerRadius::same(2), if big { Color32::from_rgb(45, 95, 145) } else { Color32::from_gray(55) });
                p.text(r.center(), Align2::CENTER_CENTER, format!("{}", k + 1), FontId::proportional(if big { 20.0 } else { 13.0 }), Color32::from_gray(220));
            }
            if resp.drag_started() {
                if let Some(pos) = resp.interact_pointer_pos() {
                    s.layout_drag = Some(cell_at(pos));
                }
            }
            let current = resp.interact_pointer_pos().or(resp.hover_pos()).map(cell_at);
            if let (Some((x0, y0)), Some((x1, y1))) = (s.layout_drag, current) {
                let c = layout::Cell::new(x0.min(x1), y0.min(y1), x0.max(x1) - x0.min(x1) + 1, y0.max(y1) - y0.min(y1) + 1);
                let r = Rect::from_min_size(
                    Pos2::new(rect.min.x + c.x as f32 * cw, rect.min.y + c.y as f32 * rh),
                    Vec2::new(c.w as f32 * cw, c.h as f32 * rh),
                );
                p.rect_stroke(r.shrink(1.0), CornerRadius::same(2), Stroke::new(2.5, Color32::from_rgb(120, 190, 255)), egui::StrokeKind::Inside);
                if resp.drag_stopped() {
                    s.layout_drag = None;
                    if c.w > 1 || c.h > 1 {
                        l.big.retain(|b| !b.overlaps(&c));
                        l.big.push(c);
                    }
                }
            }
            if resp.clicked() && s.layout_drag.is_none() {
                if let Some(pos) = resp.interact_pointer_pos() {
                    let (x, y) = cell_at(pos);
                    l.big.retain(|b| !(x >= b.x && x < b.x + b.w && y >= b.y && y < b.y + b.h));
                }
            }
            ui.add_space(4.0);
            ui.label(format!("{} Plätze, davon {} groß", l.slots(), l.big_count()));
            let id = l.id.clone();
            if ui.button(tr("Diese Ansicht benutzen")).clicked() {
                v.layout = id;
            }
        });
    });
}

/// A big clickable layout picture with its name (layout dialog).
fn layout_card(ui: &mut Ui, def: &LayoutDef, active: bool) -> egui::Response {
    let size = Vec2::new(132.0, 112.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let bg = if active {
        Color32::from_rgb(30, 60, 95)
    } else if resp.hovered() {
        Color32::from_gray(45)
    } else {
        Color32::from_gray(28)
    };
    ui.painter().rect_filled(rect, CornerRadius::same(5), bg);
    let pic = Rect::from_min_size(rect.min + Vec2::new(8.0, 8.0), Vec2::new(116.0, 65.0));
    layout::paint_preview(ui.painter(), pic, def, active);
    let txt = format!("{} ({})", crate::i18n::tr(&def.name), def.slots());
    let galley = ui.painter().layout(txt, FontId::proportional(12.0), Color32::from_gray(225), size.x - 8.0);
    ui.painter().galley(Pos2::new(rect.center().x - galley.size().x / 2.0, pic.max.y + 4.0), galley, Color32::from_gray(225));
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp
}
