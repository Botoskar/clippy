use eframe::egui::{self, FontId, Pos2, Rect, Sense, Vec2};

use super::{GUTTER, LANE_TIGHT, RULER_H};
use crate::editor::inspector::{fmt_speed, SPEEDS};
use crate::editor::media::Curve;
use crate::editor::shortcuts::{self, Act};
use crate::editor::timeline::{Piece, TrackKind, TrackRole, MAX_TRACKS};
use crate::editor::EditorApp;
use crate::i18n::{tr, trf};
use crate::ui_kit::theme::*;
impl EditorApp {
    /// Clic derecho sobre un clip (ya elegido): lo que se le puede hacer, con sus atajos; con varios clips
    /// elegidos, lo que vale para todos. `fades`: los fundidos que había donde se tocó. Las piezas de la
    /// pista de cámara (el PiP) no ofrecen lo que no aplica a una imagen en caja: congelar, fundir con la
    /// siguiente o tocar su imagen; en cambio sí pueden mostrarse u ocultarse desde donde se tocó.
    pub(super) fn clip_menu(&mut self, ui: &mut egui::Ui, fades: &[(u64, bool)]) {
        let sel = self.selection();
        if sel.is_empty() {
            return;
        }
        // Todo lo elegido son piezas de la pista de cámara (el PiP): el menú se arma distinto.
        let pip = sel.iter().all(|&(tj, _)| self.tracks[tj].role == TrackRole::Camera);
        let single = self.single().map(|(ti, i)| self.tracks[ti].clips[i].clone());
        let t = self.pos();
        let at_cursor = sel.iter().any(|&(tj, j)| self.tracks[tj].clips[j].covers(t));
        let videos: Vec<&Piece> = sel
            .iter()
            .filter(|&&(tj, _)| self.tracks[tj].kind == TrackKind::Video && self.tracks[tj].role == TrackRole::Normal)
            .map(|&(tj, j)| &self.tracks[tj].clips[j])
            .filter(|p| !p.still())
            .collect();
        let (freezable, freeze_here) = (!videos.is_empty(), videos.iter().any(|p| p.covers(t)));
        let audio: Vec<bool> = self.selected_audios().into_iter().map(|(ta, ia)| &self.tracks[ta].clips[ia]).filter(|p| !p.still()).map(|p| p.muted).collect();
        let keys = self.prefs.keys.clone();
        let mut run = None;
        let mut item = |ui: &mut egui::Ui, act: Act, label: &str, enabled: bool, why: &str| {
            let b = ui.add_enabled(enabled, egui::Button::new(label).shortcut_text(shortcuts::short(&keys, act))).on_disabled_hover_text(why);
            if b.clicked() {
                run = Some(act);
                ui.close_menu();
            }
        };
        if !fades.is_empty() {
            let current = self.find(fades[0].0).map(|(ti, i)| {
                let c = self.tracks[ti].clips[i].curves;
                if fades[0].1 { c.1 } else { c.0 }
            });
            ui.menu_button(tr!("Curva del fundido", "Fade curve", "Curva da transição"), |ui| {
                for (c, label, tip) in [
                    (
                        Curve::Even,
                        tr!("Pareja", "Equal power", "Uniforme"),
                        tr!("Al cruzarse dos sonidos el volumen no baja", "The volume doesn't dip when two sounds cross", "O volume não cai quando dois sons se cruzam"),
                    ),
                    (Curve::Linear, tr!("Lineal", "Linear", "Linear"), tr!("En línea recta", "In a straight line", "Em linha reta")),
                    (Curve::Smooth, tr!("Suave", "Smooth", "Suave"), tr!("Arranca y termina despacio", "Starts and ends slowly", "Começa e termina devagar")),
                ] {
                    if ui.add(egui::Button::new(label).selected(current == Some(c))).on_hover_text(tip).clicked() {
                        self.set_curve(fades, c);
                        ui.close_menu();
                    }
                }
            });
            ui.separator();
        }
        let away = tr!("Llevá el cursor sobre el clip", "Move the playhead over the clip", "Leve o cursor até o clipe");
        item(ui, Act::Split, tr!("Dividir", "Split", "Dividir"), at_cursor, away);
        item(ui, Act::Duplicate, tr!("Duplicar", "Duplicate", "Duplicar"), true, "");
        // El PiP no se funde con el siguiente: la caja no cambia de contenido a la mitad.
        if !pip && self.next_of_selected().is_some() {
            item(ui, Act::CrossfadeNext, tr!("Fundir con el siguiente", "Crossfade into next", "Fundir com o próximo"), true, "");
        }
        if freezable {
            item(ui, Act::Freeze, tr!("Congelar cuadro", "Freeze frame", "Congelar quadro"), freeze_here, away);
        }
        // La velocidad y la imagen se cambian de a un clip.
        if let Some(p) = single.as_ref().filter(|p| !p.still()) {
            ui.menu_button(tr!("Velocidad", "Speed", "Velocidade"), |ui| {
                for s in SPEEDS {
                    if ui.add(egui::Button::new(fmt_speed(s)).selected(p.speed == s)).clicked() {
                        self.push_undo();
                        self.set_speed(s);
                        ui.close_menu();
                    }
                }
            });
        }
        if self.selected_video().is_some() {
            ui.menu_button(tr!("Imagen", "Picture", "Imagem"), |ui| {
                if ui.button(tr!("Girar a la derecha", "Rotate right", "Girar para a direita")).clicked() {
                    self.edit_frame(|f| f.turns = (f.turns + 1) % 4);
                    ui.close_menu();
                }
                if ui.button(tr!("Espejo", "Mirror", "Espelhar")).clicked() {
                    self.edit_frame(|f| f.flip = !f.flip);
                    ui.close_menu();
                }
                if ui.button(tr!("Recortar…", "Crop…", "Recortar…")).clicked() {
                    self.start_crop();
                    ui.close_menu();
                }
            });
        }
        if !audio.is_empty() {
            let muted = audio.iter().all(|&m| m);
            let label = if muted { tr!("Activar el sonido", "Unmute", "Ativar o som") } else { tr!("Silenciar", "Mute", "Silenciar") };
            item(ui, Act::MuteClip, label, true, "");
        }
        if self.can_link() {
            item(ui, Act::Link, self.link_label(), true, "");
        }
        ui.separator();
        item(ui, Act::Delete, tr!("Eliminar", "Delete", "Excluir"), true, "");
        // La cámara: mostrar u ocultar desde donde se tocó (sus piezas se recortan o se agregan, como
        // cualquier clip, y todo se deshace junto).
        if pip {
            ui.separator();
            let cover = sel.iter().any(|&(tj, j)| self.tracks[tj].clips[j].covers(t));
            if cover && ui.button(tr!("Ocultar la cámara desde acá", "Hide camera from here", "Esconder a câmera daqui")).clicked() {
                self.cam_show(t, self.total(), false);
                ui.close_menu();
            }
            if !cover && ui.button(tr!("Mostrar la cámara desde acá", "Show camera from here", "Mostrar a câmera daqui")).clicked() {
                self.cam_show(t, self.total(), true);
                ui.close_menu();
            }
            if ui.button(tr!("Mostrarla en todo el video", "Show it for the whole video", "Mostrá-la em todo o vídeo")).clicked() {
                self.cam_show(0, self.total(), true);
                ui.close_menu();
            }
            if ui.button(tr!("Resincronizar con el video principal", "Re-sync with the main video", "Ressincronizar com o vídeo principal"))
                .on_hover_text(tr!(
                    "Vuelve a alinear las piezas de la cámara con las piezas de video que tienen su segunda pantalla.",
                    "Re-aligns the camera pieces with the video pieces that have their second screen.",
                    "Realinha os clipes da câmera com os clipes de vídeo que têm a segunda tela."
                ))
                .clicked()
            {
                self.cam_resync_action();
                ui.close_menu();
            }
            if ui.button(tr!("Ocultar la cámara", "Hide camera", "Esconder a câmera"))
                .on_hover_text(tr!(
                    "Esconde la pista de la cámara; sus recortes quedan. Se vuelve a mostrar con su botón del ojo o con «Mostrar la cámara» del panel.",
                    "Hides the camera track; its trims stay. Show it again with its eye button or the panel's “Show camera”.",
                    "Esconde a faixa da câmera; seus cortes ficam. Mostre de novo com o botão do olho ou com «Mostrar a câmera» do painel."
                ))
                .clicked()
            {
                self.clear_cam();
                ui.close_menu();
            }
        }
        if let Some(act) = run {
            self.run_action(act);
        }
    }

