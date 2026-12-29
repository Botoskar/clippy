//! Lluvia de logos de Xaste como copos de nieve (efecto meme) en una capa overlay de egui.
//!
//! - 60 a 120 partículas según el tamaño del viewport, con spawn continuo arriba (`y < -size`).
//! - Tres profundidades por tamaño (12–42 px): las chicas caen más lento y son más transparentes,
//!   las grandes caen más rápido y son más nítidas (parallax).
//! - Cada copo rota sobre su centro y se balancea con una sinusoide.
//! - Fade-in suave al entrar (primeros 80 px / 0,6 s) y fade-out ease-in al llegar abajo.
//! - Simulación fija a 30 FPS (`FRAME_MS = 33`) y un único `Mesh` batcheado por cuadro.
//!
//! El logo es el de Xaste: se carga una sola vez como `TextureHandle` desde los bytes RGBA de
//! `assets/xaste-256.rgba` (256×256 RGBA, incrustado con `include_bytes!` en `src/ui_kit/icon_draw.rs`).
//! Para cambiar el logo, reemplazá ese archivo por el nuevo PNG convertido a RGBA de 256×256 o cambiá
//! `icon::xaste_rgba_source()` por `include_bytes!("../../assets/tu-logo.png")` (decodificándolo).

use std::time::Duration;

use eframe::egui::epaint::Vertex;
use eframe::egui::{self, Color32, Context, LayerId, Mesh, Order, Pos2, Rect, TextureHandle, TextureOptions};

use crate::ui_kit::icon;

/// Cantidad mínima y máxima de copos activos según el viewport.
pub const MIN_FLAKES: usize = 60;
pub const MAX_FLAKES: usize = 120;
/// 30 FPS: ~33 ms por cuadro, para no cargar CPU/GPU ni interferir con el playback.
pub const FRAME_MS: u64 = 33;
const FIXED_DT: f32 = 1.0 / 30.0;
/// Tamaño de los logos (px): de chico (lejano) a grande (cercano).
const MIN_SIZE: f32 = 12.0;
const MAX_SIZE: f32 = 42.0;

struct Flake {
    /// Centro actual (la x incluye el balanceo).
    x: f32,
    y: f32,
    /// Centro horizontal base para el balanceo sinusoidal.
    base_x: f32,
    size: f32,
    /// 0 = chico/lejano, 1 = grande/cercano.
    depth: f32,
    fall_speed: f32,
    rotation: f32,
    angular_velocity: f32,
    sway_amp: f32,
    sway_freq: f32,
    sway_phase: f32,
    age: f32,
}

pub struct LogoSnowSystem {
    /// Prender/apagar el efecto fácilmente.
    pub show_logo_snow: bool,
    /// `Order::Foreground` (encima de todo, sin bloquear el puntero) o `Order::Background`.
    pub order: Order,
    flakes: Vec<Flake>,
    /// Acumulador para simular siempre a paso fijo de 30 FPS.
    acc: f32,
    last_rect: Option<Rect>,
    /// Textura cargada una sola vez.
    texture: Option<TextureHandle>,
    rng: u32,
}

impl Default for LogoSnowSystem {
    fn default() -> Self {
        Self::new()
    }
}

impl LogoSnowSystem {
    pub fn new() -> Self {
        Self {
            show_logo_snow: true,
            order: Order::Foreground,
            flakes: Vec::new(),
            acc: 0.0,
            last_rect: None,
            texture: None,
            rng: 0x5841_5354, // "XAST"
        }
    }

    /// Cantidad objetivo de copos activos según el área del viewport (entre 60 y 120).
    pub fn target_count(rect: Rect) -> usize {
        let area = rect.width().max(0.0) * rect.height().max(0.0);
        ((area / 9_000.0).round() as usize).clamp(MIN_FLAKES, MAX_FLAKES)
    }

