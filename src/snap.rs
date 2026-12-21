// Снимок окна для проверки вида (`KAMERTON_SNAP=<файл.png>`): кадр берёт eframe, PNG пишем сами —
// без сжатия (deflate «stored»), чтобы не тянуть зависимость ради отладки.

use std::io::Write;

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &x in data {
        a = (a + x as u32) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let mut body = kind.to_vec();
    body.extend_from_slice(data);
    out.extend_from_slice(&body);
    out.extend_from_slice(&crc32(&body).to_be_bytes());
}

/// RGBA → PNG.
pub fn png(width: usize, height: usize, rgba: &[u8]) -> Vec<u8> {
    let mut raw = Vec::with_capacity(height * (width * 4 + 1));
    for row in rgba.chunks_exact(width * 4) {
        raw.push(0);
        raw.extend_from_slice(row);
    }
    let mut z = vec![0x78, 0x01];
    let blocks: Vec<&[u8]> = raw.chunks(65535).collect();
    for (i, b) in blocks.iter().enumerate() {
        z.push(if i + 1 == blocks.len() { 1 } else { 0 });
        z.extend_from_slice(&(b.len() as u16).to_le_bytes());
        z.extend_from_slice(&(!(b.len() as u16)).to_le_bytes());
        z.extend_from_slice(b);
    }
    z.extend_from_slice(&adler32(&raw).to_be_bytes());
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&(width as u32).to_be_bytes());
    ihdr.extend_from_slice(&(height as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    out
}

pub fn save(path: &str, width: usize, height: usize, rgba: &[u8]) {
    let data = png(width, height, rgba);
    match std::fs::File::create(path).and_then(|mut f| f.write_all(&data)) {
        Ok(()) => eprintln!("snapshot saved: {path}"),
        Err(e) => eprintln!("snapshot failed: {e}"),
    }
}

/// Снимок окна в PNG: `PrintWindow` в битмап (работает и для окна за экранами),
/// пиксели — через `GetDIBits`.
#[cfg(windows)]
pub fn window_png(hwnd: isize, path: &str) {
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleBitmap, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
        DeleteObject, GetDC, GetDIBits, HBITMAP, HGDIOBJ, ReleaseDC, SelectObject,
    };
    use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};

    unsafe {
        let shot = (|| -> Option<()> {
            let rect = crate::sys::window_rect(hwnd)?;
            let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
            if w <= 0 || h <= 0 {
                return None;
            }
            let dc = GetDC(None);
            let mem = CreateCompatibleDC(Some(dc));
            let bmp: HBITMAP = CreateCompatibleBitmap(dc, w, h);
            let old = SelectObject(mem, HGDIOBJ(bmp.0));
            // PW_RENDERFULLCONTENT = 2: окно рисуется целиком, включая клиентскую область GPUI.
            let painted = PrintWindow(crate::sys::hwnd(hwnd), mem, PRINT_WINDOW_FLAGS(2)).as_bool();
            let mut bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bgra = vec![0u8; (w * h * 4) as usize];
            let lines = GetDIBits(mem, bmp, 0, h as u32, Some(bgra.as_mut_ptr() as *mut _), &mut bmi, DIB_RGB_COLORS);
            let _ = SelectObject(mem, old);
            let _ = DeleteObject(HGDIOBJ(bmp.0));
            let _ = DeleteDC(mem);
            let _ = ReleaseDC(None, dc);
            if !painted || lines == 0 {
                return None;
            }
            let mut rgba = Vec::with_capacity(bgra.len());
            for p in bgra.as_chunks::<4>().0 {
                rgba.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
            }
            save(path, w as usize, h as usize, &rgba);
            Some(())
        })();
        if shot.is_none() {
            eprintln!("snapshot failed: PrintWindow");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksums_match_known_values() {
        assert_eq!(crc32(b"IEND"), 0xAE42_6082);
        assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
    }

    #[test]
    fn png_has_signature_and_end() {
        let p = png(2, 1, &[255, 0, 0, 255, 0, 255, 0, 255]);
        assert!(p.starts_with(b"\x89PNG"));
        assert!(p.ends_with(&[0xAE, 0x42, 0x60, 0x82]));
    }
}
