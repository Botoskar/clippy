use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::time::Instant;

use eframe::egui::{self, Align2, CursorIcon, FontId, Pos2, Rangef, Rect, Sense, Shape, Stroke};

use super::draw::{body, corner_squares, draw_corners, draw_grips, draw_piece};
use super::{fmt_len, fmt_ruler, lanes, Drag, Menu, AUTO_SCROLL, EDGE, FADE_GRIP, GRIP, GRIP_OUT, LANE_GAP, NEAR, MARKER_W, PAD, RULER_H, SCROLLBAR_H, SEEK_EVERY, SNAP, ZOOM_MAX};
use crate::editor::browser::{Dragged, Target};
use crate::editor::media::Curve;
use crate::editor::timeline::{TrackKind, TrackRole};
use crate::editor::EditorApp;
use crate::i18n::{tr, trf};
use crate::ui_kit::theme::colors::dark;
use crate::ui_kit::theme::*;

fn tl_muted() -> egui::Color32 {
    egui::Color32::from_rgb(dark::MUTED.0, dark::MUTED.1, dark::MUTED.2)
}
fn tl_line() -> egui::Color32 {
    egui::Color32::from_rgb(dark::LINE.0, dark::LINE.1, dark::LINE.2)
}
fn tl_split() -> egui::Color32 {
    egui::Color32::from_rgb(dark::BORDER.0, dark::BORDER.1, dark::BORDER.2)
}
impl EditorApp {
    /// Con el imán, `dt` corrido para que `from + dt` caiga justo en el punto de `snaps` más cercano, si está a
    /// menos de SNAP px; anota dónde se enganchó para marcarlo.
    fn snapped(&mut self, from: i64, dt: i64, snaps: &[i64], pps: f32) -> i64 {
        let tol = (SNAP / pps * 1e7) as i64;
        self.snap = snaps.iter().copied().filter(|s| (s - from - dt).abs() <= tol).min_by_key(|s| (s - from - dt).abs());
        self.snap.map_or(dt, |s| s - from)
    }

    /// Los fundidos que hay en (x, y) en el tiempo `t`: el cruzado (los dos lados) o el de entrada o salida de
    /// una pieza. Vacío si ahí no hay ninguno.
    fn fade_at(&self, rows: &[(usize, Rangef)], xs: &[Vec<(f32, f32)>], x: f32, y: f32, t: i64) -> Vec<(u64, bool)> {
        let Some(&(ti, _)) = rows.iter().find(|(_, yr)| yr.contains(y)) else { return Vec::new() };
        let track = &self.tracks[ti];
        let ov = track.overlaps();
        for i in (0..track.clips.len()).rev() {
            let p = &track.clips[i];
            if x < xs[ti][i].0 || x > xs[ti][i].1 {
                continue;
            }
            if ov[i].0 > 0 && t < p.start + ov[i].0 {
                return vec![(track.clips[i - 1].id, true), (p.id, false)];
            }
            if t < p.start + p.fade_in.max(ov[i].0) {
                return vec![(p.id, false)];
            }
            if t >= p.end() - p.fade_out {
                return vec![(p.id, true)];
            }
            return Vec::new();
        }
        Vec::new()
    }

