//! Window control that also works while egui is not drawing (window hidden in the tray):
//! show/hide/bring-to-front straight through the OS, single instance, autostart.

use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

static HWND: AtomicIsize = AtomicIsize::new(0);
static HIDDEN: AtomicBool = AtomicBool::new(false);

pub const WINDOW_TITLE: &str = "NapCam";

pub fn set_hwnd(h: isize) {
    HWND.store(h, Ordering::Relaxed);
}

pub fn set_hidden_flag(v: bool) {
    HIDDEN.store(v, Ordering::Relaxed);
}

#[cfg(windows)]
mod imp {
    use super::*;
    use windows_sys::Win32::Foundation::HWND as WHWND;
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{keybd_event, KEYEVENTF_KEYUP, VK_MENU};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    fn hwnd() -> Option<WHWND> {
        let h = HWND.load(Ordering::Relaxed);
        if h == 0 {
            None
        } else {
            Some(h as WHWND)
        }
    }

    pub fn hide() {
        if let Some(h) = hwnd() {
            unsafe {
                ShowWindow(h, SW_HIDE);
            }
        }
        set_hidden_flag(true);
    }

    pub fn show() {
        if let Some(h) = hwnd() {
            unsafe {
                if IsIconic(h) != 0 {
                    ShowWindow(h, SW_RESTORE);
                } else {
                    ShowWindow(h, SW_SHOW);
                }
            }
        }
        set_hidden_flag(false);
    }

    /// Show and force to the foreground (works around the foreground lock).
    pub fn bring_to_front() {
        show();
        let Some(h) = hwnd() else { return };
        unsafe {
            let fg = GetForegroundWindow();
            let fg_thread = GetWindowThreadProcessId(fg, std::ptr::null_mut());
            let me = GetCurrentThreadId();
            // A synthetic ALT press allows SetForegroundWindow from a background process.
            keybd_event(VK_MENU as u8, 0, 0, 0);
            keybd_event(VK_MENU as u8, 0, KEYEVENTF_KEYUP, 0);
            if fg_thread != 0 && fg_thread != me {
                windows_sys::Win32::System::Threading::AttachThreadInput(me, fg_thread, 1);
            }
            SetWindowPos(h, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW);
            SetWindowPos(h, HWND_NOTOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW);
            BringWindowToTop(h);
            SetForegroundWindow(h);
            if fg_thread != 0 && fg_thread != me {
                windows_sys::Win32::System::Threading::AttachThreadInput(me, fg_thread, 0);
            }
        }
    }

    pub fn is_minimized() -> bool {
        hwnd().map(|h| unsafe { IsIconic(h) != 0 }).unwrap_or(false)
    }

    pub fn is_visible() -> bool {
        hwnd().map(|h| unsafe { IsWindowVisible(h) != 0 }).unwrap_or(true)
    }

