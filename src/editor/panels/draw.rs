use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rangef, Rect, Shape, Stroke, Vec2};
use std::collections::HashMap;
use std::sync::Arc;

use super::{fmt_len, CORNER, CORNER_IN, CUT, PIECE_R};
use crate::clipcache::Wave;
use crate::editor::inspector::fmt_speed;
use crate::i18n::{lang, tr};
use crate::editor::library;
use crate::editor::timeline::Piece;
use crate::ui_kit::theme::*;
use std::sync::{LazyLock, Mutex};

/// Los rótulos de las piezas de la línea: por archivo, lo que dura (y a qué velocidad) en cada versión.
/// El texto solo depende del archivo, el largo, la velocidad y el idioma; con la línea quieta se repite
/// cuadro a cuadro, así que se arma una vez y se reusa. Acotado: el de cada archivo guarda hasta 256
/// largos, y con muchas rutas distintas se limpia entero (recortar sin parar vuelve a llenarlo de a poco).
type PieceLabelMap = HashMap<String, HashMap<(i64, u64, u8), String>>;

static PIECE_LABELS: LazyLock<Mutex<PieceLabelMap>> = LazyLock::new(|| Mutex::new(HashMap::new()));
const PIECE_LABELS_CAP: usize = 256;
const PIECE_LABELS_PATHS_CAP: usize = 512;

/// El rótulo de la pieza, del caché (el `&str` vive mientras el caller no suelte el guard del caché).
fn piece_label<'a>(labels: &'a mut PieceLabelMap, p: &Piece) -> &'a str {
    if labels.len() > PIECE_LABELS_PATHS_CAP {
        labels.clear();
    }
    let key = (p.len, p.speed.to_bits(), lang() as u8);
    let name = p.path.to_string_lossy();
    if !labels.contains_key(name.as_ref()) {
        // Sin caché para ese archivo: se arma y queda guardado (clona la ruta una sola vez).
        labels.entry(name.to_string()).or_default();
    }
    let inner = labels.get_mut(name.as_ref()).unwrap();
    if inner.len() >= PIECE_LABELS_CAP {
        inner.clear();
    }
    inner.entry(key).or_insert_with(|| {
        let how = if p.still() { tr!("  ·  congelado", "  ·  frozen", "  ·  congelado").to_string() } else if p.speed != 1.0 { format!("  ·  {}", fmt_speed(p.speed)) } else { String::new() };
        format!("{}  ·  {}{how}", library::pretty_name(&p.path), fmt_len(p.len))
    })
    .as_str()
}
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
        // El rótulo sale del caché (solo depende del archivo, el largo, la velocidad y el idioma): con la
        // línea quieta se reusa cuadro a cuadro y no se vuelve a armar el texto por cada pieza visible.
        let mut labels = PIECE_LABELS.lock().unwrap();
        let label = piece_label(&mut labels, p);
        let g = one_line(painter, label, FontId::proportional(11.5), r.width() - 22.0);
        drop(labels);
        let badge = Rect::from_min_size(r.min + egui::vec2(6.0, 4.0), g.size() + egui::vec2(10.0, 4.0));
        painter.rect_filled(badge, 4.0, BADGE);
        painter.galley(badge.min + egui::vec2(5.0, 2.0), g, WHITE.gamma_multiply(alpha.max(0.6)));
    }

    // Borde: lo elegido, resaltado.
    if selected {
        painter.rect_stroke(r, PIECE_R, Stroke::new(2.0_f32, piece_selected()));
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
            let ctx = painter.ctx();
            let (ppp, now) = (ctx.pixels_per_point(), ctx.input(|i| i.time));
            let key = WaveKey::of(p, w, ar, clip.clip_rect(), a, pps, alpha, ppp);
            // La malla no cambia mientras no cambie su clave (rect de la pieza, recorte, zoom, ganancia, opacidad
            // ni forma de onda): se arma una vez y se reutiliza. Si hay que rearmarla, se guarda. El mapa vive en
            // `ctx.data_mut` (mutado en el lugar, sin clonar nada por pieza) y sus entradas viejas se van tirando.
            // Adentro del closure no se consulta el contexto (el lock ya lo tiene el mapa): `now`, `ppp` y la
            // clave se calculan afuera, y `wave_mesh` sólo usa esos valores ya traídos.
            // Ojo: al paneo o zoom las claves son absolutas (el rect cambia con cada pixel), así que cada
            // posición distinta rearma las ondas visibles: es lo esperado, la caché sirve para los cuadros en
            // que nada se movió (pausado, o reproducción sin scroll).
            let mesh = ctx.data_mut(|d| {
                let cache = d.get_temp_mut_or_insert_with(egui::Id::new("clippy_wave_mesh_cache"), WaveMeshCache::default);
                match cache.map.get_mut(&key) {
                    Some((t, m)) => {
                        *t = now; // último uso real: así el LRU tira lo que de verdad se dejó de ver
                        m.clone()
                    }
                    None => {
                        let m = Arc::new(wave_mesh(p, w, ar, clip.clip_rect(), a, pps, gain, alpha, mid, half, ppp));
                        cache.map.insert(key, (now, m.clone()));
                        cache.sweep(now);
                        m
                    }
                }
            });
            clip.add(egui::Shape::mesh((*mesh).clone()));
        }
        Some(_) => {
            clip.hline(ar.x_range(), mid, Stroke::new(1.0_f32, muted()));
            note(tr!("Silenciado", "Muted", "Silenciado"));
        }
        None => note(tr!("Cargando audio…", "Loading audio…", "Carregando áudio…")),
    }
}