    /// Columna de la izquierda: el botón para agregar pistas y, en cada una, su nombre y los botones para verla
    /// y oírla. Con el botón derecho sobre una pista se la quita.
    pub(super) fn track_headers(&mut self, ui: &mut egui::Ui, g: Rect) {
        let size = egui::vec2(GUTTER - 10.0, RULER_H - 2.0);
        let r = ui.put(Rect::from_min_size(g.min + egui::vec2(0.0, 1.0), size), |ui: &mut egui::Ui| icon_button(ui, Glyph::Plus, tr!("Pista", "Track", "Faixa"), Kind::Ghost, size));
        let menu = ui.id().with("add_track");
        if r.clicked() {
            ui.memory_mut(|m| m.toggle_popup(menu));
        }
        let mut add = None;
        egui::popup_below_widget(ui, menu, &r, egui::PopupCloseBehavior::CloseOnClick, |ui| {
            ui.set_min_width(150.0);
            for (kind, label) in [
                (TrackKind::Video, tr!("Pista de video", "Video track", "Faixa de vídeo")),
                (TrackKind::Audio, tr!("Pista de audio", "Audio track", "Faixa de áudio")),
            ] {
                let b = ui.add_enabled(self.count(kind) < MAX_TRACKS, egui::Button::new(label));
                if b.clicked() {
                    add = Some(kind);
                }
                b.on_disabled_hover_text(trf!("Hasta {MAX_TRACKS} pistas de cada tipo", "Up to {MAX_TRACKS} tracks of each kind", "Até {MAX_TRACKS} faixas de cada tipo"));
            }
        });
        // Qué tocaron: (pista, false = ocultar o silenciar, true = quitar).
        let mut act = None;
        let one_video = self.count(TrackKind::Video) == 1;
        for (ti, yr) in self.rows(g.top(), g.height()) {
            let t = &self.tracks[ti];
            let row = Rect::from_x_y_ranges(g.x_range(), yr);
            // Solo en una ventana tan baja que la línea de tiempo no llega a su mínimo: sin lugar para el nombre y el botón,
            // no se dibujan (encimados con los de la pista de al lado no se podrían leer ni tocar).
            let fits = row.height() >= LANE_TIGHT;
            let removable = t.kind == TrackKind::Audio || !one_video;
            ui.interact(row, ui.id().with(("track", t.id)), Sense::click()).context_menu(|ui| {
                let b = ui
                    .add_enabled(removable, egui::Button::new(tr!("Quitar pista", "Remove track", "Remover faixa")))
                    .on_disabled_hover_text(tr!("Siempre queda al menos una pista de video", "There's always at least one video track", "Sempre fica pelo menos uma faixa de vídeo"));
                if b.clicked() {
                    act = Some((ti, true));
                    ui.close_menu();
                }
            });
            let x = row.right() - 22.0;
            let (glyph, on, tip) = match t.kind {
                TrackKind::Video => (
                    Glyph::Eye,
                    !t.hidden,
                    if t.hidden { tr!("Mostrar la pista", "Show the track", "Mostrar a faixa") } else { tr!("Ocultar la pista", "Hide the track", "Ocultar a faixa") },
                ),
                TrackKind::Audio => (
                    Glyph::Speaker,
                    !t.muted,
                    if t.muted {
                        tr!("Activar el sonido de la pista", "Unmute the track", "Ativar o som da faixa")
                    } else {
                        tr!("Silenciar la pista", "Mute the track", "Silenciar a faixa")
                    },
                ),
            };
            if !fits {
                continue;
            }
            let at = Rect::from_center_size(Pos2::new(x, row.center().y), Vec2::splat(ICON_TOGGLE));
            if ui.put(at, |ui: &mut egui::Ui| icon_toggle(ui, glyph, on, tip)).clicked() {
                act = Some((ti, false));
            }
            let name = one_line(ui.painter(), self.track_name(ti), FontId::proportional(12.5), x - 16.0 - row.left());
            ui.painter().galley(Pos2::new(row.left() + 4.0, row.center().y - name.size().y / 2.0), name, muted());
        }
        match act {
            Some((ti, false)) => self.toggle_track(ti),
            Some((ti, true)) => self.remove_track(ti),
            None => {}
        }
        if let Some(k) = add {
            self.add_track(k);
        }
    }
}
