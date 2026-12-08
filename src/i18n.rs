//! Languages. The German text in the program is the key; a language file maps it to the
//! translation. Files: `lang/<code>.lang` next to the program (UTF-8):
//!
//! ```text
//! # name = English
//! Übersicht => Overview
//! Aufnahme gestartet: {n} => Recording started: {n}
//! ```
//!
//! English is built in and written to `lang/en.lang` on start (if missing), so it can be
//! edited or copied as a template for another language. `\n` stands for a line break.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::RwLock;

const EN: &str = include_str!("../lang/en.lang");

static TABLE: RwLock<Option<HashMap<String, String>>> = RwLock::new(None);

fn lang_dir() -> Option<PathBuf> {
    std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.join("lang")))
}

fn parse(text: &str) -> (String, HashMap<String, String>) {
    let mut name = String::new();
    let mut map = HashMap::new();
    for line in text.lines() {
        let l = line.trim_end_matches('\r');
        if let Some(rest) = l.strip_prefix('#') {
            if let Some(n) = rest.trim().strip_prefix("name") {
                name = n.trim_start_matches([' ', '=']).trim().to_string();
            }
            continue;
        }
        if let Some((k, v)) = l.split_once(" => ") {
            // No trimming: some texts start or end with spaces on purpose.
            let k = k.replace("\\n", "\n");
            let v = v.replace("\\n", "\n");
            if !k.is_empty() && !v.is_empty() {
                map.insert(k, v);
            }
        }
    }
    (name, map)
}

/// Write the built-in English file next to the program (for editing / as a template).
pub fn ensure_files() {
    let Some(dir) = lang_dir() else { return };
    let path = dir.join("en.lang");
    if !path.exists() && std::fs::create_dir_all(&dir).is_ok() {
        let _ = std::fs::write(&path, EN);
    }
}

/// Available languages: (code, name).
pub fn languages() -> Vec<(String, String)> {
    let mut out = vec![("de".to_string(), "Deutsch".to_string()), ("en".to_string(), "English".to_string())];
    if let Some(dir) = lang_dir() {
        if let Ok(rd) = std::fs::read_dir(dir) {
            for e in rd.flatten() {
                let p = e.path();
                if p.extension().map(|x| x == "lang").unwrap_or(false) {
                    let code = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                    if code == "de" || code == "en" || code.starts_with('_') {
                        continue;
                    }
                    let name = std::fs::read_to_string(&p).map(|t| parse(&t).0).unwrap_or_default();
                    out.push((code.clone(), if name.is_empty() { code } else { name }));
                }
            }
        }
    }
    out
}

pub fn set_language(code: &str) {
    let table = if code.is_empty() || code == "de" {
        None
    } else {
        let file = lang_dir().map(|d| d.join(format!("{code}.lang"))).and_then(|p| std::fs::read_to_string(p).ok());
        let text = match (file, code) {
            (Some(t), _) => Some(t),
            (None, "en") => Some(EN.to_string()),
            _ => None,
        };
        text.map(|t| {
            let (_, mut map) = parse(&t);
            // Missing entries in an edited English file fall back to the built-in ones.
            if code == "en" {
                for (k, v) in parse(EN).1 {
                    map.entry(k).or_insert(v);
                }
            }
            map
        })
    };
    *TABLE.write().unwrap() = table;
}

pub fn current_is_german() -> bool {
    TABLE.read().unwrap().is_none()
}

/// Translate a text (German source text as key).
pub fn tr(s: &str) -> String {
    match TABLE.read().unwrap().as_ref() {
        Some(t) => t.get(s).cloned().unwrap_or_else(|| s.to_string()),
        None => s.to_string(),
    }
}

/// Translate a status message; for messages with details ("Text: detail" / "Text (detail)")
/// the fixed part is translated and the detail kept.
pub fn tr_status(s: &str) -> String {
    if current_is_german() {
        return s.to_string();
    }
    let full = tr(s);
    if full != s {
        return full;
    }
    for sep in [": ", " ("] {
        if let Some(i) = s.find(sep) {
            let head = &s[..i];
            let t = tr(head);
            if t != head {
                return format!("{t}{}", &s[i..]);
            }
        }
    }
    s.to_string()
}

/// Translate a text with `{name}` placeholders.
pub fn tf(template: &str, args: &[(&str, &dyn std::fmt::Display)]) -> String {
    let mut out = tr(template);
    for (k, v) in args {
        out = out.replace(&format!("{{{k}}}"), &v.to_string());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn english() {
        set_language("en");
        assert_eq!(tr("Übersicht"), "Overview");
        assert_eq!(tf("Aufnahme gestartet: {n}", &[("n", &"Hof")]), "Recording started: Hof");
        assert_eq!(tr("gibt es nicht"), "gibt es nicht");
        assert_eq!(tr(" Spalten"), " columns");
        assert_eq!(tr_status("H.265 braucht ffmpeg: x"), "H.265 needs ffmpeg: x");
        set_language("de");
        assert_eq!(tr("Übersicht"), "Übersicht");
    }
}
