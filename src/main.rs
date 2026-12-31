#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod detect;
mod discord;
mod bridge;
mod icon;
mod steam;
mod update;
mod upload;

use config::{AppEntry, Config, Mode};
use detect::DetectedApp;
use discord::{DiscordCmd, PresenceData};
use eframe::egui::{self, Context, RichText, ViewportCommand};
use std::collections::{HashMap, HashSet};
use std::net::TcpListener;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn format_elapsed(start_secs: i64) -> String {
    let s = (now_secs() - start_secs).max(0);
    let (h, m, sec) = (s / 3600, (s % 3600) / 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{sec:02}")
    } else {
        format!("{m}:{sec:02}")
    }
}

// NOTE: intentionally no bring-to-front/focus-stealing helper. Detection
// prompts never pop the window to the front (and never synthesize keys —
// an earlier Alt-press trick triggered users' Alt-bound hotkeys).

// ---------------------------------------------------------------------------
// Discord-inspired dark theme helpers
// ---------------------------------------------------------------------------

fn col(r: u8, g: u8, b: u8) -> egui::Color32 {
    egui::Color32::from_rgb(r, g, b)
}

fn discord_visuals() -> egui::Visuals {
    let mut v = egui::Visuals::dark();
    v.panel_fill = col(0x1e, 0x1f, 0x22);
    v.window_fill = col(0x2b, 0x2d, 0x31);
    v.extreme_bg_color = col(0x11, 0x12, 0x14);
    v.faint_bg_color = col(0x2b, 0x2d, 0x31);
    v.code_bg_color = col(0x11, 0x12, 0x14);
    v.window_stroke = egui::Stroke::new(1.0, col(0x23, 0x24, 0x26));
    let rounding = egui::Rounding::same(8.0);
    let hairline = egui::Stroke::new(1.0, col(0x3f, 0x41, 0x47));
    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.rounding = rounding;
        w.bg_stroke = hairline;
    }
    v.widgets.noninteractive.bg_fill = col(0x2b, 0x2d, 0x31);
    v.widgets.inactive.bg_fill = col(0x31, 0x33, 0x38);
    v.widgets.hovered.bg_fill = col(0x3a, 0x3d, 0x42);
    v.widgets.active.bg_fill = col(0x58, 0x65, 0xf2);
    v.widgets.open.bg_fill = col(0x31, 0x33, 0x38);
    v.selection.bg_fill = col(0x58, 0x65, 0xf2);
    v.selection.stroke = egui::Stroke::new(1.0, col(0x58, 0x65, 0xf2));
    v
}

fn card_frame() -> egui::Frame {
    egui::Frame::default()
        .fill(col(0x2b, 0x2d, 0x31))
        .rounding(egui::Rounding::same(8.0))
        .stroke(egui::Stroke::new(1.0, col(0x3f, 0x41, 0x47)))
        .inner_margin(egui::Margin::same(12.0))
        // Equal side padding (6px): unlike the table below there is
        // no scrollbar reserve up here, so symmetric margins keep
        // the card centered in the window.
        .outer_margin(egui::Margin {
            left: 6.0,
            right: 6.0,
            top: 0.0,
            bottom: 0.0,
        })
}

fn pill_frame(fill: egui::Color32) -> egui::Frame {
    egui::Frame::default()
        .fill(fill)
        .rounding(egui::Rounding::same(10.0))
        .inner_margin(egui::Margin::symmetric(8.0, 3.0))
}

/// Emerald on/off switch (custom, egui has no built-in switch widget).
fn toggle_switch(ui: &mut egui::Ui, on: &mut bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(38.0, 22.0), egui::Sense::click());
    if resp.clicked() {
        *on = !*on;
    }
    let bg = if *on {
        col(0x23, 0xa5, 0x5a)
    } else {
        col(0x4b, 0x4e, 0x55)
    };
    let painter = ui.painter();
    painter.rect_filled(rect, egui::Rounding::same(11.0), bg);
    let cx = if *on { rect.right() - 11.0 } else { rect.left() + 11.0 };
    painter.circle_filled(egui::pos2(cx, rect.center().y), 8.0, egui::Color32::WHITE);
    resp.on_hover_text(if *on { "On — click to hide" } else { "Off — click to show" })
}

/// Settings row: muted label left, emerald toggle switch right.
/// Returns true when the switch was clicked (value already flipped).
fn settings_toggle(ui: &mut egui::Ui, label: &str, value: &mut bool) -> bool {
    let mut clicked = false;
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).color(col(0xb5, 0xba, 0xc1)).size(13.0));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            clicked = toggle_switch(ui, value).clicked();
        });
    });
    clicked
}

fn section_heading(ui: &mut egui::Ui, text: &str) {
    ui.label(
        RichText::new(text)
            .strong()
            .color(col(0xf2, 0xf3, 0xf5))
            .size(14.0),
    );
}

/// Single-line label that scrolls right-to-left (marquee) when the text
/// is wider than the available space, instead of wrapping — but only
/// animates while hovered (pauses at both ends); otherwise the start
/// of the text is shown static. Keeps table rows a uniform height.
fn marquee_label(
    ui: &mut egui::Ui,
    text: &str,
    font_id: egui::FontId,
    color: egui::Color32,
    speed_px_per_sec: f32,
    _phase_seed: f64,
) -> egui::Response {
    let available_w = ui.available_width().max(10.0);
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), font_id, color);
    let text_w = galley.rect.width();
    let line_h = galley.rect.height().max(1.0);
    let cell_w = available_w.min(text_w).max(1.0);
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(cell_w, line_h), egui::Sense::hover());
    if text_w <= available_w {
        ui.painter().galley(rect.min, galley, color);
    } else {
        // Only animate while hovered; otherwise show the start static.
        // The scroll starts from the beginning when the hover begins
        // (hover-start time kept in temp widget state; it is collected
        // again as soon as the widget is no longer hovered/visible).
        let now = ui.ctx().input(|i| i.time);
        let hovered = resp.hovered();
        let started = if hovered {
            ui.ctx().data_mut(|d| match d.get_temp::<f64>(resp.id) {
                Some(t) => t,
                None => {
                    d.insert_temp(resp.id, now);
                    now
                }
            })
        } else {
            now
        };
        let max_offset = text_w - available_w;
        let scroll_secs = (max_offset / speed_px_per_sec) as f64;
        let pause = 1.2f64;
        let cycle = pause + scroll_secs + pause;
        let phase = (now - started) % cycle;
        let offset = if !hovered || phase < pause {
            0.0
        } else if phase < pause + scroll_secs {
            ((phase - pause) * speed_px_per_sec as f64) as f32
        } else {
            max_offset
        };
        let clipped = ui.painter().with_clip_rect(rect);
        clipped.galley(
            egui::pos2(rect.min.x - offset, rect.min.y),
            galley,
            color,
        );
        if hovered {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(33));
        }
    }
    resp
}

/// Search box with a magnifying-glass icon inside on the right; the
/// hint/typed text is left-aligned at the box's left edge, vertically
/// centered in the box.
fn search_field(
    ui: &mut egui::Ui,
    text: &mut String,
    desired_width: f32,
) -> egui::Response {
    let resp = ui.add(
        egui::TextEdit::singleline(text)
            .desired_width(desired_width)
            .margin(egui::Margin {
                left: 8.0,
                right: 26.0,
                top: 4.0,
                bottom: 4.0,
            })
            .hint_text("Search"),
    );
    let rect = resp.rect;
    // resp.rect is the inner text rect; the box's right edge is one
    // right-margin (26px) further right. Sit the icon a little
    // inside that edge, with a small padding to its right.
    let icon_c = egui::pos2(rect.right() + 26.0 - 14.0, rect.center().y - 1.75);
    let stroke = egui::Stroke::new(1.6, col(0x80, 0x84, 0x8e));
    let painter = ui.painter();
    painter.circle_stroke(icon_c, 4.5, stroke);
    painter.line_segment(
        [
            egui::pos2(icon_c.x + 3.2, icon_c.y + 3.2),
            egui::pos2(icon_c.x + 7.0, icon_c.y + 7.0),
        ],
        egui::Stroke::new(1.8, col(0x80, 0x84, 0x8e)),
    );
    resp
}

fn truncate(s: &str, max: usize) -> String {
    let trimmed = s.trim();
    if trimmed.chars().count() <= max {
        trimmed.to_string()
    } else {
        format!("{}…", trimmed.chars().take(max.saturating_sub(1)).collect::<String>())
    }
}

/// Find the main window by title (used for native cloak show/hide).
fn find_main_window() -> Option<windows::Win32::Foundation::HWND> {
    use windows::Win32::UI::WindowsAndMessaging::FindWindowW;
    let wide: Vec<u16> = "Game RPC"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    unsafe { FindWindowW(None, windows::core::PCWSTR(wide.as_ptr())).ok() }
}

/// Hide/show via DWM cloak instead of SW_HIDE: the window stays
/// WS_VISIBLE so winit keeps delivering frames (foreground detection
/// polling continues while tray-hidden), but DWM removes it from the
/// screen, taskbar, and Alt-Tab. SW_HIDE suspends frames entirely.
fn set_window_cloaked(hwnd: windows::Win32::Foundation::HWND, cloaked: bool) {
    use windows::Win32::Foundation::BOOL;
    use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_CLOAK};
    let val = BOOL(if cloaked { 1 } else { 0 });
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_CLOAK,
            &val as *const BOOL as *const std::ffi::c_void,
            std::mem::size_of::<BOOL>() as u32,
        );
    }
    // Cloaking alone leaves the taskbar button. While cloaked, also set
    // WS_EX_TOOLWINDOW (drops the taskbar button; window stays visible
    // to Win32 so frames/polling continue) and clear WS_EX_APPWINDOW;
    // reverse both when shown again.
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongW, SetWindowLongW, SetWindowPos, GWL_EXSTYLE,
        SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
        WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
    };
    unsafe {
        let cur = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        let new_style = if cloaked {
            (cur | WS_EX_TOOLWINDOW.0) & !WS_EX_APPWINDOW.0
        } else {
            (cur & !WS_EX_TOOLWINDOW.0) | WS_EX_APPWINDOW.0
        };
        if new_style != cur {
            let _ = SetWindowLongW(hwnd, GWL_EXSTYLE, new_style as i32);
            let _ = SetWindowPos(
                hwnd,
                windows::Win32::Foundation::HWND::default(),
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
}

fn tray_log(msg: &str) {
    use std::io::Write as _;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(std::env::temp_dir().join("gamerpc-tray.log"))
    {
        let _ = writeln!(f, "t={} {msg}", now_secs());
    }
}

/// Upload an icon to Catbox (returns the file URL). Portal-asset
/// uploads were removed: assets registered via the bot API did not
/// reliably render in Discord clients (profile showed the generic
/// placeholder), while external URLs render correctly on profiles.
fn upload_icon_best(
    png: &[u8],
    filename: &str,
    _asset_key: &str,
    _app_id: &str,
    _bot_token: &str,
) -> Option<String> {
    upload::upload_image_to_catbox(png, filename)
}

/// Spawn per-entry exe-icon re-uploads (portal-preferred) whose results
/// arrive on the upload channel and are applied by drain_uploads.
fn spawn_portal_migrations(
    upload_tx: &Sender<UploadResult>,
    app_id: &str,
    bot_token: &str,
    targets: Vec<(String, String)>,
) {
    for (exe_name, exe_path) in targets {
        let tx = upload_tx.clone();
        let portal_app_id = app_id.to_string();
        let portal_token = bot_token.to_string();
        std::thread::spawn(move || {
            if let Some(url) =
                icon::extract_best_icon_rgba(&exe_path).and_then(|(rgba, w, h)| {
                    let png = icon::png_bytes(&rgba, w, h);
                    let stem: String = exe_name
                        .trim_end_matches(".exe")
                        .chars()
                        .map(|c| {
                            if c.is_alphanumeric() || c == '-' || c == '_' {
                                c
                            } else {
                                '_'
                            }
                        })
                        .collect();
                    upload_icon_best(
                        &png,
                        &format!("{stem}-icon.png"),
                        &stem,
                        &portal_app_id,
                        &portal_token,
                    )
                })
            {
                let _ = tx.send(UploadResult {
                    exe_name: exe_name.clone(),
                    url: Some(url),
                });
            }
        });
    }
}

/// Parse `--apply-update <downloaded> <current> <parent_pid>` argv.
fn parse_updater_args(args: &[String]) -> Option<(std::path::PathBuf, std::path::PathBuf, u32)> {
    if args.len() >= 5 && args[1] == "--apply-update" {
        let parent_pid = args[4].parse().ok()?;
        Some((
            std::path::PathBuf::from(&args[2]),
            std::path::PathBuf::from(&args[3]),
            parent_pid,
        ))
    } else {
        None
    }
}

fn open_url(url: &str) {
    let _ = Command::new("rundll32")
        .args(["url.dll,FileProtocolHandler", url])
        .spawn();
}

fn set_autostart(enabled: bool) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
    let status = if enabled {
        let value = format!("\"{}\" --tray", exe.display());
        Command::new("reg")
            .args(["add", key, "/v", "GameRPC", "/t", "REG_SZ", "/d", &value, "/f"])
            .status()
    } else {
        Command::new("reg")
            .args(["delete", key, "/v", "GameRPC", "/f"])
            .status()
    };
    match status {
        Ok(s) if s.success() => Ok(()),
        _ => Err("Could not update the Windows startup registry key".to_string()),
    }
}

fn already_running_box() {
    use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONINFORMATION, MB_OK};
    let text: Vec<u16> = "Game RPC is already running.\n\nLook for its icon in the system tray (click the ^ arrow near the clock), or right-click it > Quit."
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let caption: Vec<u16> = "Game RPC".encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let _ = MessageBoxW(
            windows::Win32::Foundation::HWND(std::ptr::null_mut()),
            windows::core::PCWSTR(text.as_ptr()),
            windows::core::PCWSTR(caption.as_ptr()),
            MB_OK | MB_ICONINFORMATION,
        );
    }
}

/// Simple procedural icon: blurple rounded square + white gamepad-ish pill.
fn make_icon_rgba(size: u32) -> (Vec<u8>, u32, u32) {
    let s = size as f32;
    let mut px = vec![0u8; (size * size * 4) as usize];
    for y in 0..size as i32 {
        for x in 0..size as i32 {
            let nx = (x as f32 / s) * 2.0 - 1.0;
            let ny = (y as f32 / s) * 2.0 - 1.0;
            // Rounded box SDF (half=0.85, corner radius 0.45)
            let (bx, by, r) = (0.85f32, 0.85f32, 0.45f32);
            let qx = nx.abs() - (bx - r);
            let qy = ny.abs() - (by - r);
            let d = ((qx.max(0.0)).powi(2) + (qy.max(0.0)).powi(2)).sqrt()
                + qx.max(qy).min(0.0)
                - r;
            if d > 0.0 {
                continue;
            }
            let mut col = [88u8, 101u8, 242u8, 255u8]; // Discord blurple
            // White gamepad pill
            let ex = (nx - 0.0) / 0.60;
            let ey = (ny - 0.06) / 0.40;
            if ex * ex + ey * ey <= 1.0 {
                col = [255, 255, 255, 255];
                // D-pad (left, blurple)
                let dpad_v = (nx + 0.32).abs() < 0.075 && (ny - 0.06).abs() < 0.19;
                let dpad_h = (ny - 0.06).abs() < 0.075 && (nx + 0.32).abs() < 0.19;
                // Buttons (right, blurple)
                let b1 = (nx - 0.26).powi(2) + (ny + 0.10).powi(2) < 0.075f32.powi(2);
                let b2 = (nx - 0.42).powi(2) + (ny - 0.06).powi(2) < 0.075f32.powi(2);
                if dpad_v || dpad_h || b1 || b2 {
                    col = [88, 101, 242, 255];
                    let _ = col;
                }
            }
            let i = ((y as u32 * size + x as u32) * 4) as usize;
            px[i..i + 4].copy_from_slice(&col);
        }
    }
    (px, size, size)
}

// ---------------------------------------------------------------------------
// App state
// ---------------------------------------------------------------------------

/// Actions routed through the UI loop. Show/hide and Quit are handled
/// directly by the tray thread (viewport commands wake the loop even
/// while hidden); only Pause needs the App's state, so it comes here.
#[derive(Clone)]
enum TrayAction {
    TogglePause,
}

struct SteamResult {
    exe_name: String,
    url: Option<String>,
    force_replace: bool,
}

/// Bridge presence state shared between the tray thread (which processes
/// bridge events even while the window is hidden) and the UI thread.
#[derive(Default)]
struct BridgeShared {
    active: bool,
    custom_active: bool,
    /// User stopped NHentai broadcasting from the Managed list row:
    /// later bridge events still update the stored title/status/image
    /// (so the row stays current) but are not published to Discord.
    stopped: bool,
    started_secs: i64,
    title: String,
    status: String,
    image: String,
    url: String,
    page_url: String,
    last_at: Option<Instant>,
}

/// Downloaded+decoded NHentai cover thumbnail for the Managed list row.
struct BridgeThumbResult {
    url: String,
    rgba: Option<(Vec<u8>, u32, u32)>,
}

/// Snapshot of bridge Settings fields, refreshed by the UI whenever they
/// change, so the tray thread can apply events without owning Config.
#[derive(Clone)]
struct BridgeCfg {
    enabled: bool,
    token: String,
    details_template: String,
    state_template: String,
    show_elapsed: bool,
}

fn bridge_cfg_from_config(c: &Config) -> BridgeCfg {
    BridgeCfg {
        enabled: c.bridge_enabled,
        token: c.bridge_token.clone(),
        details_template: c.bridge_details_template.clone(),
        state_template: c.bridge_state_template.clone(),
        show_elapsed: c.bridge_show_elapsed,
    }
}

