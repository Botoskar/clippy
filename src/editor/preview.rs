//! Vista previa: el lienzo con la proporción elegida y cada imagen recortada, girada y ubicada como se va a
//! exportar; abajo, la proporción y la pantalla completa. Desde el panel del clip se entra a recortar su imagen
//! acá mismo.

use std::time::{Duration, Instant};

use eframe::egui::text::LayoutJob;
use eframe::egui::{self, Align, Align2, Color32, CursorIcon, FontId, Layout, Pos2, Rect, RichText, Sense, Shape, Stroke, Vec2};

use crate::i18n::{tr, trf};
use crate::ui_kit::theme::*;
use super::media::{Frame, Overlay, Placed, Ratio, Sizing};
use super::panels::SEEK_EVERY;
use super::shortcuts::{self, Act};
use super::EditorApp;

/// Proporciones del lienzo que se pueden elegir (None = la del primer clip).
pub(super) const RATIOS: [(Option<Ratio>, &str); 7] = [
    (None, "Original"),
    (Some((16, 9)), "16:9"),
    (Some((9, 16)), "9:16"),
    (Some((1, 1)), "1:1"),
    (Some((4, 5)), "4:5"),
    (Some((4, 3)), "4:3"),
    (Some((21, 9)), "21:9"),
];

/// Alto de la barra de abajo de la vista previa y aire entre ella y la imagen.
const BAR_H: f32 = 34.0;
const BAR_GAP: f32 = 8.0;
/// Recortando: ancho de las formas del recorte, y lo mínimo que tienen que tener al lado de los botones para ir en el
/// mismo renglón (si no, van en uno propio, arriba).
const CROP_SHAPES_W: f32 = 340.0;
const CROP_SHAPES_MIN: f32 = 140.0;
/// Espacio entre los botones de la barra del recorte.
const CROP_GAP: f32 = 8.0;
/// Agarradera de un borde o una esquina (del recorte y del encuadre).
const GRIP: f32 = 14.0;
/// Lo mínimo que puede quedar del recorte (px de pantalla).
const CROP_MIN: f32 = 32.0;
/// Cuántos puntos de pantalla tiene que moverse el mouse para que un clic sobre el clip cuente como arrastre.
pub(super) const FRAME_DRAG_THRESHOLD: f32 = 3.0;
/// La franja (px de pantalla) de un clip que siempre queda visible, por mucho que se lo corra.
pub(super) const KEEP_VISIBLE: f32 = 24.0;
/// En pantalla completa, segundos con el mouse quieto hasta que se esconden la barra y el cursor.
const IDLE_HIDE: f64 = 2.5;
/// Alto de la barra de pantalla completa (con la sombra que la separa del video) y margen de sus controles.
const FS_BAR_H: f32 = 96.0;
const FS_PAD: f32 = 24.0;

/// La vista previa en pantalla completa: solo el video y, abajo, una barra que se esconde con el mouse quieto.
pub(super) struct Fullscreen {
    /// La ventana estaba maximizada: al salir vuelve a estarlo.
    was_maximized: bool,
    /// Cuándo se entró (cada vez la barra arranca visible, sin fundido) y cuándo se movió el mouse.
    since: f64,
    moved: f64,
    /// Arrastrando por la barra de tiempo.
    scrubbing: bool,
}

/// Recortando la imagen de una pieza o de la cámara.
pub(super) struct CropEdit {
    pub(super) target: CropTarget,
    /// El recorte sobre la imagen (girada y espejada en la pieza; la imagen de cámara tal cual), de 0 a 1
    /// (izquierda, arriba, derecha, abajo).
    rect: [f32; 4],
    /// Proporción fija elegida (índice en `crop_shapes`), o libre.
    shape: usize,
    /// Mientras se arrastra: qué bordes se mueven (izquierda, arriba, derecha, abajo) y cómo estaba el recorte.
    drag: Option<([bool; 4], [f32; 4])>,
}

/// Qué imagen se recorta: la de una pieza (el `id`) o la de la cámara.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum CropTarget {
    Piece(u64),
    Cam,
}

/// Las líneas donde quedó pegado el arrastre (px del lienzo): la vertical y la horizontal.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub(super) struct SnapGuides {
    pub(super) v: Option<f32>,
    pub(super) h: Option<f32>,
}

/// Cuántos puntos de pantalla se toleran para que algo se pegue (con el imán).
pub(super) const SNAP_PX: f32 = 8.0;

/// A qué se le agarra el mouse al arrastrar el encuadre: una pieza o la cámara.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum DragTarget {
    Piece(u64),
    Cam,
}

/// Cómo estaba al apretar: el frame de la pieza o el estilo de la caja de la cámara.
enum DragStart {
    Piece(Frame),
    Cam(Overlay),
}

/// Arrastrando un clip o la caja de la cámara en el lienzo: moverlo o redimensionarlo por sus bordes y
/// esquinas. El deshacer se anota un solo paso, recién al cruzar el umbral (`before`); Esc lo cancela sin
/// dejar paso.
pub(super) struct FrameDrag {
    pub(super) target: DragTarget,
    mode: FrameDragMode,
    /// Dónde se apretó (puntos de pantalla).
    press: Pos2,
    /// Cómo estaba al apretar.
    start: DragStart,
    /// Rectángulo completo del encuadre al apretar (px del lienzo).
    start_full: [f32; 4],
    /// Tamaño base del encaje o de la caja base (px del lienzo, antes de la escala).
    base: (f32, f32),
    /// Puntos de pantalla por px del lienzo.
    k: f32,
    /// El lienzo, en px.
    cw: f32,
    ch: f32,
    /// Ya cruzó el umbral: el arrastre está en curso.
    pub(super) active: bool,
    /// Cómo estaba la línea al cruzar el umbral (para el paso de deshacer).
    before: Option<super::Snapshot>,
}

enum FrameDragMode {
    Move,
    /// Qué bordes se mueven: izquierda, arriba, derecha, abajo.
    Resize([bool; 4]),
}

impl FrameDrag {
    /// La pieza a la que apunta el arrastre (0 si es la cámara; `set_frame` no toca nada con 0).
    fn target_id(&self) -> u64 {
        match self.target {
            DragTarget::Piece(id) => id,
            DragTarget::Cam => 0,
        }
    }
}

/// La caja de la cámara como se ve en el lienzo: para dibujarla y para el hit-test.
struct CamGeom {
    piece: u64,
    /// Rectángulo completo en px del lienzo (puede salirse).
    full: [f32; 4],
    placed: Placed,
    screen_full: Rect,
    screen_visible: Rect,
    tex: egui::TextureId,
    alpha: f32,
}

/// A qué se le puede agarrar el mouse sobre el lienzo.
enum Hit {
    /// La agarradera de la pieza elegida: qué bordes mueve.
    Handle(u64, [bool; 4]),
    /// El cuerpo de una capa.
    Body(u64),
    /// La agarradera de la caja de la cámara (elegida): qué bordes mueve.
    CamHandle([bool; 4]),
    /// El cuerpo de la caja de la cámara.
    CamBody,
}

/// Una capa visible del lienzo, con su geometría de pantalla: para dibujar y para el hit-test.
struct LayerGeom {
    id: u64,
    placed: Placed,
    /// Rectángulo completo en px del lienzo (puede salirse).
    full: [f32; 4],
    /// Tamaño del archivo, en px.
    src: (f32, f32),
    screen_full: Rect,
    screen_visible: Rect,
    tex: egui::TextureId,
    alpha: f32,
}

/// Con qué se puede pegar el arrastre (con el imán): cuánto tolera y a qué líneas (px del lienzo: los
/// bordes y el centro del lienzo y, si hay, los de la capa de abajo).
struct SnapCtx {
    on: bool,
    tol: f32,
    xs: Vec<f32>,
    ys: Vec<f32>,
}

/// El target más cercano de la lista a menos de `tol`.
fn nearest(v: &[f32], x: f32, tol: f32) -> Option<(f32, f32)> {
    v.iter()
        .copied()
        .map(|t| (t, (t - x).abs()))
        .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
        .filter(|(_, d)| *d <= tol)
}

/// El rectángulo `r` con sus bordes y centro pegados (el más cercano de cada eje) a las líneas de `snap`:
/// el corrimiento que hizo falta y, si quedó pegado de verdad, la línea de cada eje.
fn apply_snap(r: [f32; 4], snap: &SnapCtx) -> ([f32; 4], [f32; 2], SnapGuides) {
    let mut shift = [0.0_f32, 0.0];
    if !snap.on {
        return (r, shift, SnapGuides::default());
    }
    for (axis, cands, list) in [(0usize, [r[2], (r[0] + r[2]) / 2.0, r[0]], &snap.xs), (1usize, [r[3], (r[1] + r[3]) / 2.0, r[1]], &snap.ys)] {
        let best = cands
            .iter()
            .filter_map(|&c| nearest(list, c, snap.tol).map(|(t, d)| (d, c, t)))
            .min_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        if let Some((_, c, t)) = best {
            shift[axis] = t - c;
        }
    }
    let r = [r[0] + shift[0], r[1] + shift[1], r[2] + shift[0], r[3] + shift[1]];
    (r, shift, guides_of(r, snap))
}

/// La capa de referencia del imán para lo que se arrastra: la inmediatamente inferior a la pieza (las
/// capas van de abajo hacia arriba; si no hay, ninguna) o, para la cámara, la de más abajo.
fn snap_main(geoms: &[LayerGeom], target: DragTarget) -> Option<[f32; 4]> {
    match target {
        DragTarget::Piece(id) => geoms.iter().position(|g| g.id == id).and_then(|i| i.checked_sub(1)).map(|i| geoms[i].full),
        DragTarget::Cam => geoms.first().map(|g| g.full),
    }
}

