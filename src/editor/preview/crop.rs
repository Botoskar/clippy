use eframe::egui::{self, Align, Align2, CursorIcon, FontId, Layout, Pos2, Rect, Sense, Shape, Stroke, Vec2};

use super::geom::{biggest, crop_shapes, image_mesh, to_screen};
#[cfg(feature = "devtools")]
use super::{SnapGuides, TestCanvasLayout};
use super::{CropEdit, CropTarget, BAR_H, CROP_GAP, CROP_MIN, CROP_SHAPES_W, GRIP};
use crate::editor::media::{Frame, Sizing};
use crate::editor::EditorApp;
use crate::i18n::tr;
use crate::ui_kit::theme::*;
impl EditorApp {
    /// Empieza a recortar la imagen de lo elegido, con el cursor sobre esa pieza.
    pub(in crate::editor) fn start_crop(&mut self) {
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
    pub(in crate::editor) fn start_crop_cam(&mut self) {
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

    pub(super) fn crop_view(&mut self, ui: &mut egui::Ui, area: Rect, bar: Rect) {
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
            p.text(area.center(), Align2::CENTER_CENTER, tr!("Llevá el cursor a un lugar donde se vea este clip", "Move the playhead to where this clip is visible", "Leve o cursor a um ponto onde este clipe apareça"), FontId::proportional(14.0), muted());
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
                p.text(area.center(), Align2::CENTER_CENTER, tr!("Llevá el cursor a un lugar donde se vea este clip", "Move the playhead to where this clip is visible", "Leve o cursor a um ponto onde este clipe apareça"), FontId::proportional(14.0), muted());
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

/// Botones de la barra del recorte, de derecha a izquierda: terminar, cancelar y volver a la imagen entera.
fn crop_buttons() -> [&'static str; 3] {
    [tr!("Listo", "Done", "Pronto"), tr!("Cancelar", "Cancel", "Cancelar"), tr!("Ver todo", "Show all", "Ver tudo")]
}

/// Lo que ocupan juntos los botones de la barra del recorte.
pub(super) fn crop_buttons_w(ui: &egui::Ui) -> f32 {
    crop_buttons().iter().map(|b| button_width(ui, None, b)).sum::<f32>() + 2.0 * CROP_GAP
}

/// El recorte `from` con los bordes `e` (izquierda, arriba, derecha, abajo) corridos (`dx`, `dy`), sin salirse de la
/// imagen ni quedar más chico que `min`. Con `aspect` (ancho / alto del recorte en fracciones de la imagen) la forma
/// se mantiene.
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
