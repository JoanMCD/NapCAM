// Build date for the About box (UTC, no extra dependencies).
fn main() {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) as i64;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    println!(
        "cargo:rustc-env=NAPCAM_BUILD_DATE={:04}-{:02}-{:02} {:02}:{:02} UTC",
        y,
        m,
        d,
        rem / 3600,
        (rem % 3600) / 60
    );
    embed_icon();
    println!("cargo:rerun-if-changed=src");
    println!("cargo:rerun-if-changed=assets");
    println!("cargo:rerun-if-changed=docs");
    println!("cargo:rerun-if-changed=lang");
}

/// Windows: put the program icon into napcam.exe (Explorer, taskbar, shortcuts).
/// Uses rc.exe from the Windows SDK directly; without it the build just skips the icon.
fn embed_icon() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let manifest = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let ico = manifest.join("assets").join("napcam.ico");
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let rc_file = out.join("napcam.rc");
    let res_file = out.join("napcam.res");
    let ico_path = ico.display().to_string().replace('\\', "\\\\");
    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
    let rc = format!(
        "1 ICON \"{ico_path}\"
1 VERSIONINFO
FILEVERSION 0,1,0,0
PRODUCTVERSION 0,1,0,0
BEGIN
 BLOCK \"StringFileInfo\"
 BEGIN
  BLOCK \"040704B0\"
  BEGIN
   VALUE \"FileDescription\", \"NapCam\"
   VALUE \"ProductName\", \"NapCam\"
   VALUE \"FileVersion\", \"{version}\"
   VALUE \"ProductVersion\", \"{version}\"
  END
 END
 BLOCK \"VarFileInfo\"
 BEGIN
  VALUE \"Translation\", 0x407, 1200
 END
END
"
    );
    if std::fs::write(&rc_file, rc).is_err() {
        return;
    }
    let Some(rc_exe) = find_rc() else {
        println!("cargo:warning=rc.exe not found - program icon not embedded");
        return;
    };
    let ok = std::process::Command::new(rc_exe)
        .args(["/nologo", "/fo"])
        .arg(&res_file)
        .arg(&rc_file)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if ok {
        println!("cargo:rustc-link-arg-bins={}", res_file.display());
    } else {
        println!("cargo:warning=rc.exe failed - program icon not embedded");
    }
}

fn find_rc() -> Option<std::path::PathBuf> {
    let base = std::path::Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut versions: Vec<std::path::PathBuf> = std::fs::read_dir(base).ok()?.flatten().map(|e| e.path()).collect();
    versions.sort();
    versions.into_iter().rev().map(|v| v.join("x64").join("rc.exe")).find(|p| p.is_file())
}
