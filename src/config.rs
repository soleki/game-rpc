use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Allowed,
    Blocked,
    Ask,
}

impl Mode {
    pub fn label(&self) -> &'static str {
        match self {
            Mode::Allowed => "ON",
            Mode::Blocked => "OFF",
            Mode::Ask => "Ask first",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppEntry {
    /// Lowercase exe file name, e.g. "eldenring.exe" — the lookup key.
    pub exe_name: String,
    pub exe_path: String,
    pub display_name: String,
    pub mode: Mode,
    /// Direct image URL (.jpg/.png) sent as Discord large_image. Empty = none.
    pub image_url: String,
    /// Developer-Portal uploaded asset key (lowercase). Used when image_url is empty.
    pub asset_key: String,
    /// True once Steam art was successfully fetched (avoid refetching every launch).
    pub steam_ok: bool,
    /// Custom Details line for Discord (empty = default).
    #[serde(default)]
    pub details_text: String,
    /// Custom State line for Discord (empty = default).
    #[serde(default)]
    pub state_text: String,
    /// Per-app elapsed-time override (None = inherit global setting).
    #[serde(default)]
    pub show_elapsed: Option<bool>,
    /// Added manually via "+ Add .exe" (bypasses the smart auto-ignore list).
    #[serde(default)]
    pub manual: bool,
}

/// Catbox serves uploads with a broken HEAD response (Content-Length: 0)
/// and slow downloads, which makes Discord's image proxy drop them.
/// Route Catbox URLs through the public images.weserv.nl proxy instead:
/// proper headers, Cloudflare-cached, re-encoded smaller PNG.
pub(crate) fn proxied_image_url(url: &str) -> String {
    for scheme in ["https://files.catbox.moe/", "http://files.catbox.moe/"] {
        if let Some(rest) = url.strip_prefix(scheme) {
            return format!(
                "https://images.weserv.nl/?url=files.catbox.moe/{rest}&w=512&filt=sharpen&output=png"
            );
        }
    }
    // NHentai CDN covers (bridge thumbnails): route via Weserv too, so
    // Discord's fetcher never trips NHentai's bot checks on i.nhentai.net.
    if let Some(rest) = url.strip_prefix("https://i.nhentai.net/") {
        return format!(
            "https://images.weserv.nl/?url=ssl:i.nhentai.net/{rest}&w=512&output=jpg"
        );
    }
    url.to_string()
}

impl AppEntry {
    pub fn new(exe_name: String, exe_path: String, display_name: String, mode: Mode) -> Self {
        Self {
            exe_name,
            exe_path,
            display_name,
            mode,
            image_url: String::new(),
            asset_key: String::new(),
            steam_ok: false,
            details_text: String::new(),
            state_text: String::new(),
            show_elapsed: None,
            manual: false,
        }
    }
    /// True when this entry's thumbnail is an auto-fetched landscape
    /// Steam capsule (616×353 or 231×87) — Discord square-crops those
    /// badly, so they get migrated to the square exe icon at startup.
    pub fn has_auto_landscape_steam_capsule(&self) -> bool {
        self.steam_ok
            && (self.image_url.contains("capsule_616x353")
                || self.image_url.contains("capsule_231x87"))
    }

    pub fn large_image(&self) -> Option<String> {
        if !self.image_url.trim().is_empty() {
            Some(proxied_image_url(self.image_url.trim()))
        } else if !self.asset_key.trim().is_empty() {
            Some(self.asset_key.trim().to_string())
        } else {
            None
        }
    }
}

/// A saved manual/custom status preset (not tied to any game exe).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomStatus {
    pub title: String,
    #[serde(default)]
    pub details: String,
    #[serde(default)]
    pub state: String,
    /// "playing" | "listening" | "watching" | "competing"
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub image_url: String,
    #[serde(default = "default_true")]
    pub show_elapsed: bool,
}

impl Default for CustomStatus {
    fn default() -> Self {
        Self {
            title: String::new(),
            details: String::new(),
            state: String::new(),
            kind: "playing".to_string(),
            image_url: String::new(),
            show_elapsed: true,
        }
    }
}

fn default_bridge_details() -> String {
    String::new()
}

fn default_bridge_state() -> String {
    "Reading".to_string()
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub client_id: String,
    pub ask_before_show: bool,
    pub show_elapsed: bool,
    pub state_text: String,
    pub autostart: bool,
    #[serde(default)]
    pub paused: bool,
    /// Show the game/app name as the big activity title (activity `name`
    /// override) instead of the Discord app's registered name.
    #[serde(default = "default_true")]
    pub use_game_as_title: bool,
    /// When a game has no thumbnail at all, upload its exe icon to
    /// catbox.moe automatically so Discord can display it.
    #[serde(default = "default_true")]
    pub auto_upload_icon: bool,
    /// Detect browsers/terminals/system utilities too (overrides the
    /// smart auto-ignore list when enabled).
    #[serde(default)]
    pub detect_browsers_utilities: bool,
    /// Closing the window hides to tray (off = close quits the app).
    #[serde(default = "default_true")]
    pub minimize_to_tray: bool,
    /// Clear Discord status shortly after the shown app loses focus.
    #[serde(default)]
    pub auto_clear_on_blur: bool,
    /// Broadcast a ticked-on app while its process is running, even if
    /// it never had focus (otherwise activation waits for focus, apart
    /// from last-shown/single-running resume).
    #[serde(default)]
    pub broadcast_running_games: bool,
    /// Last used manual custom status preset.
    #[serde(default)]
    pub custom_status: Option<CustomStatus>,
    /// Browser bridge (Chrome extension -> localhost) enabled.
    #[serde(default = "default_true")]
    pub bridge_enabled: bool,
    /// Optional shared token the extension must send (empty = accept any local caller).
    #[serde(default)]
    pub bridge_token: String,
    /// Details line template for bridge events; {status} is substituted.
    #[serde(default = "default_bridge_details")]
    pub bridge_details_template: String,
    /// State line template for bridge events; {status} is substituted.
    #[serde(default = "default_bridge_state")]
    pub bridge_state_template: String,
    /// Show elapsed timer for bridge presence.
    #[serde(default = "default_true")]
    pub bridge_show_elapsed: bool,
    pub apps: Vec<AppEntry>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            client_id: String::new(),
            ask_before_show: true,
            show_elapsed: true,
            state_text: "Playing".to_string(),
            autostart: false,
            paused: false,
            use_game_as_title: true,
            auto_upload_icon: true,
            detect_browsers_utilities: false,
            minimize_to_tray: true,
            auto_clear_on_blur: false,
            broadcast_running_games: false,
            custom_status: None,
            bridge_enabled: true,
            bridge_token: String::new(),
            bridge_details_template: default_bridge_details(),
            bridge_state_template: default_bridge_state(),
            bridge_show_elapsed: true,
            apps: Vec::new(),
        }
    }
}

