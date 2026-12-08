//! Take over cameras that are already set up elsewhere.
//!
//! Format-agnostic: reads settings files (XML, INI, JSON, text; UTF-8 or UTF-16) or pasted
//! text and picks out camera addresses (rtsp://, http://…), with user name, password and a
//! name found close to each address. Two addresses of the same camera become main + sub stream.

use crate::config::{slug, CameraConfig, SourceKind};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Candidate {
    pub selected: bool,
    pub name: String,
    pub hires: String,
    pub lores: String,
    pub username: String,
    pub password: String,
    pub source: String,
}

impl Candidate {
    pub fn to_camera(&self, n: usize) -> CameraConfig {
        let id = {
            let s = slug(&self.name);
            if s.is_empty() {
                format!("kamera{n}")
            } else {
                s
            }
        };
        CameraConfig {
            name: if self.name.trim().is_empty() { format!("Kamera {n}") } else { self.name.trim().to_string() },
            id,
            kind: SourceKind::Auto,
            hires_url: self.hires.clone(),
            lores_url: if self.lores.trim().is_empty() {
                crate::config::suggest_substream(&self.hires).unwrap_or_default()
            } else {
                self.lores.clone()
            },
            username: self.username.clone(),
            password: self.password.clone(),
            ..CameraConfig::default()
        }
    }
}

/// Folders where camera programs usually keep their settings.
pub fn known_folders() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let vars = ["APPDATA", "LOCALAPPDATA", "PROGRAMDATA"];
    let names = ["ContaCam", "iSpy", "Agent"];
    for v in vars {
        if let Some(base) = std::env::var_os(v) {
            for n in names {
                out.push(Path::new(&base).join(n));
            }
        }
    }
    if let Some(docs) = dirs::document_dir() {
        for n in names {
            out.push(docs.join(n));
        }
    }
    out.retain(|p| p.is_dir());
    out
}

const SKIP_EXT: [&str; 16] = ["exe", "dll", "png", "jpg", "jpeg", "bmp", "gif", "ico", "avi", "mp4", "mkv", "wmv", "mov", "zip", "msi", "log"];

/// Search the known folders (or one file/folder) and return the cameras found.
pub fn scan_paths(paths: &[PathBuf]) -> (Vec<Candidate>, usize) {
    let mut files = Vec::new();
    for p in paths {
        collect_files(p, 0, &mut files);
    }
    let mut all = Vec::new();
    for f in &files {
        if let Ok(bytes) = std::fs::read(f) {
            let text = decode_text(&bytes);
            let label = f.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            all.extend(scan_text(&text, &label));
        }
    }
    (merge(all), files.len())
}

fn collect_files(p: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if out.len() > 3000 || depth > 5 {
        return;
    }
    if p.is_file() {
        let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        let small = p.metadata().map(|m| m.len() < 8 << 20).unwrap_or(false);
        if small && !SKIP_EXT.contains(&ext.as_str()) {
            out.push(p.to_path_buf());
        }
        return;
    }
    if let Ok(rd) = std::fs::read_dir(p) {
        for e in rd.flatten() {
            collect_files(&e.path(), depth + 1, out);
        }
    }
}