    pub(super) fn tracks(&mut self, ui: &mut egui::Ui, tracks_h: f32) {
        let view_w = ui.available_width();
        let left = ui.cursor().min.x;
        let hovered = ui.rect_contains_pointer(Rect::from_min_size(ui.cursor().min, egui::vec2(view_w, tracks_h + SCROLLBAR_H)));
        // Videos de la biblioteca arrastrados encima.
        let dropping = Dragged::get(ui.ctx()).filter(|_| hovered);
        let mut total = self.total();
        if let Some(d) = dropping.as_ref().filter(|_| total == 0) {
            // Vacía: la escala con la que van a quedar al soltarlos.
            total = d.paths.iter().filter_map(|p| self.loader.probe(p)).map(|p| p.duration).sum();
        }
        let total_s = (total as f32 / 1e7).max(1.0);
        let fit = ((view_w - 2.0 * PAD) / total_s).max(1.0);
        let frozen = match self.drag {
            Drag::Trim { pps, .. } | Drag::Fade { pps, .. } => Some(pps),
            _ => None,
        };

        // Zoom con Ctrl + rueda (alrededor del puntero), desplazamiento con la rueda.
        if hovered {
            let (zoom_delta, scroll_y, at) = ui.input(|i| (i.zoom_delta(), i.smooth_scroll_delta.y, i.pointer.hover_pos().map(|p| p.x)));
            if zoom_delta != 1.0 {
                self.zoom_to = Some((self.zoom * zoom_delta, at));
            } else if scroll_y != 0.0 {
                self.set_scroll = Some((self.scroll_x - scroll_y).max(0.0));
            }
        }
        // El zoom cambia la escala dejando quieto un punto: el puntero, o el cursor de reproducción si se ve,
        // o el centro. Mientras se recorta espera: la escala está fija hasta soltar.
        if frozen.is_none() {
            if let Some((z, at)) = self.zoom_to.take() {
                let z = z.clamp(1.0, ZOOM_MAX);
                let (old, new) = (fit * self.zoom, fit * z);
                let ph = PAD + self.pos() as f32 / 1e7 * old - self.scroll_x;
                let vx = at.map_or(if (0.0..=view_w).contains(&ph) { ph } else { view_w / 2.0 }, |x| x - left);
                let s = (self.scroll_x + vx - PAD) / old;
                self.zoom = z;
                self.set_scroll = Some((PAD + s * new - vx).max(0.0));
            }
        }
        let pps = frozen.unwrap_or(fit * self.zoom);
        let mut content_w = (total_s * pps + 2.0 * PAD).max(view_w);
        if frozen.is_some() {
            // Si la línea se achicara al recortar, el desplazamiento se correría y el borde saltaría bajo el mouse.
            content_w = content_w.max(self.scroll_x + view_w);
        }
        // Seguir el cursor mientras se reproduce.
        let ph_x = PAD + self.pos() as f32 / 1e7 * pps;
        if self.playing && (ph_x > self.scroll_x + view_w - 60.0 || ph_x < self.scroll_x) {
            self.set_scroll = Some((ph_x - 80.0).max(0.0));
        }
        // Arrastrando cerca de un costado, la línea se desplaza sola: más rápido cuanto más cerca (o más afuera).
        if (!matches!(self.drag, Drag::None) || dropping.is_some()) && ui.input(|i| i.pointer.is_decidedly_dragging()) {
            if let Some(x) = ui.input(|i| i.pointer.interact_pos()).map(|p| p.x) {
                let push = ((x - (left + view_w - EDGE)).max(0.0) - (left + EDGE - x).max(0.0)) / EDGE;
                let from = self.set_scroll.unwrap_or(self.scroll_x);
                let dt = ui.input(|i| i.stable_dt).min(0.05);
                let to = (from + push.clamp(-1.0, 1.0) * AUTO_SCROLL * dt).clamp(0.0, content_w - view_w);
                if to != from {
                    self.set_scroll = Some(to);
                    ui.ctx().request_repaint();
                }
            }
        }

        let mut sa = egui::ScrollArea::horizontal().id_salt("tracks").auto_shrink([false, true]);
        if let Some(x) = self.set_scroll.take() {
            sa = sa.horizontal_scroll_offset(x);
        }
        let out = sa.show(ui, |ui| {
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(content_w, tracks_h), Sense::click_and_drag());
            self.draw_tracks(ui, rect, &resp, pps);
        });
        self.scroll_x = out.state.offset.x;
    }

    /// Dónde se ve cada pieza (x de inicio y fin, por pista), con `tx` de tiempo a x. Con el imán, durante un
    /// recorte por la izquierda el borde derecho queda quieto; recién soltado un clip, cada pieza se desliza
    /// desde donde se veía.
    fn piece_xs(&mut self, ui: &egui::Ui, tx: impl Fn(i64) -> f32) -> Vec<Vec<(f32, f32)>> {
        let mut xs: Vec<Vec<(f32, f32)>> = self.tracks.iter().map(|t| t.clips.iter().map(|p| (tx(p.start), tx(p.end()))).collect()).collect();
        if let Drag::Trim { parts, left: true, .. } = &self.drag {
            if self.prefs.magnet {
                for t in parts {
                    let (ti, i) = t.at;
                    let shift = tx(self.tracks[ti].clips[i].src_in) - tx(t.orig.src_in);
                    for x in xs[ti].iter_mut().skip(i) {
                        x.0 += shift;
                        x.1 += shift;
                    }
                }
            }
        }
        if let Some((t0, from)) = self.settle.take() {
            let p = ((ui.input(|i| i.time) - t0) as f32 / T_SETTLE).min(1.0);
            if p < 1.0 {
                let k = 1.0 - ease_out(p);
                for (t, row) in self.tracks.iter().zip(xs.iter_mut()) {
                    for (pc, x) in t.clips.iter().zip(row.iter_mut()) {
                        if let Some(&d) = from.get(&pc.id) {
                            x.0 += d * k;
                            x.1 += d * k;
                        }
                    }
                }
                self.settle = Some((t0, from));
                ui.ctx().request_repaint();
            }
        }
        xs
    }

    /// Dónde está cada esquina de arriba de cada pieza (ver `fade_handles`), en x, por pista.
    fn corner_xs(&self, tx: impl Fn(i64) -> f32) -> Vec<Vec<(f32, f32)>> {
        (0..self.tracks.len())
            .map(|ti| {
                (0..self.tracks[ti].clips.len())
                    .map(|i| {
                        let (a, b) = self.fade_handles(ti, i);
                        (tx(a), tx(b))
                    })
                    .collect()
            })
            .collect()
    }

    /// Dónde empieza cada pieza en pantalla (`xs`, de `piece_xs`).
    fn seen(&self, xs: &[Vec<(f32, f32)>]) -> Vec<(u64, f32)> {
        self.tracks.iter().zip(xs).flat_map(|(t, row)| t.clips.iter().zip(row).map(|(p, x)| (p.id, x.0))).collect()
    }

    /// Recién soltado algo: cada pieza se desliza desde donde se veía (`was`: x de su inicio) hasta su lugar.
    fn settle_from(&mut self, ui: &egui::Ui, was: &HashMap<u64, f32>, tx: impl Fn(i64) -> f32) {
        if reduced_motion() {
            return;
        }
        let mut from = HashMap::new();
        for t in &self.tracks {
            from.extend(t.clips.iter().filter_map(|p| was.get(&p.id).map(|&w| (p.id, w - tx(p.start)))));
        }
        self.settle = Some((ui.input(|i| i.time), from));
    }

    /// Adónde va cada parte de un video de la biblioteca soltado a la altura `y`: la de su tipo, a la pista bajo el
    /// mouse, y la otra a la primera de su tipo (como con «+»); fuera de las pistas, cada una a la más cercana de su
    /// tipo. La pista de cámara no recibe videos de la biblioteca: sus piezas se crean solas, junto con las
    /// principales. Devuelve la pista de la imagen y la del sonido (None: no hay pistas de audio).
    fn drop_tracks(&self, rows: &[(usize, Rangef)], y: f32) -> (usize, Option<usize>) {
        let over = rows.iter().find(|r| r.1.contains(y)).map(|r| r.0);
        let away = |r: &Rangef| (r.min - y).max(y - r.max).max(0.0);
        let pick = |kind: TrackKind| match over {
            Some(ti) if self.tracks[ti].kind == kind && self.tracks[ti].role == TrackRole::Normal => Some(ti),
            Some(_) => self.tracks.iter().position(|t| t.kind == kind && t.role == TrackRole::Normal),
            None => rows.iter().filter(|r| self.tracks[r.0].kind == kind && self.tracks[r.0].role == TrackRole::Normal).min_by(|a, b| away(&a.1).total_cmp(&away(&b.1))).map(|r| r.0),
        };
        (pick(TrackKind::Video).unwrap_or(0), pick(TrackKind::Audio))
    }

    fn draw_tracks(&mut self, ui: &mut egui::Ui, rect: Rect, resp: &egui::Response, pps: f32) {
        let x0 = rect.left() + PAD;
        let tx = |t: i64| x0 + t as f32 / 1e7 * pps;
        let xt = |x: f32| ((x - x0) / pps * 1e7) as i64;
        let ruler = Rect::from_min_size(rect.min, egui::vec2(rect.width(), RULER_H));
        let (nv, na) = (self.count(TrackKind::Video), self.count(TrackKind::Audio));
        let mut rows = self.rows(rect.top(), rect.height());
        // Borde entre las pistas de video y las de audio: se arrastra (como el de los paneles) y el alto se reparte
        // al instante. Toma el clic y el arrastre de esa franja, así no se mueve el cursor ni un clip debajo.
        let split = (na > 0).then(|| {
            let y = rows[nv - 1].1.max;
            let band = Rect::from_min_max(Pos2::new(rect.left(), y - 2.0), Pos2::new(rect.right(), y + LANE_GAP + 2.0));
            let r = ui.interact(band, ui.id().with("lane_split"), Sense::click_and_drag());
            if let Some(p) = r.interact_pointer_pos().filter(|_| r.dragged()) {
                let avail = (rect.height() - RULER_H - (nv + na) as f32 * LANE_GAP).max(1.0);
                let video = p.y - ruler.bottom() - nv as f32 * LANE_GAP - LANE_GAP / 2.0;
                let (v, a) = lanes(rect.height(), video / avail, nv, na);
                self.prefs.lane_split = v * nv as f32 / (v * nv as f32 + a * na as f32).max(1.0);
                rows = self.rows(rect.top(), rect.height());
            }
            if r.drag_stopped() {
                self.prefs.save();
            }
            r
        });
        let on_split = split.as_ref().is_some_and(|r| r.hovered() || r.dragged());
        let lanes_bottom = rows.last().map_or(ruler.bottom(), |r| r.1.max);
        let row_of = |ti: usize| rows.iter().find(|r| r.0 == ti).map(|r| r.1);
        let xs = self.piece_xs(ui, tx);
        #[cfg(feature = "devtools")]
        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("test_layout"), crate::editor::devtools::TestLayout { x0, pps, rows: rows.clone(), ruler, view: ui.clip_rect() }));

        // Videos arrastrados desde la biblioteca: en qué pistas y desde qué momento caerían (el del mouse). Al
        // soltarlos caen ahí, con la misma regla que una pieza que se mueve, y se deslizan desde donde se veían.
        let mut incoming = resp.dnd_hover_payload::<Dragged>().zip(ui.input(|i| i.pointer.interact_pos())).map(|(d, h)| {
            let (vt, at) = self.drop_tracks(&rows, h.y);
            (d, xt(h.x).max(0), vt, at)
        });
        if let Some((d, start, vt, at)) = &incoming {
            self.browser.target = Some(Target::Timeline);
            for p in &d.paths {
                self.loader.want_strip(p);
            }
            if resp.dnd_release_payload::<Dragged>().is_some() {
                let mut was: HashMap<u64, f32> = self.seen(&xs).into_iter().collect();
                let new = self.drop_videos(&d.paths, *start, *vt, *at);
                was.extend(new.into_iter().map(|(id, t)| (id, tx(t))));
                self.settle_from(ui, &was, tx);
                incoming = None;
            }
        }
        // Las piezas que se ven llegar (se arman antes de dibujar: leer un archivo toma la misma traba que las miniaturas).
        let arriving = incoming.as_ref().map_or_else(Vec::new, |(d, start, vt, at)| self.arrivals(&d.paths, *start, *vt, *at));

        // --- Interacción ---
        let pointer = resp.interact_pointer_pos().or(resp.hover_pos());
        let corners = self.corner_xs(tx);
        // Dónde se dibuja el cuadradito de cada esquina (`draw_corners`): ahí se agarra.
        let ctx = ui.ctx().clone();
        let corner_at = |ti: usize, i: usize, yr: Rangef| corner_squares(corners[ti][i], Rect::from_x_y_ranges(body(&ctx, xs[ti][i]), yr));
        // Qué hay en (x, y): pista, pieza y -1 = borde izquierdo, 0 = medio, 1 = borde derecho, 2 y 3 = esquinas
        // de arriba (fundidos). Donde dos se superponen manda la de arriba (la que empieza después).
        let hit = |x: f32, y: f32| -> Option<(usize, usize, i32)> {
            // Una esquina se agarra en su cuadradito y un margen alrededor, antes que el borde o el medio. Pegada a
            // otra pieza, el borde reparte; fundida con ella, gana la esquina más cercana; en una pieza angosta,
            // cada esquina agarra su mitad.
            let mut corner: Option<((usize, usize, i32), f32)> = None;
            for &(ti, yr) in &rows {
                let row = &xs[ti];
                for (i, &(a, b)) in row.iter().enumerate() {
                    let lo = if i > 0 && row[i - 1].1 >= a - 1.0 { a } else { f32::MIN };
                    let hi = if i + 1 < row.len() && row[i + 1].0 <= b + 1.0 { b } else { f32::MAX };
                    let [cin, cout] = corner_at(ti, i, yr).map(|r| r.center());
                    let mid = (cin.x + cout.x) / 2.0;
                    for (c, kind, side) in [(cin, 2, x < mid), (cout, 3, x >= mid)] {
                        let d = (x - c.x).abs();
                        if side && (lo..=hi).contains(&x) && d <= FADE_GRIP / 2.0 && (y - c.y).abs() <= FADE_GRIP / 2.0 && corner.is_none_or(|b| d <= b.1) {
                            corner = Some(((ti, i, kind), d));
                        }
                    }
                }
            }
            if let Some((c, _)) = corner {
                return Some(c);
            }
            let &(ti, _) = rows.iter().find(|(_, yr)| yr.contains(y))?;
            let row = &xs[ti];
            (0..row.len()).rev().find_map(|i| {
                let (a, b) = row[i];
                // Entre dos clips pegados, cada lado del corte es del clip que está de ese lado.
                let lo = if i == 0 || row[i - 1].1 < a - 1.0 { a - GRIP_OUT } else { a };
                let hi = if i + 1 == row.len() || row[i + 1].0 > b + 1.0 { b + GRIP_OUT } else { b };
                if x < lo || x > hi {
                    return None;
                }
                let g = ((b - a) / 3.0).min(GRIP);
                Some((ti, i, if x <= a + g { -1 } else if x >= b - g { 1 } else { 0 }))
            })
        };
        // El marcador que hay en (x, y) de la regla.
        let markers = self.markers.clone();
        let marker_at = |h: Pos2| -> Option<usize> {
            ruler.contains(h).then(|| markers.iter().enumerate().filter(|(_, &m)| (tx(m) - h.x).abs() <= MARKER_W).min_by_key(|(_, &m)| (tx(m) - h.x).abs() as i64).map(|(k, _)| k)).flatten()
        };
        // Apretar en la regla o fuera de los clips lleva el cursor ahí en el acto. Desde la regla, arrastrando se
        // lleva el cursor; desde un lugar vacío de las pistas, se elige con un recuadro.
        let pressed = resp.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_pressed());
        // Ctrl o Shift: suma a lo elegido (o saca, con un clic sobre algo elegido).
        let adds = ui.input(|i| i.modifiers.command || i.modifiers.shift);
        if let Some(h) = pointer.filter(|&h| pressed && hit(h.x, h.y).is_none() && marker_at(h).is_none()) {
            if ruler.contains(h) {
                self.drag = Drag::Scrub;
            } else {
                let t = xt(h.x).clamp(0, self.total());
                if t != self.clock.pos() {
                    self.seek(t);
                }
                self.drag = Drag::Select { from: Pos2::new(h.x - rect.left(), h.y), keep: if adds { self.selected.clone() } else { BTreeSet::new() } };
            }
        }
        // Un clic lleva el cursor y sigue reproduciendo; recién al arrastrar se pausa (como antes).
        if resp.drag_started() && matches!(self.drag, Drag::Scrub) {
            self.pause();
        }
        let press = ui.input(|i| i.pointer.press_origin()).or(pointer).unwrap_or_default();
        if resp.drag_started() && matches!(self.drag, Drag::None) && (hit(press.x, press.y).is_some() || marker_at(press).is_some()) {
            let press_x = press.x - rect.left();
            self.drag_before = Some(self.tracks.clone());
            self.pause();
            // Arrastrar algo que no estaba elegido lo elige (solo a eso, o sumado con Ctrl o Shift). Lo elegido se
            // mueve junto; un borde o una esquina cambia solo esa pieza.
            if let Some((ti, i, _)) = hit(press.x, press.y) {
                let p = &self.tracks[ti].clips[i];
                if !self.is_selected(p) {
                    let id = p.id;
                    if adds {
                        self.selected.insert(id);
                    } else {
                        self.select_only(id);
                    }
                }
            }
            self.drag = match hit(press.x, press.y) {
                _ if marker_at(press).is_some() => Drag::Marker { k: marker_at(press).unwrap_or(0), before: self.markers.clone() },
                Some((ti, i, kind)) if kind != 0 => {
                    let at = self.dragged(ti, i, ui.input(|i| i.modifiers.alt));
                    let snaps = if self.prefs.magnet { self.snap_points(&at) } else { Vec::new() };
                    let p = &self.tracks[ti].clips[i];
                    let corners = self.fade_handles(ti, i);
                    match kind {
                        2 | 3 => Drag::Fade {
                            parts: at.iter().map(|&a| self.start_fade(a, kind == 3, (NEAR / pps * 1e7) as i64)).collect(),
                            out: kind == 3,
                            press_x,
                            pps,
                            from: if kind == 3 { corners.1 } else { corners.0 },
                            snaps,
                        },
                        _ => Drag::Trim { parts: self.start_trim(&at), left: kind < 0, press_x, pps, from: if kind < 0 { p.start } else { p.end() }, snaps },
                    }
                }
                Some((ti, i, _)) => Drag::Move { id: self.tracks[ti].clips[i].id, grab_dx: press.x - xs[ti][i].0 },
                None => Drag::None,
            };
        }
        if resp.is_pointer_button_down_on() {
            if let Some(h) = pointer {
                let throttle = self.last_seek.elapsed() > SEEK_EVERY;
                match self.drag.clone() {
                    Drag::Scrub => {
                        // El cursor sigue al mouse en cada cuadro; el video, como mucho cada SEEK_EVERY.
                        let t = xt(h.x).clamp(0, self.total());
                        if self.scrub_t != Some(t) {
                            self.scrub_t = Some(t);
                            ui.ctx().request_repaint(); // la hora de la barra se dibujó antes que esto
                        }
                        // Mientras se reproduce el reloj avanza desde t: se compara con lo último que se mandó
                        // buscar, no con el reloj, para no repetir la misma búsqueda y cancelar la anterior.
                        if scrub_seek_needed(self.last_scrub_seek, t) {
                            if pressed || throttle {
                                self.seek(t);
                                self.last_scrub_seek = Some(t);
                                self.last_seek = Instant::now();
                            } else {
                                ui.ctx().request_repaint_after(SEEK_EVERY);
                            }
                        }
                    }
                    Drag::Select { from, keep } => {
                        // Recién arrastrando: un clic suelto deja de elegir (o, con Ctrl o Shift, no cambia nada).
                        if resp.dragged() {
                            let r = Rect::from_two_pos(Pos2::new(rect.left() + from.x, from.y), h);
                            self.selected = keep;
                            for &(ti, yr) in &rows {
                                for (i, &(a, b)) in xs[ti].iter().enumerate() {
                                    if Rect::from_x_y_ranges(Rangef::new(a, b), yr).intersects(r) {
                                        self.selected.insert(self.tracks[ti].clips[i].id);
                                    }
                                }
                            }
                        }
                    }
                    Drag::Trim { parts, left, press_x, from, snaps, .. } => {
                        let dt = self.snapped(from, ((h.x - rect.left() - press_x) / pps * 1e7) as i64, &snaps, pps);
                        self.trim(&parts, left, dt);
                        if throttle {
                            let p = &self.tracks[parts[0].at.0].clips[parts[0].at.1];
                            let t = if left { p.start } else { p.end() - self.frame_len(&p.path) };
                            self.seek(t);
                            self.last_seek = Instant::now();
                        }
                    }
                    Drag::Fade { parts, out, press_x, from, snaps, .. } => {
                        let dt = self.snapped(from, ((h.x - rect.left() - press_x) / pps * 1e7) as i64, &snaps, pps);
                        for f in &parts {
                            self.fade(f, out, dt);
                        }
                        if throttle {
                            let (a, b) = self.fade_handles(parts[0].at.0, parts[0].at.1);
                            self.seek(if out { b - self.frame_at_cursor() } else { a });
                            self.last_seek = Instant::now();
                        }
                    }
                    Drag::Marker { k, .. } => {
                        // Con el imán se engancha a los bordes de los clips y a los otros marcadores.
                        let mut snaps = if self.prefs.magnet { self.snap_points(&[]) } else { Vec::new() };
                        if let Some(m) = self.markers.get(k) {
                            snaps.retain(|s| s != m);
                        }
                        let t = xt(h.x).clamp(0, self.total());
                        let t = t + self.snapped(t, 0, &snaps, pps);
                        if let Some(m) = self.markers.get_mut(k) {
                            *m = t;
                        }
                        if throttle {
                            self.seek(t);
                            self.last_seek = Instant::now();
                        }
                    }
                    Drag::Move { .. } | Drag::None => {}
                }
            }
        } else if !matches!(self.drag, Drag::None) {
            // Se soltó (o Esc cortó el arrastre).
            let before = self.drag_before.take();
            self.snap = None;
            match std::mem::replace(&mut self.drag, Drag::None) {
                Drag::Trim { parts, left, .. } => {
                    let p = &self.tracks[parts[0].at.0].clips[parts[0].at.1];
                    let s = if left { p.start } else { p.end() - self.frame_len(&p.path) };
                    self.commit(before, s);
                }
                Drag::Fade { parts, out, .. } => {
                    let (a, b) = self.fade_handles(parts[0].at.0, parts[0].at.1);
                    self.commit(before, if out { b - self.frame_at_cursor() } else { a });
                }
                Drag::Move { id, grab_dx } => {
                    if let (Some(h), Some((ti, i))) = (pointer, self.find(id)) {
                        let a = h.x - grab_dx;
                        // Va a la pista del mismo tipo y rol que esté bajo el mouse (si no, se queda en la suya).
                        let (kind, role) = (self.tracks[ti].kind, self.tracks[ti].role);
                        let to = rows.iter().find(|(k, yr)| yr.contains(h.y) && self.tracks[*k].kind == kind && self.tracks[*k].role == role).map_or(ti, |r| r.0);
                        // Dónde se ve cada pieza al soltar (lo que se movía, corrido como la arrastrada bajo el mouse).
                        let dx = a - xs[ti][i].0;
                        let moving: HashSet<(usize, usize)> = self.moved_with(id, to).into_iter().map(|p| p.0).collect();
                        let mut was: HashMap<u64, f32> = HashMap::new();
                        for (tj, (t, row)) in self.tracks.iter().zip(&xs).enumerate() {
                            was.extend(t.clips.iter().zip(row).enumerate().map(|(j, (p, x))| (p.id, if moving.contains(&(tj, j)) { x.0 + dx } else { x.0 })));
                        }
                        if self.drop_piece(id, to, xt(a)) {
                            let s = self.find(id).map_or(0, |(ti, i)| self.tracks[ti].clips[i].start);
                            self.commit(before, s);
                        }
                        self.settle_from(ui, &was, tx);
                    }
                }
                Drag::Marker { before, .. } => {
                    self.markers.sort_unstable();
                    self.record_markers(before);
                }
                // El cursor quedó donde se apretó.
                Drag::Select { .. } => {}
                Drag::Scrub | Drag::None => {
                    let t = pointer.map_or(self.pos(), |h| xt(h.x)).clamp(0, self.total());
                    self.scrub_t = None;
                    let again = scrub_seek_needed(self.last_scrub_seek, t);
                    self.last_scrub_seek = None;
                    if again {
                        self.seek(t);
                    }
                }
            }
        }
        let cursor = match &self.drag {
            _ if on_split => Some(CursorIcon::ResizeVertical),
            Drag::Move { .. } | Drag::Marker { .. } => Some(CursorIcon::Grabbing),
            Drag::Trim { .. } | Drag::Fade { .. } => Some(CursorIcon::ResizeHorizontal),
            Drag::Select { .. } => None,
            Drag::Scrub | Drag::None => resp.hover_pos().and_then(|h| match hit(h.x, h.y) {
                _ if marker_at(h).is_some() => Some(CursorIcon::Grab),
                Some((_, _, 0)) => Some(CursorIcon::Grab),
                // Un borde o una esquina (en todo su cuadradito): se arrastra de costado.
                Some(_) => Some(CursorIcon::ResizeHorizontal),
                None => ruler.contains(h).then_some(CursorIcon::PointingHand),
            }),
        };
        if let Some(c) = cursor {
            ui.ctx().set_cursor_icon(c);
        }
        // Clic derecho: qué se tocó queda guardado mientras el menú está abierto.
        if resp.secondary_clicked() {
            self.menu = match pointer {
                Some(h) if marker_at(h).is_some() => Menu::Marker(marker_at(h).unwrap_or(0)),
                Some(h) if ruler.contains(h) => Menu::Ruler(xt(h.x).clamp(0, self.total())),
                Some(h) => match hit(h.x, h.y) {
                    Some((ti, i, _)) => {
                        // Sobre algo elegido, el menú vale para todo lo elegido.
                        let p = &self.tracks[ti].clips[i];
                        if !self.is_selected(p) {
                            self.select_only(p.id);
                        }
                        Menu::Clip { fades: self.fade_at(&rows, &xs, h.x, h.y, xt(h.x)) }
                    }
                    None => Menu::None,
                },
                None => Menu::None,
            };
        }
        if !matches!(self.menu, Menu::None) {
            resp.context_menu(|ui| match self.menu.clone() {
                Menu::Clip { fades } => self.clip_menu(ui, &fades),
                Menu::Marker(k) => {
                    if ui.button(tr!("Ir al marcador", "Go to marker", "Ir para o marcador")).clicked() {
                        if let Some(&m) = self.markers.get(k) {
                            self.seek(m);
                        }
                        ui.close_menu();
                    }
                    if ui.button(tr!("Quitar marcador", "Remove marker", "Remover marcador")).clicked() {
                        if k < self.markers.len() {
                            self.push_undo();
                            self.markers.remove(k);
                        }
                        ui.close_menu();
                    }
                }
                Menu::Ruler(t) => {
                    if ui.button(tr!("Poner un marcador acá", "Add a marker here", "Pôr um marcador aqui")).clicked() {
                        self.push_undo();
                        self.markers.push(t);
                        self.markers.sort_unstable();
                        ui.close_menu();
                    }
                }
                Menu::None => {}
            });
        }
        if resp.clicked() {
            if let Some(h) = pointer {
                match hit(h.x, h.y) {
                    Some((ti, i, _)) if adds => self.toggle_selected(self.tracks[ti].clips[i].id),
                    Some((ti, i, _)) => self.select_only(self.tracks[ti].clips[i].id),
                    None if !ruler.contains(h) && !adds => self.selected.clear(),
                    None => {}
                }
                // Tocar un marcador lleva el cursor justo ahí.
                let t = marker_at(h).and_then(|k| self.markers.get(k).copied()).unwrap_or(xt(h.x)).clamp(0, self.total());
                if t != self.clock.pos() {
                    self.seek(t);
                }
            }
        }

        // --- Dibujo ---
        // Soltar o arrastrar pudo cambiar la línea (orden, largos, pistas, fundidos): se dibuja como quedó.
        let xs = self.piece_xs(ui, tx);
        let corners = self.corner_xs(tx);
        let painter = ui.painter_at(rect);
        // Regla
        let step = [0.5f32, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0]
            .into_iter()
            .find(|s| s * pps >= 70.0)
            .unwrap_or(600.0);
        painter.rect_filled(ruler, 0.0, track_video());
        let mut s = 0.0f32;
        let end_s = (rect.width() - PAD) / pps;
        while s <= end_s {
            let x = x0 + s * pps;
            painter.line_segment([Pos2::new(x, ruler.bottom() - 8.0), Pos2::new(x, ruler.bottom())], Stroke::new(1.0_f32, tl_muted()));
            // A la derecha de la cabeza del cursor; el último, solo si entra entero.
            let label = painter.layout_no_wrap(fmt_ruler(s), FontId::proportional(11.0), tl_muted());
            if x + 8.0 + label.size().x <= ruler.right() {
                painter.galley(Pos2::new(x + 8.0, ruler.top() + 2.0), label, tl_muted());
            }
            let half = x + step * pps / 2.0;
            painter.line_segment([Pos2::new(half, ruler.bottom() - 4.0), Pos2::new(half, ruler.bottom())], Stroke::new(1.0_f32, tl_line()));
            s += step;
        }
        painter.hline(rect.x_range(), ruler.bottom(), Stroke::new(1.0_f32, tl_line()));
        for (_, yr) in &rows {
            painter.rect_filled(Rect::from_x_y_ranges(rect.x_range(), *yr), 4.0, track_lane());
        }

        if self.is_empty() && incoming.is_none() {
            let r = Rect::from_min_max(Pos2::new(x0, ruler.bottom() + LANE_GAP), Pos2::new(rect.right() - PAD, lanes_bottom));
            painter.rect_stroke(r, 8.0, Stroke::new(1.0_f32, control_hover()));
            let hint = tr!(
                "Arrastrá acá un video de la biblioteca o hacé doble clic en él",
                "Drag a video from the library here or double-click it",
                "Arraste para cá um vídeo da biblioteca ou clique duas vezes nele"
            );
            painter.text(r.center(), Align2::CENTER_CENTER, hint, FontId::proportional(14.0), tl_muted());
            return;
        }

        let hovered = resp.hover_pos().and_then(|h| hit(h.x, h.y)).map(|(ti, i, _)| self.tracks[ti].clips[i].id);
        let info = self.loader.info.clone();
        let mut info = info.lock().unwrap();
        // Miniaturas de la tira que se ven y todavía no llegaron, por archivo.
        let mut missing: HashMap<PathBuf, Vec<usize>> = HashMap::new();
        // Lo que se está moviendo, cada pieza con la pista donde caería: se dibuja aparte, siguiendo al mouse.
        let moved = match (&self.drag, pointer) {
            (&Drag::Move { id, grab_dx }, Some(h)) => self.find(id).map(|(ti, i)| {
                let (kind, role) = (self.tracks[ti].kind, self.tracks[ti].role);
                let to = rows.iter().find(|(k, yr)| yr.contains(h.y) && self.tracks[*k].kind == kind && self.tracks[*k].role == role).map_or(ti, |r| r.0);
                (self.moved_with(id, to), h.x - grab_dx - xs[ti][i].0)
            }),
            _ => None,
        };
        let moving: HashSet<(usize, usize)> = moved.iter().flat_map(|m| m.0.iter().map(|p| p.0)).collect();
        // Con un solo clip elegido, sus agarraderas se ven siempre; con varios, solo en el que está bajo el mouse.
        let single = self.selected_groups().len() == 1;
        for (ti, t) in self.tracks.iter().enumerate() {
            let Some(yr) = row_of(ti) else { continue };
            let row = Rect::from_x_y_ranges(rect.x_range(), yr);
            let video = t.kind == TrackKind::Video;
            // Lo que no se ve (pista oculta) o no se oye (pista muda) queda tenue.
            let alpha = if t.hidden || t.muted { 0.4 } else { 1.0 };
            let overlaps = t.overlaps();
            // El viewport con margen: las piezas afuera no gastan fondo, miniaturas, onda ni rótulo.
            let view = painter.clip_rect().expand(4.0);
            for (i, (p, &x)) in t.clips.iter().zip(&xs[ti]).enumerate() {
                if !moving.contains(&(ti, i)) && Rect::from_x_y_ranges(body(ui.ctx(), x), yr).intersects(view) {
                    let m = draw_piece(&painter, p, info.get(&p.path), x, row, video, pps, self.is_selected(p), alpha, overlaps[i]);
                    missing.entry(p.path.clone()).or_default().extend(m);
                }
            }
            // Fundidos cruzados: una cruz sobre lo que se superponen.
            for (i, &(fin, _)) in overlaps.iter().enumerate() {
                if fin <= 0 || moving.contains(&(ti, i)) {
                    continue;
                }
                let a = xs[ti][i].0;
                let r = Rect::from_min_max(Pos2::new(a, row.top() + 1.0), Pos2::new(a + fin as f32 / 1e7 * pps, row.bottom() - 1.0));
                if !r.intersects(view) {
                    continue;
                }
                painter.rect_filled(r, 0.0, WHITE.gamma_multiply(0.12));
                // La que entra sube con su curva y la que sale baja con la suya.
                let st = Stroke::new(1.0_f32, WHITE.gamma_multiply(0.7));
                let (cin, cout) = (t.clips[i].curves.0, t.clips[i - 1].curves.1);
                let line = |c: Curve, up: bool| -> Vec<Pos2> {
                    (0..=16)
                        .map(|k| {
                            let x = k as f32 / 16.0;
                            let v = c.shape(if up { x } else { 1.0 - x });
                            Pos2::new(r.left() + r.width() * x, r.bottom() - r.height() * v)
                        })
                        .collect()
                };
                painter.add(Shape::line(line(cin, true), st));
                painter.add(Shape::line(line(cout, false), st));
            }
            // Agarraderas, encima de todo: las de los bordes en lo elegido y las de los fundidos también bajo el mouse.
            for (i, p) in t.clips.iter().enumerate() {
                if moving.contains(&(ti, i)) {
                    continue;
                }
                let r = Rect::from_x_y_ranges(body(ui.ctx(), xs[ti][i]), yr);
                let (chosen, under) = (self.is_selected(p), hovered == Some(p.id));
                if chosen && (single || under) {
                    draw_grips(&painter, r);
                }
                if (chosen && single) || under {
                    draw_corners(&painter, corners[ti][i], r);
                }
            }
        }
        // Con el imán, una barra marca dónde queda una pieza cuyo centro cae en `center` de la pista `dest` (sin contar las
        // piezas `skip`, que se están moviendo). En la pista de cámara no: ahí los huecos son a propósito.
        let magnet_bar = |dest: usize, center: i64, skip: &HashSet<(usize, usize)>, row: Rect| {
            if !self.prefs.magnet || self.tracks[dest].role == TrackRole::Camera {
                return;
            }
            let others: Vec<usize> = (0..self.tracks[dest].clips.len()).filter(|&k| !skip.contains(&(dest, k))).collect();
            let k = self.tracks[dest].slot(center, |k| skip.contains(&(dest, k)));
            let bar_x = match others.get(k) {
                Some(&k) => xs[dest][k].0,
                None => others.last().map_or(x0, |&k| xs[dest][k].1),
            };
            painter.rect_filled(Rect::from_center_size(Pos2::new(bar_x - 1.0, row.center().y), egui::vec2(3.0, row.height() + 6.0)), 1.5, WHITE);
        };
        // Videos que llegan de la biblioteca: siguen al mouse como van a quedar, con su largo real, en sus pistas y con
        // su sonido. Con el imán, la barra marca adónde va el primero de cada pista (los demás, detrás).
        let mut barred = Vec::new();
        for (ti, p) in arriving {
            let Some(yr) = row_of(ti) else { continue };
            let row = Rect::from_x_y_ranges(rect.x_range(), yr);
            if !barred.contains(&ti) {
                barred.push(ti);
                magnet_bar(ti, p.start + p.len / 2, &HashSet::new(), row);
            }
            let video = self.tracks[ti].kind == TrackKind::Video;
            let m = draw_piece(&painter, &p, info.get(&p.path), (tx(p.start), tx(p.end())), row.translate(egui::vec2(0.0, -4.0)), video, pps, true, 0.75, (0, 0));
            missing.entry(p.path.clone()).or_default().extend(m);
        }
        // Lo que se está moviendo sigue al mouse, en la pista donde caería. Con el imán, una barra marca dónde va a
        // quedar en cada pista lo primero que cae ahí (lo demás va detrás).
        if let Some((parts, dx)) = &moved {
            let mut barred: Vec<usize> = Vec::new();
            for &((tj, j), dest) in parts {
                let p = &self.tracks[tj].clips[j];
                let (a, b) = (xs[tj][j].0 + dx, xs[tj][j].1 + dx);
                let row = Rect::from_x_y_ranges(rect.x_range(), row_of(dest).unwrap_or(rows[0].1));
                if !barred.contains(&dest) {
                    barred.push(dest);
                    magnet_bar(dest, xt((a + b) / 2.0), &moving, row);
                }
                let video = self.tracks[dest].kind == TrackKind::Video;
                let m = draw_piece(&painter, p, info.get(&p.path), (a, b), row.translate(egui::vec2(0.0, -4.0)), video, pps, true, 0.75, self.tracks[tj].overlaps()[j]);
                missing.entry(p.path.clone()).or_default().extend(m);
            }
        }
        for (path, m) in missing {
            if let Some(e) = info.get_mut(&path) {
                e.wanted = m;
            }
        }

        // Recuadro de selección.
        if let (Drag::Select { from, .. }, Some(h), true) = (&self.drag, pointer, resp.dragged()) {
            marquee(&painter, Rect::from_two_pos(Pos2::new(rect.left() + from.x, from.y), h));
        }
        // Dónde quedó enganchado lo que se arrastra.
        if let Some(t) = self.snap {
            painter.vline(tx(t), Rangef::new(ruler.bottom(), lanes_bottom), Stroke::new(1.0_f32, WHITE.gamma_multiply(0.7)));
        }
        // Mientras se arrastra una esquina, cuánto dura ese fundido.
        if let (Drag::Fade { parts, out, .. }, Some(h)) = (&self.drag, pointer) {
            let (crossed, len) = self.fade_len(&parts[0], *out);
            let len = fmt_len(len);
            let fade_tip = if crossed {
                trf!("Fundido {len}", "Crossfade {len}", "Transição {len}")
            } else if *out {
                trf!("Se va en {len}", "Fades out over {len}", "Desaparece em {len}")
            } else {
                trf!("Aparece en {len}", "Fades in over {len}", "Surge em {len}")
            };
            let g = painter.layout_no_wrap(fade_tip, FontId::proportional(12.0), WHITE);
            let r = Rect::from_min_size(Pos2::new(h.x + 12.0, h.y - g.size().y - 12.0), g.size() + egui::vec2(12.0, 6.0));
            painter.rect_filled(r, 4.0, BADGE);
            painter.galley(r.min + egui::vec2(6.0, 3.0), g, WHITE);
        }

        // El borde entre las pistas de video y las de audio se marca con el mouse encima (sin fundido) y más
        // claro mientras se arrastra.
        if let Some(r) = split.filter(|_| on_split) {
            let y = rows[nv - 1].1.max + LANE_GAP / 2.0;
            painter.hline(rect.x_range(), y, Stroke::new(2.0_f32, if r.dragged() { on_video() } else { tl_split() }));
        }

        // Marcadores: una cinta en la regla y una línea tenue por las pistas.
        for &m in &self.markers {
            let x = tx(m);
            painter.vline(x, Rangef::new(ruler.bottom(), lanes_bottom), Stroke::new(1.0_f32, WHITE.gamma_multiply(0.18)));
            let (top, w) = (ruler.bottom() - 15.0, MARKER_W);
            let pts = vec![Pos2::new(x - w, top), Pos2::new(x + w, top), Pos2::new(x + w, top + 9.0), Pos2::new(x, top + 14.0), Pos2::new(x - w, top + 9.0)];
            painter.add(Shape::convex_polygon(pts, on_video(), Stroke::new(1.0_f32, BLACK)));
        }

        // Cursor de reproducción
        let px = tx(self.pos());
        painter.line_segment([Pos2::new(px, ruler.top() + 6.0), Pos2::new(px, lanes_bottom)], Stroke::new(2.0_f32, WHITE));
        painter.rect_filled(Rect::from_center_size(Pos2::new(px, ruler.top() + 8.0), egui::vec2(12.0, 14.0)), 3.0, WHITE);
    }
}

