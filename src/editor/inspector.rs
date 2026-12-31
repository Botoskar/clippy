//! Panel de la derecha: lo que se ajusta de la pieza elegida (imagen, velocidad y sonido). Las acciones
//! (dividir, duplicar, congelar, borrar...) están en la barra de la línea de tiempo y en el clic derecho.

use eframe::egui::{self, RichText};

use crate::i18n::{tr, trf};
use crate::ui::theme::CONTROL_HEIGHT;
use crate::ui_kit::theme::*;
use super::export::ExportPlan;
use super::library;
use super::media::{self, Frame, Overlay, Sizing, SPEED_MAX, SPEED_MIN, SCALE_MAX, SCALE_MIN};
use super::shortcuts::{self, Act};
use super::timeline::TrackRole;
use super::{EditorApp, HelpTab};

/// Velocidades a un toque (en el panel y en el clic derecho).
pub(super) const SPEEDS: [f64; 7] = [0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 3.0];

/// Ancho desde el que entran dos campos por fila (y cuatro velocidades).
const PAIR_MIN_W: f32 = 200.0;

/// Copia del plan de exportación para guardar/entregar desde la caché del panel (`ExportPlan` no es `Clone`).
fn clone_plan(p: &ExportPlan) -> ExportPlan {
    ExportPlan {
        width: p.width,
        height: p.height,
        fps: p.fps,
        bitrate: p.bitrate,
        constant: p.constant,
        copy: p.copy,
        bytes: p.bytes,
        seconds: p.seconds,
        original: p.original,
        low_quality: p.low_quality,
        size_wont_fit: p.size_wont_fit,
    }
}

/// 0.5 -> "0.5×", 2 -> "2×", 1.25 -> "1.25×".
pub(super) fn fmt_speed(s: f64) -> String {
    let t = format!("{s:.2}");
    format!("{}×", t.trim_end_matches('0').trim_end_matches('.'))
}

fn drag_field(ui: &mut egui::Ui, label: &str, value: &mut f64, speed: f64, range: Option<(f64, f64)>, suffix: &str, cell_w: f32) -> Option<egui::Response> {
    let mut out = None;
    ui.allocate_ui_with_layout(egui::vec2(cell_w, CONTROL_HEIGHT), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.allocate_ui_with_layout(egui::vec2(40.0, CONTROL_HEIGHT), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_width(40.0);
            ui.add(egui::Label::new(RichText::new(label).size(12.0).color(muted())).truncate());
        });
        let mut dv = egui::DragValue::new(value).speed(speed).suffix(suffix);
        if let Some((lo, hi)) = range {
            dv = dv.range(lo..=hi);
        }
        let w = (cell_w - 44.0).max(50.0);
        ui.spacing_mut().button_padding.x = 4.0;
        out = Some(ui.add_sized([w, CONTROL_HEIGHT - 4.0], dv));
    });
    out
}

/// El cambio de `r` empieza una edición, así que hay que guardar cómo estaba para deshacer: un arrastre entero (o
/// un cambio suelto, con el teclado) es un solo paso. Hay que llamarla en cada cuadro.
fn starts_edit(ui: &egui::Ui, r: &egui::Response) -> bool {
    let id = r.id.with("editing");
    let was = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    ui.data_mut(|d| d.insert_temp(id, r.is_pointer_button_down_on() || r.dragged()));
    r.changed() && !was
}

