//! GitHub Releases based self-update: check the latest release, compare
//! versions, download the GameRPC.exe release asset. The actual replace +
//! relaunch happens in main.rs via a short cmd script (Windows cannot
//! overwrite a running executable).

use std::path::Path;
use std::time::Duration;

/// GitHub `owner/repo` hosting the releases. The bundled default points
/// at the maintainer's public repo; updates are fetched unauthenticated
/// from the public GitHub API.
pub const UPDATE_REPO: &str = "soleki/game-rpc";

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone)]
pub struct LatestRelease {
    pub tag: String,
    pub asset_url: String,
}

fn parse_version(s: &str) -> (u64, u64, u64) {
    let t = s.trim().trim_start_matches('v');
    let core = t.split('-').next().unwrap_or(t);
    let mut parts = [0u64; 3];
    for (i, part) in core.split('.').take(3).enumerate() {
        let digits: String = part.chars().take_while(|c| c.is_ascii_digit()).collect();
        parts[i] = digits.parse().unwrap_or(0);
    }
    (parts[0], parts[1], parts[2])
}

pub fn is_newer(latest: &str, current: &str) -> bool {
    parse_version(latest) > parse_version(current)
}

/// Parse a GitHub latest-release JSON body; pick the GameRPC.exe asset
/// (or the first .exe asset) download URL.
pub fn parse_latest_release(json: &str) -> Option<LatestRelease> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let tag = v.get("tag_name")?.as_str()?.to_string();
    let assets = v.get("assets")?.as_array()?;
    let pick = assets
        .iter()
        .find(|a| a.get("name").and_then(|n| n.as_str()) == Some("GameRPC.exe"))
        .or_else(|| {
            assets
                .iter()
                .find(|a| a.get("name").and_then(|n| n.as_str()).map(|n| n.ends_with(".exe")).unwrap_or(false))
        })?;
    let url = pick.get("browser_download_url")?.as_str()?.to_string();
    Some(LatestRelease {
        tag,
        asset_url: url,
    })
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(30))
        .build()
}

pub fn fetch_latest() -> Result<LatestRelease, String> {
    let url = format!("https://api.github.com/repos/{UPDATE_REPO}/releases/latest");
    let resp = match agent()
        .get(&url)
        .set(
            "User-Agent",
            "GameRPC/0.2.3 (+https://github.com/soleki/game-rpc)",
        )
        .set("Accept", "application/vnd.github+json")
        .call()
    {
        Ok(r) => r,
        Err(ureq::Error::Status(code, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            let snippet: String = body.chars().take(160).collect();
            return Err(format!("GitHub HTTP {code}: {snippet}"));
        }
        Err(e) => return Err(format!("GitHub request failed: {e}")),
    };
    let body = resp.into_string().map_err(|e| format!("Bad response: {e}"))?;
    parse_latest_release(&body).ok_or_else(|| "No downloadable release asset found.".to_string())
}

pub fn download_asset(url: &str, dest: &Path) -> Result<(), String> {
    use std::io::Read as _;
    let resp = agent()
        .get(url)
        .set(
            "User-Agent",
            "GameRPC/0.2.3 (+https://github.com/soleki/game-rpc)",
        )
        .call()
        .map_err(|e| format!("Download failed: {e}"))?;
    let mut bytes = Vec::new();
    resp.into_reader()
        .read_to_end(&mut bytes)
        .map_err(|e| format!("Download read failed: {e}"))?;
    std::fs::write(dest, &bytes).map_err(|e| format!("Could not save update file: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_compare() {
        assert!(is_newer("v0.3.0", "0.2.0"));
        assert!(is_newer("0.2.1", "0.2.0"));
        assert!(!is_newer("v0.2.0", "0.2.0"));
        assert!(!is_newer("0.1.9", "0.2.0"));
        assert!(is_newer("v1.0.0-beta", "0.9.9"));
    }

    #[test]
    #[ignore = "needs network; downloads the live release asset"]
    fn live_downloads_release_asset() {
        let latest = fetch_latest().expect("latest release");
        assert!(is_newer(&latest.tag, "0.0.1"), "tag: {}", latest.tag);
        let dest = std::env::temp_dir().join("gamerpc-update-live-test.exe");
        download_asset(&latest.asset_url, &dest).expect("download asset");
        let bytes = std::fs::read(&dest).unwrap_or_default();
        let _ = std::fs::remove_file(&dest);
        assert!(bytes.len() > 1_000_000, "asset too small: {} bytes", bytes.len());
        assert_eq!(&bytes[0..2], b"MZ", "expected a Windows PE executable");
    }

    #[test]
    fn parses_latest_release() {
        let json = r#"{
          "tag_name": "v0.3.0",
          "assets": [
            {"name": "source.zip", "browser_download_url": "https://example.com/source.zip"},
            {"name": "GameRPC.exe", "browser_download_url": "https://example.com/GameRPC.exe"}
          ]
        }"#;
        let r = parse_latest_release(json).unwrap();
        assert_eq!(r.tag, "v0.3.0");
        assert_eq!(r.asset_url, "https://example.com/GameRPC.exe");
        assert!(parse_latest_release("{}").is_none());
    }
}
