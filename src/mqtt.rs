//! MQTT link to Home Assistant.
//!
//! Topics (base = `napcam` by default):
//! * `<base>/show`            payload: camera id, name or number, or JSON
//!                            `{"camera":"haustuer","timeout":60}` > window to front + camera
//! * `<base>/show/<camera>`   any payload > same
//! * `<base>/command`         `grid`, `show`, `hide`, `toggle`, `record_start <cam>`,
//!                            `record_stop <cam>`, `snapshot <cam>`
//! * `<base>/status`          `online` / `offline` (retained, last will)
//! * `<base>/state`           JSON with view and visibility (retained)
//! * `<base>/buttons/<camera>` up to 3 buttons on that camera's picture:
//!                            `[{"id":"tuer_auf","label":"Tür öffnen","color":"#2e7d32"}]`
//!                            or `{"buttons":[...],"timeout":60}`; empty / `[]` removes them
//! * `<base>/event`           sent back on a button press: `{"camera":..,"button":..,"label":..}`
//!   and `<base>/event/<camera>` with the button id
//!
//! The show JSON may also carry `"cameras":["haustuer","garten"]` (several at once),
//! `"buttons":[...]` and a stream (`"url"`, `"lores_url"`, `"username"`, `"password"`,
//! `"name"`) for a camera that is not set up in NapCam.

