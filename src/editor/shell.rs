//! Barra superior del editor: vistas, pill de la grabadora, herramientas de edición y avisos flotantes.

use std::sync::atomic::Ordering;

use eframe::egui::{self, Align, Layout, Margin, RichText, Sense, Vec2};

use crate::app::keys::hotkey_name;
use crate::app::mode::{find_tray, Mode};
use crate::app::status::{self, LiveState};
use crate::i18n::{tr, trf};
use crate::ui_kit::theme::*;

use super::shortcuts::{self, Act};
use super::HelpTab;
use super::EditorApp;

/// Vista principal del editor unificado.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum View {
    Library,
    Edit,
    Outbox,
}

pub const BAR_H: f32 = 56.0;

const MESSAGE_MIN_W: f32 = 120.0;
const PROGRESS_W: f32 = 240.0;

impl View {
    #[cfg(feature = "devtools")]
    pub fn from_env() -> Option<View> {
        match std::env::var("CLIPPY_TEST_VIEW").ok().as_deref() {
            Some("library" | "biblioteca") => Some(View::Library),
            Some("edit" | "editar") => Some(View::Edit),
            Some("outbox" | "salida") => Some(View::Outbox),
            _ => None,
        }
    }

    fn labels() -> [(View, &'static str); 3] {
        [
            (View::Library, tr!("Biblioteca", "Library", "Biblioteca")),
            (View::Edit, tr!("Editar", "Edit", "Editar")),
            (View::Outbox, tr!("Salida", "Outbox", "Saída")),
        ]
    }
}

pub fn initial_view(has_open_file: bool, session_has_content: bool) -> View {
    if has_open_file || session_has_content {
        View::Edit
    } else {
        View::Library
    }
}

impl EditorApp {
    pub(super) fn poll_recorder(&mut self) {
        if self.watcher.take_changed() {
            self.reload_config();
            self.reload_ui();
            self.request_scan();
            self.main_running = find_tray().is_some();
            self.recorder = status::load();
        }
    }

    pub(super) fn set_view(&mut self, v: View) {
        if self.view == View::Edit && v != View::Edit && self.playing {
            self.toggle_play();
        }
        self.view = v;
    }

    fn modal_open(&self) -> bool {
        self.export_dlg.is_some()
            || self.crop.is_some()
            || self.confirm_close
            || self.library_dialog_open()
            || self.help.is_some()
    }

    /// Barra superior: navegación, pill, herramientas de edición y engranaje.
    pub(super) fn shell_bar(&mut self, ui: &mut egui::Ui) {
        let tight_bar = ui.ctx().screen_rect().width() <= 1100.0;
        ui.horizontal_centered(|ui| {
            app_mark(ui, 24.0);
            ui.add_space(10.0);
            for (v, label) in View::labels() {
                let active = self.view == v;
                let kind = if active { Kind::Secondary } else { Kind::Ghost };
                if button_sized(ui, label, kind, egui::vec2(0.0, 32.0)).clicked() {
                    self.set_view(v);
                }
            }
            ui.add_space(12.0);
            self.recorder_pill(ui, tight_bar);
            if self.view == View::Edit {
                ui.add_space(16.0);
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
                ui.add_space(6.0);
                ui.add_enabled_ui(!self.is_blank(), |ui| {
                    let tip = format!(
                        "{} ({})",
                        tr!("Vaciar la línea de tiempo para empezar otra (se puede deshacer)", "Clear the timeline to start another one (can be undone)", "Esvaziar a linha do tempo para começar outra (dá para desfazer)"),
                        shortcuts::short(&self.prefs.keys, Act::NewEdit)
                    );
                    if tight_bar {
                        if icon_only_button(ui, Glyph::Plus, Kind::Ghost, &tip).clicked() {
                            self.new_edit();
                        }
                    } else if button(ui, tr!("Nueva edición", "New edit", "Nova edição"), Kind::Ghost).on_hover_text(tip).clicked() {
                        self.new_edit();
                    }
                });
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let theme_tip = tr!(
                    "Tema de la interfaz (Oscuro, Claro o Sistema). La línea de tiempo sigue oscura.",
                    "Interface theme (Dark, Light, or System). The timeline stays dark.",
                    "Tema da interface (Escuro, Claro ou Sistema). A linha do tempo continua escura."
                );
                if button(ui, self.ui.theme.label(), Kind::Ghost)
                    .on_hover_text(theme_tip)
                    .clicked()
                {
                    self.ui = self.ui.cycle();
                    self.save_ui();
                }
                ui.add_space(6.0);
                self.gear_menu(ui);
                if self.view == View::Edit {
                    ui.add_space(6.0);
                    let enabled = !self.is_empty();
                    let narrow = tight_bar;
                    let export_tip = tr!("Exportar video", "Export video", "Exportar vídeo");
                    let r = if narrow {
                        ui.add_enabled_ui(enabled, |ui| icon_only_button(ui, Glyph::Export, Kind::Secondary, export_tip)).inner
                    } else {
                        ui.add_enabled_ui(enabled, |ui| icon_button(ui, Glyph::Export, export_tip, Kind::Secondary, egui::vec2(148.0, 36.0))).inner
                    };
                    if r.clicked() {
                        self.export();
                    }
                    if !enabled {
                        r.on_disabled_hover_text(tr!("Agregá al menos un clip a la línea de tiempo", "Add at least one clip to the timeline", "Adicione pelo menos um clipe à linha do tempo"));
                    }
                }
            });
        });
    }