/// Si el scrub tiene que mandar buscar t: solo si no es lo mismo que ya se mandó la última vez. Mientras se
/// reproduce, el reloj avanza desde t, así que comparar con el reloj repetiría la búsqueda al mantener el clic
/// y al soltarlo, cancelando la anterior a mitad de camino.
fn scrub_seek_needed(last_scrub_seek: Option<i64>, t: i64) -> bool {
    last_scrub_seek != Some(t)
}

#[cfg(test)]
mod tests {
    use super::scrub_seek_needed;

    #[test]
    fn scrub_seek_not_repeated_while_playing() {
        // Apretar: todavía no se mandó nada, se busca t y queda anotado.
        let t = 640_000_000;
        let mut last = None;
        assert!(scrub_seek_needed(last, t));
        last = Some(t);
        // Mantener el clic en el mismo t (el reloj ya avanzó): no se repite.
        assert!(!scrub_seek_needed(last, t));
        // Mover a otro t2: se busca y se anota.
        let t2 = 740_000_000;
        assert!(scrub_seek_needed(last, t2));
        last = Some(t2);
        // Soltar en el mismo t2: no se repite.
        assert!(!scrub_seek_needed(last, t2));
        // Soltar en otro t3: se busca.
        assert!(scrub_seek_needed(last, 860_000_000));
        last = None;
        assert!(last.is_none());
    }
}
