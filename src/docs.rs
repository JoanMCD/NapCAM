//! Documentation in the program folder (written on start when missing or outdated),
//! licence list for the About box, Home Assistant examples.

use std::path::PathBuf;

const HELP_DE: &str = include_str!("../docs/NapCam-Hilfe.html");
const HELP_EN: &str = include_str!("../docs/NapCam-Help.html");
const LICENSES_TXT: &str = include_str!("../docs/LIZENZEN.txt");

/// Components and their licences (About box).
pub const LICENSES: &[(&str, &str)] = &[
    ("egui / eframe (UI)", "MIT / Apache-2.0"),
    ("winit, glutin, glow (window, OpenGL)", "Apache-2.0 / MIT"),
    ("OpenH264 (Cisco, loaded at run time, not included)", "BSD-2-Clause"),
    ("openh264-rs (loader)", "BSD-2-Clause"),
    ("retina (RTSP)", "MIT / Apache-2.0"),
    ("tokio, futures, bytes", "MIT"),
    ("rumqttc (MQTT)", "Apache-2.0"),
    ("tray-icon, muda (tray, menu)", "MIT / Apache-2.0"),
    ("rfd (file dialog)", "MIT"),
    ("image, png, zune-jpeg", "MIT / Apache-2.0"),
    ("ureq (HTTP)", "MIT / Apache-2.0"),
    ("quick-xml, serde, serde_json, toml", "MIT / Apache-2.0"),
    ("chrono, url, dirs, base64, sha1", "MIT / Apache-2.0"),
    ("windows-sys", "MIT / Apache-2.0"),
    ("Font Ubuntu Light", "Ubuntu Font Licence 1.0"),
    ("Font Hack", "MIT / Bitstream Vera"),
    ("Font Noto Emoji", "SIL Open Font Licence 1.1"),
    ("emoji-icon-font", "MIT"),
    ("ffmpeg (optional, separate program, not included)", "LGPL / GPL"),
];

fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.to_path_buf()))
}

fn write_if_changed(path: &PathBuf, content: &str) {
    let same = std::fs::read_to_string(path).map(|t| t == content).unwrap_or(false);
    if !same {
        let _ = std::fs::write(path, content);
    }
}

fn help_html(lang: &str) -> String {
    let base = if lang == "de" || lang.is_empty() { HELP_DE } else { HELP_EN };
    base.replace("{{VERSION}}", env!("CARGO_PKG_VERSION")).replace("{{BUILD_DATE}}", env!("NAPCAM_BUILD_DATE"))
}

/// Put the manuals and licence notes next to the program.
pub fn ensure_files() {
    let Some(dir) = exe_dir() else { return };
    write_if_changed(&dir.join("NapCam-Hilfe.html"), &help_html("de"));
    write_if_changed(&dir.join("NapCam-Help.html"), &help_html("en"));
    write_if_changed(&dir.join("LIZENZEN.txt"), LICENSES_TXT);
}

fn help_path(lang: &str) -> Option<PathBuf> {
    let dir = exe_dir()?;
    let p = dir.join(if lang == "de" || lang.is_empty() { "NapCam-Hilfe.html" } else { "NapCam-Help.html" });
    if !p.exists() {
        ensure_files();
    }
    Some(p)
}

pub fn open_help(lang: &str) {
    if let Some(p) = help_path(lang) {
        crate::platform::open_url(&p.display().to_string());
    }
}

pub fn open_help_at(lang: &str, anchor: &str) {
    if let Some(p) = help_path(lang) {
        let url = format!("file:///{}#{anchor}", p.display().to_string().replace('\\', "/"));
        crate::platform::open_url(&url);
    }
}

pub fn open_licenses() {
    if let Some(dir) = exe_dir() {
        let p = dir.join("LIZENZEN.txt");
        if !p.exists() {
            ensure_files();
        }
        crate::platform::open_url(&p.display().to_string());
    }
}

/// Copy-and-paste examples for Home Assistant.
pub fn ha_examples(base: &str, first: &str, ids: &[String]) -> String {
    let second = ids.get(1).cloned().unwrap_or_else(|| "garten".into());
    format!(
        r##"# --- Klingel: Fenster nach vorn + Kamera zeigen (60 s, dann zurück) ---
automation:
  - alias: "Klingel zeigt Kamera"
    trigger:
      - platform: state
        entity_id: binary_sensor.klingel
        to: "on"
    action:
      - action: mqtt.publish
        data:
          topic: {base}/show
          payload: '{{"camera": "{first}", "timeout": 60}}'

# --- Zwei Kameras gleichzeitig groß ---
#   topic {base}/show
#   payload {{"cameras": ["{first}", "{second}"], "timeout": 90}}

# --- Kamera, die nicht in NapCam eingerichtet ist (Stream mitliefern) ---
#   topic {base}/show
#   payload {{"name": "Klingel", "url": "rtsp://192.168.1.50:554/stream1",
#             "username": "view", "password": "...", "timeout": 60}}

# --- Tasten auf dem Bild (bis zu 3), Rückmeldung an Home Assistant ---
#   topic {base}/show
#   payload {{"camera": "{first}", "timeout": 60, "buttons": [
#              {{"id": "tuer_auf", "label": "Tür öffnen", "color": "#2e7d32", "hide_on_press": true}},
#              {{"id": "licht", "label": "Licht", "color": "orange"}},
#              {{"id": "ignorieren", "label": "Ignorieren", "color": "grey"}} ]}}
#   oder nur Tasten setzen:  topic {base}/buttons/{first}   payload [ ... ] bzw. leer = entfernen
#
#   Tastendruck kommt zurück als:
#     topic {base}/event         payload {{"camera": "{first}", "button": "tuer_auf", "label": "Tür öffnen"}}
#     topic {base}/event/{first}  payload tuer_auf
automation:
  - alias: "NapCam Taste Tür öffnen"
    trigger:
      - platform: mqtt
        topic: {base}/event/{first}
        payload: tuer_auf
    action:
      - action: lock.unlock
        target:
          entity_id: lock.haustuer

# --- Befehle:  topic {base}/command ---
#   grid | show | hide | toggle | record_start {first} | record_stop {first} | snapshot {first}
#   record_start alle | record_stop alle | settings | quit
# --- Status (von NapCam):  {base}/status = online/offline,  {base}/state = JSON
#     {{"view": "grid" | "{first}" | "{first},{second}", "visible": true, "recording": []}}
# --- Kurzform:  topic {base}/show  payload {first}     oder  topic {base}/show/{first}
# --- Kürzel der Kameras: {}
"##,
        ids.join(", ")
    )
}