/// Apply one bridge event on the tray thread: validate, compose the
/// presence from templates, and send it to the Discord thread.
fn process_bridge_event(
    ev: bridge::BridgeEvent,
    shared: &std::sync::Arc<std::sync::Mutex<BridgeShared>>,
    cfg_snapshot: &std::sync::Arc<std::sync::Mutex<BridgeCfg>>,
    discord_tx: &Sender<DiscordCmd>,
) {
    let cfg = cfg_snapshot
        .lock()
        .map(|g| g.clone())
        .unwrap_or_else(|e| e.into_inner().clone());
    if !cfg.enabled {
        return;
    }
    let expected = cfg.token.trim();
    if !expected.is_empty() && ev.token.trim() != expected {
        tray_log("bridge rejected: bad token");
        return;
    }
    let mut sh = shared
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if ev.clear {
        if sh.active {
            sh.active = false;
            sh.last_at = None;
            drop(sh);
            let _ = discord_tx.send(DiscordCmd::Clear);
            tray_log("bridge clear event");
        }
        return;
    }
    let title = ev.title.trim().to_string();
    if title.is_empty() || sh.custom_active {
        return;
    }
    let (gallery_link, page_link) = nhentai_links(&ev.url);
    if sh.stopped {
        // Broadcast stopped from the app: track the latest title/status/
        // image for the Managed list row, but publish nothing.
        if sh.title != title {
            sh.started_secs = now_secs();
        }
        sh.title = title;
        sh.status = ev.status.clone();
        sh.image = ev.image.clone();
        sh.url = gallery_link;
        sh.page_url = page_link;
        drop(sh);
        tray_log("bridge event suppressed (NHentai stopped in app)");
        return;
    }
    let started = if sh.active && sh.title == title {
        sh.started_secs
    } else {
        now_secs()
    };
    sh.active = true;
    sh.title = title.clone();
    sh.status = ev.status.clone();
    sh.image = ev.image.clone();
    sh.url = gallery_link.clone();
    sh.page_url = page_link.clone();
    sh.started_secs = started;
    sh.last_at = Some(Instant::now());
    let link = gallery_link;
    let state_link = page_link;
    drop(sh);
    // "Reading" is already in the state template ("Reading · {status}");
    // don't duplicate it when the extension reports it as the status.
    let status_tpl = if ev.status == "Reading" {
        String::new()
    } else {
        ev.status.clone()
    };
    let apply_tpl = |tpl: &str| -> String {
        let s = if tpl.contains("{status}") {
            tpl.replace("{status}", &status_tpl)
        } else {
            tpl.trim().to_string()
        };
        s.trim().trim_end_matches('·').trim().to_string()
    };
    // Wave Tune layout: the title goes in `details` with details_url
    // (link_url) so Discord renders it as the main line, underlined and
    // clickable on hover. A custom details template still wins when set.
    let details_s = apply_tpl(&cfg.details_template);
    let details = if details_s.is_empty() {
        Some(title.clone())
    } else {
        Some(details_s)
    };
    let state_s = apply_tpl(&cfg.state_template);
    let state = if state_s.is_empty() {
        None
    } else {
        Some(state_s)
    };
    let large_image = if ev.image.starts_with("http") {
        Some(config::proxied_image_url(&ev.image))
    } else {
        None
    };
    let _ = discord_tx.send(DiscordCmd::Set(PresenceData {
        kind: discord::PresenceKind::Watching,
        name: Some("NHentai".to_string()),
        details,
        state,
        large_image,
        small_image: None,
        large_text: title.clone(),
        use_details_display: true,
        link_url: if link.is_empty() {
            None
        } else {
            Some(link.clone())
        },
        state_link_url: if state_link.is_empty() {
            None
        } else {
            Some(state_link)
        },
        buttons: if link.is_empty() {
            Vec::new()
        } else {
            vec![("View on NHentai".to_string(), link)]
        },
        watch: None,
        start_secs: if cfg.show_elapsed { started } else { 0 },
    }));
    tray_log(&format!("bridge presence: {title} | {}", ev.status));
}