/// UTF-16 (with or without BOM) or UTF-8/Latin-1 text.
pub fn decode_text(b: &[u8]) -> String {
    let zeros = b.iter().take(4000).skip(1).step_by(2).filter(|x| **x == 0).count();
    let half = b.len().min(4000) / 2;
    if (b.len() >= 2 && b[0] == 0xFF && b[1] == 0xFE) || (half > 8 && zeros * 10 > half * 6) {
        let start = if b.len() >= 2 && b[0] == 0xFF && b[1] == 0xFE { 2 } else { 0 };
        let u: Vec<u16> = b[start..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        return String::from_utf16_lossy(&u);
    }
    match std::str::from_utf8(b) {
        Ok(s) => s.to_string(),
        Err(_) => b.iter().map(|&c| c as char).collect(),
    }
}

fn unescape(s: &str) -> String {
    s.replace("&amp;", "&").replace("&quot;", "\"").replace("&lt;", "<").replace("&gt;", ">").replace("&#38;", "&").replace("\\/", "/")
}

const SCHEMES: [&str; 4] = ["rtsp://", "rtsps://", "http://", "https://"];

/// iSpy / Agent DVR `objects.xml`: `<objectsCamera name=".."><settings videosourcestring=".."
/// login=".." password=".." .../>`.
pub fn scan_ispy(text: &str, source: &str) -> Vec<Candidate> {
    let attr = |tag: &str, name: &str| -> String {
        let pat = format!(" {name}=\"");
        tag.find(&pat)
            .map(|i| {
                let rest = &tag[i + pat.len()..];
                unescape(&rest[..rest.find('"').unwrap_or(rest.len())])
            })
            .unwrap_or_default()
    };
    let mut out = Vec::new();
    let mut pos = 0;
    while let Some(i) = text[pos..].find("<objectsCamera") {
        let start = pos + i;
        let end = text[start..].find("</objectsCamera>").map(|e| start + e).unwrap_or(text.len());
        let block = &text[start..end];
        pos = end.max(start + 1);
        let head_end = block.find('>').unwrap_or(block.len());
        let head = &block[..head_end];
        let name = attr(head, "name");
        let Some(si) = block.find("<settings") else { continue };
        let st_end = block[si..].find('>').map(|e| si + e).unwrap_or(block.len());
        let settings = &block[si..st_end];
        let mut url = attr(settings, "videosourcestring");
        if url.is_empty() {
            url = attr(settings, "sourcestring");
        }
        if url.trim().is_empty() || !url.contains("://") {
            continue;
        }
        let enabled = attr(head, "settings_active").to_lowercase() != "false";
        let mut c = Candidate {
            selected: enabled,
            name: if name.is_empty() { format!("Kamera {}", out.len() + 1) } else { name },
            hires: url.trim().to_string(),
            lores: String::new(),
            username: attr(settings, "login"),
            password: attr(settings, "password"),
            source: source.to_string(),
        };
        if let Ok(u) = url::Url::parse(&c.hires) {
            if !u.username().is_empty() && c.username.is_empty() {
                c.username = crate::stream::percent_decode(u.username());
                c.password = u.password().map(crate::stream::percent_decode).unwrap_or_default();
            }
        }
        out.push(c);
    }
    out
}

/// Find camera addresses in a text.
pub fn scan_text(raw: &str, source: &str) -> Vec<Candidate> {
    if raw.contains("<objectsCamera") {
        let found = scan_ispy(raw, source);
        if !found.is_empty() {
            return found;
        }
    }
    let text = unescape(raw);
    let lower = text.to_lowercase();
    let mut out = Vec::new();
    let mut pos = 0;
    while pos < lower.len() {
        let next = SCHEMES.iter().filter_map(|s| lower[pos..].find(s).map(|i| pos + i)).min();
        let Some(start) = next else { break };
        let end = text[start..]
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | ',' | '|' | '\0' | '`' | ']' | ')'))
            .map(|e| start + e)
            .unwrap_or(text.len());
        let url = text[start..end].trim_end_matches(['.', ';']).to_string();
        pos = end.max(start + 1);
        if !is_camera_url(&url) {
            continue;
        }
        // Context: the surrounding record (line / element), limited.
        let (cs, ce) = context_bounds(&text, start, end);
        let ctx_owned = format!("{}\n{}", &text[cs..start], &text[end..ce]);
        let ctx = ctx_owned.as_str();
        let mut c = Candidate {
            selected: true,
            name: find_value(ctx, &["cameraname", "camname", "camera_name", "name", "title", "caption", "description"]).unwrap_or_default(),
            hires: url.clone(),
            lores: String::new(),
            username: find_value(ctx, &["username", "user_name", "user", "login", "benutzer"]).unwrap_or_default(),
            password: find_value(ctx, &["password", "passwd", "pass", "pwd", "kennwort"]).unwrap_or_default(),
            source: source.to_string(),
        };
        if let Ok(u) = url::Url::parse(&url) {
            if !u.username().is_empty() && c.username.is_empty() {
                c.username = crate::stream::percent_decode(u.username());
                c.password = u.password().map(crate::stream::percent_decode).unwrap_or_default();
            }
            if c.name.is_empty() {
                c.name = u.host_str().unwrap_or("Kamera").to_string();
            }
        }
        // Long random strings are encrypted passwords – not usable.
        if c.password.len() > 40 {
            c.password.clear();
        }
        out.push(c);
    }
    out
}

