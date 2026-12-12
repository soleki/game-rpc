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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::icon::png_bytes;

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
