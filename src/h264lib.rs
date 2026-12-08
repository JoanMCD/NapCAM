//! Cisco OpenH264 decoder, loaded at run time.
//!
//! NapCam does not contain an H.264 decoder. The decoder is Cisco's official, signed
//! binary (BSD licence; Cisco pays the H.264 patent fees for the binaries it distributes).
//! The person using NapCam downloads it from Cisco's server on demand (one click), it is
//! checked against Cisco's published SHA-256 sums (inside the `openh264` crate) and kept
//! next to the program. Nothing is downloaded without that click.

use eframe::egui;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

#[cfg(all(windows, target_arch = "x86_64"))]
pub const FILE: &str = "openh264-2.7.0-win64.dll";
#[cfg(all(windows, target_arch = "x86"))]
pub const FILE: &str = "openh264-2.7.0-win32.dll";
#[cfg(all(windows, target_arch = "aarch64"))]
pub const FILE: &str = "openh264-2.7.0-win-arm64.dll";
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub const FILE: &str = "libopenh264-2.7.0-linux64.8.so";
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
pub const FILE: &str = "libopenh264-2.7.0-linux-arm64.8.so";
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const FILE: &str = "libopenh264-2.7.0-mac-arm64.dylib";
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
pub const FILE: &str = "libopenh264-2.7.0-mac-x64.dylib";

const BASE_URL: &str = "http://ciscobinary.openh264.org/";
const MAX_DOWNLOAD: u64 = 8 << 20;

/// Set when a stream needed the decoder and it was not there.
static MISSING: AtomicBool = AtomicBool::new(false);
static VERIFIED: OnceLock<PathBuf> = OnceLock::new();

pub fn url() -> String {
    format!("{BASE_URL}{FILE}.bz2")
}

fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.to_path_buf()))
}

fn user_dir() -> PathBuf {
    dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("NapCam")
}

/// Folders searched for the decoder file.
fn search_dirs() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(d) = exe_dir() {
        v.push(d.clone());
        v.push(d.join("openh264"));
    }
    v.push(user_dir());
    // Folder of versions before the rename (CamView).
    v.push(dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("CamView"));
    v
}

/// The decoder file, if present.
pub fn find() -> Option<PathBuf> {
    if let Some(p) = VERIFIED.get() {
        return Some(p.clone());
    }
    search_dirs().into_iter().map(|d| d.join(FILE)).find(|p| p.is_file())
}

pub fn is_available() -> bool {
    find().is_some()
}

/// Mark that a stream could not start for lack of the decoder.
pub fn note_missing() {
    MISSING.store(true, Ordering::Relaxed);
}

pub fn was_missing() -> bool {
    MISSING.load(Ordering::Relaxed)
}

/// The decoder API (file checked against Cisco's sums once, then reused).
pub fn api() -> Result<openh264::OpenH264API, String> {
    if let Some(p) = VERIFIED.get() {
        // SAFETY: the file at this path was verified (SHA-256) when it was first loaded.
        return unsafe { openh264::OpenH264API::from_blob_path_unchecked(p) }.map_err(|e| e.to_string());
    }
    let p = find().ok_or_else(|| "H.264-Decoder fehlt (Cisco OpenH264)".to_string())?;
    match openh264::OpenH264API::from_blob_path(&p) {
        Ok(api) => {
            let _ = VERIFIED.set(p);
            Ok(api)
        }
        Err(e) => Err(format!("H.264-Decoder ungültig: {e}")),
    }
}

// ---------------------------------------------------------------- download

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Download {
    Idle,
    Running,
    Done,
    Failed(String),
}

static STATE: Mutex<Download> = Mutex::new(Download::Idle);

pub fn download_state() -> Download {
    STATE.lock().unwrap().clone()
}

/// Reset a finished/failed state (after the UI has taken note of it).
pub fn clear_state() {
    let mut s = STATE.lock().unwrap();
    if *s != Download::Running {
        *s = Download::Idle;
    }
}