impl EditorApp {
    pub(super) fn props_panel(&mut self, ui: &mut egui::Ui) {
        let n = self.selected_groups().len();
        if n > 1 {
            let n = fmt_count(n);
            ui.label(RichText::new(trf!("{n} clips elegidos", "{n} clips selected", "{n} clipes escolhidos")).family(bold()).size(17.0).color(text()));
            ui.add_space(6.0);
            let hint = tr!(
                "Lo que hagas desde la barra de la línea de tiempo, el teclado o el clic derecho vale para todos. Para ajustar la imagen, la velocidad o el sonido, elegí uno solo.",
                "Whatever you do from the timeline bar, the keyboard or the right-click menu applies to all of them. To adjust the picture, speed or sound, select just one.",
                "O que você fizer pela barra da linha do tempo, pelo teclado ou pelo botão direito vale para todos. Para ajustar a imagem, a velocidade ou o som, escolha só um."
            );
            ui.label(RichText::new(hint).color(muted()));
            if !self.is_empty() {
                ui.add_space(16.0);
                self.discord_section(ui);
            }
            return;
        }
        let Some((ti, i)) = self.single() else {
            ui.label(RichText::new(tr!("Clip", "Clip", "Clipe")).family(bold()).size(17.0).color(text()));
            ui.add_space(6.0);
            let hint = tr!(
                "Tocá un clip en la línea de tiempo para ajustar su imagen, su velocidad y su sonido.",
                "Click a clip on the timeline to adjust its picture, speed and sound.",
                "Clique em um clipe na linha do tempo para ajustar a imagem, a velocidade e o som."
            );
            ui.label(RichText::new(hint).color(muted()));
            if !self.is_empty() {
                ui.add_space(16.0);
                self.discord_section(ui);
            }
            ui.add_space(12.0);
            let text = format!("{} ({})", Act::Shortcuts.label(), shortcuts::short(&self.prefs.keys, Act::Shortcuts));
            if button(ui, &text, Kind::Ghost).clicked() {
                self.open_help(HelpTab::Guide);
            }
            return;
        };
        let p = self.tracks[ti].clips[i].clone();
        let video = self.selected_video();
        ui.add(egui::Label::new(RichText::new(library::pretty_name(&p.path)).family(bold()).size(17.0).color(text())).truncate())
            .on_hover_text(p.path.display().to_string());
        let mut meta = vec![if p.still() { format!("{} · {}", tr!("Imagen congelada", "Frozen frame", "Imagem congelada"), fmt_time(p.len)) } else { fmt_time(p.len) }];
        if let (Some(_), Some(pr)) = (video, self.loader.probe(&p.path)) {
            meta.push(format!("{}×{} · {:.0} fps · {}", pr.width, pr.height, pr.fps(), pr.codec()));
        }
        ui.label(RichText::new(meta.join("  ·  ")).size(12.5).color(muted()));
        ui.add_space(14.0);
        self.discord_section(ui);
        ui.add_space(16.0);

        if let Some((tv, iv)) = video {
            self.image_section(ui, self.tracks[tv].clips[iv].frame, &p.path);
            ui.add_space(18.0);
        }
        if p.still() {
            caption(ui, tr!("Duración", "Duration", "Duração"));
            let hint = tr!(
                "Arrastrá su borde en la línea de tiempo para que dure más o menos.",
                "Drag its edge on the timeline to make it longer or shorter.",
                "Arraste a borda na linha do tempo para durar mais ou menos."
            );
            ui.label(RichText::new(hint).size(13.0).color(muted()));
            return;
        }
        self.speed_section(ui, p.speed);
        ui.add_space(18.0);
        // Las piezas de cámara no tienen sonido propio: no hay volumen que ajustar.
        if self.tracks[ti].role != TrackRole::Camera {
            self.sound_section(ui, &p.path);
        }
        self.cam_section(ui);
    }

