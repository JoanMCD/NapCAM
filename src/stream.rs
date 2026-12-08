//! One video stream (a camera's hires or lores stream).
//!
//! Every stream has a *source* (network: RTSP, MJPEG, snapshots or the test picture) and a
//! *decode thread*. The source only moves compressed data; the decode thread keeps the
//! packets since the last key frame (one GOP) and decodes **only while the stream is
//! visible** (`Demand::Active`). A parked stream stays connected and costs almost no CPU;
//! when it becomes visible again the buffered GOP is decoded in one burst, so the live
//! picture is there immediately instead of after the next key frame.

use crate::config::{DecoderChoice, RtspTransport, SourceKind};
use crate::record::{record_path, MjpegRecorder, Mp4Recorder, Recorder, VideoCodec};
use eframe::egui::{self, Color32, ColorImage};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum Demand {
    /// Disconnected.
    Off = 0,
    /// Connected, packets buffered, nothing decoded.
    Parked = 1,
    /// Visible: decode and show every frame.
    Active = 2,
}

impl Demand {
    fn from_u8(v: u8) -> Self {
        match v {
            2 => Demand::Active,
            1 => Demand::Parked,
            _ => Demand::Off,
        }
    }
}

#[derive(Clone)]
pub struct Frame {
    pub image: Arc<ColorImage>,
    pub at: Instant,
}

#[derive(Clone, Debug, Default)]
pub struct StreamStatus {
    pub text: String,
    pub ok: bool,
    pub codec: String,
    pub width: u32,
    pub height: u32,
    pub fps: f32,
    pub kbps: f32,
    /// Frames the decoder rejected (total).
    pub decode_errors: u32,
    pub last_error: String,
}

#[derive(Clone, Debug)]
pub struct StreamParams {
    pub label: String,
    pub url: String,
    pub kind: SourceKind,
    pub username: String,
    pub password: String,
    pub transport: RtspTransport,
    pub snapshot_interval_ms: u64,
    pub decoder: DecoderChoice,
    pub ffmpeg_path: String,
    pub ffmpeg_hwaccel: bool,
    pub rotate_180: bool,
    /// Seed for the test picture.
    pub test_seed: u32,
    pub test_hires: bool,
}

#[derive(Clone, Debug)]
pub struct RecordRequest {
    pub folder: String,
    pub prefix: String,
    pub split_minutes: u32,
}

static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

fn now_ms() -> u64 {
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

pub struct Shared {
    /// When data (a picture or packets) last arrived, in ms since the program started.
    alive_ms: AtomicU64,
    demand: AtomicU8,
    stop: AtomicBool,
    seq: AtomicU64,
    frame: Mutex<Option<Frame>>,
    status: Mutex<StreamStatus>,
    active_since: Mutex<Instant>,
    record: Mutex<Option<RecordRequest>>,
    recording: AtomicBool,
    record_file: Mutex<Option<String>>,
    bytes_in: AtomicU64,
    /// No decoder for this stream (e.g. H.265 without ffmpeg).
    unusable: AtomicBool,
    created: Instant,
    ctx: egui::Context,
}

impl Shared {
    fn demand(&self) -> Demand {
        Demand::from_u8(self.demand.load(Ordering::Relaxed))
    }
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
    /// The source must stay connected (visible, parked or recording).
    fn wanted(&self) -> bool {
        self.demand() != Demand::Off || self.recording.load(Ordering::Relaxed) || self.record.lock().unwrap().is_some()
    }
    fn set_status(&self, text: impl Into<String>, ok: bool) {
        let mut s = self.status.lock().unwrap();
        let text = text.into();
        if s.text != text || s.ok != ok {
            s.text = text;
            s.ok = ok;
            drop(s);
            self.ctx.request_repaint();
        }
    }
    fn touch(&self) {
        self.alive_ms.store(now_ms(), Ordering::Relaxed);
    }

    fn publish(&self, mut image: ColorImage, rotate: bool) {
        self.touch();
        if rotate {
            image.pixels.reverse();
        }
        {
            let mut st = self.status.lock().unwrap();
            st.width = image.size[0] as u32;
            st.height = image.size[1] as u32;
        }
        *self.frame.lock().unwrap() = Some(Frame { image: Arc::new(image), at: Instant::now() });
        self.seq.fetch_add(1, Ordering::Release);
        self.ctx.request_repaint();
    }
}

enum Msg {
    Info(StreamInfo),
    Video { data: Vec<u8>, key: bool, ts: i64 },
    Jpeg(Vec<u8>),
    Image(ColorImage),
    Wake,
    /// The decoder file was installed: try again.
    RetryDecoder,
    Stop,
}

#[derive(Clone, Debug)]
struct StreamInfo {
    codec: VideoCodec,
    width: u32,
    height: u32,
    sample_entry: Option<Vec<u8>>,
    /// SPS/PPS (VPS) as Annex B: many cameras send them only once at the start, so they
    /// are put in front of every key frame before decoding.
    param_sets: Vec<u8>,
}

pub struct StreamHandle {
    shared: Arc<Shared>,
    tx: Sender<Msg>,
    pub params: StreamParams,
}

impl StreamHandle {
    pub fn spawn(params: StreamParams, rt: &tokio::runtime::Handle, ctx: &egui::Context) -> Self {
        let shared = Arc::new(Shared {
            alive_ms: AtomicU64::new(now_ms()),
            demand: AtomicU8::new(Demand::Parked as u8),
            stop: AtomicBool::new(false),
            seq: AtomicU64::new(0),
            frame: Mutex::new(None),
            status: Mutex::new(StreamStatus { text: "Verbinde …".into(), ..Default::default() }),
            active_since: Mutex::new(Instant::now()),
            record: Mutex::new(None),
            recording: AtomicBool::new(false),
            record_file: Mutex::new(None),
            bytes_in: AtomicU64::new(0),
            unusable: AtomicBool::new(false),
            created: Instant::now(),
            ctx: ctx.clone(),
        });
        let (tx, rx) = mpsc::channel::<Msg>();

        // Decode thread.
        {
            let shared = shared.clone();
            let params = params.clone();
            let _ = std::thread::Builder::new()
                .name(format!("dec-{}", params.label))
                .spawn(move || decode_thread(params, shared, rx));
        }
        // Source.
        let kind = params.kind.resolve(&params.url);
        if params.url.trim().is_empty() && kind != SourceKind::Test {
            *shared.status.lock().unwrap() = StreamStatus { text: "Keine Adresse eingetragen (Rechtsklick > Kamera bearbeiten)".into(), ..Default::default() };
            shared.unusable.store(true, Ordering::Relaxed);
            return Self { shared, tx, params };
        }
        match kind {
            SourceKind::Rtsp => {
                let shared = shared.clone();
                let tx = tx.clone();
                let p = params.clone();
                rt.spawn(async move { rtsp_source(p, shared, tx).await });
            }
            SourceKind::Mjpeg => {
                let shared = shared.clone();
                let tx = tx.clone();
                let p = params.clone();
                let _ = std::thread::Builder::new().name(format!("mjpeg-{}", p.label)).spawn(move || mjpeg_source(p, shared, tx));
            }
            SourceKind::Snapshot => {
                let shared = shared.clone();
                let tx = tx.clone();
                let p = params.clone();
                let _ = std::thread::Builder::new().name(format!("snap-{}", p.label)).spawn(move || snapshot_source(p, shared, tx));
            }
            SourceKind::Stream => {
                let shared = shared.clone();
                let tx = tx.clone();
                let p = params.clone();
                let _ = std::thread::Builder::new().name(format!("ffstream-{}", p.label)).spawn(move || ffmpeg_stream_source(p, shared, tx));
            }
            SourceKind::Test | SourceKind::Auto => {
                let shared = shared.clone();
                let tx = tx.clone();
                let p = params.clone();
                let _ = std::thread::Builder::new().name(format!("test-{}", p.label)).spawn(move || test_source(p, shared, tx));
            }
        }
        Self { shared, tx, params }
    }

    pub fn set_demand(&self, d: Demand) {
        let old = self.shared.demand.swap(d as u8, Ordering::AcqRel);
        if old != d as u8 {
            if d == Demand::Active {
                *self.shared.active_since.lock().unwrap() = Instant::now();
            }
            let _ = self.tx.send(Msg::Wake);
        }
    }

    pub fn demand(&self) -> Demand {
        self.shared.demand()
    }

    pub fn seq(&self) -> u64 {
        self.shared.seq.load(Ordering::Acquire)
    }

    pub fn frame(&self) -> Option<Frame> {
        self.shared.frame.lock().unwrap().clone()
    }

    /// How long no data has arrived. Zero while the stream is switched off on purpose.
    pub fn offline_for(&self) -> Duration {
        if self.shared.demand() == Demand::Off && !self.shared.wanted() {
            return Duration::ZERO;
        }
        Duration::from_millis(now_ms().saturating_sub(self.shared.alive_ms.load(Ordering::Relaxed)))
    }

    /// A frame decoded since this stream last became active.
    pub fn has_fresh_frame(&self) -> bool {
        let since = *self.shared.active_since.lock().unwrap();
        self.shared.frame.lock().unwrap().as_ref().map(|f| f.at >= since).unwrap_or(false)
    }

    pub fn status(&self) -> StreamStatus {
        self.shared.status.lock().unwrap().clone()
    }

    pub fn start_recording(&self, req: RecordRequest) {
        *self.shared.record.lock().unwrap() = Some(req);
        let _ = self.tx.send(Msg::Wake);
    }

    pub fn stop_recording(&self) {
        *self.shared.record.lock().unwrap() = None;
        let _ = self.tx.send(Msg::Wake);
    }

    pub fn record_requested(&self) -> bool {
        self.shared.record.lock().unwrap().is_some()
    }

    pub fn is_recording(&self) -> bool {
        self.shared.recording.load(Ordering::Relaxed)
    }

    /// The stream can't be shown here (no decoder for its codec).
    pub fn unusable(&self) -> bool {
        self.shared.unusable.load(Ordering::Relaxed)
    }

    /// Never delivered a picture and currently in error for a few seconds.
    pub fn failing(&self) -> bool {
        self.seq() == 0 && self.shared.created.elapsed() > Duration::from_secs(4) && !self.shared.status.lock().unwrap().ok
    }

    /// Try the decoder again (after it was downloaded).
    pub fn retry_decoder(&self) {
        self.shared.unusable.store(false, Ordering::Relaxed);
        let _ = self.tx.send(Msg::RetryDecoder);
    }

    pub fn record_file(&self) -> Option<String> {
        self.shared.record_file.lock().unwrap().clone()
    }
}

impl Drop for StreamHandle {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        let _ = self.tx.send(Msg::Stop);
    }
}

