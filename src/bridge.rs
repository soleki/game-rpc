//! Localhost HTTP bridge for the browser extension (see extension/).
//! Binds 127.0.0.1 only. POST /presence {title,status,url,token?,clear?}
//! GET /health -> {"ok":true}. Everything else 404.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::Sender;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct BridgeEvent {
    pub title: String,
    pub status: String,
    pub image: String,
    pub url: String,
    pub clear: bool,
    pub token: String,
}

const ADDR: &str = "127.0.0.1:47822";

fn respond(stream: &mut TcpStream, code: u16, body: &str) {
    let resp = format!(
        "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: POST, GET, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type\r\nAccess-Control-Allow-Private-Network: true\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    let _ = stream.write_all(resp.as_bytes());
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn handle_client(mut stream: TcpStream, tx: &Sender<BridgeEvent>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        match stream.read(&mut chunk) {
            Ok(0) => return,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
                    break pos + 4;
                }
                if buf.len() > 64 * 1024 {
                    respond(&mut stream, 413, "{\"ok\":false,\"error\":\"too large\"}");
                    return;
                }
            }
            Err(_) => return,
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).to_lowercase();
    let mut lines = head.lines();
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_uppercase();
    let path = parts.next().unwrap_or("").to_string();

    if method == "OPTIONS" {
        respond(&mut stream, 204, "");
        return;
    }
    if method == "GET" && path.starts_with("/health") {
        respond(&mut stream, 200, "{\"ok\":true}");
        return;
    }
    if method != "POST" || !path.starts_with("/presence") {
        respond(&mut stream, 404, "{\"ok\":false}");
        return;
    }
    let content_length: usize = head
        .lines()
        .find_map(|l| {
            l.strip_prefix("content-length:")
                .and_then(|v| v.trim().parse::<usize>().ok())
        })
        .unwrap_or(0);
    if content_length > 1024 * 1024 {
        respond(&mut stream, 413, "{\"ok\":false,\"error\":\"too large\"}");
        return;
    }
    while buf.len() < header_end + content_length {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(_) => break,
        }
    }
    let body = &buf[header_end..(header_end + content_length).min(buf.len())];
    let v: serde_json::Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(_) => {
            respond(&mut stream, 400, "{\"ok\":false,\"error\":\"bad json\"}");
            return;
        }
    };
    let ev = BridgeEvent {
        title: v.get("title").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        status: v.get("status").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        image: v.get("image").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        url: v.get("url").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        clear: v.get("clear").and_then(|x| x.as_bool()).unwrap_or(false),
        token: v.get("token").and_then(|x| x.as_str()).unwrap_or("").to_string(),
    };
    crate::tray_log(&format!(
        "bridge req: title='{}' clear={} image='{}' url='{}'",
        ev.title.chars().take(80).collect::<String>(),
        ev.clear,
        ev.image.chars().take(120).collect::<String>(),
        ev.url.chars().take(80).collect::<String>()
    ));
    let _ = tx.send(ev);
    respond(&mut stream, 200, "{\"ok\":true}");
}

pub fn spawn(tx: Sender<BridgeEvent>) {
    std::thread::spawn(move || match TcpListener::bind(ADDR) {
        Ok(listener) => {
            crate::tray_log("bridge listening on 127.0.0.1:47822");
            for stream in listener.incoming() {
                match stream {
                    Ok(s) => handle_client(s, &tx),
                    Err(_) => continue,
                }
            }
        }
        Err(e) => {
            crate::tray_log(&format!("bridge bind failed ({ADDR}): {e}"));
        }
    });
}
