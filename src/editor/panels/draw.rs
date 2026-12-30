use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rangef, Rect, Shape, Stroke, Vec2};

use super::{fmt_len, CORNER, CORNER_IN, CUT, PIECE_R};
use crate::editor::inspector::fmt_speed;
use crate::i18n::tr;
use crate::editor::library;
use crate::editor::timeline::Piece;
use crate::ui_kit::theme::*;
/// Lo que ocupa en x una pieza que va de `a` a `b`: `CUT` más adentro de cada lado y alineado a los píxeles, así el
/// video y el sonido de un clip muestran el corte en el mismo lugar. Una de pocos píxeles se achica menos para
/// seguir viéndose (queda de 2 px, o de lo que mida) entre los huecos de sus vecinas.
pub(super) fn body(ctx: &egui::Context, (a, b): (f32, f32)) -> Rangef {
    let ppp = ctx.pixels_per_point();
    let snap = |x: f32| (x * ppp).round() / ppp;
    let cut = ((b - a - 2.0) / 2.0).clamp(0.0, CUT);
    let left = snap(a + cut);
    Rangef::new(left, snap(b - cut).max(left + 1.0 / ppp))
}

/// Radio de las esquinas de la pieza `r` (en una muy angosta o muy baja, como lo achica egui).
fn piece_radius(r: Rect) -> f32 {
    PIECE_R.min(r.width() / 2.0).min(r.height() / 2.0)
}

/// Alto de la pieza `r` en `x`, sin lo que queda afuera de sus esquinas redondeadas.
fn rounded_span(r: Rect, x: f32) -> Rangef {
    let rad = piece_radius(r);
    let d = rad - (x - r.left()).min(r.right() - x).clamp(0.0, rad);
    let k = rad - (rad * rad - d * d).max(0.0).sqrt();
    Rangef::new(r.top() + k, r.bottom() - k)
}

/// La miniatura `tex` en `tile`, recortada a la pieza `r` y con sus esquinas redondeadas: una malla en franjas
/// verticales, con los mismos puntos de las esquinas que usa egui para el fondo y el borde.
fn rounded_image(painter: &egui::Painter, tex: egui::TextureId, tile: Rect, r: Rect, tint: Color32) {
    let (x0, x1) = (tile.left().max(r.left()), tile.right().min(r.right()));
    if x1 <= x0 {
        return;
    }
    let rad = piece_radius(r);
    let mut xs: Vec<f32> = (0..=8)
        .flat_map(|k| {
            let d = rad * (1.0 - (k as f32 / 8.0 * std::f32::consts::FRAC_PI_2).sin());
            [r.left() + d, r.right() - d]
        })
        .filter(|&x| x > x0 && x < x1)
        .chain([x0, x1])
        .collect();
    xs.sort_by(f32::total_cmp);
    let uv = |p: Pos2| Pos2::new((p.x - tile.left()) / tile.width(), (p.y - tile.top()) / tile.height());
    let mut mesh = egui::Mesh::with_texture(tex);
    for (k, &x) in xs.iter().enumerate() {
        let s = rounded_span(r, x);
        for y in [s.min, s.max] {
            let pos = Pos2::new(x, y);
            mesh.vertices.push(egui::epaint::Vertex { pos, uv: uv(pos), color: tint });
        }
        if k > 0 {
            let i = 2 * k as u32;
            mesh.add_triangle(i - 2, i - 1, i);
            mesh.add_triangle(i - 1, i, i + 1);
        }
    }
    painter.add(Shape::mesh(mesh));
}

