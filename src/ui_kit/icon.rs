//! Ícono de la app (el logo) e ícono de la bandeja.
//! Con el easter egg de Xaste activo, en lugar del logo va el de Xaste.

use windows::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject};
use windows::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, HICON, ICONINFO};

#[path = "icon_draw.rs"]
mod draw;

use crate::easter;

/// Ícono de la bandeja (estado grabando/pausado).
pub fn hicon(size: u32, on: bool) -> HICON {
    let mut px = if easter::enabled() {
        draw::xaste_rgba(size)
    } else {
        draw::app_rgba(size)
    };
    if !on {
        for p in px.as_chunks_mut::<4>().0 {
            p[0] = (p[0] as u16 * 110 / 255) as u8;
            p[1] = (p[1] as u16 * 110 / 255) as u8;
            p[2] = (p[2] as u16 * 110 / 255) as u8;
        }
    }
    // BGRA premultiplicado para GDI.
    let mut bgra = vec![0u8; px.len()];
    for i in (0..px.len()).step_by(4) {
        let a = px[i + 3] as u32;
        bgra[i] = (px[i + 2] as u32 * a / 255) as u8;
        bgra[i + 1] = (px[i + 1] as u32 * a / 255) as u8;
        bgra[i + 2] = (px[i] as u32 * a / 255) as u8;
        bgra[i + 3] = a as u8;
    }
    let mask = vec![0u8; size.div_ceil(16) as usize * 2 * size as usize];
    unsafe {
        let color = CreateBitmap(size as i32, size as i32, 1, 32, Some(bgra.as_ptr() as *const _));
        let mask_bmp = CreateBitmap(size as i32, size as i32, 1, 1, Some(mask.as_ptr() as *const _));
        let ii = ICONINFO { fIcon: true.into(), xHotspot: 0, yHotspot: 0, hbmMask: mask_bmp, hbmColor: color };
        let icon = CreateIconIndirect(&ii).unwrap_or_default();
        let _ = DeleteObject(color);
        let _ = DeleteObject(mask_bmp);
        icon
    }
}

/// Ícono de las ventanas (egui), el que se ve en la barra de tareas.
pub fn window_icon() -> eframe::egui::IconData {
    let rgba = if easter::enabled() { draw::xaste_rgba(64) } else { draw::app_rgba(64) };
    eframe::egui::IconData { rgba, width: 64, height: 64 }
}

/// Píxeles RGBA (64×64, pre-filtrados con Lanczos3) del logo de Botox para la UI.
pub fn botox_rgba_source() -> &'static [u8] {
    draw::BOTOX_64
}

/// Píxeles RGBA (256×256) del logo de Xaste, para dibujarlo en la interfaz.
pub fn xaste_rgba_source() -> &'static [u8] {
    draw::XASTE
}
