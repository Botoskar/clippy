//! Barra superior del editor: vistas, pill de la grabadora, herramientas de edición y avisos flotantes.

use std::sync::atomic::Ordering;

use eframe::egui::{self, Align, Layout, Margin, RichText, Sense, Vec2};

use crate::app::keys::hotkey_name;
use crate::app::mode::{find_tray, post_tray, Window, WM_ACTION};
use crate::app::status::{self, LiveState};
use crate::app::update;
use crate::config::GlobalAction;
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

use crate::ui::theme::{CARD_PADDING, CONTROL_HEIGHT, OUTER_MARGIN, ROW_GAP, SECTION_GAP, TOPBAR_HEIGHT};

pub const BAR_H: f32 = TOPBAR_HEIGHT;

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
        let ev = self.watcher.take_event();
        if !ev.app && !ev.clips {
            return;
        }
        // Los avisos de la app (logs, config, bandeja) solo releen config/UI/estado: no reescanean
        // la biblioteca. El scan queda para cambios en la carpeta de clips (o si la config cambió
        // la carpeta de salida).
        let prev_dir = self.cfg.output_dir.clone();
        if ev.app {
            self.reload_config();
            self.reload_ui();
            self.main_running = find_tray().is_some();
            self.recorder = status::load();
            if !self.updating {
                self.update = update::available();
            }
            if let Some(req) = crate::app::nav_request::take(Window::Editor) {
                if self.modal_open() || self.fullscreen.is_some() {
                    crate::log::log("navegación: pedido descartado (hay un modal abierto)");
                } else {
                    self.apply_nav_request(req);
                }
            }
        }
        if ev.clips || self.cfg.output_dir != prev_dir {
            self.request_scan();
        }
    }

    pub(super) fn set_view(&mut self, v: View) {
        if self.view == View::Edit && v != View::Edit && self.playing {
            self.toggle_play();
        }
        if self.view != v {
            self.style_popup = false;
        }
        self.view = v;
    }

    pub(super) fn modal_open(&self) -> bool {
        self.export_dlg.is_some()
            || self.crop.is_some()
            || self.confirm_close
            || self.confirm_update.is_some()
            || self.confirm_quit
            || self.library_dialog_open()
            || self.help.is_some()
    }

    pub(super) fn recorder_live(&self) -> LiveState {
        status::live(self.main_running, self.cfg.enabled, &self.recorder)
    }

    fn style_button(&mut self, ui: &mut egui::Ui, width: f32) {
        let style_tip = tr!(
            "Apariencia: tema, acabado y color de la interfaz.",
            "Appearance: theme, finish and interface color.",
            "Aparência: tema, acabamento e cor da interface."
        );
        let kind = if self.style_popup { Kind::Selected } else { Kind::Secondary };
        if crate::ui::widgets::glass_button(ui, None, tr!("Estilo", "Style", "Estilo"), kind, egui::vec2(width, CONTROL_HEIGHT))
            .on_hover_text(style_tip)
            .clicked()
        {
            self.style_popup = !self.style_popup;
        }
    }

    /// Cabecera de Mis clips y Exportados (sobre el panel de contenido): píldora de estado,
    /// "Guardar clip [tecla]" y los accesos de apariencia y ajustes del editor.
    pub(super) fn editor_header(&mut self, ui: &mut egui::Ui) {
        let screen_w = ui.ctx().screen_rect().width();
        let compact = screen_w < 880.0;
        let w = ui.available_width();
        ui.allocate_ui_with_layout(egui::vec2(w, 40.0), Layout::left_to_right(Align::Center), |ui| {
            ui.add_space(14.0);
            self.recorder_pill(ui, compact);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let kind = if self.recorder_live() == LiveState::Closed { Kind::Secondary } else { Kind::Primary };
                self.save_clip_button(ui, kind, false);
                self.gear_menu(ui);
                self.style_button(ui, 88.0);
                ui.add_space(8.0);
            });
        });
    }

    /// Barra superior de Editar: sin barra lateral, "← Mis clips", herramientas y Exportar como único primario.
    pub(super) fn edit_bar(&mut self, ui: &mut egui::Ui) {
        let screen_w = ui.ctx().screen_rect().width();
        let tight_bar = screen_w <= 1100.0;
        let narrow_bar = screen_w <= 880.0;
        let tok = crate::ui::theme::tokens();
        let bar_rect = ui.max_rect();
        let brutal = tok.finish == crate::ui::theme::SurfaceFinish::Brutalist;
        let rad = if brutal { tok.corner_radius_md.min(2.0) } else { tok.corner_radius_lg };
        {
            let p = ui.painter();
            p.rect_filled(bar_rect, rad, tok.panel_fill);
            p.rect_stroke(bar_rect.shrink(tok.border_width * 0.5), rad, egui::Stroke::new(tok.border_width, if brutal { tok.panel_stroke_bottom } else { tok.panel_stroke_top }));
        }
        const RIGHT_EXTRA_PAD: f32 = 6.0;
        let inner = egui::Rect::from_min_max(
            egui::pos2(bar_rect.left() + OUTER_MARGIN, bar_rect.top()),
            egui::pos2((bar_rect.right() - OUTER_MARGIN - RIGHT_EXTRA_PAD).max(bar_rect.left() + OUTER_MARGIN + 80.0), bar_rect.bottom()),
        );
        let mut row = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(Layout::left_to_right(Align::Center)));
        let ui = &mut row;
        ui.spacing_mut().item_spacing.x = 0.0;
        let back_label = tr!("Mis clips", "My clips", "Meus clipes");
        let back_tip = tr!("Volver a Mis clips", "Back to My clips", "Voltar para Meus clipes");
        if icon_button(ui, Glyph::Back, back_label, Kind::Ghost, Vec2::ZERO).on_hover_text(back_tip).clicked() {
            self.set_view(View::Library);
        }
        ui.add_space(if narrow_bar { 4.0 } else { 8.0 });
        ui.add_enabled_ui(!self.undo.is_empty(), |ui| {
            let tip = format!("{} ({})", tr!("Deshacer", "Undo", "Desfazer"), shortcuts::short(&self.prefs.keys, Act::Undo));
            if icon_only_button(ui, Glyph::Undo, Kind::Ghost, &tip).clicked() {
                self.undo();
            }
        });
        ui.add_space(2.0);
        ui.add_enabled_ui(!self.redo.is_empty(), |ui| {
            let tip = format!("{} ({})", tr!("Rehacer", "Redo", "Refazer"), shortcuts::short(&self.prefs.keys, Act::Redo));
            if icon_only_button(ui, Glyph::Redo, Kind::Ghost, &tip).clicked() {
                self.redo();
            }
        });
        ui.add_space(2.0);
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
        ui.add_space(if narrow_bar { 5.0 } else { 10.0 });
        self.recorder_pill(ui, tight_bar);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = if narrow_bar { 6.0 } else { 8.0 };
            let enabled = !self.is_empty();
            let export_label = tr!("Exportar", "Export", "Exportar");
            let export_tip = tr!("Exportar video", "Export video", "Exportar vídeo");
            let r = if tight_bar {
                ui.add_enabled_ui(enabled, |ui| icon_only_button(ui, Glyph::Export, Kind::Primary, export_tip)).inner
            } else {
                ui.add_enabled_ui(enabled, |ui| icon_button(ui, Glyph::Export, export_label, Kind::Primary, egui::vec2(118.0, CONTROL_HEIGHT))).inner
            };
            if r.clicked() {
                self.export();
            }
            if !enabled {
                r.on_disabled_hover_text(tr!("Agregá al menos un clip a la línea de tiempo", "Add at least one clip to the timeline", "Adicione pelo menos um clipe à linha do tempo"));
            } else {
                r.on_hover_text(export_tip);
            }
            self.save_clip_button(ui, Kind::Secondary, tight_bar);
            self.gear_menu(ui);
            self.style_button(ui, if narrow_bar { 86.0 } else { 96.0 });
        });
    }

    /// "Guardar clip [tecla]": pide a la bandeja (otro proceso) que guarde como el atajo.
    /// Deshabilitado con su motivo si la grabadora está cerrada o en pausa.
    fn save_clip_button(&self, ui: &mut egui::Ui, preferred: Kind, compact: bool) -> egui::Response {
        let (enabled, why) = match self.recorder_live() {
            LiveState::Closed => (
                false,
                tr!(
                    "Iniciá la grabadora para guardar clips.",
                    "Start the recorder to save clips.",
                    "Inicie o gravador para salvar clipes."
                ),
            ),
            LiveState::Paused => (
                false,
                tr!(
                    "La grabadora está en pausa. Reanudala para guardar clips.",
                    "The recorder is paused. Resume it to save clips.",
                    "O gravador está pausado. Retome-o para salvar clipes."
                ),
            ),
            _ => (true, ""),
        };
        let key = hotkey_name(self.cfg.hotkey_vk, self.cfg.hotkey_mods);
        let label = tr!("Guardar clip", "Save clip", "Salvar clipe");
        let tip = if enabled { format!("{label} ({key})") } else { why.to_string() };
        let resp = if compact {
            if enabled {
                icon_only_button(ui, Glyph::Save, preferred, &tip)
            } else {
                ui.add_enabled_ui(false, |ui| icon_only_button(ui, Glyph::Save, preferred, &tip)).inner
            }
        } else if enabled && preferred == Kind::Primary {
            primary_key_button(ui, Some(Glyph::Save), label, &key)
        } else {
            key_button(ui, Some(Glyph::Save), label, Some(&key), preferred, enabled)
        };
        if enabled && resp.clicked() {
            post_tray(WM_ACTION, GlobalAction::SaveClip.id() as usize);
        }
        resp.on_hover_text(&tip).on_disabled_hover_text(&tip)
    }

    fn recorder_pill(&self, ui: &mut egui::Ui, compact: bool) -> egui::Response {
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
        let tok = crate::ui::theme::tokens();
        let size = if compact { 12.5 } else { 13.0 };
        let pad_x = if compact { 8.0 } else { 12.0 };
        let galley = ui.painter().layout_no_wrap(title.to_string(), egui::FontId::new(size, bold()), title_col);
        let dot_gap = if compact { 5.0 } else { 8.0 };
        let dot_w = if compact { 12.0 } else { 14.0 };
        let w = pad_x * 2.0 + dot_w + dot_gap + galley.size().x;
        let (slot, resp) = ui.allocate_exact_size(egui::Vec2::new(w, CONTROL_HEIGHT), Sense::hover());
        let pill_h = CONTROL_HEIGHT - 4.0;
        let pill = egui::Rect::from_center_size(slot.center(), egui::vec2(slot.width(), pill_h));
        let rad = if tok.finish == crate::ui::theme::SurfaceFinish::Brutalist { tok.corner_radius_sm.min(2.0) } else { pill_h * 0.5 };
        let p = ui.painter();
        p.rect_filled(pill, rad, tok.control_fill);
        if tok.finish == crate::ui::theme::SurfaceFinish::Brutalist {
            p.rect_stroke(pill.shrink(tok.border_width * 0.5), rad, egui::Stroke::new(tok.border_width, tok.panel_stroke_bottom));
        }
        let dot_c = egui::pos2(pill.left() + pad_x + dot_w * 0.5, pill.center().y);
        let (halo_r, dot_r) = if compact { (5.5, 3.5) } else { (6.5, 4.0) };
        p.circle_filled(dot_c, halo_r, dot.gamma_multiply(0.25));
        p.circle_filled(dot_c, dot_r, dot);
        p.text(
            egui::pos2(pill.left() + pad_x + dot_w + dot_gap, pill.center().y),
            egui::Align2::LEFT_CENTER,
            title,
            egui::FontId::new(size, bold()),
            title_col,
        );
        resp.on_hover_text(tip)
    }

    /// Popup del selector rápido de tema/acabado/skin (esquina superior derecha del editor).
    pub(super) fn style_popup_panel(&mut self, ctx: &egui::Context) {
        if !self.style_popup {
            return;
        }
        let mut close = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let screen = ctx.screen_rect();
        let tok = crate::ui::theme::tokens();
        egui::Area::new(egui::Id::new("editor_style_popup"))
            .order(egui::Order::Foreground)
            .fixed_pos(egui::pos2((screen.right() - OUTER_MARGIN - 336.0).max(screen.left() + 12.0), screen.top() + TOPBAR_HEIGHT + 4.0))
            .show(ctx, |ui| {
                egui::Frame::none()
                    .fill(tok.overlay_fill)
                    .stroke(egui::Stroke::new(tok.border_width, tok.panel_stroke_top))
                    .rounding(tok.corner_radius_lg)
                    .shadow(tok.shadow_elevation_2)
                    .inner_margin(Margin::same(CARD_PADDING))
                    .show(ui, |ui| {
                        ui.set_width(300.0);
                        ui.spacing_mut().item_spacing = egui::vec2(8.0, ROW_GAP);
                        ui.label(RichText::new(tr!("Apariencia", "Appearance", "Aparência")).family(bold()).size(16.0).color(tok.text_primary));
                        ui.label(RichText::new(tr!("Tema", "Theme", "Tema")).size(12.5).color(tok.text_secondary));
                        let topts = [
                            (crate::app::appearance::ThemeMode::Dark, crate::app::appearance::ThemeMode::Dark.label()),
                            (crate::app::appearance::ThemeMode::Light, crate::app::appearance::ThemeMode::Light.label()),
                            (crate::app::appearance::ThemeMode::System, crate::app::appearance::ThemeMode::System.label()),
                        ];
                        let mut theme = self.ui.theme;
                        if seg(ui, &mut theme, &topts) {
                            self.ui.theme = theme;
                            self.save_ui();
                        }
                        ui.label(RichText::new(tr!("Acabado", "Finish", "Acabamento")).size(12.5).color(tok.text_secondary));
                        let fopts: Vec<(crate::ui::theme::SurfaceFinish, &str)> =
                            crate::ui::theme::SurfaceFinish::ALL.iter().map(|&f| (f, f.label())).collect();
                        let mut finish = self.ui.surface_finish;
                        if seg(ui, &mut finish, &fopts) {
                            self.ui.surface_finish = finish;
                            self.save_ui();
                        }
                        ui.label(RichText::new(tr!("Color", "Color", "Cor")).size(12.5).color(tok.text_secondary));
                        // En el popup (300 px) el selector de color son los swatches: entran los siete
                        // en una fila. El segmentado/desplegable completo vive en Ajustes.
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            let dark = crate::ui::theme::active_dark();
                            for s in crate::ui::theme::ColorSkin::ALL {
                                if crate::ui::widgets::skin_swatch(ui, s, dark, s == self.ui.color_skin).on_hover_text(s.label()).clicked() && self.ui.color_skin != s {
                                    self.ui.color_skin = s;
                                    self.save_ui();
                                }
                            }
                        });
                        ui.add_space(SECTION_GAP);
                        if button(ui, tr!("Cerrar", "Close", "Fechar"), Kind::Secondary).clicked() {
                            close = true;
                        }
                    });
            });
        if close {
            self.style_popup = false;
        }
    }

    fn gear_menu(&mut self, ui: &mut egui::Ui) {
        let tip = format!("{} ({})", tr!("Menú del editor", "Editor menu", "Menu do editor"), shortcuts::short(&self.prefs.keys, Act::Shortcuts));
        let resp = gear_button(ui).on_hover_text(tip);
        let popup_id = resp.id.with("gear_menu");
        if resp.clicked() {
            ui.memory_mut(|m| m.toggle_popup(popup_id));
        }
        if !ui.memory(|m| m.is_popup_open(popup_id)) {
            return;
        }
        let ctx = ui.ctx().clone();
        let screen = ctx.screen_rect();
        let tok = crate::ui::theme::tokens();
        // Menú anclado por la esquina superior derecha (crece hacia la izquierda), siempre dentro de la ventana.
        let pos = egui::pos2(screen.right() - OUTER_MARGIN - 2.0, screen.top() + TOPBAR_HEIGHT + 4.0);
        let mut close = false;
        let area = egui::Area::new(popup_id)
            .order(egui::Order::Foreground)
            .fixed_pos(pos)
            .pivot(egui::Align2::RIGHT_TOP)
            .show(&ctx, |ui| {
                egui::Frame::none()
                    .fill(tok.overlay_fill)
                    .stroke(egui::Stroke::new(tok.border_width, tok.panel_stroke_top))
                    .rounding(tok.corner_radius_md)
                    .shadow(tok.shadow_elevation_2)
                    .inner_margin(egui::Margin::same(10.0))
                    .show(ui, |ui| {
                        ui.set_width(230.0);
                        ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
                        let w = ui.available_width();
                        if button_sized(ui, tr!("Ajustes de ClipEz", "ClipEz settings", "Ajustes do ClipEz"), Kind::Secondary, egui::vec2(w, 0.0)).clicked() {
                            crate::app::nav_request::open_settings();
                            close = true;
                        }
                        if button_sized(ui, tr!("Atajos y ayuda", "Shortcuts and help", "Atalhos e ajuda"), Kind::Secondary, egui::vec2(w, 0.0)).clicked() {
                            self.open_help(HelpTab::Keys);
                            close = true;
                        }
                    });
            });
        let pointer = ui.input(|i| i.pointer.interact_pos());
        let clicked_outside = ui.input(|i| i.pointer.any_click())
            && pointer.is_some_and(|p| !area.response.rect.contains(p) && !resp.rect.contains(p));
        if close || clicked_outside || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            ui.memory_mut(|m| m.close_popup());
        }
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
        let tok = crate::ui::theme::tokens();
        egui::Frame::none()
            .fill(card())
            .stroke(egui::Stroke::new(tok.border_width, tok.panel_stroke_top))
            .rounding(tok.corner_radius_md)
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