/// Las líneas de pegado: los lados y el centro del lienzo y, si hay capa de referencia, los suyos (solo los
/// que caen adentro; deduplicados).
fn snap_ctx(on: bool, k: f32, cw: f32, ch: f32, main: Option<[f32; 4]>) -> SnapCtx {
    let mut xs = vec![0.0, cw / 2.0, cw];
    let mut ys = vec![0.0, ch / 2.0, ch];
    if let Some(m) = main {
        for v in [m[0], (m[0] + m[2]) / 2.0, m[2]] {
            if v.is_finite() && (0.0..=cw).contains(&v) {
                xs.push(v);
            }
        }
        for v in [m[1], (m[1] + m[3]) / 2.0, m[3]] {
            if v.is_finite() && (0.0..=ch).contains(&v) {
                ys.push(v);
            }
        }
    }
    for list in [&mut xs, &mut ys] {
        list.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        list.dedup_by(|a, b| (*b - *a).abs() < 0.5);
    }
    SnapCtx { on, tol: SNAP_PX / k, xs, ys }
}

/// Cómo quedó el lienzo en el último cuadro, para que `--test-canvas` sepa dónde tocar (y qué mostró el recorte).
#[derive(Clone)]
#[cfg(feature = "devtools")]
pub(super) struct TestCanvasLayout {
    pub(super) area: Rect,
    pub(super) canvas: Rect,
    pub(super) scale: f32,
    pub(super) cw: f32,
    pub(super) ch: f32,
    /// Cada capa: la pieza y su rectángulo completo y visible (pantalla).
    pub(super) layers: Vec<(u64, Rect, Rect)>,
    /// Las agarraderas de la pieza elegida: el punto de pantalla y qué bordes mueve cada una.
    pub(super) handles: Vec<(Pos2, [bool; 4])>,
    /// La caja de la cámara (pantalla) y sus agarraderas, si se ve y está elegida.
    pub(super) cam: Option<Rect>,
    pub(super) cam_handles: Vec<(Pos2, [bool; 4])>,
    /// Dónde quedó pegado el arrastre, si está pegado.
    pub(super) snap: SnapGuides,
    /// Recortando la cámara (y no una pieza).
    pub(super) crop_cam: bool,
    /// Recortando: la imagen entera en pantalla y el recuadro del recorte.
    pub(super) crop_img: Option<Rect>,
    pub(super) crop_shown: Option<Rect>,
}

/// Las 8 agarraderas de un rectángulo de pantalla (4 esquinas y 4 puntos medios), con qué bordes mueve cada
/// una (izquierda, arriba, derecha, abajo); solo las que caen adentro del lienzo (con 1 px de aire).
fn frame_handles(full: Rect, canvas: Rect) -> Vec<(Pos2, [bool; 4])> {
    let at = [
        (full.left_top(), [true, true, false, false]),
        (full.right_top(), [false, true, true, false]),
        (full.right_bottom(), [false, false, true, true]),
        (full.left_bottom(), [true, false, false, true]),
        (Pos2::new(full.left(), full.center().y), [true, false, false, false]),
        (Pos2::new(full.center().x, full.top()), [false, true, false, false]),
        (Pos2::new(full.right(), full.center().y), [false, false, true, false]),
        (Pos2::new(full.center().x, full.bottom()), [false, false, false, true]),
    ];
    at.into_iter().filter(|(p, _)| canvas.expand(1.0).contains(*p)).collect()
}

/// El cursor de un ajuste de bordes `e` (izquierda, arriba, derecha, abajo), como el del recorte.
fn resize_cursor(e: [bool; 4]) -> CursorIcon {
    match e {
        [true, true, false, false] | [false, false, true, true] => CursorIcon::ResizeNwSe,
        [true, false, false, true] | [false, true, true, false] => CursorIcon::ResizeNeSw,
        [true, false, false, false] | [false, false, true, false] => CursorIcon::ResizeHorizontal,
        _ => CursorIcon::ResizeVertical,
    }
}

/// Qué hay bajo el mouse: primero las agarraderas de la caja de la cámara elegida, después su cuerpo;
/// luego las agarraderas de la pieza elegida y el cuerpo de la capa más arriba.
fn canvas_hit(pos: Pos2, selected: Option<u64>, sel_cam: bool, cam: Option<&CamGeom>, canvas: Rect, geoms: &[LayerGeom]) -> Option<Hit> {
    // Las agarraderas de la cámara, solo si está elegida; su cuerpo, siempre (está encima de todo).
    if let Some(c) = cam {
        if sel_cam && c.screen_full.intersects(canvas) {
            let mut best: Option<(f32, [bool; 4])> = None;
            for (p, e) in frame_handles(c.screen_full, canvas) {
                let d = (pos - p).length();
                if d <= GRIP && best.is_none_or(|(bd, _)| d < bd) {
                    best = Some((d, e));
                }
            }
            if let Some((_, e)) = best {
                return Some(Hit::CamHandle(e));
            }
        }
        if c.screen_visible.contains(pos) {
            return Some(Hit::CamBody);
        }
    }
    if let Some(id) = selected {
        if let Some(g) = geoms.iter().find(|g| g.id == id) {
            if g.screen_full.intersects(canvas) {
                let mut best: Option<(f32, [bool; 4])> = None;
                for (p, e) in frame_handles(g.screen_full, canvas) {
                    let d = (pos - p).length();
                    if d <= GRIP && best.is_none_or(|(bd, _)| d < bd) {
                        best = Some((d, e));
                    }
                }
                if let Some((_, e)) = best {
                    return Some(Hit::Handle(id, e));
                }
            }
        }
    }
    geoms.iter().rev().find(|g| g.screen_visible.contains(pos)).map(|g| Hit::Body(g.id))
}

/// Dónde quedó pegado el rectángulo `r` (bordes y centro contra las líneas de `snap`), si quedó de verdad.
fn guides_of(r: [f32; 4], snap: &SnapCtx) -> SnapGuides {
    let mut g = SnapGuides::default();
    if !snap.on {
        return g;
    }
    for (axis, list) in [(0usize, &snap.xs), (1usize, &snap.ys)] {
        let cands = if axis == 0 { [r[0], (r[0] + r[2]) / 2.0, r[2]] } else { [r[1], (r[1] + r[3]) / 2.0, r[3]] };
        if let Some(t) = cands.iter().flat_map(|c| list.iter().map(move |t| (*t, c - t))).find(|(_, d)| d.abs() < 0.01).map(|(t, _)| t) {
            if axis == 0 {
                g.v = Some(t);
            } else {
                g.h = Some(t);
            }
        }
    }
    g
}

/// La escala y el centro que da arrastrar los bordes `e` desde el encuadre de `d` hasta `(dx, dy)` (px del
/// lienzo), con el clamp de escala (mínimo por `KEEP_VISIBLE` según el borde anclado) y el snap de los
/// bordes arrastrados. Devuelve ([escala x, escala y], [centro x, centro y]); los ejes sin bit conservan
/// `start_scale` y el centro del arranque.
fn drag_resize(d: &FrameDrag, e: [bool; 4], (dx, dy): (f32, f32), start_scale: [f32; 2], snap: &SnapCtx, g: &mut SnapGuides) -> ([f32; 2], [f32; 2]) {
    let (bw, bh) = d.base;
    let (w0, h0) = (d.start_full[2] - d.start_full[0], d.start_full[3] - d.start_full[1]);
    let (keep_x, keep_y) = (w0.min(KEEP_VISIBLE / d.k).min(d.cw / 2.0), h0.min(KEEP_VISIBLE / d.k).min(d.ch / 2.0));
    let min_w = keep_x
        + if e[0] {
            (d.start_full[2] - d.cw).max(0.0)
        } else if e[2] {
            (-d.start_full[0]).max(0.0)
        } else {
            0.0
        };
    let min_h = keep_y
        + if e[1] {
            (d.start_full[3] - d.ch).max(0.0)
        } else if e[3] {
            (-d.start_full[1]).max(0.0)
        } else {
            0.0
        };
    let (mut sc, mut at) = (start_scale, [(d.start_full[0] + d.start_full[2]) / 2.0, (d.start_full[1] + d.start_full[3]) / 2.0]);
    if e[0] || e[2] {
        let sx_min = super::media::SCALE_MIN.max((min_w / bw).min(super::media::SCALE_MAX));
        let mut sx = { let s = if e[0] { (w0 - dx) / bw } else { (w0 + dx) / bw }; if s.is_finite() { s } else { start_scale[0] } }.clamp(sx_min, super::media::SCALE_MAX);
        if snap.on {
            let edge = if e[0] { d.start_full[2] - bw * sx } else { d.start_full[0] + bw * sx };
            if let Some((t, _)) = nearest(&snap.xs, edge, snap.tol) {
                let sx_t = if e[0] { (d.start_full[2] - t) / bw } else { (t - d.start_full[0]) / bw };
                if sx_t.is_finite() && (sx_min..=super::media::SCALE_MAX).contains(&sx_t) {
                    sx = sx_t;
                    g.v = Some(t);
                }
            }
        }
        sc[0] = sx;
        at[0] = if e[0] { d.start_full[2] - bw * sx / 2.0 } else { d.start_full[0] + bw * sx / 2.0 };
    }
    if e[1] || e[3] {
        let sy_min = super::media::SCALE_MIN.max((min_h / bh).min(super::media::SCALE_MAX));
        let mut sy = { let s = if e[1] { (h0 - dy) / bh } else { (h0 + dy) / bh }; if s.is_finite() { s } else { start_scale[1] } }.clamp(sy_min, super::media::SCALE_MAX);
        if snap.on {
            let edge = if e[1] { d.start_full[3] - bh * sy } else { d.start_full[1] + bh * sy };
            if let Some((t, _)) = nearest(&snap.ys, edge, snap.tol) {
                let sy_t = if e[1] { (d.start_full[3] - t) / bh } else { (t - d.start_full[1]) / bh };
                if sy_t.is_finite() && (sy_min..=super::media::SCALE_MAX).contains(&sy_t) {
                    sy = sy_t;
                    g.h = Some(t);
                }
            }
        }
        sc[1] = sy;
        at[1] = if e[1] { d.start_full[3] - bh * sy / 2.0 } else { d.start_full[1] + bh * sy / 2.0 };
    }
    (sc, at)
}

