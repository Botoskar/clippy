use eframe::egui::{self, Color32, CursorIcon, Pos2, Rect, Shape, Vec2};

use super::{CamGeom, DragStart, DragTarget, FrameDrag, FrameDragMode, Hit, LayerGeom, SnapCtx, SnapGuides, GRIP, KEEP_VISIBLE, SNAP_PX};
use crate::editor::media::{Frame, Overlay};
use crate::i18n::tr;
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
pub(super) fn apply_snap(r: [f32; 4], snap: &SnapCtx) -> ([f32; 4], [f32; 2], SnapGuides) {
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
pub(super) fn snap_main(geoms: &[LayerGeom], target: DragTarget) -> Option<[f32; 4]> {
    match target {
        DragTarget::Piece(id) => geoms.iter().position(|g| g.id == id).and_then(|i| i.checked_sub(1)).map(|i| geoms[i].full),
        DragTarget::Cam => geoms.first().map(|g| g.full),
    }
}

/// Las líneas de pegado: los lados y el centro del lienzo y, si hay capa de referencia, los suyos (solo los
/// que caen adentro; deduplicados).
pub(super) fn snap_ctx(on: bool, k: f32, cw: f32, ch: f32, main: Option<[f32; 4]>) -> SnapCtx {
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

/// Las 8 agarraderas de un rectángulo de pantalla (4 esquinas y 4 puntos medios), con qué bordes mueve cada
/// una (izquierda, arriba, derecha, abajo); solo las que caen adentro del lienzo (con 1 px de aire).
pub(super) fn frame_handles(full: Rect, canvas: Rect) -> Vec<(Pos2, [bool; 4])> {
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
pub(super) fn resize_cursor(e: [bool; 4]) -> CursorIcon {
    match e {
        [true, true, false, false] | [false, false, true, true] => CursorIcon::ResizeNwSe,
        [true, false, false, true] | [false, true, true, false] => CursorIcon::ResizeNeSw,
        [true, false, false, false] | [false, false, true, false] => CursorIcon::ResizeHorizontal,
        _ => CursorIcon::ResizeVertical,
    }
}

/// Qué hay bajo el mouse: primero las agarraderas de la caja de la cámara elegida, después su cuerpo;
/// luego las agarraderas de la pieza elegida y el cuerpo de la capa más arriba.
pub(super) fn canvas_hit(pos: Pos2, selected: Option<u64>, sel_cam: bool, cam: Option<&CamGeom>, canvas: Rect, geoms: &[LayerGeom]) -> Option<Hit> {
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
pub(super) fn guides_of(r: [f32; 4], snap: &SnapCtx) -> SnapGuides {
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
        let sx_min = crate::editor::media::SCALE_MIN.max((min_w / bw).min(crate::editor::media::SCALE_MAX));
        let mut sx = { let s = if e[0] { (w0 - dx) / bw } else { (w0 + dx) / bw }; if s.is_finite() { s } else { start_scale[0] } }.clamp(sx_min, crate::editor::media::SCALE_MAX);
        if snap.on {
            let edge = if e[0] { d.start_full[2] - bw * sx } else { d.start_full[0] + bw * sx };
            if let Some((t, _)) = nearest(&snap.xs, edge, snap.tol) {
                let sx_t = if e[0] { (d.start_full[2] - t) / bw } else { (t - d.start_full[0]) / bw };
                if sx_t.is_finite() && (sx_min..=crate::editor::media::SCALE_MAX).contains(&sx_t) {
                    sx = sx_t;
                    g.v = Some(t);
                }
            }
        }
        sc[0] = sx;
        at[0] = if e[0] { d.start_full[2] - bw * sx / 2.0 } else { d.start_full[0] + bw * sx / 2.0 };
    }
    if e[1] || e[3] {
        let sy_min = crate::editor::media::SCALE_MIN.max((min_h / bh).min(crate::editor::media::SCALE_MAX));
        let mut sy = { let s = if e[1] { (h0 - dy) / bh } else { (h0 + dy) / bh }; if s.is_finite() { s } else { start_scale[1] } }.clamp(sy_min, crate::editor::media::SCALE_MAX);
        if snap.on {
            let edge = if e[1] { d.start_full[3] - bh * sy } else { d.start_full[1] + bh * sy };
            if let Some((t, _)) = nearest(&snap.ys, edge, snap.tol) {
                let sy_t = if e[1] { (d.start_full[3] - t) / bh } else { (t - d.start_full[1]) / bh };
                if sy_t.is_finite() && (sy_min..=crate::editor::media::SCALE_MAX).contains(&sy_t) {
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
/// el borde opuesto y clampea la escala entre [`crate::editor::media::SCALE_MIN`] y [`crate::editor::media::SCALE_MAX`].
pub(super) fn drag_frame(d: &FrameDrag, pos: Pos2, snap: &SnapCtx) -> (Frame, SnapGuides) {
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
pub(super) fn drag_cam(d: &FrameDrag, pos: Pos2, snap: &SnapCtx) -> (Overlay, SnapGuides) {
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
pub(super) fn crop_shapes(canvas: (f32, f32)) -> [(&'static str, Option<f32>); 5] {
    [
        (tr!("Libre", "Free", "Livre"), None),
        (tr!("Lienzo", "Canvas", "Tela"), Some(canvas.0 / canvas.1)),
        ("16:9", Some(16.0 / 9.0)),
        ("9:16", Some(9.0 / 16.0)),
        ("1:1", Some(1.0)),
    ]
}

/// `r` en el rectángulo de pantalla `area` (de 0 a 1 -> px).
pub(super) fn to_screen(area: Rect, r: [f32; 4]) -> Rect {
    Rect::from_min_max(area.lerp_inside(Vec2::new(r[0], r[1])), area.lerp_inside(Vec2::new(r[2], r[3])))
}

/// La textura en `dst` (pantalla) con el punto del archivo que va en cada esquina (`uv`, como en `Placed`).
pub(super) fn image_mesh(tex: egui::TextureId, dst: Rect, uv: [[f32; 2]; 4], alpha: f32) -> Shape {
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
pub(super) fn biggest(aspect: f32, size: (f32, f32)) -> [f32; 4] {
    let (w, h) = if size.0 / size.1 > aspect { (aspect * size.1 / size.0, 1.0) } else { (1.0, size.0 / aspect / size.1) };
    [(1.0 - w) / 2.0, (1.0 - h) / 2.0, (1.0 + w) / 2.0, (1.0 + h) / 2.0]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::media::{Placed, SCALE_MAX, SCALE_MIN};

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    fn make_layer(id: u64, full: [f32; 4], screen: Rect) -> LayerGeom {
        LayerGeom {
            id,
            placed: Placed { dst: full, uv: [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]] },
            full,
            src: (full[2] - full[0], full[3] - full[1]),
            screen_full: screen,
            screen_visible: screen,
            tex: egui::TextureId::Managed(id),
            alpha: 1.0,
        }
    }

    fn make_cam(full: [f32; 4], screen: Rect) -> CamGeom {
        CamGeom {
            piece: 99,
            full,
            placed: Placed { dst: full, uv: [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]] },
            screen_full: screen,
            screen_visible: screen,
            tex: egui::TextureId::Managed(99),
            alpha: 1.0,
        }
    }

    // --- Geometría ---

    #[test]
    fn frame_non_finite_and_scale_clamp() {
        let bad = Frame {
            offset: [f32::NAN, f32::INFINITY],
            scale: [f32::NAN, f32::NEG_INFINITY],
            crop: [f32::NAN, 0.0, 0.5, 1.0],
            ..Frame::default()
        };
        assert_eq!(bad.safe_offset(), [0.0, 0.0]);
        assert_eq!(bad.safe_scale(), [1.0, 1.0]);
        assert!(bad.place((1920.0, 1080.0), (1920.0, 1080.0)).is_some());

        let extreme = Frame { scale: [100.0, 0.0], ..Frame::default() };
        assert_eq!(extreme.safe_scale(), [SCALE_MAX, SCALE_MIN]);
    }

    #[test]
    fn frame_degenerate_crop_and_off_canvas_placed() {
        let tiny_crop = Overlay { crop: [0.5, 0.5, 0.5005, 0.5006], ..Overlay::new() };
        assert_eq!(tiny_crop.safe_crop(), [0.0, 0.0, 1.0, 1.0]);

        let far = Frame { offset: [3.0, 0.0], ..Frame::default() };
        assert!(far.place((1920.0, 1080.0), (1920.0, 1080.0)).is_none());
    }

    #[test]
    fn overlay_center_and_off_canvas_placed() {
        let mut ov = Overlay::new();
        assert!(!ov.is_centered((1000.0, 1000.0)));
        ov.center((1000.0, 1000.0));
        assert!(ov.is_centered((1000.0, 1000.0)));
        let b = ov.bounds((1000.0, 1000.0));
        assert!(near(b[0], 400.0) && near(b[1], 400.0) && near(b[2], 600.0) && near(b[3], 600.0));

        let off = Overlay { offset: [2.5, 0.0], ..Overlay::new() };
        assert!(off.placed((1000.0, 1000.0)).is_none());

        let bad = Overlay { offset: [f32::NAN, f32::INFINITY], scale: [0.0, 99.0], ..Overlay::new() };
        assert_eq!(bad.safe_offset(), [0.0, 0.0]);
        assert_eq!(bad.safe_scale(), [SCALE_MIN, SCALE_MAX]);
    }

    #[test]
    fn frame_handles_filters_outside_canvas() {
        let canvas = Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1000.0, 1000.0));
        let inside = Rect::from_min_max(Pos2::new(100.0, 100.0), Pos2::new(500.0, 500.0));
        assert_eq!(frame_handles(inside, canvas).len(), 8);

        let partial = Rect::from_min_max(Pos2::new(-200.0, -200.0), Pos2::new(400.0, 400.0));
        let hs = frame_handles(partial, canvas);
        assert!(hs.len() < 8 && !hs.is_empty());
        assert!(hs.iter().all(|(p, _)| canvas.expand(1.0).contains(*p)));
    }

    #[test]
    fn canvas_hit_priority_handles_and_bodies() {
        let canvas = Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1000.0, 1000.0));
        let l1 = make_layer(1, [0.0, 0.0, 1000.0, 1000.0], canvas);
        let r2 = Rect::from_min_max(Pos2::new(200.0, 200.0), Pos2::new(600.0, 600.0));
        let l2 = make_layer(2, [200.0, 200.0, 600.0, 600.0], r2);
        let rcam = Rect::from_min_max(Pos2::new(700.0, 700.0), Pos2::new(900.0, 900.0));
        let cam = make_cam([700.0, 700.0, 900.0, 900.0], rcam);
        let geoms = [l1, l2];

        assert!(matches!(canvas_hit(Pos2::new(700.0, 700.0), Some(2), true, Some(&cam), canvas, &geoms), Some(Hit::CamHandle([true, true, false, false]))));
        assert!(matches!(canvas_hit(Pos2::new(800.0, 800.0), Some(2), false, Some(&cam), canvas, &geoms), Some(Hit::CamBody)));
        assert!(matches!(canvas_hit(Pos2::new(200.0, 200.0), Some(2), false, Some(&cam), canvas, &geoms), Some(Hit::Handle(2, [true, true, false, false]))));
        assert!(matches!(canvas_hit(Pos2::new(400.0, 400.0), None, false, Some(&cam), canvas, &geoms), Some(Hit::Body(2))));
        assert!(matches!(canvas_hit(Pos2::new(50.0, 50.0), None, false, Some(&cam), canvas, &geoms), Some(Hit::Body(1))));
        assert!(canvas_hit(Pos2::new(1500.0, 1500.0), Some(2), true, Some(&cam), canvas, &geoms).is_none());
    }

    #[test]
    fn drag_frame_move_and_keep_visible() {
        let d = FrameDrag {
            target: DragTarget::Piece(1),
            mode: FrameDragMode::Move,
            press: Pos2::new(500.0, 500.0),
            start: DragStart::Piece(Frame::default()),
            start_full: [0.0, 0.0, 1000.0, 1000.0],
            base: (1000.0, 1000.0),
            k: 1.0,
            cw: 1000.0,
            ch: 1000.0,
            active: true,
            before: None,
        };
        let snap = snap_ctx(false, 1.0, 1000.0, 1000.0, None);
        let (f, g) = drag_frame(&d, Pos2::new(600.0, 450.0), &snap);
        assert!(near(f.offset[0], 0.1) && near(f.offset[1], -0.05));
        assert!(g.v.is_none() && g.h.is_none());

        // Arrastre extremo: mantiene al menos KEEP_VISIBLE px visibles en el lienzo.
        let (far, _) = drag_frame(&d, Pos2::new(9999.0, 500.0), &snap);
        let b = far.bounds((1000.0, 1000.0), (1000.0, 1000.0)).unwrap();
        assert!(near(b[0], 1000.0 - KEEP_VISIBLE));
    }

    #[test]
    fn drag_frame_resize_anchors_opposite_and_clamps_scale() {
        let d = FrameDrag {
            target: DragTarget::Piece(1),
            mode: FrameDragMode::Resize([false, false, true, false]),
            press: Pos2::new(1000.0, 500.0),
            start: DragStart::Piece(Frame::default()),
            start_full: [0.0, 0.0, 1000.0, 1000.0],
            base: (1000.0, 1000.0),
            k: 1.0,
            cw: 1000.0,
            ch: 1000.0,
            active: true,
            before: None,
        };
        let snap = snap_ctx(false, 1.0, 1000.0, 1000.0, None);
        let (f, _) = drag_frame(&d, Pos2::new(1200.0, 500.0), &snap);
        assert!(near(f.scale[0], 1.2) && near(f.scale[1], 1.0));
        let b = f.bounds((1000.0, 1000.0), (1000.0, 1000.0)).unwrap();
        assert!(near(b[0], 0.0) && near(b[2], 1200.0));

        // Clamp en escala máxima.
        let (maxed, _) = drag_frame(&d, Pos2::new(50_000.0, 500.0), &snap);
        assert!(near(maxed.scale[0], SCALE_MAX));
    }

    #[test]
    fn drag_cam_move_and_resize() {
        let ov0 = Overlay::new();
        let base = ov0.place((1000.0, 1000.0));
        let d_move = FrameDrag {
            target: DragTarget::Cam,
            mode: FrameDragMode::Move,
            press: Pos2::new(870.0, 870.0),
            start: DragStart::Cam(ov0.clone()),
            start_full: base,
            base: (base[2] - base[0], base[3] - base[1]),
            k: 1.0,
            cw: 1000.0,
            ch: 1000.0,
            active: true,
            before: None,
        };
        let snap = snap_ctx(false, 1.0, 1000.0, 1000.0, None);
        let (ov, _) = drag_cam(&d_move, Pos2::new(770.0, 820.0), &snap);
        assert!(near(ov.offset[0], -0.1) && near(ov.offset[1], -0.05));

        let d_res = FrameDrag { mode: FrameDragMode::Resize([false, false, true, false]), press: Pos2::new(base[2], 870.0), ..d_move };
        let (ov2, _) = drag_cam(&d_res, Pos2::new(base[2] + 100.0, 870.0), &snap);
        assert!(near(ov2.scale[0], 1.5) && near(ov2.scale[1], 1.0));
    }

    #[test]
    fn biggest_aspect_rect_in_bounds() {
        let r = biggest(1.0, (1920.0, 1080.0));
        assert!(r[0] > 0.0 && r[2] < 1.0 && near(r[1], 0.0) && near(r[3], 1.0));
        let rw = (r[2] - r[0]) * 1920.0;
        let rh = (r[3] - r[1]) * 1080.0;
        assert!(near(rw, rh));
    }

    #[test]
    fn image_mesh_quad_vertices_and_alpha() {
        let dst = Rect::from_min_max(Pos2::new(10.0, 20.0), Pos2::new(110.0, 120.0));
        let uv = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        let Shape::Mesh(m) = image_mesh(egui::TextureId::Managed(1), dst, uv, 0.5) else {
            panic!("esperaba Shape::Mesh");
        };
        assert_eq!(m.vertices.len(), 4);
        assert_eq!(m.indices, vec![0, 1, 2, 0, 2, 3]);
        assert_eq!(m.vertices[0].color.a(), 128);
    }

    // --- Snap ---

    #[test]
    fn nearest_within_and_outside_tol() {
        assert_eq!(nearest(&[], 50.0, 8.0), None);
        assert_eq!(nearest(&[0.0, 500.0, 1000.0], 504.0, 8.0), Some((500.0, 4.0)));
        assert_eq!(nearest(&[0.0, 500.0, 1000.0], 512.0, 8.0), None);
    }

    #[test]
    fn snap_ctx_canvas_and_main_dedup() {
        let ctx = snap_ctx(true, 1.0, 1000.0, 1000.0, Some([0.1, 200.0, 800.0, 1200.0]));
        assert!(ctx.on && near(ctx.tol, SNAP_PX));
        // 0.1 se deduplica con 0.0; 1200.0 queda afuera de 0..=1000.
        assert!(ctx.xs.contains(&0.0) && ctx.xs.contains(&500.0) && ctx.xs.contains(&800.0) && ctx.xs.contains(&1000.0));
        assert!(!ctx.ys.iter().any(|&y| y > 1000.0));
        assert!(ctx.xs.windows(2).all(|w| w[1] - w[0] >= 0.5));
    }

    #[test]
    fn apply_snap_center_edges_and_guides() {
        let ctx = snap_ctx(true, 1.0, 1000.0, 1000.0, None);
        // Centro del rectángulo en (505, 496) -> pega a (500, 500).
        let (r, shift, g) = apply_snap([405.0, 396.0, 605.0, 596.0], &ctx);
        assert!(near(shift[0], -5.0) && near(shift[1], 4.0));
        assert!(near((r[0] + r[2]) / 2.0, 500.0) && near((r[1] + r[3]) / 2.0, 500.0));
        assert_eq!(g.v, Some(500.0));
        assert_eq!(g.h, Some(500.0));
    }

    #[test]
    fn apply_snap_disabled_and_out_of_tolerance() {
        let off = snap_ctx(false, 1.0, 1000.0, 1000.0, None);
        let (_, shift, g) = apply_snap([405.0, 396.0, 605.0, 596.0], &off);
        assert_eq!(shift, [0.0, 0.0]);
        assert!(g.v.is_none() && g.h.is_none());

        let on = snap_ctx(true, 1.0, 1000.0, 1000.0, None);
        let (_, shift2, g2) = apply_snap([120.0, 120.0, 320.0, 320.0], &on);
        assert_eq!(shift2, [0.0, 0.0]);
        assert!(g2.v.is_none() && g2.h.is_none());
    }

    #[test]
    fn snap_main_picks_layer_below_or_bottom_for_cam() {
        let r = Rect::from_min_max(Pos2::ZERO, Pos2::new(100.0, 100.0));
        let geoms = [make_layer(1, [0.0, 0.0, 500.0, 500.0], r), make_layer(2, [100.0, 100.0, 600.0, 600.0], r)];
        assert_eq!(snap_main(&geoms, DragTarget::Piece(1)), None);
        assert_eq!(snap_main(&geoms, DragTarget::Piece(2)), Some([0.0, 0.0, 500.0, 500.0]));
        assert_eq!(snap_main(&geoms, DragTarget::Cam), Some([0.0, 0.0, 500.0, 500.0]));
    }
}