    /// Sección "Cámara" (si alguna pieza de video normal tiene su `.cam.mp4` al lado): prender y apagar
    /// (la pista de cámara, sin perder sus recortes), posición y tamaño de su caja.
    fn cam_section(&mut self, ui: &mut egui::Ui) {
        if !self.has_cam() {
            return;
        }
        ui.add_space(18.0);
        caption(ui, tr!("Cámara (segunda pantalla)", "Camera (second screen)", "Câmera (segunda tela)"));
        // La pista de cámara, a la vista y con alguna pieza.
        let on = self.cam_track().is_some_and(|ti| !self.tracks[ti].hidden && !self.tracks[ti].clips.is_empty());
        if !on {
            ui.label(
                RichText::new(tr!(
                    "Grabaste la segunda pantalla: podés mostrarla encima del video, en el tamaño y la esquina que quieras. Sus clips van en la pista de arriba de la línea de tiempo: movélos, recortalos o dividióslos para elegir dónde se ve.",
                    "You recorded the second screen: you can show it on top of the video, at the size and corner you want. Its clips go in the timeline's top track: move, trim or split them to choose where it shows.",
                    "Você gravou a segunda tela: pode mostrá-la sobre o vídeo, no tamanho e canto que quiser. Os clipes dela ficam na faixa de cima da linha do tempo: mova, corte ou divida-os para escolher onde aparece."
                ))
                .color(muted()),
            );
            ui.add_space(6.0);
            if button(ui, tr!("Mostrar la cámara", "Show camera", "Mostrar a câmera"), Kind::Secondary).clicked() {
                self.cam_enable();
            }
            ui.add_space(6.0);
            self.cam_resync_button(ui);
            return;
        }
        let Some(ov) = self.cam_of().cloned() else { return };
        ui.add_space(6.0);
        let canvas = self.canvas_shape();
        let centered = ov.is_centered(canvas);
        // Esquina (4 botones) y tamaño. Si estaba centrada, sigue centrada con la caja nueva.
        let corner_tip = [
            tr!("Arriba a la izquierda", "Top left", "Em cima à esquerda"),
            tr!("Arriba a la derecha", "Top right", "Em cima à direita"),
            tr!("Abajo a la derecha", "Bottom right", "Embaixo à direita"),
            tr!("Abajo a la izquierda", "Bottom left", "Embaixo à esquerda"),
        ];
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
            for k in 0..4u8 {
                let txt = ["↖", "↗", "↘", "↙"][k as usize];
                if button(ui, txt, if ov.corner % 4 == k { Kind::Primary } else { Kind::Secondary }).on_hover_text(corner_tip[k as usize]).clicked() {
                    self.set_cam(|o| {
                        o.corner = k;
                        if centered {
                            o.center(canvas);
                        }
                    });
                }
            }
            let opts: Vec<(u32, &str)> = Overlay::SIZES.iter().enumerate().map(|(k, (l, _))| (k as u32, *l)).collect();
            let mut picked = Overlay::SIZES.iter().position(|(_, v)| (*v - ov.size).abs() < 0.011).unwrap_or(1) as u32;
            if seg(ui, &mut picked, &opts) {
                let (_, v) = Overlay::SIZES[picked as usize];
                self.set_cam(|o| {
                    o.size = v;
                    if centered {
                        o.center(canvas);
                    }
                });
            }
        });
        // La caja corrida o escalada a mano: centrarla, volverla al tamaño base o recortar su imagen.
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
            if !centered
                && button(ui, tr!("Centrar", "Center", "Centralizar"), Kind::Ghost)
                    .on_hover_text(tr!("Llevar la cámara al centro del lienzo", "Bring the camera to the canvas center", "Levar a câmera ao centro da tela"))
                    .clicked()
            {
                self.set_cam(|o| o.center(canvas));
            }
            if ov.scale != [1.0, 1.0]
                && button(ui, tr!("Tamaño 1×", "Size 1×", "Tamanho 1×"), Kind::Ghost)
                    .on_hover_text(tr!("Volver al tamaño base de la cámara", "Back to the camera's base size", "Voltar ao tamanho base da câmera"))
                    .clicked()
            {
                self.set_cam(|o| o.scale = [1.0, 1.0]);
            }
            if icon_button(ui, Glyph::Crop, tr!("Recortar", "Crop", "Recortar"), Kind::Secondary, egui::Vec2::ZERO)
                .on_hover_text(tr!("Elegir qué parte de la cámara se ve", "Choose which part of the camera shows", "Escolher que parte da câmera aparece"))
                .clicked()
            {
                self.start_crop_cam();
            }
        });
        ui.add_space(6.0);
        // Si la cámara no se deja abrir o decodificar, avisarlo acá (el video principal sigue igual); si
        // anda pero quedó alineada sin el corrimiento anotado, avisar que la sincronización es aproximada.
        if let Some((_, msg)) = &self.cam_error {
            ui.label(RichText::new(msg.clone()).color(danger()));
            ui.add_space(6.0);
        }
        if let Some(msg) = &self.cam_warn {
            ui.label(RichText::new(msg.clone()).color(muted()));
            ui.add_space(6.0);
        }
        // Cuánto de la línea cubren las piezas de cámara.
        let visible = self
            .cam_track()
            .map(|ti| self.tracks[ti].clips.iter().map(|p| p.len).sum::<i64>())
            .unwrap_or(0);
        let total = self.total().max(1);
        let pct = (visible as f32 / total as f32 * 100.0).round() as u32;
        ui.label(
            RichText::new(trf!(
                "Se ve en el {pct} % del video: mové, recortá o dividí sus clips en la pista de arriba para elegir dónde.",
                "It shows during {pct}% of the video: move, trim or split its clips in the top track to choose where.",
                "Aparece em {pct}% do vídeo: mova, corte ou divida os clipes dela na faixa de cima para escolher onde."
            ))
            .color(muted()),
        );
        ui.add_space(6.0);
        if pct < 100 && button(ui, tr!("Mostrarla en todo el video", "Show it for the whole video", "Mostrá-la em todo o vídeo"), Kind::Secondary).clicked() {
            let total = self.total();
            self.cam_show(0, total, true);
        }
        ui.add_space(6.0);
        self.cam_resync_button(ui);
        ui.add_space(6.0);
        if button(ui, tr!("Ocultar la cámara", "Hide camera", "Esconder a câmera"), Kind::Ghost)
            .on_hover_text(tr!(
                "Esconde la pista de la cámara; sus recortes quedan. Se vuelve a mostrar con su botón del ojo o con «Mostrar la cámara».",
                "Hides the camera track; its trims stay. Show it again with its eye button or “Show camera”.",
                "Esconde a faixa da câmera; seus cortes ficam. Mostre de novo com o botão do olho ou «Mostrar a câmera»."
            ))
            .clicked()
        {
            self.clear_cam();
        }
        ui.add_space(6.0);
        if button(ui, tr!("Quitar la cámara", "Remove camera", "Remover a câmera"), Kind::Ghost)
            .on_hover_text(tr!(
                "Saca la pista de la cámara con sus piezas y se deshace de una: para volver a mostrarla, «Mostrar la cámara» la reconstruye desde el video principal.",
                "Removes the camera track with its pieces and undoes in one step: “Show camera” rebuilds it from the main video.",
                "Remove a faixa da câmera com seus clipes e desfaz de uma vez: «Mostrar a câmera» a reconstrói a partir do vídeo principal."
            ))
            .clicked()
        {
            self.cam_remove();
        }
    }

    /// El botón de «Resincronizar con el video principal»: re-alinea las piezas de cámara con los
    /// principales que tienen su `.cam.mp4` (acción explícita; si no había nada que alinear, lo dice).
    fn cam_resync_button(&mut self, ui: &mut egui::Ui) {
        if button(
            ui,
            tr!("Resincronizar con el video principal", "Re-sync with the main video", "Ressincronizar com o vídeo principal"),
            Kind::Ghost,
        )
        .on_hover_text(tr!(
            "Vuelve a alinear las piezas de la cámara con las piezas de video que tienen su segunda pantalla: mismos tramos y el corrimiento que anotó la grabadora.",
            "Re-aligns the camera pieces with the video pieces that have their second screen: same spans and the offset the recorder noted.",
            "Realinha os clipes da câmera com os clipes de vídeo que têm a segunda tela: mesmos trechos e o deslocamento anotado pela gravadora."
        ))
        .clicked()
        {
            self.cam_resync_action();
        }
    }

    fn image_section(&mut self, ui: &mut egui::Ui, frame: Frame, path: &std::path::Path) {
        caption(ui, tr!("Imagen", "Picture", "Imagem"));
        let gap = 8.0_f32;
        let cell = ((ui.available_width() - 2.0 * gap) / 3.0).floor().max(34.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            let size = egui::vec2(cell, CONTROL_HEIGHT);
            if crate::ui::widgets::glass_button(ui, Some(Glyph::Rotate), "", Kind::Secondary, size)
                .on_hover_text(tr!("Girar un cuarto de vuelta a la derecha", "Rotate a quarter turn to the right", "Girar um quarto de volta para a direita"))
                .clicked()
            {
                self.edit_frame(|f| f.turns = (f.turns + 1) % 4);
            }
            if crate::ui::widgets::glass_button(ui, Some(Glyph::Flip), "", Kind::Secondary, size)
                .on_hover_text(tr!("Dar vuelta de izquierda a derecha", "Flip left to right", "Inverter da esquerda para a direita"))
                .clicked()
            {
                self.edit_frame(|f| f.flip = !f.flip);
            }
            if crate::ui::widgets::glass_button(ui, Some(Glyph::Crop), "", Kind::Secondary, size)
                .on_hover_text(tr!("Elegir qué parte de la imagen se ve", "Choose which part of the picture shows", "Escolher que parte da imagem aparece"))
                .clicked()
            {
                self.start_crop();
            }
        });
        // Entera, llenando o estirada solo cambia algo si la imagen no tiene la forma del lienzo.
        let canvas = self.canvas_shape();
        let shape = self.loader.probe(path).map(|p| frame.view_size((p.width as f32, p.height as f32)));
        if shape.is_some_and(|(w, h)| (w / h - canvas.0 / canvas.1).abs() > 0.01) {
            ui.add_space(8.0);
            let mut sizing = frame.sizing;
            let opts = [
                (Sizing::Whole, tr!("Entera", "Fit", "Inteira")),
                (Sizing::Fill, tr!("Llenar", "Fill", "Preencher")),
                (Sizing::Stretch, tr!("Estirar", "Stretch", "Esticar")),
            ];
            if seg(ui, &mut sizing, &opts) {
                self.edit_frame(|f| f.sizing = sizing);
            }
        }
        // Posición y tamaño en el lienzo: los mismos datos que ajustan los arrastres en la vista previa.
        let id = self.selected_video().map(|(ti, i)| self.tracks[ti].clips[i].id);
        let mut f = frame;
        let mut touched = false;
        caption(ui, tr!("Posición y tamaño", "Position & size", "Posição e tamanho"));
        let (cw, ch) = self.canvas_shape();
        ui.push_id(("frame_size", id.unwrap_or(0)), |ui| {
            let mut ox = (f.safe_offset()[0] * cw) as f64;
            let mut oy = (f.safe_offset()[1] * ch) as f64;
            let inner_w = ui.available_width();
            // En el panel más angosto no entran dos campos por fila: uno debajo del otro.
            let cell_w = if inner_w < PAIR_MIN_W { inner_w } else { ((inner_w - 8.0) * 0.5).floor() };
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
                if let Some(r) = drag_field(ui, "X", &mut ox, 1.0, None, " px", cell_w) {
                    if starts_edit(ui, &r) {
                        self.push_undo();
                    }
                    if r.changed() && ox.is_finite() {
                        // En f32 los píxeles de más no representan nada: no se aplica.
                        let x = (ox as f32) / cw;
                        if x.is_finite() {
                            f.offset[0] = x;
                            touched = true;
                        }
                    }
                }
                if let Some(r) = drag_field(ui, "Y", &mut oy, 1.0, None, " px", cell_w) {
                    if starts_edit(ui, &r) {
                        self.push_undo();
                    }
                    if r.changed() && oy.is_finite() {
                        let y = (oy as f32) / ch;
                        if y.is_finite() {
                            f.offset[1] = y;
                            touched = true;
                        }
                    }
                }
            });
            ui.add_space(6.0);
            let mut pw = (f.safe_scale()[0] * 100.0) as f64;
            let mut ph = (f.safe_scale()[1] * 100.0) as f64;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
                if let Some(r) = drag_field(ui, tr!("Ancho", "Width", "Largura"), &mut pw, 1.0, Some((SCALE_MIN as f64 * 100.0, SCALE_MAX as f64 * 100.0)), " %", cell_w) {
                    if starts_edit(ui, &r) {
                        self.push_undo();
                    }
                    if r.changed() && pw.is_finite() {
                        f.scale[0] = ((pw as f32) / 100.0).clamp(SCALE_MIN, SCALE_MAX);
                        touched = true;
                    }
                }
                if let Some(r) = drag_field(ui, tr!("Alto", "Height", "Altura"), &mut ph, 1.0, Some((SCALE_MIN as f64 * 100.0, SCALE_MAX as f64 * 100.0)), " %", cell_w) {
                    if starts_edit(ui, &r) {
                        self.push_undo();
                    }
                    if r.changed() && ph.is_finite() {
                        f.scale[1] = ((ph as f32) / 100.0).clamp(SCALE_MIN, SCALE_MAX);
                        touched = true;
                    }
                }
            });
        });
        if touched {
            if let Some(id) = id {
                self.set_frame(id, f);
            }
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
            if f.offset != [0.0, 0.0]
                && button(ui, tr!("Centrar", "Center", "Centralizar"), Kind::Ghost)
                    .on_hover_text(tr!("Volver al centro del lienzo", "Back to the canvas center", "Voltar ao centro da tela"))
                    .clicked()
            {
                self.edit_frame(|fl| fl.offset = [0.0, 0.0]);
            }
            if f.scale != [1.0, 1.0]
                && button(ui, tr!("Tamaño 1×", "Size 1×", "Tamanho 1×"), Kind::Ghost)
                    .on_hover_text(tr!("Volver al tamaño original", "Back to the original size", "Voltar ao tamanho original"))
                    .clicked()
            {
                self.edit_frame(|fl| fl.scale = [1.0, 1.0]);
            }
        });
        if frame != Frame::default() {
            ui.add_space(4.0);
            if button(ui, tr!("Restablecer imagen", "Reset picture", "Restaurar imagem"), Kind::Ghost).clicked() {
                self.edit_frame(|f| *f = Frame::default());
            }
        }
    }

    fn discord_section(&mut self, ui: &mut egui::Ui) {
        caption(ui, tr!("Discord", "Discord", "Discord"));
        let scope = if self.single().is_some() {
            tr!("Peso del clip elegido al copiar", "Selected clip size when copying", "Tamanho do clipe escolhido ao copiar")
        } else {
            tr!("Peso de la línea al copiar", "Timeline size when copying", "Tamanho da linha ao copiar")
        };
        ui.label(RichText::new(scope).size(12.0).color(muted()));
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let sel = format!("{} MB", self.discord_copy_limit_mb);
            egui::ComboBox::from_id_salt("discord_copy_limit_props")
                .selected_text(sel)
                .width(88.0)
                .show_ui(ui, |ui| {
                    for mb in crate::discord::DISCORD_LIMITS_MB {
                        if ui.selectable_label(self.discord_copy_limit_mb == mb, format!("{mb} MB")).clicked() {
                            self.discord_copy_limit_mb = mb;
                        }
                    }
                });
        });
        ui.add_space(6.0);
        let cap = self.discord_copy_cap_bytes();
        let limit_mb = self.discord_copy_limit_mb;
        let estimate = self.discord_estimate_cached();
        if let Some((plan, exact)) = &estimate {
            let est = if *exact {
                fmt_bytes(plan.bytes)
            } else {
                format!("~{}", fmt_bytes(plan.bytes))
            };
            ui.label(RichText::new(est).family(bold()).size(15.0).color(text()));
            if !exact {
                ui.label(
                    RichText::new(tr!(
                        "Estimado: puede variar con la exportación real.",
                        "Estimate: actual export may differ.",
                        "Estimativa: a exportação real pode variar."
                    ))
                    .size(11.0)
                    .color(muted()),
                );
            }
            let fits = plan.bytes as u64 <= cap;
            let badge_text = if fits {
                trf!(
                    "Entra en Discord ({} MB)",
                    "Fits Discord ({} MB)",
                    "Cabe no Discord ({} MB)",
                    limit_mb
                )
            } else {
                trf!(
                    "No entra: se puede exportar «Por tamaño» al copiar",
                    "Doesn't fit: “By size” export when copying",
                    "Não cabe: exportação “Por tamanho” ao copiar"
                )
            };
            badge(ui, &badge_text, if fits { crate::ui::theme::tokens().success } else { danger() });
            if plan.low_quality {
                ui.label(
                    RichText::new(trf!(
                        "Puede quedar muy comprimido para {limit_mb} MB.",
                        "May end up very compressed for {limit_mb} MB.",
                        "Pode ficar muito comprimido para {limit_mb} MB."
                    ))
                    .size(12.5)
                    .color(warn()),
                );
            }
            if plan.size_wont_fit {
                ui.label(
                    RichText::new(tr!(
                        "Ni bajando a 480p y 30 fps este video entra en ese tamaño. Podés exportar igual, pero puede quedar más grande que el tope.",
                        "Even at 480p and 30 fps this video does not fit that size. You can still export, but it may end up larger than the limit.",
                        "Nem em 480p e 30 fps este vídeo cabe nesse tamanho. Você ainda pode exportar, mas pode ficar maior que o limite."
                    ))
                    .size(12.5)
                    .color(danger()),
                );
            }
        } else {
            ui.label(
                RichText::new(tr!(
                    "Agregá un clip de video a la línea de tiempo.",
                    "Add a video clip to the timeline.",
                    "Adicione um clipe de vídeo à linha do tempo."
                ))
                .size(12.0)
                .color(muted()),
            );
        }
        ui.add_space(8.0);
        let busy = self.job.is_some();
        let can_discord = estimate.is_some() && !busy;
        ui.add_enabled_ui(can_discord, |ui| {
            if wide_button(ui, tr!("Copiar para Discord", "Copy for Discord", "Copiar para o Discord"), Kind::Accent, 0.0).clicked() {
                self.copy_for_discord_inspector();
            }
        });
        if busy {
            ui.label(
                RichText::new(tr!(
                    "Hay una exportación en curso…",
                    "An export is in progress…",
                    "Há uma exportação em andamento…"
                ))
                .size(12.0)
                .color(muted()),
            );
        }
        ui.add_space(6.0);
        let export_ok = !self.is_empty() && !busy;
        ui.add_enabled_ui(export_ok, |ui| {
            if wide_button(ui, tr!("Exportar video", "Export video", "Exportar vídeo"), Kind::Secondary, 0.0).clicked() {
                self.export();
            }
        });
    }

    fn speed_section(&mut self, ui: &mut egui::Ui, speed: f64) {
        caption(ui, tr!("Velocidad", "Speed", "Velocidade"));
        let pick = (speed * 100.0).round() as u32;
        let gap = 6.0;
        let cols = if ui.available_width() < PAIR_MIN_W { 3 } else { 4 };
        let cell = ((ui.available_width() - gap * (cols - 1) as f32) / cols as f32).floor().max(44.0);
        for (row_i, chunk) in SPEEDS.chunks(cols).enumerate() {
            if row_i > 0 {
                ui.add_space(gap);
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for &s in chunk {
                    let v = (s * 100.0).round() as u32;
                    let kind = if pick == v { Kind::Selected } else { Kind::Secondary };
                    if button_sized(ui, &fmt_speed(s), kind, egui::vec2(cell, CONTROL_HEIGHT)).clicked() {
                        self.push_undo();
                        self.set_speed(s);
                    }
                }
            });
        }
        ui.add_space(8.0);
        let mut s = speed;
        // Con el ancho de fábrica, el deslizador y su número no entraban en el panel angosto y lo ensanchaban.
        ui.spacing_mut().slider_width = (ui.available_width() - 80.0).clamp(60.0, 240.0);
        ui.visuals_mut().selection.bg_fill = accent();
        let r = ui.add(egui::Slider::new(&mut s, SPEED_MIN..=SPEED_MAX).logarithmic(true).custom_formatter(|v, _| fmt_speed(v)).custom_parser(|t| t.trim_end_matches('×').trim().replace(',', ".").parse().ok()));
        if starts_edit(ui, &r) {
            self.push_undo();
        }
        if r.changed() {
            self.set_speed(s);
        }
    }

    fn sound_section(&mut self, ui: &mut egui::Ui, path: &std::path::Path) {
        caption(ui, tr!("Sonido", "Sound", "Som"));
        let Some((ta, ia)) = self.selected_audio() else {
            let why = if self.has_audio(path) {
                tr!("Está separado: lo encontrás en una pista de audio.", "It's unlinked: you'll find it on an audio track.", "Está separado: você o encontra em uma faixa de áudio.")
            } else {
                tr!("Este clip no tiene sonido.", "This clip has no sound.", "Este clipe não tem som.")
            };
            ui.label(RichText::new(why).size(13.0).color(muted()));
            return;
        };
        let p = &self.tracks[ta].clips[ia];
        let (mut on, mut vol) = (!p.muted, (p.gain * 100.0).round() as u32);
        let mut changed = false;
        ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), CONTROL_HEIGHT), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let key = shortcuts::short(&self.prefs.keys, Act::MuteClip);
            let tip = if on { tr!("Silenciar", "Mute", "Silenciar") } else { tr!("Activar el sonido", "Unmute", "Ativar o som") };
            changed |= toggle(ui, &mut on).on_hover_text(format!("{tip} ({key})")).changed();
            let state = if on { tr!("Con sonido", "Sound on", "Com som") } else { tr!("Silenciado", "Muted", "Silenciado") };
            ui.label(RichText::new(state).color(if on { text() } else { muted() }));
        });
        let mut start = changed;
        ui.add_enabled_ui(on, |ui| {
            let r = crate::ui::widgets::glass_slider(ui, &mut vol, 0..=200, " %");
            changed |= r.changed();
            start |= starts_edit(ui, &r);
        });
        if changed {
            if start {
                self.push_undo();
            }
            let c = &mut self.tracks[ta].clips[ia];
            c.muted = !on;
            c.gain = vol as f32 / 100.0;
        }
    }

    /// La estimación de «Copiar para Discord» que muestra el panel, recordada mientras no cambie nada de lo que
    /// depende. Calcularla consulta el tamaño en disco de las piezas (ver `export_plan_for`): en un HDD son
    /// decenas de ms y el panel la pide en cada cuadro.
    /// La firma incluye `scan_gen` y los metadatos ya cargados: un cambio en la carpeta vigilada que pide
    /// escaneo la invalida. Un archivo que cambie de tamaño en una carpeta importada fuera del vigilante se
    /// refleja recién en el próximo cambio de estado o `request_scan` (edición, selección, refresco).
    fn discord_estimate_cached(&mut self) -> Option<(ExportPlan, bool)> {
        let sig = self.discord_estimate_sig();
        if let Some((s, est)) = &self.discord_est_cache {
            if *s == sig {
                return est.as_ref().map(|(p, exact)| (clone_plan(p), *exact));
            }
        }
        let est = self.discord_copy_estimate();
        let copy = est.as_ref().map(|(p, exact)| (clone_plan(p), *exact));
        self.discord_est_cache = Some((sig, copy));
        est
    }

    /// Firma de todo lo que puede cambiar la estimación: el límite y las opciones de exportación, lo elegido,
    /// la línea (piezas, proporción, cámara), los metadatos ya cargados de los archivos y los avisos de la
    /// biblioteca (si cambia un archivo en la carpeta de clips, se vuelve a calcular el tamaño).
    fn discord_estimate_sig(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.discord_copy_limit_mb.hash(&mut h);
        self.prefs.export_height.hash(&mut h);
        self.prefs.export_fps.hash(&mut h);
        self.prefs.export_size_mb.hash(&mut h);
        self.selected.hash(&mut h);
        self.ratio.hash(&mut h);
        self.scan_gen.hash(&mut h);
        if let Some(o) = &self.cam {
            let bits = |v: f32| v.to_bits();
            o.corner.hash(&mut h);
            bits(o.size).hash(&mut h);
            bits(o.offset[0]).hash(&mut h);
            bits(o.offset[1]).hash(&mut h);
            bits(o.scale[0]).hash(&mut h);
            bits(o.scale[1]).hash(&mut h);
            o.crop.map(bits).hash(&mut h);
            o.visible.len().hash(&mut h);
        }
        let info = self.loader.info.lock().unwrap();
        for t in &self.tracks {
            t.id.hash(&mut h);
            (t.kind as u8).hash(&mut h);
            (t.role as u8).hash(&mut h);
            t.hidden.hash(&mut h);
            t.muted.hash(&mut h);
            for p in &t.clips {
                p.id.hash(&mut h);
                p.path.hash(&mut h);
                (p.start, p.len, p.src_in, p.fade_in, p.fade_out, p.link).hash(&mut h);
                p.speed.to_bits().hash(&mut h);
                p.gain.to_bits().hash(&mut h);
                (p.muted, p.curves.0 as u8, p.curves.1 as u8, p.frame.turns, p.frame.flip, p.frame.sizing as u8).hash(&mut h);
                p.frame.crop.map(f32::to_bits).hash(&mut h);
                p.frame.offset.map(f32::to_bits).hash(&mut h);
                p.frame.scale.map(f32::to_bits).hash(&mut h);
                // Los metadatos que usa el plan (formato, duración, fotogramas clave) pueden llegar del hilo de
                // fondo después del primer cálculo: entran en la firma para volver a calcular cuando llegan.
                if let Some(i) = info.get(&p.path) {
                    match &i.probe {
                        Some(pr) => {
                            pr.duration.hash(&mut h);
                            (pr.width, pr.height, pr.frame_rate, pr.audio.is_some()).hash(&mut h);
                            pr.seq.hash(&mut h);
                            (pr.subtype.data1, pr.subtype.data2, pr.subtype.data3, pr.subtype.data4).hash(&mut h);
                        }
                        None => false.hash(&mut h),
                    }
                    match &i.keyframes {
                        Some(k) => {
                            true.hash(&mut h);
                            (k.len(), k.first(), k.last()).hash(&mut h);
                        }
                        None => false.hash(&mut h),
                    }
                }
            }
        }
        h.finish()
    }

    /// Forma del lienzo (ancho, alto): la proporción elegida o la del primer clip.
    pub(super) fn canvas_shape(&self) -> (f32, f32) {
        let first = self.edit().first_video().and_then(|c| self.loader.probe(&c.path)).map_or((1920, 1080), |p| (p.width, p.height));
        let (w, h) = media::canvas_size(first, self.ratio, 0);
        (w as f32, h as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::media::{Curve, Probe};
    use crate::editor::timeline::{Piece, Track, TrackKind};

    fn same_plan(a: &ExportPlan, b: &ExportPlan) -> bool {
        a.width == b.width
            && a.height == b.height
            && a.fps == b.fps
            && a.bitrate == b.bitrate
            && a.constant == b.constant
            && a.copy == b.copy
            && a.bytes == b.bytes
            && a.seconds == b.seconds
            && a.original == b.original
            && a.low_quality == b.low_quality
            && a.size_wont_fit == b.size_wont_fit
    }

    #[test]
    fn cached_discord_estimate_matches_direct_and_follows_changes() {
        let dir = std::env::temp_dir().join(format!("clippy-est-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("clip.mp4");
        // 21 MiB: no entra en el tope de 20 MiB de Discord, sí en el de 50 MiB.
        std::fs::File::create(&path).unwrap().set_len(21 * 1024 * 1024).unwrap();
        let len = 50_000_000i64;
        let mut app = EditorApp::new(eframe::egui::Context::default(), None);
        #[cfg(feature = "devtools")]
        app.wait_scan();
        app.tracks = vec![Track::new(1, TrackKind::Video), Track::new(2, TrackKind::Audio)];
        let base = Piece {
            id: 10,
            path: path.clone(),
            start: 0,
            len,
            src_in: 0,
            speed: 1.0,
            gain: 1.0,
            muted: false,
            link: 1,
            fade_in: 0,
            fade_out: 0,
            curves: (Curve::Even, Curve::Even),
            frame: Frame::default(),
        };
        app.tracks[0].clips.push(base.clone());
        app.tracks[1].clips.push(Piece { id: 11, ..base });
        app.selected.insert(10);
        app.loader.info.lock().unwrap().entry(path.clone()).or_default().probe = Some(Probe {
            duration: len,
            width: 1920,
            height: 1080,
            frame_rate: (60, 1),
            subtype: windows::core::GUID::zeroed(),
            seq: Vec::new(),
            audio: Some((windows::core::GUID::zeroed(), 48000, 2)),
        });
        let check = |app: &mut EditorApp| -> (ExportPlan, bool) {
            let direct = app.discord_copy_estimate();
            let cached = app.discord_estimate_cached();
            match (direct, cached) {
                (Some((a, ea)), Some((b, eb))) => {
                    assert_eq!(ea, eb, "mismo veredicto");
                    assert!(same_plan(&a, &b), "la caché dio distinto que el cálculo directo");
                    (b, eb)
                }
                (None, None) => panic!("sin estimación en el caso de prueba"),
                (a, b) => panic!("la caché dio distinto que el cálculo directo: {} vs {}", a.is_some(), b.is_some()),
            }
        };

        // Con 20 MiB el archivo de 21 MiB no entra y se estima «Por tamaño» (renderizado).
        app.discord_copy_limit_mb = 20;
        let (p20, e20) = check(&mut app);
        assert!(!e20);
        assert_eq!(p20.copy, Some(false));
        // Con 50 MiB entra intacto y se copia tal cual.
        app.discord_copy_limit_mb = 50;
        let (p50, e50) = check(&mut app);
        assert!(e50);
        assert_eq!(p50.copy, Some(true));
        assert_eq!(p50.bytes as u64, 21 * 1024 * 1024);
        assert!(!same_plan(&p20, &p50), "cambiar el límite tiene que cambiar el plan");
        // Sin cambios, la caché sirve el mismo plan y no cambia la firma.
        let sig = app.discord_est_cache.as_ref().unwrap().0;
        let (p50b, _) = check(&mut app);
        assert_eq!(sig, app.discord_est_cache.as_ref().unwrap().0);
        assert!(same_plan(&p50, &p50b));

        // Cambiar la selección (uno solo → toda la línea) recalcula y da otro plan.
        app.selected.clear();
        let (pm, _) = check(&mut app);
        assert_eq!(pm.copy, None, "sin fotogramas clave todavía no se sabe si se copia");
        assert!(!same_plan(&p50, &pm), "cambiar la selección tiene que cambiar el plan");

        // Cambiar la proporción del lienzo cambia el tamaño/bitrate estimado.
        app.ratio = Some((9, 16));
        let (pr, _) = check(&mut app);
        assert!(!same_plan(&pm, &pr), "cambiar la proporción tiene que cambiar el plan");
        app.ratio = None;

        // Llegan los fotogramas clave del fondo: el plan pasa de «no se sabe» a copiar.
        app.loader.info.lock().unwrap().entry(path).or_default().keyframes = Some(vec![0]);
        let (pk, _) = check(&mut app);
        assert_eq!(pk.copy, Some(true));
        assert!(!same_plan(&pm, &pk), "la llegada de keyframes tiene que cambiar el plan");

        // Un aviso de escaneo (p. ej. del vigilante) cambia la firma: se vuelve a calcular.
        let sig = app.discord_est_cache.as_ref().unwrap().0;
        app.scan_gen += 1;
        let (ps, _) = check(&mut app);
        assert_ne!(sig, app.discord_est_cache.as_ref().unwrap().0);
        assert!(same_plan(&pk, &ps));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