/// Start the download in the background.
pub fn start_download(ctx: &egui::Context) {
    {
        let mut s = STATE.lock().unwrap();
        if *s == Download::Running {
            return;
        }
        *s = Download::Running;
    }
    let ctx = ctx.clone();
    let _ = std::thread::Builder::new().name("h264-download".into()).spawn(move || {
        let r = download_blocking();
        *STATE.lock().unwrap() = match r {
            Ok(_) => Download::Done,
            Err(e) => Download::Failed(e),
        };
        ctx.request_repaint();
    });
}

/// Directory the file is saved to: next to the program, or the user folder if that is
/// not writable.
fn target_dir() -> PathBuf {
    if let Some(d) = exe_dir() {
        let probe = d.join(".napcam-write-test");
        if std::fs::write(&probe, b"x").is_ok() {
            let _ = std::fs::remove_file(&probe);
            return d;
        }
    }
    user_dir()
}

/// Unpack a bzip2 stream (the format Cisco publishes).
pub fn unbz2(data: &[u8], limit: u64) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut dec = bzip2_rs::DecoderReader::new(data);
    (&mut dec).take(limit).read_to_end(&mut out).map_err(|e| format!("Entpacken fehlgeschlagen: {e}"))?;
    Ok(out)
}

pub fn download_blocking() -> Result<PathBuf, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(crate::stream::tls_config())
        .timeout_connect(Some(std::time::Duration::from_secs(10)))
        .timeout_global(Some(std::time::Duration::from_secs(90)))
        .http_status_as_error(false)
        .build()
        .into();
    let mut resp = agent.get(&url()).call().map_err(|e| format!("Keine Verbindung zu Cisco: {e}"))?;
    let code = resp.status().as_u16();
    if code != 200 {
        return Err(format!("Cisco-Server antwortet mit Fehler {code}"));
    }
    let packed = resp.body_mut().with_config().limit(MAX_DOWNLOAD).read_to_vec().map_err(|e| format!("Download abgebrochen: {e}"))?;
    let dll = unbz2(&packed, MAX_DOWNLOAD * 4)?;
    let dir = target_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let tmp = dir.join(format!("{FILE}.tmp"));
    std::fs::write(&tmp, &dll).map_err(|e| format!("Speichern fehlgeschlagen: {e}"))?;
    // Checked against Cisco's published SHA-256 before the library is loaded.
    match openh264::OpenH264API::from_blob_path(&tmp) {
        Ok(_) => {}
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("Prüfsumme stimmt nicht – Datei verworfen ({e})"));
        }
    }
    let dest = dir.join(FILE);
    let _ = std::fs::remove_file(&dest);
    std::fs::rename(&tmp, &dest).map_err(|e| format!("Speichern fehlgeschlagen: {e}"))?;
    Ok(dest)
}

/// Where a manually chosen file would go.
pub fn install_from(path: &Path) -> Result<PathBuf, String> {
    let dest = target_dir().join(FILE);
    openh264::OpenH264API::from_blob_path(path).map_err(|e| format!("Datei ungültig: {e}"))?;
    std::fs::copy(path, &dest).map_err(|e| e.to_string())?;
    Ok(dest)
}

#[cfg(test)]
mod tests {
    #[test]
    fn bz2() {
        // `bz2.compress(b"hello camview")`
        let data = hex("425a6839314159265359a89b47b4000002918040002a66818020003100d34d040d069a1137891ee843c5dc914e14242a26d1ed00");
        assert_eq!(super::unbz2(&data, 1000).unwrap(), b"hello camview");
        assert!(super::unbz2(b"nicht bz2", 1000).is_err());
    }
    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }
    #[test]
    fn url_is_cisco() {
        assert!(super::url().starts_with("http://ciscobinary.openh264.org/openh264-"));
        assert!(super::url().ends_with(".bz2"));
    }
}
