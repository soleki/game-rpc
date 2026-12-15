//! Discord IPC thread. Owns the DiscordIpcClient, reconnects automatically
//! when Discord (re)starts, and reapplies the current activity after reconnect.
//! No login / token involved — local IPC to the running Discord desktop app.

use discord_rich_presence::{
    activity::{Activity, ActivityType, Assets, Button, StatusDisplayType, Timestamps},
    DiscordIpc, DiscordIpcClient,
};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresenceKind {
    Playing,
    Listening,
    Watching,
    Competing,
}

impl PresenceKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            PresenceKind::Playing => "playing",
            PresenceKind::Listening => "listening",
            PresenceKind::Watching => "watching",
            PresenceKind::Competing => "competing",
        }
    }
    pub fn from_str(s: &str) -> Self {
        match s {
            "listening" => PresenceKind::Listening,
            "watching" => PresenceKind::Watching,
            "competing" => PresenceKind::Competing,
            _ => PresenceKind::Playing,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PresenceData {
    pub kind: PresenceKind,
    /// Activity name override (big title). None = Discord app's registered name.
    pub name: Option<String>,
    pub details: Option<String>,
    pub state: Option<String>,
    pub large_image: Option<String>,
    /// Small badge image (used in voice/streaming tiles). None = unset.
    pub small_image: Option<String>,
    /// (pid, exe_name) of the game this presence belongs to. The IPC
    /// thread watches it and clears/updates the activity when the game
    /// exits — even while the UI is hidden to tray and its poll loop
    /// is paused. None for manual custom statuses.
    pub watch: Option<(u32, String)>,
    pub large_text: String,
    /// Clickable activity buttons (label, url); max 2 shown by Discord.
    pub buttons: Vec<(String, String)>,
    /// URL attached to the name (bold title) line itself, when set.
    /// Also applied as details_url/large_url in build_activity
    /// (the fields Discord actually honors for links).
    pub link_url: Option<String>,
    /// URL for the state line only (e.g. current NHentai page), when set.
    /// Falls back to link_url for state_url when unset.
    pub state_link_url: Option<String>,
    /// Render `details` as the main status line (StatusDisplayType::Details),
    /// like Wave Tune's song title — makes details_url underline/click work.
    pub use_details_display: bool,
    pub start_secs: i64,
}

#[derive(Debug, Clone)]
pub enum DiscordStatus {
    NoClientId,
    Disconnected(String),
    Connected,
}

pub enum DiscordCmd {
    Connect(String),
    Set(PresenceData),
    Clear,
    Shutdown,
}

type SharedStatus = Arc<Mutex<DiscordStatus>>;

pub fn status_text(s: &DiscordStatus) -> (String, bool) {
    match s {
        DiscordStatus::Connected => ("Discord connected".to_string(), true),
        DiscordStatus::NoClientId => ("No Client ID — add one in Settings".to_string(), false),
        DiscordStatus::Disconnected(_) => ("Discord not open (will retry)".to_string(), false),
    }
}

fn build_activity(p: &PresenceData) -> Activity<'_> {
    let mut act = Activity::new().activity_type(match p.kind {
        PresenceKind::Playing => ActivityType::Playing,
        PresenceKind::Listening => ActivityType::Listening,
        PresenceKind::Watching => ActivityType::Watching,
        PresenceKind::Competing => ActivityType::Competing,
    });
    if p.use_details_display {
        act = act.status_display_type(StatusDisplayType::Details);
        if let Some(name) = &p.name {
            if !name.is_empty() {
                act = act.name(name.as_str());
            }
        }
    } else if let Some(name) = &p.name {
        if !name.is_empty() {
            act = act
                .name(name.as_str())
                .status_display_type(StatusDisplayType::Name);
        }
    }
    if let Some(u) = &p.link_url {
        if !u.is_empty() {
            act = act.name_url(u.as_str()).details_url(u.as_str());
        }
    }
    let state_link = p
        .state_link_url
        .as_ref()
        .filter(|s| !s.is_empty())
        .or(p.link_url.as_ref().filter(|s| !s.is_empty()));
    if let Some(u) = state_link {
        if p.state.is_some() {
            act = act.state_url(u.as_str());
        }
    }
    if let Some(details) = &p.details {
        if !details.is_empty() {
            act = act.details(details.as_str());
        }
    }
    if let Some(state) = &p.state {
        if !state.is_empty() {
            act = act.state(state.as_str());
        }
    }
    if p.start_secs > 0 {
        act = act.timestamps(Timestamps::new().start(p.start_secs));
    }
    let has_large = p.large_image.as_ref().map(|s| !s.is_empty()).unwrap_or(false);
    let has_small = p.small_image.as_ref().map(|s| !s.is_empty()).unwrap_or(false);
    if has_large || has_small {
        let mut assets = Assets::new();
        if let Some(img) = &p.large_image {
            if has_large {
                assets = assets
                    .large_image(img.as_str())
                    .large_text(p.large_text.as_str());
            }
        }
        if let Some(img) = &p.small_image {
            if has_small {
                assets = assets
                    .small_image(img.as_str())
                    .small_text(p.large_text.as_str());
            }
        }
        if has_large {
            if let Some(u) = &p.link_url {
                if !u.is_empty() {
                    assets = assets.large_url(u.as_str());
                }
            }
        }
        act = act.assets(assets);
    }
    if !p.buttons.is_empty() {
        act = act.buttons(
            p.buttons
                .iter()
                .map(|(label, url)| Button::new(label.as_str(), url.as_str()))
                .collect(),
        );
    }
    act
}

pub fn spawn(rx: Receiver<DiscordCmd>, status: SharedStatus) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut current_id = String::new();
        let mut client: Option<DiscordIpcClient> = None;
        let mut desired: Option<PresenceData> = None;
        let mut applied: Option<PresenceData> = None;

        let set_status = |status: &SharedStatus, v: DiscordStatus| {
            if let Ok(mut g) = status.lock() {
                *g = v;
            }
        };
        set_status(&status, DiscordStatus::NoClientId);

        loop {
            match rx.recv_timeout(Duration::from_secs(2)) {
                Ok(DiscordCmd::Connect(id)) => {
                    current_id = id;
                    client = None;
                    applied = None;
                }
                Ok(DiscordCmd::Set(p)) => desired = Some(p),
                Ok(DiscordCmd::Clear) => {
                    desired = None;
                    applied = None;
                    if let Some(c) = client.as_mut() {
                        let _ = c.clear_activity();
                    }
                }
                Ok(DiscordCmd::Shutdown) => break,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }

            // Background exit-watch: if the watched game has exited,
            // follow a replacement PID (multi-process launchers) or
            // clear the presence. Runs even while the UI is hidden to
            // tray, where the egui frame/poll loop is suspended.
            let watch_dead = match &desired {
                Some(p) => match &p.watch {
                    Some((pid, _)) => !crate::detect::process_alive(*pid),
                    None => false,
                },
                None => false,
            };
            if watch_dead {
                let exe_name = desired
                    .as_ref()
                    .and_then(|p| p.watch.as_ref().map(|w| w.1.clone()));
                let replacement =
                    exe_name.as_deref().and_then(crate::detect::find_pid_by_exe_name);
                match replacement {
                    Some(new_pid) => {
                        crate::tray_log(&format!(
                            "watched pid exited, following replacement pid {new_pid}"
                        ));
                        if let Some(p) = &mut desired {
                            p.watch = Some((
                                new_pid,
                                exe_name.clone().unwrap_or_default(),
                            ));
                        }
                        if let Some(p) = &mut applied {
                            if p.watch.is_some() {
                                p.watch = Some((
                                    new_pid,
                                    exe_name.clone().unwrap_or_default(),
                                ));
                            }
                        }
                    }
                    None => {
                        crate::tray_log(
                            "watched game exited, clearing presence (background watch)",
                        );
                        desired = None;
                        applied = None;
                        if let Some(c) = client.as_mut() {
                            let _ = c.clear_activity();
                        }
                    }
                }
            }

            if current_id.trim().is_empty() {
                set_status(&status, DiscordStatus::NoClientId);
                continue;
            }

            if client.is_none() {
                let mut c = DiscordIpcClient::new(current_id.trim());
                match c.connect() {
                    Ok(()) => {
                        client = Some(c);
                        applied = None;
                        set_status(&status, DiscordStatus::Connected);
                    }
                    Err(e) => {
                        set_status(&status, DiscordStatus::Disconnected(format!("{e:?}")));
                        // loop will retry after the next recv_timeout (~2s)
                        continue;
                    }
                }
            }

            if let Some(c) = client.as_mut() {
                if desired != applied {
                    match &desired {
                        Some(p) => {
                            let act = build_activity(p);
                            if p.link_url.is_some() {
                                crate::tray_log(&format!(
                                    "activity payload: {}",
                                    serde_json::to_string(&act).unwrap_or_default()
                                ));
                            }
                            match c.set_activity(act) {
                                Ok(()) => applied = desired.clone(),
                                Err(e) => {
                                    set_status(&status, DiscordStatus::Disconnected(format!("{e:?}")));
                                    client = None;
                                }
                            }
                        },
                        None => applied = None,
                    }
                }
            }
        }
        if let Some(mut c) = client {
            let _ = c.clear_activity();
            let _ = c.close();
        }
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn name_url_serialized_when_link_set() {
        let p = super::PresenceData {
            kind: super::PresenceKind::Watching,
            name: Some("Some Title".to_string()),
            details: None,
            state: Some("Reading · 1/24".to_string()),
            large_image: None,
            small_image: None,
            large_text: String::new(),
            buttons: Vec::new(),
            link_url: Some("https://nhentai.net/g/4401299/".to_string()),
            state_link_url: Some("https://nhentai.net/g/4401299/3/".to_string()),
            use_details_display: true,
            watch: None,
            start_secs: 0,
        };
        let act = super::build_activity(&p);
        let j = serde_json::to_string(&act).unwrap();
        assert!(
            j.contains("\"name_url\":\"https://nhentai.net/g/4401299/\""),
            "payload: {j}"
        );
        assert!(
            j.contains("\"details_url\":\"https://nhentai.net/g/4401299/\""),
            "payload: {j}"
        );
        assert!(
            j.contains("\"state_url\":\"https://nhentai.net/g/4401299/3/\""),
            "payload: {j}"
        );
        assert!(j.contains("\"status_display_type\":2"), "payload: {j}");
    }
}