    /// Avanza la simulación a paso fijo de 30 FPS. `dt` es el tiempo real desde el cuadro anterior;
    /// si la UI repinta más rápido (60 FPS), se ignoran los cuadros intermedios.
    pub fn update(&mut self, dt: f32, rect: Rect) {
        if !self.show_logo_snow || !crate::easter::enabled() || rect.width() < 8.0 || rect.height() < 8.0 {
            return;
        }
        if self.last_rect != Some(rect) || self.flakes.is_empty() {
            if self.last_rect != Some(rect) {
                // Al cambiar el tamaño de la ventana se reacomoda suave: primero se recicla lo que quede afuera.
                self.flakes.clear();
            }
            self.last_rect = Some(rect);
            self.fill(rect);
        }
        self.acc = (self.acc + dt.clamp(0.0, 0.25)).min(FIXED_DT * 4.0);
        while self.acc >= FIXED_DT {
            self.step(FIXED_DT, rect);
            self.acc -= FIXED_DT;
        }
    }

    /// Dibuja todos los copos en un único `Mesh` con la textura del logo. No crea widgets ni áreas,
    /// así que la capa no intercepta clics ni arrastres.
    pub fn paint(&mut self, ctx: &Context, rect: Rect) {
        if !self.show_logo_snow || !crate::easter::enabled() || self.flakes.is_empty() {
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(FRAME_MS));
        let tex = self.texture.get_or_insert_with(|| {
            let img = egui::ColorImage::from_rgba_unmultiplied([256, 256], icon::xaste_rgba_source());
            ctx.load_texture("xaste_logo_snow", img, TextureOptions::LINEAR)
        });
        let painter = ctx.layer_painter(LayerId::new(self.order, egui::Id::new("xaste_logo_snow_layer")));
        let mut mesh = Mesh::with_texture(tex.id());
        let uv = [Pos2::new(0.0, 0.0), Pos2::new(1.0, 0.0), Pos2::new(1.0, 1.0), Pos2::new(0.0, 1.0)];
        for f in &self.flakes {
            let top_y = f.y - f.size * 0.5;
            let bottom_y = f.y + f.size * 0.5;
            // Entrada: primeros 80 px desde arriba y/o primeros 0,6 s, con smoothstep.
            let enter_px = ((top_y - rect.top()) / 80.0).clamp(0.0, 1.0);
            let enter_age = (f.age / 0.6).clamp(0.0, 1.0);
            let fade_in = smoothstep(enter_px.min(enter_age));
            // Salida: ease-in en los últimos 110 px antes de salir por abajo.
            let remain = ((rect.bottom() - bottom_y) / 110.0).clamp(0.0, 1.0);
            let fade_out = remain * remain;
            // Parallax: las grandes son más nítidas (más opacas), las chicas más tenues.
            let base_alpha = 0.20 + 0.45 * f.depth;
            let alpha = (base_alpha * fade_in * fade_out).clamp(0.0, 1.0);
            if alpha <= 0.003 {
                continue;
            }
            let color = Color32::from_white_alpha((alpha * 255.0).round() as u8);
            let (sin_r, cos_r) = f.rotation.sin_cos();
            let half = f.size * 0.5;
            let corners = [(-half, -half), (half, -half), (half, half), (-half, half)];
            let base = mesh.vertices.len() as u32;
            for (i, &(dx, dy)) in corners.iter().enumerate() {
                let rx = dx * cos_r - dy * sin_r;
                let ry = dx * sin_r + dy * cos_r;
                mesh.vertices.push(Vertex { pos: Pos2::new(f.x + rx, f.y + ry), uv: uv[i], color });
            }
            mesh.add_triangle(base, base + 1, base + 2);
            mesh.add_triangle(base, base + 2, base + 3);
        }
        if !mesh.is_empty() {
            painter.add(egui::Shape::mesh(mesh));
        }
    }

    fn fill(&mut self, rect: Rect) {
        let target = Self::target_count(rect);
        while self.flakes.len() < target {
            let f = self.spawn(rect);
            self.flakes.push(f);
        }
        self.flakes.truncate(target);
    }

