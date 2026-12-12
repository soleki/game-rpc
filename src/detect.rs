//! Foreground-window detection via Win32.

use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
    TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    GetExitCodeProcess, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetForegroundWindow, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
};

#[derive(Debug, Clone)]
pub struct DetectedApp {
    pub pid: u32,
    /// Lowercase file name, e.g. "game.exe"
    pub exe_name: String,
    pub exe_path: String,
    pub title: String,
}

/// System shells that should never trigger a prompt on their own.
/// (Checked in the app, after its own allow/block list, so a user can
/// still manually allow one of these if they really want to.)
pub const SYSTEM_IGNORE: &[&str] = &[
    "explorer.exe",
    "dwm.exe",
    "csrss.exe",
    "winlogon.exe",
    "logonui.exe",
    "lockapp.exe",
    "searchhost.exe",
    "startmenuexperiencehost.exe",
    "shellexperiencehost.exe",
    "textinputhost.exe",
    "applicationframehost.exe",
    "runtimebroker.exe",
    "sihost.exe",
    "taskhostw.exe",
    "ctfmon.exe",
    "fontdrvhost.exe",
    "wininit.exe",
    "services.exe",
    "lsass.exe",
    "securityhealthsystray.exe",
    "idle.exe",
    "system.exe",
    "registry.exe",
];

/// Smart auto-ignore: common browsers, terminals and utilities that would
/// otherwise spam the "New App Detected" prompt. Skipped unless the user
/// enables "Detect browsers & utilities" in Settings or manually adds the
/// exe via "+ Add .exe manually…".
pub const SMART_IGNORE: &[&str] = &[
    "chrome.exe",
    "msedge.exe",
    "firefox.exe",
    "brave.exe",
    "opera.exe",
    "windowsterminal.exe",
    "cmd.exe",
    "powershell.exe",
    "explorer.exe",
    "taskmgr.exe",
    "searchhost.exe",
];

pub fn is_smart_ignored(exe_name: &str) -> bool {
    SMART_IGNORE.contains(&exe_name.to_lowercase().as_str())
}

/// True when our own window is the foreground window (detector returns
/// None for it, same as desktop — this distinguishes the two for
/// blur detection).
pub fn foreground_is_own_window() -> bool {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid as *mut u32));
        pid != 0 && pid == std::process::id()
    }
}

pub fn is_system_ignored(exe_name: &str) -> bool {
    let n = exe_name.to_lowercase();
    if SYSTEM_IGNORE.contains(&n.as_str()) {
        return true;
    }
    // Discord itself (any variant) and distributor shells with no window meaning.
    n == "discord.exe" || n.starts_with("discord") && n.ends_with(".exe")
}

fn window_text(hwnd: windows::Win32::Foundation::HWND) -> String {
    let mut buf = [0u16; 1024];
    let len = unsafe { GetWindowTextW(hwnd, &mut buf) };
    if len <= 0 {
        return String::new();
    }
    let len = (len as usize).min(buf.len());
    String::from_utf16_lossy(&buf[..len]).trim().to_string()
}

fn window_class(hwnd: windows::Win32::Foundation::HWND) -> String {
    let mut buf = [0u16; 256];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) };
    if len <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..len as usize])
}

fn process_path(pid: u32) -> Option<String> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut size = buf.len() as u32;
        let res = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_FORMAT(0),
            windows::core::PWSTR(buf.as_mut_ptr()),
            &mut size,
        );
        let _ = CloseHandle(handle);
        res.ok()?;
        Some(String::from_utf16_lossy(&buf[..size as usize]))
    }
}

pub fn process_alive(pid: u32) -> bool {
    unsafe {
        match OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            Ok(handle) => {
                let mut code = 0u32;
                let ok = GetExitCodeProcess(handle, &mut code).is_ok();
                let _ = CloseHandle(handle);
                ok && code == 259 // STILL_ACTIVE
            }
            Err(_) => false,
        }
    }
}

/// First running PID whose exe file name matches (case-insensitive).
/// Used to follow multi-process launchers whose tracked PID exits while
/// sibling processes (the actual game) keep running.
pub fn find_pid_by_exe_name(exe_name: &str) -> Option<u32> {
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut entry = PROCESSENTRY32W::default();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut found = None;
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                let end = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let name = String::from_utf16_lossy(&entry.szExeFile[..end]);
                if name.eq_ignore_ascii_case(exe_name) {
                    found = Some(entry.th32ProcessID);
                    break;
                }
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
        found
    }
}

/// Returns the foreground app, or None for desktop / our own window / no window.
pub fn foreground_app() -> Option<DetectedApp> {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() || !IsWindowVisible(hwnd).as_bool() {
            return None;
        }
        let class = window_class(hwnd);
        if matches!(class.as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "DV2ControlHost") {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid as *mut u32));
        if pid == 0 || pid == std::process::id() {
            return None;
        }
        let exe_path = process_path(pid)?;
        let exe_name = std::path::Path::new(&exe_path)
            .file_name()
            .map(|s| s.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if exe_name.is_empty() {
            return None;
        }
        Some(DetectedApp {
            pid,
            exe_name,
            exe_path,
            title: window_text(hwnd),
        })
    }
}

