//! `napcam --probe <url> [bild.png] [--record <sekunden>]`
//! Connects to one stream without a window, decodes it, saves one picture and prints what
//! it found (codec, size, frame rate). With `--record` it also writes a short recording.
//! Handy to test a camera address before adding it.

use crate::config::{DecoderChoice, RtspTransport, SourceKind};
use crate::stream::{Demand, RecordRequest, StreamHandle, StreamParams};
use std::time::{Duration, Instant};

pub fn run(url: &str, out: Option<&str>, record_s: u64, ffmpeg: &str) -> i32 {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("runtime");
    let ctx = eframe::egui::Context::default();
    let params = StreamParams {
        label: "probe".into(),
        url: url.to_string(),
        kind: SourceKind::Auto,
        username: String::new(),
        password: String::new(),
        transport: RtspTransport::Tcp,
        snapshot_interval_ms: 500,
        decoder: DecoderChoice::Auto,
        ffmpeg_path: ffmpeg.to_string(),
        ffmpeg_hwaccel: false,
        rotate_180: false,
        test_seed: 0,
        test_hires: true,
    };
    let h = StreamHandle::spawn(params, rt.handle(), &ctx);
    let t0 = Instant::now();
    h.set_demand(Demand::Parked);
    // Park for 3 s first (connected, nothing decoded), then show: the buffered GOP must
    // produce a picture right away.
    std::thread::sleep(Duration::from_secs(3));
    println!("geparkt 3 s: {:?}", h.status().text);
    let active_at = Instant::now();
    h.set_demand(Demand::Active);
    if record_s > 0 {
        h.start_recording(RecordRequest {
            folder: std::env::temp_dir().join("napcam-probe").to_string_lossy().into_owned(),
            prefix: "probe".into(),
            split_minutes: 0,
        });
    }
    let mut first: Option<Duration> = None;
    let deadline = Instant::now() + Duration::from_secs(15 + record_s);
    while Instant::now() < deadline {
        if first.is_none() && h.has_fresh_frame() {
            first = Some(active_at.elapsed());
            println!("erstes Bild nach dem Aufwecken: {} ms", first.unwrap().as_millis());
        }
        if first.is_some() && active_at.elapsed() > Duration::from_secs(3 + record_s) {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    // Longer run (--seconds N): park and wake again every 10 s, like switching views.
    let run_s: u64 = std::env::var("NAPCAM_PROBE_SECONDS").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
    let end = Instant::now() + Duration::from_secs(run_s);
    let mut k = 0;
    while Instant::now() < end {
        std::thread::sleep(Duration::from_secs(5));
        k += 1;
        h.set_demand(if k % 3 == 0 { Demand::Parked } else { Demand::Active });
        let st = h.status();
        println!("{:>4}s {:?} {} | Fehler gesamt {} ({})", k * 5, h.demand(), st.text, st.decode_errors, st.last_error);
    }
    let st = h.status();
    println!("Dekodierfehler: {} {}", st.decode_errors, st.last_error);
    println!(
        "Status: {} | Codec: {} | {}x{} | {:.1} fps | {:.0} kbit/s | gesamt {:.1} s",
        st.text,
        st.codec,
        st.width,
        st.height,
        st.fps,
        st.kbps,
        t0.elapsed().as_secs_f32()
    );
    if record_s > 0 {
        let file = h.record_file();
        h.stop_recording();
        std::thread::sleep(Duration::from_millis(500));
        match file {
            Some(f) => {
                let size = std::fs::metadata(&f).map(|m| m.len()).unwrap_or(0);
                println!("Aufnahme: {f} ({size} Bytes)");
            }
            None => println!("Aufnahme: keine Datei"),
        }
    }
    match (h.frame(), out) {
        (Some(f), Some(path)) => match crate::app::save_png(&f.image, std::path::Path::new(path)) {
            Ok(()) => println!("Bild gespeichert: {path}"),
            Err(e) => println!("Bild nicht gespeichert: {e}"),
        },
        (None, _) => {
            println!("KEIN BILD");
            return 2;
        }
        _ => {}
    }
    0
}

/// `napcam --check-recording <file.mp4> [bild.png]`: decode a recording like a player.
pub fn check_recording(path: &str, out: Option<&str>) -> i32 {
    use openh264::formats::YUVSource;
    let (w, h, frames) = match crate::record::read_regular_mp4(std::path::Path::new(path)) {
        Ok(v) => v,
        Err(e) => {
            println!("NICHT LESBAR: {e}");
            return 2;
        }
    };
    let cfg = openh264::decoder::DecoderConfig::new().flush_after_decode(openh264::decoder::Flush::NoFlush);
    let mut dec = openh264::decoder::Decoder::with_api_config(crate::h264lib::api().expect("H.264-Decoder fehlt – napcam --fetch-decoder"), cfg).expect("decoder");
    let (mut ok, mut err) = (0, 0);
    let mut last: Option<eframe::egui::ColorImage> = None;
    for f in &frames {
        match dec.decode(f) {
            Ok(Some(y)) => {
                ok += 1;
                let (dw, dh) = y.dimensions();
                let mut px = vec![0u8; dw * dh * 4];
                y.write_rgba8(&mut px);
                last = Some(eframe::egui::ColorImage::from_rgba_unmultiplied([dw, dh], &px));
            }
            Ok(None) => {}
            Err(_) => err += 1,
        }
    }
    println!("{path}: {w}x{h}, {} Bilder in der Datei, {ok} dekodiert, {err} Fehler", frames.len());
    if let (Some(img), Some(o)) = (last, out) {
        let _ = crate::app::save_png(&img, std::path::Path::new(o));
        println!("letztes Bild: {o}");
    }
    if ok > 0 && err == 0 { 0 } else { 1 }
}

/// `napcam --probe-all`: test every camera from the settings (main and sub stream).
pub fn run_all() -> i32 {
    let (cfg, _) = crate::config::Config::load();
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("runtime");
    let ctx = eframe::egui::Context::default();
    let mut handles = Vec::new();
    let only = std::env::var("NAPCAM_PROBE_ONLY").unwrap_or_default().to_lowercase();
    for (i, cam) in cfg.cameras.iter().enumerate().filter(|(_, c)| c.enabled && (only.is_empty() || c.name.to_lowercase().contains(&only))) {
        let mut urls = vec![("HD", cam.hires_url.clone())];
        if cam.has_separate_lores() {
            urls.push(("SD", cam.lores_url.clone()));
        }
        for (tag, url) in urls {
            let p = StreamParams {
                label: format!("{}-{tag}", cam.id),
                url: url.trim().to_string(),
                kind: cam.kind,
                username: cam.username.clone(),
                password: cam.password.clone(),
                transport: cam.transport,
                snapshot_interval_ms: cam.snapshot_interval_ms,
                decoder: cfg.view.decoder,
                ffmpeg_path: cfg.view.ffmpeg_path.clone(),
                ffmpeg_hwaccel: cfg.view.ffmpeg_hwaccel,
                rotate_180: false,
                test_seed: i as u32,
                test_hires: tag == "HD",
            };
            let h = StreamHandle::spawn(p, rt.handle(), &ctx);
            h.set_demand(Demand::Active);
            handles.push((format!("{} [{tag}]", cam.name), url, h));
        }
    }
    let end = Instant::now() + Duration::from_secs(12);
    while Instant::now() < end && !handles.iter().all(|(_, _, h)| h.has_fresh_frame() || h.unusable()) {
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(Duration::from_millis(1500));
    let run_s: u64 = std::env::var("NAPCAM_PROBE_SECONDS").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
    let end = Instant::now() + Duration::from_secs(run_s);
    let mut k = 0;
    while Instant::now() < end {
        std::thread::sleep(Duration::from_secs(5));
        k += 1;
        for (name, _, h) in &handles {
            h.set_demand(if k % 3 == 0 { Demand::Parked } else { Demand::Active });
            let st = h.status();
            if st.decode_errors > 0 || !st.ok {
                println!("{:>4}s {name}: {} | Fehler {} ({})", k * 5, st.text, st.decode_errors, st.last_error);
            }
        }
    }
    let mut bad = 0;
    for (name, url, h) in &handles {
        let st = h.status();
        let ok = h.has_fresh_frame();
        if !ok {
            bad += 1;
        }
        println!(
            "{} {name}: {} | {} {}x{} {:.1} fps | Fehler {} | {}",
            if ok { "OK  " } else { "FEHLT" },
            st.text,
            st.codec,
            st.width,
            st.height,
            st.fps,
            st.decode_errors,
            hide_password(url)
        );
    }
    bad
}

fn hide_password(url: &str) -> String {
    match url::Url::parse(url) {
        Ok(mut u) if u.password().is_some() => {
            let _ = u.set_password(Some("***"));
            u.to_string()
        }
        _ => url.to_string(),
    }
}
