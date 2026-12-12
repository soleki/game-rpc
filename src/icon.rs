//! Extract an exe's embedded icon to RGBA pixels (for the in-app UI), and a
//! minimal PNG writer (stored DEFLATE blocks — no extra crate) so an icon can
//! be exported and uploaded to the Discord Developer Portal as an asset key.
//! Discord cannot take a local icon directly; portal upload is the only way
//! to turn an exe icon into a Discord thumbnail.

use std::io::{self, Write};
use windows::core::PCWSTR;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, SelectObject,
    BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, HBITMAP,
};
use windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES;
use windows::Win32::UI::Shell::{SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GetIconInfo, PrivateExtractIconsW, HICON, ICONINFO,
};

/// Extract the large icon of `exe_path` as RGBA (unmultiplied alpha).
pub fn extract_icon_rgba(exe_path: &str) -> Option<(Vec<u8>, u32, u32)> {
    let wide: Vec<u16> = exe_path.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let mut info = SHFILEINFOW::default();
        let ok = SHGetFileInfoW(
            PCWSTR(wide.as_ptr()),
            FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut info),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        );
        if ok == 0 || info.hIcon.is_invalid() {
            return None;
        }
        let icon = info.hIcon;
        let result = icon_to_rgba(icon);
        let _ = DestroyIcon(icon);
        result
    }
}

/// Largest embedded icon available (for PNG export / portal upload),
/// falling back to the standard shell icon when extraction fails.
pub fn extract_best_icon_rgba(exe_path: &str) -> Option<(Vec<u8>, u32, u32)> {
    let wide: Vec<u16> = exe_path.encode_utf16().chain(std::iter::once(0)).collect();
    if wide.len() <= 260 {
        let mut arr = [0u16; 260];
        arr[..wide.len()].copy_from_slice(&wide);
        unsafe {
            for size in [256i32, 192, 128, 96, 64, 48, 32] {
                let mut icons = [HICON::default()];
                let count = PrivateExtractIconsW(&arr, 0, size, size, Some(&mut icons), None, 0);
                if count > 0 && !icons[0].is_invalid() {
                    let result = icon_to_rgba(icons[0]);
                    let _ = DestroyIcon(icons[0]);
                    if result.is_some() {
                        return result;
                    }
                }
            }
        }
    }
    extract_icon_rgba(exe_path)
}

unsafe fn icon_to_rgba(icon: windows::Win32::UI::WindowsAndMessaging::HICON) -> Option<(Vec<u8>, u32, u32)> {
    let mut ii = ICONINFO::default();
    GetIconInfo(icon, &mut ii).ok()?;
    let hbm_color = ii.hbmColor;
    let hbm_mask = ii.hbmMask;
    if hbm_color.is_invalid() {
        if !hbm_mask.is_invalid() {
            let _ = DeleteObject(windows::Win32::Graphics::Gdi::HGDIOBJ(hbm_mask.0));
        }
        return None;
    }
    let result = bitmap_to_rgba(hbm_color);
    if !ii.hbmColor.is_invalid() {
        let _ = DeleteObject(windows::Win32::Graphics::Gdi::HGDIOBJ(ii.hbmColor.0));
    }
    if !ii.hbmMask.is_invalid() {
        let _ = DeleteObject(windows::Win32::Graphics::Gdi::HGDIOBJ(ii.hbmMask.0));
    }
    result
}

unsafe fn bitmap_to_rgba(hbmp: HBITMAP) -> Option<(Vec<u8>, u32, u32)> {
    let mut bm = BITMAP::default();
    let n = GetObjectW(
        windows::Win32::Graphics::Gdi::HGDIOBJ(hbmp.0),
        std::mem::size_of::<BITMAP>() as i32,
        Some(&mut bm as *mut BITMAP as *mut std::ffi::c_void),
    );
    if n == 0 || bm.bmWidth <= 0 || bm.bmHeight <= 0 {
        return None;
    }
    let w = bm.bmWidth as u32;
    let h = bm.bmHeight as u32;
    let mut pixels = vec![0u8; (w * h * 4) as usize];
    let dc = CreateCompatibleDC(None);
    let _old = SelectObject(dc, windows::Win32::Graphics::Gdi::HGDIOBJ(hbmp.0));
    let mut bi = BITMAPINFO::default();
    bi.bmiHeader = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: w as i32,
        biHeight: -(h as i32), // top-down
        biPlanes: 1,
        biBitCount: 32,
        biCompression: 0, // BI_RGB
        biSizeImage: (w * h * 4) as u32,
        ..Default::default()
    };
    let copied = GetDIBits(
        dc,
        hbmp,
        0,
        h,
        Some(pixels.as_mut_ptr() as *mut std::ffi::c_void),
        &mut bi,
        DIB_RGB_COLORS,
    );
    let _ = DeleteDC(dc);
    if copied == 0 {
        return None;
    }
    // GetDIBits gives BGRA; some legacy icons carry alpha=0 everywhere — force opaque then.
    let any_alpha = pixels.iter().skip(3).step_by(4).any(|&a| a != 0);
    let mut rgba = Vec::with_capacity(pixels.len());
    for px in pixels.chunks_exact(4) {
        let (b, g, r, a) = (px[0], px[1], px[2], px[3]);
        rgba.push(r);
        rgba.push(g);
        rgba.push(b);
        rgba.push(if any_alpha { a } else { 255 });
    }
    Some((rgba, w, h))
}