/// El encuadre que da arrastrar desde el arranque de `d` hasta `pos` (puntos de pantalla), con el snap del
/// imán. Mover mantiene la escala y deja siempre visible una franja de `KEEP_VISIBLE`; redimensionar ancla
/// el borde opuesto y clampea la escala entre [`super::media::SCALE_MIN`] y [`super::media::SCALE_MAX`].
fn drag_frame(d: &FrameDrag, pos: Pos2, snap: &SnapCtx) -> (Frame, SnapGuides) {
    let DragStart::Piece(f0) = &d.start else { return (Frame::default(), SnapGuides::default()) };
    let (dx, dy) = ((pos.x - d.press.x) / d.k, (pos.y - d.press.y) / d.k);
    match d.mode {
        FrameDragMode::Move => {
            let [ox0, oy0] = f0.safe_offset();
            let s = f0.safe_scale();
            let (fw, fh) = (d.start_full[2] - d.start_full[0], d.start_full[3] - d.start_full[1]);
            let (keep_x, keep_y) = (fw.min(KEEP_VISIBLE / d.k).min(d.cw / 2.0), fh.min(KEEP_VISIBLE / d.k).min(d.ch / 2.0));
            let (ox_min, ox_max) = ((keep_x - d.cw / 2.0 - fw / 2.0) / d.cw, (d.cw / 2.0 + fw / 2.0 - keep_x) / d.cw);
            let (oy_min, oy_max) = ((keep_y - d.ch / 2.0 - fh / 2.0) / d.ch, (d.ch / 2.0 + fh / 2.0 - keep_y) / d.ch);
            let at = |o: [f32; 2]| {
                let (cx, cy) = (d.cw / 2.0 + o[0] * d.cw, d.ch / 2.0 + o[1] * d.ch);
                [cx - d.base.0 * s[0] / 2.0, cy - d.base.1 * s[1] / 2.0, cx + d.base.0 * s[0] / 2.0, cy + d.base.1 * s[1] / 2.0]
            };
            let o0 = [ox0 + dx / d.cw, oy0 + dy / d.ch];
            let (_, shift, _) = apply_snap(at(o0), snap);
            let o = [(o0[0] + shift[0] / d.cw).clamp(ox_min, ox_max), (o0[1] + shift[1] / d.ch).clamp(oy_min, oy_max)];
            // Guías solo de los ejes que pegaron (y solo si siguen pegados después del clamp).
            let fin = guides_of(at(o), snap);
            let mut g = SnapGuides::default();
            if shift[0] != 0.0 {
                g.v = fin.v;
            }
            if shift[1] != 0.0 {
                g.h = fin.h;
            }
            (Frame { offset: o, scale: s, ..*f0 }, g)
        }
        FrameDragMode::Resize(e) => {
            let [sox, soy] = f0.safe_offset();
            let mut f = Frame { offset: [sox, soy], ..*f0 };
            let mut g = SnapGuides::default();
            let (s, c) = drag_resize(d, e, (dx, dy), f0.safe_scale(), snap, &mut g);
            f.scale = s;
            f.offset = [(c[0] - d.cw / 2.0) / d.cw, (c[1] - d.ch / 2.0) / d.ch];
            (f, g)
        }
    }
}

/// La caja de la cámara que da arrastrar desde el arranque de `d` hasta `pos`, con el snap del imán; el
/// offset es respecto de su caja base (esquina y tamaño), y la escala y el recorte van con ella.
fn drag_cam(d: &FrameDrag, pos: Pos2, snap: &SnapCtx) -> (Overlay, SnapGuides) {
    let DragStart::Cam(o0) = &d.start else { return (Overlay::new(), SnapGuides::default()) };
    let mut ov = o0.clone();
    let (dx, dy) = ((pos.x - d.press.x) / d.k, (pos.y - d.press.y) / d.k);
    let bias = o0.base_bias((d.cw, d.ch));
    let [ssx, ssy] = o0.safe_scale();
    // El centro de la caja con el desplazamiento total `e` (caja base + offset) y su rectángulo.
    let at = |e: [f32; 2], s: [f32; 2]| {
        let (cx, cy) = (d.cw / 2.0 + e[0] * d.cw, d.ch / 2.0 + e[1] * d.ch);
        [cx - d.base.0 * s[0] / 2.0, cy - d.base.1 * s[1] / 2.0, cx + d.base.0 * s[0] / 2.0, cy + d.base.1 * s[1] / 2.0]
    };
    match d.mode {
        FrameDragMode::Move => {
            let e0 = [o0.safe_offset()[0] + bias[0], o0.safe_offset()[1] + bias[1]];
            let (fw, fh) = (d.start_full[2] - d.start_full[0], d.start_full[3] - d.start_full[1]);
            let (keep_x, keep_y) = (fw.min(KEEP_VISIBLE / d.k).min(d.cw / 2.0), fh.min(KEEP_VISIBLE / d.k).min(d.ch / 2.0));
            let (e_min_x, e_max_x) = ((keep_x - d.cw / 2.0 - fw / 2.0) / d.cw, (d.cw / 2.0 + fw / 2.0 - keep_x) / d.cw);
            let (e_min_y, e_max_y) = ((keep_y - d.ch / 2.0 - fh / 2.0) / d.ch, (d.ch / 2.0 + fh / 2.0 - keep_y) / d.ch);
            let e_cand = [e0[0] + dx / d.cw, e0[1] + dy / d.ch];
            let (_, shift, _) = apply_snap(at(e_cand, [ssx, ssy]), snap);
            let e = [(e_cand[0] + shift[0] / d.cw).clamp(e_min_x, e_max_x), (e_cand[1] + shift[1] / d.ch).clamp(e_min_y, e_max_y)];
            ov.offset = [e[0] - bias[0], e[1] - bias[1]];
            let fin = guides_of(at(e, [ssx, ssy]), snap);
            let mut g = SnapGuides::default();
            if shift[0] != 0.0 {
                g.v = fin.v;
            }
            if shift[1] != 0.0 {
                g.h = fin.h;
            }
            (ov, g)
        }
        FrameDragMode::Resize(e) => {
            let mut g = SnapGuides::default();
            let (s, c) = drag_resize(d, e, (dx, dy), [ssx, ssy], snap, &mut g);
            ov.scale = s;
            ov.offset = [(c[0] - d.cw / 2.0) / d.cw - bias[0], (c[1] - d.ch / 2.0) / d.ch - bias[1]];
            (ov, g)
        }
    }
}

