//! Puts CubeType's icon in cubetype.exe, for Explorer, the Start menu and
//! Task Manager. It's drawn by the same code as the tray icon
//! (`src/icon.rs`), so the two can't drift apart.

#[allow(dead_code)]
#[path = "src/icon.rs"]
mod icon;

use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=src/icon.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    if let Err(e) = windows_icon() {
        println!("cargo:warning=cubetype.exe built without its icon: {e}");
    }
}

fn windows_icon() -> Result<(), String> {
    let pngs: Vec<Vec<u8>> = [16, 20, 24, 32, 40, 48, 64, 256]
        .into_iter()
        .map(|size| png(size, &icon::rgba(size, icon::Look::Idle)))
        .collect();
    let out = Path::new(&std::env::var("OUT_DIR").unwrap()).to_path_buf();
    let ico = out.join("cubetype.ico");
    std::fs::write(&ico, ico_of(&pngs)).map_err(|e| e.to_string())?;
    let rc = out.join("cubetype.rc");
    let path = ico.to_string_lossy().replace('\\', "\\\\");
    std::fs::write(&rc, format!("1 ICON \"{path}\"\n")).map_err(|e| e.to_string())?;
    embed_resource::compile(&rc, embed_resource::NONE)
        .manifest_optional()
        .map_err(|e| e.to_string())
}

/// An .ico holding PNGs as they are (which Windows has read since Vista).
fn ico_of(pngs: &[Vec<u8>]) -> Vec<u8> {
    let mut ico = vec![0, 0, 1, 0];
    ico.extend((pngs.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * pngs.len() as u32;
    for png in pngs {
        // The PNG's IHDR has its width and height; 0 means 256 here.
        let side = u32::from_be_bytes(png[16..20].try_into().unwrap());
        let side = if side >= 256 { 0 } else { side as u8 };
        ico.extend([side, side, 0, 0, 1, 0, 32, 0]);
        ico.extend((png.len() as u32).to_le_bytes());
        ico.extend(offset.to_le_bytes());
        offset += png.len() as u32;
    }
    for png in pngs {
        ico.extend(png);
    }
    ico
}

/// A square RGBA image as a PNG.
fn png(size: u32, rgba: &[u8]) -> Vec<u8> {
    let mut raw = Vec::with_capacity(rgba.len() + size as usize);
    for row in rgba.chunks_exact(size as usize * 4) {
        // Each row starts with its filter: none.
        raw.push(0);
        raw.extend_from_slice(row);
    }
    let mut ihdr = Vec::new();
    ihdr.extend(size.to_be_bytes());
    ihdr.extend(size.to_be_bytes());
    // 8 bits per channel, RGBA, then the standard compression, filtering
    // and no interlacing.
    ihdr.extend([8, 6, 0, 0, 0]);
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(&mut png, b"IHDR", &ihdr);
    chunk(&mut png, b"IDAT", &miniz_oxide::deflate::compress_to_vec_zlib(&raw, 10));
    chunk(&mut png, b"IEND", &[]);
    png
}

fn chunk(png: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    png.extend((data.len() as u32).to_be_bytes());
    let start = png.len();
    png.extend(kind);
    png.extend(data);
    let crc = crc32(&png[start..]);
    png.extend(crc.to_be_bytes());
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 == 1 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 };
        }
    }
    !crc
}
