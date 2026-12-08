//! Configuration: cameras, view, recording, MQTT.
//! Stored as `napcam.xml` next to the program (or in %APPDATA%\NapCam when that folder is
//! not writable). Passwords are encrypted for the Windows user (DPAPI) – a hash is not
//! possible because the cameras need the real password.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const MAX_CAMERAS: usize = 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SourceKind {
    /// Decide from the URL (rtsp:// > RTSP, http with "snap"/".jpg" > snapshot, else MJPEG).
    #[default]
    Auto,
    Rtsp,
    Mjpeg,
    Snapshot,
    /// Any stream ffmpeg can read (HLS .m3u8, RTMP, DASH, ...): ffmpeg decodes it.
    Stream,
    /// Built-in moving test picture (no camera needed).
    Test,
}

impl SourceKind {
    pub const ALL: [SourceKind; 6] = [
        SourceKind::Auto,
        SourceKind::Rtsp,
        SourceKind::Mjpeg,
        SourceKind::Snapshot,
        SourceKind::Stream,
        SourceKind::Test,
    ];
    pub fn label(self) -> &'static str {
        match self {
            SourceKind::Auto => "Automatisch",
            SourceKind::Rtsp => "RTSP (H.264/H.265/MJPEG)",
            SourceKind::Mjpeg => "HTTP MJPEG-Stream",
            SourceKind::Snapshot => "HTTP JPEG-Einzelbilder",
            SourceKind::Stream => "Strom über ffmpeg (HLS, RTMP …)",
            SourceKind::Test => "Testbild",
        }
    }
    /// Resolve `Auto` against a URL.
    pub fn resolve(self, url: &str) -> SourceKind {
        if self != SourceKind::Auto {
            return self;
        }
        let u = url.trim().to_ascii_lowercase();
        if u.starts_with("rtsp://") || u.starts_with("rtsps://") {
            SourceKind::Rtsp
        } else if u.starts_with("test:") {
            SourceKind::Test
        } else if u.contains(".m3u8") || u.contains(".mpd") || u.starts_with("rtmp://") || u.starts_with("rtmps://") || u.starts_with("srt://") {
            SourceKind::Stream
        } else if u.contains("snap") || u.ends_with(".jpg") || u.ends_with(".jpeg") || u.contains("picture") {
            SourceKind::Snapshot
        } else {
            SourceKind::Mjpeg
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum RtspTransport {
    #[default]
    Tcp,
    Udp,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CameraConfig {
    pub name: String,
    /// Short id used by MQTT / Home Assistant (e.g. "haustuer").
    pub id: String,
    pub enabled: bool,
    pub kind: SourceKind,
    /// Main / high resolution stream (used in single view and for recording).
    pub hires_url: String,
    /// Optional sub / low resolution stream (used in the multiview).
    pub lores_url: String,
    pub username: String,
    pub password: String,
    pub transport: RtspTransport,
    /// Keep the high-res stream connected in the background (instant full view).
    pub keep_hires_connected: bool,
    /// Snapshot polling interval in milliseconds (JPEG single images).
    pub snapshot_interval_ms: u64,
    /// Rotate picture by 180° (ceiling mounts).
    pub rotate_180: bool,
    /// Address of the camera's own web page (empty: derived from the stream address).
    pub web_url: String,
    /// Picture fit for this camera: "" = as in the settings, else "fit", "fill" or "stretch".
    pub fit: String,
}

impl Default for CameraConfig {
    fn default() -> Self {
        Self {
            name: "Kamera".into(),
            id: "kamera".into(),
            enabled: true,
            kind: SourceKind::Auto,
            hires_url: String::new(),
            lores_url: String::new(),
            username: String::new(),
            password: String::new(),
            transport: RtspTransport::Tcp,
            keep_hires_connected: true,
            snapshot_interval_ms: 500,
            rotate_180: false,
            web_url: String::new(),
            fit: String::new(),
        }
    }
}

impl CameraConfig {
    pub fn has_separate_lores(&self) -> bool {
        !self.lores_url.trim().is_empty() && self.lores_url.trim() != self.hires_url.trim()
    }

    /// Picture fit of this camera (its own setting or `default`).
    pub fn fit_or(&self, default: FitMode) -> FitMode {
        match self.fit.as_str() {
            "fit" => FitMode::Fit,
            "fill" => FitMode::Fill,
            "stretch" => FitMode::Stretch,
            _ => default,
        }
    }

    /// The camera's web page: the configured one, or http://<host>/ of the stream address.
    pub fn web_page(&self) -> Option<String> {
        if !self.web_url.trim().is_empty() {
            let w = self.web_url.trim();
            return Some(if w.contains("://") { w.to_string() } else { format!("http://{w}") });
        }
        let u = url::Url::parse(self.hires_url.trim()).ok()?;
        let host = u.host_str()?;
        if self.kind == SourceKind::Test || host.is_empty() {
            return None;
        }
        Some(format!("http://{host}/"))
    }

    /// Move `user:password@` out of the addresses into the user/password fields, so the
    /// password is stored encrypted and not as plain text inside the address.
    pub fn normalize_credentials(&mut self) {
        for which in 0..2 {
            let url = if which == 0 { &mut self.hires_url } else { &mut self.lores_url };
            let Ok(mut u) = url::Url::parse(url.trim()) else { continue };
            if u.username().is_empty() {
                continue;
            }
            let user = crate::stream::percent_decode(u.username());
            let pass = u.password().map(crate::stream::percent_decode).unwrap_or_default();
            if self.username.is_empty() || self.username == user {
                self.username = user;
                if !pass.is_empty() {
                    self.password = pass;
                }
                let _ = u.set_username("");
                let _ = u.set_password(None);
                *url = u.to_string();
            }
        }
    }
}

/// How a picture is put into its tile.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum FitMode {
    /// Whole picture, black bars where the shape differs.
    #[default]
    Fit,
    /// Fill the tile, edges cut off.
    Fill,
    /// Fill the tile, picture stretched.
    Stretch,
}

impl FitMode {
    pub const ALL: [FitMode; 3] = [FitMode::Fit, FitMode::Fill, FitMode::Stretch];
    pub fn label(self) -> &'static str {
        match self {
            FitMode::Fit => "Ganzes Bild (schwarze Ränder)",
            FitMode::Fill => "Kachel füllen (Rand abschneiden)",
            FitMode::Stretch => "Kachel füllen (Bild strecken)",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum DecoderChoice {
    /// H.264 built in, H.265 via ffmpeg.
    #[default]
    Auto,
    /// Everything via ffmpeg (can use the graphics card).
    Ffmpeg,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ViewConfig {
    /// Layout id: "auto", a built-in one (see layout.rs) or one of `own_layouts`.
    pub layout: String,
    pub own_layouts: Vec<crate::layout::LayoutDef>,
    /// Camera ids in the order of the multiview tiles.
    pub order: Vec<String>,
    pub fit_grid: FitMode,
    pub fit_single: FitMode,
    /// Cameras that have been offline for a while move to the end; working ones move up.
    pub sink_offline: bool,
    /// ... after this many minutes without a picture.
    pub offline_minutes: u32,
    /// Show resolution / frame rate on the pictures.
    pub show_info: bool,
    /// Tour: seconds per camera.
    pub tour_seconds: u32,
    /// Home Assistant buttons below the picture (instead of on its lower edge).
    pub ha_buttons_below: bool,
    /// Paging arrows at the left/right edge of the full view.
    pub nav_arrows: bool,
    /// Language code ("de", "en", or a file name in the lang folder).
    pub language: String,
    pub show_toolbar: bool,
    pub show_statusbar: bool,
    pub show_names: bool,
    pub show_clock: bool,
    pub close_to_tray: bool,
    pub start_in_tray: bool,
    pub always_on_top: bool,
    /// Keep background streams connected while the window is in the tray.
    pub keep_connected_in_tray: bool,
    /// Gap between tiles in points.
    pub tile_gap: f32,
    pub decoder: DecoderChoice,
    pub ffmpeg_path: String,
    pub ffmpeg_hwaccel: bool,
}

impl Default for ViewConfig {
    fn default() -> Self {
        Self {
            layout: crate::layout::AUTO.into(),
            own_layouts: Vec::new(),
            order: Vec::new(),
            fit_grid: FitMode::Fit,
            fit_single: FitMode::Fit,
            sink_offline: false,
            offline_minutes: 10,
            show_info: false,
            tour_seconds: 10,
            ha_buttons_below: false,
            nav_arrows: true,
            language: "de".into(),
            show_toolbar: false,
            show_statusbar: false,
            show_names: true,
            show_clock: true,
            close_to_tray: true,
            start_in_tray: false,
            always_on_top: false,
            keep_connected_in_tray: true,
            tile_gap: 2.0,
            decoder: DecoderChoice::Auto,
            ffmpeg_path: "ffmpeg".into(),
            ffmpeg_hwaccel: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecordConfig {
    pub folder: String,
    /// Start a new file after this many minutes.
    pub split_minutes: u32,
}

impl Default for RecordConfig {
    fn default() -> Self {
        let folder = dirs::video_dir()
            .unwrap_or_else(|| dirs::home_dir().unwrap_or_else(|| PathBuf::from(".")))
            .join("NapCam");
        Self { folder: folder.to_string_lossy().into_owned(), split_minutes: 30 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MqttConfig {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: String,
    pub client_id: String,
    pub base_topic: String,
    /// Publish Home Assistant MQTT discovery entities (one button per camera).
    pub ha_discovery: bool,
    pub discovery_prefix: String,
    /// After a doorbell event, return to the multiview (and to the tray if it was hidden) after N seconds. 0 = stay.
    pub return_after_s: u32,
}

impl Default for MqttConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            host: "homeassistant.local".into(),
            port: 1883,
            username: String::new(),
            password: String::new(),
            client_id: "napcam".into(),
            base_topic: "napcam".into(),
            ha_discovery: true,
            discovery_prefix: "homeassistant".into(),
            return_after_s: 0,
        }
    }
}

/// Optional passwords (stored as salted hashes – these are never needed in plain text).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SecurityConfig {
    /// Password for viewing the cameras at all (empty: none).
    pub view_password: String,
    /// Password for the settings (empty: none).
    pub settings_password: String,
    /// Ask again when the window comes back from the tray.
    pub lock_on_restore: bool,
    /// A doorbell event from Home Assistant shows the camera even while locked.
    pub doorbell_bypasses_lock: bool,
}

impl Default for SecurityConfig {
    fn default() -> Self {
        Self { view_password: String::new(), settings_password: String::new(), lock_on_restore: true, doorbell_bypasses_lock: true }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct WindowState {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub x: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub y: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub w: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub h: Option<f32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub cameras: Vec<CameraConfig>,
    pub view: ViewConfig,
    pub record: RecordConfig,
    pub mqtt: MqttConfig,
    pub security: SecurityConfig,
    pub window: WindowState,
}

impl Default for Config {
    fn default() -> Self {
        Self::demo()
    }
}

impl Config {
    /// First-run configuration: four test pictures that can be replaced by real cameras.
    pub fn demo() -> Self {
        let cam = |name: &str, id: &str| CameraConfig {
            name: name.into(),
            id: id.into(),
            kind: SourceKind::Test,
            hires_url: format!("test:{id}"),
            ..CameraConfig::default()
        };
        Self {
            cameras: vec![
                cam("Haustür", "haustuer"),
                cam("Garten", "garten"),
                cam("Garage", "garage"),
                cam("Einfahrt", "einfahrt"),
            ],
            view: ViewConfig::default(),
            record: RecordConfig::default(),
            mqtt: MqttConfig::default(),
            security: SecurityConfig::default(),
            window: WindowState::default(),
        }
    }

    /// Stable partition: entries for which `offline` is true go to the end.
    pub fn stable_sink(order: Vec<usize>, offline: impl Fn(usize) -> bool) -> Vec<usize> {
        let (off, on): (Vec<usize>, Vec<usize>) = order.into_iter().partition(|i| offline(*i));
        on.into_iter().chain(off).collect()
    }

    /// Enabled cameras in multiview order (indices into the enabled list).
    pub fn ordered(&self, ids: &[String]) -> Vec<usize> {
        let mut out: Vec<usize> = Vec::new();
        for o in &self.view.order {
            if let Some(i) = ids.iter().position(|id| id == o) {
                if !out.contains(&i) {
                    out.push(i);
                }
            }
        }
        for i in 0..ids.len() {
            if !out.contains(&i) {
                out.push(i);
            }
        }
        out
    }

    /// `napcam.xml` next to the program; %APPDATA%\NapCam\napcam.xml if that folder
    /// can't be written.
    pub fn path() -> PathBuf {
        if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.to_path_buf())) {
            let probe = dir.join(".napcam-write-test");
            if std::fs::write(&probe, b"x").is_ok() {
                let _ = std::fs::remove_file(&probe);
                return dir.join("napcam.xml");
            }
        }
        Self::user_dir().join("napcam.xml")
    }

    fn user_dir() -> PathBuf {
        dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("NapCam")
    }

    /// Settings folder of versions before the rename (CamView).
    fn legacy_user_dir() -> PathBuf {
        dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("CamView")
    }

    /// Load the config. Returns (config, existed).
    pub fn load() -> (Self, bool) {
        let path = Self::path();
        let mut candidates = vec![path.clone(), Self::user_dir().join("napcam.xml")];
        // Before the rename the program was called "CamView": take over its settings once.
        if let Some(dir) = path.parent() {
            candidates.push(dir.join("camview.xml"));
        }
        candidates.push(Self::legacy_user_dir().join("camview.xml"));
        candidates.dedup();
        for p in &candidates {
            if let Ok(text) = std::fs::read_to_string(p) {
                match Self::from_xml(&text) {
                    Ok(mut c) => {
                        c.after_load();
                        if p != &path {
                            let _ = c.save();
                        }
                        return (c, true);
                    }
                    Err(e) => {
                        log::error!("config parse error: {e}");
                        let _ = std::fs::copy(p, p.with_extension("xml.kaputt"));
                    }
                }
            }
        }
        // Earlier versions: TOML in %APPDATA%\CamView.
        let old = Self::legacy_user_dir().join("config.toml");
        if let Ok(text) = std::fs::read_to_string(&old) {
            if let Ok(mut c) = toml::from_str::<Config>(&text) {
                c.after_load();
                if c.save().is_ok() {
                    let _ = std::fs::rename(&old, old.with_extension("toml.uebernommen"));
                }
                return (c, true);
            }
        }
        (Self::demo(), false)
    }

    fn after_load(&mut self) {
        self.cameras.truncate(MAX_CAMERAS);
        for c in &mut self.cameras {
            c.password = crate::secret::reveal(&c.password);
            c.normalize_credentials();
        }
        self.mqtt.password = crate::secret::reveal(&self.mqtt.password);
    }

    pub fn from_xml(text: &str) -> Result<Self, String> {
        quick_xml::de::from_str::<Config>(text).map_err(|e| e.to_string())
    }

    pub fn to_xml(&self) -> Result<String, String> {
        let mut c = self.clone();
        for cam in &mut c.cameras {
            cam.normalize_credentials();
            cam.password = crate::secret::protect(&cam.password);
        }
        c.mqtt.password = crate::secret::protect(&c.mqtt.password);
        let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!-- NapCam settings. Passwords are encrypted for this Windows user (dpapi:...). A password\n     may also be written here as plain text; it is encrypted on the next save. -->\n");
        let mut ser = quick_xml::se::Serializer::with_root(&mut out, Some("napcam")).map_err(|e| e.to_string())?;
        ser.indent(' ', 2);
        c.serialize(ser).map_err(|e| e.to_string())?;
        out.push('\n');
        Ok(out)
    }

    pub fn save(&self) -> Result<(), String> {
        let path = Self::path();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let text = self.to_xml()?;
        let tmp = path.with_extension("xml.tmp");
        std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
    }
}

/// The usual sub stream of a camera, derived from its main stream address
/// (Hikvision and compatible: /Streaming/Channels/101 > 102, /h264/ch1/main > sub,
/// Dahua and compatible: subtype=0 > 1, many others: stream1 > stream2, /main > /sub).
pub fn suggest_substream(url: &str) -> Option<String> {
    let u = url.trim();
    if u.is_empty() {
        return None;
    }
    let lower = u.to_lowercase();
    let replace_at = |pat: &str, with: &str| -> Option<String> {
        let i = lower.rfind(pat)?;
        Some(format!("{}{}{}", &u[..i], with, &u[i + pat.len()..]))
    };
    // /Streaming/Channels/<n>01  >  <n>02
    if let Some(i) = lower.find("/streaming/channels/") {
        let start = i + "/streaming/channels/".len();
        let digits: String = u[start..].chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.len() >= 3 && digits.ends_with("01") {
            let sub = format!("{}02", &digits[..digits.len() - 2]);
            return Some(format!("{}{}{}", &u[..start], sub, &u[start + digits.len()..]));
        }
        return None;
    }
    if lower.contains("subtype=0") {
        return replace_at("subtype=0", "subtype=1");
    }
    for (a, b) in [("/main", "/sub"), ("stream1", "stream2"), ("_main", "_sub"), ("mainstream", "substream"), ("/ch0_0", "/ch0_1"), ("/live0", "/live1"), ("/av0_0", "/av0_1")] {
        if lower.contains(a) {
            return replace_at(a, b);
        }
    }
    None
}

/// Make an MQTT-friendly id from a name.
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    for ch in name.to_lowercase().chars() {
        match ch {
            'ä' => out.push_str("ae"),
            'ö' => out.push_str("oe"),
            'ü' => out.push_str("ue"),
            'ß' => out.push_str("ss"),
            c if c.is_ascii_alphanumeric() => out.push(c),
            _ => {
                if !out.ends_with('_') && !out.is_empty() {
                    out.push('_')
                }
            }
        }
    }
    out.trim_end_matches('_').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn substream() {
        assert_eq!(
            suggest_substream("rtsp://u:p@192.168.1.20:554/Streaming/Channels/101").as_deref(),
            Some("rtsp://u:p@192.168.1.20:554/Streaming/Channels/102")
        );
        assert_eq!(suggest_substream("rtsp://x/Streaming/Channels/201?transportmode=unicast").as_deref(), Some("rtsp://x/Streaming/Channels/202?transportmode=unicast"));
        assert_eq!(suggest_substream("rtsp://x/Streaming/Channels/102"), None);
        assert_eq!(suggest_substream("rtsp://x/cam/realmonitor?channel=1&subtype=0").as_deref(), Some("rtsp://x/cam/realmonitor?channel=1&subtype=1"));
        assert_eq!(suggest_substream("rtsp://x:554/stream1").as_deref(), Some("rtsp://x:554/stream2"));
    }
}

#[cfg(test)]
mod xml_tests {
    use super::*;
    #[test]
    fn kinds() {
        assert_eq!(SourceKind::Auto.resolve("https://x.example/live/playlist.m3u8"), SourceKind::Stream);
        assert_eq!(SourceKind::Auto.resolve("rtmp://x.example/live/cam"), SourceKind::Stream);
        assert_eq!(SourceKind::Auto.resolve("https://x.example/a.jpg"), SourceKind::Snapshot);
        assert_eq!(SourceKind::Auto.resolve("rtsp://x.example/1"), SourceKind::Rtsp);
    }

    #[test]
    fn sink() {
        assert_eq!(Config::stable_sink(vec![0, 1, 2, 3, 4], |i| i == 0 || i == 3), vec![1, 2, 4, 0, 3]);
        assert_eq!(Config::stable_sink(vec![2, 0, 1], |_| false), vec![2, 0, 1]);
    }
    #[test]
    fn xml_roundtrip() {
        let mut c = Config::demo();
        c.cameras[0].hires_url = "rtsp://view:geheim@192.168.1.20:554/Streaming/Channels/101".into();
        c.cameras[1].password = "p<&>\"x".into();
        c.view.order = vec!["garage".into(), "garten".into()];
        c.view.own_layouts.push(crate::layout::LayoutDef::default());
        c.view.own_layouts[0].big.push(crate::layout::Cell::new(0, 0, 2, 2));
        c.window.w = Some(800.0);
        let xml = c.to_xml().unwrap();
        assert!(!xml.contains("geheim"), "{xml}");
        let mut back = Config::from_xml(&xml).unwrap();
        back.after_load();
        assert_eq!(back.cameras[0].password, "geheim");
        assert_eq!(back.cameras[0].username, "view");
        assert_eq!(back.cameras[0].hires_url, "rtsp://192.168.1.20:554/Streaming/Channels/101");
        assert_eq!(back.cameras[1].password, "p<&>\"x");
        assert_eq!(back.view.order, c.view.order);
        assert_eq!(back.view.own_layouts, c.view.own_layouts);
        assert_eq!(back.window.w, Some(800.0));
        assert_eq!(back.window.x, None);
        assert_eq!(back.cameras.len(), 4);
        assert_eq!(back.cameras[2].lores_url, "");
        // plain text password typed into the file
        let edited = xml.replacen(&format!("<password>{}</password>", crate::secret::protect("")), "<password>klar</password>", 1);
        let _ = edited;
    }

    #[test]
    fn reads_settings_of_camview_versions() {
        // Settings files written before the rename have the root element <camview>.
        let old = "<?xml version=\"1.0\"?>
<camview><cameras><name>Tor</name><id>tor</id><hires_url>rtsp://192.168.1.10/live</hires_url></cameras></camview>";
        let c = Config::from_xml(old).expect("old settings");
        assert_eq!(c.cameras.len(), 1);
        assert_eq!(c.cameras[0].name, "Tor");
    }
}
