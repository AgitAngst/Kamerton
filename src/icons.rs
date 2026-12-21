// Значки окна: значок программы из её exe и свои значки линиями в сетке 24 × 24 набора
// («динамик» и «наружу»/клавиатура есть в наборе GPUI; устройства и «правила» рисуем сами).

use anvil_gpui::gpui::{Canvas, Hsla, PathBuilder, Styled, point, px};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject,
    GetDIBits, GetObjectW, HGDIOBJ,
};
use windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES;
use windows::Win32::UI::Shell::{SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGetFileInfoW};
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, ICONINFO};
use windows::core::PCWSTR;

use crate::sys;

/// Значок exe: ширина, высота и RGBA (не premultiplied). `None` — у файла нет значка.
pub fn exe_icon(path: &str) -> Option<(usize, usize, Vec<u8>)> {
    let wpath = sys::wide(path);
    unsafe {
        let mut info = SHFILEINFOW::default();
        let ok = SHGetFileInfoW(
            PCWSTR(wpath.as_ptr()),
            FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut info),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        );
        if ok == 0 || info.hIcon.is_invalid() {
            return None;
        }
        let out = icon_pixels(info);
        let _ = DestroyIcon(info.hIcon);
        out
    }
}

unsafe fn icon_pixels(info: SHFILEINFOW) -> Option<(usize, usize, Vec<u8>)> {
    unsafe {
        let mut ii = ICONINFO::default();
        GetIconInfo(info.hIcon, &mut ii).ok()?;
        let free = |ii: &ICONINFO| {
            let _ = DeleteObject(HGDIOBJ(ii.hbmColor.0));
            let _ = DeleteObject(HGDIOBJ(ii.hbmMask.0));
        };
        if ii.hbmColor.is_invalid() {
            free(&ii);
            return None;
        }
        let mut bm = BITMAP::default();
        GetObjectW(HGDIOBJ(ii.hbmColor.0), size_of::<BITMAP>() as i32, Some(&mut bm as *mut BITMAP as *mut _));
        let (w, h) = (bm.bmWidth, bm.bmHeight);
        if w <= 0 || h <= 0 {
            free(&ii);
            return None;
        }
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
        let dc = CreateCompatibleDC(None);
        let lines =
            GetDIBits(dc, ii.hbmColor, 0, h as u32, Some(bgra.as_mut_ptr() as *mut _), &mut bmi, DIB_RGB_COLORS);
        // Старые значки без альфы: прозрачность — из маски.
        let has_alpha = bgra.as_chunks::<4>().0.iter().any(|p| p[3] != 0);
        let mut mask = vec![0u8; (w * h * 4) as usize];
        if !has_alpha {
            GetDIBits(dc, ii.hbmMask, 0, h as u32, Some(mask.as_mut_ptr() as *mut _), &mut bmi, DIB_RGB_COLORS);
        }
        let _ = DeleteDC(dc);
        free(&ii);
        if lines == 0 {
            return None;
        }
        let mut rgba = Vec::with_capacity(bgra.len());
        for (i, p) in bgra.as_chunks::<4>().0.iter().enumerate() {
            let a = if has_alpha {
                p[3]
            } else if mask[i * 4] == 0 {
                255
            } else {
                0
            };
            rgba.extend_from_slice(&[p[2], p[1], p[0], a]);
        }
        Some((w as usize, h as usize, rgba))
    }
}

/// Линия в сетке 24 × 24: точки и замкнута ли.
type Polyline = (Vec<(f32, f32)>, bool);

fn circle_points(cx: f32, cy: f32, r: f32, steps: usize) -> Vec<(f32, f32)> {
    (0..=steps)
        .map(|k| {
            let a = std::f32::consts::TAU * k as f32 / steps as f32;
            (cx + r * a.cos(), cy + r * a.sin())
        })
        .collect()
}

fn arc_points(cx: f32, cy: f32, r: f32, from: f32, to: f32, steps: usize) -> Vec<(f32, f32)> {
    (0..=steps)
        .map(|k| {
            let a = from + (to - from) * k as f32 / steps as f32;
            (cx + r * a.cos(), cy + r * a.sin())
        })
        .collect()
}

fn rrect_points(x0: f32, y0: f32, x1: f32, y1: f32, round: f32) -> Vec<(f32, f32)> {
    // Скруглённый прямоугольник одним контуром (дуги углов по 6 отрезков).
    let r = round.min((x1 - x0).min(y1 - y0) / 2.0).max(0.0);
    let mut pts = Vec::new();
    let corners = [
        (x1 - r, y0 + r, -std::f32::consts::FRAC_PI_2, 0.0),
        (x1 - r, y1 - r, 0.0, std::f32::consts::FRAC_PI_2),
        (x0 + r, y1 - r, std::f32::consts::FRAC_PI_2, std::f32::consts::PI),
        (x0 + r, y0 + r, std::f32::consts::PI, 1.5 * std::f32::consts::PI),
    ];
    for (i, (cx, cy, a0, a1)) in corners.iter().enumerate() {
        let arc = arc_points(*cx, *cy, r, *a0, *a1, 6);
        if i == 0 {
            pts.extend(arc);
        } else {
            pts.extend(arc.into_iter().skip(1));
        }
    }
    pts
}