/// Una pieza en la línea de tiempo: de `a` a `b` en x, dentro de la franja `row` de su pista. En una pista de
/// video se ven las miniaturas; en una de audio, la forma de onda. Devuelve las miniaturas de los cuadros
/// visibles que todavía no llegaron (esos cuadros quedan vacíos hasta que llegan), para pedirlas primero.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_piece(painter: &egui::Painter, p: &Piece, info: Option<&library::Info>, (a, b): (f32, f32), row: Rect, video: bool, pps: f32, selected: bool, alpha: f32, xfade: (i64, i64)) -> Vec<usize> {
    let r = Rect::from_x_y_ranges(body(painter.ctx(), (a, b)), row.y_range());
    // Culling: una pieza que no se ve en el viewport no gasta fondo, miniaturas, onda, rótulo ni borde.
    // Un margen chico cubre el subpíxel y los bordes de las agarraderas.
    if !r.intersects(painter.clip_rect().expand(4.0)) {
        return Vec::new();
    }
    painter.rect_filled(r, PIECE_R, (if video { track_video() } else { track_audio() }).gamma_multiply(alpha));
    let mut missing = Vec::new();
    if video {
        // Miniaturas: cada cuadro muestra siempre la misma (`thumb_for`), o nada hasta que llega. El cuadro de cada
        // una se cuenta desde el borde de verdad (`a`), así no se corren con el hueco.
        let thumbs = info.map_or(&[][..], |i| &i.thumbs);
        let tile_w = (r.height() * 16.0 / 9.0).floor().max(8.0);
        let mut x = r.left();
        while x < r.right() {
            let tile = Rect::from_min_size(Pos2::new(x, r.top()), egui::vec2(tile_w, r.height()));
            x += tile_w;
            if !tile.intersects(painter.clip_rect()) {
                continue;
            }
            let at = |x: f32| p.src_at(p.start + ((x - a) / pps * 1e7) as i64);
            let Some(i) = library::thumb_for(thumbs, at(tile.left()), at(tile.right())) else { continue };
            match &thumbs[i].tex {
                Some(tex) => rounded_image(painter, tex.id(), tile, r, Color32::WHITE.gamma_multiply(alpha)),
                None => missing.push(i),
            }
        }
    } else {
        draw_wave(painter, p, info, r, a, pps, alpha);
    }
    // Fundidos a negro (o a silencio): lo que todavía no se ve o no se oye, oscuro sobre la curva.
    for (out, fade, crossed) in [(false, p.fade_in, xfade.0 > 0), (true, p.fade_out, xfade.1 > 0)] {
        let curve = if out { p.curves.1 } else { p.curves.0 };
        let w = fade as f32 / 1e7 * pps;
        if crossed || w < 1.0 {
            continue;
        }
        // Del lado de afuera el nivel es 0 (abajo); hacia adentro sube hasta 1 (arriba).
        let at = |k: f32| {
            let x = if out { r.right() - w * k } else { r.left() + w * k };
            Pos2::new(x, r.bottom() - r.height() * curve.shape(k))
        };
        let corner = Pos2::new(if out { r.right() } else { r.left() }, r.top());
        let pts: Vec<Pos2> = (0..=16).map(|k| at(k as f32 / 16.0)).collect();
        let mut mesh = egui::Mesh::default();
        let shade = BLACK.gamma_multiply(0.55 * alpha);
        mesh.colored_vertex(corner, shade);
        for q in &pts {
            mesh.colored_vertex(*q, shade);
        }
        for k in 1..pts.len() as u32 {
            mesh.add_triangle(0, k, k + 1);
        }
        painter.with_clip_rect(r.intersect(painter.clip_rect())).add(Shape::mesh(mesh));
        painter.add(Shape::line(pts, Stroke::new(1.0_f32, WHITE.gamma_multiply(0.8 * alpha))));
    }
    // Etiqueta: en la imagen, y en el sonido solo si va suelto (si no, ya la tiene su pareja).
    if (video || p.link == 0) && r.width() > 70.0 && r.height() >= 22.0 {
        let how = if p.still() { tr!("  ·  congelado", "  ·  frozen", "  ·  congelado").to_string() } else if p.speed != 1.0 { format!("  ·  {}", fmt_speed(p.speed)) } else { String::new() };
        let label = format!("{}  ·  {}{how}", library::pretty_name(&p.path), fmt_len(p.len));
        let g = one_line(painter, label, FontId::proportional(11.5), r.width() - 22.0);
        let badge = Rect::from_min_size(r.min + egui::vec2(6.0, 4.0), g.size() + egui::vec2(10.0, 4.0));
        painter.rect_filled(badge, 4.0, BADGE);
        painter.galley(badge.min + egui::vec2(5.0, 2.0), g, WHITE.gamma_multiply(alpha.max(0.6)));
    }

    // Borde: blanco en lo elegido.
    if selected {
        painter.rect_stroke(r, PIECE_R, Stroke::new(2.0_f32, WHITE));
    } else {
        painter.rect_stroke(r, PIECE_R, Stroke::new(1.0_f32, TRACK_EDGE));
    }
    missing
}

/// Agarraderas de los bordes de una pieza elegida, dentro de `r`.
pub(super) fn draw_grips(painter: &egui::Painter, r: Rect) {
    // Culling: si no se ven, no se dibujan.
    if !r.intersects(painter.clip_rect().expand(4.0)) {
        return;
    }
    for x in [r.left() + 3.0, r.right() - 3.0] {
        let h = Rect::from_center_size(Pos2::new(x, r.center().y), egui::vec2(6.0, r.height()));
        painter.rect_filled(h, 3.0, WHITE);
        painter.line_segment([Pos2::new(x, r.center().y - 8.0), Pos2::new(x, r.center().y + 8.0)], Stroke::new(1.0_f32, BLACK));
    }
}