/// Clave de la caché de ondas: todo lo que puede cambiar la malla dibujada (ver `draw_wave`).
#[derive(Debug, Hash, PartialEq, Eq, Clone)]
struct WaveKey {
    /// Número de la forma de onda: cambia cuando se reemplaza (parcial, completa o leída de la caché).
    gen: u64,
    /// Rect de la pieza y recorte visible, en bits (los puntos fl Float no son claves de hash).
    ar: [u32; 4],
    clip: [u32; 4],
    /// De dónde sale el audio en el archivo (ver `Piece::src_at`).
    src_in: i64,
    start: i64,
    speed: u64,
    /// Dónde empieza la pieza de verdad en pantalla: con ar y clip fijos igual puede correrse.
    a: u32,
    pps: u32,
    gain: u32,
    alpha: u32,
    ppp: u32,
}

impl WaveKey {
    #[allow(clippy::too_many_arguments)]
    fn of(p: &Piece, w: &Wave, ar: Rect, clip: Rect, a: f32, pps: f32, alpha: f32, ppp: f32) -> Self {
        let bits = |r: Rect| [r.min.x.to_bits(), r.min.y.to_bits(), r.max.x.to_bits(), r.max.y.to_bits()];
        Self {
            gen: w.gen(),
            ar: bits(ar),
            clip: bits(clip),
            src_in: p.src_in,
            start: p.start,
            speed: p.speed.to_bits(),
            a: a.to_bits(),
            pps: pps.to_bits(),
            gain: p.gain.min(2.0).to_bits(),
            alpha: alpha.to_bits(),
            ppp: ppp.to_bits(),
        }
    }
}

/// Caché de mallas de ondas por pieza (ver `draw_wave`), para no rearmarlas en cada cuadro.
#[derive(Clone, Default)]
struct WaveMeshCache {
    /// Malla por clave, con la hora del último uso: las que ya no se ven se van tirando.
    map: HashMap<WaveKey, (f64, Arc<egui::Mesh>)>,
}

/// Cuántos vértices de onda se guardan como mucho: una pantalla llena de piezas de audio pasa de largo por
/// poco (cada pieza ancha ronda los 15 mil), y en memoria son menos de 10 MB. Al pasar, se tira primero lo
/// que no se usó hace más de unos segundos y, si aun así sigue pasado, lo menos usado.
const MAX_WAVE_MESH_VERTS: usize = 300_000;
/// Cuántas mallas se guardan como mucho (una por pieza de audio que estuvo en pantalla): acota lo que ocupa
/// el mapa aunque las mallas sean chicas (piezas angostas).
const MAX_WAVE_MESHES: usize = 1024;

impl WaveMeshCache {
    /// Vértices sumados de las mallas guardadas.
    fn verts(&self) -> usize {
        self.map.values().map(|(_, m)| m.vertices.len()).sum()
    }