/// Split a reported NHentai URL into (gallery URL, current-page URL):
/// title links go to https://nhentai.net/g/<id>/, the "3/39" status
/// link goes to https://nhentai.net/g/<id>/<page>/.
fn nhentai_links(raw: &str) -> (String, String) {
    let raw = raw.trim();
    if let Some(idx) = raw.find("/g/") {
        let rest = &raw[idx + 3..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() {
            let after = &rest[digits.len()..];
            let page: String = after
                .trim_start_matches('/')
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            let gallery = format!("https://nhentai.net/g/{digits}/");
            let page_url = if page.is_empty() {
                gallery.clone()
            } else {
                format!("https://nhentai.net/g/{digits}/{page}/")
            };
            return (gallery, page_url);
        }
    }
    if raw.starts_with("http") {
        (raw.to_string(), raw.to_string())
    } else {
        (String::new(), String::new())
    }
}

/// Direct cover URL for the Managed list row thumbnail. (Weserv
/// proxies reject some NHentai CDN URLs — e.g. t3.../cover.webp.webp
/// returns 400 — while fetching the CDN directly works fine.)
fn bridge_thumb_url(image: &str) -> String {
    image.to_string()
}

fn decode_image_rgba(bytes: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    let img = image::load_from_memory(bytes).ok()?;
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    Some((rgba.into_raw(), w, h))
}

/// Center-crop to a square so covers fill the same square icon slot
/// (38×38) as game exe icons instead of keeping their portrait aspect.
fn center_crop_square(rgba: Vec<u8>, w: u32, h: u32) -> (Vec<u8>, u32, u32) {
    let side = w.min(h);
    if side == 0 || w == h {
        return (rgba, w, h);
    }
    let x0 = ((w - side) / 2) as usize;
    let y0 = ((h - side) / 2) as usize;
    let stride = (w * 4) as usize;
    let mut out = Vec::with_capacity((side * side * 4) as usize);
    for y in y0..y0 + side as usize {
        let start = y * stride + x0 * 4;
        out.extend_from_slice(&rgba[start..start + (side * 4) as usize]);
    }
    (out, side, side)
}

struct UploadResult {
    exe_name: String,
    url: Option<String>,
}

enum UpdateEvent {
    Checked { tag: String, url: String },
    CheckFailed(String),
    Downloaded(Result<std::path::PathBuf, String>),
}

#[derive(Clone)]
struct Current {
    exe_name: String,
    pid: u32,
    display_name: String,
    started_secs: i64,
}

struct App {
    config: Config,
    show_settings: bool,
    app_filter: String,
    client_id_input: String,
    bridge_token_input: String,

    show_custom_window: bool,
    custom_form: config::CustomStatus,
    custom_active: bool,
    expanded_apps: HashSet<String>,
    bridge_shared: std::sync::Arc<std::sync::Mutex<BridgeShared>>,
    bridge_cfg: std::sync::Arc<std::sync::Mutex<BridgeCfg>>,
    bridge_active: bool,
    bridge_stopped: bool,
    bridge_started_secs: i64,
    bridge_title: String,
    bridge_status: String,
    bridge_image: String,
    bridge_thumb_tx: Sender<BridgeThumbResult>,
    bridge_thumb_rx: Receiver<BridgeThumbResult>,
    bridge_thumb_inflight: HashSet<String>,
    bridge_thumb_failed: HashSet<String>,
    bridge_thumb_url: String,
    notice: Option<String>,
    quit_requested: bool,

    pending: Option<DetectedApp>,
    pending_title: String,
    session_ignored: HashSet<String>,
    resend_at: Option<Instant>,
    save_deadline: Option<Instant>,
    current: Option<Current>,
    last_shown_exe: Option<String>,
    blur_since: Option<Instant>,
    candidate: Option<(String, Instant)>,
    last_poll: Instant,

    discord_tx: Sender<DiscordCmd>,
    discord_status: std::sync::Arc<std::sync::Mutex<discord::DiscordStatus>>,

    steam_tx: Sender<SteamResult>,
    steam_rx: Receiver<SteamResult>,
    steam_inflight: HashSet<String>,
    steam_tried_session: HashSet<String>,
    icon_textures: HashMap<String, egui::TextureHandle>,
    icon_failed: HashSet<String>,
    upload_tx: Sender<UploadResult>,
    upload_rx: Receiver<UploadResult>,
    upload_inflight: HashSet<String>,
    update_tx: Sender<UpdateEvent>,
    update_rx: Receiver<UpdateEvent>,
    update_busy: bool,
    update_status: Option<String>,
    update_available: Option<(String, String)>,

    tray_rx: Receiver<TrayAction>,
    window_visible_shared: std::sync::Arc<AtomicBool>,
    quit_shared: std::sync::Arc<AtomicBool>,
    tray_pause_item: Option<CheckMenuItem>,
    tray_pause_sent: bool,
    tray_tooltip_alert: bool,
    _tray_icon: Option<TrayIcon>,
    _port_guard: Option<TcpListener>,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, listener: TcpListener, start_hidden: bool) -> Self {
        cc.egui_ctx.set_visuals(discord_visuals());
        let ctx = cc.egui_ctx.clone();
        let mut config = config::load();
        if config.resolve_conflicting_toggles() {
            let _ = config::save(&config);
        }
        if config.autostart {
            // Re-register with the current exe path + --tray flag so
            // Windows startup launches straight into the tray.
            let _ = set_autostart(true);
        }
        // A stale "paused" from last session is fine to keep; tray reflects it.

        // Discord thread.
        let (discord_tx, discord_rx) = channel::<DiscordCmd>();
        let discord_status = std::sync::Arc::new(std::sync::Mutex::new(
            discord::DiscordStatus::NoClientId,
        ));
        let _ = discord::spawn(discord_rx, discord_status.clone());
        if !config.effective_client_id().is_empty() {
            let _ = discord_tx.send(DiscordCmd::Connect(
                config.effective_client_id().to_string(),
            ));
        }

        // Steam lookup results.
        let (steam_tx, steam_rx) = channel::<SteamResult>();
        // Icon-host upload results.
        let (upload_tx, upload_rx) = channel::<UploadResult>();
        // Self-update results.
        let (update_tx, update_rx) = channel::<UpdateEvent>();
        // Browser bridge (Chrome extension -> localhost:47822).
        let (bridge_tx, bridge_rx) = channel::<bridge::BridgeEvent>();
        // NHentai cover thumbnail downloads for the Managed list row.
        let (bridge_thumb_tx, bridge_thumb_rx) = channel::<BridgeThumbResult>();
        bridge::spawn(bridge_tx);

        // One-time repairs at startup:
        // - landscape Steam capsules -> square exe icon upload
        // - portal-asset-only entries (from the removed bot-token
        //   experiment, which rendered as ? everywhere) -> Catbox
        //   square icon that renders correctly on profiles
        if config.auto_upload_icon {
            let targets: Vec<(String, String)> = config
                .apps
                .iter()
                .filter(|e| {
                    e.has_auto_landscape_steam_capsule()
                        || (!e.asset_key.trim().is_empty() && e.image_url.trim().is_empty())
                })
                .map(|e| (e.exe_name.clone(), e.exe_path.clone()))
                .collect();
            spawn_portal_migrations(&upload_tx, "", "", targets);
        }

        // Tray event forwarding thread (pokes egui to repaint even when hidden).
        let (tray_tx, tray_rx) = channel::<TrayAction>();
        let menu = Menu::new();
        let show_item = MenuItem::new("Show / Hide window", true, None);
        let pause_item = CheckMenuItem::new("Pause presence", true, config.paused, None);
        let quit_item = MenuItem::new("Quit", true, None);
        let _ = menu.append(&show_item);
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&pause_item);
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&quit_item);
        let show_id = show_item.id().clone();
        let pause_id = pause_item.id().clone();
        let quit_id = quit_item.id().clone();

        let tray_icon = {
            let (rgba, w, h) = make_icon_rgba(32);
            match Icon::from_rgba(rgba, w, h) {
                Ok(icon) => TrayIconBuilder::new()
                    .with_menu(Box::new(menu))
                    .with_tooltip("Game RPC — shows your game on Discord")
                    .with_icon(icon)
                    .build()
                    .ok(),
                Err(_) => None,
            }
        };

        let window_visible_shared = std::sync::Arc::new(AtomicBool::new(!start_hidden));
        tray_log(&format!("appnew start_hidden={start_hidden}"));
        let bridge_shared = std::sync::Arc::new(std::sync::Mutex::new(BridgeShared::default()));
        let bridge_cfg = std::sync::Arc::new(std::sync::Mutex::new(bridge_cfg_from_config(&config)));
        let quit_shared = std::sync::Arc::new(AtomicBool::new(false));
        {
            let tx = tray_tx;
            let wake = ctx.clone();
            let bridge_shared_t = bridge_shared.clone();
            let bridge_cfg_t = bridge_cfg.clone();
            let vis_shared = window_visible_shared.clone();
            let quit_thread = quit_shared.clone();
            let discord_tx_thread = discord_tx.clone();
            std::thread::spawn(move || {
                tray_log("tray thread started");
                let mut toggle_window = {
                    let wake = wake.clone();
                    let vis = vis_shared.clone();
                    move || {
                        tray_log("toggle_window called");
                        let v = !vis.load(Ordering::SeqCst);
                        vis.store(v, Ordering::SeqCst);
                        // Native cloak first (see set_window_cloaked): never
                        // SW_HIDE / Visible(false) — that suspends egui
                        // frames and stops detection polling in the tray.
                        match find_main_window() {
                            Some(hwnd) => {
                                if v {
                                    set_window_cloaked(hwnd, false);
                                    unsafe {
                                        use windows::Win32::UI::WindowsAndMessaging::{
                                            ShowWindow, SW_RESTORE,
                                        };
                                        let _ = ShowWindow(hwnd, SW_RESTORE);
                                    }
                                } else {
                                    set_window_cloaked(hwnd, true);
                                }
                                tray_log(&format!("native cloak v={v} ok"));
                            }
                            None => tray_log("FindWindow failed: main window not found"),
                        }
                        if v {
                            wake.send_viewport_cmd(ViewportCommand::Visible(true));
                            // User explicitly clicked the tray icon: showing
                            // the window in front is expected here.
                            wake.send_viewport_cmd(ViewportCommand::Focus);
                            wake.request_repaint();
                        }
                        tray_log(&format!("toggle -> visible={v}"));
                    }
                };
                let mut tick = 0u32;
                loop {
                    tick = tick.wrapping_add(1);
                    if tick % 33 == 0 || tick == 1 {
                        // Periodic wake (~1s) so detection polling can
                        // continue while the window is hidden to tray.
                        wake.request_repaint();
                    }
                    // Native cloak backstop, every loop pass (~30ms) while
                    // hidden: egui's first-frame sync force-shows a window
                    // launched hidden (--tray), so re-cloak promptly instead
                    // of waiting for the next repaint. Cloaking (unlike
                    // SW_HIDE) keeps frames flowing so polling continues.
                    if !vis_shared.load(Ordering::SeqCst) {
                        if let Some(hwnd) = find_main_window() {
                            set_window_cloaked(hwnd, true);
                            if tick == 1 {
                                tray_log("native cloak armed (hidden state)");
                            }
                        }
                    }
                    let mut acted = false;
                    while let Ok(ev) = MenuEvent::receiver().try_recv() {
                        if ev.id == show_id {
                            toggle_window();
                            acted = true;
                        } else if ev.id == pause_id {
                            if tx.send(TrayAction::TogglePause).is_err() {
                                return;
                            }
                            acted = true;
                        } else if ev.id == quit_id {
                            tray_log("tray quit clicked");
                            quit_thread.store(true, Ordering::SeqCst);
                            let _ = discord_tx_thread.send(DiscordCmd::Shutdown);
                            wake.send_viewport_cmd(ViewportCommand::Close);
                            // Native WM_CLOSE as well: close events are
                            // delivered to the window even while hidden.
                            unsafe {
                                use windows::Win32::UI::WindowsAndMessaging::{
                                    FindWindowW, PostMessageW, WM_CLOSE,
                                };
                                let wide: Vec<u16> = "Game RPC"
                                    .encode_utf16()
                                    .chain(std::iter::once(0))
                                    .collect();
                                if let Ok(hwnd) =
                                    FindWindowW(None, windows::core::PCWSTR(wide.as_ptr()))
                                {
                                    let _ = PostMessageW(
                                        hwnd,
                                        WM_CLOSE,
                                        windows::Win32::Foundation::WPARAM(0),
                                        windows::Win32::Foundation::LPARAM(0),
                                    );
                                }
                            }
                            // Backstop: if the egui loop is suspended while
                            // hidden and never processes the close, exit
                            // anyway (Discord clears presence on pipe close).
                            std::thread::spawn(|| {
                                std::thread::sleep(Duration::from_millis(250));
                                tray_log("quit backstop: process::exit(0)");
                                std::process::exit(0);
                            });
                            acted = true;
                        }
                    }
                    while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
                        if let TrayIconEvent::Click {
                            button: MouseButton::Left,
                            button_state: MouseButtonState::Up,
                            ..
                        } = ev
                        {
                            toggle_window();
                            acted = true;
                        }
                    }
                    // Bridge events are processed here (always running),
                    // so browser presence works while hidden to tray.
                    while let Ok(ev) = bridge_rx.try_recv() {
                        process_bridge_event(
                            ev,
                            &bridge_shared_t,
                            &bridge_cfg_t,
                            &discord_tx_thread,
                        );
                    }
                    {
                        let mut sh = bridge_shared_t
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        if sh.active {
                            if let Some(t) = sh.last_at {
                                // Safety backstop only: the extension heartbeats
                                // every 15s while the tab is open, and sends an
                                // explicit clear on tab close — so this fires
                                // only if the browser/extension dies silently.
                                if t.elapsed() > Duration::from_secs(180) {
                                    sh.active = false;
                                    sh.last_at = None;
                                    drop(sh);
                                    tray_log(
                                        "bridge timed out (180s no events), clearing",
                                    );
                                    let _ =
                                        discord_tx_thread.send(DiscordCmd::Clear);
                                }
                            }
                        }
                    }
                    if acted {
                        wake.request_repaint();
                    }
                    std::thread::sleep(Duration::from_millis(30));
                }
            });
        }

        let tray_pause_sent = config.paused;
        let custom_form_init = config.custom_status.clone().unwrap_or_default();
        let show_custom_init = std::env::var_os("GAMERPC_OPEN_CUSTOM").is_some();
        let show_settings_init = config.effective_client_id().is_empty()
            || std::env::var_os("GAMERPC_OPEN_SETTINGS").is_some();

        Self {
            client_id_input: config.client_id.clone(),
            bridge_token_input: config.bridge_token.clone(),

            config,
            show_settings: show_settings_init,
            app_filter: String::new(),
            show_custom_window: show_custom_init,
            custom_form: custom_form_init,
            custom_active: false,
            expanded_apps: HashSet::new(),
            bridge_shared,
            bridge_cfg,
            bridge_active: false,
            bridge_stopped: false,
            bridge_started_secs: 0,
            bridge_title: String::new(),
            bridge_status: String::new(),
            bridge_image: String::new(),
            bridge_thumb_tx,
            bridge_thumb_rx,
            bridge_thumb_inflight: HashSet::new(),
            bridge_thumb_failed: HashSet::new(),
            bridge_thumb_url: String::new(),
            notice: None,
            quit_requested: false,
            pending: None,
            pending_title: String::new(),
            session_ignored: HashSet::new(),
            resend_at: None,
            save_deadline: None,
            current: None,
            last_shown_exe: None,
            blur_since: None,
            candidate: None,
            last_poll: Instant::now(),
            discord_tx,
            discord_status,
            steam_tx,
            steam_rx,
            steam_inflight: HashSet::new(),
            steam_tried_session: HashSet::new(),
            icon_textures: HashMap::new(),
            icon_failed: HashSet::new(),
            upload_tx,
            upload_rx,
            upload_inflight: HashSet::new(),
            update_tx,
            update_rx,
            update_busy: false,
            update_status: None,
            update_available: None,
            tray_rx,
            window_visible_shared,
            quit_shared,
            tray_pause_item: Some(pause_item),
            tray_pause_sent,
            tray_tooltip_alert: false,
            _tray_icon: tray_icon,
            _port_guard: Some(listener),
        }
    }

    fn save(&mut self) {
        if let Err(e) = config::save(&self.config) {
            self.notice = Some(format!("Could not save settings: {e}"));
        }
    }

    fn set_window_visible(&mut self, ctx: &Context, visible: bool) {
        tray_log(&format!("set_window_visible({visible})"));
        self.window_visible_shared.store(visible, Ordering::SeqCst);
        // Cloak, don't SW_HIDE / Visible(false): hidden windows stop
        // receiving frames, which halts foreground detection polling.
        if let Some(hwnd) = find_main_window() {
            set_window_cloaked(hwnd, !visible);
        }
        if visible {
            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        }
    }

    fn set_paused(&mut self, paused: bool) {
        self.config.paused = paused;
        self.save();
        if paused {
            let _ = self.discord_tx.send(DiscordCmd::Clear);
            self.current = None;
            self.pending = None;
            self.candidate = None;
        } else {
            self.candidate = None;
        }
    }

    fn clear_current(&mut self) {
        self.current = None;
        let _ = self.discord_tx.send(DiscordCmd::Clear);
    }

    fn ensure_entry(&mut self, app: &DetectedApp, mode: Mode) -> usize {
        if let Some(i) = self
            .config
            .apps
            .iter()
            .position(|a| a.exe_name.eq_ignore_ascii_case(&app.exe_name))
        {
            self.config.apps[i].exe_path = app.exe_path.clone();
            return i;
        }
        self.config.apps.push(AppEntry::new(
            app.exe_name.clone(),
            app.exe_path.clone(),
            detect::default_display_name(&app.title, &app.exe_name),
            mode,
        ));
        self.config.apps.len() - 1
    }

    fn icon_texture(
        &mut self,
        ctx: &Context,
        exe_name: &str,
        exe_path: &str,
    ) -> Option<egui::TextureHandle> {
        if let Some(t) = self.icon_textures.get(exe_name) {
            return Some(t.clone());
        }
        if self.icon_failed.contains(exe_name) {
            return None;
        }
        match icon::extract_icon_rgba(exe_path) {
            Some((rgba, w, h)) if w > 0 && h > 0 => {
                let img = egui::ColorImage::from_rgba_unmultiplied(
                    [w as usize, h as usize],
                    &rgba,
                );
                let tex = ctx.load_texture(
                    format!("exe-icon-{exe_name}"),
                    img,
                    egui::TextureOptions::LINEAR,
                );
                self.icon_textures.insert(exe_name.to_string(), tex.clone());
                Some(tex)
            }
            _ => {
                self.icon_failed.insert(exe_name.to_string());
                None
            }
        }
    }

    fn spawn_steam(
        &mut self,
        exe_name: &str,
        terms: Vec<String>,
        appid: Option<String>,
        exe_path: String,
        icon_first: bool,
        force_replace: bool,
    ) {
        if self.steam_inflight.contains(exe_name) {
            return;
        }
        self.steam_inflight.insert(exe_name.to_string());
        let tx = self.steam_tx.clone();
        let exe = exe_name.to_string();
        let portal_app_id = self.config.effective_client_id().to_string();
        let portal_token = String::new();
        std::thread::spawn(move || {
            let mut found = None;
            // Auto mode: the square exe icon first. Discord's slot is
            // square, so landscape Steam capsules get centre-cropped
            // (edges/text sliced off) — the icon always fits correctly.
            if icon_first && !exe_path.is_empty() {
                found = icon::extract_best_icon_rgba(&exe_path).and_then(|(rgba, w, h)| {
                    let png = icon::png_bytes(&rgba, w, h);
                    let stem: String = exe
                        .trim_end_matches(".exe")
                        .chars()
                        .map(|c| {
                            if c.is_alphanumeric() || c == '-' || c == '_' {
                                c
                            } else {
                                '_'
                            }
                        })
                        .collect();
                    upload_icon_best(&png, &format!("{stem}-icon.png"), &stem, &portal_app_id, &portal_token)
                });
            }
            // Steam by exact appid (portrait capsule preferred), then name search.
            if found.is_none() {
                found = appid.as_deref().and_then(steam::fetch_by_appid);
            }
            if found.is_none() {
                for term in &terms {
                    if let Some(u) = steam::fetch_capsule(term) {
                        found = Some(u);
                        break;
                    }
                }
            }
            let _ = tx.send(SteamResult {
                exe_name: exe,
                url: found,
                force_replace,
            });
        });
    }

    fn maybe_fetch_steam(&mut self, exe_name: &str, display_name: &str) {
        let (needs, exe_path) = self
            .config
            .entry(exe_name)
            .map(|e| (e.large_image().is_none() && !e.steam_ok, e.exe_path.clone()))
            .unwrap_or((false, String::new()));
        if needs
            && !self.steam_tried_session.contains(exe_name)
            && !self.steam_inflight.contains(exe_name)
        {
            self.steam_tried_session.insert(exe_name.to_string());
            let appid = steam::appid_for_exe(&exe_path);
            // Long window titles (e.g. a browser tab title) make terrible
            // Steam search terms and can match the wrong game — search the
            // exe-derived name first in that case.
            let stem = detect::humanize_exe_stem(exe_name);
            let terms = if display_name.chars().count() > 40 {
                vec![stem, display_name.to_string()]
            } else {
                vec![display_name.to_string(), stem]
            };
            self.spawn_steam(
                exe_name,
                terms,
                appid,
                exe_path,
                self.config.auto_upload_icon,
                false,
            );
        }
    }

    fn send_presence(
        &self,
        exe_name: &str,
        fallback_display: &str,
        large_image: Option<String>,
        started_secs: i64,
        watch: Option<(u32, String)>,
    ) {
        let entry = self.config.entry(exe_name);
        let display = entry
            .map(|e| e.display_name.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| fallback_display.to_string());
        let custom_details = entry
            .map(|e| e.details_text.trim().to_string())
            .unwrap_or_default();
        let custom_state = entry
            .map(|e| e.state_text.trim().to_string())
            .unwrap_or_default();
        let elapsed_on = entry
            .and_then(|e| e.show_elapsed)
            .unwrap_or(self.config.show_elapsed);
        let state_line = if self.config.state_text.trim().is_empty() {
            "Playing".to_string()
        } else {
            self.config.state_text.trim().to_string()
        };
        // Default: game name is the big title (activity name override),
        // custom/global status line underneath. Legacy mode: portal app
        // name is the title, game in details, status line in state.
        // Per-app custom Details/State text overrides the defaults.
        let (name, details, state) = if self.config.use_game_as_title {
            (
                Some(display.clone()),
                Some(if custom_details.is_empty() {
                    state_line
                } else {
                    custom_details
                }),
                if custom_state.is_empty() {
                    None
                } else {
                    Some(custom_state)
                },
            )
        } else {
            (
                None,
                Some(if custom_details.is_empty() {
                    display.clone()
                } else {
                    custom_details
                }),
                Some(if custom_state.is_empty() {
                    state_line
                } else {
                    custom_state
                }),
            )
        };
        // Voice/sidebar tiles use the small image. External URLs fail
        // there (generic ? badge, seen in profile corner too), while
        // portal asset keys render. So: large keeps the proven Weserv
        // external route that renders on profiles, and the small slot
        // prefers the portal asset key when one is registered for this
        // entry (auto-registered during the earlier migration), else
        // the direct Catbox URL, else unset (App Icon fallback).
        let small_image = match &large_image {
            Some(u) => {
                if let Some(key) = entry
                    .map(|e| e.asset_key.trim())
                    .filter(|k| !k.is_empty())
                {
                    Some(key.to_string())
                } else if entry
                    .map(|e| e.image_url.contains("files.catbox.moe"))
                    .unwrap_or(false)
                {
                    Some(
                        entry
                            .map(|e| e.image_url.trim().to_string())
                            .unwrap_or_else(|| u.clone()),
                    )
                } else {
                    None
                }
            }
            _ => None,
        };
        let _ = self.discord_tx.send(DiscordCmd::Set(PresenceData {
            kind: discord::PresenceKind::Playing,
            name,
            details,
            state,
            large_image,
            small_image,
            large_text: display.clone(),
            buttons: Vec::new(),
            link_url: None,
            state_link_url: None,
            use_details_display: false,
            watch,
            start_secs: if elapsed_on { started_secs } else { 0 },
        }));
    }

    fn activate(&mut self, app: &DetectedApp) {
        let (display, large) = match self.config.entry(&app.exe_name) {
            Some(e) => (
                if e.display_name.trim().is_empty() {
                    detect::default_display_name(&app.title, &app.exe_name)
                } else {
                    e.display_name.trim().to_string()
                },
                e.large_image(),
            ),
            None => (
                detect::default_display_name(&app.title, &app.exe_name),
                None,
            ),
        };
        let started = now_secs();
        self.send_presence(
            &app.exe_name.clone(),
            &display,
            large,
            started,
            Some((app.pid, app.exe_name.clone())),
        );
        self.custom_active = false;
        self.bridge_active = false;
        {
            let mut sh = self
                .bridge_shared
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            sh.active = false;
            sh.custom_active = false;
        }
        self.last_shown_exe = Some(app.exe_name.clone());
        self.current = Some(Current {
            exe_name: app.exe_name.clone(),
            pid: app.pid,
            display_name: display.clone(),
            started_secs: started,
        });
        self.maybe_fetch_steam(&app.exe_name.clone(), &display.clone());
    }

    fn broadcast_custom(&mut self) {
        let f = self.custom_form.clone();
        let title = f.title.trim().to_string();
        if title.is_empty() {
            self.notice = Some("Give your custom status a title first.".to_string());
            return;
        }
        let details = {
            let t = f.details.trim();
            if t.is_empty() { None } else { Some(t.to_string()) }
        };
        let state = {
            let t = f.state.trim();
            if t.is_empty() { None } else { Some(t.to_string()) }
        };
        let started = now_secs();
        let large_image = if f.image_url.trim().is_empty() {
            None
        } else {
            Some(config::proxied_image_url(f.image_url.trim()))
        };
        // Direct Catbox URL for the small (voice tile) slot; see send_presence.
        let small_image = if f.image_url.contains("files.catbox.moe") {
            Some(f.image_url.trim().to_string())
        } else if f.image_url.trim().starts_with("http") {
            None
        } else {
            large_image.clone()
        };
        let _ = self.discord_tx.send(DiscordCmd::Set(PresenceData {
            kind: discord::PresenceKind::from_str(&f.kind),
            name: Some(title.clone()),
            details,
            state,
            large_image: large_image.clone(),
            small_image,
            large_text: title.clone(),
            buttons: Vec::new(),
            link_url: None,
            state_link_url: None,
            use_details_display: false,
            watch: None,
            start_secs: if f.show_elapsed { started } else { 0 },
        }));
        self.bridge_active = false;
        {
            let mut sh = self
                .bridge_shared
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            sh.active = false;
            sh.custom_active = true;
        }
        self.custom_active = true;
        self.config.custom_status = Some(f);
        self.save();
        self.notice = Some("Custom status is live on Discord.".to_string());
    }

    fn stop_custom(&mut self) {
        if !self.custom_active {
            return;
        }
        self.custom_active = false;
        let _ = self.discord_tx.send(DiscordCmd::Clear);
        self.notice = Some("Custom status stopped.".to_string());
    }

    /// Fetch+decode the NHentai cover for the Managed list row (once per
    /// URL, on a background thread); returns the texture when ready.
    fn bridge_thumbnail(
        &mut self,
        _ctx: &Context,
        url: &str,
    ) -> Option<egui::TextureHandle> {
        if url.is_empty() {
            return None;
        }
        if self.bridge_thumb_url == url {
            if let Some(t) = self.icon_textures.get("nhentai-thumb") {
                return Some(t.clone());
            }
        }
        if self.bridge_thumb_failed.contains(url)
            || self.bridge_thumb_inflight.contains(url)
        {
            return None;
        }
        self.bridge_thumb_inflight.insert(url.to_string());
        let fetch_url = bridge_thumb_url(url);
        let tx = self.bridge_thumb_tx.clone();
        let u = url.to_string();
        std::thread::spawn(move || {
            let agent = ureq::AgentBuilder::new()
                .timeout_connect(Duration::from_secs(10))
                .timeout_read(Duration::from_secs(15))
                .build();
            let rgba = (|| {
                use std::io::Read as _;
                let resp = agent
                    .get(&fetch_url)
                    .set("User-Agent", "GameRPC/0.1")
                    .call()
                    .ok()?;
                let mut bytes = Vec::new();
                resp.into_reader()
                    .take(2_000_000)
                    .read_to_end(&mut bytes)
                    .ok()?;
                decode_image_rgba(&bytes)
            })()
            .map(|(px, w, h)| center_crop_square(px, w, h));
            let _ = tx.send(BridgeThumbResult { url: u, rgba });
        });
        None
    }

    fn drain_bridge_thumbs(&mut self, ctx: &Context) {
        while let Ok(res) = self.bridge_thumb_rx.try_recv() {
            self.bridge_thumb_inflight.remove(&res.url);
            if res.url != self.bridge_image {
                continue;
            }
            match res.rgba {
                Some((rgba, w, h)) if w > 0 && h > 0 => {
                    let img = egui::ColorImage::from_rgba_unmultiplied(
                        [w as usize, h as usize],
                        &rgba,
                    );
                    let tex = ctx.load_texture(
                        "nhentai-thumb",
                        img,
                        egui::TextureOptions::LINEAR,
                    );
                    self.icon_textures.insert("nhentai-thumb".to_string(), tex);
                    self.bridge_thumb_url = res.url;
                }
                _ => {
                    self.bridge_thumb_failed.insert(res.url);
                }
            }
        }
    }

    /// Stop NHentai broadcasting from the Managed list row: clear the
    /// bridge presence and suppress later bridge events (the row stays,
    /// showing the latest title, until toggled back on).
    fn stop_bridge(&mut self) {
        let was_active = {
            let mut sh = self
                .bridge_shared
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let was = sh.active;
            sh.stopped = true;
            sh.active = false;
            sh.last_at = None;
            was
        };
        self.bridge_stopped = true;
        self.bridge_active = false;
        if was_active && self.current.is_none() && !self.custom_active {
            let _ = self.discord_tx.send(DiscordCmd::Clear);
        }
        tray_log("bridge stopped from app (suppressed)");
        self.notice =
            Some("NHentai broadcast stopped. Toggle it back on in the list to resume.".to_string());
    }

    /// Resume NHentai broadcasting after a stop from the Managed list:
    /// re-publish the last stored bridge presence immediately.
    fn resume_bridge(&mut self) {
        let (title, status, image, link, page_link, started) = {
            let mut sh = self
                .bridge_shared
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            sh.stopped = false;
            (
                sh.title.clone(),
                sh.status.clone(),
                sh.image.clone(),
                sh.url.clone(),
                sh.page_url.clone(),
                sh.started_secs,
            )
        };
        self.bridge_stopped = false;
        if title.is_empty() || self.custom_active {
            return;
        }
        let status_tpl = if status == "Reading" {
            String::new()
        } else {
            status.clone()
        };
        let apply = |tpl: &str| -> String {
            let s = if tpl.contains("{status}") {
                tpl.replace("{status}", &status_tpl)
            } else {
                tpl.trim().to_string()
            };
            s.trim().trim_end_matches('·').trim().to_string()
        };
        let details_s = apply(&self.config.bridge_details_template);
        let state_s = apply(&self.config.bridge_state_template);
        {
            let mut sh = self
                .bridge_shared
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            sh.active = true;
            sh.last_at = Some(Instant::now());
        }
        self.bridge_active = true;
        let large_image = if image.starts_with("http") {
            Some(config::proxied_image_url(&image))
        } else {
            None
        };
        let _ = self.discord_tx.send(DiscordCmd::Set(PresenceData {
            kind: discord::PresenceKind::Watching,
            name: Some("NHentai".to_string()),
            details: if details_s.is_empty() {
                Some(title.clone())
            } else {
                Some(details_s)
            },
            state: if state_s.is_empty() {
                None
            } else {
                Some(state_s)
            },
            large_image,
            small_image: None,
            large_text: title.clone(),
            use_details_display: true,
            link_url: if link.is_empty() {
                None
            } else {
                Some(link.clone())
            },
            state_link_url: if page_link.is_empty() {
                None
            } else {
                Some(page_link)
            },
            buttons: if link.is_empty() {
                Vec::new()
            } else {
                vec![("View on NHentai".to_string(), link)]
            },
            watch: None,
            start_secs: if self.config.bridge_show_elapsed {
                started
            } else {
                0
            },
        }));
        tray_log("bridge resumed from app");
    }

    fn resend_current(&mut self) {
        if let Some(mut cur) = self.current.clone() {
            // Always resolve the name/asset from the saved entry so renaming
            // a game in My Apps (or changing its image) updates Discord live,
            // instead of re-sending the name cached at activation time.
            let (name, large) = match self.config.entry(&cur.exe_name) {
                Some(e) => (
                    if e.display_name.trim().is_empty() {
                        cur.display_name.clone()
                    } else {
                        e.display_name.trim().to_string()
                    },
                    e.large_image(),
                ),
                None => (cur.display_name.clone(), None),
            };
            cur.display_name = name.clone();
            self.current = Some(cur.clone());
            self.send_presence(
                &cur.exe_name.clone(),
                &name,
                large,
                cur.started_secs,
                Some((cur.pid, cur.exe_name.clone())),
            );
        }
    }

    fn spawn_image_upload(&mut self, exe_name: &str, bytes: Vec<u8>, filename: String) {
        if self.upload_inflight.contains(exe_name) {
            return;
        }
        self.upload_inflight.insert(exe_name.to_string());
        let tx = self.upload_tx.clone();
        let exe = exe_name.to_string();
        let portal_app_id = self.config.effective_client_id().to_string();
        let portal_token = String::new();
        std::thread::spawn(move || {
            let url = upload_icon_best(&bytes, &filename, &filename, &portal_app_id, &portal_token);
            let _ = tx.send(UploadResult {
                exe_name: exe,
                url,
            });
        });
    }

    fn spawn_icon_upload(&mut self, exe_name: &str, exe_path: &str, filename: &str) {
        if self.upload_inflight.contains(exe_name) {
            return;
        }
        self.upload_inflight.insert(exe_name.to_string());
        let tx = self.upload_tx.clone();
        let exe = exe_name.to_string();
        let path = exe_path.to_string();
        let fname = filename.to_string();
        let portal_app_id = self.config.effective_client_id().to_string();
        let portal_token = String::new();
        std::thread::spawn(move || {
            let url = icon::extract_best_icon_rgba(&path).and_then(|(rgba, w, h)| {
                let png = icon::png_bytes(&rgba, w, h);
                upload_icon_best(&png, &fname, &exe, &portal_app_id, &portal_token)
            });
            let _ = tx.send(UploadResult {
                exe_name: exe,
                url,
            });
        });
    }

    fn check_for_updates(&mut self) {
        if self.update_busy {
            return;
        }
        self.update_busy = true;
        self.update_status = Some("Checking GitHub…".to_string());
        let tx = self.update_tx.clone();
        std::thread::spawn(move || {
            let ev = match update::fetch_latest() {
                Ok(latest) => UpdateEvent::Checked {
                    tag: latest.tag,
                    url: latest.asset_url,
                },
                Err(e) => UpdateEvent::CheckFailed(e),
            };
            let _ = tx.send(ev);
        });
    }

    fn download_update(&mut self, url: String) {
        if self.update_busy {
            return;
        }
        self.update_busy = true;
        self.update_status = Some("Downloading update…".to_string());
        let tx = self.update_tx.clone();
        std::thread::spawn(move || {
            let dest = std::env::temp_dir()
                .join(format!("GameRPC-update-{}.exe", now_secs()));
            let res = update::download_asset(&url, &dest).map(|()| dest);
            let _ = tx.send(UpdateEvent::Downloaded(res));
        });
    }

    fn install_update(&mut self, downloaded: &std::path::Path) {
        // Windows cannot overwrite a running exe. Relaunch ourselves in
        // --apply-update mode (see main()): the child waits for this
        // process to exit, copies the download over the current exe,
        // and starts the new version. No cmd/shell involved (a previous
        // cmd /C one-liner broke on quoting and flashed a cmd window).
        // The child must run from a TEMP COPY of the exe: if it ran from
        // the destination path itself, Windows would lock that file and
        // every copy attempt would fail with os error 32.
        let current = std::env::current_exe().unwrap_or_default();
        let pid = std::process::id();
        let updater_copy = std::env::temp_dir().join("gamerpc-updater.exe");
        tray_log(&format!(
            "spawning updater child ({}) for {}",
            updater_copy.display(),
            current.display()
        ));
        if let Err(e) = std::fs::copy(&current, &updater_copy) {
            tray_log(&format!("updater self-copy failed: {e}"));
            self.notice = Some(format!(
                "Update could not be prepared ({e}). Close the app and download the new version manually from GitHub."
            ));
            // Stay in the (old) app rather than stranding the user.
            return;
        }
        match Command::new(&updater_copy)
            .args([
                "--apply-update",
                &downloaded.to_string_lossy(),
                &current.to_string_lossy(),
                &pid.to_string(),
            ])
            .spawn()
        {
            Ok(_) => {
                let _ = self.discord_tx.send(DiscordCmd::Shutdown);
                std::process::exit(0);
            }
            Err(e) => {
                tray_log(&format!("updater spawn failed: {e}"));
                self.notice = Some(format!(
                    "Update could not start ({e}). Download the new version manually from GitHub."
                ));
                return;
            }
        }
    }

    fn drain_updates(&mut self) {
        let mut events = Vec::new();
        while let Ok(ev) = self.update_rx.try_recv() {
            events.push(ev);
        }
        for ev in events {
            match ev {
                UpdateEvent::Checked { tag, url } => {
                    self.update_busy = false;
                    if update::is_newer(&tag, update::APP_VERSION) {
                        self.update_status =
                            Some(format!("Update {tag} is available."));
                        self.update_available = Some((tag, url));
                    } else {
                        self.update_available = None;
                        self.update_status = Some(format!(
                            "You're up to date (v{}).",
                            update::APP_VERSION
                        ));
                    }
                }
                UpdateEvent::CheckFailed(e) => {
                    self.update_busy = false;
                    self.update_status = Some(format!("Update check failed: {e}"));
                }
                UpdateEvent::Downloaded(Ok(path)) => {
                    self.install_update(&path);
                }
                UpdateEvent::Downloaded(Err(e)) => {
                    self.update_busy = false;
                    self.update_status = Some(format!("Download failed: {e}"));
                }
            }
        }
    }

    /// Persist config and push/clear the live presence after edits.
    /// Called immediately for toggle/button actions, and debounced
    /// (600ms) after text edits so typing doesn't write to disk and
    /// re-send the Discord activity on every keystroke.
    fn flush_changes(&mut self) {
        self.save();
        self.refresh_bridge_snapshot();
        if self.custom_active || self.bridge_active {
            return;
        }
        if let Some(cur) = self.current.clone() {
            let mode_now = self.config.entry(&cur.exe_name).map(|e| e.mode);
            match mode_now {
                Some(Mode::Blocked) => self.clear_current(),
                _ => self.resend_current(),
            }
        }
    }

    fn refresh_bridge_snapshot(&self) {
        if let Ok(mut g) = self.bridge_cfg.lock() {
            *g = bridge_cfg_from_config(&self.config);
        }
    }

    fn drain_uploads(&mut self) {
        let mut results = Vec::new();
        while let Ok(r) = self.upload_rx.try_recv() {
            results.push(r);
        }
        for r in results {
            self.upload_inflight.remove(&r.exe_name);
            match r.url {
                Some(url) => {
                    let mut applied = false;
                    if let Some(name) = url.strip_prefix("portal:") {
                        // Portal asset: store as asset_key (image_url cleared
                        // so the key is used in both image slots).
                        if r.exe_name == "__custom_status__" {
                            self.custom_form.image_url = name.to_string();
                            applied = true;
                        } else if let Some(e) = self.config.entry_mut(&r.exe_name) {
                            e.asset_key = name.to_string();
                            e.image_url = String::new();
                            applied = true;
                        }
                    } else if let Some(e) = self.config.entry_mut(&r.exe_name) {
                        e.image_url = url.clone();
                        applied = true;
                    } else if r.exe_name == "__custom_status__" {
                        self.custom_form.image_url = url.clone();
                        applied = true;
                    }
                    if applied {
                        self.save();
                        let is_current = self
                            .current
                            .as_ref()
                            .map(|c| c.exe_name.eq_ignore_ascii_case(&r.exe_name))
                            .unwrap_or(false);
                        if is_current {
                            self.resend_current();
                            self.resend_at = Some(Instant::now() + Duration::from_secs(20));
                        }
                        self.notice = Some(format!(
                            "Uploaded {} icon and set it as the Discord thumbnail: {}",
                            r.exe_name,
                            url.strip_prefix("portal:")
                                .map(|n| format!("portal asset '{n}'"))
                                .unwrap_or_else(|| url.clone())
                        ));
                    }
                }
                None => {
                    self.notice = Some(format!(
                        "Icon upload failed for {} (host or network). Try Export icon PNG + portal upload instead.",
                        r.exe_name
                    ));
                }
            }
        }
    }

    fn drain_steam(&mut self) {
        let mut results = Vec::new();
        while let Ok(r) = self.steam_rx.try_recv() {
            results.push(r);
        }
        for r in results {
            self.steam_inflight.remove(&r.exe_name);
            if let Some(url) = r.url {
                let is_icon_upload = url.contains("files.catbox.moe");
                let portal_name = url.strip_prefix("portal:").map(|s| s.to_string());
                let mut changed = false;
                if let Some(e) = self.config.entry_mut(&r.exe_name) {
                    if let Some(name) = &portal_name {
                        e.asset_key = name.clone();
                        e.image_url = String::new();
                        e.steam_ok = true;
                        changed = true;
                    } else if e.image_url.trim().is_empty() || r.force_replace {
                        e.image_url = url;
                        e.steam_ok = true;
                        changed = true;
                    }
                }
                if changed {
                    self.save();
                    let is_current = self
                        .current
                        .as_ref()
                        .map(|c| c.exe_name.eq_ignore_ascii_case(&r.exe_name))
                        .unwrap_or(false);
                    if is_current {
                        self.resend_current();
                        self.resend_at = Some(Instant::now() + Duration::from_secs(20));
                    }
                    if is_icon_upload {
                        self.notice = Some(format!(
                            "No Steam art for {} — uploaded its exe icon to catbox.moe and set it as the Discord thumbnail.",
                            r.exe_name
                        ));
                    }
                }
            }
        }
    }

    fn poll_foreground(&mut self, _ctx: &Context) {
        // Drop a pending prompt whose app has closed.
        if let Some(p) = &self.pending {
            if !detect::process_alive(p.pid) {
                self.pending = None;
            }
        }
        // Clear presence when the shown game exits. Multi-process
        // launchers churn PIDs: if another process with the same exe
        // is alive, follow it and keep the presence (and elapsed time).
        if let Some(cur) = self.current.clone() {
            if !detect::process_alive(cur.pid) {
                if let Some(new_pid) = detect::find_pid_by_exe_name(&cur.exe_name) {
                    if let Some(c) = self.current.as_mut() {
                        c.pid = new_pid;
                    }
                } else {
                    self.clear_current();
                    self.candidate = None;
                }
            }
        }
        if self.config.paused {
            return;
        }
        // A live custom/bridge status takes precedence over game detection.
        if self.custom_active || self.bridge_active {
            return;
        }
        // Optional: clear the status shortly after the shown app loses
        // focus (our own window doesn't count as losing focus).
        if self.config.auto_clear_on_blur {
            if let Some(cur) = self.current.clone() {
                let fg_exe = detect::foreground_app().map(|a| a.exe_name);
                let blurred = match &fg_exe {
                    Some(e) => !e.eq_ignore_ascii_case(&cur.exe_name),
                    None => !detect::foreground_is_own_window(),
                };
                if blurred {
                    let now = Instant::now();
                    let should_clear = match self.blur_since {
                        Some(t) => now.duration_since(t) >= Duration::from_millis(2400),
                        None => {
                            self.blur_since = Some(now);
                            false
                        }
                    };
                    if should_clear {
                        self.blur_since = None;
                        self.clear_current();
                    }
                } else {
                    self.blur_since = None;
                }
            }
        }
        // Resume: if nothing is showing but the last shown (always-allowed)
        // app is running again — e.g. after untick→retick, pause→unpause,
        // or a PID churn while another window was focused — show it again
        // without waiting for it to be focused.
        if self.current.is_none()
            && self.pending.is_none()
            && !self.config.auto_clear_on_blur
        {
            if let Some(exe) = self.last_shown_exe.clone() {
                let (allowed, exe_path) = self
                    .config
                    .entry(&exe)
                    .map(|e| (e.mode == Mode::Allowed, e.exe_path.clone()))
                    .unwrap_or((false, String::new()));
                if allowed {
                    if let Some(pid) = detect::find_pid_by_exe_name(&exe) {
                        let app = DetectedApp {
                            pid,
                            exe_name: exe,
                            exe_path,
                            title: String::new(),
                        };
                        self.activate(&app);
                    } else {
                        self.last_shown_exe = None;
                    }
                }
            }
        }
        // Startup recovery: if exactly one ticked-on app is currently
        // running, show it right away (no need to focus it first).
        if self.current.is_none()
            && self.last_shown_exe.is_none()
            && self.pending.is_none()
            && !self.config.auto_clear_on_blur
        {
            let mut found: Option<DetectedApp> = None;
            let mut count = 0usize;
            for e in &self.config.apps {
                if e.mode == Mode::Allowed {
                    if let Some(pid) = detect::find_pid_by_exe_name(&e.exe_name) {
                        count += 1;
                        found = Some(DetectedApp {
                            pid,
                            exe_name: e.exe_name.clone(),
                            exe_path: e.exe_path.clone(),
                            title: String::new(),
                        });
                    }
                }
            }
            if count == 1 {
                if let Some(app) = found {
                    self.activate(&app);
                }
            }
        }
        // Optional: broadcast a ticked-on app that is merely running,
        // even if it never had focus this session.
        if self.config.broadcast_running_games
            && self.current.is_none()
            && self.pending.is_none()
            && !self.config.auto_clear_on_blur
        {
            let mut candidate: Option<DetectedApp> = None;
            for e in &self.config.apps {
                if e.mode == Mode::Allowed {
                    if let Some(pid) = detect::find_pid_by_exe_name(&e.exe_name) {
                        candidate = Some(DetectedApp {
                            pid,
                            exe_name: e.exe_name.clone(),
                            exe_path: e.exe_path.clone(),
                            title: String::new(),
                        });
                        break;
                    }
                }
            }
            if let Some(app) = candidate {
                self.activate(&app);
            }
        }
        let app = match detect::foreground_app() {
            Some(a) => a,
            None => {
                self.candidate = None;
                return;
            }
        };
        // Our own allow/block decisions take priority; otherwise ignore system shells.
        let entry_mode = self.config.entry(&app.exe_name).map(|e| e.mode);
        if entry_mode.is_none() && detect::is_system_ignored(&app.exe_name) {
            self.candidate = None;
            return;
        }
        // Smart auto-ignore (browsers/terminals/utilities) unless the user
        // enabled detection for them or manually added this exe.
        let manually_added = self
            .config
            .entry(&app.exe_name)
            .map(|e| e.manual)
            .unwrap_or(false);
        if !self.config.detect_browsers_utilities
            && detect::is_smart_ignored(&app.exe_name)
            && !manually_added
        {
            self.candidate = None;
            return;
        }
        // Debounce: must stay in front ~1.8s before we react (alt-tab flicker).
        let now = Instant::now();
        match &self.candidate {
            Some((name, t)) if *name == app.exe_name => {
                if now.duration_since(*t) < Duration::from_millis(1800) {
                    return;
                }
            }
            _ => {
                self.candidate = Some((app.exe_name.clone(), now));
                return;
            }
        }
        if self
            .current
            .as_ref()
            .map(|c| c.exe_name.eq_ignore_ascii_case(&app.exe_name))
            .unwrap_or(false)
        {
            return;
        }
        match entry_mode {
            Some(Mode::Blocked) => {}
            Some(Mode::Allowed) => self.activate(&app),
            Some(Mode::Ask) | None => {
                if self.session_ignored.contains(&app.exe_name) {
                    return;
                }
                if self.config.ask_before_show {
                    let already = self
                        .pending
                        .as_ref()
                        .map(|p| p.exe_name.eq_ignore_ascii_case(&app.exe_name))
                        .unwrap_or(false);
                    if !already {
                        self.pending_title =
                            detect::default_display_name(&app.title, &app.exe_name);
                        self.pending = Some(app.clone());
                        // No pop-up: detection never steals focus or even
                        // shows the window. The prompt waits in the window
                        // (tray tooltip flags it) until the user opens it.
                        tray_log("pending created (no pop-up)");
                    }
                } else {
                    self.ensure_entry(&app, Mode::Allowed);
                    self.save();
                    self.activate(&app);
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// UI
// ---------------------------------------------------------------------------

impl eframe::App for App {
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        // NOTE: deliberately no Visible(false) here. Hiding is done by
        // cloaking the window from the tray thread (set_window_cloaked);
        // Visible(false)/SW_HIDE would suspend frames and stop the
        // foreground detection polling below while tray-hidden.
        // Tray actions routed through the UI loop (Pause only; Show/Hide
        // and Quit are handled directly by the tray thread).
        while let Ok(TrayAction::TogglePause) = self.tray_rx.try_recv() {
            let v = !self.config.paused;
            self.set_paused(v);
        }
        // Close button hides to tray (unless that setting is off, or
        // quitting via the tray menu).
        if ctx.input(|i| i.viewport().close_requested())
            && !self.quit_requested
            && !self.quit_shared.load(Ordering::SeqCst)
        {
            if self.config.minimize_to_tray {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.set_window_visible(ctx, false);
            } else {
                self.quit_requested = true;
                let _ = self.discord_tx.send(DiscordCmd::Shutdown);
            }
        }

        self.drain_steam();
        self.drain_uploads();
        self.drain_updates();
        self.drain_bridge_thumbs(ctx);
        // Sync bridge state processed by the tray thread (works while
        // hidden; here it just mirrors into UI fields for display/poll).
        {
            let sh = self
                .bridge_shared
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            self.bridge_active = sh.active;
            self.bridge_stopped = sh.stopped;
            self.bridge_title = sh.title.clone();
            self.bridge_status = sh.status.clone();
            self.bridge_image = sh.image.clone();
            self.bridge_started_secs = sh.started_secs;
        }

        if let Some(t) = self.save_deadline {
            if Instant::now() >= t {
                self.save_deadline = None;
                self.flush_changes();
            }
        }

        // Discord's image proxy sometimes needs a second SET_ACTIVITY push
        // after a newly applied thumbnail URL before the card renders it.
        if let Some(t) = self.resend_at {
            if Instant::now() >= t {
                self.resend_at = None;
                self.resend_current();
            }
        }

        if self.last_poll.elapsed() >= Duration::from_millis(1200) {
            self.last_poll = Instant::now();
            self.poll_foreground(ctx);
        }

        if let Some(item) = &self.tray_pause_item {
            if self.tray_pause_sent != self.config.paused {
                item.set_checked(self.config.paused);
                self.tray_pause_sent = self.config.paused;
            }
        }

        // Flag a waiting detection prompt via the tray tooltip (the
        // window itself never pops to the front for detections).
        let pending_alert = self.pending.is_some();
        if self.tray_tooltip_alert != pending_alert {
            self.tray_tooltip_alert = pending_alert;
            if let Some(icon) = &self._tray_icon {
                let _ = icon.set_tooltip(Some(if pending_alert {
                    "Game RPC — new app detected, click to review"
                } else {
                    "Game RPC — shows your game on Discord"
                }));
            }
        }

        ctx.request_repaint_after(Duration::from_millis(1000));
        self.ui(ctx);
    }
}

impl App {
    fn ui(&mut self, ctx: &Context) {
        // Footer bar as a proper bottom panel: space is reserved for it
        // first, so it can never be squeezed/clipped by the scroll area.
        egui::TopBottomPanel::bottom("footer")
            .frame(
                egui::Frame::default()
                    .fill(col(0x11, 0x12, 0x14))
                    .inner_margin(egui::Margin::symmetric(12.0, 10.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let active_rules = self
                        .config
                        .apps
                        .iter()
                        .filter(|a| a.mode == Mode::Allowed)
                        .count();
                    let autodetect = if self.config.paused {
                        "Auto-detect paused"
                    } else {
                        "Auto-detect enabled"
                    };
                    let footer_text = if ui.available_width() < 400.0 {
                        format!("Tray running • {active_rules} active rules")
                    } else {
                        format!("Tray running • {autodetect} • {active_rules} active rules")
                    };
                    ui.label(RichText::new(footer_text).weak().size(12.0));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let (rect, resp) = ui.allocate_exact_size(
                            egui::vec2(24.0, 24.0),
                            egui::Sense::click(),
                        );
                        let resp =
                            resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                        let hovered = resp.hovered();
                        if resp.clicked() {
                            self.show_settings = !self.show_settings;
                        }
                        resp.on_hover_text("Settings");
                        // Gear that spins while hovered.
                        let progress = ui.ctx().animate_bool_with_time(
                            egui::Id::new("footer-gear"),
                            hovered,
                            0.35,
                        );
                        let center = rect.center();
                        let angle = progress * std::f32::consts::TAU;
                        let gear_color = col(0xb5, 0xba, 0xc1);
                        let painter = ui.painter();
                        painter.circle_stroke(
                            center,
                            5.5,
                            egui::Stroke::new(1.8, gear_color),
                        );
                        painter.circle_filled(center, 1.8, gear_color);
                        for k in 0..6 {
                            let a = angle + (k as f32) * std::f32::consts::FRAC_PI_3;
                            let (s, c) = a.sin_cos();
                            let inner = egui::pos2(
                                center.x + c * 5.2,
                                center.y + s * 5.2,
                            );
                            let outer = egui::pos2(
                                center.x + c * 8.5,
                                center.y + s * 8.5,
                            );
                            painter.line_segment(
                                [inner, outer],
                                egui::Stroke::new(2.5, gear_color),
                            );
                        }
                    });
                });
            });

        egui::CentralPanel::default().show(ctx, |ui| {
            // Header: title/subtitle left, connection pill right.
            let status = self
                .discord_status
                .lock()
                .map(|g| g.clone())
                .unwrap_or(discord::DiscordStatus::NoClientId);
            let (_, ok) = discord::status_text(&status);
            let (pill_text, pill_color) = if self.config.paused {
                ("Paused", col(0x8e, 0x92, 0x97))
            } else if ok {
                ("Connected to Discord", col(0x23, 0xa5, 0x5a))
            } else if self.config.effective_client_id().is_empty() {
                ("Setup needed", col(0xda, 0x37, 0x3c))
            } else {
                ("Discord not open", col(0xfa, 0xa8, 0x1f))
            };
            let header_w = ui.available_width();
            let subtitle = if header_w < 520.0 {
                "Broadcasting your PC games"
            } else {
                "Automatically detecting and broadcasting games running on your PC"
            };
            let subtitle_w = ui
                .painter()
                .layout_no_wrap(
                    subtitle.to_string(),
                    egui::FontId::proportional(12.0),
                    egui::Color32::TRANSPARENT,
                )
                .rect
                .width();
            // Title block on the left with the status column immediately
            // beside it — no wide empty gap between them. The title block
            // keeps a little top padding so it sits in the middle of the
            // header band, as in the reference picture.
            ui.horizontal(|ui| {
                ui.add_space(6.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(subtitle_w + 8.0, 78.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.add_space(10.0);
                        ui.label(
                            RichText::new("Game RPC")
                                .strong()
                                .color(col(0xf2, 0xf3, 0xf5))
                                .size(22.0),
                        );
                        ui.add_space(9.0);
                        // Indented 2px so the subtitle's left glyph edge
                        // lines up with the title's (same column).
                        ui.horizontal(|ui| {
                            ui.add_space(2.0);
                            ui.label(
                                RichText::new(subtitle)
                                    .color(col(0x80, 0x84, 0x8e))
                                    .size(12.0),
                            );
                        });
                    },
                );
                ui.add_space(16.0);
                // Status column: pill on top, Custom Status directly
                // below it, both right-aligned within the column.
                ui.allocate_ui_with_layout(
                    egui::vec2(160.0, 78.0),
                    egui::Layout::top_down(egui::Align::Max),
                    |ui| {
                            // Nudge the pill down so its center lines up
                            // with the "Game RPC" title text — they sit
                            // on the same line.
                            ui.add_space(11.0);
                            // Black pill, as in the reference picture.
                            // Corner radius matches the Custom Status
                            // button below it (8px widget rounding).
                            egui::Frame::default()
                                .fill(col(0x11, 0x12, 0x14))
                                .rounding(egui::Rounding::same(8.0))
                                .stroke(egui::Stroke::new(
                                    1.0,
                                    col(0x3f, 0x41, 0x47),
                                ))
                                .inner_margin(egui::Margin::symmetric(8.0, 2.0))
                                .show(ui, |ui| {
                                // In this right-aligned column the layout
                                // runs RTL, so the label goes first and the
                                // dot (allocated second) lands on its left.
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(pill_text)
                                            .color(col(0xf2, 0xf3, 0xf5))
                                            .size(14.0),
                                    );
                                    let (rect, _) = ui.allocate_exact_size(
                                        egui::vec2(10.0, 10.0),
                                        egui::Sense::hover(),
                                    );
                                    ui.painter()
                                        .circle_filled(rect.center(), 4.5, pill_color);
                                });
                            });
                            // Good spacing between the pill and the
                            // button; the button's center still lines up
                            // with the subtitle text on the left.
                            ui.add_space(10.0);
                            // Auto-sized to the label with tighter
                            // left/right inner padding (7px, was a fixed
                            // 114px width giving ~14px each side).
                            let prev_padding = ui.spacing().button_padding;
                            ui.spacing_mut().button_padding = egui::vec2(7.0, 2.0);
                            let clicked = ui
                                .add(egui::Button::new(
                                    RichText::new("Custom Status")
                                        .color(col(0xf2, 0xf3, 0xf5))
                                        .size(13.0),
                                ))
                                .clicked();
                            ui.spacing_mut().button_padding = prev_padding;
                            if clicked {
                                self.show_custom_window = true;
                            }
                    },
                );
            });
            ui.add_space(4.0);

            if self.config.effective_client_id().is_empty() {
                card_frame().show(ui, |ui| {
                    ui.label(RichText::new("Setup needed: add an Application ID in Settings.").strong());
                    if ui.button("Settings").clicked() {
                        self.show_settings = true;
                    }
                });
                ui.add_space(4.0);
            }

            // Currently showing + Custom Status entry point. Only
            // rendered when there is something to show, so its spacing
            // doesn't leave a dead gap under the header.
            if self.custom_active || self.bridge_active || self.current.is_some() {
            ui.horizontal(|ui| {
                // Match card containers' left inset (6px outer + 12px inner).
                ui.add_space(18.0);
                if self.custom_active {
                    ui.label(
                        RichText::new(format!(
                            "Custom status: {}",
                            self.custom_form.title.trim()
                        ))
                        .strong(),
                    );
                } else if self.bridge_active {
                    ui.label(
                        RichText::new(format!("Reading: {}", self.bridge_title)).strong(),
                    );
                    if self.config.bridge_show_elapsed {
                        ui.label(
                            RichText::new(format!(
                                "({})",
                                format_elapsed(self.bridge_started_secs)
                            ))
                            .weak(),
                        );
                    }
                } else if let Some(cur) = &self.current {
                    ui.label(RichText::new(format!("Showing: {}", cur.display_name)).strong());
                    if self.config.show_elapsed {
                        ui.label(RichText::new(format!("({})", format_elapsed(cur.started_secs))).weak());
                    }
                }

            });
            }

            if let Some(n) = self.notice.clone() {
                let mut dismiss = false;
                ui.horizontal(|ui| {
                    ui.add_space(18.0);
                    ui.label(RichText::new(&n).color(egui::Color32::from_rgb(230, 170, 60)));
                    if ui.button("Dismiss").clicked() {
                        dismiss = true;
                    }
                });
                if dismiss {
                    self.notice = None;
                }
            }

            ui.add_space(2.0);

            // Pending "ask before showing" prompt.
            if let Some(p) = self.pending.clone() {
                let p_icon = self.icon_texture(ctx, &p.exe_name.clone(), &p.exe_path.clone());
                card_frame().show(ui, |ui| {
                    // Amber header bar, stretched across the card width.
                    egui::Frame::default()
                        .fill(col(0x3d, 0x2f, 0x14))
                        .rounding(egui::Rounding::same(6.0))
                        .inner_margin(egui::Margin::symmetric(12.0, 8.0))
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.horizontal(|ui| {
                                // Circled-! warning icon (drawn directly).
                                let (rect, _) = ui.allocate_exact_size(
                                    egui::vec2(19.0, 19.0),
                                    egui::Sense::hover(),
                                );
                                let amber = col(0xf0, 0xb2, 0x32);
                                let painter = ui.painter();
                                painter.circle_stroke(
                                    rect.center(),
                                    8.5,
                                    egui::Stroke::new(1.6, amber),
                                );
                                painter.line_segment(
                                    [
                                        egui::pos2(rect.center().x, rect.center().y - 4.0),
                                        egui::pos2(rect.center().x, rect.center().y + 1.5),
                                    ],
                                    egui::Stroke::new(1.8, amber),
                                );
                                painter.circle_filled(
                                    egui::pos2(rect.center().x, rect.center().y + 4.5),
                                    1.4,
                                    amber,
                                );
                                ui.add_space(2.0);
                                ui.label(
                                    RichText::new("New App Detected")
                                        .color(col(0xf2, 0xf3, 0xf5))
                                        .strong()
                                        .size(14.0),
                                );
                            });
                        });
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if let Some(tex) = &p_icon {
                            // App icon in a dark rounded container.
                            egui::Frame::default()
                                .fill(col(0x11, 0x12, 0x14))
                                .rounding(egui::Rounding::same(10.0))
                                .inner_margin(egui::Margin::same(6.0))
                                .show(ui, |ui| {
                                    ui.add(egui::Image::from_texture(egui::load::SizedTexture { id: tex.id(), size: tex.size_vec2() }).fit_to_exact_size(egui::vec2(36.0, 36.0)));
                                });
                        }
                        ui.vertical(|ui| {
                            ui.label(
                                RichText::new(&self.pending_title)
                                    .strong()
                                    .color(col(0xf2, 0xf3, 0xf5))
                                    .size(17.0),
                            );
                            ui.label(
                                RichText::new(format!("{} • Running", p.exe_name))
                                    .color(col(0xdb, 0xde, 0xe1))
                                    .strong()
                                    .size(12.5),
                            );
                        });
                    });
                    ui.add_space(2.0);
                    // Label and input in an explicit-height row, both
                    // vertically centered, so they sit on the same line
                    // in the middle of the (padded) input box.
                    let row_w = ui.available_width();
                    ui.allocate_ui_with_layout(
                        egui::vec2(row_w, 36.0),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                        ui.label(
                            RichText::new("Discord status title:")
                                .color(col(0xf2, 0xf3, 0xf5))
                                .strong()
                                .size(13.0),
                        );
                        let field_w = ui.available_width().max(120.0);
                        let title_resp = ui.add(
                            egui::TextEdit::singleline(&mut self.pending_title)
                                // Generous inner padding (default is only
                                // 4x2), like the reference picture. The
                                // desired width excludes the margins, so
                                // subtract them to keep the same outer size.
                                .margin(egui::Margin::symmetric(10.0, 8.0))
                                .desired_width((field_w - 20.0).max(100.0))
                                .font(egui::FontId::proportional(14.5))
                                .hint_text("Discord status title"),
                        );
                        let rect = title_resp.rect;
                        title_resp.on_hover_text("Discord status title — rename it here");
                        // Edit icon inside the right end of the box: a
                        // small outlined square with a diagonal pencil
                        // (drawn directly; the font glyph is tofu).
                        let box_rect = egui::Rect::from_min_size(
                            egui::pos2(rect.right() - 25.0, rect.center().y - 8.0),
                            egui::vec2(16.0, 16.0),
                        );
                        let stroke =
                            egui::Stroke::new(1.1, col(0xb5, 0xba, 0xc1));
                        let painter = ui.painter();
                        painter.rect_stroke(
                            box_rect,
                            egui::Rounding::same(3.0),
                            stroke,
                        );
                        let o = egui::pos2(box_rect.min.x + 3.0, box_rect.min.y + 3.0);
                        let pt = |x: f32, y: f32| {
                            egui::pos2(o.x + x * 0.72, o.y + y * 0.72)
                        };
                        let a = pt(3.6, 12.6);
                        let b = pt(12.6, 3.6);
                        let c = pt(10.4, 1.4);
                        let d = pt(1.4, 10.4);
                        let tip = pt(2.5, 11.5);
                        for seg in [
                            [a, b],
                            [b, c],
                            [c, d],
                            [d, tip],
                            [tip, a],
                            [pt(8.6, 3.2), pt(10.8, 5.4)],
                        ] {
                            painter.line_segment(seg, stroke);
                        }
                    });
                    let meta = if p.title.is_empty() {
                        truncate(&p.exe_path, 88)
                    } else {
                        truncate(&format!("{} • {}", p.title, p.exe_path), 88)
                    };
                    ui.label(
                        RichText::new(meta)
                            .color(col(0xb5, 0xba, 0xc1))
                            .strong()
                            .size(11.5),
                    );
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .add_sized(
                                [124.0, 31.0],
                                egui::Button::new(
                                    RichText::new("Always Allow")
                                        .color(egui::Color32::WHITE)
                                        .strong()
                                        .size(15.0),
                                )
                                .fill(col(0x58, 0x65, 0xf2)),
                            )
                            .clicked()
                        {
                            let i = self.ensure_entry(&p, Mode::Allowed);
                            let t = self.pending_title.trim().to_string();
                            if !t.is_empty() {
                                self.config.apps[i].display_name = t;
                            }
                            self.config.apps[i].mode = Mode::Allowed;
                            self.config.apps[i].manual = true;
                            self.save();
                            self.pending = None;
                            self.pending_title.clear();
                            self.activate(&p);
                        }
                        if ui
                            .add_sized(
                                [158.0, 31.0],
                                egui::Button::new(
                                    RichText::new("Show This Session")
                                        .color(col(0xf2, 0xf3, 0xf5))
                                        .strong()
                                        .size(15.0),
                                ),
                            )
                            .clicked()
                        {
                            let i = self.ensure_entry(&p, Mode::Ask);
                            let t = self.pending_title.trim().to_string();
                            if !t.is_empty() {
                                self.config.apps[i].display_name = t;
                                self.save();
                            }
                            self.pending = None;
                            self.pending_title.clear();
                            self.activate(&p);
                        }
                        if ui
                            .add_sized(
                                [110.0, 31.0],
                                egui::Button::new(
                                    RichText::new("Ignore Once")
                                        .color(col(0xf2, 0xf3, 0xf5))
                                        .strong()
                                        .size(15.0),
                                ),
                            )
                            .clicked()
                        {
                            // Still list it (off / Ask) so the user can
                            // turn it on later from the Managed list.
                            self.ensure_entry(&p, Mode::Ask);
                            self.save();
                            self.session_ignored.insert(p.exe_name.clone());
                            self.pending = None;
                        }
                        if ui
                            .add_sized(
                                [76.0, 31.0],
                                egui::Button::new(
                                    RichText::new("Block")
                                        .color(egui::Color32::WHITE)
                                        .strong()
                                        .size(15.0),
                                )
                                .fill(col(0xda, 0x37, 0x3c)),
                            )
                            .clicked()
                        {
                            let i = self.ensure_entry(&p, Mode::Blocked);
                            self.config.apps[i].mode = Mode::Blocked;
                            self.save();
                            self.pending = None;
                        }
                    });
                });
            }

            // Main screen: the app list. Settings live below it.
            self.apps_tab(ui);
            ui.separator();

            // Settings window (footer gear / warning banner toggles it).
            if self.show_settings {
                let mut open = self.show_settings;
                let viewport_w = ctx
                    .input(|i| i.viewport().inner_rect.map(|r| r.width()))
                    .unwrap_or(440.0);
                let win_w = (viewport_w - 24.0).clamp(280.0, 440.0);
                egui::Window::new("Settings")
                    .open(&mut open)
                    .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                    .default_size([win_w, 520.0])
                    .resizable(true)
                    .collapsible(false)
                    .show(ctx, |ui| {
                        egui::ScrollArea::vertical().show(ui, |ui| {
                            self.settings_tab(ui);
                        });
                    });
                self.show_settings = open;
            }

            // Custom Status window (button in the status row opens it).
            if self.show_custom_window {
                let was_open = self.show_custom_window;
                let mut open = self.show_custom_window;
                let viewport_w = ctx
                    .input(|i| i.viewport().inner_rect.map(|r| r.width()))
                    .unwrap_or(440.0);
                let win_w = (viewport_w - 24.0).clamp(280.0, 440.0);
                egui::Window::new("Custom Status")
                    .open(&mut open)
                    .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                    .default_size([win_w, 480.0])
                    .resizable(true)
                    .collapsible(false)
                    .show(ctx, |ui| {
                        self.custom_status_window(ui);
                    });
                self.show_custom_window = open;
                if was_open && !open {
                    self.config.custom_status = Some(self.custom_form.clone());
                    self.save();
                }
            }
        });
    }

    fn apps_tab(&mut self, ui: &mut egui::Ui) {
        let mut add_clicked = false;
        // Flush with the container above on both sides (same 6px
        // outer margins as the upper card, plus a little extra left
        // padding), with a little top/bottom padding so the row
        // sits in the middle top-to-bottom.
        egui::Frame::default()
            .inner_margin(egui::Margin {
                left: 12.0,
                right: 6.0,
                top: 5.0,
                bottom: 5.0,
            })
            .show(ui, |ui| {
        if ui.available_width() > 500.0 {
            // Wide layout: heading + counter left, Add/Search right-aligned.
            ui.horizontal(|ui| {
                ui.label(RichText::new("Managed Apps & Games").strong().size(16.0));
                pill_frame(col(0x31, 0x33, 0x38)).show(ui, |ui| {
                    ui.label(
                        RichText::new(format!("{} saved", self.config.apps.len()))
                            .weak()
                            .size(11.0),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    search_field(ui, &mut self.app_filter, 100.0);
                    if ui.button("+ Add .exe manually…").clicked() {
                        add_clicked = true;
                    }
                });
            });
        } else {
            // Narrow layout: heading row, then Add/Search on their own
            // wrapping row so they stay visible instead of clipping off.
            ui.horizontal(|ui| {
                ui.label(RichText::new("Managed Apps & Games").strong().size(16.0));
                pill_frame(col(0x31, 0x33, 0x38)).show(ui, |ui| {
                    ui.label(
                        RichText::new(format!("{} saved", self.config.apps.len()))
                            .weak()
                            .size(11.0),
                    );
                });
            });
            ui.horizontal_wrapped(|ui| {
                if ui.button("+ Add .exe manually…").clicked() {
                    add_clicked = true;
                }
                search_field(ui, &mut self.app_filter, 145.0);
            });
        }
        });
        if add_clicked {
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("Executable", &["exe"])
                .pick_file()
            {
                let exe_name = path
                    .file_name()
                    .map(|s| s.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
                if self.config.entry(&exe_name).is_some() {
                    self.notice = Some(format!("{exe_name} is already in your list."));
                } else {
                    let fake = DetectedApp {
                        pid: 0,
                        exe_name: exe_name.clone(),
                        exe_path: path.display().to_string(),
                        title: String::new(),
                    };
                    let idx = self.ensure_entry(&fake, Mode::Ask);
                    self.config.apps[idx].manual = true;
                    self.save();
                    self.notice = Some(format!("Added {exe_name} — tick “Show on Discord” to publish it."));
                }
            }
        }

        if self.config.apps.is_empty() && !self.bridge_active && !self.bridge_stopped {
            ui.label("No apps yet. Play something — or add an .exe above — and you'll be asked before anything is shown.");
            return;
        }

        let mut fetch_exe: Option<String> = None;
        let mut fetch_term: Option<String> = None;
        let mut remove_idx: Option<usize> = None;
        let mut bridge_stop = false;
        let mut bridge_resume = false;
        let mut export_idx: Option<usize> = None;
        let mut upload_idx: Option<usize> = None;
        let mut file_upload_idx: Option<usize> = None;
        let mut changed = false;
        let mut changed_text = false;

        // Pre-load exe icons (extracted locally) so rows can show them.
        let ui_ctx = ui.ctx().clone();
        let entries_snapshot: Vec<(String, String)> = self
            .config
            .apps
            .iter()
            .map(|e| (e.exe_name.clone(), e.exe_path.clone()))
            .collect();
        let mut row_icons: Vec<Option<egui::TextureHandle>> = Vec::new();
        for (n, p) in &entries_snapshot {
            row_icons.push(self.icon_texture(&ui_ctx, n, p));
        }
        let filter_q = self.app_filter.trim().to_lowercase();
        // NHentai cover thumbnail for the virtual bridge row (if any).
        let bridge_image_now = self.bridge_image.clone();
        let bridge_tex = self.bridge_thumbnail(&ui_ctx, &bridge_image_now);
        let global_elapsed = self.config.show_elapsed;
        let mut any_visible = false;

        egui::ScrollArea::vertical().show(ui, |ui| {
            // Whole table container in near-black, inset a little
            // from the panel edges left/right. The header section on
            // top is a full-width card-grey layer touching the top
            // and side borders; below it the rows sit on black with
            // separators spanning the full width to the border.
            egui::Frame::default()
                .fill(col(0x11, 0x12, 0x14))
                .rounding(egui::Rounding::same(8.0))
                .stroke(egui::Stroke::new(1.0, col(0x3f, 0x41, 0x47)))
                .inner_margin(egui::Margin::same(0.0))
                .outer_margin(egui::Margin {
                    left: 6.0,
                    right: 14.0,
                    top: 0.0,
                    bottom: 0.0,
                })
                .show(ui, |ui| {
                let total_w = ui.available_width() - 24.0;
                let status_w = 72.0f32;
                let broadcast_w = 64.0f32;
                let details_w = 112.0f32;
                let actions_w = 46.0f32;
                let exec_w = if total_w > 560.0 { 130.0f32 } else { 0.0f32 };
                let app_w = (total_w - exec_w - status_w - broadcast_w - details_w - actions_w - 24.0)
                    .max(150.0);
                // Top section layer (card grey): full width, touching
                // the top and side borders; holds all header labels
                // centered inside it top-to-bottom.
                egui::Frame::default()
                    .fill(col(0x2b, 0x2d, 0x31))
                    .rounding(egui::Rounding {
                        nw: 8.0,
                        ne: 8.0,
                        sw: 0.0,
                        se: 0.0,
                    })
                    .inner_margin(egui::Margin::symmetric(12.0, 2.0))
                    .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    let mut cols: Vec<(&str, f32)> = vec![("App / Game", app_w)];
                    if exec_w > 0.0 {
                        cols.push(("Executable", exec_w));
                    }
                    cols.extend([
                        ("Status", status_w),
                        ("Broadcast", broadcast_w),
                        ("Details", details_w),
                        ("Actions", actions_w),
                    ]);
                    for (label, w) in cols {
                        // Every header cell uses the same left-to-right
                        // layout so all five labels share one baseline.
                        // All five headers are centered in their columns
                        // via a measured filler before the label (minus
                        // item spacing after the filler); Broadcast and
                        // Actions zero that spacing so their centers land
                        // exactly on their column centers (toggles / ×).
                        // Actions header centers via layout (label is
                        // wider than its narrow cell, centered overflow);
                        // zero item spacing there touches Details.
                        if label == "Actions" {
                            ui.spacing_mut().item_spacing.x = 0.0;
                        }
                        ui.allocate_ui_with_layout(
                            egui::vec2(w, 20.0),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.set_min_width(w);
                                if label == "Status" || label == "App / Game" || label == "Broadcast" || label == "Details" || label == "Actions" {
                                    let label_w = ui
                                        .painter()
                                        .layout_no_wrap(
                                            label.to_string(),
                                            egui::FontId::proportional(13.0),
                                            col(0xdb, 0xde, 0xe1),
                                        )
                                        .rect
                                        .width();
                                    let filler = if label == "Broadcast" || label == "Actions" {
                                        ui.spacing_mut().item_spacing.x = 0.0;
                                        ((w - label_w) / 2.0).max(0.0)
                                    } else {
                                        ((w - label_w) / 2.0 - 8.0).max(0.0)
                                    };
                                    ui.allocate_exact_size(
                                        egui::vec2(filler, 20.0),
                                        egui::Sense::hover(),
                                    );
                                }
                                if label == "Actions" {
                                    // Narrow cell: don't wrap the label,
                                    // let it overflow centered.
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(label)
                                                .color(col(0xdb, 0xde, 0xe1))
                                                .strong()
                                                .size(13.0),
                                        )
                                        .wrap_mode(egui::TextWrapMode::Extend),
                                    );
                                } else {
                                    ui.label(
                                        RichText::new(label)
                                            .color(col(0xdb, 0xde, 0xe1))
                                            .strong()
                                            .size(13.0),
                                    );
                                }
                            },
                        );
                    }
                });
                });
                // NHentai bridge row (virtual entry at the top of the
                // list): cover thumbnail + bold title, with the same
                // Broadcast toggle / stop action as real apps.
                let bridge_hit = filter_q.is_empty()
                    || self.bridge_title.to_lowercase().contains(&filter_q)
                    || "nhentai".contains(&filter_q);
                if (self.bridge_active || self.bridge_stopped) && bridge_hit {
                    any_visible = true;
                    egui::Frame::default()
                        .inner_margin(egui::Margin::symmetric(12.0, 0.0))
                        .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        // App / Game cell (cover + title + site)
                        ui.allocate_ui_with_layout(
                            egui::vec2(app_w, 48.0),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.set_min_width(app_w);
                                if let Some(tex) = &bridge_tex {
                                    ui.add(egui::Image::from_texture(egui::load::SizedTexture { id: tex.id(), size: tex.size_vec2() }).fit_to_exact_size(egui::vec2(38.0, 38.0)));
                                }
                                ui.allocate_ui_with_layout(
                                    egui::vec2(ui.available_width(), 48.0),
                                    egui::Layout::top_down(egui::Align::Min),
                                    |ui| {
                                    ui.spacing_mut().item_spacing.y = 3.0;
                                    ui.add_space(2.0);
                                    let t = marquee_label(
                                        ui,
                                        &self.bridge_title,
                                        egui::FontId::proportional(17.0),
                                        col(0xf2, 0xf3, 0xf5),
                                        45.0,
                                        123.45,
                                    );
                                    t.on_hover_text(self.bridge_title.clone());
                                    let s = marquee_label(
                                        ui,
                                        "nhentai.net",
                                        egui::FontId::proportional(14.0),
                                        col(0x80, 0x84, 0x8e),
                                        35.0,
                                        124.35,
                                    );
                                    s.on_hover_text("NHentai (browser bridge)");
                                });
                            },
                        );
                        if exec_w > 0.0 {
                            ui.allocate_exact_size(
                                egui::vec2(exec_w, 48.0),
                                egui::Sense::hover(),
                            );
                        }
                        // Status cell
                        ui.allocate_ui_with_layout(
                            egui::vec2(status_w, 48.0),
                            egui::Layout::top_down(egui::Align::Center),
                            |ui| {
                                ui.set_min_width(status_w);
                                ui.set_min_height(48.0);
                                let (txt, fg, bg) = if self.bridge_stopped {
                                    ("Stopped", col(0xb5, 0xba, 0xc1), col(0x31, 0x33, 0x38))
                                } else {
                                    ("Broadcasting", col(0xf2, 0xf3, 0xf5), col(0x14, 0x5e, 0x33))
                                };
                                let galley = ui.painter().layout_no_wrap(
                                    txt.to_string(),
                                    egui::FontId::proportional(11.0),
                                    fg,
                                );
                                let pill_size = egui::vec2(
                                    galley.rect.width() + 16.0,
                                    22.0,
                                );
                                ui.add_space(13.0);
                                let (prect, _) = ui.allocate_exact_size(
                                    pill_size,
                                    egui::Sense::hover(),
                                );
                                let painter = ui.painter();
                                painter.rect_filled(
                                    prect,
                                    egui::Rounding::same(11.0),
                                    bg,
                                );
                                painter.galley(
                                    egui::pos2(
                                        prect.min.x + 8.0,
                                        prect.min.y
                                            + (22.0 - galley.rect.height()) / 2.0,
                                    ),
                                    galley,
                                    fg,
                                );
                            },
                        );
                        // Broadcast cell (toggle stops/resumes)
                        ui.allocate_ui_with_layout(
                            egui::vec2(broadcast_w, 48.0),
                            egui::Layout::top_down(egui::Align::Center),
                            |ui| {
                                ui.set_min_width(broadcast_w);
                                ui.set_min_height(48.0);
                                ui.add_space(13.0);
                                let mut show = !self.bridge_stopped;
                                if toggle_switch(ui, &mut show).clicked() {
                                    if show {
                                        bridge_resume = true;
                                    } else {
                                        bridge_stop = true;
                                    }
                                }
                            },
                        );
                        // Details cell: reading status
                        ui.allocate_ui_with_layout(
                            egui::vec2(details_w, 48.0),
                            egui::Layout::top_down(egui::Align::Center),
                            |ui| {
                                ui.set_min_width(details_w);
                                ui.set_min_height(48.0);
                                ui.add_space(16.0);
                                let tpl = self.config.bridge_state_template.trim();
                                let st = if tpl.is_empty() {
                                    "Reading".to_string()
                                } else if tpl.contains("{status}") {
                                    tpl.replace("{status}", &self.bridge_status)
                                } else {
                                    tpl.to_string()
                                };
                                let r = marquee_label(
                                    ui,
                                    &st,
                                    egui::FontId::proportional(12.0),
                                    col(0xb5, 0xba, 0xc1),
                                    45.0,
                                    222.2,
                                );
                                r.on_hover_text(st);
                            },
                        );
                        // Actions cell (x stops the broadcast)
                        ui.spacing_mut().item_spacing.x = 0.0;
                        ui.allocate_ui_with_layout(
                            egui::vec2(actions_w, 48.0),
                            egui::Layout::top_down(egui::Align::Center),
                            |ui| {
                                ui.set_min_width(actions_w);
                                ui.set_min_height(48.0);
                                ui.add_space(9.0);
                                let (rect, resp) = ui.allocate_exact_size(
                                    egui::vec2(30.0, 30.0),
                                    egui::Sense::click(),
                                );
                                let resp = resp
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .on_hover_text("Stop NHentai broadcast");
                                if resp.clicked() {
                                    bridge_stop = true;
                                }
                                let progress = ui.ctx().animate_bool_with_time(
                                    egui::Id::new("nhentai-stop-x"),
                                    resp.hovered(),
                                    0.25,
                                );
                                let base = col(0xb5, 0xba, 0xc1);
                                let red = col(0xf2, 0x55, 0x5a);
                                let lerp = |a: u8, b: u8| {
                                    (a as f32 + (b as f32 - a as f32) * progress) as u8
                                };
                                let x_color = egui::Color32::from_rgb(
                                    lerp(base.r(), red.r()),
                                    lerp(base.g(), red.g()),
                                    lerp(base.b(), red.b()),
                                );
                                let center = rect.center();
                                let angle = progress * std::f32::consts::FRAC_PI_2;
                                let (sin, cos) = angle.sin_cos();
                                let rot = |x: f32, y: f32| {
                                    egui::pos2(
                                        center.x + x * cos - y * sin,
                                        center.y + x * sin + y * cos,
                                    )
                                };
                                let stroke = egui::Stroke::new(2.5, x_color);
                                let painter = ui.painter();
                                for (x1, y1, x2, y2) in
                                    [(-7.5, -7.5, 7.5, 7.5), (-7.5, 7.5, 7.5, -7.5)]
                                {
                                    let a = rot(x1, y1);
                                    let b = rot(x2, y2);
                                    painter.line_segment([a, b], stroke);
                                    painter.circle_filled(a, 1.4, x_color);
                                    painter.circle_filled(b, 1.4, x_color);
                                }
                            },
                        );
                    });
                    });
                    ui.separator();
                }
            for i in 0..self.config.apps.len() {
                let mut want_fetch = false;
                let mut want_remove = false;
                let mut want_export = false;
                let mut want_upload = false;
                let mut want_file_upload = false;
                if !filter_q.is_empty() {
                    let e = &self.config.apps[i];
                    let hit = e.display_name.to_lowercase().contains(&filter_q)
                        || e.exe_name.to_lowercase().contains(&filter_q)
                        || e.exe_path.to_lowercase().contains(&filter_q);
                    if !hit {
                        continue;
                    }
                }
                any_visible = true;
                {
                    let is_live = self
                        .current
                        .as_ref()
                        .map(|c| c.exe_name.eq_ignore_ascii_case(&entries_snapshot[i].0))
                        .unwrap_or(false);
                    let entry = &mut self.config.apps[i];
                    // Row content padded from the card edges; the
                    // separators between rows span full width instead.
                    egui::Frame::default()
                        .inner_margin(egui::Margin::symmetric(12.0, 0.0))
                        .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        // App / Game cell (icon + editable title + exe name)
                        ui.allocate_ui_with_layout(
                            egui::vec2(app_w, 48.0),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.set_min_width(app_w);
                                if let Some(Some(tex)) = row_icons.get(i) {
                                    ui.add(egui::Image::from_texture(egui::load::SizedTexture { id: tex.id(), size: tex.size_vec2() }).fit_to_exact_size(egui::vec2(38.0, 38.0)));
                                }
                                // Left-aligned in the text zone (all lines
                                // start at the same x after the icon),
                                // vertically centered via the explicit top
                                // offset below (top/bottom line up with
                                // the icon).
                                ui.allocate_ui_with_layout(
                                    egui::vec2(ui.available_width(), 48.0),
                                    egui::Layout::top_down(egui::Align::Min),
                                    |ui| {
                                    // Small gap between the two lines:
                                    // their combined height matches the
                                    // icon, so title top aligns with icon
                                    // top and exe bottom with icon bottom.
                                    ui.spacing_mut().item_spacing.y = 3.0;
                                    // Explicit top offset: centers the
                                    // glyph block in the row (the layout's
                                    // own centering was shifted up by font
                                    // leading / allocation expansion).
                                    ui.add_space(2.0);
                                    let title_text = if entry.display_name.trim().is_empty() {
                                        entry.exe_name.clone()
                                    } else {
                                        entry.display_name.clone()
                                    };
                                    let title_resp = marquee_label(
                                        ui,
                                        &title_text,
                                        egui::FontId::proportional(17.0),
                                        col(0xf2, 0xf3, 0xf5),
                                        45.0,
                                        i as f64 * 1.37,
                                    );
                                    title_resp.on_hover_text(format!("{}\n{}", entry.exe_name, entry.exe_path));
                                    let exe_resp = marquee_label(
                                        ui,
                                        &entry.exe_name,
                                        egui::FontId::proportional(14.0),
                                        col(0x80, 0x84, 0x8e),
                                        35.0,
                                        i as f64 * 1.37 + 0.9,
                                    );
                                    exe_resp.on_hover_text(format!("{}\n{}", entry.exe_name, entry.exe_path));
                                });
                            },
                        );
                        // Executable spacer cell (exe name sits under the title)
                        if exec_w > 0.0 {
                            ui.allocate_exact_size(
                                egui::vec2(exec_w, 48.0),
                                egui::Sense::hover(),
                            );
                        }
                        // Status cell
                        ui.allocate_ui_with_layout(
                            egui::vec2(status_w, 48.0),
                            egui::Layout::top_down(egui::Align::Center),
                            |ui| {
                                ui.set_min_width(status_w);
                                // Keep the full 48px cell height: without
                                // this the allocation shrinks to the pill
                                // and the pill sits at the top instead of
                                // centered in the row container.
                                ui.set_min_height(48.0);
                                let (txt, fg, bg) = if is_live {
                                    (
                                        "Broadcasting",
                                        col(0xf2, 0xf3, 0xf5),
                                        col(0x14, 0x5e, 0x33),
                                    )
                                } else if entry.mode == Mode::Allowed {
                                    ("Saved", col(0xb5, 0xba, 0xc1), col(0x31, 0x33, 0x38))
                                } else {
                                    ("Idle", col(0x80, 0x84, 0x8e), col(0x31, 0x33, 0x38))
                                };
                                // Pill container sized evenly around its
                                // text (8px padding on the sides; height
                                // fixed to the Broadcast toggle's 22px),
                                // centered
                                // Status column. Drawn manually because
                                // a Frame here expands to fill leftover
                                // cell width instead of hugging the text.
                                let galley = ui.painter().layout_no_wrap(
                                    txt.to_string(),
                                    egui::FontId::proportional(11.0),
                                    fg,
                                );
                                let pill_size = egui::vec2(
                                    galley.rect.width() + 16.0,
                                    22.0,
                                );
                                // Explicit top pad centers the 22px pill
                                // in the 48px cell (main-axis centering
                                // alone was lost to allocation shrinking).
                                ui.add_space(13.0);
                                let (prect, _) = ui.allocate_exact_size(
                                    pill_size,
                                    egui::Sense::hover(),
                                );
                                let painter = ui.painter();
                                painter.rect_filled(
                                    prect,
                                    egui::Rounding::same(11.0),
                                    bg,
                                );
                                painter.galley(
                                    egui::pos2(
                                        prect.min.x + 8.0,
                                        prect.min.y
                                            + (22.0 - galley.rect.height()) / 2.0,
                                    ),
                                    galley,
                                    fg,
                                );
                            },
                        );
                        // Broadcast cell (emerald toggle, centered
                        // left-to-right in the column container)
                        ui.allocate_ui_with_layout(
                            egui::vec2(broadcast_w, 48.0),
                            egui::Layout::top_down(egui::Align::Center),
                            |ui| {
                                ui.set_min_width(broadcast_w);
                                // Full cell height + explicit top pad:
                                // centers the 22px toggle in the 48px
                                // row container (allocation shrinking
                                // otherwise leaves it at the top edge).
                                ui.set_min_height(48.0);
                                ui.add_space(13.0);
                                let mut show = entry.mode == Mode::Allowed;
                                if toggle_switch(ui, &mut show).clicked() {
                                    entry.mode = if show { Mode::Allowed } else { Mode::Blocked };
                                    if show {
                                        // Turning a smart-ignored app on manually
                                        // exempts it from the auto-ignore list.
                                        entry.manual = true;
                                    }
                                    changed = true;
                                }
                            },
                        );
                        // Details cell (accordion trigger, centered
                        // left-to-right in the column container)
                        ui.allocate_ui_with_layout(
                            egui::vec2(details_w, 48.0),
                            egui::Layout::top_down(egui::Align::Center),
                            |ui| {
                                ui.set_min_width(details_w);
                                ui.set_min_height(48.0);
                                ui.add_space(10.0);
                                let exp_key = entry.exe_name.to_lowercase();
                                let expanded =
                                    self.expanded_apps.contains(&exp_key);
                                let text = "Status details".to_string();
                                // Clickable row: animated chevron (rotates
                                // right -> down on expand) + text, centered
                                // as a group in the cell.
                                let text_color = col(0xb5, 0xba, 0xc1);
                                let galley = ui.painter().layout_no_wrap(
                                    text,
                                    egui::FontId::proportional(12.0),
                                    text_color,
                                );
                                let arrow_id = egui::Id::new((
                                    "details-arrow",
                                    entry.exe_name.as_str(),
                                ));
                                let progress = ui
                                    .ctx()
                                    .animate_bool_with_time(arrow_id, expanded, 0.25);
                                let (rect, resp) = ui.allocate_exact_size(
                                    egui::vec2(details_w, 28.0),
                                    egui::Sense::click(),
                                );
                                let resp =
                                    resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                                if resp.clicked() {
                                    if expanded {
                                        self.expanded_apps.remove(&exp_key);
                                    } else {
                                        self.expanded_apps.insert(exp_key);
                                    }
                                }
                                // Center based on the base text width only
                                // (without the " •" suffix), so the chevron
                                // stays in the same column on every row.
                                let base_w = ui
                                    .painter()
                                    .layout_no_wrap(
                                        "Status details".to_string(),
                                        egui::FontId::proportional(12.0),
                                        text_color,
                                    )
                                    .rect
                                    .width();
                                let group_w = 12.0 + 5.0 + base_w;
                                let group_left = rect.center().x - group_w / 2.0;
                                let chev_c = egui::pos2(
                                    group_left + 6.0,
                                    rect.center().y,
                                );
                                let angle = progress * std::f32::consts::FRAC_PI_2;
                                let (sin, cos) = angle.sin_cos();
                                let rot = |x: f32, y: f32| {
                                    egui::pos2(
                                        chev_c.x + x * cos - y * sin,
                                        chev_c.y + x * sin + y * cos,
                                    )
                                };
                                let top = rot(-4.0, -5.0);
                                let tip = rot(4.0, 0.0);
                                let bot = rot(-4.0, 5.0);
                                let stroke = egui::Stroke::new(2.0, text_color);
                                let painter = ui.painter();
                                painter.line_segment([top, tip], stroke);
                                painter.line_segment([tip, bot], stroke);
                                painter.circle_filled(tip, 1.2, text_color);
                                painter.galley(
                                    egui::pos2(
                                        group_left + 17.0,
                                        rect.center().y - galley.rect.height() / 2.0,
                                    ),
                                    galley,
                                    text_color,
                                );
                            },
                        );
                        // Actions cell (× centered left-to-right in
                        // the column container, touching Details)
                        ui.spacing_mut().item_spacing.x = 0.0;
                        ui.allocate_ui_with_layout(
                            egui::vec2(actions_w, 48.0),
                            egui::Layout::top_down(egui::Align::Center),
                            |ui| {
                                ui.set_min_width(actions_w);
                                ui.set_min_height(48.0);
                                ui.add_space(9.0);
                                let (rect, resp) = ui.allocate_exact_size(
                                    egui::vec2(30.0, 30.0),
                                    egui::Sense::click(),
                                );
                                let resp = resp
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .on_hover_text("Remove app");
                                if resp.clicked() {
                                    want_remove = true;
                                }
                                // × that rotates 90° and turns red while
                                // hovered (animated).
                                let progress = ui.ctx().animate_bool_with_time(
                                    egui::Id::new(("remove-x", entry.exe_name.as_str())),
                                    resp.hovered(),
                                    0.25,
                                );
                                let base = col(0xb5, 0xba, 0xc1);
                                let red = col(0xf2, 0x55, 0x5a);
                                let lerp = |a: u8, b: u8| {
                                    (a as f32 + (b as f32 - a as f32) * progress) as u8
                                };
                                let x_color = egui::Color32::from_rgb(
                                    lerp(base.r(), red.r()),
                                    lerp(base.g(), red.g()),
                                    lerp(base.b(), red.b()),
                                );
                                let center = rect.center();
                                let angle = progress * std::f32::consts::FRAC_PI_2;
                                let (sin, cos) = angle.sin_cos();
                                let rot = |x: f32, y: f32| {
                                    egui::pos2(
                                        center.x + x * cos - y * sin,
                                        center.y + x * sin + y * cos,
                                    )
                                };
                                let stroke = egui::Stroke::new(2.5, x_color);
                                let painter = ui.painter();
                                for (x1, y1, x2, y2) in
                                    [(-7.5, -7.5, 7.5, 7.5), (-7.5, 7.5, 7.5, -7.5)]
                                {
                                    let a = rot(x1, y1);
                                    let b = rot(x2, y2);
                                    painter.line_segment([a, b], stroke);
                                    painter.circle_filled(a, 1.4, x_color);
                                    painter.circle_filled(b, 1.4, x_color);
                                }
                            },
                        );
                    });
                    });
                        let expanded =
                            self.expanded_apps.contains(&entry.exe_name.to_lowercase());
                        if expanded {
                            egui::Frame::default()
                                .inner_margin(egui::Margin::symmetric(12.0, 0.0))
                                .show(ui, |ui| {
                            egui::Frame::default()
                                .fill(col(0x11, 0x12, 0x14))
                                .rounding(egui::Rounding::same(8.0))
                                .inner_margin(egui::Margin::same(10.0))
                                .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("Title:").color(col(0xb5, 0xba, 0xc1)).size(12.0));
                                    if ui
                                        .add(egui::TextEdit::singleline(&mut entry.display_name).desired_width(240.0).hint_text("Title"))
                                        .changed()
                                    {
                                        changed_text = true;
                                    }
                                });
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("Details:").color(col(0xb5, 0xba, 0xc1)).size(12.0));
                                    if ui
                                        .add(egui::TextEdit::singleline(&mut entry.details_text).desired_width(240.0).hint_text("Custom details line (optional)"))
                                        .changed()
                                    {
                                        changed_text = true;
                                    }
                                });
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("State:").color(col(0xb5, 0xba, 0xc1)).size(12.0));
                                    if ui
                                        .add(egui::TextEdit::singleline(&mut entry.state_text).desired_width(240.0).hint_text("Custom state line (optional)"))
                                        .changed()
                                    {
                                        changed_text = true;
                                    }
                                });
                                let mut elapsed_on =
                                    entry.show_elapsed.unwrap_or(global_elapsed);
                                if ui.checkbox(&mut elapsed_on, "Show elapsed time").changed() {
                                    entry.show_elapsed = Some(elapsed_on);
                                    changed = true;
                                }
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(RichText::new("Image URL:").color(col(0xb5, 0xba, 0xc1)).size(12.0));
                                    if ui
                                        .add(egui::TextEdit::singleline(&mut entry.image_url).desired_width(240.0).hint_text("https://…jpg"))
                                        .changed()
                                    {
                                        changed_text = true;
                                    }
                                    if ui.button("Steam ↻").clicked() {
                                        want_fetch = true;
                                    }
                                });
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("Asset key:").color(col(0xb5, 0xba, 0xc1)).size(12.0));
                                    if ui
                                        .add(egui::TextEdit::singleline(&mut entry.asset_key).desired_width(140.0).hint_text("portal art key"))
                                        .changed()
                                    {
                                        changed_text = true;
                                    }
                                });
                                ui.horizontal_wrapped(|ui| {
                                    if ui.button("Export icon PNG").clicked() {
                                        want_export = true;
                                    }
                                    if ui.button("Upload icon online").clicked() {
                                        want_upload = true;
                                    }
                                    if ui.button("Upload image file…").clicked() {
                                        want_file_upload = true;
                                    }
                                });
                            });
                            });
                        }
                }
                if want_fetch {
                    fetch_exe =
                        Some(self.config.apps[i].exe_name.clone());
                    fetch_term = Some(
                        if self.config.apps[i].display_name.trim().is_empty() {
                            detect::humanize_exe_stem(&self.config.apps[i].exe_name)
                        } else {
                            self.config.apps[i].display_name.clone()
                        },
                    );
                }
                if want_remove {
                    remove_idx = Some(i);
                }
                if want_export {
                    export_idx = Some(i);
                }
                if want_upload {
                    upload_idx = Some(i);
                }
                if want_file_upload {
                    file_upload_idx = Some(i);
                }
                ui.separator();
            }
            ui.add_space(12.0);
            });
        });

        if !self.config.apps.is_empty() && !any_visible {
            ui.label(RichText::new("No apps match your search.").weak());
        }
        if let Some(i) = remove_idx {
            let name = self.config.apps[i].exe_name.clone();
            self.config.apps.remove(i);
            self.session_ignored.remove(&name);
            self.save();
        }
        if bridge_stop {
            self.stop_bridge();
        }
        if bridge_resume {
            self.resume_bridge();
        }
        if let Some(i) = export_idx {
            if i < self.config.apps.len() {
                let (exe_name, exe_path) = (
                    self.config.apps[i].exe_name.clone(),
                    self.config.apps[i].exe_path.clone(),
                );
                match icon::extract_best_icon_rgba(&exe_path) {
                    Some((rgba, w, h)) => {
                        let stem: String = exe_name
                            .trim_end_matches(".exe")
                            .chars()
                            .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
                            .collect();
                        let dest = config::config_path()
                            .parent()
                            .map(|p| p.join("icons").join(format!("{stem}.png")))
                            .unwrap_or_else(|| std::path::PathBuf::from(format!("{stem}.png")));
                        match icon::write_png(&dest, &rgba, w, h) {
                            Ok(()) => {
                                self.notice = Some(format!(
                                    "Exported {exe_name} icon ({w}×{h}) to {} — upload it in the Developer Portal (Rich Presence → Art Assets), note its lowercase key, and type that key in this app's Asset key field.",
                                    dest.display()
                                ));
                            }
                            Err(e) => {
                                self.notice = Some(format!("Could not export icon: {e}"));
                            }
                        }
                    }
                    None => {
                        self.notice = Some(format!("No icon could be extracted from {exe_path}"));
                    }
                }
            }
        }
        if let Some(i) = upload_idx {
            if i < self.config.apps.len() {
                let (exe_name, exe_path) = (
                    self.config.apps[i].exe_name.clone(),
                    self.config.apps[i].exe_path.clone(),
                );
                if self.upload_inflight.contains(&exe_name) {
                    self.notice = Some(format!("{exe_name} icon upload already in progress…"));
                } else {
                    let stem: String = exe_name
                        .trim_end_matches(".exe")
                        .chars()
                        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
                        .collect();
                    let filename = format!("{stem}-icon.png");
                    self.spawn_icon_upload(&exe_name, &exe_path, &filename);
                    self.notice = Some(format!(
                        "Uploading {exe_name} icon to catbox.moe (anonymous host)…"
                    ));
                }
            }
        }
        if let Some(i) = file_upload_idx {
            if i < self.config.apps.len() {
                let exe_name = self.config.apps[i].exe_name.clone();
                if self.upload_inflight.contains(&exe_name) {
                    self.notice =
                        Some(format!("{exe_name} upload already in progress…"));
                } else if let Some(path) = rfd::FileDialog::new()
                    .add_filter("Image", &["png", "jpg", "jpeg", "webp", "gif"])
                    .pick_file()
                {
                    match std::fs::read(&path) {
                        Ok(bytes) if bytes.len() <= 25 * 1024 * 1024 => {
                            let filename = path
                                .file_name()
                                .map(|s| s.to_string_lossy().into_owned())
                                .unwrap_or_else(|| "image.png".to_string());
                            self.spawn_image_upload(&exe_name, bytes, filename);
                            self.notice = Some(format!(
                                "Uploading chosen image for {exe_name} to catbox.moe…"
                            ));
                        }
                        Ok(_) => {
                            self.notice =
                                Some("Image is too large (max 25 MB).".to_string());
                        }
                        Err(e) => {
                            self.notice =
                                Some(format!("Could not read image file: {e}"));
                        }
                    }
                }
            }
        }
        if changed {
            // Actions (toggles/buttons) apply immediately (incl. live
            // show/hide of the currently shown app); text edits are
            // debounced below via save_deadline -> flush_changes.
            self.save_deadline = None;
            self.flush_changes();
        } else if changed_text {
            self.save_deadline = Some(Instant::now() + Duration::from_millis(600));
        }
        if let (Some(exe), Some(term)) = (fetch_exe, fetch_term) {
            self.steam_tried_session.remove(&exe);
            self.steam_inflight.remove(&exe);
            let (appid, exe_path) = self
                .config
                .entry(&exe)
                .map(|e| (steam::appid_for_exe(&e.exe_path), e.exe_path.clone()))
                .unwrap_or((None, String::new()));
            self.spawn_steam(&exe, vec![term], appid, exe_path, false, true);
            self.notice = Some("Looking up Steam art…".to_string());
        }
    }

    fn custom_status_window(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Title").strong());
        ui.add(
            egui::TextEdit::singleline(&mut self.custom_form.title)
                .desired_width(340.0)
                .font(egui::FontId::proportional(16.0))
                .hint_text("Big title on Discord"),
        );
        ui.add_space(6.0);
        ui.label(RichText::new("Activity type").strong());
        ui.horizontal_wrapped(|ui| {
            for (label, kind) in [
                ("Playing", "playing"),
                ("Listening", "listening"),
                ("Watching", "watching"),
                ("Competing", "competing"),
            ] {
                if ui
                    .add(egui::Button::new(label).selected(self.custom_form.kind == kind))
                    .clicked()
                {
                    self.custom_form.kind = kind.to_string();
                }
            }
        });
        ui.add_space(6.0);
        ui.label(RichText::new("Line 2 — Details").strong());
        ui.add(
            egui::TextEdit::singleline(&mut self.custom_form.details)
                .desired_width(340.0)
                .hint_text("Second line (optional)"),
        );
        ui.label(RichText::new("Line 3 — State").strong());
        ui.add(
            egui::TextEdit::singleline(&mut self.custom_form.state)
                .desired_width(340.0)
                .hint_text("Third line (optional)"),
        );
        ui.add_space(6.0);
        ui.label(RichText::new("Picture").strong());
        ui.horizontal_wrapped(|ui| {
            ui.label("Image URL:");
            ui.add(
                egui::TextEdit::singleline(&mut self.custom_form.image_url)
                    .desired_width(230.0)
                    .hint_text("https://…jpg"),
            );
            if ui.button("Upload image file…").clicked() {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("Image", &["png", "jpg", "jpeg", "webp", "gif"])
                    .pick_file()
                {
                    match std::fs::read(&path) {
                        Ok(bytes) if bytes.len() <= 25 * 1024 * 1024 => {
                            let filename = path
                                .file_name()
                                .map(|s| s.to_string_lossy().into_owned())
                                .unwrap_or_else(|| "image.png".to_string());
                            self.spawn_image_upload("__custom_status__", bytes, filename);
                            self.notice =
                                Some("Uploading image to catbox.moe…".to_string());
                        }
                        Ok(_) => {
                            self.notice =
                                Some("Image is too large (max 25 MB).".to_string());
                        }
                        Err(e) => {
                            self.notice =
                                Some(format!("Could not read image file: {e}"));
                        }
                    }
                }
            }
        });
        let mut elapsed = self.custom_form.show_elapsed;
        if ui.checkbox(&mut elapsed, "Show elapsed time").changed() {
            self.custom_form.show_elapsed = elapsed;
        }
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            if ui
                .add(
                    egui::Button::new(RichText::new("Broadcast").color(egui::Color32::WHITE))
                        .fill(col(0x58, 0x65, 0xf2)),
                )
                .clicked()
            {
                self.broadcast_custom();
            }
            if ui
                .add_enabled(
                    self.custom_active,
                    egui::Button::new(RichText::new("Stop").color(egui::Color32::WHITE))
                        .fill(col(0xda, 0x37, 0x3c)),
                )
                .clicked()
            {
                self.stop_custom();
            }
        });
        if self.custom_active {
            ui.add_space(4.0);
            ui.label(RichText::new("Live now — game detection is paused while custom status is on.").weak());
        }
    }

    fn settings_tab(&mut self, ui: &mut egui::Ui) {
        section_heading(ui, "Discord Application ID");
        ui.label(RichText::new("Free ID from your own app at discord.com/developers/applications. This is NOT your password/token — the app never logs into Discord.").weak());
        ui.horizontal_wrapped(|ui| {
            // Always masked — never displayed in plain text. Leave empty
            // to use the bundled default Application ID.
            ui.add(
                egui::TextEdit::singleline(&mut self.client_id_input)
                    .desired_width(230.0)
                    .password(true)
                    .hint_text("Optional — blank uses the bundled default"),
            );
            if ui
                .add(
                    egui::Button::new(
                        RichText::new("Save & Connect").color(egui::Color32::WHITE),
                    )
                    .fill(col(0x58, 0x65, 0xf2)),
                )
                .clicked()
            {
                let id = self.client_id_input.trim().to_string();
                if id.is_empty() || !id.chars().all(|c| c.is_ascii_digit()) {
                    self.notice = Some("That doesn't look like an Application ID (digits only). Copy it from the Developer Portal's General Information page.".to_string());
                } else {
                    self.config.client_id = id.clone();
                    self.save();
                    let _ = self.discord_tx.send(DiscordCmd::Connect(id));
                    self.resend_current();
                    self.notice = Some("Client ID saved. Make sure the Discord desktop app is open.".to_string());
                }
            }
            if ui.button("Open Developer Portal").clicked() {
                open_url("https://discord.com/developers/applications");
            }
        });

        if self.config.client_id.trim().is_empty() && !config::BUNDLED_CLIENT_ID.is_empty() {
            ui.label(RichText::new("No personal ID set — using the bundled default app. Paste your own ID above only if you want a different profile name/art.").weak());
        }


        egui::CollapsingHeader::new("How to create the free Application ID (2 minutes)")
            .default_open(self.config.effective_client_id().is_empty())
            .show(ui, |ui| {
                ui.label("1. Open the Developer Portal (button above) and sign in — in your browser, once.");
                ui.label("2. “New Application” → name it whatever you want shown on Discord (e.g. “My Games”). No bot needed.");
                ui.label("3. On the General Information page, copy the Application ID and paste it above.");
                ui.label("4. Keep the Discord desktop app open, with User Settings → Activity Privacy → “Share your activity status” ON.");
                ui.label("Thumbnails: paste any direct image URL in My Apps (Steam art auto-fills it), or upload art under Rich Presence → Art Assets in the portal and type its lowercase key as the Asset key.");
            });

        ui.add_space(8.0);
        section_heading(ui, "Detection & Broadcast");
        let mut detect_browsers = self.config.detect_browsers_utilities;
        if settings_toggle(ui, "Detect browsers & utilities", &mut detect_browsers) {
            self.config.detect_browsers_utilities = detect_browsers;
            self.save();
        }
        if !detect_browsers {
            ui.label(
                RichText::new("Smart auto-ignore: browsers, terminals and system utilities are skipped unless added manually.")
                    .weak()
                    .size(11.0),
            );
        }
        let mut paused = self.config.paused;
        if settings_toggle(ui, "Pause all presence", &mut paused) {
            self.set_paused(paused);
        }
        let mut ask = self.config.ask_before_show;
        if settings_toggle(ui, "Ask first for new games", &mut ask) {
            self.config.ask_before_show = ask;
            self.save();
        }
        let mut game_title = self.config.use_game_as_title;
        if settings_toggle(ui, "Game name as Discord title", &mut game_title) {
            self.config.use_game_as_title = game_title;
            self.save();
            self.resend_current();
        }
        let mut elapsed = self.config.show_elapsed;
        if settings_toggle(ui, "Show elapsed time", &mut elapsed) {
            self.config.show_elapsed = elapsed;
            self.save();
            self.resend_current();
        }
        let mut broadcast_running = self.config.broadcast_running_games;
        if settings_toggle(ui, "Broadcast even when not focused", &mut broadcast_running) {
            self.config.broadcast_running_games = broadcast_running;
            if broadcast_running {
                // Mutually exclusive: broadcast-unfocused wins over blur-clear.
                self.config.auto_clear_on_blur = false;
            }
            self.save();
        }
        let mut auto_upload = self.config.auto_upload_icon;
        if settings_toggle(ui, "Auto-upload exe icon if no thumbnail", &mut auto_upload) {
            self.config.auto_upload_icon = auto_upload;
            self.save();
        }
        ui.horizontal(|ui| {
            ui.label("Status line (under the game name):");
            if ui
                .add(egui::TextEdit::singleline(&mut self.config.state_text).desired_width(160.0))
                .changed()
            {
                self.save_deadline = Some(Instant::now() + Duration::from_millis(600));
            }
        });
        section_heading(ui, "Behavior");
        let mut minimize = self.config.minimize_to_tray;
        if settings_toggle(ui, "Minimize to tray on close", &mut minimize) {
            self.config.minimize_to_tray = minimize;
            self.save();
        }
        let mut auto_clear = self.config.auto_clear_on_blur;
        if settings_toggle(ui, "Auto-clear on focus loss", &mut auto_clear) {
            self.config.auto_clear_on_blur = auto_clear;
            if auto_clear {
                // Mutually exclusive with broadcast-when-unfocused.
                self.config.broadcast_running_games = false;
            }
            self.save();
        }
        let mut autostart = self.config.autostart;
        if settings_toggle(ui, "Start with Windows", &mut autostart) {
            match set_autostart(autostart) {
                Ok(()) => {
                    self.config.autostart = autostart;
                    self.save();
                }
                Err(e) => {
                    self.notice = Some(e);
                }
            }
        }
        ui.add_space(4.0);
        if ui.button("Open config folder").clicked() {
            if let Some(parent) = config::config_path().parent().map(|p: &std::path::Path| p.to_path_buf()) {
                let _ = Command::new("explorer").arg(parent).spawn();
            } else {
                let _ = Command::new("explorer").arg(".").spawn();
            }
        }
        ui.add_space(8.0);
        section_heading(ui, "Updates");
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(!self.update_busy, egui::Button::new("Check for updates"))
                .clicked()
            {
                self.check_for_updates();
            }
            if let Some((tag, url)) = self.update_available.clone() {
                ui.label(
                    RichText::new(format!("{tag} available"))
                        .color(col(0x23, 0xa5, 0x5a))
                        .strong(),
                );
                if ui
                    .add_enabled(
                        !self.update_busy,
                        egui::Button::new(
                            RichText::new("Download & install update")
                                .color(egui::Color32::WHITE),
                        )
                        .fill(col(0x58, 0x65, 0xf2)),
                    )
                    .clicked()
                {
                    self.download_update(url);
                }
            }
        });
        if let Some(s) = &self.update_status {
            ui.label(RichText::new(s).weak().size(12.0));
        }
        ui.label(
            RichText::new(format!(
                "Version {} • {}",
                update::APP_VERSION,
                update::UPDATE_REPO
            ))
            .weak()
            .size(11.0),
        );

        ui.add_space(8.0);
        section_heading(ui, "Browser Bridge (NHentai)");
        let mut bridge_enabled = self.config.bridge_enabled;
        if settings_toggle(ui, "Enable browser bridge", &mut bridge_enabled) {
            self.config.bridge_enabled = bridge_enabled;
            self.save();
            self.refresh_bridge_snapshot();
        }
        ui.horizontal_wrapped(|ui| {
            ui.label("Token:");
            let token_resp = ui.add(
                egui::TextEdit::singleline(&mut self.bridge_token_input)
                    .desired_width(220.0)
                    .password(true)
                    .hint_text("Optional shared token"),
            );
            if token_resp.changed() {
                self.config.bridge_token = self.bridge_token_input.trim().to_string();
                self.save();
                self.refresh_bridge_snapshot();
            }
        });
        ui.horizontal(|ui| {
            ui.label("Details line:");
            if ui
                .add(
                    egui::TextEdit::singleline(&mut self.config.bridge_details_template)
                        .desired_width(240.0)
                        .hint_text("Reading on NHentai"),
                )
                .changed()
            {
                self.save_deadline = Some(Instant::now() + Duration::from_millis(600));
            }
        });
        ui.horizontal(|ui| {
            ui.label("State line:");
            if ui
                .add(
                    egui::TextEdit::singleline(&mut self.config.bridge_state_template)
                        .desired_width(240.0)
                        .hint_text("{status}"),
                )
                .changed()
            {
                self.save_deadline = Some(Instant::now() + Duration::from_millis(600));
            }
        });
        let mut bridge_elapsed = self.config.bridge_show_elapsed;
        if settings_toggle(ui, "Show elapsed time", &mut bridge_elapsed) {
            self.config.bridge_show_elapsed = bridge_elapsed;
            self.save();
            self.refresh_bridge_snapshot();
        }
        ui.label(
            RichText::new("Chrome extension in the repo's extension/ folder (load unpacked). Localhost only (127.0.0.1:47822). Timed-out bridges clear after 30s.")
                .weak()
                .size(11.0),
        );
    }
}