    fn recorder_pill(&self, ui: &mut egui::Ui, compact: bool) {
        let state = status::live(self.main_running, self.cfg.enabled, &self.recorder);
        let (dot, title_col) = match state {
            LiveState::Recording => (live(), live()),
            LiveState::Starting => (accent(), accent()),
            LiveState::GameHidden => (warn(), warn()),
            LiveState::Error => (danger(), danger()),
            LiveState::Paused => (muted(), muted()),
            LiveState::Closed => (muted(), muted()),
        };
        let title = status::live_title(state);
        let detail = status::live_detail(state, &self.cfg, &self.recorder, || hotkey_name(self.cfg.hotkey_vk, self.cfg.hotkey_mods));
        let tip = if detail.is_empty() { title.to_string() } else { format!("{title}\n{detail}") };
        let margin = if compact { Margin::symmetric(8.0, 6.0) } else { Margin::symmetric(12.0, 6.0) };
        egui::Frame::none()
            .fill(card())
            .stroke(egui::Stroke::new(1.0_f32, line()))
            .rounding(20.0)
            .inner_margin(margin)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    status_dot(ui, dot);
                    let size = if compact { 12.5 } else { 13.0 };
                    ui.label(RichText::new(title).family(bold()).size(size).color(title_col));
                })
                .response
                .on_hover_text(tip);
            });
    }

    fn gear_menu(&mut self, ui: &mut egui::Ui) {
        let tip = format!("{} ({})", tr!("Menú del editor", "Editor menu", "Menu do editor"), shortcuts::short(&self.prefs.keys, Act::Shortcuts));
        let resp = gear_button(ui).on_hover_text(tip);
        if resp.clicked() {
            ui.memory_mut(|m| m.toggle_popup(resp.id));
        }
        egui::popup::popup_below_widget(ui, resp.id, &resp, egui::PopupCloseBehavior::CloseOnClickOutside, |ui| {
            ui.set_min_width(220.0);
            if ui.button(tr!("Ajustes de ClipEz", "ClipEz settings", "Ajustes do ClipEz")).clicked() {
                Mode::Settings.launch();
                ui.close_menu();
            }
            if ui.button(tr!("Atajos y ayuda", "Shortcuts and help", "Atalhos e ajuda")).clicked() {
                self.open_help(HelpTab::Keys);
                ui.close_menu();
            }
        });
    }

    pub(super) fn banner_visible(&self) -> bool {
        if self.modal_open() {
            return false;
        }
        self.job.is_some()
            || self.discord_job.is_some()
            || (self.message.is_some() && !self.banner_hidden)
    }

    /// Aviso y progreso bajo la barra (las tres vistas).
    pub(super) fn shell_banner(&mut self, ui: &mut egui::Ui) {
        let shown = self.job.is_some() || self.discord_job.is_some() || self.message.is_some();
        let fade = ui.ctx().animate_bool_with_time_and_easing(egui::Id::new("shell_banner"), shown, if shown { T_FADE } else { 0.0 }, ease_out);
        egui::Frame::none()
            .fill(card())
            .stroke(egui::Stroke::new(1.0_f32, line()))
            .rounding(10.0)
            .inner_margin(Margin::symmetric(14.0, 10.0))
            .show(ui, |ui| {
                ui.scope(|ui| {
                    ui.multiply_opacity(fade);
                    ui.horizontal(|ui| {
                        if let Some(djob) = &self.discord_job {
                            let waiting = djob.progress.is_waiting_response();
                            let p = if waiting { 1.0 } else { djob.progress.fraction() };
                            let cancel_clicked = ui
                                .add_enabled_ui(!waiting, |ui| button(ui, tr!("Cancelar envío", "Cancel sending", "Cancelar envio"), Kind::Secondary))
                                .inner
                                .clicked();
                            if cancel_clicked {
                                djob.progress.request_cancel();
                            }
                            let bar_text = if waiting {
                                tr!("Esperando respuesta…", "Waiting for response…", "Aguardando resposta…").to_string()
                            } else {
                                trf!("Enviando a Discord… {:.0}%", "Sending to Discord… {:.0}%", "Enviando ao Discord… {:.0}%", p * 100.0)
                            };
                            ui.add(
                                egui::ProgressBar::new(p)
                                    .desired_width(PROGRESS_W.min(ui.available_width()))
                                    .desired_height(28.0)
                                    .rounding(6.0)
                                    .text(RichText::new(bar_text).color(BLACK)),
                            );
                        } else if let Some(job) = &self.job {
                            if button(ui, tr!("Cancelar", "Cancel", "Cancelar"), Kind::Secondary).clicked() {
                                job.progress.cancel.store(true, Ordering::Relaxed);
                            }
                            let p = job.progress.get();
                            let bar_text = if job.copy_limit.is_some() {
                                trf!(
                                    "Preparando para Discord… {:.0}%",
                                    "Preparing for Discord… {:.0}%",
                                    "Preparando para o Discord… {:.0}%",
                                    p * 100.0
                                )
                            } else {
                                trf!("Exportando… {:.0}%", "Exporting… {:.0}%", "Exportando… {:.0}%", p * 100.0)
                            };
                            ui.add(
                                egui::ProgressBar::new(p)
                                    .desired_width(PROGRESS_W.min(ui.available_width()))
                                    .desired_height(28.0)
                                    .rounding(6.0)
                                    .text(RichText::new(bar_text).color(BLACK)),
                            );
                        } else if let Some((ok, _msg, out)) = self.message.clone() {
                            let msg = _msg.clone();
                            let oversize = self.discord_oversize.clone();
                            let discord_on = self.cfg.discord_enabled;
                            let (folder, watch, copy, discord_lbl) = (
                                tr!("Abrir carpeta", "Open folder", "Abrir pasta"),
                                tr!("Ver video", "Watch video", "Ver vídeo"),
                                tr!("Copiar archivo", "Copy file", "Copiar arquivo"),
                                tr!("Enviar a Discord", "Send to Discord", "Enviar ao Discord"),
                            );
                            let gap = ui.spacing().item_spacing.x;
                            let two = button_width(ui, Some(Glyph::Folder), folder) + button_width(ui, None, watch) + 2.0 * gap;
                            let three = two + button_width(ui, None, copy) + gap;
                            let with_discord = if discord_on { three + button_width(ui, None, discord_lbl) + gap } else { three };
                            let show_two = out.is_some() && ui.available_width() - two >= MESSAGE_MIN_W;
                            let show_copy = show_two && ui.available_width() - three >= MESSAGE_MIN_W;
                            let show_discord = discord_on && show_two && ui.available_width() - with_discord >= MESSAGE_MIN_W;
                            if let Some((over_path, _, Some(over_limit), from_lib)) = oversize {
                                let by_size = tr!("Exportar «Por tamaño»", "Export “By size”", "Exportar “Por tamanho”");
                                if button(ui, by_size, Kind::Secondary).clicked() {
                                    self.export_for_discord(over_path, over_limit, from_lib);
                                }
                            }
                            if let Some(out) = out.filter(|_| show_two) {
                                if icon_button(ui, Glyph::Folder, folder, Kind::Secondary, Vec2::ZERO).clicked() {
                                    if let Some(d) = out.parent() {
                                        crate::ui_kit::window::open_folder(d);
                                    }
                                }
                                if button(ui, watch, Kind::Secondary).clicked() {
                                    let _ = std::process::Command::new("explorer").arg(&out).spawn();
                                }
                                if show_copy && button(ui, copy, Kind::Secondary).clicked() {
                                    self.set_message(Some(super::export::copy_feedback(crate::clipboard::copy_file(&out), out.clone())));
                                }
                                if show_discord && button(ui, discord_lbl, Kind::Secondary).clicked() {
                                    self.start_discord_upload(out.clone(), false);
                                }
                            }
                            ui.add(egui::Label::new(RichText::new(msg).color(if ok { text() } else { danger() })).truncate());
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if banner_close(ui).clicked() {
                                self.dismiss_banner();
                            }
                        });
                    });
                });
            });
    }

    fn dismiss_banner(&mut self) {
        self.banner_hidden = true;
        if self.message.is_some() && self.job.is_none() && self.discord_job.is_none() {
            self.message = None;
            self.discord_oversize = None;
        }
    }

    pub(super) fn set_message(&mut self, msg: Option<(bool, String, Option<std::path::PathBuf>)>) {
        if msg.is_some() {
            self.banner_hidden = false;
        }
        self.message = msg;
    }

    pub(super) fn on_notice_changed(&mut self) {
        self.banner_hidden = false;
    }

}

/// X chica para cerrar el aviso flotante (misma lógica que el modal).
fn banner_close(ui: &mut egui::Ui) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
    let c = rect.center();
    let s = 5.0;
    let stroke = egui::Stroke::new(1.5_f32, if resp.hovered() { text() } else { muted() });
    ui.painter().line_segment([c + egui::vec2(-s, -s), c + egui::vec2(s, s)], stroke);
    ui.painter().line_segment([c + egui::vec2(-s, s), c + egui::vec2(s, -s)], stroke);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tr!("Cerrar", "Close", "Fechar"))
}