// ====================================================================== decoding

trait VideoDecoder {
    /// Decode one access unit. If `want_image`, return the picture (if one came out).
    fn decode(&mut self, data: &[u8], want_image: bool) -> Result<Option<ColorImage>, String>;
}

struct H264Decoder {
    dec: openh264::decoder::Decoder,
}

impl H264Decoder {
    fn new() -> Result<Self, String> {
        // No flush after every frame: flushing breaks streams with re-ordered pictures
        // (High profile, e.g. Axis), which then fail with "no parameter sets".
        use openh264::decoder::{Decoder, DecoderConfig, Flush};
        let cfg = DecoderConfig::new().flush_after_decode(Flush::NoFlush);
        let api = crate::h264lib::api()?;
        Ok(Self { dec: Decoder::with_api_config(api, cfg).map_err(|e| e.to_string())? })
    }
}

fn rgba_image(w: usize, h: usize, fill: impl FnOnce(&mut [u8])) -> ColorImage {
    let mut pixels = vec![Color32::BLACK; w * h];
    // SAFETY: Color32 is a #[repr(C)] wrapper around [u8; 4].
    let bytes = unsafe { std::slice::from_raw_parts_mut(pixels.as_mut_ptr() as *mut u8, w * h * 4) };
    fill(bytes);
    ColorImage::new([w, h], pixels)
}

impl VideoDecoder for H264Decoder {
    fn decode(&mut self, data: &[u8], want_image: bool) -> Result<Option<ColorImage>, String> {
        use openh264::formats::YUVSource;
        match self.dec.decode(data) {
            Ok(Some(yuv)) => {
                if !want_image {
                    return Ok(None);
                }
                let (w, h) = yuv.dimensions();
                if w == 0 || h == 0 {
                    return Ok(None);
                }
                Ok(Some(rgba_image(w, h, |b| yuv.write_rgba8(b))))
            }
            Ok(None) => Ok(None),
            Err(e) => {
                let t = e.to_string();
                // "OpenH264 encountered an error. Native:16. ..." > short code
                let code = t.split("Native:").nth(1).and_then(|r| r.split('.').next()).map(|c| c.trim().to_string());
                Err(match code {
                    Some(c) => format!("Bildfehler (Code {c})"),
                    None => t.lines().next().unwrap_or("").to_string(),
                })
            }
        }
    }
}

/// External ffmpeg as decoder (H.265, or everything with hardware decoding).
struct FfmpegDecoder {
    child: std::process::Child,
    stdin: Option<std::process::ChildStdin>,
    latest: Arc<Mutex<Option<ColorImage>>>,
    alive: Arc<AtomicBool>,
}

impl FfmpegDecoder {
    fn new(p: &StreamParams, codec: VideoCodec, w: u32, h: u32, shared: Arc<Shared>) -> Result<Self, String> {
        let fmt = match codec {
            VideoCodec::H264 => "h264",
            VideoCodec::H265 => "hevc",
            VideoCodec::Jpeg => return Err("jpeg via ffmpeg not needed".into()),
        };
        let (w, h) = (w.max(2) & !1, h.max(2) & !1);
        let exe = ffmpeg_exe(&p.ffmpeg_path).ok_or_else(|| "ffmpeg nicht gefunden".to_string())?;
        let mut cmd = std::process::Command::new(exe);
        cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
        if p.ffmpeg_hwaccel {
            cmd.args(["-hwaccel", "auto"]);
        }
        cmd.args(["-fflags", "nobuffer", "-flags", "low_delay", "-probesize", "32", "-analyzeduration", "0"]);
        cmd.args(["-thread_type", "slice", "-f", fmt, "-i", "pipe:0"]);
        cmd.args(["-vf", &format!("scale={w}:{h}"), "-pix_fmt", "rgba", "-f", "rawvideo", "pipe:1"]);
        cmd.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut child = cmd.spawn().map_err(|e| format!("ffmpeg nicht startbar ({e}). Pfad in Einstellungen > Ansicht setzen."))?;
        let stdin = child.stdin.take();
        let mut stdout = child.stdout.take().ok_or("ffmpeg stdout")?;
        let latest: Arc<Mutex<Option<ColorImage>>> = Arc::new(Mutex::new(None));
        let alive = Arc::new(AtomicBool::new(true));
        let rotate = p.rotate_180;
        {
            let alive = alive.clone();
            let _ = std::thread::Builder::new().name("ffmpeg-out".into()).spawn(move || {
                let (w, h) = (w as usize, h as usize);
                let mut fps = FpsCounter::default();
                loop {
                    let mut img = None;
                    let ok = {
                        let mut res = Ok(());
                        let image = rgba_image(w, h, |b| res = stdout.read_exact(b));
                        if res.is_ok() {
                            img = Some(image);
                        }
                        res.is_ok()
                    };
                    if !ok || shared.stopped() {
                        break;
                    }
                    if let Some(image) = img {
                        // Only show while visible; parked bursts still keep the newest.
                        shared.publish(image, rotate);
                        if let Some(f) = fps.tick() {
                            shared.status.lock().unwrap().fps = f;
                        }
                    }
                }
                alive.store(false, Ordering::Relaxed);
            });
        }
        Ok(Self { child, stdin, latest, alive })
    }
}