/// Turn an exe file stem into something readable: "ELDENRING" stays handled by title,
/// "my_game-Win64-Shipping" -> "My Game Win64 Shipping" -> drops junk tokens.
pub fn humanize_exe_stem(exe_name: &str) -> String {
    let stem = exe_name.strip_suffix(".exe").unwrap_or(exe_name);
    let mut words: Vec<String> = Vec::new();
    let mut cur = String::new();
    let chars: Vec<char> = stem.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        if c == '_' || c == '-' || c == '.' {
            if !cur.is_empty() {
                let up = cur.chars().all(|x| x.is_uppercase() || x.is_numeric());
                words.push(if up { cur.clone() } else { title_word(&cur) });
                cur.clear();
            }
            continue;
        }
        let boundary = c.is_uppercase()
            && !cur.is_empty()
            && i > 0
            && (chars[i - 1].is_lowercase() || chars[i - 1].is_numeric());
        if boundary {
            words.push(title_word(&cur));
            cur.clear();
        }
        cur.push(c);
    }
    if !cur.is_empty() {
        let up = cur.chars().all(|x| x.is_uppercase() || x.is_numeric());
        words.push(if up { cur.clone() } else { title_word(&cur) });
    }
    let junk = ["win64", "win32", "x64", "x86", "shipping", "shipping64", "ue4", "ue5", "client"];
    words.retain(|w| !junk.contains(&w.to_lowercase().as_str()));
    if words.is_empty() {
        stem.to_string()
    } else {
        words.join(" ")
    }
}

fn title_word(w: &str) -> String {
    let mut cs = w.chars();
    match cs.next() {
        Some(f) => f.to_uppercase().collect::<String>() + cs.as_str(),
        None => String::new(),
    }
}

/// Best default display name for a detected app.
pub fn default_display_name(title: &str, exe_name: &str) -> String {
    let t = title.trim();
    if !t.is_empty() {
        // Strip well-known window-title trailers.
        let mut name = t.to_string();
        for trailer in [
            " - Steam",
            " — Steam",
            " - Epic Games Launcher",
            " - Epic Games",
            " - GOG Galaxy",
            " (Running)",
            " - Discord",
        ] {
            if let Some(stripped) = name.strip_suffix(trailer) {
                name = stripped.trim().to_string();
            }
        }
        if !name.is_empty() {
            let trimmed: String = name.chars().take(64).collect();
            return trimmed;
        }
    }
    humanize_exe_stem(exe_name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smart_ignore_list() {
        for exe in [
            "chrome.exe",
            "MsEdge.exe",
            "firefox.exe",
            "brave.exe",
            "opera.exe",
            "WindowsTerminal.exe",
            "cmd.exe",
            "powershell.exe",
            "explorer.exe",
            "Taskmgr.exe",
            "SearchHost.exe",
        ] {
            assert!(is_smart_ignored(exe), "{exe} should be smart-ignored");
        }
        assert!(!is_smart_ignored("eldenring.exe"));
        assert!(!is_smart_ignored("steam.exe"));
    }

    #[test]
    fn humanizes() {
        assert_eq!(humanize_exe_stem("eldenring.exe"), "Eldenring");
        assert_eq!(humanize_exe_stem("MyGame-Win64-Shipping.exe"), "My Game");
        assert_eq!(humanize_exe_stem("hogwarts_legacy.exe"), "Hogwarts Legacy");
    }

    #[test]
    #[ignore = "manual probe of the live foreground window"]
    fn probe_foreground() {
        let fg = foreground_app();
        println!("foreground: {fg:?}");
        match &fg {
            Some(a) => {
                println!(
                    "exe={} ignored={} name={}",
                    a.exe_name,
                    is_system_ignored(&a.exe_name),
                    default_display_name(&a.title, &a.exe_name)
                );
                assert!(!a.exe_name.is_empty());
            }
            None => println!("no foreground app (desktop/own/no window)"),
        }
    }

    #[test]
    #[ignore = "live process snapshot"]
    fn finds_running_process_by_exe_name() {
        assert!(find_pid_by_exe_name("explorer.exe").is_some());
        assert!(find_pid_by_exe_name("definitely-not-running-12345.exe").is_none());
    }

    #[test]
    fn title_preferred() {
        assert_eq!(
            default_display_name("ELDEN RING", "eldenring.exe"),
            "ELDEN RING"
        );
        assert_eq!(
            default_display_name("Some Game - Steam", "game.exe"),
            "Some Game"
        );
        assert_eq!(default_display_name("", "my_game.exe"), "My Game");
    }
}
