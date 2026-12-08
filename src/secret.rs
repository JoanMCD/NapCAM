//! Password protection for the settings file: Windows DPAPI (bound to the Windows user).
//! Stored as `dpapi:<base64>`. Anything else is taken as plain text.

use base64::Engine;

const PREFIX: &str = "dpapi:";

/// Salted, stretched hash for app passwords: `sha1x20000$<salt>$<hash>` (hex).
pub fn hash_password(plain: &str) -> String {
    use sha1::Digest;
    let salt: Vec<u8> = {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let mut h = sha1::Sha1::new();
        h.update(t.to_le_bytes());
        h.update(std::process::id().to_le_bytes());
        h.finalize()[..12].to_vec()
    };
    format!("sha1x20000${}${}", hex(&salt), hex(&stretch(&salt, plain)))
}

pub fn check_password(plain: &str, stored: &str) -> bool {
    let parts: Vec<&str> = stored.split('$').collect();
    if parts.len() != 3 {
        return false;
    }
    let Some(salt) = unhex(parts[1]) else { return false };
    hex(&stretch(&salt, plain)) == parts[2]
}

fn stretch(salt: &[u8], plain: &str) -> Vec<u8> {
    use sha1::Digest;
    let mut cur: Vec<u8> = [salt, plain.as_bytes()].concat();
    for _ in 0..20000 {
        let mut h = sha1::Sha1::new();
        h.update(&cur);
        h.update(salt);
        cur = h.finalize().to_vec();
    }
    cur
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

pub fn protect(plain: &str) -> String {
    if plain.is_empty() {
        return String::new();
    }
    #[cfg(windows)]
    {
        if let Some(b) = dpapi(plain.as_bytes(), true) {
            return format!("{PREFIX}{}", base64::engine::general_purpose::STANDARD.encode(b));
        }
    }
    plain.to_string()
}

pub fn reveal(stored: &str) -> String {
    let Some(b64) = stored.strip_prefix(PREFIX) else { return stored.to_string() };
    #[cfg(windows)]
    {
        if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64.trim()) {
            if let Some(p) = dpapi(&bytes, false) {
                return String::from_utf8_lossy(&p).into_owned();
            }
        }
    }
    // Encrypted on another PC / for another user: can't be read.
    let _ = b64;
    String::new()
}

#[cfg(windows)]
fn dpapi(data: &[u8], encrypt: bool) -> Option<Vec<u8>> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN};
    unsafe {
        let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
        let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        let ok = if encrypt {
            CryptProtectData(&input, std::ptr::null(), std::ptr::null(), std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        } else {
            CryptUnprotectData(&input, std::ptr::null_mut(), std::ptr::null(), std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        };
        if ok == 0 || out.pbData.is_null() {
            return None;
        }
        let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(out.pbData as _);
        Some(v)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn roundtrip() {
        let p = super::protect("geheim");
        assert_ne!(p, "geheim");
        assert_eq!(super::reveal(&p), "geheim");
        assert_eq!(super::reveal("klartext"), "klartext");
        let h = super::hash_password("1234");
        assert!(super::check_password("1234", &h));
        assert!(!super::check_password("12345", &h));
    }
}
