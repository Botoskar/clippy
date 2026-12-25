//! Barra de arriba y línea de tiempo: herramientas, pistas, marcadores y el clic derecho sobre un clip.

use std::collections::BTreeSet;
use std::sync::atomic::Ordering;
use std::time::Duration;

use eframe::egui::{self, Align, FontId, Layout, Pos2, Rangef, Rect, RichText, Sense, Vec2};

use crate::i18n::{tr, trf};
use crate::ui_kit::theme::*;
use crate::ui_kit::window::open_folder;
use super::shortcuts::Act;
use super::shortcuts;
use super::timeline::{Faded, TrackKind, Trimmed};
use super::{EditorApp, HelpTab};

pub(super) const PAD: f32 = 16.0;

/// Barra de arriba: ancho de la barra de progreso de la exportación y lo mínimo que tiene que quedar para leer el
/// aviso al lado de sus botones.
const PROGRESS_W: f32 = 240.0;
const MESSAGE_MIN_W: f32 = 120.0;

/// Columna de la izquierda, con el nombre y los botones de cada pista.
pub(super) const GUTTER: f32 = 108.0;

pub(super) const RULER_H: f32 = 26.0;

pub(super) const LANE_GAP: f32 = 6.0;
/// Lo menos que mide una pista para que su nombre y su botón (ojo o parlante) no toquen los de la de al lado, y lo
/// menos para que no se encimen (más bajas, en una ventana muy baja con muchas pistas, no se dibujan).
pub(super) const LANE_FIT: f32 = ICON_TOGGLE - LANE_GAP;
pub(super) const LANE_TIGHT: f32 = 10.0;
/// Alto de la barra de herramientas de la línea de tiempo y aire hasta las pistas.
const TOOLBAR_H: f32 = 40.0;
const TOOLBAR_GAP: f32 = 6.0;
/// Botón de reproducir de la barra y espacio hasta el tiempo.
const PLAY: f32 = 36.0;
const PLAY_GAP: f32 = 12.0;
/// Alto mínimo de una pista al arrastrar el borde entre las de video y las de audio.
pub(super) const LANE_MIN: f32 = 32.0;

/// Lugar debajo de las pistas para la barra de desplazamiento.
pub(super) const SCROLLBAR_H: f32 = 12.0;

/// Agarradera de un borde de clip, hacia adentro (en un clip corto, un tercio de su ancho).
pub(super) const GRIP: f32 = 8.0;
/// Margen extra hacia afuera, donde el borde no toca otro clip.
pub(super) const GRIP_OUT: f32 = 7.0;
/// Cuadradito de cada esquina de arriba de un clip (los fundidos): su lado y a cuánto del borde está su centro.
pub(super) const CORNER: f32 = 7.0;
pub(super) const CORNER_IN: f32 = 4.0;
/// Lado de la zona que agarra una esquina, centrada en su cuadradito.
pub(super) const FADE_GRIP: f32 = 16.0;
/// Una esquina toca a la vecina si está a menos de esto en pantalla (un hueco que no se ve).
pub(super) const NEAR: f32 = 4.0;
/// Con el imán, un borde o una esquina que se arrastra se engancha a otro a menos de esto.
pub(super) const SNAP: f32 = 8.0;
/// Arrastrando a menos de esto de un costado de la vista, la línea se desplaza sola (hasta AUTO_SCROLL px/s).
pub(super) const EDGE: f32 = 48.0;
pub(super) const AUTO_SCROLL: f32 = 900.0;
/// Zoom de la línea de tiempo: 1 = entra entera.
pub(super) const ZOOM_MAX: f32 = 40.0;
/// Mientras se arrastra, el video busca el cuadro como mucho cada tanto (buscar es caro).
pub(super) const SEEK_EVERY: Duration = Duration::from_millis(40);

