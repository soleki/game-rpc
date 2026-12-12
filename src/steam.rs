//! Free Steam store search (no API key): find capsule art for a game name.
//! Tries a 616x353 capsule (same path, or via app id), falls back to the
//! small artwork Steam returns, then gives up (Discord default icon is used).

use std::path::Path;
use std::time::Duration;

fn percent_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out += &format!("%{b:02X}"),
        }
    }
    out
}

fn head_ok(agent: &ureq::Agent, url: &str) -> bool {
    agent.head(url).set("User-Agent", "GameRPC/0.1").call().is_ok()
}

fn make_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(5))
        .timeout_read(Duration::from_secs(8))
        .build()
}

/// Exact art for a Steam appid (no name-search ambiguity).
pub fn fetch_by_appid(appid: &str) -> Option<String> {
    let agent = make_agent();
    // Portrait first: Discord's slot is square, so a portrait capsule
    // crops far better than a landscape one (which loses its edges).
    for suffix in ["capsule_600x900.jpg", "capsule_616x353.jpg", "header.jpg"] {
        let url = format!(
            "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/{appid}/{suffix}"
        );
        if head_ok(&agent, &url) {
            return Some(url);
        }
    }
    None
}

fn acf_value(text: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let start = text.find(&needle)? + needle.len();
    let rest = &text[start..];
    let q1 = rest.find('"')?;
    let after = &rest[q1 + 1..];
    let q2 = after.find('"')?;
    Some(after[..q2].to_string())
}

/// Resolve a Steam appid from an exe path inside `<SteamLibrary>\steamapps\common\<Game>\…`
/// by matching the `installdir` in the sibling `appmanifest_<appid>.acf` files.
pub fn appid_for_exe(exe_path: &str) -> Option<String> {
    let path = Path::new(exe_path);
    let steamapps = path.ancestors().find(|a| {
        a.file_name()
            .map(|n| n.to_string_lossy().eq_ignore_ascii_case("steamapps"))
            .unwrap_or(false)
    })?;
    let common_dir = steamapps.join("common");
    let rel = path.strip_prefix(&common_dir).ok()?;
    let game_folder = rel.components().next()?.as_os_str().to_string_lossy().into_owned();
    for entry in std::fs::read_dir(steamapps).ok()? {
        let entry = match entry {
            Ok(e) => e,
            Err(_) => continue,
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with("appmanifest_") || !name.ends_with(".acf") {
            continue;
        }
        let text = match std::fs::read_to_string(entry.path()) {
            Ok(t) => t,
            Err(_) => continue,
        };
        if let Some(installdir) = acf_value(&text, "installdir") {
            let folder_name = installdir
                .rsplit(['\\', '/'])
                .next()
                .unwrap_or(&installdir)
                .to_string();
            if folder_name.eq_ignore_ascii_case(&game_folder) {
                return acf_value(&text, "appid");
            }
        }
    }
    None
}

/// Look up the best Steam capsule image URL for `term`.
pub fn fetch_capsule(term: &str) -> Option<String> {
    let term = term.trim();
    if term.is_empty() {
        return None;
    }
    let agent = make_agent();
    let url = format!(
        "https://store.steampowered.com/api/storesearch/?term={}&l=en&cc=US",
        percent_encode(term)
    );
    let body = agent
        .get(&url)
        .set("User-Agent", "GameRPC/0.1")
        .call()
        .ok()?
        .into_string()
        .ok()?;
    let v: serde_json::Value = serde_json::from_str(&body).ok()?;
    let items = v.get("items")?.as_array()?;
    let first = items.first()?;
    if first.get("type").and_then(|t| t.as_str()) != Some("app") {
        return None;
    }
    // Strip Steam's "?t=…" cache-buster so the URL sent to Discord ends in .jpg.
    let tiny_full = first.get("tiny_image").and_then(|t| t.as_str()).unwrap_or("");
    let tiny = tiny_full.split('?').next().unwrap_or(tiny_full);
    let id = first.get("id").and_then(|i| i.as_u64());

    // Candidate 0: canonical art by appid (portrait capsule preferred).
    if let Some(id) = id {
        if let Some(u) = fetch_by_appid(&id.to_string()) {
            return Some(u);
        }
    }

    // Candidate 1: larger capsule at the same CDN path as the small one.
    if !tiny.is_empty() {
        let big = tiny.replace("capsule_231x87.jpg", "capsule_616x353.jpg");
        if big != tiny && head_ok(&agent, &big) {
            return Some(big);
        }
    }
    // Candidate 2: canonical per-app capsule.
    if let Some(id) = id {
        let big = format!(
            "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/{id}/capsule_616x353.jpg"
        );
        if head_ok(&agent, &big) {
            return Some(big);
        }
    }
    // Fallback: whatever Steam returned (small, but better than nothing).
    if !tiny.is_empty() {
        return Some(tiny.to_string());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appid_resolved_from_manifest() {
        let base = std::env::temp_dir().join(format!(
            "game-rpc-steam-test-{}",
            std::process::id()
        ));
        let steamapps = base.join("steamapps");
        let game_dir = steamapps.join("common").join("ELDEN RING");
        std::fs::create_dir_all(&game_dir).unwrap();
        std::fs::write(
            steamapps.join("appmanifest_1245620.acf"),
            "\"AppState\" { \"appid\" \"1245620\" \"installdir\" \"ELDEN RING\" }",
        )
        .unwrap();
        let exe = game_dir.join("eldenring.exe");
        assert_eq!(appid_for_exe(&exe.display().to_string()), Some("1245620".to_string()));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    #[ignore = "needs network"]
    fn fetches_by_appid_live() {
        let url = fetch_by_appid("1245620").expect("Elden Ring capsule by appid");
        assert!(url.contains("/1245620/"), "unexpected url: {url}");
    }

    #[test]
    #[ignore = "needs network"]
    fn fetches_real_capsule() {
        let url = fetch_capsule("Elden Ring").expect("should find Elden Ring art");
        assert!(url.contains("steam"), "unexpected url: {url}");
        assert!(url.ends_with(".jpg"), "unexpected url: {url}");
    }
}