fn context_bounds(text: &str, start: usize, end: usize) -> (usize, usize) {
    let before = &text[..start];
    let mut cs = before.char_indices().rev().nth(500).map(|(i, _)| i).unwrap_or(0);
    // Stop at an INI section header or a blank line.
    if let Some(i) = before[cs..].rfind("\n[") {
        cs += i;
    }
    let after = &text[end..];
    let mut ce = end + after.char_indices().nth(500).map(|(i, _)| i).unwrap_or(after.len());
    if let Some(i) = text[end..ce].find("\n[") {
        ce = end + i;
    }
    // Don't run into the next address.
    let lower = text[end..ce].to_lowercase();
    if let Some(i) = SCHEMES.iter().filter_map(|s| lower.find(s)).min() {
        ce = end + i;
    }
    (cs, ce)
}

/// Value of `key=value`, `key: value`, `"key":"value"`, `<key>value</key>` or `key="value"`.
fn find_value(ctx: &str, keys: &[&str]) -> Option<String> {
    let lower = ctx.to_lowercase();
    for key in keys {
        let mut from = 0;
        while let Some(i) = lower[from..].find(key) {
            let k = from + i;
            from = k + key.len();
            // whole word on the left
            if k > 0 {
                let p = lower[..k].chars().last().unwrap_or(' ');
                if p.is_alphanumeric() {
                    continue;
                }
            }
            let rest = &ctx[k + key.len()..];
            let trimmed = rest.trim_start_matches(['"', '\'']);
            let sep_rest = trimmed.trim_start();
            let value_part = if let Some(r) = sep_rest.strip_prefix('>') {
                r.split('<').next().unwrap_or("")
            } else if let Some(r) = sep_rest.strip_prefix('=').or_else(|| sep_rest.strip_prefix(':')) {
                let r = r.trim_start();
                if let Some(q) = r.strip_prefix('"') {
                    q.split('"').next().unwrap_or("")
                } else if let Some(q) = r.strip_prefix('\'') {
                    q.split('\'').next().unwrap_or("")
                } else {
                    r.split(['\r', '\n', ';', ',', '<', '&']).next().unwrap_or("")
                }
            } else {
                continue;
            };
            let v = value_part.trim();
            if !v.is_empty() && v.len() < 120 && !v.contains("://") {
                return Some(v.to_string());
            }
        }
    }
    None
}

fn is_camera_url(url: &str) -> bool {
    let Ok(u) = url::Url::parse(url) else { return false };
    let Some(host) = u.host_str() else { return false };
    if u.scheme().starts_with("rtsp") {
        return true;
    }
    let h = host.to_lowercase();
    let local = h.parse::<std::net::Ipv4Addr>().is_ok()
        || !h.contains('.')
        || [".local", ".lan", ".home", ".fritz.box", ".intern", ".internal", ".localdomain"].iter().any(|s| h.ends_with(s));
    if !local && u.port().is_none() {
        return false;
    }
    // Typical documentation/schema links.
    let skip = ["w3.org", "xmlsoap.org", "onvif.org", "microsoft.com", "deskshare", "schemas.", "oasis-open.org", "localhost"];
    !skip.iter().any(|s| h.contains(s))
}

fn host_key(url: &str) -> String {
    url::Url::parse(url).ok().and_then(|u| u.host_str().map(|h| h.to_lowercase())).unwrap_or_default()
}

fn sub_score(url: &str) -> i32 {
    let l = url.to_lowercase();
    let mut s = 0;
    for k in ["sub", "stream2", "102", "/1", "_1", "low", "ext", "second", "mobile", "minor", "subtype=1", "channel=1&", "/s1", "lq"] {
        if l.contains(k) {
            s += 1;
        }
    }
    for k in ["main", "stream1", "101", "/0", "_0", "high", "major", "subtype=0", "hq"] {
        if l.contains(k) {
            s -= 1;
        }
    }
    s
}