impl VideoDecoder for FfmpegDecoder {
    fn decode(&mut self, data: &[u8], _want_image: bool) -> Result<Option<ColorImage>, String> {
        if !self.alive.load(Ordering::Relaxed) {
            return Err("ffmpeg beendet".into());
        }
        if let Some(stdin) = self.stdin.as_mut() {
            stdin.write_all(data).map_err(|e| format!("ffmpeg: {e}"))?;
        }
        // Frames are published by the reader thread.
        Ok(self.latest.lock().unwrap().take())
    }
}

impl Drop for FfmpegDecoder {
    fn drop(&mut self) {
        self.stdin.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Where ffmpeg is: the configured path, `ffmpegfmpeg.exe` / `ffmpeg.exe` next to the
/// program, or `ffmpeg` on the PATH.
pub fn ffmpeg_exe(configured: &str) -> Option<std::path::PathBuf> {
    use std::sync::OnceLock;
    static CACHE: OnceLock<Mutex<std::collections::HashMap<String, Option<std::path::PathBuf>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(std::collections::HashMap::new()));
    if let Some(v) = cache.lock().unwrap().get(configured) {
        return v.clone();
    }
    let c = configured.trim();
    let mut candidates: Vec<std::path::PathBuf> = Vec::new();
    if !c.is_empty() && c != "ffmpeg" {
        candidates.push(c.into());
    }
    if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.to_path_buf())) {
        candidates.push(dir.join("ffmpeg").join("ffmpeg.exe"));
        candidates.push(dir.join("ffmpeg").join("bin").join("ffmpeg.exe"));
        candidates.push(dir.join("ffmpeg.exe"));
    }
    let mut found = candidates.into_iter().find(|p| p.is_file());
    if found.is_none() {
        // On the PATH?
        let mut cmd = std::process::Command::new("ffmpeg");
        cmd.arg("-version").stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        if cmd.status().map(|s| s.success()).unwrap_or(false) {
            found = Some("ffmpeg".into());
        }
    }
    cache.lock().unwrap().insert(configured.to_string(), found.clone());
    found
}

#[derive(Default)]
struct FpsCounter {
    start: Option<Instant>,
    n: u32,
}

impl FpsCounter {
    fn tick(&mut self) -> Option<f32> {
        let now = Instant::now();
        let s = *self.start.get_or_insert(now);
        self.n += 1;
        let dt = now.duration_since(s).as_secs_f32();
        if dt >= 1.0 {
            let f = self.n as f32 / dt;
            self.n = 0;
            self.start = Some(now);
            Some(f)
        } else {
            None
        }
    }
}

const GOP_MAX_FRAMES: usize = 400;
const GOP_MAX_BYTES: usize = 48 << 20;

struct GopBuffer {
    frames: Vec<(Vec<u8>, bool)>,
    bytes: usize,
    decoded: usize,
    have_key: bool,
}

impl GopBuffer {
    fn new() -> Self {
        Self { frames: Vec::new(), bytes: 0, decoded: 0, have_key: false }
    }
    fn push(&mut self, data: Vec<u8>, key: bool) {
        if key {
            self.frames.clear();
            self.bytes = 0;
            self.decoded = 0;
            self.have_key = true;
        }
        if !self.have_key {
            return;
        }
        if self.frames.len() >= GOP_MAX_FRAMES || self.bytes + data.len() > GOP_MAX_BYTES {
            // Pathological GOP: wait for the next key frame.
            self.frames.clear();
            self.bytes = 0;
            self.decoded = 0;
            self.have_key = false;
            return;
        }
        self.bytes += data.len();
        self.frames.push((data, key));
    }
    fn reset(&mut self) {
        self.frames.clear();
        self.bytes = 0;
        self.decoded = 0;
        self.have_key = false;
    }
}

struct DecodeState {
    p: StreamParams,
    shared: Arc<Shared>,
    info: Option<StreamInfo>,
    decoder: Option<Box<dyn VideoDecoder>>,
    decoder_err: Option<String>,
    gop: GopBuffer,
    last_jpeg: Option<Vec<u8>>,
    jpeg_dirty: bool,
    last_image: Option<ColorImage>,
    image_dirty: bool,
    recorder: Option<(Recorder, Instant, u32)>,
    fps: FpsCounter,
    param_sets: Vec<u8>,
    /// The built-in decoder can't handle this stream: use ffmpeg.
    force_ffmpeg: bool,
    /// How often the decoder had to be restarted.
    restarts: u32,
    /// Decode errors in a row.
    err_run: u32,
    /// The current GOP was already decoded again from its key frame once.
    gop_retried: bool,
}