// ---------------------------------------------------------------------------
// Minimal PNG writer (8-bit RGBA, stored DEFLATE — valid but uncompressed)
// ---------------------------------------------------------------------------

fn crc32(data: &[u8]) -> u32 {
    let mut table = [[0u32; 256]; 1];
    // build table on the fly (small data, simple)
    for i in 0..256u32 {
        let mut c = i;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xEDB88320 ^ (c >> 1) } else { c >> 1 };
        }
        table[0][i as usize] = c;
    }
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc = table[0][((crc ^ b as u32) & 0xFF) as usize] ^ (crc >> 8);
    }
    crc ^ 0xFFFF_FFFF
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc_data = Vec::with_capacity(4 + data.len());
    crc_data.extend_from_slice(kind);
    crc_data.extend_from_slice(data);
    out.extend_from_slice(&crc32(&crc_data).to_be_bytes());
}

pub fn png_bytes(rgba: &[u8], w: u32, h: u32) -> Vec<u8> {
    // Raw scanlines: filter byte 0 + RGBA row.
    let stride = (w * 4) as usize;
    let mut raw = Vec::with_capacity((stride + 1) * h as usize);
    for y in 0..h as usize {
        raw.push(0);
        raw.extend_from_slice(&rgba[y * stride..(y + 1) * stride]);
    }
    // Properly compressed zlib stream (flate2/miniz_oxide) — much smaller
    // than stored blocks, which helps Discord's image fetcher.
    let zlib = {
        use std::io::Write as _;
        let mut enc =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
        let _ = enc.write_all(&raw);
        enc.finish().unwrap_or_default()
    };

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA, deflate, filter, no interlace

    let mut png = Vec::new();
    png.extend_from_slice(&[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]);
    chunk(&mut png, b"IHDR", &ihdr);
    chunk(&mut png, b"IDAT", &zlib);
    chunk(&mut png, b"IEND", &[]);
    png
}

pub fn write_png(path: &std::path::Path, rgba: &[u8], w: u32, h: u32) -> io::Result<()> {
    if (rgba.len() as u64) < (w as u64) * (h as u64) * 4 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "rgba buffer too small"));
    }
    let png = png_bytes(rgba, w, h);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut f = std::fs::File::create(path)?;
    f.write_all(&png)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "live Windows icon extraction"]
    fn extracts_explorer_icon_and_writes_png() {
        let exe = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into())
            + "\\explorer.exe";
        let (rgba, w, h) = extract_icon_rgba(&exe).expect("explorer icon should extract");
        assert!(w > 0 && h > 0);
        let (_brgba, bw, bh) =
            extract_best_icon_rgba(&exe).expect("best explorer icon should extract");
        println!("best icon: {bw}x{bh}");
        assert!(bw >= w && bh >= h);
        assert_eq!(rgba.len(), (w * h * 4) as usize);
        let path = std::path::Path::new(
            "C:\\Users\\sole_killer123\\AppData\\Local\\Temp\\opencode\\game-rpc-icon-test.png",
        );
        write_png(path, &rgba, w, h).unwrap();
        println!("wrote {path:?} {w}x{h}");
    }

    #[test]
    fn png_roundtrip_structure() {
        let dir = std::env::temp_dir().join(format!("game-rpc-test-{}", std::process::id()));
        let path = dir.join("icon.png");
        let rgba = vec![255u8, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 9, 9, 9, 128];
        write_png(&path, &rgba, 2, 2).unwrap();
        let data = std::fs::read(&path).unwrap();
        assert_eq!(&data[0..8], &[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]);
        assert_eq!(&data[12..16], b"IHDR");
        // every chunk CRC must validate
        let mut i = 8usize;
        while i < data.len() {
            let len = u32::from_be_bytes(data[i..i + 4].try_into().unwrap()) as usize;
            let kind = &data[i + 4..i + 8];
            let crc_stored = u32::from_be_bytes(data[i + 8 + len..i + 12 + len].try_into().unwrap());
            assert_eq!(crc32(&data[i + 4..i + 8 + len]), crc_stored, "crc {kind:?}");
            i += 12 + len;
            if kind == b"IEND" {
                break;
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
