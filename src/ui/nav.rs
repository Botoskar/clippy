//! Barra lateral compartida por Ajustes y el editor: navegación entre secciones y ventanas,
//! estado de la grabadora con pausa, actualización y menú con salir.
//! Cada ventana dibuja su propio bloque central con `central_panel`.

use eframe::egui::{self, Align, Align2, Layout, Margin, RichText, Sense, Stroke, Vec2};

use crate::app::keys::hotkey_name;
use crate::app::status::{self, LiveState, Status};
use crate::config::Config;
use crate::i18n::{tr, trf};
use crate::ui::theme::OUTER_MARGIN;
use crate::ui_kit::theme::*;

/// Destinos de la barra lateral.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Section {
    MisClips,
    Editor,
    Exported,
    Settings,
}

impl Section {
    fn label(self) -> &'static str {
        match self {
            Section::MisClips => tr!("Mis clips", "My clips", "Meus clipes"),
            Section::Editor => tr!("Editor", "Editor", "Editor"),
            Section::Exported => tr!("Exportados", "Exported", "Exportados"),
            Section::Settings => tr!("Ajustes", "Settings", "Configurações"),
        }
    }

    fn glyph(self) -> Glyph {
        match self {
            Section::MisClips => Glyph::Film,
            Section::Editor => Glyph::Scissors,
            Section::Exported => Glyph::Export,
            Section::Settings => Glyph::Gear,
        }
    }
}

/// Lo que pide la barra lateral; cada ventana decide cómo atenderlo.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Go(Section),
    StartRecorder,
    ToggleRecording,
    Update,
    OpenClipsFolder,
    Quit,
}

/// Datos que muestra la barra lateral en cada ventana.
pub struct State<'a> {
    pub active: Section,
    pub main_running: bool,
    pub recording_enabled: bool,
    pub cfg: &'a Config,
    pub recorder: &'a Status,
    pub update: Option<(String, String)>,
    pub update_busy: bool,
    pub update_error: Option<String>,
    /// Por qué el botón de actualizar está deshabilitado ahora (hay una exportación o un envío en curso).
    pub update_block_reason: Option<String>,
}

/// Barra lateral de 256 px (riel de 64 px con tooltips si la ventana mide menos de 1100).
pub fn side_panel(ctx: &egui::Context, state: &State) -> Vec<Action> {
    let wide = ctx.screen_rect().width() >= 1100.0;
    let (width, margin) = if wide {
        (256.0, Margin { left: 14.0, right: 14.0, top: 16.0, bottom: 14.0 })
    } else {
        (64.0, Margin { left: 8.0, right: 8.0, top: 16.0, bottom: 12.0 })
    };
    let mut acts = Vec::new();
    egui::SidePanel::left("shared_nav")
        .exact_width(width)
        .resizable(false)
        .show_separator_line(false)
        .frame(egui::Frame::none().inner_margin(margin))
        .show(ctx, |ui| {
            egui::TopBottomPanel::bottom("shared_nav_foot")
                .frame(egui::Frame::none().inner_margin(Margin { top: 10.0, bottom: 0.0, left: 0.0, right: 0.0 }))
                .show_separator_line(false)
                .show_inside(ui, |ui| footer(ui, state, wide, &mut acts));
            egui::ScrollArea::vertical()
                .id_salt("shared_nav_top")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if wide {
                        ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 40.0), Layout::left_to_right(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            app_mark(ui, 26.0);
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 0.0;
                                ui.label(RichText::new("ClipEz").family(bold()).size(19.0).color(text()));
                                ui.label(RichText::new("Studio").size(11.0).color(muted()));
                            });
                        });
                    } else {
                        ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 40.0), Layout::top_down(Align::Center), |ui| {
                            app_mark(ui, 26.0);
                        });
                    }
                    ui.add_space(18.0);
                    ui.spacing_mut().item_spacing.y = 4.0;
                    for section in [Section::MisClips, Section::Editor, Section::Exported, Section::Settings] {
                        if nav_item(ui, section, state.active == section, wide) {
                            acts.push(Action::Go(section));
                        }
                    }
                });
        });
    acts
}