#[derive(Clone)]
pub(super) enum Drag {
    None,
    Scrub,
    /// Un recuadro desde un lugar vacío de las pistas: elige toda pieza que toque. `from`: dónde empezó (x medida
    /// desde el inicio de la línea, como `press_x`, así sigue en su lugar si la línea se desplaza; y en pantalla).
    /// `keep`: lo elegido antes, que queda (con Ctrl o Shift se suma a eso; si no, está vacío).
    Select { from: Pos2, keep: BTreeSet<u64> },
    /// Un borde (`left`: el izquierdo) de una pieza y su pareja. `press_x` se mide desde el inicio de la línea (no
    /// de la pantalla) y `pps` queda fijo mientras dura: así el borde sigue al mouse aunque la línea se desplace o
    /// cambie de largo.
    /// `from`: dónde estaba el borde; `snaps`: dónde se puede enganchar (vacío sin el imán).
    Trim { parts: Vec<Trimmed>, left: bool, press_x: f32, pps: f32, from: i64, snaps: Vec<i64> },
    /// Una esquina de arriba (`out`: la derecha) de una pieza y su pareja: el fundido de ese lado.
    Fade { parts: Vec<Faded>, out: bool, press_x: f32, pps: f32, from: i64, snaps: Vec<i64> },
    Move { id: u64, grab_dx: f32 },
    /// Un marcador (lugar en la lista) y cómo estaban todos al empezar.
    Marker { k: usize, before: Vec<i64> },
}

/// Lo que se tocó con el clic derecho en la línea de tiempo (queda mientras el menú está abierto).
#[derive(Clone, Default)]
pub(super) enum Menu {
    #[default]
    None,
    /// Un clip y, si se tocó sobre un fundido, cuáles (pieza y si es el de salida).
    Clip { fades: Vec<(u64, bool)> },
    /// Un marcador.
    Marker(usize),
    /// La regla, en ese momento.
    Ruler(i64),
}

/// Medio ancho de un marcador en la regla (también lo que se puede errar al tocarlo).
pub(super) const MARKER_W: f32 = 6.0;

/// Radio de las esquinas de una pieza: el fondo, las miniaturas, la forma de onda y el borde.
pub(super) const PIECE_R: f32 = 6.0;
/// Cada pieza se dibuja esto más adentro de cada lado, así entre dos seguidas se ve el fondo de la pista. Es solo
/// dibujo: los tiempos, los recortes, los enganches y el cabezal siguen en los bordes de verdad.
pub(super) const CUT: f32 = 2.0;

/// Alto de cada pista de video y de cada pista de audio cuando todas, regla incluida, miden `h`. `split` es la
/// parte del alto que usan las de video si también hay de audio (la elige el usuario arrastrando el borde).
pub(super) fn lanes(h: f32, split: f32, nv: usize, na: usize) -> (f32, f32) {
    let avail = (h - RULER_H - (nv + na) as f32 * LANE_GAP).max(0.0);
    let (fv, fa) = (nv.max(1) as f32, na as f32);
    if na == 0 {
        return (avail / fv, 0.0);
    }
    let min = LANE_MIN.min(avail / (fv + fa));
    let video = (avail * split).clamp(min * fv, avail - min * fa);
    (video / fv, (avail - video) / fa)
}

/// Regla: "0:12" en los segundos enteros y "0:12.5" en los medios.
pub(super) fn fmt_ruler(s: f32) -> String {
    let ds = (s * 10.0).round() as u64; // décimas
    if ds.is_multiple_of(10) {
        fmt_clock(ds / 10)
    } else {
        format!("{}.{}", fmt_clock(ds / 10), ds % 10)
    }
}

/// Largo de un clip: "12.5 s" hasta el minuto (al recortar importa la décima) y "1:05" desde ahí.
pub(super) fn fmt_len(t: i64) -> String {
    if t < 600_000_000 {
        format!("{:.1} s", t as f64 / 1e7)
    } else {
        fmt_clock(((t + 5_000_000) / 10_000_000) as u64)
    }
}

