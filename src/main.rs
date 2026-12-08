// A window program on Windows (no console window, also in debug builds). The command line
// tools (--probe-all, --fetch-decoder ...) attach to the console they were started from.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod app;
mod config;
mod h264lib;
mod docs;
mod i18n;
mod import;
mod layout;
mod mqtt;
mod onvif;
mod platform;
mod probe;
mod record;
mod secret;
mod stream;

use eframe::egui;
use std::sync::Arc;

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--fetch-decoder") {
        platform::attach_console();
        println!("Lade {} …", h264lib::url());
        match h264lib::download_blocking() {
            Ok(p) => println!("OK: {} (Prüfsumme von Cisco bestätigt)", p.display()),
            Err(e) => {
                println!("FEHLER: {e}");
                std::process::exit(1);
            }
        }
        std::process::exit(0);
    }
    if let Some(i) = args.iter().position(|a| a == "--check-recording") {
        platform::attach_console();
        let file = args.get(i + 1).cloned().unwrap_or_default();
        let out = args.get(i + 2).cloned();
        std::process::exit(probe::check_recording(&file, out.as_deref()));
    }
    if let Some(i) = args.iter().position(|a| a == "--repair-recordings") {
        platform::attach_console();
        let folder = args.get(i + 1).cloned().unwrap_or_else(|| config::Config::load().0.record.folder);
        let n = record::repair_folder(&folder);
        println!("{n} Aufnahme(n) umgewandelt in {folder}");
        std::process::exit(0);
    }
    if args.iter().any(|a| a == "--probe-all") {
        platform::attach_console();
        std::process::exit(probe::run_all());
    }
    if let Some(i) = args.iter().position(|a| a == "--probe") {
        platform::attach_console();
        let url = args.get(i + 1).cloned().unwrap_or_default();
        let out = args.get(i + 2).filter(|a| !a.starts_with("--")).cloned();
        let rec = args.iter().position(|a| a == "--record").and_then(|j| args.get(j + 1)).and_then(|v| v.parse().ok()).unwrap_or(0);
        let ffmpeg = config::Config::load().0.view.ffmpeg_path;
        std::process::exit(probe::run(&url, out.as_deref(), rec, &ffmpeg));
    }
    let mut screenshot: Option<std::path::PathBuf> = None;
    let mut tray = false;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--screenshot" => {
                screenshot = args.get(i + 1).map(std::path::PathBuf::from);
                i += 1;
            }
            "--tray" | "--minimized" => tray = true,
            _ => {}
        }
        i += 1;
    }

    // A check run (--screenshot) shows the sample cameras and never writes the settings.
    // NAPCAM_SHOT_USE_CONFIG=1: show the real settings (read only), e.g. for documentation pictures.
    let use_real = std::env::var_os("NAPCAM_SHOT_USE_CONFIG").is_some();
    let (config, existed) = if screenshot.is_some() && !use_real { (config::Config::demo(), false) } else { config::Config::load() };

    if screenshot.is_none() && !platform::single_instance() {
        return Ok(());
    }

    let start_hidden = screenshot.is_none() && (tray || config.view.start_in_tray);
    let icon = egui::IconData { rgba: platform::icon_rgba(64), width: 64, height: 64 };

    let mut vp = egui::ViewportBuilder::default()
        .with_title(platform::WINDOW_TITLE)
        .with_app_id("napcam")
        .with_inner_size([
            config.window.w.unwrap_or(1280.0).max(320.0),
            config.window.h.unwrap_or(760.0).max(200.0),
        ])
        .with_min_inner_size([320.0, 200.0])
        .with_icon(Arc::new(icon));
    if screenshot.is_some() {
        vp = vp.with_inner_size([1280.0, 760.0]).with_active(false);
        #[cfg(windows)]
        {
            vp = vp.with_window_level(egui::WindowLevel::AlwaysOnBottom);
        }
    } else {
        if let (Some(x), Some(y)) = (config.window.x, config.window.y) {
            if x > -10_000.0 && y > -10_000.0 {
                vp = vp.with_position([x, y]);
            }
        }
        if start_hidden {
            vp = vp.with_visible(false);
        }
    }

    let mut options = eframe::NativeOptions { viewport: vp, ..Default::default() };
    #[cfg(target_os = "macos")]
    if screenshot.is_some() {
        options.event_loop_builder = Some(Box::new(|b| {
            use winit::platform::macos::EventLoopBuilderExtMacOS;
            b.with_activate_ignoring_other_apps(false);
        }));
    }
    let _ = &mut options;

    let opts = app::StartOptions { screenshot, config, config_existed: existed, start_hidden };
    eframe::run_native(
        platform::WINDOW_TITLE,
        options,
        Box::new(move |cc| Ok(Box::new(app::CamApp::new(cc, opts)))),
    )
}