/// Proporciones del recorte: libre, la del lienzo y algunas fijas.
fn crop_shapes(canvas: (f32, f32)) -> [(&'static str, Option<f32>); 5] {
    [
        (tr!("Libre", "Free", "Livre"), None),
        (tr!("Lienzo", "Canvas", "Tela"), Some(canvas.0 / canvas.1)),
        ("16:9", Some(16.0 / 9.0)),
        ("9:16", Some(9.0 / 16.0)),
        ("1:1", Some(1.0)),
    ]
}

/// `r` en el rectángulo de pantalla `area` (de 0 a 1 -> px).
fn to_screen(area: Rect, r: [f32; 4]) -> Rect {
    Rect::from_min_max(area.lerp_inside(Vec2::new(r[0], r[1])), area.lerp_inside(Vec2::new(r[2], r[3])))
}

/// La textura en `dst` (pantalla) con el punto del archivo que va en cada esquina (`uv`, como en `Placed`).
fn image_mesh(tex: egui::TextureId, dst: Rect, uv: [[f32; 2]; 4], alpha: f32) -> Shape {
    let mut m = egui::Mesh::with_texture(tex);
    let col = Color32::WHITE.gamma_multiply(alpha);
    for (pos, uv) in [dst.left_top(), dst.right_top(), dst.right_bottom(), dst.left_bottom()].into_iter().zip(uv) {
        m.vertices.push(egui::epaint::Vertex { pos, uv: Pos2::new(uv[0], uv[1]), color: col });
    }
    m.add_triangle(0, 1, 2);
    m.add_triangle(0, 2, 3);
    Shape::mesh(m)
}

/// El recorte más grande con forma `aspect` (ancho / alto, en px) dentro de una imagen de `size` px, centrado.
fn biggest(aspect: f32, size: (f32, f32)) -> [f32; 4] {
    let (w, h) = if size.0 / size.1 > aspect { (aspect * size.1 / size.0, 1.0) } else { (1.0, size.0 / aspect / size.1) };
    [(1.0 - w) / 2.0, (1.0 - h) / 2.0, (1.0 + w) / 2.0, (1.0 + h) / 2.0]
}

impl EditorApp {
    /// La caja de la cámara como se ve (si hay overlay, su reproductor publicó cuadro y una pieza de cámara
    /// cubre el cursor): geometría de pantalla para dibujarla y tocarla.
    fn cam_geom(&self, canvas: Rect, scale: f32, cw: f32, ch: f32) -> Option<CamGeom> {
        let ov = self.cam_of()?;
        let placed = ov.placed((cw, ch))?;
        let full = ov.bounds((cw, ch));
        let piece = self.cam_piece_at(self.pos())?;
        let (tex, alpha) = self.cam_layer.as_ref().map(|(t, _)| (t.id(), self.cam_alpha))?;
        let at = |x: f32, y: f32| canvas.min + Vec2::new(x, y) * scale;
        Some(CamGeom {
            piece,
            placed,
            full,
            screen_full: Rect::from_min_max(at(full[0], full[1]), at(full[2], full[3])),
            screen_visible: Rect::from_min_max(at(placed.dst[0], placed.dst[1]), at(placed.dst[2], placed.dst[3])),
            tex,
            alpha,
        })
    }

    /// La cámara de la segunda pantalla sobre el lienzo: su caja con su encuadre, el cuadro que su
    /// reproductor publicó y la opacidad de sus fundidos.
    fn cam_paint(&self, clip: &egui::Painter, g: &CamGeom) {
        clip.add(image_mesh(g.tex, g.screen_visible, g.placed.uv, g.alpha));
    }
}

impl EditorApp {
    pub(super) fn preview(&mut self, ui: &mut egui::Ui) {
        let full = ui.available_rect_before_wrap();
        // Recortando con la vista previa angosta, la barra tiene dos renglones: las formas arriba y los botones abajo.
        let two_rows = self.crop.is_some() && full.width() - crop_buttons_w(ui) - CROP_GAP < CROP_SHAPES_MIN;
        let bar_h = if two_rows { 2.0 * BAR_H + BAR_GAP } else { BAR_H };
        let area = Rect::from_min_max(full.min, Pos2::new(full.right(), full.bottom() - bar_h - BAR_GAP));
        let bar = Rect::from_min_max(Pos2::new(full.left(), area.bottom() + BAR_GAP), full.max);
        let crop_dead = self.crop.as_ref().is_some_and(|c| match c.target {
            CropTarget::Piece(id) => self.find(id).is_none(),
            CropTarget::Cam => self.cam_of().is_none(),
        });
        if crop_dead {
            self.crop = None;
        }
        if self.crop.is_some() {
            self.crop_view(ui, area, bar);
        } else {
            self.canvas_view(ui, area);
            self.ratio_bar(ui, bar);
        }
    }

    fn canvas_view(&mut self, ui: &mut egui::Ui, area: Rect) {
        let editable = self.fullscreen.is_none();
        let sense = if editable { Sense::click_and_drag() } else { Sense::click() };
        let resp = ui.interact(area, ui.id().with("canvas"), sense);
        let p = ui.painter_at(area);
        let (cw, ch) = self.canvas_shape();
        let scale = (area.width() / cw).min(area.height() / ch);
        let canvas = Rect::from_center_size(area.center(), Vec2::new(cw, ch) * scale);
        p.rect_filled(canvas, 6.0, Color32::BLACK);
        if self.is_empty() {
            p.text(area.center() - egui::vec2(0.0, 12.0), Align2::CENTER_CENTER, tr!("Tu video aparece acá", "Your video shows up here", "Seu vídeo aparece aqui"), FontId::proportional(20.0), TEXT);
            p.text(area.center() + egui::vec2(0.0, 16.0), Align2::CENTER_CENTER, tr!("Elegí un clip de la biblioteca para empezar", "Pick a clip from the library to start", "Escolha um clipe da biblioteca para começar"), FontId::proportional(14.0), MUTED);
            self.abort_frame_drag();
            if resp.clicked() {
                self.toggle_play();
            }
            return;
        }
        if let Some(e) = self.preview_error() {
            let mut job = LayoutJob::simple(e, FontId::proportional(14.0), MUTED, (canvas.width() - 48.0).clamp(120.0, 480.0));
            job.halign = Align::Center;
            let g = p.layout_job(job);
            p.galley(Pos2::new(canvas.center().x, canvas.center().y - g.size().y / 2.0), g, MUTED);
            self.abort_frame_drag();
            if resp.clicked() {
                self.toggle_play();
            }
            return;
        }
        if !editable {
            // En pantalla completa el lienzo no se edita: un arrastre que quedó colgado vuelve a como estaba.
            self.abort_frame_drag();
        }

        let (down, pressed, released, pointer, esc, enter, alt) = ui.input(|i| {
            (
                i.pointer.primary_down(),
                i.pointer.primary_pressed(),
                i.pointer.primary_released(),
                i.pointer.latest_pos(),
                i.key_pressed(egui::Key::Escape),
                i.key_pressed(egui::Key::Enter),
                i.modifiers.alt,
            )
        });
        // Limpieza defensiva: si el arrastre apunta a algo que ya no está, vuelve a como estaba.
        let drag_dead = self
            .frame_drag
            .as_ref()
            .is_some_and(|d| match d.target {
                DragTarget::Piece(id) => self.find(id).is_none(),
                DragTarget::Cam => self.cam_of().is_none(),
            });
        if drag_dead {
            self.abort_frame_drag();
        }

        let collect = |app: &Self| -> Vec<LayerGeom> {
            let mut geoms = Vec::new();
            for l in &app.layers {
                let Some((ti, i)) = app.find(l.piece()) else { continue };
                let frame = app.tracks[ti].clips[i].frame;
                let s = l.tex.size_vec2();
                let Some(placed) = frame.place((s.x, s.y), (cw, ch)) else { continue };
                let Some(full) = frame.bounds((s.x, s.y), (cw, ch)) else { continue };
                if !full.iter().all(|v| v.is_finite()) {
                    continue;
                }
                let at = |x: f32, y: f32| canvas.min + Vec2::new(x, y) * scale;
                geoms.push(LayerGeom {
                    id: l.piece(),
                    placed,
                    full,
                    src: (s.x, s.y),
                    screen_full: Rect::from_min_max(at(full[0], full[1]), at(full[2], full[3])),
                    screen_visible: Rect::from_min_max(at(placed.dst[0], placed.dst[1]), at(placed.dst[2], placed.dst[3])),
                    tex: l.tex.id(),
                    alpha: l.alpha,
                });
            }
            geoms
        };
        let mut geoms = collect(self);
        let mut sel = self.selected_video().map(|(ti, i)| self.tracks[ti].clips[i].id);
        let mut sel_cam = self.selected_cam().is_some();
        let cam = self.cam_geom(canvas, scale, cw, ch);

        let mut click_used = false;
        let mut guides = SnapGuides::default();
        let magnet = self.prefs.magnet && !alt;
        if editable {
            // Apretar: agarrar la caja de la cámara (elegida), una agarradera de lo elegido o el cuerpo de
            // la capa más arriba (y elegirlo).
            if self.frame_drag.is_none() && pressed && down && resp.is_pointer_button_down_on() {
                let press = ui.input(|i| i.pointer.press_origin()).unwrap_or_default();
                match canvas_hit(press, sel, sel_cam, cam.as_ref(), canvas, &geoms) {
                    Some(Hit::CamBody) => {
                        if let (Some(c), Some(ov)) = (cam.as_ref(), self.cam_of().cloned()) {
                            if !(sel_cam && self.selected.len() == 1 && self.selected.contains(&c.piece)) {
                                self.select_only(c.piece);
                            }
                            self.grab_cam(FrameDragMode::Move, press, (scale, cw, ch), c, ov);
                            click_used = true;
                        }
                    }
                    Some(Hit::CamHandle(e)) => {
                        if let (Some(c), Some(ov)) = (cam.as_ref(), self.cam_of().cloned()) {
                            self.grab_cam(FrameDragMode::Resize(e), press, (scale, cw, ch), c, ov);
                            click_used = true;
                        }
                    }
                    Some(Hit::Handle(id, e)) => {
                        if sel != Some(id) {
                            self.select_only(id);
                        }
                        self.grab_frame(id, FrameDragMode::Resize(e), press, (scale, cw, ch), &geoms);
                        click_used = true;
                    }
                    Some(Hit::Body(id)) => {
                        if sel != Some(id) {
                            self.select_only(id);
                        }
                        self.grab_frame(id, FrameDragMode::Move, press, (scale, cw, ch), &geoms);
                        click_used = true;
                    }
                    None => {}
                }
            }
            // El arrastre en curso: umbral, mover cada cuadro (con el imán si está), Esc cancela, Enter
            // confirma y soltar cierra.
            if let Some(mut d) = self.frame_drag.take() {
                let pos = pointer.unwrap_or(d.press);
                if esc && d.active {
                    // Cancelar: vuelve a como estaba y no queda paso de deshacer (el arrastre se descarta).
                    match d.start {
                        DragStart::Piece(f) => self.set_frame(d.target_id(), f),
                        DragStart::Cam(ov) => self.set_cam_raw(ov),
                    }
                    click_used = true;
                    self.frame_click_used = true;
                } else if enter && d.active {
                    // Confirmar: si cambió, un solo paso de deshacer.
                    let changed = match &d.start {
                        DragStart::Piece(f) => self.frame_of(d.target_id()).is_some_and(|n| n != *f),
                        DragStart::Cam(o0) => self.cam_of() != Some(o0),
                    };
                    if changed {
                        if let Some(b) = d.before.take() {
                            self.record(b);
                        }
                    }
                    click_used = true;
                    self.frame_click_used = true;
                } else {
                    // El imán pega a lo mismo mientras dure el arrastre (y al soltar): la capa de referencia
                    // no cambia, así la posición final es la que se vio durante el arrastre.
                    let snap = snap_ctx(magnet, d.k, d.cw, d.ch, snap_main(&geoms, d.target));
                    if down {
                        if !d.active && (pos - d.press).length() >= FRAME_DRAG_THRESHOLD {
                            d.active = true;
                            d.before = Some(self.snapshot());
                            self.pause();
                        }
                        if d.active {
                            match d.target {
                                DragTarget::Piece(id) => {
                                    let (f, g) = drag_frame(&d, pos, &snap);
                                    self.set_frame(id, f);
                                    guides = g;
                                }
                                DragTarget::Cam => {
                                    let (ov, g) = drag_cam(&d, pos, &snap);
                                    self.set_cam_raw(ov);
                                    guides = g;
                                }
                            }
                        }
                        self.frame_drag = Some(d);
                    } else {
                        if d.active {
                            match d.target {
                                DragTarget::Piece(id) => {
                                    let (f, _) = drag_frame(&d, pos, &snap);
                                    self.set_frame(id, f);
                                }
                                DragTarget::Cam => {
                                    let (ov, _) = drag_cam(&d, pos, &snap);
                                    self.set_cam_raw(ov);
                                }
                            }
                            let changed = match &d.start {
                                DragStart::Piece(f) => self.frame_of(d.target_id()).is_some_and(|n| n != *f),
                                DragStart::Cam(o0) => self.cam_of() != Some(o0),
                            };
                            if changed {
                                if let Some(b) = d.before.take() {
                                    self.record(b);
                                }
                            }
                        }
                        click_used = true;
                        self.frame_click_used = false;
                    }
                }
            }
            if released {
                click_used |= std::mem::take(&mut self.frame_click_used);
            }
            // Los frames cambiaron: la geometría para dibujar sale de lo nuevo.
            geoms = collect(self);
            sel = self.selected_video().map(|(ti, i)| self.tracks[ti].clips[i].id);
            sel_cam = self.selected_cam().is_some();
        }
        let cam = self.cam_geom(canvas, scale, cw, ch);

        // Cada imagen como se va a exportar; donde dos piezas se funden, la de arriba encima con su transparencia.
        let clip = p.with_clip_rect(canvas.intersect(p.clip_rect()));
        for g in &geoms {
            clip.add(image_mesh(g.tex, g.screen_visible, g.placed.uv, g.alpha));
        }
        // Encima de todo, la cámara de la segunda pantalla en su caja, si toca en el cursor.
        if let Some(c) = &cam {
            self.cam_paint(&clip, c);
        }
        // El imán: las líneas donde quedó pegado lo que se arrastra.
        let thin = Stroke::new(1.0_f32, WHITE.gamma_multiply(0.75));
        if let Some(x) = guides.v {
            clip.vline(canvas.min.x + x * scale, canvas.y_range(), thin);
        }
        if let Some(y) = guides.h {
            clip.hline(canvas.x_range(), canvas.min.y + y * scale, thin);
        }

        // La selección: el contorno de lo visible y las agarraderas del rectángulo completo que caen en el lienzo.
        if editable {
            if sel_cam {
                if let Some(c) = cam.as_ref().filter(|c| c.screen_full.intersects(canvas)) {
                    let vis = c.screen_full.intersect(canvas);
                    p.rect_stroke(vis, 0.0, Stroke::new(1.5_f32, WHITE));
                    for (pos, _) in frame_handles(c.screen_full, canvas) {
                        let sq = Rect::from_center_size(pos, Vec2::splat(8.0));
                        p.rect_filled(sq, 1.0, WHITE);
                        p.rect_stroke(sq, 1.0, Stroke::new(1.0_f32, BLACK));
                    }
                }
            } else if let Some(g) = sel.and_then(|id| geoms.iter().find(|g| g.id == id)).filter(|g| g.screen_full.intersects(canvas)) {
                let vis = g.screen_full.intersect(canvas);
                p.rect_stroke(vis, 0.0, Stroke::new(1.5_f32, WHITE));
                for (pos, _) in frame_handles(g.screen_full, canvas) {
                    let sq = Rect::from_center_size(pos, Vec2::splat(8.0));
                    p.rect_filled(sq, 1.0, WHITE);
                    p.rect_stroke(sq, 1.0, Stroke::new(1.0_f32, BLACK));
                }
            }
            // El cursor: el modo del arrastre en curso o lo que hay bajo el mouse.
            if let Some(d) = self.frame_drag.as_ref() {
                ui.ctx().set_cursor_icon(match d.mode {
                    FrameDragMode::Move => CursorIcon::Grabbing,
                    FrameDragMode::Resize(e) => resize_cursor(e),
                });
            } else if resp.hovered() {
                if let Some(h) = resp.hover_pos() {
                    let icon = match canvas_hit(h, sel, sel_cam, cam.as_ref(), canvas, &geoms) {
                        Some(Hit::Handle(_, e)) | Some(Hit::CamHandle(e)) => resize_cursor(e),
                        Some(Hit::Body(_)) | Some(Hit::CamBody) => CursorIcon::Grab,
                        None => CursorIcon::Default,
                    };
                    ui.ctx().set_cursor_icon(icon);
                }
            }
        }
        if resp.clicked() && !click_used {
            self.toggle_play();
        }
        #[cfg(feature = "devtools")]
        {
            let handles = sel.and_then(|id| geoms.iter().find(|g| g.id == id)).map(|g| frame_handles(g.screen_full, canvas)).unwrap_or_default();
            let cam_handles = if sel_cam { cam.as_ref().map(|c| frame_handles(c.screen_full, canvas)).unwrap_or_default() } else { Vec::new() };
            ui.ctx().data_mut(|d| {
                d.insert_temp(
                    egui::Id::new("test_canvas_layout"),
                    TestCanvasLayout {
                        area,
                        canvas,
                        scale,
                        cw,
                        ch,
                        layers: geoms.iter().map(|g| (g.id, g.screen_full, g.screen_visible)).collect(),
                        handles,
                        cam: cam.as_ref().map(|c| c.screen_full),
                        cam_handles,
                        snap: guides,
                        crop_cam: false,
                        crop_img: None,
                        crop_shown: None,
                    },
                )
            });
        }
    }

    /// Arma el arrastre de la pieza `id` desde dónde se apretó (`press`). `view` es la escala (puntos de
    /// pantalla por px del lienzo) y el lienzo en px.
    fn grab_frame(&mut self, id: u64, mode: FrameDragMode, press: Pos2, view: (f32, f32, f32), geoms: &[LayerGeom]) {
        let (scale, cw, ch) = view;
        let Some(g) = geoms.iter().find(|g| g.id == id) else { return };
        let Some((ti, i)) = self.find(id) else { return };
        let frame = self.tracks[ti].clips[i].frame;
        self.frame_drag = Some(FrameDrag {
            target: DragTarget::Piece(id),
            mode,
            press,
            start: DragStart::Piece(frame),
            start_full: g.full,
            base: frame.fit_size(g.src, (cw, ch)).unwrap_or((g.full[2] - g.full[0], g.full[3] - g.full[1])),
            k: scale,
            cw,
            ch,
            active: false,
            before: None,
        });
        self.frame_click_used = true;
    }

    /// Arma el arrastre de la caja de la cámara desde dónde se apretó (`press`). La base del ajuste es el
    /// tamaño de su caja base (esquina y tamaño, sin offset ni escala).
    fn grab_cam(&mut self, mode: FrameDragMode, press: Pos2, view: (f32, f32, f32), cam: &CamGeom, ov: Overlay) {
        let (scale, cw, ch) = view;
        let b = ov.place((cw, ch));
        self.frame_drag = Some(FrameDrag {
            target: DragTarget::Cam,
            mode,
            press,
            start: DragStart::Cam(ov),
            start_full: cam.full,
            base: (b[2] - b[0], b[3] - b[1]),
            k: scale,
            cw,
            ch,
            active: false,
            before: None,
        });
        self.frame_click_used = true;
    }

    /// El frame actual de la pieza `id`.
    pub(super) fn frame_of(&self, id: u64) -> Option<Frame> {
        self.find(id).map(|(ti, i)| self.tracks[ti].clips[i].frame)
    }

    /// Un arrastre de encuadre que quedó colgado: si estaba en curso, vuelve a como estaba (sin paso de
    /// deshacer); en cualquier caso no queda nada pendiente.
    pub(super) fn abort_frame_drag(&mut self) {
        if let Some(d) = self.frame_drag.take() {
            if d.active {
                match d.start {
                    DragStart::Piece(f) => self.set_frame(d.target_id(), f),
                    DragStart::Cam(ov) => self.set_cam_raw(ov),
                }
            }
        }
        self.frame_drag = None;
        self.frame_click_used = false;
    }

    /// Barra de abajo: la proporción del lienzo y la pantalla completa.
    fn ratio_bar(&mut self, ui: &mut egui::Ui, bar: Rect) {
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(bar).layout(Layout::right_to_left(Align::Center)));
        let tip = format!("{} ({})", Act::Fullscreen.label(), shortcuts::short(&self.prefs.keys, Act::Fullscreen));
        ui.add_enabled_ui(!self.is_empty(), |ui| {
            if icon_only_button(ui, Glyph::Fullscreen, Kind::Secondary, &tip).clicked() {
                self.toggle_fullscreen();
            }
        });
        let current = RATIOS.iter().find(|r| r.0 == self.ratio).map_or("Original", |r| r.1);
        let r = button(&mut ui, current, Kind::Secondary).on_hover_text(tr!("Forma del video: horizontal, vertical, cuadrado…", "Video shape: landscape, portrait, square…", "Formato do vídeo: horizontal, vertical, quadrado…"));
        let menu = ui.id().with("ratio_menu");
        if r.clicked() {
            ui.memory_mut(|m| m.toggle_popup(menu));
        }
        let mut pick = None;
        let first = self.edit().first_video().and_then(|c| self.loader.probe(&c.path)).map(|p| (p.width, p.height));
        egui::popup_above_or_below_widget(&ui, menu, &r, egui::AboveOrBelow::Above, egui::PopupCloseBehavior::CloseOnClick, |ui| {
            ui.set_min_width(170.0);
            for (ratio, label) in RATIOS {
                let tip = match (ratio, first) {
                    (None, Some((w, h))) => trf!("Como el primer clip ({w}×{h})", "Like the first clip ({w}×{h})", "Como o primeiro clipe ({w}×{h})"),
                    (None, None) => tr!("Como el primer clip", "Like the first clip", "Como o primeiro clipe").to_string(),
                    (Some((w, h)), _) => trf!("{w} de ancho por {h} de alto", "{w} wide by {h} tall", "{w} de largura por {h} de altura"),
                };
                if ui.add(egui::Button::new(label).selected(ratio == self.ratio)).on_hover_text(tip).clicked() {
                    pick = Some(ratio);
                }
            }
        });
        if let Some(r) = pick {
            self.set_ratio(r);
        }
        ui.label(RichText::new(tr!("Proporción", "Aspect ratio", "Proporção")).size(13.0).color(MUTED));
    }

    /// Entra o sale de la pantalla completa (sin clips no hay nada que ver).
    pub(super) fn toggle_fullscreen(&mut self) {
        if self.fullscreen.is_some() {
            self.exit_fullscreen();
        } else if !self.is_empty() {
            let (now, max) = self.ctx.input(|i| (i.time, i.viewport().maximized.unwrap_or(false)));
            self.ctx.memory_mut(|m| m.close_popup());
            self.ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
            self.fullscreen = Some(Fullscreen { was_maximized: max, since: now, moved: now, scrubbing: false });
        }
    }

    /// Vuelve a la ventana como estaba.
    pub(super) fn exit_fullscreen(&mut self) {
        let Some(fs) = self.fullscreen.take() else { return };
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        if fs.was_maximized {
            self.ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
        }
        if fs.scrubbing {
            if let Some(t) = self.scrub_t.take() {
                self.seek(t);
            }
        }
    }

    /// Pantalla completa: el lienzo con negro alrededor y la barra de abajo mientras se mueve el mouse.
    pub(super) fn fullscreen_view(&mut self, ui: &mut egui::Ui) {
        let full = ui.max_rect();
        ui.painter().rect_filled(full, 0.0, Color32::BLACK);
        self.canvas_view(ui, full);
        let bar = Rect::from_min_max(Pos2::new(full.left(), full.bottom() - FS_BAR_H), full.max);
        let (now, moved, hover) = ui.input(|i| (i.time, i.pointer.delta() != Vec2::ZERO || i.pointer.any_pressed(), i.pointer.hover_pos()));
        let Some(fs) = self.fullscreen.as_mut() else { return };
        if moved {
            fs.moved = now;
        }
        // Con el mouse encima de la barra (o arrastrando la de tiempo) no se esconde.
        let held = fs.scrubbing || hover.is_some_and(|h| bar.contains(h));
        let idle = now - fs.moved;
        let show = held || idle < IDLE_HIDE;
        if show && !held {
            // Un solo cuadro más, cuando toca esconderla.
            ui.ctx().request_repaint_after(Duration::from_secs_f64(IDLE_HIDE - idle));
        }
        let a = if reduced_motion() {
            f32::from(u8::from(show))
        } else {
            ui.ctx().animate_bool_with_time_and_easing(egui::Id::new("fs_bar").with(fs.since.to_bits()), show, T_FADE, ease_out)
        };
        if !show {
            ui.ctx().set_cursor_icon(CursorIcon::None);
        }
        if a > 0.0 {
            self.fullscreen_bar(ui, bar, a);
        }
    }

    /// Barra de pantalla completa (con opacidad `a`): reproducir, el tiempo, la barra para moverse y salir.
    fn fullscreen_bar(&mut self, ui: &mut egui::Ui, bar: Rect, a: f32) {
        // Una sombra de abajo hacia arriba para que se lea sobre cualquier imagen.
        let mut m = egui::Mesh::default();
        let (top, bottom) = (Color32::TRANSPARENT, BADGE.gamma_multiply(a));
        for (pos, col) in [(bar.left_top(), top), (bar.right_top(), top), (bar.right_bottom(), bottom), (bar.left_bottom(), bottom)] {
            m.colored_vertex(pos, col);
        }
        m.add_triangle(0, 1, 2);
        m.add_triangle(0, 2, 3);
        ui.painter().add(Shape::mesh(m));
        // Un clic en la barra (fuera de los controles) no pausa el video.
        ui.interact(bar, ui.id().with("fs_bar"), Sense::click());

        let row = Rect::from_min_max(Pos2::new(bar.left() + FS_PAD, bar.bottom() - FS_PAD - 40.0), Pos2::new(bar.right() - FS_PAD, bar.bottom() - FS_PAD));
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(row).layout(Layout::left_to_right(Align::Center)));
        ui.multiply_opacity(a);
        ui.spacing_mut().item_spacing.x = 16.0;
        let tip = format!("{} ({})", Act::PlayPause.label(), shortcuts::short(&self.prefs.keys, Act::PlayPause));
        if play_button(&mut ui, self.playing, 40.0).on_hover_text(tip).clicked() {
            self.toggle_play();
        }
        // El ancho del tiempo más largo, así la barra no se mueve mientras cambian los números.
        let total = self.total();
        let font = FontId::proportional(15.0);
        let widest = ui.painter().layout_no_wrap(format!("{0}  /  {0}", fmt_time(total)), font, TEXT).size().x;
        let time = format!("{}  /  {}", fmt_time(self.pos()), fmt_time(total));
        ui.allocate_ui_with_layout(egui::vec2(widest, 40.0), Layout::left_to_right(Align::Center), |ui| {
            ui.label(RichText::new(time).size(15.0).color(TEXT));
        });
        let mut exit = false;
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            exit = icon_only_button(ui, Glyph::ExitFullscreen, Kind::Ghost, tr!("Salir de pantalla completa (Esc)", "Exit fullscreen (Esc)", "Sair da tela cheia (Esc)")).clicked();
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 40.0), Sense::click_and_drag());
            self.seek_bar(ui, rect, &resp);
        });
        if exit {
            self.exit_fullscreen();
        }
    }

    /// Barra para moverse por el video: el cursor sigue al mouse en cada cuadro y el video, como mucho cada
    /// `SEEK_EVERY` (como al arrastrar el cursor en la línea de tiempo).
    fn seek_bar(&mut self, ui: &egui::Ui, rect: Rect, resp: &egui::Response) {
        let total = self.total().max(1);
        let t_at = |x: f32| (((x - rect.left()) / rect.width()).clamp(0.0, 1.0) as f64 * total as f64) as i64;
        let x_at = |t: i64| rect.left() + rect.width() * (t as f32 / total as f32).clamp(0.0, 1.0);
        let down = resp.is_pointer_button_down_on();
        if let (true, Some(h)) = (down, resp.interact_pointer_pos()) {
            let t = t_at(h.x);
            if self.scrub_t != Some(t) {
                self.scrub_t = Some(t);
                ui.ctx().request_repaint(); // el tiempo de la barra se dibujó antes que esto
            }
            if t != self.clock.pos() {
                if ui.input(|i| i.pointer.any_pressed()) || self.last_seek.elapsed() > SEEK_EVERY {
                    self.seek(t);
                    self.last_seek = Instant::now();
                } else {
                    ui.ctx().request_repaint_after(SEEK_EVERY);
                }
            }
        } else if self.fullscreen.as_ref().is_some_and(|f| f.scrubbing) {
            if let Some(t) = self.scrub_t.take() {
                if t != self.clock.pos() {
                    self.seek(t);
                }
            }
        }
        if let Some(fs) = self.fullscreen.as_mut() {
            fs.scrubbing = down;
        }

        let hot = down || resp.hovered();
        let h = if hot { 6.0 } else { 4.0 };
        let track = Rect::from_center_size(rect.center(), egui::vec2(rect.width(), h));
        let x = x_at(self.pos());
        let p = ui.painter();
        p.rect_filled(track, h / 2.0, WHITE.gamma_multiply(0.3));
        p.rect_filled(Rect::from_min_max(track.min, Pos2::new(x, track.bottom())), h / 2.0, WHITE);
        for &m in &self.markers {
            p.rect_filled(Rect::from_center_size(Pos2::new(x_at(m), track.center().y), egui::vec2(2.0, h + 6.0)), 1.0, MUTED);
        }
        if hot {
            p.circle_filled(Pos2::new(x, track.center().y), 7.0, WHITE);
        }
        // El tiempo bajo el mouse, arriba de la barra.
        if let Some(hp) = resp.hover_pos().filter(|_| !down) {
            let g = p.layout_no_wrap(fmt_time(t_at(hp.x)), FontId::proportional(13.0), TEXT);
            let r = Rect::from_center_size(Pos2::new(hp.x, rect.top() - 6.0 - g.size().y / 2.0), g.size() + egui::vec2(12.0, 6.0));
            let r = r.translate(egui::vec2((rect.left() - r.left()).max(0.0) + (rect.right() - r.right()).min(0.0), 0.0));
            p.rect_filled(r, 4.0, BADGE);
            p.galley(r.center() - g.size() / 2.0, g, TEXT);
        }
        if resp.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
    }

    /// Empieza a recortar la imagen de lo elegido, con el cursor sobre esa pieza.
    pub(super) fn start_crop(&mut self) {
        let Some((ti, i)) = self.selected_video() else { return };
        // El recorte usa el lienzo completo para él: un arrastre de encuadre activo vuelve a como estaba
        // (sin paso de deshacer) y los pendientes quedan limpios.
        self.abort_frame_drag();
        let p = &self.tracks[ti].clips[i];
        let [l, t, r, b] = p.frame.crop;
        let (a, z) = (p.frame.view(l, t), p.frame.view(r, b));
        let rect = [a[0].min(z[0]), a[1].min(z[1]), a[0].max(z[0]), a[1].max(z[1])];
        let (id, start, end) = (p.id, p.start, p.end());
        if !(start..end).contains(&self.pos()) {
            self.seek(start);
        }
        self.pause();
        self.crop = Some(CropEdit { target: CropTarget::Piece(id), rect, shape: 0, drag: None });
    }

    /// Empieza a recortar la imagen de la cámara, con el cursor en un tramo donde se ve (si no, lleva el
    /// cursor al primero). El recuadro va en fracciones de la imagen de la cámara, tal cual.
    pub(super) fn start_crop_cam(&mut self) {
        let Some(ov) = self.cam_of().cloned() else { return };
        self.abort_frame_drag();
        if self.cam_piece_at(self.pos()).is_none() {
            let start = self.cam_track().filter(|ti| !self.tracks[*ti].hidden).and_then(|ti| self.tracks[ti].clips.iter().map(|p| p.start).min());
            if let Some(start) = start {
                self.seek(start);
            }
        }
        self.pause();
        self.crop = Some(CropEdit { target: CropTarget::Cam, rect: ov.safe_crop(), shape: 0, drag: None });
    }

    fn crop_view(&mut self, ui: &mut egui::Ui, area: Rect, bar: Rect) {
        let Some(mut c) = self.crop.take() else { return };
        if c.target == CropTarget::Cam {
            self.crop_view_cam(ui, area, bar, c);
            return;
        }
        let CropTarget::Piece(id) = c.target else { return };
        let Some((ti, i)) = self.find(id) else { return };
        let frame = self.tracks[ti].clips[i].frame;
        // La imagen entera (sin recortar), girada y espejada como se va a ver.
        let whole = Frame { crop: [0.0, 0.0, 1.0, 1.0], sizing: Sizing::Whole, ..frame };
        let p = ui.painter_at(area);
        let layer = self.layers.iter().find(|l| l.piece() == id);
        let Some(l) = layer else {
            p.text(area.center(), Align2::CENTER_CENTER, tr!("Llevá el cursor a un lugar donde se vea este clip", "Move the playhead to where this clip is visible", "Leve o cursor a um ponto onde este clipe apareça"), FontId::proportional(14.0), MUTED);
            self.crop_bar(ui, bar, c, (16.0, 9.0));
            return;
        };
        let s = l.tex.size_vec2();
        let (vw, vh) = whole.view_size((s.x, s.y));
        let k = (area.width() / vw).min(area.height() / vh);
        let img = Rect::from_center_size(area.center(), Vec2::new(vw, vh) * k);
        p.add(image_mesh(l.tex.id(), img, [whole.source(0.0, 0.0), whole.source(1.0, 0.0), whole.source(1.0, 1.0), whole.source(0.0, 1.0)], 1.0));

        // Arrastrar un borde, una esquina o todo el recuadro.
        let resp = ui.interact(img.expand(GRIP), ui.id().with("crop"), Sense::drag());
        let shown = to_screen(img, c.rect);
        let edges_at = |h: Pos2| -> Option<[bool; 4]> {
            let near = |a: f32, b: f32| (a - b).abs() <= GRIP;
            let inside_y = (shown.top() - GRIP..=shown.bottom() + GRIP).contains(&h.y);
            let inside_x = (shown.left() - GRIP..=shown.right() + GRIP).contains(&h.x);
            let e = [near(h.x, shown.left()) && inside_y, near(h.y, shown.top()) && inside_x, near(h.x, shown.right()) && inside_y, near(h.y, shown.bottom()) && inside_x];
            if e.iter().any(|&x| x) {
                Some(e)
            } else if shown.contains(h) {
                Some([true; 4])
            } else {
                None
            }
        };
        if resp.drag_started() {
            c.drag = resp.interact_pointer_pos().and_then(edges_at).map(|e| (e, c.rect));
        }
        if let (Some((e, from)), true) = (c.drag, resp.dragged()) {
            let d = resp.interact_pointer_pos().unwrap_or_default() - ui.input(|i| i.pointer.press_origin()).unwrap_or_default();
            let (dx, dy) = (d.x / img.width(), d.y / img.height());
            let aspect = crop_shapes(self.canvas_shape())[c.shape].1;
            c.rect = drag_crop(from, e, (dx, dy), (CROP_MIN / img.width(), CROP_MIN / img.height()), aspect.map(|a| a * vh / vw));
        }
        if resp.drag_stopped() {
            c.drag = None;
        }
        let hover = resp.hover_pos().or(resp.interact_pointer_pos()).and_then(|h| c.drag.map(|d| d.0).or_else(|| edges_at(h)));
        if let Some(e) = hover {
            ui.ctx().set_cursor_icon(match e {
                [true, true, true, true] => CursorIcon::Move,
                [true, true, false, false] | [false, false, true, true] => CursorIcon::ResizeNwSe,
                [true, false, false, true] | [false, true, true, false] => CursorIcon::ResizeNeSw,
                [true, false, false, false] | [false, false, true, false] => CursorIcon::ResizeHorizontal,
                _ => CursorIcon::ResizeVertical,
            });
        }

        // Lo que queda afuera, oscuro; el recuadro con sus tercios y sus esquinas.
        let r = to_screen(img, c.rect);
        #[cfg(feature = "devtools")]
        ui.ctx().data_mut(|d| {
            d.insert_temp(
                egui::Id::new("test_canvas_layout"),
                TestCanvasLayout { area, canvas: img, scale: k, cw: vw, ch: vh, layers: Vec::new(), handles: Vec::new(), cam: None, cam_handles: Vec::new(), snap: SnapGuides::default(), crop_cam: false, crop_img: Some(img), crop_shown: Some(r) },
            )
        });
        for out in [
            Rect::from_min_max(img.min, Pos2::new(img.right(), r.top())),
            Rect::from_min_max(Pos2::new(img.left(), r.bottom()), img.max),
            Rect::from_min_max(Pos2::new(img.left(), r.top()), Pos2::new(r.left(), r.bottom())),
            Rect::from_min_max(Pos2::new(r.right(), r.top()), Pos2::new(img.right(), r.bottom())),
        ] {
            p.rect_filled(out, 0.0, SCRIM);
        }
        let thin = Stroke::new(1.0_f32, WHITE.gamma_multiply(0.35));
        for k in [1.0, 2.0] {
            p.vline(r.left() + r.width() * k / 3.0, r.y_range(), thin);
            p.hline(r.x_range(), r.top() + r.height() * k / 3.0, thin);
        }
        p.rect_stroke(r, 0.0, Stroke::new(1.5_f32, WHITE));
        let arm = 14.0_f32.min(r.width() / 3.0).min(r.height() / 3.0);
        for (corner, dx, dy) in [(r.left_top(), 1.0, 1.0), (r.right_top(), -1.0, 1.0), (r.right_bottom(), -1.0, -1.0), (r.left_bottom(), 1.0, -1.0)] {
            p.add(Shape::line(vec![corner + egui::vec2(arm * dx, 0.0), corner, corner + egui::vec2(0.0, arm * dy)], Stroke::new(3.5_f32, WHITE)));
        }
        self.crop_bar(ui, bar, c, (vw, vh));
    }

    /// Recortando la imagen de la cámara: la imagen entera tal cual (sin giro ni espejo), el recuadro en
    /// fracciones directas.
    fn crop_view_cam(&mut self, ui: &mut egui::Ui, area: Rect, bar: Rect, mut c: CropEdit) {
        let p = ui.painter_at(area);
        let (tex_id, s) = match self.cam_layer.as_ref() {
            Some((tex, _)) => (tex.id(), tex.size_vec2()),
            None => {
                p.text(area.center(), Align2::CENTER_CENTER, tr!("Llevá el cursor a un lugar donde se vea este clip", "Move the playhead to where this clip is visible", "Leve o cursor a um ponto onde este clipe apareça"), FontId::proportional(14.0), MUTED);
                self.crop_bar(ui, bar, c, (16.0, 9.0));
                return;
            }
        };
        let (vw, vh) = (s.x, s.y);
        let k = (area.width() / vw).min(area.height() / vh);
        let img = Rect::from_center_size(area.center(), Vec2::new(vw, vh) * k);
        p.add(image_mesh(tex_id, img, [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]], 1.0));

        // Arrastrar un borde, una esquina o todo el recuadro (igual que en una pieza).
        let resp = ui.interact(img.expand(GRIP), ui.id().with("crop"), Sense::drag());
        let shown = to_screen(img, c.rect);
        let edges_at = |h: Pos2| -> Option<[bool; 4]> {
            let near = |a: f32, b: f32| (a - b).abs() <= GRIP;
            let inside_y = (shown.top() - GRIP..=shown.bottom() + GRIP).contains(&h.y);
            let inside_x = (shown.left() - GRIP..=shown.right() + GRIP).contains(&h.x);
            let e = [near(h.x, shown.left()) && inside_y, near(h.y, shown.top()) && inside_x, near(h.x, shown.right()) && inside_y, near(h.y, shown.bottom()) && inside_x];
            if e.iter().any(|&x| x) {
                Some(e)
            } else if shown.contains(h) {
                Some([true; 4])
            } else {
                None
            }
        };
        if resp.drag_started() {
            c.drag = resp.interact_pointer_pos().and_then(edges_at).map(|e| (e, c.rect));
        }
        if let (Some((e, from)), true) = (c.drag, resp.dragged()) {
            let d = resp.interact_pointer_pos().unwrap_or_default() - ui.input(|i| i.pointer.press_origin()).unwrap_or_default();
            let (dx, dy) = (d.x / img.width(), d.y / img.height());
            let aspect = crop_shapes(self.canvas_shape())[c.shape].1;
            c.rect = drag_crop(from, e, (dx, dy), (CROP_MIN / img.width(), CROP_MIN / img.height()), aspect.map(|a| a * vh / vw));
        }
        if resp.drag_stopped() {
            c.drag = None;
        }
        let hover = resp.hover_pos().or(resp.interact_pointer_pos()).and_then(|h| c.drag.map(|d| d.0).or_else(|| edges_at(h)));
        if let Some(e) = hover {
            ui.ctx().set_cursor_icon(match e {
                [true, true, true, true] => CursorIcon::Move,
                [true, true, false, false] | [false, false, true, true] => CursorIcon::ResizeNwSe,
                [true, false, false, true] | [false, true, true, false] => CursorIcon::ResizeNeSw,
                [true, false, false, false] | [false, false, true, false] => CursorIcon::ResizeHorizontal,
                _ => CursorIcon::ResizeVertical,
            });
        }

        // Lo que queda afuera, oscuro; el recuadro con sus tercios y sus esquinas.
        let r = to_screen(img, c.rect);
        #[cfg(feature = "devtools")]
        ui.ctx().data_mut(|d| {
            d.insert_temp(
                egui::Id::new("test_canvas_layout"),
                TestCanvasLayout { area, canvas: img, scale: k, cw: vw, ch: vh, layers: Vec::new(), handles: Vec::new(), cam: None, cam_handles: Vec::new(), snap: SnapGuides::default(), crop_cam: true, crop_img: Some(img), crop_shown: Some(r) },
            )
        });
        for out in [
            Rect::from_min_max(img.min, Pos2::new(img.right(), r.top())),
            Rect::from_min_max(Pos2::new(img.left(), r.bottom()), img.max),
            Rect::from_min_max(Pos2::new(img.left(), r.top()), Pos2::new(r.left(), r.bottom())),
            Rect::from_min_max(Pos2::new(r.right(), r.top()), Pos2::new(img.right(), r.bottom())),
        ] {
            p.rect_filled(out, 0.0, SCRIM);
        }
        let thin = Stroke::new(1.0_f32, WHITE.gamma_multiply(0.35));
        for k in [1.0, 2.0] {
            p.vline(r.left() + r.width() * k / 3.0, r.y_range(), thin);
            p.hline(r.x_range(), r.top() + r.height() * k / 3.0, thin);
        }
        p.rect_stroke(r, 0.0, Stroke::new(1.5_f32, WHITE));
        let arm = 14.0_f32.min(r.width() / 3.0).min(r.height() / 3.0);
        for (corner, dx, dy) in [(r.left_top(), 1.0, 1.0), (r.right_top(), -1.0, 1.0), (r.right_bottom(), -1.0, -1.0), (r.left_bottom(), 1.0, -1.0)] {
            p.add(Shape::line(vec![corner + egui::vec2(arm * dx, 0.0), corner, corner + egui::vec2(0.0, arm * dy)], Stroke::new(3.5_f32, WHITE)));
        }
        self.crop_bar(ui, bar, c, (vw, vh));
    }

    /// Barra de abajo mientras se recorta: la forma del recorte y terminar. Enter aplica y Esc cancela.
    fn crop_bar(&mut self, ui: &mut egui::Ui, bar: Rect, mut c: CropEdit, size: (f32, f32)) {
        // Un renglón (las formas a la izquierda, los botones a la derecha) o dos, si `preview` le dio el alto de dos.
        let (shapes_row, buttons_row) = if bar.height() > BAR_H {
            (Rect::from_min_size(bar.min, egui::vec2(bar.width(), BAR_H)), Rect::from_min_max(Pos2::new(bar.left(), bar.bottom() - BAR_H), bar.max))
        } else {
            (bar, bar)
        };
        let shapes_w = if shapes_row == buttons_row { bar.width() - crop_buttons_w(ui) - CROP_GAP } else { bar.width() };
        let mut row = ui.new_child(egui::UiBuilder::new().max_rect(shapes_row).layout(Layout::left_to_right(Align::Center)));
        let shapes = crop_shapes(self.canvas_shape());
        let opts: Vec<(usize, &str)> = shapes.iter().enumerate().map(|(k, (label, _))| (k, *label)).collect();
        row.allocate_ui(egui::vec2(shapes_w.min(CROP_SHAPES_W), 32.0), |ui| {
            if seg(ui, &mut c.shape, &opts) {
                if let Some(a) = shapes[c.shape].1 {
                    c.rect = biggest(a, size);
                }
            }
        });
        let (mut done, mut cancel) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
        let mut row = ui.new_child(egui::UiBuilder::new().max_rect(buttons_row).layout(Layout::right_to_left(Align::Center)));
        {
            let ui = &mut row;
            ui.spacing_mut().item_spacing.x = CROP_GAP;
            let [ok, no, all] = crop_buttons();
            done |= button(ui, ok, Kind::Secondary).on_hover_text("Enter").clicked();
            cancel |= button(ui, no, Kind::Ghost).on_hover_text("Esc").clicked();
            if button(ui, all, Kind::Ghost)
                .on_hover_text(tr!("Volver a la imagen entera", "Back to the whole picture", "Voltar à imagem inteira"))
                .clicked()
            {
                c.rect = [0.0, 0.0, 1.0, 1.0];
                c.shape = 0;
            }
        }
        if done {
            match c.target {
                CropTarget::Piece(id) => {
                    if let Some((ti, i)) = self.find(id) {
                        let f = self.tracks[ti].clips[i].frame;
                        let whole = Frame { crop: [0.0, 0.0, 1.0, 1.0], ..f };
                        let (a, z) = (whole.source(c.rect[0], c.rect[1]), whole.source(c.rect[2], c.rect[3]));
                        let crop = [a[0].min(z[0]), a[1].min(z[1]), a[0].max(z[0]), a[1].max(z[1])];
                        self.select_only(id);
                        self.edit_frame(|f| f.crop = crop);
                    }
                }
                CropTarget::Cam => {
                    let [l, t, r, b] = c.rect;
                    self.set_cam(|o| o.crop = [l.min(r), t.min(b), l.max(r), t.max(b)]);
                }
            }
        } else if !cancel {
            self.crop = Some(c);
        }
    }
}