impl EditorApp {
    pub(super) fn top_bar(&mut self, ui: &mut egui::Ui) {
        // El aviso ("Listo: …", un error) aparece con un fundido corto; al irse, se va de una.
        let shown = self.job.is_none() && self.message.is_some();
        let fade = ui.ctx().animate_bool_with_time_and_easing(egui::Id::new("message"), shown, if shown { T_FADE } else { 0.0 }, ease_out);
        ui.horizontal_centered(|ui| {
            app_mark(ui, 26.0);
            ui.label(RichText::new("Clippy").family(bold()).size(18.0).color(TEXT));
            ui.label(RichText::new("Editor").size(18.0).color(MUTED));
            ui.add_space(24.0);
            ui.add_enabled_ui(!self.undo.is_empty(), |ui| {
                let tip = format!("{} ({})", tr!("Deshacer", "Undo", "Desfazer"), shortcuts::short(&self.prefs.keys, Act::Undo));
                if icon_only_button(ui, Glyph::Undo, Kind::Ghost, &tip).clicked() {
                    self.undo();
                }
            });
            ui.add_enabled_ui(!self.redo.is_empty(), |ui| {
                let tip = format!("{} ({})", tr!("Rehacer", "Redo", "Refazer"), shortcuts::short(&self.prefs.keys, Act::Redo));
                if icon_only_button(ui, Glyph::Redo, Kind::Ghost, &tip).clicked() {
                    self.redo();
                }
            });
            ui.add_space(8.0);
            ui.add_enabled_ui(!self.is_blank(), |ui| {
                let tip = format!(
                    "{} ({})",
                    tr!("Vaciar la línea de tiempo para empezar otra (se puede deshacer)", "Clear the timeline to start another one (can be undone)", "Esvaziar a linha do tempo para começar outra (dá para desfazer)"),
                    shortcuts::short(&self.prefs.keys, Act::NewEdit)
                );
                if button(ui, tr!("Nueva edición", "New edit", "Nova edição"), Kind::Ghost).on_hover_text(tip).clicked() {
                    self.new_edit();
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let tip = format!("{} ({})", tr!("Atajos y ayuda", "Shortcuts and help", "Atalhos e ajuda"), shortcuts::short(&self.prefs.keys, Act::Shortcuts));
                if gear_button(ui).on_hover_text(tip).clicked() {
                    self.open_help(HelpTab::Keys);
                }
                ui.add_space(6.0);
                if let Some(job) = &self.job {
                    let p = job.progress.get();
                    if button(ui, tr!("Cancelar", "Cancel", "Cancelar"), Kind::Secondary).clicked() {
                        job.progress.cancel.store(true, Ordering::Relaxed);
                    }
                    ui.add(
                        egui::ProgressBar::new(p)
                            .desired_width(PROGRESS_W.min(ui.available_width()))
                            .desired_height(32.0)
                            .rounding(6.0)
                            .text(RichText::new(trf!("Exportando… {:.0}%", "Exporting… {:.0}%", "Exportando… {:.0}%", p * 100.0)).color(BLACK)),
                    );
                } else {
                    let enabled = !self.is_empty();
                    let r = ui.add_enabled_ui(enabled, |ui| icon_button(ui, Glyph::Export, tr!("Exportar video", "Export video", "Exportar vídeo"), Kind::Primary, egui::vec2(164.0, 36.0))).inner;
                    if r.clicked() {
                        self.export();
                    }
                    if !enabled {
                        r.on_disabled_hover_text(tr!("Agregá al menos un clip a la línea de tiempo", "Add at least one clip to the timeline", "Adicione pelo menos um clipe à linha do tempo"));
                    }
                    if let Some((ok, msg, out)) = self.message.clone() {
                        ui.add_space(8.0);
                        ui.scope(|ui| {
                            ui.multiply_opacity(fade);
                            let (folder, watch, copy) = (tr!("Abrir carpeta", "Open folder", "Abrir pasta"), tr!("Ver video", "Watch video", "Ver vídeo"), tr!("Copiar archivo", "Copy file", "Copiar arquivo"));
                            let gap = ui.spacing().item_spacing.x;
                            let two = button_width(ui, Some(Glyph::Folder), folder) + button_width(ui, None, watch) + 2.0 * gap;
                            let three = two + button_width(ui, None, copy) + gap;
                            // En una ventana angosta se oculta primero "Copiar archivo"; si tampoco entran los otros dos, no se muestra ninguno.
                            let show_two = out.is_some() && ui.available_width() - two >= MESSAGE_MIN_W;
                            let show_copy = show_two && ui.available_width() - three >= MESSAGE_MIN_W;
                            if let Some(out) = out.filter(|_| show_two) {
                                if icon_button(ui, Glyph::Folder, folder, Kind::Secondary, Vec2::ZERO).clicked() {
                                    if let Some(d) = out.parent() {
                                        open_folder(d);
                                    }
                                }
                                if button(ui, watch, Kind::Secondary).clicked() {
                                    let _ = std::process::Command::new("explorer").arg(&out).spawn();
                                }
                                if show_copy && button(ui, copy, Kind::Secondary).clicked() {
                                    self.message = Some(super::export::copy_feedback(crate::clipboard::copy_file(&out), out.clone()));
                                }
                            }
                            ui.add(egui::Label::new(RichText::new(msg).color(if ok { TEXT } else { DANGER })).truncate());
                        });
                    }
                }
            });
        });
    }

    pub(super) fn timeline_panel(&mut self, ui: &mut egui::Ui) {
        // Ocupar todo el panel: su fondo y su tamaño (el que se guarda al arrastrar el borde) son los de esto.
        ui.set_min_height(ui.available_height());
        // Barra de herramientas
        let pos = self.pos();
        let total = self.total();
        let chosen = self.selected_groups().len();
        let empty = self.is_empty();
        ui.horizontal(|ui| {
            ui.set_height(TOOLBAR_H);
            // Lo de la izquierda y lo de la derecha ocupan su ancho; reproducir y el tiempo van centrados en el panel, o
            // en el lugar que quede entre los dos si no, así nunca se pisan.
            let bar = ui.available_rect_before_wrap();
            let left = ui.allocate_ui_with_layout(egui::vec2(bar.width(), TOOLBAR_H), Layout::left_to_right(Align::Center), |ui| {
                ui.add_enabled_ui(!empty, |ui| {
                    if icon_button(ui, Glyph::Scissors, tr!("Dividir", "Split", "Dividir"), Kind::Secondary, Vec2::ZERO).on_hover_text(format!("{} ({})", tr!("Cortar en el cursor", "Split at playhead", "Cortar no cursor"), shortcuts::short(&self.prefs.keys, Act::Split))).clicked() {
                        self.split();
                    }
                });
                ui.add_enabled_ui(chosen > 0, |ui| {
                    let what = if chosen > 1 {
                        let n = fmt_count(chosen);
                        trf!("Eliminar los {n} clips elegidos", "Delete the {n} selected clips", "Excluir os {n} clipes escolhidos")
                    } else {
                        tr!("Eliminar el clip elegido", "Delete the selected clip", "Excluir o clipe escolhido").to_string()
                    };
                    if icon_button(ui, Glyph::Trash, tr!("Eliminar", "Delete", "Excluir"), Kind::Secondary, Vec2::ZERO).on_hover_text(format!("{what} ({})", shortcuts::short(&self.prefs.keys, Act::Delete))).clicked() {
                        self.delete_selected();
                    }
                });
                ui.add_enabled_ui(self.can_link(), |ui| {
                    let tip = format!("{} ({})", self.link_label(), shortcuts::short(&self.prefs.keys, Act::Link));
                    if icon_only_button(ui, Glyph::Detach, Kind::Secondary, &tip).clicked() {
                        self.toggle_link();
                    }
                });
                ui.add_enabled_ui(!empty, |ui| {
                    let tip = format!("{} ({})", tr!("Congelar el cuadro del cursor 3 segundos", "Freeze the frame at the playhead for 3 seconds", "Congelar o quadro do cursor por 3 segundos"), shortcuts::short(&self.prefs.keys, Act::Freeze));
                    if icon_only_button(ui, Glyph::Freeze, Kind::Secondary, &tip).clicked() {
                        self.freeze();
                    }
                    let tip = format!("{} ({})", tr!("Poner o sacar un marcador en el cursor", "Add or remove a marker at the playhead", "Pôr ou tirar um marcador no cursor"), shortcuts::short(&self.prefs.keys, Act::Marker));
                    if icon_only_button(ui, Glyph::Marker, Kind::Secondary, &tip).clicked() {
                        self.toggle_marker();
                    }
                });
            })
            .response
            .rect;
            let right = ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), TOOLBAR_H), Layout::right_to_left(Align::Center), |ui| {
                if button(ui, tr!("Ajustar", "Fit", "Ajustar"), Kind::Ghost).on_hover_text(Act::ZoomFit.label()).clicked() {
                    self.run_action(Act::ZoomFit);
                }
                let tip = format!("{} ({})", tr!("Acercar", "Zoom in", "Aproximar"), shortcuts::short(&self.prefs.keys, Act::ZoomIn));
                if icon_only_button(ui, Glyph::Plus, Kind::Ghost, &tip).clicked() {
                    self.run_action(Act::ZoomIn);
                }
                ui.spacing_mut().slider_width = 90.0;
                let mut zoom = self.zoom;
                if ui.add(egui::Slider::new(&mut zoom, 1.0..=ZOOM_MAX).logarithmic(true).show_value(false)).changed() {
                    self.zoom_to = Some((zoom, None));
                }
                let tip = format!("{} ({})", tr!("Alejar", "Zoom out", "Afastar"), shortcuts::short(&self.prefs.keys, Act::ZoomOut));
                if icon_only_button(ui, Glyph::Minus, Kind::Ghost, &tip).clicked() {
                    self.run_action(Act::ZoomOut);
                }
                ui.label(RichText::new("Zoom").size(13.0).color(MUTED));
                ui.add_space(8.0);
                let magnet = self.prefs.magnet;
                let key = shortcuts::short(&self.prefs.keys, Act::Magnet);
                let tip = if magnet {
                    trf!("Imán prendido: los clips se pegan solos ({key})", "Magnet on: clips snap together ({key})", "Ímã ligado: os clipes grudam sozinhos ({key})")
                } else {
                    trf!(
                        "Imán apagado: los clips quedan donde los soltás y, si se superponen, se funden ({key})",
                        "Magnet off: clips stay where you drop them and, if they overlap, they crossfade ({key})",
                        "Ímã desligado: os clipes ficam onde você os solta e, se se sobrepõem, se fundem ({key})"
                    )
                };
                if icon_only_button(ui, Glyph::Magnet, if magnet { Kind::Secondary } else { Kind::Ghost }, &tip).clicked() {
                    self.run_action(Act::Magnet);
                }
            })
            .response
            .rect;
            let time = format!("{}  /  {}", fmt_time(pos), fmt_time(total));
            let gap = ui.spacing().item_spacing.x;
            let tw = ui.painter().layout_no_wrap(time.clone(), FontId::proportional(15.0), TEXT).size().x;
            let (lo, hi) = (left.right() + gap, right.left() - gap);
            // Sin lugar para el tiempo (solo en una ventana más angosta que la mínima), queda reproducir solo.
            let show_time = hi - lo >= PLAY + PLAY_GAP + tw;
            let group = if show_time { PLAY + PLAY_GAP + tw } else { PLAY };
            let x = (bar.center().x - group / 2.0).min(hi - group).max(lo);
            let at = Rect::from_min_size(Pos2::new(x, bar.top()), egui::vec2(group, TOOLBAR_H));
            ui.allocate_new_ui(egui::UiBuilder::new().max_rect(at).layout(Layout::left_to_right(Align::Center)), |ui| {
                ui.spacing_mut().item_spacing.x = PLAY_GAP;
                ui.add_enabled_ui(!empty, |ui| {
                    if play_button(ui, self.playing, PLAY).on_hover_text(format!("{} ({})", tr!("Reproducir / pausar", "Play / pause", "Reproduzir / pausar"), shortcuts::short(&self.prefs.keys, Act::PlayPause))).clicked() {
                        self.toggle_play();
                    }
                });
                if show_time {
                    ui.label(RichText::new(time).size(15.0).color(TEXT));
                }
            });
        });
        ui.add_space(TOOLBAR_GAP);

        // Pistas: ocupan el alto que le dé el usuario al panel.
        let tracks_h = (ui.available_height() - SCROLLBAR_H).max(RULER_H + 2.0 * LANE_GAP);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let (g, _) = ui.allocate_exact_size(egui::vec2(GUTTER, tracks_h), Sense::hover());
            self.track_headers(ui, g);
            self.tracks(ui, tracks_h);
        });
    }

    /// Alto que necesita el contenido del panel de la línea de tiempo para que ninguna pista quede más baja que `LANE_FIT`.
    pub(super) fn tracks_min_h(&self) -> f32 {
        TOOLBAR_H + TOOLBAR_GAP + RULER_H + self.tracks.len() as f32 * (LANE_FIT + LANE_GAP) + SCROLLBAR_H
    }

    /// Franja vertical de cada pista, de arriba hacia abajo, si todo (regla incluida) empieza en `top` y mide `h`.
    pub(super) fn rows(&self, top: f32, h: f32) -> Vec<(usize, Rangef)> {
        let (vh, ah) = lanes(h, self.prefs.lane_split, self.count(TrackKind::Video), self.count(TrackKind::Audio));
        let mut y = top + RULER_H;
        self.display_order()
            .into_iter()
            .map(|ti| {
                let rh = if self.tracks[ti].kind == TrackKind::Video { vh } else { ah };
                y += LANE_GAP + rh;
                (ti, Rangef::new(y - rh, y))
            })
            .collect()
    }


    /// Acerca (k > 1) o aleja la línea de tiempo. Se aplica al dibujarla, con el cursor de reproducción quieto.
    pub(super) fn zoom_by(&mut self, k: f32) {
        let z = self.zoom_to.map_or(self.zoom, |(z, _)| z);
        self.zoom_to = Some((z * k, None));
    }
}

mod draw;
mod menus;
mod tracks;