/// Default Discord Application ID baked into the exe at build time
/// (created once by the maintainer in the Developer Portal).
/// Empty = no bundled default; the user must paste their own ID in Settings.
/// A user's own ID in Settings always takes precedence over this default.
/// This is a public identifier, not a secret — safe to publish in source.
pub const BUNDLED_CLIENT_ID: &str = "1581292495793557616";

impl Config {
    /// "Broadcast even when not focused" and "auto-clear on blur" are
    /// contradictory; broadcast wins if an older config has both on.
    /// Returns true if the config was changed.
    pub fn resolve_conflicting_toggles(&mut self) -> bool {
        if self.auto_clear_on_blur && self.broadcast_running_games {
            self.auto_clear_on_blur = false;
            true
        } else {
            false
        }
    }

    /// The ID actually used for Discord IPC: user's Settings ID if set,
    /// otherwise the bundled default (may be empty).
    pub fn effective_client_id(&self) -> &str {
        let own = self.client_id.trim();
        if !own.is_empty() {
            own
        } else {
            BUNDLED_CLIENT_ID.trim()
        }
    }

    pub fn entry_mut(&mut self, exe_name: &str) -> Option<&mut AppEntry> {
        self.apps.iter_mut().find(|a| a.exe_name.eq_ignore_ascii_case(exe_name))
    }
    pub fn entry(&self, exe_name: &str) -> Option<&AppEntry> {
        self.apps.iter().find(|a| a.exe_name.eq_ignore_ascii_case(exe_name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catbox_urls_are_proxied_for_discord() {
        assert_eq!(
            proxied_image_url("https://files.catbox.moe/8f2gca.png"),
            "https://images.weserv.nl/?url=files.catbox.moe/8f2gca.png&w=512&filt=sharpen&output=png"
        );
        assert_eq!(
            proxied_image_url("https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/1245620/capsule_616x353.jpg"),
            "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/1245620/capsule_616x353.jpg"
        );
    }

    #[test]
    fn landscape_capsule_detection() {
        let mut e = AppEntry::new(
            "game.exe".into(),
            "C:\\game.exe".into(),
            "Game".into(),
            Mode::Allowed,
        );
        e.image_url =
            "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/1/capsule_616x353.jpg".into();
        assert!(!e.has_auto_landscape_steam_capsule()); // not auto-fetched (steam_ok=false)
        e.steam_ok = true;
        assert!(e.has_auto_landscape_steam_capsule());
        e.image_url = "https://files.catbox.moe/abc.png".into();
        assert!(!e.has_auto_landscape_steam_capsule());
    }

    #[test]
    fn old_entry_without_new_fields_gets_defaults() {
        let old = r#"{
          "exe_name": "game.exe",
          "exe_path": "C:\\Games\\game.exe",
          "display_name": "Game",
          "mode": "allowed",
          "image_url": "",
          "asset_key": "",
          "steam_ok": true
        }"#;
        let e: AppEntry = serde_json::from_str(old).unwrap();
        assert_eq!(e.details_text, "");
        assert_eq!(e.state_text, "");
        assert_eq!(e.show_elapsed, None);
        assert!(!e.manual);
    }

    #[test]
    fn conflicting_toggles_resolve_to_broadcast() {
        let mut cfg = Config::default();
        cfg.auto_clear_on_blur = true;
        cfg.broadcast_running_games = true;
        assert!(cfg.resolve_conflicting_toggles());
        assert!(!cfg.auto_clear_on_blur);
        assert!(cfg.broadcast_running_games);
        assert!(!cfg.resolve_conflicting_toggles());
    }

    #[test]
    fn old_config_without_new_fields_gets_defaults() {
        let old = r#"{
          "client_id": "1581292495793557616",
          "ask_before_show": true,
          "show_elapsed": true,
          "state_text": "Playing",
          "autostart": false,
          "paused": false,
          "apps": []
        }"#;
        let cfg: Config = serde_json::from_str(old).unwrap();
        assert!(cfg.use_game_as_title);
        assert!(cfg.auto_upload_icon);
        assert!(!cfg.detect_browsers_utilities);
        assert!(cfg.minimize_to_tray);
        assert!(!cfg.auto_clear_on_blur);
        assert!(!cfg.broadcast_running_games);
        assert!(cfg.custom_status.is_none());
        assert!(cfg.bridge_enabled);
        assert_eq!(cfg.bridge_details_template, "");
        assert_eq!(cfg.bridge_state_template, "Reading");
        assert!(cfg.bridge_show_elapsed);
        assert_eq!(cfg.effective_client_id(), "1581292495793557616");
    }
}

pub fn config_path() -> PathBuf {
    if let Some(appdata) = std::env::var_os("APPDATA") {
        PathBuf::from(appdata).join("GameRPC").join("config.json")
    } else {
        PathBuf::from("game-rpc-config.json")
    }
}

pub fn load() -> Config {
    let path = config_path();
    match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text).unwrap_or_default(),
        Err(_) => Config::default(),
    }
}

pub fn save(cfg: &Config) -> std::io::Result<()> {
    let path = config_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_string_pretty(cfg).unwrap_or_default();
    std::fs::write(&path, text)
}
