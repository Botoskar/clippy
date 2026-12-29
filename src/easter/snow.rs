//! Copos de "nieve" con el logo de Xaste cayendo suave en el fondo de la interfaz (easter egg activo).
//! Se dibuja a 30 fps (un pedido de repintado cada 33 ms), con entrada y salida suaves.

use std::sync::OnceLock;
use std::time::Duration;

use eframe::egui::{self, Color32, Pos2, Rect, Vec2};

use crate::ui_kit::icon;

const FLAKES: usize = 24;
/// 30 fps: no carga el rendimiento de la interfaz.
pub const FRAME_MS: u64 = 33;

struct Flake {
    /// Posición horizontal base (0..1).
    x: f32,
    /// Fase vertical (0..1).
    y: f32,
    /// Vueltas por segundo (caída).
    speed: f32,
    /// Tamaño base en píxeles (se escala con la ventana).
    size: f32,
    sway: f32,
    amp: f32,
    alpha: f32,
    phase: f32,
}

fn flakes() -> &'static [Flake] {
    static CACHE: OnceLock<Vec<Flake>> = OnceLock::new();
    CACHE.get_or_init(|| {
        let mut seed: u32 = 0x5841_5354; // "XAST"
        let mut next = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / 16_777_216.0
        };
        (0..FLAKES)
            .map(|_| Flake {
                x: next(),
                y: next(),
                speed: 0.035 + 0.055 * next(),
                size: 20.0 + 28.0 * next(),
                sway: 0.45 + 0.8 * next(),
                amp: 18.0 + 42.0 * next(),
                alpha: 0.08 + 0.10 * next(),
                phase: next() * std::f32::consts::TAU,
            })
            .collect()
    })
}

fn texture(ctx: &egui::Context) -> egui::TextureHandle {
    let id = egui::Id::new("xaste_snow_logo");
    if let Some(t) = ctx.data(|d| d.get_temp::<egui::TextureHandle>(id)) {
        return t;
    }
    let img = egui::ColorImage::from_rgba_unmultiplied([256, 256], icon::xaste_rgba_source());
    let tex = ctx.load_texture("xaste_snow_logo", img, egui::TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, tex.clone()));
    tex
}

/// Pinta la nieve de logos en el fondo de `ui`. Llamar al principio del panel, antes del contenido.
pub fn paint(ui: &mut egui::Ui) {
    if !crate::easter::enabled() {
        return;
    }
    let rect = ui.max_rect();
    if rect.width() < 8.0 || rect.height() < 8.0 {
        return;
    }
    let ctx = ui.ctx().clone();
    ctx.request_repaint_after(Duration::from_millis(FRAME_MS));
    let t = ctx.input(|i| i.time) as f32;
    let tex = texture(&ctx);
    let scale = rect.width().min(rect.height()) / 560.0;
    let painter = ui.painter().with_clip_rect(rect);
    let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
    for f in flakes() {
        let life = (f.y + t * f.speed).rem_euclid(1.0);
        let size = (f.size * scale).max(10.0);
        let y = rect.top() - size + life * (rect.height() + size * 2.0);
        let x = rect.left() + (f.x + (t * f.sway + f.phase).sin() * f.amp / rect.width()) * rect.width();
        // In y out suave: aparece en el primer 12 % del recorrido y se desvanece en el último 12 %.
        let fade = smooth01(life / 0.12) * smooth01((1.0 - life) / 0.12);
        let alpha = f.alpha * fade;
        if alpha <= 0.002 {
            continue;
        }
        let a = (alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
        let target = Rect::from_center_size(Pos2::new(x, y), Vec2::splat(size));
        painter.image(tex.id(), target, uv, Color32::from_white_alpha(a));
    }
}

fn smooth01(x: f32) -> f32 {
    let u = x.clamp(0.0, 1.0);
    u * u * (3.0 - 2.0 * u)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snow_flakes_are_deterministic_and_soft() {
        let f = flakes();
        assert_eq!(f.len(), FLAKES);
        assert!(f.iter().all(|f| (0.0..=1.0).contains(&f.x) && (0.0..=1.0).contains(&f.y)));
        assert!(f.iter().all(|f| f.alpha > 0.0 && f.alpha <= 0.2));
    }
}