/// Remove duplicates, and pair main + sub stream of the same camera.
pub fn merge(list: Vec<Candidate>) -> Vec<Candidate> {
    let mut uniq: Vec<Candidate> = Vec::new();
    for c in list {
        if let Some(e) = uniq.iter_mut().find(|e| e.hires == c.hires) {
            if e.username.is_empty() {
                e.username = c.username.clone();
            }
            if e.password.is_empty() {
                e.password = c.password.clone();
            }
            continue;
        }
        uniq.push(c);
    }
    let mut out: Vec<Candidate> = Vec::new();
    for c in uniq {
        let key = host_key(&c.hires);
        let rtsp = c.hires.to_lowercase().starts_with("rtsp");
        if let Some(e) = out.iter_mut().find(|e| {
            host_key(&e.hires) == key && e.lores.is_empty() && e.hires.to_lowercase().starts_with("rtsp") == rtsp && (sub_score(&e.hires) != sub_score(&c.hires))
        }) {
            if sub_score(&c.hires) > sub_score(&e.hires) {
                e.lores = c.hires;
            } else {
                e.lores = std::mem::replace(&mut e.hires, c.hires);
            }
            if e.username.is_empty() {
                e.username = c.username;
                e.password = c.password;
            }
            continue;
        }
        out.push(c);
    }
    // Prefer RTSP: drop HTTP entries for hosts that already have an RTSP stream.
    let rtsp_hosts: Vec<String> = out.iter().filter(|c| c.hires.to_lowercase().starts_with("rtsp")).map(|c| host_key(&c.hires)).collect();
    for c in out.iter_mut() {
        if !c.hires.to_lowercase().starts_with("rtsp") && rtsp_hosts.contains(&host_key(&c.hires)) {
            c.selected = false;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ispy() {
        let x = r#"<?xml version="1.0"?><objects><cameras><objectsCamera id="1" name="Hof" description=""><settings videosourcestring="rtsp://192.168.1.20:554/Streaming/Channels/101" login="view" password="pw" active="true" /></objectsCamera><objectsCamera id="2" name="Tor &amp; Weg"><settings videosourcestring="http://192.168.1.21/video.mjpg" login="" password="" /></objectsCamera></cameras></objects>"#;
        let c = merge(scan_text(x, "objects.xml"));
        assert_eq!(c.len(), 2, "{c:#?}");
        assert_eq!(c[0].name, "Hof");
        assert_eq!(c[0].username, "view");
        assert_eq!(c[0].password, "pw");
        assert_eq!(c[1].name, "Tor & Weg");
        assert_eq!(c[0].to_camera(1).lores_url, "rtsp://192.168.1.20:554/Streaming/Channels/102");
    }
    #[test]
    fn finds_ini_and_xml() {
        let ini = "[Camera1]\nName=Haustür\nURL=rtsp://192.168.1.20:554/Streaming/Channels/101\nUser=admin\nPassword=geheim\n\
                   SubURL=rtsp://192.168.1.20:554/Streaming/Channels/102\n[Camera2]\nName=Garten\nURL=http://192.168.1.21/video.mjpg\n";
        let c = merge(scan_text(ini, "a.ini"));
        assert_eq!(c.len(), 2, "{c:#?}");
        assert_eq!(c[0].name, "Haustür");
        assert!(c[0].hires.ends_with("101") && c[0].lores.ends_with("102"));
        assert_eq!(c[0].username, "admin");
        assert_eq!(c[0].password, "geheim");
        assert_eq!(c[1].name, "Garten");
        let xml = r#"<Camera><CameraName>Garage</CameraName><Url>rtsp://user:pw@cam-garage:554/live</Url></Camera><a href="http://www.w3.org/x"/>"#;
        let c = merge(scan_text(xml, "b.xml"));
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].name, "Garage");
        assert_eq!(c[0].username, "user");
    }
}