/// El cuadradito de cada esquina de arriba de una pieza (x de cada fundido), dentro de `r`. Si no entran los dos,
/// quedan uno al lado del otro sin salirse de la pieza (en una muy angosta, más chicos).
pub(super) fn corner_squares((cin, cout): (f32, f32), r: Rect) -> [Rect; 2] {
    let (mut a, mut b) = (cin.max(r.left()) + CORNER_IN, cout.min(r.right()) - CORNER_IN);
    let mut side = CORNER;
    if b - a < CORNER + 1.0 {
        side = CORNER.min((r.width() - 1.0) / 2.0).max(1.0);
        let m = ((a + b) / 2.0).max(r.left() + side + 0.5).min(r.right() - side - 0.5);
        (a, b) = (m - (side + 1.0) / 2.0, m + (side + 1.0) / 2.0);
    }
    [a, b].map(|x| Rect::from_center_size(Pos2::new(x, r.top() + CORNER_IN), Vec2::splat(side)))
}

/// Agarraderas de las esquinas de arriba de una pieza (x de cada una), dentro de `r`.
pub(super) fn draw_corners(painter: &egui::Painter, corners: (f32, f32), r: Rect) {
    // Culling: si no se ven, no se dibujan.
    if !r.intersects(painter.clip_rect().expand(4.0)) {
        return;
    }
    for h in corner_squares(corners, r) {
        painter.rect_filled(h, 2.0, WHITE);
        painter.rect_stroke(h, 2.0, Stroke::new(1.0_f32, BLACK));
    }
}

/// Forma de onda del audio de la pieza en `ar`; `a` es donde empieza la pieza de verdad (`ar` va más adentro).
pub(super) fn draw_wave(painter: &egui::Painter, p: &Piece, info: Option<&library::Info>, ar: Rect, a: f32, pps: f32, alpha: f32) {
    let clip = painter.with_clip_rect(ar.shrink(1.0).intersect(painter.clip_rect()));
    let mid = ar.center().y;
    let half = (ar.height() / 2.0 - 4.0).max(1.0);
    let note = |text: &str| {
        if ar.width() > 80.0 && ar.height() >= 18.0 {
            clip.text(Pos2::new(ar.left() + 8.0, mid), Align2::LEFT_CENTER, text, FontId::proportional(11.5), muted());
        }
    };
    match info.and_then(|i| i.wave.as_ref()) {
        Some(w) if !p.muted => {
            // Una barra por píxel de pantalla, alineada a la grilla (sin huecos ni rayas al arrastrar).
            // Cada barra muestra lo que cae en ese píxel: el pico, claro, y el volumen medio (RMS), más fuerte
            // por dentro. Escala en dB de -48 a 0: el audio bajo (lo normal en clips de juego) se ve, y como el
            // RMS queda varios dB debajo del pico, lo fuerte no se vuelve un bloque.
            let gain = p.gain.min(2.0);
            let peak_col = wave().gamma_multiply(alpha * 0.45);
            let rms_col = wave().gamma_multiply(alpha);
            let px = 1.0 / painter.ctx().pixels_per_point();
            let left = ar.left().max(clip.clip_rect().left());
            let right = ar.right().min(clip.clip_rect().right());
            let t_at = |x: f32| p.src_at(p.start + ((x - a) / pps * 1e7) as i64);
            let size = |v: f32| {
                let v = v * gain;
                let db = if v > 0.0 { 20.0 * v.log10() } else { -100.0 };
                (((db + 48.0) / 48.0).clamp(0.0, 1.0) * half).max(px / 2.0)
            };
            let mut mesh = egui::Mesh::default();
            let mut x = (left / px).floor() * px;
            while x < right {
                let (peak, rms) = w.range(t_at(x), t_at(x + px));
                // En las puntas, la barra no pasa de las esquinas redondeadas.
                let room = mid - rounded_span(ar, x + px / 2.0).min;
                let (hp, hr) = (size(peak).min(room), size(rms).min(room));
                mesh.add_colored_rect(Rect::from_min_max(Pos2::new(x, mid - hp), Pos2::new(x + px, mid + hp)), peak_col);
                mesh.add_colored_rect(Rect::from_min_max(Pos2::new(x, mid - hr), Pos2::new(x + px, mid + hr)), rms_col);
                x += px;
            }
            clip.add(egui::Shape::mesh(mesh));
        }
        Some(_) => {
            clip.hline(ar.x_range(), mid, Stroke::new(1.0_f32, muted()));
            note(tr!("Silenciado", "Muted", "Silenciado"));
        }
        None => note(tr!("Cargando audio…", "Loading audio…", "Carregando áudio…")),
    }
}
