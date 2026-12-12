//! Opt-in anonymous upload of an exported exe-icon PNG to catbox.moe.
//! Catbox's public API supports accountless uploads (no `userhash`):
//! POST https://catbox.moe/user/api.php as multipart/form-data with
//! reqtype=fileupload and the file in the `fileToUpload` field; the
//! response body is the public file URL (files.catbox.moe/…), which is
//! exactly what Discord needs for an external large_image thumbnail.
//!
//! Caveats (inherent to a free anonymous host): files are publicly
//! accessible to anyone with the link, retention isn't guaranteed
//! (anonymous files can be removed after long inactivity), and the
//! host may rate-limit or go down. That's why uploads only happen
//! when the user clicks the button for that specific app.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

fn sanitize_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "icon.png".to_string()
    } else {
        cleaned
    }
}

/// Upload image bytes anonymously; returns the public URL on success.
pub fn upload_image_to_catbox(png: &[u8], filename: &str) -> Option<String> {
    let filename = sanitize_filename(filename);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let boundary = format!(
        "----GameRPC{:x}{}Boundary",
        std::process::id(),
        nanos
    );
    let mut body: Vec<u8> = Vec::with_capacity(png.len() + 512);
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"reqtype\"\r\n\r\nfileupload\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"fileToUpload\"; filename=\"{filename}\"\r\nContent-Type: image/png\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(png);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(30))
        .build();
    let text = agent
        .post("https://catbox.moe/user/api.php")
        .set("User-Agent", "GameRPC/0.1")
        .set(
            "Content-Type",
            &format!("multipart/form-data; boundary={boundary}"),
        )
        .send_bytes(&body)
        .ok()?
        .into_string()
        .ok()?;
    let url = text.trim().to_string();
    // Success is a plain URL body; error responses are prose starting with "Invalid".
    // Discord also caps large_image at ~256 chars, so require a short URL.
    if url.starts_with("https://") && url.len() <= 256 && !url.contains(char::is_whitespace) {
        Some(url)
    } else {
        None
    }
}

/// Sanitize a stem into a portal asset key: lowercase alphanumerics,
/// hyphens/underscores, extension stripped, max 64 chars.
pub fn sanitize_asset_key(stem: &str) -> String {
    let lower = stem.trim().to_lowercase();
    let base = [
        ".png", ".jpg", ".jpeg", ".webp", ".gif", ".exe", ".ico",
    ]
    .iter()
    .fold(lower.as_str(), |acc, ext| acc.strip_suffix(ext).unwrap_or(acc));
    let mut s: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    while s.starts_with('-') || s.ends_with('-') {
        s = s.trim_matches('-').to_string();
    }
    s = s.chars().take(64).collect();
    while s.ends_with('-') {
        s.pop();
    }
    if s.is_empty() {
        "game-icon".to_string()
    } else {
        s
    }
}

fn content_type_for(filename: &str) -> &'static str {
    let f = filename.to_lowercase();
    if f.ends_with(".jpg") || f.ends_with(".jpeg") {
        "image/jpeg"
    } else if f.ends_with(".webp") {
        "image/webp"
    } else {
        "image/png"
    }
}