    pub fn is_foreground() -> bool {
        hwnd().map(|h| unsafe { GetForegroundWindow() == h }).unwrap_or(true)
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// If the running instance is an older build (or its program file is gone, e.g. after a
    /// rebuild), close it so the new version takes over. Returns true when it was replaced.
    unsafe fn replace_older_instance(other: WHWND) -> bool {
        use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
        use windows_sys::Win32::System::Threading::{
            OpenProcess, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION,
            PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
        };
        let mut pid = 0u32;
        GetWindowThreadProcessId(other, &mut pid);
        if pid == 0 || pid == std::process::id() {
            return false;
        }
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, 0, pid);
        if h.is_null() {
            return false;
        }
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        let other_path = if QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len) != 0 {
            Some(std::path::PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])))
        } else {
            None
        };
        let mtime = |p: &std::path::Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
        let me = std::env::current_exe().ok();
        let my_time = me.as_deref().and_then(mtime);
        // When the other process was started.
        let started = {
            use windows_sys::Win32::Foundation::FILETIME;
            use windows_sys::Win32::System::Threading::GetProcessTimes;
            let z = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
            let (mut c, mut e, mut k, mut u) = (z, z, z, z);
            if GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u) != 0 {
                let t = ((c.dwHighDateTime as u64) << 32) | c.dwLowDateTime as u64; // 100 ns since 1601
                let unix_100ns = t.saturating_sub(116_444_736_000_000_000);
                Some(std::time::UNIX_EPOCH + std::time::Duration::from_nanos(unix_100ns * 100))
            } else {
                None
            }
        };
        let older = match &other_path {
            Some(op) => match mtime(op) {
                None => true, // program file deleted
                // The file was rebuilt after that process started, or our program is newer.
                Some(t) => started.map(|s| t > s).unwrap_or(false) || my_time.map(|m| t < m).unwrap_or(false),
            },
            None => false,
        };
        let _ = &me;
        let mut replaced = false;
        if older {
            TerminateProcess(h, 0);
            replaced = WaitForSingleObject(h, 3000) == WAIT_OBJECT_0;
        }
        CloseHandle(h);
        replaced
    }

    /// Returns false if another instance runs (and brings that one to the front).
    /// Window program: command line tools write into the console they were started from
    /// (if the output is not redirected anyway).
    pub fn attach_console() {
        use windows_sys::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
        use windows_sys::Win32::System::Console::{AttachConsole, GetStdHandle, SetStdHandle, ATTACH_PARENT_PROCESS, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE};
        unsafe {
            if AttachConsole(ATTACH_PARENT_PROCESS) == 0 {
                return;
            }
            for std in [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
                let h = GetStdHandle(std);
                if h.is_null() || h == INVALID_HANDLE_VALUE {
                    let name = wide("CONOUT$");
                    let nh = CreateFileW(name.as_ptr(), GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut());
                    if nh != INVALID_HANDLE_VALUE {
                        SetStdHandle(std, nh);
                    }
                }
            }
        }
    }

    fn process_dir(pid: u32) -> Option<String> {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION};
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return None;
            }
            let mut buf = vec![0u16; 1024];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len) != 0;
            CloseHandle(h);
            if !ok {
                return None;
            }
            let p = std::path::PathBuf::from(String::from_utf16_lossy(&buf[..len as usize]));
            p.parent().map(|d| d.to_string_lossy().to_lowercase())
        }
    }

    struct FindCtx {
        dir: String,
        found: isize,
    }

    unsafe extern "system" fn find_cb(h: WHWND, l: isize) -> i32 {
        let ctx = &mut *(l as *mut FindCtx);
        let mut buf = [0u16; 64];
        let n = GetWindowTextW(h, buf.as_mut_ptr(), 64);
        if n > 0 && String::from_utf16_lossy(&buf[..n as usize]) == WINDOW_TITLE {
            let mut pid = 0u32;
            GetWindowThreadProcessId(h, &mut pid);
            if pid != 0 && pid != std::process::id() && process_dir(pid).as_deref() == Some(ctx.dir.as_str()) {
                ctx.found = h as isize;
                return 0;
            }
        }
        1
    }

    /// The window of the other NapCam that runs from the same folder.
    fn other_window() -> Option<WHWND> {
        let dir = std::env::current_exe().ok()?.parent()?.to_string_lossy().to_lowercase();
        let mut ctx = FindCtx { dir, found: 0 };
        unsafe {
            EnumWindows(Some(find_cb), &mut ctx as *mut FindCtx as isize);
        }
        if ctx.found == 0 {
            None
        } else {
            Some(ctx.found as WHWND)
        }
    }

    /// One NapCam per program folder: a second copy in another folder (e.g. a demo
    /// installation) runs alongside.
    pub fn single_instance() -> bool {
        use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
        use windows_sys::Win32::System::Threading::CreateMutexW;
        let key: u64 = std::env::current_exe()
            .ok()
            .and_then(|e| e.parent().map(|p| p.to_string_lossy().to_lowercase()))
            .unwrap_or_default()
            .bytes()
            .fold(0xcbf29ce484222325, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
        unsafe {
            let name = wide(&format!("Local\\NapCam_{key:016x}"));
            let m = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
            if !m.is_null() && GetLastError() == ERROR_ALREADY_EXISTS {
                let other = other_window().unwrap_or(std::ptr::null_mut());
                if !other.is_null() && replace_older_instance(other) {
                    return true;
                }
                if !other.is_null() {
                    ShowWindow(other, SW_SHOW);
                    if IsIconic(other) != 0 {
                        ShowWindow(other, SW_RESTORE);
                    }
                    SetForegroundWindow(other);
                }
                return false;
            }
            // Leak the handle: held for the life of the process.
            true
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;
    pub fn hide() {
        set_hidden_flag(true);
    }
    pub fn show() {
        set_hidden_flag(false);
    }
    pub fn bring_to_front() {
        show();
    }
    pub fn is_minimized() -> bool {
        false
    }
    pub fn is_visible() -> bool {
        !HIDDEN.load(Ordering::Relaxed)
    }
    pub fn is_foreground() -> bool {
        true
    }
    pub fn single_instance() -> bool {
        true
    }
    pub fn attach_console() {}
}

pub use imp::*;

const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

pub fn autostart_enabled() -> bool {
    #[cfg(windows)]
    {
        // "CamView" = entry of versions before the rename.
        return ["NapCam", "CamView"].iter().any(|name| {
            let mut cmd = std::process::Command::new("reg");
            cmd.args(["query", RUN_KEY, "/v", name]);
            no_window(&mut cmd);
            cmd.output().map(|o| o.status.success()).unwrap_or(false)
        });
    }
    #[allow(unreachable_code)]
    false
}

pub fn set_autostart(on: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut cmd = std::process::Command::new("reg");
        // Entry of versions before the rename (CamView): replaced by the new one.
        let mut old = std::process::Command::new("reg");
        old.args(["delete", RUN_KEY, "/v", "CamView", "/f"]);
        no_window(&mut old);
        let _ = old.output();
        if on {
            cmd.args(["add", RUN_KEY, "/v", "NapCam", "/t", "REG_SZ", "/d", &format!("\"{}\" --tray", exe.display()), "/f"]);
        } else {
            cmd.args(["delete", RUN_KEY, "/v", "NapCam", "/f"]);
        }
        no_window(&mut cmd);
        let out = cmd.output().map_err(|e| e.to_string())?;
        if !out.status.success() && on {
            return Err(String::from_utf8_lossy(&out.stderr).into_owned());
        }
        return Ok(());
    }
    #[allow(unreachable_code)]
    {
        let _ = on;
        Err("nur unter Windows".into())
    }
}

#[cfg(windows)]
fn no_window(cmd: &mut std::process::Command) {
    use std::os::windows::process::CommandExt;
    cmd.creation_flags(0x0800_0000);
}

/// Open a web page in the default browser.
pub fn open_url(url: &str) {
    #[cfg(windows)]
    {
        let mut cmd = std::process::Command::new("rundll32");
        cmd.args(["url.dll,FileProtocolHandler", url]);
        no_window(&mut cmd);
        let _ = cmd.spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(url).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    }
}

pub fn open_folder(path: &str) {
    let _ = std::fs::create_dir_all(path);
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer").arg(path).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(path).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(path).spawn();
    }
}

/// App icon (own design, see tools/make_icon.py): the PNG closest to `size`, scaled.
pub fn icon_rgba(size: u32) -> Vec<u8> {
    const PNGS: [(u32, &[u8]); 7] = [
        (16, include_bytes!("../assets/icon_16.png")),
        (24, include_bytes!("../assets/icon_24.png")),
        (32, include_bytes!("../assets/icon_32.png")),
        (48, include_bytes!("../assets/icon_48.png")),
        (64, include_bytes!("../assets/icon_64.png")),
        (128, include_bytes!("../assets/icon_128.png")),
        (256, include_bytes!("../assets/icon_256.png")),
    ];
    let (_, bytes) = PNGS.iter().find(|(s, _)| *s >= size).copied().unwrap_or(PNGS[PNGS.len() - 1]);
    match image::load_from_memory_with_format(bytes, image::ImageFormat::Png) {
        Ok(img) => {
            let img = img.to_rgba8();
            if img.width() == size {
                img.into_raw()
            } else {
                image::imageops::resize(&img, size, size, image::imageops::FilterType::Lanczos3).into_raw()
            }
        }
        Err(_) => vec![0u8; (size * size * 4) as usize],
    }
}