use crate::config::MqttConfig;
use rumqttc::{Client, Event, LastWill, MqttOptions, Packet, QoS};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ButtonSpec {
    pub id: String,
    pub label: String,
    /// "#rrggbb" or a colour name.
    pub color: String,
    pub text_color: String,
    /// Remove the buttons after one was pressed.
    pub hide_on_press: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct StreamSpec {
    pub name: String,
    pub url: String,
    pub lores_url: String,
    pub username: String,
    pub password: String,
}

#[derive(Clone, Debug, Default)]
pub struct ShowExtra {
    /// Further cameras shown together with `camera`.
    pub more: Vec<String>,
    pub buttons: Option<Vec<ButtonSpec>>,
    pub stream: Option<StreamSpec>,
}

#[derive(Clone, Debug)]
pub enum RemoteCmd {
    Show { camera: String, timeout_s: Option<u32>, was_hidden: bool, extra: Option<Box<ShowExtra>> },
    Buttons { camera: String, buttons: Vec<ButtonSpec>, timeout_s: Option<u32> },
    Grid,
    Restore,
    Hide,
    Toggle,
    RecordStart(String),
    RecordStop(String),
    Snapshot(String),
    Settings,
    Quit,
}

pub struct MqttHandle {
    client: Client,
    stop: Arc<AtomicBool>,
    pub status: Arc<Mutex<String>>,
    base: String,
}

impl MqttHandle {
    pub fn start(
        cfg: &MqttConfig,
        cameras: Vec<(String, String)>,
        tx: Sender<RemoteCmd>,
        ctx: eframe::egui::Context,
    ) -> Self {
        let base = cfg.base_topic.trim().trim_end_matches('/').to_string();
        let base = if base.is_empty() { "napcam".to_string() } else { base };
        let client_id = if cfg.client_id.trim().is_empty() { "napcam".to_string() } else { cfg.client_id.trim().to_string() };
        let mut opts = MqttOptions::new(client_id.clone(), cfg.host.trim(), cfg.port);
        opts.set_keep_alive(Duration::from_secs(30));
        if !cfg.username.is_empty() {
            opts.set_credentials(cfg.username.clone(), cfg.password.clone());
        }
        opts.set_last_will(LastWill::new(format!("{base}/status"), "offline", QoS::AtLeastOnce, true));
        let (client, mut connection) = Client::new(opts, 64);
        let stop = Arc::new(AtomicBool::new(false));
        let status = Arc::new(Mutex::new("Verbinde …".to_string()));

        let thread_client = client.clone();
        let thread_stop = stop.clone();
        let thread_status = status.clone();
        let thread_base = base.clone();
        let discovery = cfg.ha_discovery;
        let prefix = if cfg.discovery_prefix.trim().is_empty() { "homeassistant".to_string() } else { cfg.discovery_prefix.trim().to_string() };
        let _ = std::thread::Builder::new().name("mqtt".into()).spawn(move || {
            let base = thread_base;
            loop {
                if thread_stop.load(Ordering::Relaxed) {
                    break;
                }
                match connection.recv_timeout(Duration::from_millis(500)) {
                    Err(rumqttc::RecvTimeoutError::Timeout) => continue,
                    Err(rumqttc::RecvTimeoutError::Disconnected) => break,
                    Ok(Err(e)) => {
                        if thread_stop.load(Ordering::Relaxed) {
                            break;
                        }
                        *thread_status.lock().unwrap() = format!("Fehler: {e}");
                        ctx.request_repaint();
                        std::thread::sleep(Duration::from_secs(3));
                    }
                    Ok(Ok(Event::Incoming(Packet::ConnAck(_)))) => {
                        *thread_status.lock().unwrap() = "Verbunden".into();
                        ctx.request_repaint();
                        let c = &thread_client;
                        let _ = c.try_subscribe(format!("{base}/show"), QoS::AtLeastOnce);
                        let _ = c.try_subscribe(format!("{base}/show/+"), QoS::AtLeastOnce);
                        let _ = c.try_subscribe(format!("{base}/command"), QoS::AtLeastOnce);
                        let _ = c.try_subscribe(format!("{base}/buttons/+"), QoS::AtLeastOnce);
                        let _ = c.try_publish(format!("{base}/status"), QoS::AtLeastOnce, true, "online");
                        if discovery {
                            publish_discovery(c, &prefix, &base, &client_id, &cameras);
                        }
                    }
                    Ok(Ok(Event::Incoming(Packet::Publish(p)))) => {
                        let payload = String::from_utf8_lossy(&p.payload).trim().to_string();
                        if let Some(mut cmd) = parse(&base, &p.topic, &payload) {
                            if let RemoteCmd::Show { was_hidden, .. } = &mut cmd {
                                *was_hidden = !crate::platform::is_visible() || crate::platform::is_minimized();
                            }
                            // Bring the window up right away, even while egui is idle in the tray.
                            if matches!(cmd, RemoteCmd::Show { .. } | RemoteCmd::Restore) {
                                crate::platform::bring_to_front();
                            }
                            let _ = tx.send(cmd);
                            ctx.request_repaint();
                        }
                    }
                    Ok(Ok(_)) => {}
                }
            }
        });
        Self { client, stop, status, base }
    }

    pub fn publish_state(&self, json: String) {
        let _ = self.client.try_publish(format!("{}/state", self.base), QoS::AtMostOnce, true, json);
    }

    /// A Home Assistant button on a picture was pressed.
    pub fn publish_event(&self, camera: &str, button: &str, label: &str) {
        let json = serde_json::json!({ "camera": camera, "button": button, "label": label }).to_string();
        let _ = self.client.try_publish(format!("{}/event", self.base), QoS::AtLeastOnce, false, json);
        let _ = self.client.try_publish(format!("{}/event/{camera}", self.base), QoS::AtLeastOnce, false, button.to_string());
    }

    pub fn status(&self) -> String {
        self.status.lock().unwrap().clone()
    }
}

impl Drop for MqttHandle {
    fn drop(&mut self) {
        let _ = self.client.try_publish(format!("{}/status", self.base), QoS::AtLeastOnce, true, "offline");
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.client.try_disconnect();
    }
}

fn publish_discovery(c: &Client, prefix: &str, base: &str, client_id: &str, cameras: &[(String, String)]) {
    let device = serde_json::json!({
        "identifiers": [format!("napcam_{client_id}")],
        "name": "NapCam",
        "manufacturer": "NapCam",
        "model": "Kamera-Viewer",
    });
    for (id, name) in cameras {
        let cfg = serde_json::json!({
            "name": format!("{name} anzeigen"),
            "unique_id": format!("napcam_{client_id}_{id}_show"),
            "command_topic": format!("{base}/show"),
            "payload_press": id,
            "availability_topic": format!("{base}/status"),
            "icon": "mdi:cctv",
            "device": device,
        });
        let _ = c.try_publish(format!("{prefix}/button/napcam_{client_id}_{id}/config"), QoS::AtLeastOnce, true, cfg.to_string());
    }
    for (key, label, payload, icon) in [
        ("grid", "Übersicht", "grid", "mdi:view-grid"),
        ("hide", "Ausblenden", "hide", "mdi:eye-off"),
    ] {
        let cfg = serde_json::json!({
            "name": label,
            "unique_id": format!("napcam_{client_id}_{key}"),
            "command_topic": format!("{base}/command"),
            "payload_press": payload,
            "availability_topic": format!("{base}/status"),
            "icon": icon,
            "device": device,
        });
        let _ = c.try_publish(format!("{prefix}/button/napcam_{client_id}_{key}/config"), QoS::AtLeastOnce, true, cfg.to_string());
    }
    let sensor = serde_json::json!({
        "name": "Ansicht",
        "unique_id": format!("napcam_{client_id}_view"),
        "state_topic": format!("{base}/state"),
        "value_template": "{{ value_json.view }}",
        "json_attributes_topic": format!("{base}/state"),
        "availability_topic": format!("{base}/status"),
        "icon": "mdi:monitor-eye",
        "device": device,
    });
    let _ = c.try_publish(format!("{prefix}/sensor/napcam_{client_id}_view/config"), QoS::AtLeastOnce, true, sensor.to_string());
}

/// Parse an incoming message into a command.
pub fn parse(base: &str, topic: &str, payload: &str) -> Option<RemoteCmd> {
    let show_prefix = format!("{base}/show/");
    if let Some(cam) = topic.strip_prefix(&show_prefix) {
        let timeout = payload.trim().parse::<u32>().ok().or_else(|| json_timeout(payload));
        return Some(RemoteCmd::Show { camera: cam.to_string(), timeout_s: timeout, was_hidden: false, extra: None });
    }
    let buttons_prefix = format!("{base}/buttons/");
    if let Some(cam) = topic.strip_prefix(&buttons_prefix) {
        let p = payload.trim();
        let (buttons, timeout) = if p.is_empty() {
            (Vec::new(), None)
        } else {
            let v: serde_json::Value = serde_json::from_str(p).ok()?;
            let list = if v.is_array() { Some(&v) } else { v.get("buttons") };
            (list.map(parse_buttons).unwrap_or_default(), json_u32(&v, &["timeout", "seconds", "sekunden", "duration"]))
        };
        return Some(RemoteCmd::Buttons { camera: cam.to_string(), buttons, timeout_s: timeout });
    }
    if topic == format!("{base}/show") {
        if payload.starts_with('{') {
            let v: serde_json::Value = serde_json::from_str(payload).ok()?;
            let as_text = |x: &serde_json::Value| x.as_str().map(|s| s.to_string()).or_else(|| x.as_u64().map(|n| n.to_string()));
            let mut cams: Vec<String> = Vec::new();
            for k in ["cameras", "kameras", "camera", "cam", "kamera", "door", "tuer", "tür", "id"] {
                if let Some(x) = v.get(k) {
                    match x.as_array() {
                        Some(a) => cams.extend(a.iter().filter_map(as_text)),
                        None => cams.extend(as_text(x)),
                    }
                    if !cams.is_empty() {
                        break;
                    }
                }
            }
            let text = |keys: &[&str]| keys.iter().find_map(|k| v.get(*k).and_then(|x| x.as_str())).unwrap_or("").trim().to_string();
            let url = text(&["url", "stream", "rtsp", "hires_url", "stream_url"]);
            let stream = if url.is_empty() {
                None
            } else {
                Some(StreamSpec {
                    name: text(&["name", "titel", "title"]),
                    url,
                    lores_url: text(&["lores_url", "substream", "sub_url"]),
                    username: text(&["username", "user", "benutzer"]),
                    password: text(&["password", "passwort"]),
                })
            };
            if cams.is_empty() {
                match &stream {
                    Some(st) if !st.name.is_empty() => cams.push(st.name.clone()),
                    Some(_) => cams.push("ha_stream".into()),
                    None => {
                        if let Some(n) = v.get("name").and_then(as_text) {
                            cams.push(n)
                        }
                    }
                }
            }
            let camera = cams.first()?.clone();
            let buttons = v.get("buttons").map(parse_buttons);
            let more: Vec<String> = cams.into_iter().skip(1).collect();
            let extra = if more.is_empty() && buttons.is_none() && stream.is_none() {
                None
            } else {
                Some(Box::new(ShowExtra { more, buttons, stream }))
            };
            return Some(RemoteCmd::Show { camera, timeout_s: json_timeout(payload), was_hidden: false, extra });
        }
        if payload.is_empty() {
            return Some(RemoteCmd::Restore);
        }
        return Some(RemoteCmd::Show { camera: payload.to_string(), timeout_s: None, was_hidden: false, extra: None });
    }
    if topic == format!("{base}/command") {
        let lower = payload.to_lowercase();
        let mut parts = lower.splitn(2, |c: char| c == ' ' || c == ':');
        let verb = parts.next().unwrap_or("").trim();
        let arg = payload.get(verb.len()..).unwrap_or("").trim_start_matches([' ', ':']).trim().to_string();
        return match verb {
            "grid" | "overview" | "uebersicht" | "übersicht" => Some(RemoteCmd::Grid),
            "show" | "restore" | "open" => {
                if arg.is_empty() {
                    Some(RemoteCmd::Restore)
                } else {
                    Some(RemoteCmd::Show { camera: arg, timeout_s: None, was_hidden: false, extra: None })
                }
            }
            "hide" | "tray" => Some(RemoteCmd::Hide),
            "toggle" => Some(RemoteCmd::Toggle),
            "record_start" | "record" => Some(RemoteCmd::RecordStart(arg)),
            "record_stop" => Some(RemoteCmd::RecordStop(arg)),
            "snapshot" => Some(RemoteCmd::Snapshot(arg)),
            "settings" => Some(RemoteCmd::Settings),
            "quit" | "exit" => Some(RemoteCmd::Quit),
            _ => None,
        };
    }
    None
}

fn json_u32(v: &serde_json::Value, keys: &[&str]) -> Option<u32> {
    keys.iter().find_map(|k| v.get(*k).and_then(|x| x.as_u64())).map(|n| n as u32)
}

fn parse_buttons(v: &serde_json::Value) -> Vec<ButtonSpec> {
    let Some(arr) = v.as_array() else { return Vec::new() };
    let text = |b: &serde_json::Value, keys: &[&str]| keys.iter().find_map(|k| b.get(*k).and_then(|x| x.as_str())).unwrap_or("").to_string();
    arr.iter()
        .filter_map(|b| {
            if let Some(s) = b.as_str() {
                return Some(ButtonSpec { id: crate::config::slug(s), label: s.to_string(), ..Default::default() });
            }
            let label = text(b, &["label", "name", "text", "titel"]);
            let mut id = text(b, &["id", "event", "action"]);
            if id.is_empty() {
                id = crate::config::slug(&label);
            }
            if id.is_empty() && label.is_empty() {
                return None;
            }
            Some(ButtonSpec {
                label: if label.is_empty() { id.clone() } else { label },
                id,
                color: text(b, &["color", "colour", "farbe", "bg", "background"]),
                text_color: text(b, &["text_color", "textfarbe", "fg"]),
                hide_on_press: b.get("hide_on_press").or_else(|| b.get("once")).and_then(|x| x.as_bool()).unwrap_or(false),
            })
        })
        .take(3)
        .collect()
}

fn json_timeout(payload: &str) -> Option<u32> {
    let v: serde_json::Value = serde_json::from_str(payload).ok()?;
    ["timeout", "seconds", "sekunden", "duration"].iter().find_map(|k| v.get(*k).and_then(|x| x.as_u64())).map(|n| n as u32)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses() {
        assert!(matches!(parse("napcam", "napcam/show", "haustuer"), Some(RemoteCmd::Show { camera, timeout_s: None, .. }) if camera == "haustuer"));
        assert!(matches!(parse("napcam", "napcam/show", r#"{"camera":"garage","timeout":30}"#), Some(RemoteCmd::Show { camera, timeout_s: Some(30), .. }) if camera == "garage"));
        assert!(matches!(parse("napcam", "napcam/show/garten", "ON"), Some(RemoteCmd::Show { camera, .. }) if camera == "garten"));
        assert!(matches!(parse("napcam", "napcam/command", "grid"), Some(RemoteCmd::Grid)));
        match parse("napcam", "napcam/show", r##"{"cameras":["haustuer","garten"],"buttons":[{"id":"auf","label":"Tür öffnen","color":"#2e7d32"},"Licht"]}"##) {
            Some(RemoteCmd::Show { camera, extra: Some(e), .. }) => {
                assert_eq!(camera, "haustuer");
                assert_eq!(e.more, vec!["garten".to_string()]);
                let b = e.buttons.unwrap();
                assert_eq!(b.len(), 2);
                assert_eq!(b[0].id, "auf");
                assert_eq!(b[1].id, "licht");
            }
            other => panic!("{other:?}"),
        }
        match parse("napcam", "napcam/show", r#"{"name":"Klingel","url":"rtsp://1.2.3.4/live","timeout":30}"#) {
            Some(RemoteCmd::Show { camera, timeout_s: Some(30), extra: Some(e), .. }) => {
                assert_eq!(camera, "Klingel");
                assert_eq!(e.stream.unwrap().url, "rtsp://1.2.3.4/live");
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(parse("napcam", "napcam/buttons/garten", ""), Some(RemoteCmd::Buttons { buttons, .. }) if buttons.is_empty()));
        assert!(matches!(parse("napcam", "napcam/buttons/garten", r#"{"buttons":[{"label":"A"}],"timeout":5}"#), Some(RemoteCmd::Buttons { timeout_s: Some(5), .. })));
        assert!(matches!(parse("napcam", "napcam/command", "record_start Haustür"), Some(RemoteCmd::RecordStart(c)) if c == "Haustür"));
    }
}
