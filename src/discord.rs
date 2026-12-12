//! Discord IPC thread. Owns the DiscordIpcClient, reconnects automatically
//! when Discord (re)starts, and reapplies the current activity after reconnect.
//! No login / token involved — local IPC to the running Discord desktop app.

use discord_rich_presence::{
    activity::{Activity, ActivityType, Assets, StatusDisplayType, Timestamps},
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
    pub large_text: String,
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
    if let Some(name) = &p.name {
        if !name.is_empty() {
            act = act
                .name(name.as_str())
                .status_display_type(StatusDisplayType::Name);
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
        act = act.assets(assets);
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
                        Some(p) => match c.set_activity(build_activity(p)) {
                            Ok(()) => applied = desired.clone(),
                            Err(e) => {
                                set_status(&status, DiscordStatus::Disconnected(format!("{e:?}")));
                                client = None;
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