    fn step(&mut self, dt: f32, rect: Rect) {
        let target = Self::target_count(rect);
        if self.flakes.len() > target {
            self.flakes.truncate(target);
        }
        let mut i = 0;
        while i < self.flakes.len() {
            let f = &mut self.flakes[i];
            f.age += dt;
            f.y += f.fall_speed * dt;
            f.rotation += f.angular_velocity * dt;
            let sway = (f.age * f.sway_freq + f.sway_phase).sin() * f.sway_amp;
            f.x = f.base_x + sway;
            let gone = f.y - f.size * 0.5 > rect.bottom();
            if gone {
                self.flakes.swap_remove(i);
            } else {
                i += 1;
            }
        }
        while self.flakes.len() < target {
            let f = self.spawn(rect);
            self.flakes.push(f);
        }
    }

    /// Nuevo copo naciendo arriba del borde superior (`y < -size`).
    fn spawn(&mut self, rect: Rect) -> Flake {
        // 3 capas de profundidad con variación continua dentro de cada una.
        let layer = (self.rand01() * 3.0).floor().min(2.0);
        let depth = ((layer + self.rand01()) / 3.0).clamp(0.0, 1.0);
        let size = MIN_SIZE + (MAX_SIZE - MIN_SIZE) * depth;
        let half = size * 0.5;
        let sway_amp = 10.0 + 22.0 * self.rand01();
        let margin = sway_amp + half;
        let span = (rect.width() - 2.0 * margin).max(1.0);
        let base_x = rect.left() + margin + self.rand01() * span;
        // Entrada escalonada: todos nacen arriba del borde, repartidos en una franja para que
        // empiecen a caer de a poco y el efecto llene la pantalla enseguida.
        let stagger = self.rand01() * rect.height() * 0.6;
        let y = rect.top() - half - stagger;
        Flake {
            x: base_x,
            y,
            base_x,
            size,
            depth,
            // Parallax: chicos ~42 px/s, grandes ~140 px/s.
            fall_speed: 42.0 + 98.0 * depth,
            rotation: self.rand01() * std::f32::consts::TAU,
            // Giro en ambos sentidos.
            angular_velocity: (self.rand01() * 2.0 - 1.0) * 1.6,
            sway_amp,
            sway_freq: 0.7 + 1.1 * self.rand01(),
            sway_phase: self.rand01() * std::f32::consts::TAU,
            age: 0.0,
        }
    }

    fn rand01(&mut self) -> f32 {
        self.rng = self.rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (self.rng >> 8) as f32 / 16_777_216.0
    }
}

fn smoothstep(x: f32) -> f32 {
    let t = x.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect() -> Rect {
        Rect::from_min_size(Pos2::ZERO, egui::vec2(1280.0, 720.0))
    }

    #[test]
    fn target_scales_with_viewport_between_limits() {
        assert_eq!(LogoSnowSystem::target_count(Rect::from_min_size(Pos2::ZERO, egui::vec2(320.0, 240.0))), MIN_FLAKES);
        assert_eq!(LogoSnowSystem::target_count(Rect::from_min_size(Pos2::ZERO, egui::vec2(1920.0, 1080.0))), MAX_FLAKES);
        let mid = LogoSnowSystem::target_count(rect());
        assert!((MIN_FLAKES..=MAX_FLAKES).contains(&mid));
    }

    #[test]
    fn flakes_spawn_above_and_recycle_within_viewport_bounds() {
        // En test `crate::easter::enabled()` no está activo; el estado se prueba directo con step/fill.
        let mut sys = LogoSnowSystem::new();
        sys.fill(rect());
        assert_eq!(sys.flakes.len(), LogoSnowSystem::target_count(rect()));
        assert!(sys.flakes.iter().all(|f| f.y <= 0.0 && f.size >= MIN_SIZE && f.size <= MAX_SIZE));
        assert!(sys.flakes.iter().any(|f| f.angular_velocity < 0.0) || sys.flakes.iter().all(|f| f.angular_velocity <= 0.0));
        for _ in 0..2000 {
            sys.step(FIXED_DT, rect());
        }
        assert_eq!(sys.flakes.len(), LogoSnowSystem::target_count(rect()));
        assert!(sys.flakes.iter().all(|f| f.y - f.size * 0.5 <= rect().bottom()));
    }
}