fn nav_item(ui: &mut egui::Ui, section: Section, active: bool, wide: bool) -> bool {
    let t = crate::ui::theme::tokens();
    let size = if wide { Vec2::new(ui.available_width(), 34.0) } else { Vec2::new(ui.available_width(), 40.0) };
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        let radius = if t.finish == crate::ui::theme::SurfaceFinish::Brutalist { t.corner_radius_sm.min(2.0) } else { t.corner_radius_md.min(10.0) };
        let p = ui.painter();
        let (fg, icon_col) = if active {
            p.rect_filled(rect, radius, t.nav_active);
            p.rect_stroke(rect.shrink(0.5), radius, Stroke::new(t.border_width.min(1.0), t.panel_stroke_top));
            if wide {
                let bar = egui::Rect::from_center_size(egui::pos2(rect.left() + 2.5, rect.center().y), egui::vec2(3.0, 16.0));
                p.rect_filled(bar, 1.5, t.accent);
            }
            (t.nav_active_fg, t.nav_active_icon)
        } else if resp.hovered() {
            p.rect_filled(rect, radius, t.control_hover);
            (t.text_primary, t.text_primary)
        } else {
            (t.text_secondary, t.text_muted)
        };
        let label = section.label();
        if wide {
            p.extend(glyph(section.glyph(), egui::pos2(rect.left() + 17.0, rect.center().y), 15.0, icon_col));
            let font = if active { egui::FontId::new(14.0, bold()) } else { egui::FontId::proportional(14.0) };
            p.text(egui::pos2(rect.left() + 39.0, rect.center().y), Align2::LEFT_CENTER, label, font, fg);
        } else {
            p.extend(glyph(section.glyph(), rect.center(), 16.0, icon_col));
        }
    }
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if wide { resp.clicked() } else { resp.on_hover_text(section.label()).clicked() }
}

