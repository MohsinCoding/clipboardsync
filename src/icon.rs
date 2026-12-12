//! The app icon, drawn in code (anti-aliased signed-distance shapes), so there's no .ico to ship:
//! an indigo rounded square with a white "C".

use windows::Win32::Graphics::Gdi::{CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS};
use windows::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, HICON, ICONINFO};

const ACCENT: [f32; 3] = [0x5E as f32, 0x6A as f32, 0xD2 as f32];

pub fn create(size: i32) -> HICON {
    let size = size.max(16);
    let s = size as f32;
    let mut bgra = vec![0u8; (size * size * 4) as usize];

    let radius = s * 0.24;
    let ring_r = s * 0.235;
    let ring_w = s * 0.095;
    let gap = 0.70f32; // half-angle of the C's opening, radians

    for y in 0..size {
        for x in 0..size {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let (cx, cy) = (s / 2.0, s / 2.0);

            // Rounded square.
            let (qx, qy) = ((px - cx).abs() - (s / 2.0 - radius), (py - cy).abs() - (s / 2.0 - radius));
            let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
            let sd_box = outside + qx.max(qy).min(0.0) - radius;
            let box_cov = (0.5 - sd_box).clamp(0.0, 1.0);

            // The "C": a ring with an opening on the right.
            let (dx, dy) = (px - cx, py - cy);
            let dist = (dx * dx + dy * dy).sqrt();
            let ring_cov = (0.5 - ((dist - ring_r).abs() - ring_w / 2.0)).clamp(0.0, 1.0);
            let angle = dy.atan2(dx).abs();
            let gap_cov = ((angle - gap) * ring_r + 0.5).clamp(0.0, 1.0);
            let c = ring_cov * gap_cov;

            let i = ((y * size + x) * 4) as usize;
            let mix = |a: f32| (a + (255.0 - a) * c).round() as u8;
            bgra[i] = mix(ACCENT[2]);
            bgra[i + 1] = mix(ACCENT[1]);
            bgra[i + 2] = mix(ACCENT[0]);
            bgra[i + 3] = (box_cov * 255.0).round() as u8;
        }
    }

    unsafe {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size,
                biHeight: -size, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let Ok(color) = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0) else {
            return HICON::default();
        };
        std::ptr::copy_nonoverlapping(bgra.as_ptr(), bits.cast::<u8>(), bgra.len());
        let mask = CreateBitmap(size, size, 1, 1, None);
        let icon = CreateIconIndirect(&ICONINFO { fIcon: true.into(), hbmMask: mask, hbmColor: color, ..Default::default() })
            .unwrap_or_default();
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        icon
    }
}