// ---------------------------------------------------------------------------

fn main() -> Result<(), eframe::Error> {
    // Self-update helper mode: wait for the parent process to exit,
    // replace the exe, relaunch it, and quit (no GUI, no shell).
    let args: Vec<String> = std::env::args().collect();
    if let Some((downloaded, current, parent_pid)) = parse_updater_args(&args) {
        tray_log("updater mode started");
        if parent_pid != 0 {
            for _ in 0..150 {
                if !detect::process_alive(parent_pid) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        }
        let mut copied = false;
        for attempt in 0..20 {
            match std::fs::copy(&downloaded, &current) {
                Ok(_) => {
                    tray_log("update copy ok");
                    copied = true;
                    break;
                }
                Err(e) => {
                    tray_log(&format!("update copy attempt {attempt} failed: {e}"));
                    std::thread::sleep(Duration::from_millis(500));
                }
            }
        }
        if !copied {
            tray_log("update copy FAILED - relaunching existing exe");
        }
        let _ = Command::new(&current).spawn();
        return Ok(());
    }

    // --tray (used by the Start-with-Windows entry): begin hidden in tray.
    let start_hidden = args.iter().any(|a| a == "--tray" || a == "--hidden");

    // Single-instance guard: hold a localhost port for the process lifetime.
    let listener = match TcpListener::bind("127.0.0.1:47821") {
        Ok(l) => l,
        Err(_) => {
            already_running_box();
            return Ok(());
        }
    };

    let (rgba, w, h) = make_icon_rgba(128);
    let viewport = egui::ViewportBuilder::default()
        .with_title("Game RPC")
        .with_resizable(false)
        .with_visible(!start_hidden)
        .with_inner_size([572.0, 700.0])
        .with_min_inner_size([430.0, 560.0])
        .with_icon(egui::IconData {
            rgba,
            width: w,
            height: h,
        });
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "Game RPC",
        options,
        Box::new(move |cc| Ok(Box::new(App::new(cc, listener, start_hidden)))),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_updater_args() {
        let args: Vec<String> = [
            "GameRPC.exe",
            "--apply-update",
            r"C:\Temp\new.exe",
            r"H:\Discord rpc\GameRPC.exe",
            "4242",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let (dl, cur, pid) = parse_updater_args(&args).expect("should parse");
        assert_eq!(dl, std::path::PathBuf::from(r"C:\Temp\new.exe"));
        assert_eq!(cur, std::path::PathBuf::from(r"H:\Discord rpc\GameRPC.exe"));
        assert_eq!(pid, 4242);
        assert!(parse_updater_args(&["GameRPC.exe".to_string()]).is_none());
    }

    #[test]
    fn decodes_png_rgba() {
        let rgba = vec![255u8, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 9, 9, 9, 128];
        let png = icon::png_bytes(&rgba, 2, 2);
        let (out, w, h) = decode_image_rgba(&png).expect("decode");
        assert_eq!((w, h), (2, 2));
        assert_eq!(&out[0..4], &[255, 0, 0, 255]);
    }
}