fn footer(ui: &mut egui::Ui, state: &State, wide: bool, acts: &mut Vec<Action>) {
    let t = crate::ui::theme::tokens();
    ui.spacing_mut().item_spacing.y = 8.0;
    if let Some((v, _)) = &state.update {
        let label = if state.update_busy {
            trf!("Bajando la {v}…", "Downloading {v}…", "Baixando a {v}…")
        } else {
            trf!("Actualizar a {v}", "Update to {v}", "Atualizar para {v}")
        };
        let cur = crate::app::update::current();
        let mut tip = trf!("Tenés la {cur}.", "You have {cur}.", "Você tem a {cur}.");
        if let Some(reason) = &state.update_block_reason {
            tip.push('\n');
            tip.push_str(reason);
        }
        let error_text = state.update_error.as_ref().map(|e| {
            trf!("No se pudo actualizar: {e}", "Couldn't update: {e}", "Não foi possível atualizar: {e}")
        });
        if let Some(err) = &error_text {
            tip.push('\n');
            tip.push_str(err);
        }
        let enabled = !state.update_busy && state.update_block_reason.is_none();
        let resp = if wide {
            ui.add_enabled_ui(enabled, |ui| icon_button(ui, Glyph::Download, &label, Kind::Secondary, egui::vec2(ui.available_width(), 34.0))).inner
        } else {
            ui.add_enabled_ui(enabled, |ui| icon_only_button(ui, Glyph::Download, Kind::Secondary, &label)).inner
        };
        if !wide && error_text.is_some() {
            // Riel angosto: el texto del error no entra; el botón queda marcado con un punto y el error va en el tooltip.
            let dot = egui::pos2(resp.rect.right() - 4.0, resp.rect.top() + 4.0);
            ui.painter().circle_filled(dot, 3.5, danger());
        }
        if resp.on_hover_text(&tip).on_disabled_hover_text(&tip).clicked() {
            acts.push(Action::Update);
        }
        if wide {
            if let Some(err) = &error_text {
                ui.add(egui::Label::new(RichText::new(err).size(11.5).color(danger())).wrap());
            }
        }
    }
    let live_state = status::live(state.main_running, state.recording_enabled, state.recorder);
    let title = status::live_title(live_state);
    let detail = status::live_detail(live_state, state.cfg, state.recorder, || hotkey_name(state.cfg.hotkey_vk, state.cfg.hotkey_mods));
    let col = match live_state {
        LiveState::Recording => live(),
        LiveState::Starting => accent(),
        LiveState::GameHidden => warn(),
        LiveState::Error => danger(),
        LiveState::Paused | LiveState::Closed => muted(),
    };
    if wide {
        egui::Frame::none()
            .fill(t.card_fill)
            .stroke(Stroke::new(t.border_width.min(1.0), t.panel_stroke_top))
            .rounding(t.corner_radius_md.min(12.0))
            .inner_margin(Margin::same(12.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 5.0;
                ui.horizontal(|ui| {
                    status_dot(ui, col);
                    ui.label(RichText::new(title).family(bold()).size(13.0).color(if live_state == LiveState::Closed { text() } else { col }));
                    if live_state != LiveState::Closed {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let mut on = state.recording_enabled;
                            if toggle(ui, &mut on)
                                .on_hover_text(if state.recording_enabled { tr!("Pausar", "Pause", "Pausar") } else { tr!("Reanudar", "Resume", "Retomar") })
                                .changed()
                            {
                                acts.push(Action::ToggleRecording);
                            }
                        });
                    }
                });
                ui.add(egui::Label::new(RichText::new(detail).size(11.5).color(muted())).wrap());
                if live_state == LiveState::Closed
                    && button_sized(ui, tr!("Iniciar grabadora", "Start recorder", "Iniciar gravador"), Kind::Primary, egui::vec2(ui.available_width(), 32.0)).clicked()
                {
                    acts.push(Action::StartRecorder);
                }
            });
    } else {
        let tip = if detail.is_empty() { title.to_string() } else { format!("{title}\n{detail}") };
        ui.vertical_centered(|ui| {
            status_dot(ui, col);
            let resp = if live_state == LiveState::Closed {
                icon_only_button(ui, Glyph::Play, Kind::Primary, &tip)
            } else {
                let (g, action_tip) = if state.recording_enabled {
                    (Glyph::Pause, tr!("Pausar", "Pause", "Pausar"))
                } else {
                    (Glyph::Play, tr!("Reanudar", "Resume", "Retomar"))
                };
                icon_only_button(ui, g, Kind::Secondary, &format!("{action_tip}\n{tip}"))
            };
            if resp.clicked() {
                acts.push(if live_state == LiveState::Closed { Action::StartRecorder } else { Action::ToggleRecording });
            }
        });
    }
    // Menú: carpeta de clips y salir.
    let (rect, resp) = if wide {
        let r = icon_button(ui, Glyph::More, tr!("Menú", "Menu", "Menu"), Kind::Secondary, egui::vec2(ui.available_width(), 34.0));
        (r.rect, r)
    } else {
        let r = icon_only_button(ui, Glyph::More, Kind::Secondary, tr!("Menú", "Menu", "Menu"));
        (r.rect, r)
    };
    let popup_id = resp.id.with("nav_menu");
    if resp.clicked() {
        ui.memory_mut(|m| m.toggle_popup(popup_id));
    }
    if !ui.memory(|m| m.is_popup_open(popup_id)) {
        return;
    }
    let ctx = ui.ctx().clone();
    let pos = egui::pos2(rect.left(), rect.top() - 6.0);
    let tok = crate::ui::theme::tokens();
    let mut close = false;
    let area = egui::Area::new(popup_id)
        .order(egui::Order::Foreground)
        .fixed_pos(pos)
        .pivot(Align2::LEFT_BOTTOM)
        .show(&ctx, |ui| {
            egui::Frame::none()
                .fill(tok.overlay_fill)
                .stroke(Stroke::new(tok.border_width, tok.panel_stroke_top))
                .rounding(tok.corner_radius_md)
                .shadow(tok.shadow_elevation_2)
                .inner_margin(Margin::same(8.0))
                .show(ui, |ui| {
                    ui.set_width((rect.width() - 16.0).max(210.0));
                    ui.spacing_mut().item_spacing.y = 4.0;
                    let w = ui.available_width();
                    if icon_button(ui, Glyph::Folder, tr!("Abrir carpeta de clips", "Open clips folder", "Abrir pasta de clipes"), Kind::Ghost, egui::vec2(w, 34.0)).clicked() {
                        acts.push(Action::OpenClipsFolder);
                        close = true;
                    }
                    if button_sized(ui, tr!("Salir", "Quit", "Sair"), Kind::Danger, egui::vec2(w, 34.0)).clicked() {
                        acts.push(Action::Quit);
                        close = true;
                    }
                });
        });
    let pointer = ui.input(|i| i.pointer.interact_pos());
    let clicked_outside = ui.input(|i| i.pointer.any_click()) && pointer.is_some_and(|p| !area.response.rect.contains(p) && !resp.rect.contains(p));
    if close || clicked_outside || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        ui.memory_mut(|m| m.close_popup());
    }
}

/// Panel central de la ventana (a la derecha de la barra lateral): dibuja `add` y le deja el margen exterior.
pub fn central_panel(ctx: &egui::Context, add: impl FnOnce(&mut egui::Ui)) {
    egui::CentralPanel::default()
        .frame(egui::Frame::none().inner_margin(Margin { left: 0.0, right: OUTER_MARGIN, top: 10.0, bottom: OUTER_MARGIN }))
        .show(ctx, add);
}