/// Upload an image as a Rich Presence asset on the user's OWN portal
/// application, using the app's bot token. Three steps (initiate ->
/// PUT to storage -> register), mirroring the flow the Developer
/// Portal itself uses. Returns the registered asset name on success.
/// Portal assets render everywhere, including voice tiles, unlike
/// external mp:external URLs.
pub fn portal_upload_asset(
    app_id: &str,
    bot_token: &str,
    png: &[u8],
    filename: &str,
    asset_key: &str,
) -> Option<String> {
    let app_id = app_id.trim();
    let bot_token = bot_token.trim();
    if app_id.is_empty() || bot_token.is_empty() || png.is_empty() {
        return None;
    }
    let filename = sanitize_filename(filename);
    let asset_key = sanitize_asset_key(asset_key);
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(30))
        .build();
    let auth = format!("Bot {bot_token}");

    // 1) Initiate upload.
    let init_body = serde_json::json!({
        "filename": filename,
        "file_size": png.len(),
    })
    .to_string();
    let init_resp = match agent
        .post(&format!(
            "https://discord.com/api/v10/applications/{app_id}/assets/upload"
        ))
        .set("Authorization", &auth)
        .set("Content-Type", "application/json")
        .send_bytes(init_body.as_bytes())
    {
        Ok(r) => r,
        Err(ureq::Error::Status(code, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            crate::tray_log(&format!(
                "portal step1 HTTP {code}: {}",
                crate::truncate(&body, 200)
            ));
            return None;
        }
        Err(e) => {
            crate::tray_log(&format!("portal step1 failed: {e:?}"));
            return None;
        }
    };
    let init_text = match init_resp.into_string() {
        Ok(t) => t,
        Err(e) => {
            crate::tray_log(&format!("portal step1 read failed: {e:?}"));
            return None;
        }
    };
    let init: serde_json::Value = match serde_json::from_str(&init_text) {
        Ok(v) => v,
        Err(e) => {
            crate::tray_log(&format!(
                "portal step1 bad json {e:?}: {}",
                crate::truncate(&init_text, 200)
            ));
            return None;
        }
    };
    let upload_url = init.get("upload_url")?.as_str()?;
    let upload_filename = init.get("upload_filename")?.as_str()?;

    // 2) PUT the file bytes to the returned storage URL.
    if let Err(e) = agent
        .put(upload_url)
        .set("Content-Type", content_type_for(&filename))
        .set("Content-Length", &png.len().to_string())
        .send_bytes(png)
    {
        match e {
            ureq::Error::Status(code, resp) => {
                let body = resp.into_string().unwrap_or_default();
                crate::tray_log(&format!(
                    "portal step2 PUT HTTP {code}: {}",
                    crate::truncate(&body, 200)
                ));
            }
            other => crate::tray_log(&format!("portal step2 PUT failed: {other:?}")),
        }
        return None;
    }

    // 3) Register the asset under our key (public).
    let reg_body = serde_json::json!({
        "key": asset_key,
        "upload_filename": upload_filename,
        "visibility": "public",
    })
    .to_string();
    let reg_resp = match agent
        .post(&format!(
            "https://discord.com/api/v10/applications/{app_id}/assets"
        ))
        .set("Authorization", &auth)
        .set("Content-Type", "application/json")
        .send_bytes(reg_body.as_bytes())
    {
        Ok(r) => r,
        Err(ureq::Error::Status(code, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            crate::tray_log(&format!(
                "portal step3 HTTP {code}: {}",
                crate::truncate(&body, 200)
            ));
            return None;
        }
        Err(e) => {
            crate::tray_log(&format!("portal step3 failed: {e:?}"));
            return None;
        }
    };
    let reg_text = reg_resp.into_string().ok()?;
    let reg: serde_json::Value = serde_json::from_str(&reg_text).ok()?;
    let name = reg
        .get("name")
        .and_then(|n| n.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| asset_key.to_string());
    crate::tray_log(&format!("portal asset registered: {name}"));
    Some(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::icon::png_bytes;

    #[test]
    fn sanitize_asset_keys() {
        assert_eq!(sanitize_asset_key("Azur Promilia"), "azur-promilia");
        assert_eq!(sanitize_asset_key("exhibit.png"), "exhibit");
        assert_eq!(sanitize_asset_key("exhibit-icon.png"), "exhibit-icon");
        assert_eq!(sanitize_asset_key(""), "game-icon");
        assert_eq!(sanitize_asset_key("!!!"), "game-icon");
        assert_eq!(sanitize_asset_key(&"a".repeat(100)).len(), 64);
    }

    #[test]
    #[ignore = "live portal upload using bot token from local config (prints no secrets)"]
    fn portal_upload_live_probe() {
        let path = crate::config::config_path();
        let text = std::fs::read_to_string(&path).expect("config readable");
        let cfg: serde_json::Value = serde_json::from_str(&text).expect("config json");
        let token = cfg.get("bot_token").and_then(|v| v.as_str()).unwrap_or("");
        let client_id = cfg.get("client_id").and_then(|v| v.as_str()).unwrap_or("");
        assert!(!token.is_empty(), "no bot token saved in config");
        assert!(!client_id.is_empty(), "no client_id saved in config");
        let png = png_bytes(&[255, 0, 0, 255], 1, 1);
        let name = portal_upload_asset(client_id, token, &png, "probe.png", "gamerpc-probe-test");
        println!("portal probe result: {name:?}");
        assert!(name.is_some(), "portal upload failed (see gamerpc-tray.log)");
    }

    #[test]
    #[ignore = "live portal probe using token from local config (prints no secrets)"]
    fn portal_register_probe() {
        let path = crate::config::config_path();
        let text = std::fs::read_to_string(&path).expect("config readable");
        let cfg: serde_json::Value = serde_json::from_str(&text).expect("config json");
        let token = cfg.get("bot_token").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let appid = cfg.get("client_id").and_then(|v| v.as_str()).unwrap_or("").to_string();
        assert!(!token.is_empty() && !appid.is_empty(), "missing token/appid in config");
        let png = png_bytes(&[255, 0, 0, 255], 1, 1);
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(10))
            .timeout_read(Duration::from_secs(30))
            .build();
        let auth = format!("Bot {token}");
        let init_body = serde_json::json!({"filename": "probe.png", "file_size": png.len()}).to_string();
        let init_resp = agent
            .post(&format!("https://discord.com/api/v10/applications/{appid}/assets/upload"))
            .set("Authorization", &auth)
            .set("Content-Type", "application/json")
            .send_bytes(init_body.as_bytes())
            .expect("step1 init");
        let init_text = init_resp.into_string().expect("step1 body");
        println!("step1: {init_text}");
        let init: serde_json::Value = serde_json::from_str(&init_text).expect("step1 json");
        let upload_url = init.get("upload_url").and_then(|v| v.as_str()).expect("upload_url");
        let upload_filename = init.get("upload_filename").and_then(|v| v.as_str()).expect("upload_filename");
        agent
            .put(upload_url)
            .set("Content-Type", "image/png")
            .set("Content-Length", &png.len().to_string())
            .send_bytes(&png)
            .expect("step2 PUT");
        println!("step2 PUT ok");
        let reg_body = serde_json::json!({
            "key": "gamerpc-probe-2",
            "upload_filename": upload_filename,
            "visibility": "public",
        })
        .to_string();
        let reg_resp = agent
            .post(&format!("https://discord.com/api/v10/applications/{appid}/assets"))
            .set("Authorization", &auth)
            .set("Content-Type", "application/json")
            .send_bytes(reg_body.as_bytes())
            .expect("step3 register");
        let reg_text = reg_resp.into_string().expect("step3 body");
        println!("step3 register: {reg_text}");
        let reg: serde_json::Value = serde_json::from_str(&reg_text).expect("step3 json");
        if let Some(id) = reg.get("id").and_then(|v| v.as_str()) {
            let cdn = format!("https://cdn.discordapp.com/app-assets/{appid}/{id}.png?size=512");
            match agent.get(&cdn).call() {
                Ok(resp) => {
                    let n = resp.into_string().map(|s| s.len()).unwrap_or(0);
                    println!("CDN {cdn} -> ok bytes~{n}");
                }
                Err(e) => println!("CDN {cdn} -> FAILED {e:?}"),
            }
        }
    }

    #[test]
    #[ignore = "needs network; uploads a tiny test PNG to catbox.moe"]
    fn uploads_tiny_png_live() {
        let rgba = vec![255u8, 0, 0, 255];
        let png = png_bytes(&rgba, 1, 1);
        let url = upload_image_to_catbox(&png, "game-rpc-test.png").expect("catbox upload");
        assert!(url.starts_with("https://files.catbox.moe/"), "unexpected: {url}");
        println!("uploaded: {url}");
    }
}