fn decode_thread(p: StreamParams, shared: Arc<Shared>, rx: Receiver<Msg>) {
    let mut st = DecodeState {
        p,
        shared,
        info: None,
        decoder: None,
        decoder_err: None,
        gop: GopBuffer::new(),
        last_jpeg: None,
        jpeg_dirty: false,
        last_image: None,
        image_dirty: false,
        recorder: None,
        fps: FpsCounter::default(),
        err_run: 0,
        gop_retried: false,
        param_sets: Vec::new(),
        force_ffmpeg: false,
        restarts: 0,
    };
    loop {
        let first = match rx.recv_timeout(Duration::from_millis(500)) {
            Ok(m) => Some(m),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        let mut stop = false;
        if let Some(m) = first {
            stop |= st.handle(m);
        }
        // Take everything that is already waiting before decoding (catch up / skip ahead).
        while let Ok(m) = rx.try_recv() {
            stop |= st.handle(m);
        }
        if stop || st.shared.stopped() {
            break;
        }
        st.sync_recording();
        if st.shared.demand() == Demand::Active {
            st.decode_pending();
        }
    }
    if let Some((rec, _, _)) = st.recorder.take() {
        let _ = rec.finish();
    }
    st.shared.recording.store(false, Ordering::Relaxed);
}

impl DecodeState {
    /// Returns true on stop.
    fn handle(&mut self, m: Msg) -> bool {
        match m {
            Msg::Stop => return true,
            Msg::Wake => {}
            Msg::RetryDecoder => {
                self.decoder = None;
                self.decoder_err = None;
                self.shared.unusable.store(false, Ordering::Relaxed);
                self.gop.reset();
                self.shared.set_status("Verbinde …", false);
            }
            Msg::Info(info) => {
                let changed = self
                    .info
                    .as_ref()
                    .map(|o| o.codec != info.codec || o.width != info.width || o.height != info.height || o.sample_entry != info.sample_entry)
                    .unwrap_or(true);
                if !info.param_sets.is_empty() {
                    self.param_sets = info.param_sets.clone();
                }
                if changed {
                    self.decoder = None;
                    self.decoder_err = None;
                    self.gop.reset();
                    // A new file is needed if parameters change mid-recording.
                    if let Some((rec, _, _)) = self.recorder.take() {
                        let _ = rec.finish();
                    }
                    let mut s = self.shared.status.lock().unwrap();
                    s.codec = info.codec.label().to_string();
                    s.width = info.width;
                    s.height = info.height;
                    drop(s);
                    self.info = Some(info);
                }
            }
            Msg::Video { data, key, ts } => {
                if let Some((Recorder::Mp4(r), _, _)) = self.recorder.as_mut() {
                    if let Err(e) = r.push(&data, ts, key) {
                        self.shared.set_status(format!("Aufnahmefehler: {e}"), false);
                        self.recorder = None;
                        self.shared.recording.store(false, Ordering::Relaxed);
                    }
                }
                if key {
                    self.maybe_split_recording();
                    self.gop_retried = false;
                }
                self.gop.push(data, key);
            }
            Msg::Jpeg(data) => {
                if let Some((Recorder::Mjpeg(r), _, _)) = self.recorder.as_mut() {
                    let _ = r.push(&data);
                }
                self.maybe_split_recording();
                self.last_jpeg = Some(data);
                self.jpeg_dirty = true;
            }
            Msg::Image(img) => {
                self.last_image = Some(img);
                self.image_dirty = true;
            }
        }
        false
    }

    fn ensure_decoder(&mut self) -> bool {
        if self.decoder.is_some() {
            return true;
        }
        if self.decoder_err.is_some() {
            return false;
        }
        let Some(info) = self.info.clone() else { return false };
        let use_ffmpeg = match info.codec {
            VideoCodec::H265 => true,
            VideoCodec::H264 => self.p.decoder == DecoderChoice::Ffmpeg || self.force_ffmpeg,
            VideoCodec::Jpeg => false,
        };
        let res: Result<Box<dyn VideoDecoder>, String> = if use_ffmpeg {
            FfmpegDecoder::new(&self.p, info.codec, info.width, info.height, self.shared.clone()).map(|d| Box::new(d) as Box<dyn VideoDecoder>)
        } else if info.codec == VideoCodec::H264 && !crate::h264lib::is_available() {
            // No Cisco decoder (yet): ffmpeg can do it, otherwise ask the person to download it.
            crate::h264lib::note_missing();
            if ffmpeg_exe(&self.p.ffmpeg_path).is_some() {
                FfmpegDecoder::new(&self.p, info.codec, info.width, info.height, self.shared.clone()).map(|d| Box::new(d) as Box<dyn VideoDecoder>)
            } else {
                Err("H.264-Decoder fehlt (Cisco OpenH264)".to_string())
            }
        } else {
            H264Decoder::new().map(|d| Box::new(d) as Box<dyn VideoDecoder>)
        };
        match res {
            Ok(d) => {
                self.decoder = Some(d);
                true
            }
            Err(e) => {
                let msg = if info.codec == VideoCodec::H265 {
                    format!("H.265 braucht ffmpeg: {e}")
                } else {
                    e
                };
                self.shared.set_status(msg.clone(), false);
                self.shared.unusable.store(true, Ordering::Relaxed);
                self.shared.ctx.request_repaint();
                self.decoder_err = Some(msg);
                false
            }
        }
    }

    fn decode_pending(&mut self) {
        // Video
        if self.gop.decoded < self.gop.frames.len() && self.ensure_decoder() {
            let n = self.gop.frames.len();
            let mut out = None;
            let mut last_err = None;
            let mut restart = false;
            let dec = self.decoder.as_mut().unwrap();
            for i in self.gop.decoded..n {
                let want = i + 1 == n;
                let (data, key) = (&self.gop.frames[i].0, self.gop.frames[i].1);
                let with_params;
                let data: &[u8] = if key && !self.param_sets.is_empty() {
                    with_params = [self.param_sets.as_slice(), data.as_slice()].concat();
                    &with_params
                } else {
                    data
                };
                match dec.decode(data, want) {
                    Ok(Some(img)) => {
                        out = Some(img);
                        self.err_run = 0;
                    }
                    Ok(None) => {}
                    Err(e) => {
                        if std::env::var_os("NAPCAM_DEBUG").is_some() {
                            let types: Vec<u8> = crate::record::annexb_nals(data).iter().filter(|n| !n.is_empty()).map(|n| n[0] & 0x1f).collect();
                            let sps = crate::record::annexb_nals(&self.param_sets).into_iter().find(|n| !n.is_empty() && n[0] & 0x1f == 7).map(|n| n.iter().take(8).map(|b| format!("{b:02x}")).collect::<String>()).unwrap_or_default();
                            eprintln!("{}: frame {i}/{n} key={key} nals={types:?} len={} sps={sps} first={:02x?} -> {e}", self.p.label, data.len(), &data[..data.len().min(12)]);
                        }
                        // Single broken frames happen (lost packets, odd SEI data). The decoder
                        // conceals them; keep going and only start over when it keeps failing.
                        self.err_run += 1;
                        let mut st = self.shared.status.lock().unwrap();
                        st.decode_errors += 1;
                        st.last_error = e.clone();
                        drop(st);
                        last_err = Some(e);
                        if self.err_run >= 8 {
                            restart = true;
                            break;
                        }
                    }
                }
            }
            self.gop.decoded = n;
            if restart {
                let e = last_err.unwrap_or_default();
                log::warn!("{}: decoder keeps failing ({e}), restarting", self.p.label);
                self.decoder = None;
                self.err_run = 0;
                self.restarts += 1;
                // The built-in decoder fails again on this stream (e.g. some High-profile
                // cameras): switch to ffmpeg for good, if it is there.
                if self.restarts >= 2 && !self.force_ffmpeg && self.info.as_ref().map(|i| i.codec == VideoCodec::H264).unwrap_or(false)
                    && ffmpeg_exe(&self.p.ffmpeg_path).is_some()
                {
                    log::warn!("{}: switching to ffmpeg", self.p.label);
                    self.force_ffmpeg = true;
                    self.shared.status.lock().unwrap().codec = "H.264 (ffmpeg)".into();
                    if self.ensure_decoder() {
                        self.gop.decoded = 0;
                        return self.decode_pending();
                    }
                }
                if !self.gop_retried && self.ensure_decoder() {
                    // Fresh decoder, decode this GOP again from its key frame: no waiting.
                    self.gop_retried = true;
                    self.gop.decoded = 0;
                    return self.decode_pending();
                }
                self.gop.reset();
                self.shared.set_status(format!("Bildfehler, warte auf nächstes Schlüsselbild ({e})"), false);
                return;
            }
            if let Some(img) = out {
                self.shared.publish(img, self.p.rotate_180);
                if let Some(f) = self.fps.tick() {
                    self.shared.status.lock().unwrap().fps = f;
                }
                self.shared.set_status("Live", true);
            }
        }
        // JPEG
        if self.jpeg_dirty {
            self.jpeg_dirty = false;
            if let Some(j) = self.last_jpeg.as_ref() {
                match image::load_from_memory_with_format(j, image::ImageFormat::Jpeg) {
                    Ok(img) => {
                        let rgba = img.to_rgba8();
                        let (w, h) = (rgba.width() as usize, rgba.height() as usize);
                        let ci = ColorImage::from_rgba_unmultiplied([w, h], rgba.as_raw());
                        {
                            let mut s = self.shared.status.lock().unwrap();
                            if s.codec.is_empty() {
                                s.codec = "JPEG".into();
                            }
                        }
                        self.shared.publish(ci, self.p.rotate_180);
                        if let Some(f) = self.fps.tick() {
                            self.shared.status.lock().unwrap().fps = f;
                        }
                        self.shared.set_status("Live", true);
                    }
                    Err(e) => self.shared.set_status(format!("JPEG-Fehler: {e}"), false),
                }
            }
        }
        // Ready-made image (test picture)
        if self.image_dirty {
            self.image_dirty = false;
            if let Some(img) = self.last_image.clone() {
                self.shared.publish(img, self.p.rotate_180);
                if let Some(f) = self.fps.tick() {
                    self.shared.status.lock().unwrap().fps = f;
                }
                self.shared.set_status("Live", true);
            }
        }
    }

    fn sync_recording(&mut self) {
        let req = self.shared.record.lock().unwrap().clone();
        match (req, self.recorder.is_some()) {
            (None, true) => {
                if let Some((rec, _, _)) = self.recorder.take() {
                    let _ = rec.finish();
                }
                self.shared.recording.store(false, Ordering::Relaxed);
                *self.shared.record_file.lock().unwrap() = None;
            }
            (Some(req), false) => self.open_recorder(&req),
            _ => {}
        }
    }

    fn open_recorder(&mut self, req: &RecordRequest) {
        let kind = self.p.kind.resolve(&self.p.url);
        let res: Result<Recorder, String> = match (&self.info, kind) {
            (Some(info), _) if info.codec != VideoCodec::Jpeg => match &info.sample_entry {
                Some(se) => {
                    let path = record_path(&req.folder, &req.prefix, "mp4");
                    Mp4Recorder::create(&path, info.codec, se, info.width, info.height).map(Recorder::Mp4).map_err(|e| e.to_string())
                }
                None => Err("Stream-Parameter fehlen noch".into()),
            },
            (_, SourceKind::Stream | SourceKind::Test) => Err("Aufnahme bei dieser Quelle nicht möglich".into()),
            (_, SourceKind::Mjpeg | SourceKind::Snapshot) | (Some(_), _) => {
                let path = record_path(&req.folder, &req.prefix, "mjpeg");
                MjpegRecorder::create(&path).map(Recorder::Mjpeg).map_err(|e| e.to_string())
            }
            (None, SourceKind::Rtsp) => return, // wait for stream info
            _ => Err("Testbild wird nicht aufgenommen".into()),
        };
        match res {
            Ok(r) => {
                *self.shared.record_file.lock().unwrap() = Some(r.path().to_string_lossy().into_owned());
                self.recorder = Some((r, Instant::now(), req.split_minutes));
                self.shared.recording.store(true, Ordering::Relaxed);
                self.shared.ctx.request_repaint();
            }
            Err(e) => {
                self.shared.set_status(format!("Aufnahme nicht möglich: {e}"), false);
                *self.shared.record.lock().unwrap() = None;
            }
        }
    }

    fn maybe_split_recording(&mut self) {
        let due = match &self.recorder {
            Some((_, started, mins)) => *mins > 0 && started.elapsed() >= Duration::from_secs(*mins as u64 * 60),
            None => false,
        };
        if due {
            if let Some((rec, _, _)) = self.recorder.take() {
                let _ = rec.finish();
            }
            let req = self.shared.record.lock().unwrap().clone();
            if let Some(req) = req {
                self.open_recorder(&req);
            }
        }
    }
}

// ====================================================================== sources

fn sleep_while(shared: &Shared, total: Duration, mut keep_sleeping: impl FnMut(&Shared) -> bool) {
    let end = Instant::now() + total;
    while Instant::now() < end && !shared.stopped() && keep_sleeping(shared) {
        std::thread::sleep(Duration::from_millis(30));
    }
}

/// Split `user:pass@` out of a URL.
fn split_credentials(url: &str, user: &str, pass: &str) -> (String, String, String) {
    let (mut u, mut p) = (user.to_string(), pass.to_string());
    let mut clean = url.trim().to_string();
    if let Ok(mut parsed) = url::Url::parse(url.trim()) {
        if !parsed.username().is_empty() {
            if u.is_empty() {
                u = percent_decode(parsed.username());
                p = parsed.password().map(percent_decode).unwrap_or_default();
            }
            let _ = parsed.set_username("");
            let _ = parsed.set_password(None);
            clean = parsed.to_string();
        }
    }
    (clean, u, p)
}

pub fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

async fn rtsp_source(p: StreamParams, shared: Arc<Shared>, tx: Sender<Msg>) {
    let mut backoff = 1u64;
    loop {
        if shared.stopped() {
            return;
        }
        if !shared.wanted() {
            shared.set_status("Getrennt (bei Bedarf)", true);
            while !shared.wanted() && !shared.stopped() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            continue;
        }
        shared.set_status("Verbinde …", false);
        match rtsp_session(&p, &shared, &tx).await {
            Ok(()) => backoff = 1,
            Err(e) => {
                log::warn!("{}: {e}", p.label);
                shared.set_status(e, false);
                let end = Instant::now() + Duration::from_secs(backoff);
                while Instant::now() < end && !shared.stopped() {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                backoff = (backoff * 2).min(15);
            }
        }
    }
}

fn host_lock(host: &str) -> Arc<tokio::sync::Mutex<()>> {
    static LOCKS: std::sync::OnceLock<Mutex<std::collections::HashMap<String, Arc<tokio::sync::Mutex<()>>>>> = std::sync::OnceLock::new();
    let map = LOCKS.get_or_init(|| Mutex::new(std::collections::HashMap::new()));
    map.lock().unwrap().entry(host.to_lowercase()).or_default().clone()
}

async fn rtsp_session(p: &StreamParams, shared: &Arc<Shared>, tx: &Sender<Msg>) -> Result<(), String> {
    use futures::StreamExt;
    use retina::client::{Credentials, PlayOptions, Session, SessionOptions, SetupOptions, Transport};
    use retina::codec::{CodecItem, FrameFormat, ParametersRef, VideoParametersCodec};

    let (clean, user, pass) = split_credentials(&p.url, &p.username, &p.password);
    let url = url::Url::parse(&clean).map_err(|e| format!("Ungültige URL: {e}"))?;
    let creds = if user.is_empty() { None } else { Some(Credentials { username: user, password: pass }) };
    let opts = SessionOptions::default().creds(creds).user_agent("NapCam".to_string());
    let t = Duration::from_secs(10);
    // Many cameras drop connections that are set up at the same moment: one at a time per device.
    let host_lock = host_lock(url.host_str().unwrap_or(""));
    let setup_guard = host_lock.lock().await;
    let mut session = tokio::time::timeout(t, Session::describe(url, opts))
        .await
        .map_err(|_| "Kamera antwortet nicht (ausgeschaltet oder nicht erreichbar?)".to_string())?
        .map_err(|e| short_err(&e.to_string()))?;
    let idx = session
        .streams()
        .iter()
        .position(|s| s.media() == "video" && matches!(s.encoding_name(), "h264" | "h265" | "jpeg"))
        .ok_or_else(|| "Kein unterstützter Videostream (H.264/H.265/MJPEG)".to_string())?;
    let transport = match p.transport {
        RtspTransport::Tcp => Transport::Tcp(Default::default()),
        RtspTransport::Udp => Transport::Udp(Default::default()),
    };
    tokio::time::timeout(t, session.setup(idx, SetupOptions::default().transport(transport).frame_format(FrameFormat::SIMPLE)))
        .await
        .map_err(|_| "Zeitüberschreitung (SETUP)".to_string())?
        .map_err(|e| short_err(&e.to_string()))?;
    let playing = tokio::time::timeout(t, session.play(PlayOptions::default()))
        .await
        .map_err(|_| "Zeitüberschreitung (PLAY)".to_string())?
        .map_err(|e| short_err(&e.to_string()))?;
    let mut demuxed = playing.demuxed().map_err(|e| short_err(&e.to_string()))?;
    tokio::time::sleep(Duration::from_millis(200)).await;
    drop(setup_guard);
    shared.set_status("Verbunden, warte auf Bild …", true);

    let mut sent_info = false;
    let mut is_jpeg = false;
    let mut last_bytes = Instant::now();
    let mut byte_count: u64 = 0;
    let mut packet_errors_in_row = 0u32;
    loop {
        if shared.stopped() || !shared.wanted() {
            return Ok(());
        }
        let item = tokio::time::timeout(t, demuxed.next()).await.map_err(|_| "Keine Daten von der Kamera".to_string())?;
        let item = match item {
            None => return Err("Stream beendet".into()),
            Some(Err(e)) => {
                // Some cameras send badly split packets now and then (e.g. "FU-A has start bit
                // unset"). That loses one picture, not the connection: keep reading.
                let msg = e.to_string();
                let recoverable = !msg.contains("reading from") && !msg.contains("10054") && !msg.contains("closed")
                    && ["FU-A", "FU has", "start bit", "frag", "NAL", "nal", "RTP", "sequence", "Depacketiz"].iter().any(|k| msg.contains(k));
                packet_errors_in_row += 1;
                if recoverable && packet_errors_in_row < 200 {
                    let mut st = shared.status.lock().unwrap();
                    st.decode_errors += 1;
                    st.last_error = short_err(&msg);
                    continue;
                }
                return Err(short_err(&msg));
            }
            Some(Ok(i)) => {
                if matches!(i, CodecItem::VideoFrame(_)) {
                    packet_errors_in_row = 0;
                }
                i
            }
        };
        if let CodecItem::VideoFrame(f) = item {
            shared.touch();
            if !sent_info || f.has_new_parameters() {
                if let Some(ParametersRef::Video(v)) = demuxed.streams()[idx].parameters() {
                    let codec = match v.codec_params() {
                        VideoParametersCodec::H264 { .. } => VideoCodec::H264,
                        VideoParametersCodec::H265 { .. } => VideoCodec::H265,
                        _ => VideoCodec::Jpeg,
                    };
                    is_jpeg = codec == VideoCodec::Jpeg;
                    let (w, h) = v.pixel_dimensions();
                    // Own avcC/hvcC: retina builds it from the Annex B parameters we asked for, which
                    // players reject.
                    let sample_entry = match v.codec_params() {
                        VideoParametersCodec::H264 { sps, pps } => crate::record::sample_entry_from_params(codec, w, h, &[sps, pps]),
                        VideoParametersCodec::H265 { vps, sps, pps } => crate::record::sample_entry_from_params(codec, w, h, &[vps, sps, pps]),
                        _ => None,
                    };
                    let mut param_sets = Vec::new();
                    let nals: Vec<&[u8]> = match v.codec_params() {
                        VideoParametersCodec::H264 { sps, pps } => vec![sps, pps],
                        VideoParametersCodec::H265 { vps, sps, pps } => vec![vps, sps, pps],
                        _ => vec![],
                    };
                    for n in nals {
                        param_sets.extend_from_slice(&[0, 0, 0, 1]);
                        param_sets.extend_from_slice(n);
                    }
                    let _ = tx.send(Msg::Info(StreamInfo { codec, width: w, height: h, sample_entry, param_sets }));
                    sent_info = true;
                } else if demuxed.streams()[idx].encoding_name() == "jpeg" {
                    is_jpeg = true;
                    let _ = tx.send(Msg::Info(StreamInfo { codec: VideoCodec::Jpeg, width: 0, height: 0, sample_entry: None, param_sets: Vec::new() }));
                    sent_info = true;
                }
            }
            let key = f.is_random_access_point();
            let ts = f.timestamp().elapsed();
            let data = f.into_data();
            byte_count += data.len() as u64;
            let msg = if is_jpeg { Msg::Jpeg(data) } else { Msg::Video { data, key, ts } };
            if tx.send(msg).is_err() {
                return Ok(());
            }
            let el = last_bytes.elapsed().as_secs_f32();
            if el >= 2.0 {
                shared.status.lock().unwrap().kbps = byte_count as f32 * 8.0 / 1000.0 / el;
                shared.bytes_in.fetch_add(byte_count, Ordering::Relaxed);
                byte_count = 0;
                last_bytes = Instant::now();
                if shared.demand() != Demand::Active {
                    shared.set_status("Geparkt (verbunden)", true);
                }
            }
        }
    }
}

fn short_err(s: &str) -> String {
    let s = s.lines().next().unwrap_or(s);
    if s.contains("401") || s.to_lowercase().contains("unauthorized") {
        return "Anmeldung abgelehnt (Benutzer/Passwort prüfen)".into();
    }
    if s.contains("404") {
        return "Stream-Pfad nicht gefunden (404)".into();
    }
    if s.contains("10054") || s.to_lowercase().contains("connection reset") {
        return "Kamera hat die Verbindung getrennt (zu viele gleichzeitige Verbindungen?) – neuer Versuch …".into();
    }
    if s.to_lowercase().contains("connection refused") || s.contains("10061") {
        return "Verbindung abgelehnt (Adresse/Port prüfen)".into();
    }
    let mut t: String = s.chars().take(140).collect();
    if s.chars().count() > 140 {
        t.push('…');
    }
    t
}

/// TLS through the operating system (certificates of the system store).
pub fn tls_config() -> ureq::tls::TlsConfig {
    ureq::tls::TlsConfig::builder().provider(ureq::tls::TlsProvider::NativeTls).root_certs(ureq::tls::RootCerts::PlatformVerifier).build()
}

fn http_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .tls_config(tls_config())
        .timeout_connect(Some(Duration::from_secs(5)))
        .timeout_recv_response(Some(Duration::from_secs(10)))
        .timeout_per_read(Some(Duration::from_secs(10)))
        .http_status_as_error(false)
        .build()
        .into()
}

fn basic_auth(user: &str, pass: &str) -> Option<String> {
    use base64::Engine;
    if user.is_empty() {
        return None;
    }
    Some(format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{user}:{pass}"))))
}

fn http_get(agent: &ureq::Agent, url: &str, user: &str, pass: &str) -> Result<ureq::http::Response<ureq::Body>, String> {
    let mut req = agent.get(url);
    if let Some(a) = basic_auth(user, pass) {
        req = req.header("Authorization", a);
    }
    let resp = req.call().map_err(|e| short_err(&e.to_string()))?;
    let code = resp.status().as_u16();
    if code == 401 {
        return Err("Anmeldung abgelehnt (Benutzer/Passwort prüfen)".into());
    }
    if code >= 400 {
        return Err(format!("HTTP-Fehler {code}"));
    }
    Ok(resp)
}

fn mjpeg_source(p: StreamParams, shared: Arc<Shared>, tx: Sender<Msg>) {
    let agent = http_agent();
    let (url, user, pass) = split_credentials(&p.url, &p.username, &p.password);
    let mut backoff = 1u64;
    while !shared.stopped() {
        if !shared.wanted() {
            shared.set_status("Getrennt (bei Bedarf)", true);
            sleep_while(&shared, Duration::from_secs(3600), |s| !s.wanted());
            continue;
        }
        shared.set_status("Verbinde …", false);
        let result = (|| -> Result<(), String> {
            let mut resp = http_get(&agent, &url, &user, &pass)?;
            let mut reader = resp.body_mut().with_config().limit(u64::MAX).reader();
            let mut buf: Vec<u8> = Vec::with_capacity(1 << 20);
            let mut chunk = vec![0u8; 64 * 1024];
            shared.set_status("Verbunden, warte auf Bild …", true);
            loop {
                if shared.stopped() || !shared.wanted() {
                    return Ok(());
                }
                let n = reader.read(&mut chunk).map_err(|e| short_err(&e.to_string()))?;
                if n == 0 {
                    return Err("Stream beendet".into());
                }
                shared.touch();
                buf.extend_from_slice(&chunk[..n]);
                // Extract complete JPEGs (SOI .. EOI).
                loop {
                    let Some(s) = find2(&buf, 0, 0xFF, 0xD8) else {
                        let keep = buf.len().min(1);
                        buf.drain(..buf.len() - keep);
                        break;
                    };
                    let Some(e) = find2(&buf, s + 2, 0xFF, 0xD9) else {
                        if s > 0 {
                            buf.drain(..s);
                        }
                        if buf.len() > 32 << 20 {
                            buf.clear();
                        }
                        break;
                    };
                    let jpeg = buf[s..e + 2].to_vec();
                    buf.drain(..e + 2);
                    if tx.send(Msg::Jpeg(jpeg)).is_err() {
                        return Ok(());
                    }
                }
            }
        })();
        match result {
            Ok(()) => backoff = 1,
            Err(e) => {
                shared.set_status(e, false);
                sleep_while(&shared, Duration::from_secs(backoff), |_| true);
                backoff = (backoff * 2).min(15);
            }
        }
    }
}

fn find2(b: &[u8], from: usize, x: u8, y: u8) -> Option<usize> {
    if b.len() < 2 {
        return None;
    }
    (from..b.len() - 1).find(|&i| b[i] == x && b[i + 1] == y)
}

fn snapshot_source(p: StreamParams, shared: Arc<Shared>, tx: Sender<Msg>) {
    let agent = http_agent();
    let (url, user, pass) = split_credentials(&p.url, &p.username, &p.password);
    let interval = Duration::from_millis(p.snapshot_interval_ms.clamp(50, 60_000));
    let parked_interval = Duration::from_secs(15);
    let mut last_fetch: Option<Instant> = None;
    let mut last_demand = Demand::Off;
    while !shared.stopped() {
        let d = shared.demand();
        let due = match last_fetch {
            None => true,
            Some(t) => {
                let iv = if d == Demand::Active { interval } else { parked_interval };
                t.elapsed() >= iv || (d == Demand::Active && last_demand != Demand::Active)
            }
        };
        last_demand = d;
        if d != Demand::Off && due {
            last_fetch = Some(Instant::now());
            let r = http_get(&agent, &url, &user, &pass)
                .and_then(|mut resp| resp.body_mut().with_config().limit(32 << 20).read_to_vec().map_err(|e| e.to_string()));
            match r {
                Ok(bytes) => {
                    shared.touch();
                    if tx.send(Msg::Jpeg(bytes)).is_err() {
                        return;
                    }
                }
                Err(e) => shared.set_status(e, false),
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

// ---------------------------------------------------------------- stream via ffmpeg

/// Width and height of the first video stream in the text ffmpeg prints for `-i <url>`.
pub fn parse_video_dims(text: &str) -> Option<(u32, u32)> {
    for line in text.lines() {
        let Some(i) = line.find("Video:") else { continue };
        for tok in line[i..].split(|c: char| c == ',' || c == ' ' || c == '[' || c == ']') {
            if let Some((a, b)) = tok.split_once('x') {
                if let (Ok(w), Ok(h)) = (a.parse::<u32>(), b.parse::<u32>()) {
                    if w >= 16 && h >= 16 && w <= 16384 && h <= 16384 {
                        return Some((w, h));
                    }
                }
            }
        }
    }
    None
}

fn ffmpeg_command(exe: &std::path::Path) -> std::process::Command {
    let mut cmd = std::process::Command::new(exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd
}

/// Ask ffmpeg for the picture size of the stream (it prints it and stops).
fn probe_stream_size(exe: &std::path::Path, url: &str, shared: &Shared) -> Result<(u32, u32), String> {
    let mut child = ffmpeg_command(exe)
        .args(["-hide_banner", "-nostdin", "-i", url])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("ffmpeg nicht startbar ({e})"))?;
    let mut stderr = child.stderr.take().ok_or("ffmpeg stderr")?;
    let (tx, rx) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        let mut text = String::new();
        let mut buf = [0u8; 4096];
        while let Ok(n) = stderr.read(&mut buf) {
            if n == 0 {
                break;
            }
            text.push_str(&String::from_utf8_lossy(&buf[..n]));
            if tx.send(text.clone()).is_err() || text.len() > 200_000 {
                break;
            }
        }
    });
    let deadline = Instant::now() + Duration::from_secs(25);
    let mut last = String::new();
    loop {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(t) => {
                if let Some(d) = parse_video_dims(&t) {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Ok(d);
                }
                last = t;
            }
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
        if shared.stopped() || Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(if shared.stopped() { "Gestoppt".into() } else { "Stream antwortet nicht".into() });
        }
    }
    let _ = child.wait();
    let tail: String = last.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").chars().take(120).collect();
    Err(format!("Stream nicht lesbar: {tail}"))
}

/// A stream that ffmpeg decodes (HLS, RTMP, ...). ffmpeg only runs while the picture is
/// shown (visible = Active); parked streams are disconnected and start again when shown.
fn ffmpeg_stream_source(p: StreamParams, shared: Arc<Shared>, tx: Sender<Msg>) {
    let mut backoff = 1u64;
    let mut last_size: Option<(u32, u32)> = None;
    while !shared.stopped() {
        if shared.demand() != Demand::Active {
            shared.set_status("Geparkt (bei Bedarf verbunden)", true);
            sleep_while(&shared, Duration::from_secs(3600), |s| s.demand() != Demand::Active);
            continue;
        }
        let result = (|| -> Result<(), String> {
            let exe = ffmpeg_exe(&p.ffmpeg_path).ok_or_else(|| "ffmpeg nicht gefunden (Einstellungen > Ansicht)".to_string())?;
            let (user, pass) = (p.username.clone(), p.password.clone());
            let mut url = p.url.trim().to_string();
            // user/password fields go into the address (http, rtmp, rtsp ...)
            if !user.is_empty() && !url.contains('@') {
                if let Some(i) = url.find("://") {
                    url = format!("{}://{}:{}@{}", &url[..i], user, pass, &url[i + 3..]);
                }
            }
            shared.set_status("Verbinde …", false);
            let (w, h) = match last_size {
                Some(d) => d,
                None => probe_stream_size(&exe, &url, &shared)?,
            };
            last_size = Some((w, h));
            // Output size: at most 1280 wide (640 for the small stream), even numbers, same shape.
            let max_w: u32 = if p.test_hires { 960 } else { 640 };
            let ow = w.min(max_w) & !1;
            let oh = ((h as u64 * ow as u64 / w.max(1) as u64) as u32).max(2) & !1;
            let mut cmd = ffmpeg_command(&exe);
            cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
            if p.ffmpeg_hwaccel {
                cmd.args(["-hwaccel", "auto"]);
            }
            cmd.args(["-i", &url, "-an", "-sn", "-vf", &format!("fps=15,scale={ow}:{oh}"), "-pix_fmt", "rgba", "-f", "rawvideo", "pipe:1"]);
            cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null());
            let mut child = cmd.spawn().map_err(|e| format!("ffmpeg nicht startbar ({e})"))?;
            let mut stdout = child.stdout.take().ok_or("ffmpeg stdout")?;
            let _ = tx.send(Msg::Info(StreamInfo { codec: VideoCodec::Jpeg, width: ow, height: oh, sample_entry: None, param_sets: Vec::new() }));
            {
                let mut s = shared.status.lock().unwrap();
                s.codec = "Stream (ffmpeg)".into();
            }
            // Reader thread: always reads, keeps only the newest pictures (no growing delay).
            let (ftx, frx) = mpsc::sync_channel::<Vec<u8>>(2);
            let frame_len = ow as usize * oh as usize * 4;
            std::thread::spawn(move || loop {
                let mut buf = vec![0u8; frame_len];
                if stdout.read_exact(&mut buf).is_err() {
                    break;
                }
                let _ = ftx.try_send(buf);
            });
            let mut last_frame = Instant::now();
            let mut got_any = false;
            let outcome = loop {
                if shared.stopped() || shared.demand() != Demand::Active {
                    break Ok(());
                }
                match frx.recv_timeout(Duration::from_millis(300)) {
                    Ok(buf) => {
                        got_any = true;
                        last_frame = Instant::now();
                        shared.touch();
                        let img = rgba_image(ow as usize, oh as usize, |b| b.copy_from_slice(&buf));
                        if tx.send(Msg::Image(img)).is_err() {
                            break Ok(());
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {
                        if last_frame.elapsed() > Duration::from_secs(if got_any { 12 } else { 30 }) {
                            break Err("Keine Daten vom Stream".to_string());
                        }
                    }
                    // A clip (e.g. a 10 s video) ended normally: start it again.
                    Err(RecvTimeoutError::Disconnected) if got_any => break Ok(()),
                    Err(RecvTimeoutError::Disconnected) => break Err("Stream nicht lesbar".to_string()),
                }
            };
            let _ = child.kill();
            let _ = child.wait();
            if outcome.is_err() && !got_any {
                last_size = None; // maybe the stream changed: measure again
            }
            outcome
        })();
        match result {
            Ok(()) => {
                backoff = 1;
                // ended (clip or dropped connection): a short pause, then again
                sleep_while(&shared, Duration::from_millis(300), |_| true);
            }
            Err(e) => {
                shared.set_status(e, false);
                sleep_while(&shared, Duration::from_secs(backoff), |_| true);
                backoff = (backoff * 2).min(20);
            }
        }
    }
}

/// Built-in moving test picture.
fn test_source(p: StreamParams, shared: Arc<Shared>, tx: Sender<Msg>) {
    let (w, h) = if p.test_hires { (1280usize, 720usize) } else { (640usize, 360usize) };
    let _ = tx.send(Msg::Info(StreamInfo { codec: VideoCodec::Jpeg, width: w as u32, height: h as u32, sample_entry: None, param_sets: Vec::new() }));
    let start = Instant::now();
    let mut first = true;
    {
        let mut s = shared.status.lock().unwrap();
        s.codec = "Testbild".into();
    }
    while !shared.stopped() {
        shared.touch();
        if shared.demand() == Demand::Active || first {
            first = false;
            let t = start.elapsed().as_secs_f32();
            let img = test_picture(w, h, p.test_seed, t);
            if tx.send(Msg::Image(img)).is_err() {
                return;
            }
            std::thread::sleep(Duration::from_millis(80));
        } else {
            std::thread::sleep(Duration::from_millis(30));
        }
    }
}

fn hue(seed: u32) -> [f32; 3] {
    let palettes = [
        [0.20, 0.35, 0.55],
        [0.20, 0.45, 0.30],
        [0.45, 0.35, 0.25],
        [0.35, 0.30, 0.50],
        [0.25, 0.42, 0.48],
        [0.50, 0.30, 0.32],
        [0.30, 0.40, 0.25],
        [0.40, 0.40, 0.45],
        [0.28, 0.30, 0.42],
    ];
    palettes[(seed as usize) % palettes.len()]
}

pub fn test_picture(w: usize, h: usize, seed: u32, t: f32) -> ColorImage {
    let base = hue(seed);
    let mut pixels = Vec::with_capacity(w * h);
    let horizon = h as f32 * 0.58;
    // Moving "visitor" box.
    let bx = ((t * 0.12 + seed as f32 * 0.37).sin() * 0.5 + 0.5) * (w as f32 * 0.8) + w as f32 * 0.05;
    let bw = w as f32 * 0.06;
    let by0 = horizon - h as f32 * 0.22;
    let by1 = horizon + h as f32 * 0.12;
    let sun_x = w as f32 * (0.75 + 0.03 * seed as f32 % 0.2);
    let sun_y = h as f32 * 0.2;
    let sun_r = h as f32 * 0.07;
    let grid = if w > 900 { 24.0 } else { 48.0 } * (w as f32 / 640.0);
    for y in 0..h {
        let fy = y as f32;
        for x in 0..w {
            let fx = x as f32;
            let mut c = if fy < horizon {
                let k = fy / horizon;
                [base[0] * (0.6 + 0.6 * k) + 0.25, base[1] * (0.6 + 0.6 * k) + 0.30, base[2] * (0.7 + 0.5 * k) + 0.35]
            } else {
                let k = (fy - horizon) / (h as f32 - horizon);
                let checker = (((fx / grid).floor() + ((fy - horizon) / grid * 0.6).floor()) as i32 & 1) as f32;
                let v = 0.55 - 0.3 * k + 0.05 * checker;
                [base[0] * v + 0.05, base[1] * v + 0.05, base[2] * v + 0.04]
            };
            let dx = fx - sun_x;
            let dy = fy - sun_y;
            if dx * dx + dy * dy < sun_r * sun_r {
                c = [1.0, 0.92, 0.65];
            }
            // Building block left.
            if fx > w as f32 * 0.08 && fx < w as f32 * 0.32 && fy > horizon - h as f32 * 0.30 && fy < horizon + 2.0 {
                let win = ((fx / (w as f32 * 0.03)) as i32 % 3 == 1) && ((fy / (h as f32 * 0.05)) as i32 % 3 == 1);
                c = if win { [0.95, 0.85, 0.5] } else { [0.35 * base[0] + 0.2, 0.30 * base[1] + 0.18, 0.3 * base[2] + 0.17] };
            }
            if fx > bx && fx < bx + bw && fy > by0 && fy < by1 {
                c = [0.85, 0.35, 0.25];
            }
            pixels.push(Color32::from_rgb((c[0].clamp(0.0, 1.0) * 255.0) as u8, (c[1].clamp(0.0, 1.0) * 255.0) as u8, (c[2].clamp(0.0, 1.0) * 255.0) as u8));
        }
    }
    ColorImage::new([w, h], pixels)
}

#[cfg(test)]
mod tests {
    #[test]
    fn video_dims() {
        let t = "Input #0, hls, from 'x.m3u8':\n  Stream #0:0: Video: h264 (High) ([27][0][0][0] / 0x001B), yuv420p(tv, bt709, progressive), 1280x720 [SAR 1:1 DAR 16:9], 30 fps, 30 tbr\n  Stream #0:1: Audio: aac, 44100 Hz";
        assert_eq!(super::parse_video_dims(t), Some((1280, 720)));
        assert_eq!(super::parse_video_dims("Stream #0:0: Video: mjpeg, yuvj420p, 640x480, 25 fps"), Some((640, 480)));
        assert_eq!(super::parse_video_dims("no video here 0x001B"), None);
    }
}