/// El recorte `from` con los bordes `e` (izquierda, arriba, derecha, abajo) corridos (`dx`, `dy`), sin salirse de la
/// imagen ni quedar más chico que `min`. Con `aspect` (ancho / alto del recorte en fracciones de la imagen) la forma
/// se mantiene.
/// Botones de la barra del recorte, de derecha a izquierda: terminar, cancelar y volver a la imagen entera.
fn crop_buttons() -> [&'static str; 3] {
    [tr!("Listo", "Done", "Pronto"), tr!("Cancelar", "Cancel", "Cancelar"), tr!("Ver todo", "Show all", "Ver tudo")]
}

/// Lo que ocupan juntos los botones de la barra del recorte.
fn crop_buttons_w(ui: &egui::Ui) -> f32 {
    crop_buttons().iter().map(|b| button_width(ui, None, b)).sum::<f32>() + 2.0 * CROP_GAP
}

fn drag_crop(from: [f32; 4], e: [bool; 4], (dx, dy): (f32, f32), min: (f32, f32), aspect: Option<f32>) -> [f32; 4] {
    let [l, t, r, b] = from;
    if e == [true; 4] {
        // Todo el recuadro, sin salirse.
        let dx = dx.clamp(-l, 1.0 - r);
        let dy = dy.clamp(-t, 1.0 - b);
        return [l + dx, t + dy, r + dx, b + dy];
    }
    let mut n = from;
    if e[0] {
        n[0] = (l + dx).clamp(0.0, r - min.0);
    }
    if e[2] {
        n[2] = (r + dx).clamp(l + min.0, 1.0);
    }
    if e[1] {
        n[1] = (t + dy).clamp(0.0, b - min.1);
    }
    if e[3] {
        n[3] = (b + dy).clamp(t + min.1, 1.0);
    }
    let Some(a) = aspect else { return n };
    // Con la forma fija manda el ancho (o el alto, si solo se mueve un borde de arriba o de abajo); el otro lado
    // crece desde el borde quieto (o desde el centro) y, si no entra, se achican los dos.
    let horizontal = e[0] || e[2];
    let (mut w, mut h) = (n[2] - n[0], n[3] - n[1]);
    if horizontal {
        h = w / a;
    } else {
        w = h * a;
    }
    let k = (1.0f32).min(1.0 / w).min(1.0 / h);
    let (w, h) = (w * k, h * k);
    let x0 = match (e[0], e[2]) {
        (true, false) => n[2] - w,
        (false, true) => n[0],
        _ => (n[0] + n[2] - w) / 2.0,
    };
    let y0 = match (e[1], e[3]) {
        (true, false) => n[3] - h,
        (false, true) => n[1],
        _ => (n[1] + n[3] - h) / 2.0,
    };
    let x0 = x0.clamp(0.0, 1.0 - w);
    let y0 = y0.clamp(0.0, 1.0 - h);
    [x0, y0, x0 + w, y0 + h]
}