/// Элемент-значок из линий в сетке 24 × 24 заданного размера и толщины (`width` — в сетке).
pub fn line_icon(size: f32, color: Hsla, width: f32, lines: Vec<Polyline>) -> Canvas<()> {
    anvil_gpui::gpui::canvas(
        move |_, _, _| (),
        move |bounds, _window, window, _cx| {
            let side = f32::from(bounds.size.width).min(f32::from(bounds.size.height));
            let scale = side / 24.0;
            let origin = bounds.center() - point(px(12.0 * scale), px(12.0 * scale));
            let at = |x: f32, y: f32| origin + point(px(x * scale), px(y * scale));
            let stroke = px((width * scale).max(1.2));
            for (points, closed) in &lines {
                if points.len() < 2 {
                    continue;
                }
                let mut builder = PathBuilder::stroke(stroke);
                builder.move_to(at(points[0].0, points[0].1));
                for &(x, y) in &points[1..] {
                    builder.line_to(at(x, y));
                }
                if *closed {
                    builder.close();
                }
                if let Ok(path) = builder.build() {
                    window.paint_path(path, color);
                }
            }
        },
    )
    .size(px(size))
}

/// «Динамик»: волны по уровню из набора; крест у «без звука».
pub fn speaker(size: f32, color: Hsla, level: f32, muted: bool) -> Canvas<()> {
    anvil_gpui::icons::speaker(px(size), color, level, muted)
}

/// Вид устройства для значка в списке — по имени, которое дала Windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceKind {
    Speakers,
    Headphones,
    Display,
    Mic,
}

pub fn device_kind(name: &str, capture: bool) -> DeviceKind {
    let n = name.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| n.contains(w));
    if capture {
        DeviceKind::Mic
    } else if has(&["headphone", "headset", "earphone", "наушник", "гарнитур"]) {
        DeviceKind::Headphones
    } else if has(&["hdmi", "displayport", "monitor", "display", "монитор", "дисплей"]) {
        DeviceKind::Display
    } else {
        DeviceKind::Speakers
    }
}

/// Значок устройства линиями в сетке 24 × 24: колонка, наушники, монитор, микрофон.
pub fn device(size: f32, color: Hsla, kind: DeviceKind) -> Canvas<()> {
    let lines = match kind {
        DeviceKind::Speakers => vec![
            (rrect_points(5.0, 2.0, 19.0, 22.0, 2.5), true),
            (circle_points(12.0, 7.0, 1.4, 24), true),
            (circle_points(12.0, 15.0, 4.0, 36), true),
        ],
        DeviceKind::Headphones => vec![
            (arc_points(12.0, 13.0, 8.0, std::f32::consts::PI, 2.0 * std::f32::consts::PI, 16), false),
            (rrect_points(3.0, 14.0, 7.0, 20.0, 1.5), true),
            (rrect_points(17.0, 14.0, 21.0, 20.0, 1.5), true),
        ],
        DeviceKind::Display => vec![
            (rrect_points(3.0, 4.0, 21.0, 16.0, 2.0), true),
            (vec![(9.0, 20.0), (15.0, 20.0)], false),
            (vec![(12.0, 16.0), (12.0, 20.0)], false),
        ],
        DeviceKind::Mic => vec![
            (rrect_points(9.0, 3.0, 15.0, 14.0, 3.0), true),
            (arc_points(12.0, 11.0, 6.0, 0.0, std::f32::consts::PI, 16), false),
            (vec![(12.0, 17.0), (12.0, 21.0)], false),
        ],
    };
    line_icon(size, color, 1.6, lines)
}

/// «Правила» в сетке 24 × 24: три дорожки с ручками на разных местах.
pub fn rules(size: f32, color: Hsla) -> Canvas<()> {
    let mut lines = Vec::new();
    for (y, knob) in [(6.0, 15.0), (12.0, 8.0), (18.0, 17.0)] {
        lines.push((vec![(3.5, y), (20.5, y)], false));
        lines.push((circle_points(knob, y, 2.6, 24), true));
    }
    line_icon(size, color, 1.7, lines)
}

#[cfg(test)]
mod tests {
    use super::{DeviceKind, device_kind};

    #[test]
    fn kind_from_name() {
        assert_eq!(device_kind("Наушники (USB Headset)", false), DeviceKind::Headphones);
        assert_eq!(device_kind("Monitor (HDMI Audio)", false), DeviceKind::Display);
        assert_eq!(device_kind("Speakers (Demo Audio)", false), DeviceKind::Speakers);
        assert_eq!(device_kind("Headset Microphone", true), DeviceKind::Mic);
    }
}