    /// Cuando se pasa de los límites, tira las que no se usaron hace más de unos segundos (dejan de verse hace
    /// rato y ya no van a servir salvo que el usuario vuelva a ese lugar del zoom) y, si aun así sigue pasado,
    /// una sola pasada ordenada por antigüedad va tirando las menos usadas hasta volver a entrar.
    fn sweep(&mut self, now: f64) {
        if self.map.len() <= MAX_WAVE_MESHES && self.verts() < MAX_WAVE_MESH_VERTS {
            return;
        }
        self.map.retain(|_, (t, _)| now - *t < 5.0);
        if self.map.len() > MAX_WAVE_MESHES || self.verts() > MAX_WAVE_MESH_VERTS {
            let mut verts = self.verts();
            let mut by_age: Vec<(WaveKey, f64)> = self.map.iter().map(|(k, (t, _))| (k.clone(), *t)).collect();
            by_age.sort_by(|a, b| a.1.total_cmp(&b.1));
            for (k, _) in by_age {
                if verts <= MAX_WAVE_MESH_VERTS && self.map.len() <= MAX_WAVE_MESHES {
                    break;
                }
                let (_, m) = self.map.remove(&k).unwrap();
                verts -= m.vertices.len();
            }
        }
    }
}

/// La malla de onda de una pieza: lo mismo que el bucle de `draw_wave`, por separado para poder cachearla.
#[allow(clippy::too_many_arguments)]
fn wave_mesh(p: &Piece, w: &Wave, ar: Rect, clip: Rect, a: f32, pps: f32, gain: f32, alpha: f32, mid: f32, half: f32, ppp: f32) -> egui::Mesh {
    let peak_col = wave().gamma_multiply(alpha * 0.45);
    let rms_col = wave().gamma_multiply(alpha);
    let px = 1.0 / ppp;
    let t_at = |x: f32| p.src_at(p.start + ((x - a) / pps * 1e7) as i64);
    let size = |v: f32| {
        let v = v * gain;
        let db = if v > 0.0 { 20.0 * v.log10() } else { -100.0 };
        (((db + 48.0) / 48.0).clamp(0.0, 1.0) * half).max(px / 2.0)
    };
    let mut mesh = egui::Mesh::default();
    let mut x = (clip.left().max(ar.left()) / px).floor() * px;
    while x < clip.right().min(ar.right()) {
        let (peak, rms) = w.range(t_at(x), t_at(x + px));
        // En las puntas, la barra no pasa de las esquinas redondeadas.
        let room = mid - rounded_span(ar, x + px / 2.0).min;
        let (hp, hr) = (size(peak).min(room), size(rms).min(room));
        mesh.add_colored_rect(Rect::from_min_max(Pos2::new(x, mid - hp), Pos2::new(x + px, mid + hp)), peak_col);
        mesh.add_colored_rect(Rect::from_min_max(Pos2::new(x, mid - hr), Pos2::new(x + px, mid + hr)), rms_col);
        x += px;
    }
    mesh
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::media::{Curve, Frame};
    use crate::editor::library::Info;
    use eframe::egui::{LayerId, Order, RawInput};

    fn piece() -> Piece {
        Piece {
            id: 1,
            path: "a.mp4".into(),
            start: 5_000_0000,
            len: 60_000_0000,
            src_in: 2_000_0000,
            speed: 1.0,
            gain: 1.0,
            muted: false,
            link: 0,
            fade_in: 0,
            fade_out: 0,
            curves: (Curve::default(), Curve::default()),
            frame: Frame::default(),
        }
    }

    fn wave(n: usize) -> Wave {
        (0..n).map(|k| ((k * 7 % 251) as u8, (k * 11 % 201) as u8)).collect()
    }

    fn painter(ctx: &egui::Context) -> egui::Painter {
        egui::Painter::new(ctx.clone(), LayerId::new(Order::Middle, egui::Id::new("test")), Rect::from_min_size(Pos2::ZERO, egui::vec2(40_000.0, 10_000.0)))
    }

    /// Una onda de una hora a `WAVE_BUCKET`: suficiente para que la malla de una pantalla completa cueste.
    const LONG_WAVE: usize = 720_000;

    /// Mide lo que cuesta `draw_wave` por cuadro, armado siempre (como estaba) contra servido de caché: una
    /// pieza de audio de una pantalla completa con una hora de onda visible. Correr a mano con release
    /// (`cargo test --release -- --ignored --nocapture panels::draw`): en debug tarda mucho.
    #[test]
    #[ignore]
    fn wave_mesh_cache_speeds_up_draw_wave() {
        let ctx = egui::Context::default();
        let (ar, a, pps, alpha) = (Rect::from_min_size(Pos2::new(40.0, 10.0), egui::vec2(1_920.0, 60.0)), 40.0, 60.0, 1.0);
        let pie = piece();
        let mut info = Info::default();
        let draw = |info: &Info| {
            let p = painter(&ctx);
            ctx.begin_pass(RawInput::default());
            draw_wave(&p, &pie, Some(info), ar, a, pps, alpha);
            let _ = ctx.end_pass();
        };
        let mut run = |n: usize, fresh_each: bool| {
            let t = std::time::Instant::now();
            for _ in 0..n {
                // Si se rearma siempre (como estaba), cada cuadro una onda nueva (otro número); si no, la misma.
                info.wave = Some(if fresh_each { wave(LONG_WAVE) } else { info.wave.clone().unwrap() });
                draw(&info);
            }
            t.elapsed().as_secs_f64() * 1000.0 / n as f64
        };
        let before = run(5, true);
        let after = run(20, false);
        println!("draw_wave por cuadro: rearmado {before:.2} ms, caché {after:.2} ms");
        assert!((before / after).max(1.0) > 1.0);
    }

    /// La malla servida de caché tiene que ser igual a la recién armada (misma cantidad de barras, mismos
    /// índices y mismos vértices), y una onda nueva (otro número, con el mismo contenido) tiene que rearma.
    #[test]
    fn wave_cache_serves_the_same_mesh() {
        let ctx = egui::Context::default();
        let (ar, a, pps, alpha) = (Rect::from_min_size(Pos2::new(40.0, 10.0), egui::vec2(320.0, 60.0)), 40.0, 60.0, 1.0);
        let pie = piece();
        let info = |w: &Wave| {
            let mut i = Info::default();
            i.wave = Some(w.clone());
            i
        };
        let w = wave(4_000);
        let draw = |info: &Info| {
            let p = painter(&ctx);
            ctx.begin_pass(RawInput::default());
            draw_wave(&p, &pie, Some(info), ar, a, pps, alpha);
            ctx.end_pass()
        };
        draw(&info(&w)); // rearma y guarda
        let out = draw(&info(&w)); // sirve de caché
        let meshes: Vec<&egui::Mesh> = out.shapes.iter().flat_map(|s| if let Shape::Mesh(m) = &s.shape { Some(m) } else { None }).collect();
        assert_eq!(meshes.len(), 1);
        assert!(!meshes[0].vertices.is_empty());
        let p = painter(&ctx);
        ctx.begin_pass(RawInput::default());
        let built = wave_mesh(&pie, &w, ar, ar.shrink(1.0).intersect(p.clip_rect()), a, pps, pie.gain.min(2.0), alpha, ar.center().y, (ar.height() / 2.0 - 4.0).max(1.0), ctx.pixels_per_point());
        let _ = ctx.end_pass();
        assert_eq!(meshes[0].indices, built.indices);
        assert_eq!(meshes[0].vertices.len(), built.vertices.len());
        for (c, b) in meshes[0].vertices.iter().zip(&built.vertices) {
            assert_eq!(c.pos.x.total_cmp(&b.pos.x), std::cmp::Ordering::Equal);
            assert_eq!(c.pos.y.total_cmp(&b.pos.y), std::cmp::Ordering::Equal);
            assert_eq!(c.color, b.color);
        }
        // Una onda reconstruida (mismo contenido, otro número) invalida la caché: su clave es otra y rearma.
        let rebuilt: Wave = (0..4_000).map(|k| ((k * 7 % 251) as u8, (k * 11 % 201) as u8)).collect();
        assert_eq!(rebuilt, w); // mismo contenido
        assert_ne!(WaveKey::of(&pie, &rebuilt, ar, ar, a, pps, alpha, 1.0), WaveKey::of(&pie, &w, ar, ar, a, pps, alpha, 1.0));
    }

    /// El límite por vértices: con muchas mallas guardadas, `sweep` deja el total dentro del tope.
    #[test]
    fn wave_mesh_cache_sweep_bounds_memory() {
        let ctx = egui::Context::default();
        ctx.begin_pass(RawInput::default());
        let mut c = WaveMeshCache::default();
        for k in 0..40i32 {
            let mut m = egui::Mesh::default();
            m.vertices.resize(30_000, egui::epaint::Vertex { pos: Pos2::ZERO, uv: Pos2::ZERO, color: Color32::WHITE });
            let ar = Rect::from_min_max(Pos2::new(10.0 + k as f32, 0.0), Pos2::new(110.0 + k as f32, 60.0));
            c.map.insert(WaveKey::of(&piece(), &wave(4), ar, ar, 10.0, 60.0, 1.0, 1.0), (0.0, Arc::new(m)));
        }
        assert!(c.verts() > MAX_WAVE_MESH_VERTS);
        c.sweep(0.0);
        assert!(c.verts() <= MAX_WAVE_MESH_VERTS);
        let _ = ctx.end_pass();
    }

    /// El tope de entradas: aunque las mallas sean chicas y el total de vértices quede abajo, `sweep` no deja
    /// que el mapa crezca sin límite.
    #[test]
    fn wave_mesh_cache_sweep_bounds_entry_count() {
        let mut c = WaveMeshCache::default();
        for k in 0..1500i32 {
            let mut m = egui::Mesh::default();
            m.vertices.resize(8, egui::epaint::Vertex { pos: Pos2::ZERO, uv: Pos2::ZERO, color: Color32::WHITE });
            let ar = Rect::from_min_max(Pos2::new(10.0 + k as f32, 0.0), Pos2::new(110.0 + k as f32, 60.0));
            c.map.insert(WaveKey::of(&piece(), &wave(4), ar, ar, 10.0, 60.0, 1.0, 1.0), (0.0, Arc::new(m)));
        }
        assert!(c.verts() < MAX_WAVE_MESH_VERTS);
        c.sweep(0.0);
        assert!(c.map.len() <= MAX_WAVE_MESHES);
    }

    /// La clave tiene que cambiar con cada cosa que cambia la malla dibujada, y no con nada más.
    #[test]
    fn wave_key_changes_with_everything_that_changes_the_mesh() {
        let (ar, clip, a, pps, alpha, ppp) = (Rect::from_min_max(Pos2::new(10.0, 10.0), Pos2::new(110.0, 60.0)), Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1000.0, 600.0)), 10.0, 60.0, 1.0, 1.0);
        let (p, w) = (piece(), wave(4));
        let base = WaveKey::of(&p, &w, ar, clip, a, pps, alpha, ppp);
        let same = WaveKey::of(&p, &w, ar, clip, a, pps, alpha, ppp);
        assert_eq!(base, same);
        let mut q = piece();
        q.start += 1;
        assert_ne!(WaveKey::of(&q, &w, ar, clip, a, pps, alpha, ppp), base);
        let mut q = piece();
        q.src_in += 1;
        assert_ne!(WaveKey::of(&q, &w, ar, clip, a, pps, alpha, ppp), base);
        let mut q = piece();
        q.speed = 2.0;
        assert_ne!(WaveKey::of(&q, &w, ar, clip, a, pps, alpha, ppp), base);
        let mut q = piece();
        q.gain = 1.25;
        assert_ne!(WaveKey::of(&q, &w, ar, clip, a, pps, alpha, ppp), base);
        let mut q = piece();
        q.muted = true; // no cambia la clave: la muda no llega a dibujar la onda
        assert_eq!(WaveKey::of(&q, &w, ar, clip, a, pps, alpha, ppp), base);
        assert_ne!(WaveKey::of(&p, &wave(4), ar, clip, a, pps, alpha, ppp), base); // otra onda: otro número
        assert_ne!(WaveKey::of(&p, &w, ar.translate(egui::vec2(1.0, 0.0)), clip, a, pps, alpha, ppp), base);
        assert_ne!(WaveKey::of(&p, &w, ar, clip.translate(egui::vec2(0.5, 0.0)), a, pps, alpha, ppp), base);
        assert_ne!(WaveKey::of(&p, &w, ar, clip, a + 1.0, pps, alpha, ppp), base);
        assert_ne!(WaveKey::of(&p, &w, ar, clip, a, pps * 1.01, alpha, ppp), base);
        assert_ne!(WaveKey::of(&p, &w, ar, clip, a, pps, alpha * 0.5, ppp), base);
        assert_ne!(WaveKey::of(&p, &w, ar, clip, a, pps, alpha, ppp * 2.0), base);
    }
}
