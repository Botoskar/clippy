use eframe::egui::text::LayoutJob;
use eframe::egui::{self, Align, Align2, Color32, CursorIcon, FontId, Layout, Pos2, Rect, RichText, Sense, Stroke, Vec2};

use super::crop::crop_buttons_w;
use super::geom::{canvas_hit, drag_cam, drag_frame, frame_handles, image_mesh, resize_cursor, snap_ctx, snap_main};
#[cfg(feature = "devtools")]
use super::TestCanvasLayout;
use super::{CamGeom, CropTarget, DragStart, DragTarget, FrameDrag, FrameDragMode, Hit, LayerGeom, SnapGuides, BAR_GAP, BAR_H, CROP_GAP, CROP_SHAPES_MIN, FRAME_DRAG_THRESHOLD, RATIOS};
use crate::editor::media::{Frame, Overlay, Ratio};
use crate::editor::shortcuts::{self, Act};
use crate::editor::EditorApp;
use crate::i18n::{tr, trf};
use crate::ui::theme::CONTROL_HEIGHT;
use crate::ui_kit::theme::*;

/// Proporciones de la barra de abajo que van como botón de 1 clic (las demás quedan en el menú).
const QUICK_RATIOS: [(Ratio, &str); 4] = [((16, 9), "16:9"), ((9, 16), "9:16"), ((1, 1), "1:1"), ((4, 3), "4:3")];

/// Si la proporción es una de las que van como botón de 1 clic.
fn is_quick_ratio(ratio: Option<Ratio>) -> bool {
    QUICK_RATIOS.iter().any(|(q, _)| Some(*q) == ratio)
}

/// Si en la barra de abajo entran los 4 botones de proporción junto con el menú.
fn ratio_buttons_fit(available: f32, needed: f32) -> bool {
    available >= needed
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
    pub(in crate::editor) fn preview(&mut self, ui: &mut egui::Ui) {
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

    pub(super) fn canvas_view(&mut self, ui: &mut egui::Ui, area: Rect) {
        let editable = self.fullscreen.is_none();
        let sense = if editable { Sense::click_and_drag() } else { Sense::click() };
        let resp = ui.interact(area, ui.id().with("canvas"), sense);
        let p = ui.painter_at(area);
        let (cw, ch) = self.canvas_shape();
        let scale = (area.width() / cw).min(area.height() / ch);
        let canvas = Rect::from_center_size(area.center(), Vec2::new(cw, ch) * scale);
        p.rect_filled(canvas, 6.0, Color32::BLACK);
        if self.is_empty() {
            p.text(area.center() - egui::vec2(0.0, 12.0), Align2::CENTER_CENTER, tr!("Tu video aparece acá", "Your video shows up here", "Seu vídeo aparece aqui"), FontId::proportional(20.0), on_video());
            p.text(area.center() + egui::vec2(0.0, 16.0), Align2::CENTER_CENTER, tr!("Elegí un clip de la biblioteca para empezar", "Pick a clip from the library to start", "Escolha um clipe da biblioteca para começar"), FontId::proportional(14.0), on_video().gamma_multiply(0.75));
            self.abort_frame_drag();
            if resp.clicked() {
                self.toggle_play();
            }
            return;
        }
        if let Some(e) = self.preview_error() {
            let mut job = LayoutJob::simple(e, FontId::proportional(14.0), on_video(), (canvas.width() - 48.0).clamp(120.0, 480.0));
            job.halign = Align::Center;
            let g = p.layout_job(job);
            p.galley(Pos2::new(canvas.center().x, canvas.center().y - g.size().y / 2.0), g, on_video());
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
    pub(in crate::editor) fn frame_of(&self, id: u64) -> Option<Frame> {
        self.find(id).map(|(ti, i)| self.tracks[ti].clips[i].frame)
    }

    /// Un arrastre de encuadre que quedó colgado: si estaba en curso, vuelve a como estaba (sin paso de
    /// deshacer); en cualquier caso no queda nada pendiente.
    pub(in crate::editor) fn abort_frame_drag(&mut self) {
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

    /// Barra de abajo: controles de proporción centrados debajo del lienzo y pantalla completa a la derecha.
    fn ratio_bar(&mut self, ui: &mut egui::Ui, bar: Rect) {
        let gap = 8.0_f32;
        let tip_fs = format!("{} ({})", Act::Fullscreen.label(), shortcuts::short(&self.prefs.keys, Act::Fullscreen));
        let fs_rect = Rect::from_center_size(
            Pos2::new(bar.right() - ICON_BUTTON * 0.5, bar.center().y),
            egui::vec2(ICON_BUTTON, CONTROL_HEIGHT),
        );
        let mut fs_ui = ui.new_child(egui::UiBuilder::new().max_rect(fs_rect).layout(Layout::left_to_right(Align::Center)));
        fs_ui.add_enabled_ui(!self.is_empty(), |ui| {
            if icon_only_button(ui, Glyph::Fullscreen, Kind::Secondary, &tip_fs).clicked() {
                self.toggle_fullscreen();
            }
        });

        let current = RATIOS.iter().find(|r| r.0 == self.ratio).map_or("Original", |r| r.1);
        let quick_active = is_quick_ratio(self.ratio);
        let more = tr!("Más", "More", "Mais");
        let label = tr!("Proporción", "Aspect ratio", "Proporção");
        let label_w = ui.painter().layout_no_wrap(label.to_owned(), FontId::proportional(13.0), Color32::PLACEHOLDER).size().x;
        let quick_ws: Vec<f32> = QUICK_RATIOS.iter().map(|(_, l)| button_width(ui, None, l)).collect();
        let quick_sum: f32 = quick_ws.iter().sum::<f32>() + gap * (QUICK_RATIOS.len().saturating_sub(1)) as f32;
        let menu_w = RATIOS.iter().filter(|(r, _)| !is_quick_ratio(*r)).map(|(_, l)| *l).chain([more]).map(|l| button_width(ui, None, l)).fold(0.0, f32::max);
        let avail = (bar.width() - 2.0 * (ICON_BUTTON + 12.0)).max(80.0);
        let expanded = label_w + gap + quick_sum + gap + menu_w;
        let compact = !ratio_buttons_fit(avail, expanded);
        let group_w = (if compact { label_w + gap + menu_w } else { expanded }).min(bar.width());
        let group_rect = Rect::from_center_size(bar.center(), egui::vec2(group_w, CONTROL_HEIGHT));
        let mut cui = ui.new_child(egui::UiBuilder::new().max_rect(group_rect).layout(Layout::left_to_right(Align::Center)));
        cui.spacing_mut().item_spacing.x = gap;
        cui.label(RichText::new(label).size(13.0).color(muted()));
        let mut pick = None;
        if !compact {
            for ((ratio, l), w) in QUICK_RATIOS.iter().zip(&quick_ws) {
                let kind = if self.ratio == Some(*ratio) { Kind::Selected } else { Kind::Secondary };
                let tip = trf!("{} de ancho por {} de alto", "{} wide by {} tall", "{} de largura por {} de altura", ratio.0, ratio.1);
                if button_sized(&mut cui, l, kind, egui::vec2(*w, CONTROL_HEIGHT)).on_hover_text(tip).clicked() {
                    pick = Some(Some(*ratio));
                }
            }
        }
        let (text, kind) = if compact {
            (current, Kind::Secondary)
        } else if quick_active {
            (more, Kind::Secondary)
        } else {
            (current, Kind::Selected)
        };
        let r = button_sized(&mut cui, text, kind, egui::vec2(menu_w, CONTROL_HEIGHT))
            .on_hover_text(tr!("Forma del video: horizontal, vertical, cuadrado…", "Video shape: landscape, portrait, square…", "Formato do vídeo: horizontal, vertical, quadrado…"));
        let menu = cui.id().with("ratio_menu");
        if r.clicked() {
            cui.memory_mut(|m| m.toggle_popup(menu));
        }
        let first = self.edit().first_video().and_then(|c| self.loader.probe(&c.path)).map(|p| (p.width, p.height));
        egui::popup_above_or_below_widget(&cui, menu, &r, egui::AboveOrBelow::Above, egui::PopupCloseBehavior::CloseOnClick, |ui| {
            ui.set_min_width(170.0);
            for (ratio, label) in RATIOS {
                if !compact && is_quick_ratio(ratio) {
                    continue;
                }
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_ratios_are_the_four_one_click_buttons() {
        for r in [Some((16, 9)), Some((9, 16)), Some((1, 1)), Some((4, 3))] {
            assert!(is_quick_ratio(r), "{r:?}");
        }
        for r in [None, Some((4, 5)), Some((21, 9))] {
            assert!(!is_quick_ratio(r), "{r:?}");
        }
        // Cada proporción de la lista es un botón de 1 clic o queda en el menú.
        assert_eq!(RATIOS.iter().filter(|(r, _)| is_quick_ratio(*r)).count(), QUICK_RATIOS.len());
    }

    #[test]
    fn ratio_buttons_fall_back_to_the_menu_when_they_do_not_fit() {
        assert!(ratio_buttons_fit(500.0, 420.0));
        assert!(ratio_buttons_fit(420.0, 420.0));
        assert!(!ratio_buttons_fit(419.0, 420.0));
    }
}
