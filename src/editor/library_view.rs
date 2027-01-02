//! Vista Mis clips (Biblioteca): filtros, carpetas, grilla central e inspector del clip elegido.

use std::collections::HashSet;

use eframe::egui::{self, Align, Color32, Layout, Margin, Pos2, Rect, RichText, Sense, Shape, Stroke, Vec2};

use crate::i18n::{tr, trf};
use crate::ui::theme::{COLUMN_GAP, CONTROL_HEIGHT, ROW_GAP};
use crate::ui_kit::theme::*;
use crate::ui_kit::window::{open_folder, open_recycle_bin};

use super::browser::{Dialog, Dragged, LibraryDo, Target};
use super::library::{self, Asset, GameSel, LibFilter, LibSort, LibView};
use super::shortcuts::{self, Act};
use super::EditorApp;

const INSPECTOR_W: f32 = 280.0;
const TITLE_W: f32 = 136.0;
/// Chip de juego: alto, cuadrado de la inicial, aire y separación con el contador.
const GAME_CHIP_H: f32 = 30.0;
const GAME_SQ: f32 = 20.0;
const GAME_PAD_L: f32 = 5.0;
const GAME_PAD_R: f32 = 11.0;
const GAME_SQ_GAP: f32 = 7.0;
const GAME_COUNT_GAP: f32 = 6.0;
const GAME_GAP: f32 = 8.0;
const GAME_NAME_MAX: f32 = 120.0;
const GAMES_MORE_W: f32 = 84.0;

pub(super) fn draw(app: &mut EditorApp, ui: &mut egui::Ui) {
    if ui.input(|i| i.pointer.any_pressed()) {
        app.browser.focus = ui.rect_contains_pointer(ui.max_rect());
    }
    let mut actions: Vec<LibraryDo> = Vec::new();
    let prev_q = app.browser.query.clone();
    let prev_filter = app.browser.lib_filter.clone();
    let prev_facets = app.browser.facets.clone();
    let prev_sort = app.browser.lib_sort;
    let prev_view = app.browser.lib_view;

    let row_w = ui.available_width();
    let usable = (row_w - COLUMN_GAP).max(0.0);
    let details = app.prefs.lib_details;
    let insp_w = if details { INSPECTOR_W.min(usable * 0.36).clamp(200.0, INSPECTOR_W) } else { 0.0 };
    let center_w = if details { (usable - insp_w).max(160.0) } else { row_w };
    let header_h = CONTROL_HEIGHT;

    // Fila superior: título, filtro de texto e Importar.
    let import_label = tr!("Importar", "Import", "Importar");
    ui.allocate_ui_with_layout(Vec2::new(row_w, header_h), Layout::left_to_right(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.set_width(row_w);
        ui.allocate_ui_with_layout(Vec2::new(TITLE_W, header_h), Layout::left_to_right(Align::Center), |ui| {
            ui.set_width(TITLE_W);
            ui.add(egui::Label::new(RichText::new(tr!("Mis clips", "My clips", "Meus clipes")).family(bold()).size(17.0).color(text())).truncate());
        });
        ui.add_space(COLUMN_GAP);
        let import_w = button_width(ui, Some(Glyph::Plus), import_label);
        let search_w = (row_w - TITLE_W - COLUMN_GAP - import_w - 8.0).max(120.0);
        search_box(ui, app, search_w);
        ui.add_space(8.0);
        let key = shortcuts::short(&app.prefs.keys, Act::Import);
        let tip = trf!("Agregar videos de cualquier carpeta ({key})", "Add videos from any folder ({key})", "Adicionar vídeos de qualquer pasta ({key})");
        if icon_button(ui, Glyph::Plus, import_label, Kind::Secondary, Vec2::new(0.0, CONTROL_HEIGHT))
            .on_hover_text(tip)
            .clicked()
        {
            app.import_dialog();
        }
    });
    ui.add_space(ROW_GAP);
    let fecha_rect = controls_row(ui, app);
    ui.add_space(6.0);
    if games_row(ui, app, &mut actions) {
        ui.add_space(6.0);
    }
    folders_row(ui, app, &mut actions);
    let clip_days = app.catalog_view().clip_days.clone();

    // Pie: Papelera y espacio libre, siempre a la vista debajo de la grilla.
    egui::TopBottomPanel::bottom("lib_footer")
        .frame(egui::Frame::none().inner_margin(Margin { top: 4.0, bottom: 0.0, left: 0.0, right: 0.0 }))
        .show_separator_line(false)
        .show_inside(ui, |ui| {
            ui.add_space(4.0);
            divider(ui);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                if icon_button(
                    ui,
                    Glyph::Trash,
                    tr!("Papelera de reciclaje", "Recycle Bin", "Lixeira"),
                    Kind::Secondary,
                    Vec2::new(0.0, CONTROL_HEIGHT),
                )
                .on_hover_text(tr!("Abrir la Papelera de Windows", "Open the Windows Recycle Bin", "Abrir a Lixeira do Windows"))
                .clicked()
                {
                    open_recycle_bin();
                }
                if let Some(d) = app.disk_space {
                    let free = fmt_bytes(d.free as f64);
                    let total = fmt_bytes(d.total as f64);
                    ui.add(
                        egui::Label::new(
                            RichText::new(trf!("{free} libres de {total}", "{free} free of {total}", "{free} livres de {total}"))
                                .size(12.0)
                                .color(muted()),
                        )
                        .truncate(),
                    );
                }
            });
            ui.add_space(2.0);
        });

    let cols_h = ui.available_height().max(80.0);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.allocate_ui_with_layout(Vec2::new(center_w, cols_h), Layout::top_down(Align::Min), |ui| {
            ui.set_width(center_w);
            selection_bar(ui, app, &mut actions);
            app.draw_catalog_grid(ui, &mut actions);
        });
        if details {
            ui.add_space(COLUMN_GAP);
            ui.allocate_ui_with_layout(Vec2::new(insp_w, cols_h), Layout::top_down(Align::Min), |ui| {
                ui.set_width(insp_w);
                egui::ScrollArea::vertical()
                    .id_salt("lib_inspector_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| inspector(ui, app, &mut actions));
            });
        }
    });

    if let Some(anchor) = fecha_rect {
        calendar_popup(ui.ctx(), &mut app.browser, anchor, &clip_days);
    }

    if app.browser.query != prev_q || app.browser.lib_filter != prev_filter || app.browser.facets != prev_facets || app.browser.lib_sort != prev_sort {
        app.clear_shift_anchor();
        app.prune_catalog_selection();
    }
    if app.browser.lib_sort != prev_sort {
        app.prefs.lib_sort = app.browser.lib_sort;
        app.prefs.save();
    }
    if app.browser.lib_view != prev_view {
        app.prefs.lib_view = app.browser.lib_view;
        app.prefs.save();
    }
    app.finish_library_actions(actions);
}

/// Fila 1: tipo, Favoritos, Fecha con calendario, orden, vista, Detalles e Importar.
/// Devuelve el rect del botón «Fecha» para anclar el calendario.
fn controls_row(ui: &mut egui::Ui, app: &mut EditorApp) -> Option<Rect> {
    let counts = app.catalog_view().filter_counts;
    const TYPES: [LibFilter; 5] = [LibFilter::All, LibFilter::Clips, LibFilter::Imported, LibFilter::Exported, LibFilter::Edited];
    let mut new_filter: Option<LibFilter> = None;
    let mut toggle_fav = false;
    let mut toggle_details = false;
    let mut toggle_calendar = false;
    let mut clear_day = false;
    let off = library::local_offset_secs();
    let today = library::local_day(std::time::SystemTime::now(), off);
    let day_label = app.browser.facets.day.map(|d| library::day_chip_label(d, today));
    let mut fecha_rect: Option<Rect> = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
        for want in TYPES {
            let count = counts.for_filter(&want);
            let active = app.browser.lib_filter == want;
            if want != LibFilter::All && count == 0 {
                continue;
            }
            if chip(ui, want.label(), Some(count), active).clicked() && !active {
                new_filter = Some(want);
            }
        }
        if chip(ui, tr!("Favoritos", "Favorites", "Favoritos"), Some(counts.favorites), app.browser.facets.favorites).clicked() {
            toggle_fav = true;
        }
        let fecha_label = tr!("Fecha", "Date", "Data");
        let fecha_tip = tr!("Filtrar los clips por fecha", "Filter clips by date", "Filtrar os clipes por data");
        let fecha = icon_button(ui, Glyph::Calendar, fecha_label, Kind::Secondary, Vec2::new(0.0, CONTROL_HEIGHT)).on_hover_text(fecha_tip);
        fecha_rect = Some(fecha.rect);
        if fecha.clicked() {
            toggle_calendar = true;
        }
        if let Some(label) = &day_label {
            if day_filter_chip(ui, label) {
                clear_day = true;
            }
        }
        // El desplegable no siempre calcula bien si entra en la fila: si no cabe, se corta antes.
        if ui.available_size_before_wrap().x < 114.0 {
            ui.end_row();
        }
        egui::ComboBox::from_id_salt("lib_sort")
            .selected_text(app.browser.lib_sort.label())
            .width(112.0)
            .show_ui(ui, |ui| {
                for s in LibSort::CHOICES {
                    if ui.selectable_label(app.browser.lib_sort == s, s.label()).clicked() {
                        app.browser.lib_sort = s;
                    }
                }
            });
        view_selector(ui, app);
        let details = app.prefs.lib_details;
        let details_label = tr!("Detalles", "Details", "Detalhes");
        let details_tip = tr!("Mostrar u ocultar el panel de detalles", "Show or hide the details panel", "Mostrar ou ocultar o painel de detalhes");
        if button_sized(ui, details_label, if details { Kind::Secondary } else { Kind::Ghost }, Vec2::new(0.0, CONTROL_HEIGHT))
            .on_hover_text(details_tip)
            .clicked()
        {
            toggle_details = true;
        }
    });
    if let Some(f) = new_filter {
        app.browser.lib_filter = f;
        app.browser.set_scroll = Some(0.0);
    }
    if toggle_fav {
        app.browser.facets.favorites = !app.browser.facets.favorites;
        app.browser.set_scroll = Some(0.0);
    }
    if toggle_calendar {
        if app.browser.calendar_open {
            app.browser.calendar_open = false;
        } else {
            app.browser.calendar_open = true;
            app.browser.calendar_month = match app.browser.facets.day {
                Some(d) => (d.0, d.1),
                None => (today.0, today.1),
            };
        }
    }
    if clear_day {
        app.browser.facets.day = None;
        app.browser.calendar_open = false;
        app.browser.set_scroll = Some(0.0);
    }
    if toggle_details {
        app.prefs.lib_details = !app.prefs.lib_details;
        app.prefs.save();
    }
    fecha_rect
}

/// Chip del filtro por fecha: "25 dic" con una cruz para quitarlo.
fn day_filter_chip(ui: &mut egui::Ui, label: &str) -> bool {
    const H: f32 = 30.0;
    const PAD: f32 = 10.0;
    const ICON: f32 = 14.0;
    const GAP: f32 = 6.0;
    const X_W: f32 = 11.0;
    let t = crate::ui::theme::tokens();
    let g = ui.painter().layout_no_wrap(label.to_owned(), egui::FontId::new(13.0, bold()), Color32::PLACEHOLDER);
    let w = 2.0 * PAD + ICON + GAP + g.size().x + GAP + X_W;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, H), Sense::click());
    if ui.is_rect_visible(rect) {
        let radius = if t.finish == crate::ui::theme::SurfaceFinish::Brutalist { t.corner_radius_sm.min(2.0) } else { t.corner_radius_md.min(10.0) };
        let mut shapes = Vec::new();
        let fill = if resp.is_pointer_button_down_on() { t.control_hover } else { t.nav_active };
        shapes.push(Shape::rect_filled(rect, radius, fill));
        shapes.push(Shape::rect_stroke(rect.shrink(0.5), radius, Stroke::new(t.border_width.min(1.0), t.accent)));
        let cy = rect.center().y;
        shapes.extend(glyph(Glyph::Calendar, Pos2::new(rect.left() + PAD + ICON / 2.0, cy), ICON, t.accent));
        shapes.push(Shape::galley(Pos2::new(rect.left() + PAD + ICON + GAP, cy - g.size().y / 2.0), g, t.text_primary));
        let xc = Pos2::new(rect.right() - PAD - X_W / 2.0, cy);
        shapes.extend(glyph(Glyph::Close, xc, X_W, if resp.hovered() { t.text_primary } else { t.text_muted }));
        paint_pressed(ui, rect.center(), press(ui, &resp), PRESS_DEPTH, shapes);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tr!("Quitar el filtro de fecha", "Remove the date filter", "Remover o filtro de data"))
        .clicked()
}

/// Popup del calendario del filtro por fecha (lunes primero, días con clips marcados con un punto).
const CAL_W: f32 = 276.0;
const CAL_PAD: f32 = 12.0;
const CAL_HEADER_H: f32 = 34.0;
const CAL_WEEK_H: f32 = 22.0;
const CAL_CELL_W: f32 = (CAL_W - 2.0 * CAL_PAD) / 7.0;
const CAL_CELL_H: f32 = 32.0;
const CAL_H: f32 = CAL_PAD + CAL_HEADER_H + CAL_WEEK_H + 6.0 * CAL_CELL_H + CAL_PAD;

fn cal_nav(ui: &mut egui::Ui, rect: Rect, id: &'static str, g: Glyph, tip: &str) -> bool {
    let t = crate::ui::theme::tokens();
    let resp = ui.interact(rect, ui.id().with(id), Sense::click());
    if ui.is_rect_visible(rect) {
        let mut shapes = Vec::new();
        if resp.hovered() || resp.is_pointer_button_down_on() {
            shapes.push(Shape::rect_filled(rect, t.corner_radius_sm.min(8.0), if resp.is_pointer_button_down_on() { t.nav_active } else { t.control_hover }));
        }
        let col = if resp.hovered() { t.text_primary } else { t.text_secondary };
        shapes.extend(glyph(g, rect.center(), 14.0, col));
        paint_pressed(ui, rect.center(), press(ui, &resp), PRESS_DEPTH_ICON, shapes);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip).clicked()
}

fn calendar_popup(ctx: &egui::Context, b: &mut super::browser::Browser, anchor: Rect, clip_days: &HashSet<(i32, u32, u32)>) {
    if !b.calendar_open {
        return;
    }
    let off = library::local_offset_secs();
    let today = library::local_day(std::time::SystemTime::now(), off);
    let (year, month) = if b.calendar_month.1 == 0 { (today.0, today.1) } else { b.calendar_month };
    let screen = ctx.screen_rect();
    let x = anchor.left().min(screen.right() - CAL_W - 8.0).max(screen.left() + 8.0);
    let mut y = anchor.bottom() + 6.0;
    if y + CAL_H > screen.bottom() - 8.0 {
        y = (anchor.top() - CAL_H - 6.0).max(screen.top() + 8.0);
    }
    let t = crate::ui::theme::tokens();
    let mut chosen: Option<(i32, u32, u32)> = None;
    let mut nav: Option<(i32, u32)> = None;
    let area = egui::Area::new(egui::Id::new("lib_calendar"))
        .order(egui::Order::Foreground)
        .fixed_pos(Pos2::new(x, y))
        .fade_in(false)
        .show(ctx, |ui| {
            egui::Frame::none()
                .fill(t.overlay_fill)
                .stroke(Stroke::new(t.border_width, t.panel_stroke_top))
                .rounding(t.corner_radius_lg.min(14.0))
                .shadow(t.shadow_elevation_2)
                .inner_margin(Margin::same(0.0))
                .show(ui, |ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::new(CAL_W, CAL_H), Sense::hover());
                    let p = ui.painter().clone();
                    let hy = rect.top() + CAL_PAD + CAL_HEADER_H / 2.0;
                    let title = library::month_title(year, month);
                    p.text(Pos2::new(rect.center().x, hy), egui::Align2::CENTER_CENTER, title, egui::FontId::new(14.0, bold()), t.text_primary);
                    let prev = Rect::from_center_size(Pos2::new(rect.left() + CAL_PAD + 13.0, hy), Vec2::splat(28.0));
                    if cal_nav(ui, prev, "cal_prev", Glyph::ChevronLeft, tr!("Mes anterior", "Previous month", "Mês anterior")) {
                        nav = Some(library::shift_month(year, month, -1));
                    }
                    let next = Rect::from_center_size(Pos2::new(rect.right() - CAL_PAD - 13.0, hy), Vec2::splat(28.0));
                    if cal_nav(ui, next, "cal_next", Glyph::ChevronRight, tr!("Mes siguiente", "Next month", "Próximo mês")) {
                        nav = Some(library::shift_month(year, month, 1));
                    }
                    let week_y = rect.top() + CAL_PAD + CAL_HEADER_H + CAL_WEEK_H / 2.0;
                    for col in 0..7 {
                        let cx = rect.left() + CAL_PAD + col as f32 * CAL_CELL_W + CAL_CELL_W / 2.0;
                        p.text(Pos2::new(cx, week_y), egui::Align2::CENTER_CENTER, library::weekday_short(col as u32), egui::FontId::proportional(11.5), t.text_faint);
                    }
                    let cells = library::month_cells(year, month);
                    let grid_top = rect.top() + CAL_PAD + CAL_HEADER_H + CAL_WEEK_H;
                    for (i, cell) in cells.iter().enumerate() {
                        let Some(day) = cell else { continue };
                        let (col, row) = (i % 7, i / 7);
                        let cell_rect = Rect::from_min_size(
                            Pos2::new(rect.left() + CAL_PAD + col as f32 * CAL_CELL_W + 2.0, grid_top + row as f32 * CAL_CELL_H + 1.0),
                            Vec2::new(CAL_CELL_W - 4.0, CAL_CELL_H - 3.0),
                        );
                        let ymd = (year, month, *day);
                        let has = clip_days.contains(&ymd);
                        let sel = b.facets.day == Some(ymd);
                        let is_today = ymd == today;
                        let resp = ui.interact(cell_rect, ui.id().with(("cal_day", ymd)), if has { Sense::click() } else { Sense::hover() });
                        let down = resp.is_pointer_button_down_on();
                        let rad = t.corner_radius_sm.min(8.0);
                        let mut shapes = Vec::new();
                        let fill = if sel {
                            if down {
                                t.accent_hover
                            } else {
                                t.accent
                            }
                        } else if has && down {
                            t.nav_active
                        } else if has && resp.hovered() {
                            t.control_hover
                        } else {
                            Color32::TRANSPARENT
                        };
                        if fill != Color32::TRANSPARENT {
                            shapes.push(Shape::rect_filled(cell_rect, rad, fill));
                        }
                        if is_today && !sel {
                            shapes.push(Shape::rect_stroke(cell_rect.shrink(0.5), rad, Stroke::new(1.0_f32, t.accent)));
                        }
                        let fg = if sel {
                            t.on_accent
                        } else if has {
                            t.text_primary
                        } else {
                            t.text_faint
                        };
                        let font = egui::FontId::new(12.5, if sel || is_today { bold() } else { egui::FontFamily::Proportional });
                        let g = p.layout_no_wrap(day.to_string(), font, Color32::PLACEHOLDER);
                        let top = cell_rect.center().y - g.size().y / 2.0 - if has { 2.0 } else { 0.0 };
                        shapes.push(Shape::galley(Pos2::new(cell_rect.center().x - g.size().x / 2.0, top), g, fg));
                        if has {
                            let dot_c = Pos2::new(cell_rect.center().x, cell_rect.bottom() - 5.0);
                            shapes.push(Shape::circle_filled(dot_c, 1.6, if sel { t.on_accent } else { t.accent }));
                            paint_pressed(ui, cell_rect.center(), press(ui, &resp), PRESS_DEPTH_ICON, shapes);
                            let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                            if resp.clicked() {
                                chosen = Some(ymd);
                            }
                        } else {
                            p.extend(shapes);
                        }
                    }
                });
        });
    let pointer = ctx.input(|i| i.pointer.interact_pos());
    let clicked_outside = ctx.input(|i| i.pointer.any_click()) && pointer.is_some_and(|p| !area.response.rect.contains(p) && !anchor.contains(p));
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) || clicked_outside {
        b.calendar_open = false;
    }
    if let Some(d) = chosen {
        b.facets.day = Some(d);
        b.calendar_open = false;
        b.set_scroll = Some(0.0);
    }
    if let Some(m) = nav {
        b.calendar_month = m;
    }
}

/// Selector de vista de Mis clips (Cuadrícula / Lista / Bento) con íconos propios; la vista elegida se
/// guarda en editor.json y no toca la selección ni los filtros.
fn view_selector(ui: &mut egui::Ui, app: &mut EditorApp) {
    const BTN_W: f32 = 28.0;
    let h = CONTROL_HEIGHT;
    let (outer, _) = ui.allocate_exact_size(Vec2::new(BTN_W * LibView::CHOICES.len() as f32, h), Sense::hover());
    let t = crate::ui::theme::tokens();
    let rad = t.corner_radius_md.min(8.0);
    let stroke = if t.finish == crate::ui::theme::SurfaceFinish::Brutalist { t.border_width } else { t.border_width.min(1.0) };
    ui.painter().rect_filled(outer, rad, t.control_fill);
    ui.painter().rect_stroke(outer.shrink(0.5), rad, Stroke::new(stroke, t.panel_stroke_top));
    for (i, &v) in LibView::CHOICES.iter().enumerate() {
        let rect = Rect::from_min_size(Pos2::new(outer.left() + i as f32 * BTN_W, outer.top()), Vec2::new(BTN_W, h));
        let resp = ui.interact(rect, ui.id().with(("lib_view_btn", i)), Sense::click());
        let active = app.browser.lib_view == v;
        let mut shapes = Vec::new();
        if active {
            shapes.push(egui::Shape::rect_filled(rect.shrink(2.0), (rad - 1.0).max(2.0), t.seg_active));
        } else if resp.hovered() {
            shapes.push(egui::Shape::rect_filled(rect.shrink(2.0), (rad - 1.0).max(2.0), t.control_hover));
        }
        let col = if active { t.text_primary } else if resp.hovered() { t.text_secondary } else { t.text_muted };
        shapes.extend(glyph(v.glyph(), rect.center(), 15.0, col));
        paint_pressed(ui, rect.center(), press(ui, &resp), PRESS_DEPTH_ICON, shapes);
        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(v.label()).clicked() && !active {
            app.browser.lib_view = v;
            app.browser.set_scroll = Some(0.0);
        }
    }
}

struct GameItem {
    sel: GameSel,
    key: Option<String>,
    label: String,
    count: usize,
    active: bool,
    /// Carpeta de juego que representa (destino de arrastre y acciones de carpeta).
    folder: Option<library::Folder>,
}

fn game_chip_width(ui: &egui::Ui, label: &str, count: usize, active: bool) -> f32 {
    let font = if active { egui::FontId::new(13.0, bold()) } else { egui::FontId::proportional(13.0) };
    let g = one_line(ui.painter(), label.to_owned(), font, GAME_NAME_MAX);
    let c = ui.painter().layout_no_wrap(fmt_count(count), egui::FontId::proportional(12.0), Color32::PLACEHOLDER);
    (GAME_PAD_L + GAME_SQ + GAME_SQ_GAP + g.size().x + GAME_COUNT_GAP + c.size().x + GAME_PAD_R).max(56.0)
}

fn game_chip(ui: &mut egui::Ui, app: &mut EditorApp, it: &GameItem, width: f32, actions: &mut Vec<LibraryDo>) -> bool {
    let t = crate::ui::theme::tokens();
    let key = it.key.as_deref();
    let label = it.label.as_str();
    let active = it.active;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, GAME_CHIP_H), Sense::click());
    let dragged = Dragged::get(ui.ctx());
    let folder = it.folder.as_ref();
    let drop = dragged.as_ref().is_some_and(|d| folder.is_some_and(|f| d.from.as_ref() != Some(&f.path))) && resp.contains_pointer();
    if drop {
        if let Some(f) = folder {
            app.browser.target = Some(Target::Dir(Some(f.path.clone())));
            if let Some(d) = resp.dnd_release_payload::<Dragged>() {
                if d.from.as_ref() != Some(&f.path) {
                    actions.push(LibraryDo::Move(d.paths.clone(), f.path.clone()));
                }
            }
        }
    }
    let name = one_line(ui.painter(), label.to_owned(), if active { egui::FontId::new(13.0, bold()) } else { egui::FontId::proportional(13.0) }, GAME_NAME_MAX);
    let elided = name.elided;
    if ui.is_rect_visible(rect) {
        let radius = if t.finish == crate::ui::theme::SurfaceFinish::Brutalist { t.corner_radius_sm.min(2.0) } else { t.corner_radius_md.min(10.0) };
        let mut shapes = Vec::new();
        let fill = if active { t.nav_active } else if drop || resp.hovered() { t.control_hover } else { t.card_fill };
        shapes.push(egui::Shape::rect_filled(rect, radius, fill));
        let stroke = if drop { Stroke::new(2.0_f32, t.accent) } else if active { Stroke::new(t.border_width.min(1.0), t.accent) } else { Stroke::new(t.border_width.min(1.0), t.panel_stroke_top) };
        shapes.push(egui::Shape::rect_stroke(rect.shrink(0.5), radius, stroke));
        let sq = Rect::from_min_size(Pos2::new(rect.left() + GAME_PAD_L, rect.center().y - GAME_SQ / 2.0), Vec2::splat(GAME_SQ));
        let sq_rad = (radius * 0.6).min(6.0);
        if let Some(k) = key {
            shapes.push(egui::Shape::rect_filled(sq, sq_rad, game_color(k)));
            let initial = label.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().next().unwrap_or(c)).unwrap_or('?');
            let g = ui.painter().layout_no_wrap(initial.to_string(), egui::FontId::new(11.5, bold()), Color32::WHITE);
            shapes.push(egui::Shape::galley(sq.center() - g.size() / 2.0, g, Color32::WHITE));
        } else {
            shapes.push(egui::Shape::rect_filled(sq, sq_rad, t.control_hover));
            shapes.extend(glyph(Glyph::Minus, sq.center(), 10.0, t.text_muted));
        }
        let name_x = sq.right() + GAME_SQ_GAP;
        let fg = if active { t.nav_active_fg } else if resp.hovered() || drop { t.text_primary } else { t.text_secondary };
        shapes.push(egui::Shape::galley(Pos2::new(name_x, rect.center().y - name.size().y / 2.0), name, fg));
        let count_g = ui.painter().layout_no_wrap(fmt_count(it.count), egui::FontId::proportional(12.0), Color32::PLACEHOLDER);
        shapes.push(egui::Shape::galley(
            Pos2::new(rect.right() - GAME_PAD_R - count_g.size().x, rect.center().y - count_g.size().y / 2.0),
            count_g,
            if active { t.accent } else { t.text_faint },
        ));
        paint_pressed(ui, rect.center(), press(ui, &resp), PRESS_DEPTH, shapes);
    }
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let resp = if elided { resp.on_hover_text(label) } else { resp };
    if let Some(f) = folder {
        resp.context_menu(|ui| folder_menu(ui, f, actions));
    }
    resp.clicked()
}

/// Menú contextual de una carpeta (fila Carpetas, chip de juego o tarjeta): abrir, renombrar, Explorador y borrar.
fn folder_menu(ui: &mut egui::Ui, f: &library::Folder, actions: &mut Vec<LibraryDo>) {
    if ui.button(tr!("Abrir", "Open", "Abrir")).clicked() {
        actions.push(LibraryDo::Open(Some(f.path.clone())));
        ui.close_menu();
    }
    if ui.button(tr!("Cambiar el nombre…", "Rename…", "Renomear…")).clicked() {
        actions.push(LibraryDo::Dialog(Dialog::Name { name: f.name.clone(), files: Vec::new(), rename: Some(f.path.clone()), error: None }));
        ui.close_menu();
    }
    if ui.button(tr!("Abrir en el Explorador", "Open in File Explorer", "Abrir no Explorador")).clicked() {
        open_folder(&f.path);
        ui.close_menu();
    }
    ui.separator();
    if ui.button(RichText::new(tr!("Eliminar carpeta…", "Delete folder…", "Excluir pasta…")).color(danger())).clicked() {
        actions.push(LibraryDo::Dialog(Dialog::DeleteFolder(f.path.clone())));
        ui.close_menu();
    }
}

/// Fila 2: juegos con contador e inicial en un cuadrado de color; si no entran, van a «Más».
/// Cada juego con carpeta propia es también el destino de arrastre (y el menú contextual) de esa carpeta.
fn games_row(ui: &mut egui::Ui, app: &mut EditorApp, actions: &mut Vec<LibraryDo>) -> bool {
    let (games, no_game, selected) = {
        let v = app.catalog_view();
        (v.game_counts.games.clone(), v.game_counts.no_game, app.browser.facets.game.clone())
    };
    let folders = app.browser.folders.clone();
    let folder_for = |key: &str| folders.iter().find(|f| f.is_game && f.name.eq_ignore_ascii_case(key)).cloned();
    let mut items: Vec<GameItem> = Vec::new();
    for g in games {
        let sel = GameSel::Game(g.key.clone());
        let active = selected == sel;
        if g.count == 0 && !active {
            continue;
        }
        let folder = folder_for(&g.key);
        items.push(GameItem { sel, key: Some(g.key), label: g.name, count: g.count, active, folder });
    }
    if let GameSel::Game(k) = &selected {
        if !items.iter().any(|it| matches!(&it.sel, GameSel::Game(x) if x == k)) {
            let folder = folder_for(k);
            items.push(GameItem { sel: selected.clone(), key: Some(k.clone()), label: k.clone(), count: 0, active: true, folder });
        }
    }
    let no_active = selected == GameSel::NoGame;
    if no_game > 0 || no_active {
        items.push(GameItem {
            sel: GameSel::NoGame,
            key: None,
            label: tr!("Sin juego", "No game", "Sem jogo").into(),
            count: no_game,
            active: no_active,
            folder: None,
        });
    }
    if items.is_empty() {
        return false;
    }
    let avail = ui.available_width();
    let mut widths: Vec<f32> = items.iter().map(|it| game_chip_width(ui, &it.label, it.count, it.active)).collect();
    let total: f32 = widths.iter().sum::<f32>() + GAME_GAP * widths.len().saturating_sub(1) as f32;
    let fits_all = total <= avail;
    // Si la fila desborda y el juego elegido quedaba en «Más», se pasa al principio para que se vea y se pueda soltar.
    if !fits_all {
        if let Some(pos) = items.iter().position(|it| it.active) {
            if pos > 0 {
                let active = items.remove(pos);
                items.insert(0, active);
                widths = items.iter().map(|it| game_chip_width(ui, &it.label, it.count, it.active)).collect();
            }
        }
    }
    let mut chosen: Option<GameSel> = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = GAME_GAP;
        let mut pick = |item: &GameItem| {
            chosen = Some(if item.active { GameSel::Any } else { item.sel.clone() });
        };
        if fits_all {
            for (it, &w) in items.iter().zip(widths.iter()) {
                if game_chip(ui, app, it, w, actions) {
                    pick(it);
                }
            }
        } else {
            let mut used = 0.0;
            let mut fit = 0usize;
            for (i, &w) in widths.iter().enumerate() {
                let gap = if fit > 0 { GAME_GAP } else { 0.0 };
                if used + gap + w + GAME_GAP + GAMES_MORE_W <= avail {
                    used += gap + w;
                    fit = i + 1;
                } else {
                    break;
                }
            }
            for (it, &w) in items.iter().take(fit).zip(widths.iter()) {
                if game_chip(ui, app, it, w, actions) {
                    pick(it);
                }
            }
            egui::ComboBox::from_id_salt("lib_games_more")
                .selected_text(RichText::new(tr!("Más", "More", "Mais")).size(13.0))
                .width(GAMES_MORE_W)
                .show_ui(ui, |ui| {
                    egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
                        for it in &items[fit..] {
                            let text = format!("{} ({})", it.label, fmt_count(it.count));
                            if ui.selectable_label(it.active, text).clicked() {
                                pick(it);
                            }
                        }
                    });
                });
        }
    });
    if let Some(g) = chosen {
        app.browser.facets.game = g;
        app.browser.set_scroll = Some(0.0);
    }
    true
}

/// Alto del chip de carpeta, separación vertical entre filas y filas visibles antes de desplazarse.
const FOLDER_CHIP_H: f32 = 32.0;
const FOLDER_GAP: f32 = 6.0;
const FOLDER_ROWS: f32 = 3.0;

/// Carpetas en el bloque central: se tocan para filtrar y reciben clips arrastrados. Las que son de juego
/// no se repiten acá: las representa su chip en la fila de juegos. Si no queda ninguna, no se dibuja la fila.
fn folders_row(ui: &mut egui::Ui, app: &mut EditorApp, actions: &mut Vec<LibraryDo>) {
    let folders: Vec<_> = app.browser.folders.iter().filter(|f| !f.is_game).cloned().collect();
    if folders.is_empty() {
        return;
    }
    let counts = app.catalog_view().folder_counts.clone();
    caption(ui, tr!("Carpetas", "Folders", "Pastas"));
    let max_h = FOLDER_CHIP_H * FOLDER_ROWS + FOLDER_GAP * (FOLDER_ROWS - 1.0);
    egui::ScrollArea::vertical()
        .id_salt("lib_folders")
        .max_height(max_h)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(8.0, FOLDER_GAP);
                for f in &folders {
                    let n = counts.get(&f.path).copied().unwrap_or(0);
                    if folder_chip(ui, app, f, n, actions) {
                        if app.browser.facets.folder.as_deref() == Some(f.path.as_path()) {
                            app.browser.facets.folder = None;
                        } else {
                            app.browser.facets.folder = Some(f.path.clone());
                        }
                        app.browser.set_scroll = Some(0.0);
                    }
                }
            });
        });
    ui.add_space(6.0);
}

fn folder_chip(ui: &mut egui::Ui, app: &mut EditorApp, f: &library::Folder, count: usize, actions: &mut Vec<LibraryDo>) -> bool {
    const PAD: f32 = 11.0;
    let t = crate::ui::theme::tokens();
    let selected = app.browser.facets.folder.as_deref() == Some(f.path.as_path());
    let dragged = Dragged::get(ui.ctx());
    let font = if selected { egui::FontId::new(13.0, bold()) } else { egui::FontId::proportional(13.0) };
    let name = one_line(ui.painter(), f.name.clone(), font.clone(), 160.0);
    let name_w = name.size().x;
    let count_g = ui.painter().layout_no_wrap(fmt_count(count), egui::FontId::proportional(12.0), Color32::PLACEHOLDER);
    let w = (2.0 * PAD + 14.0 + 6.0 + name_w + 6.0 + count_g.size().x).max(72.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, FOLDER_CHIP_H), Sense::click());
    let drop = dragged.as_ref().is_some_and(|d| d.from.as_ref() != Some(&f.path)) && resp.contains_pointer();
    if drop {
        app.browser.target = Some(Target::Dir(Some(f.path.clone())));
        if let Some(d) = resp.dnd_release_payload::<Dragged>() {
            if d.from.as_ref() != Some(&f.path) {
                actions.push(LibraryDo::Move(d.paths.clone(), f.path.clone()));
            }
        }
    }
    if ui.is_rect_visible(rect) {
        let radius = if t.finish == crate::ui::theme::SurfaceFinish::Brutalist { t.corner_radius_sm.min(2.0) } else { t.corner_radius_md.min(10.0) };
        let mut shapes = Vec::new();
        let fill = if selected { t.nav_active } else if drop || resp.hovered() { t.control_hover } else { t.card_fill };
        shapes.push(egui::Shape::rect_filled(rect, radius, fill));
        let stroke = if drop { Stroke::new(2.0_f32, t.accent) } else { Stroke::new(t.border_width.min(1.0), t.panel_stroke_top) };
        shapes.push(egui::Shape::rect_stroke(rect.shrink(0.5), radius, stroke));
        let fg = if selected { t.nav_active_fg } else if resp.hovered() || drop { t.text_primary } else { t.text_secondary };
        let icon_col = if selected { t.nav_active_icon } else if drop { t.accent } else { t.text_muted };
        shapes.extend(glyph(Glyph::Folder, Pos2::new(rect.left() + PAD + 7.0, rect.center().y), 14.0, icon_col));
        let name_x = rect.left() + PAD + 14.0 + 6.0;
        shapes.push(egui::Shape::galley(Pos2::new(name_x, rect.center().y - name.size().y / 2.0), name.clone(), fg));
        shapes.push(egui::Shape::galley(
            Pos2::new(name_x + name_w + 6.0, rect.center().y - count_g.size().y / 2.0),
            count_g,
            if selected { t.accent } else { t.text_faint },
        ));
        paint_pressed(ui, rect.center(), press(ui, &resp), PRESS_DEPTH, shapes);
    }
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let resp = if name.elided { resp.on_hover_text(&f.name) } else { resp };
    resp.context_menu(|ui| folder_menu(ui, f, actions));
    resp.clicked()
}

fn search_box(ui: &mut egui::Ui, app: &mut EditorApp, width: f32) {
    let tok = crate::ui::theme::tokens();
    let find_key = shortcuts::short(&app.prefs.keys, Act::Find);
    let find_hint = trf!("Buscar ({find_key})", "Find ({find_key})", "Buscar ({find_key})");
    let edit = ui.add(
        egui::TextEdit::singleline(&mut app.browser.query)
            // egui suma el margen horizontal (10 + 10) al desired_width: se lo restamos para no pasarnos del ancho.
            .desired_width((width.max(120.0) - 20.0).max(40.0))
            .margin(egui::vec2(10.0, 7.0))
            .hint_text(RichText::new(find_hint).color(tok.text_secondary)),
    );
    if app.browser.find_focus {
        app.browser.find_focus = false;
        edit.request_focus();
    }
}

fn selection_bar(ui: &mut egui::Ui, app: &mut EditorApp, actions: &mut Vec<LibraryDo>) {
    let picked = app.selected_assets();
    if picked.is_empty() {
        return;
    }
    ui.horizontal(|ui| {
        let n = picked.len();
        let c = fmt_count(n);
        let label = match n {
            1 => tr!("1 elegido", "1 selected", "1 escolhido").to_string(),
            _ => trf!("{c} elegidos", "{c} selected", "{c} escolhidos"),
        };
        ui.label(RichText::new(label).size(12.5).color(muted()));
        ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
            if icon_only_button(ui, Glyph::Trash, Kind::Ghost, tr!("Eliminar (Supr)", "Delete (Del)", "Excluir (Del)")).clicked() {
                actions.push(super::browser::library_delete_dialog(picked.clone()));
            }
        });
    });
    ui.add_space(6.0);
}

fn inspector(ui: &mut egui::Ui, app: &mut EditorApp, actions: &mut Vec<LibraryDo>) {
    let w = ui.available_width().max(200.0);
    ui.set_width(w);
    let picked = app.selected_assets();
    if picked.is_empty() {
        ui.label(RichText::new(tr!("Elegí un clip para ver sus datos.", "Select a clip to see its details.", "Escolha um clipe para ver os detalhes.")).color(muted()));
        return;
    }
    if picked.len() > 1 {
        let c = fmt_count(picked.len());
        ui.label(RichText::new(trf!("{c} clips elegidos", "{c} clips selected", "{c} clipes escolhidos")).color(text()));
        ui.add_space(8.0);
        if icon_button(ui, Glyph::Plus, tr!("Agregar", "Add", "Adicionar"), Kind::Secondary, Vec2::new(w - 8.0, 0.0)).clicked() {
            actions.push(LibraryDo::Add(picked.clone()));
        }
        return;
    }
    let path = picked[0].clone();
    // El índice de la vista cacheada (O(1)) en vez de recorrer el catálogo y clonar el Asset por cuadro.
    // Solo si quedó fuera de lo visible (el cuadro en que cambió la búsqueda/filtro, antes de podar la
    // selección) se cae a la búsqueda de siempre.
    let asset = match app.catalog_view().by_path.get(&path) {
        Some(&idx) => app.catalog[idx].clone(),
        None => match app.catalog.iter().find(|a| a.path == path) {
            Some(a) => a.clone(),
            None => {
                ui.label(RichText::new(tr!("El archivo ya no está.", "The file is gone.", "O arquivo não está mais.")).color(muted()));
                return;
            }
        },
    };
    inspector_one(ui, app, &asset, actions);
}

fn inspector_one(ui: &mut egui::Ui, app: &mut EditorApp, asset: &Asset, actions: &mut Vec<LibraryDo>) {
    let w = ui.available_width().max(120.0) - 4.0;
    let thumb_h = (w * 9.0 / 16.0).round();
    let (rect, _resp) = ui.allocate_exact_size(Vec2::new(w, thumb_h), Sense::hover());
    let thumb = rect;
    let rad = crate::ui::theme::tokens().corner_radius_sm;
    ui.painter().rect_filled(thumb, rad, control());
    app.loader.want_cover(&asset.path, (asset.size, asset.modified));
    app.loader.want_strip(&asset.path);
    let info = app.loader.info.lock().unwrap();
    let detail = info.get(&asset.path);
    if let Some(t) = detail.and_then(|i| i.cover.as_ref()) {
        ui.painter().add(cover_shape(t.id(), thumb, rad));
    }
    let wave_slot = detail.and_then(|i| i.wave.as_ref()).is_some() && detail.and_then(|i| i.probe.as_ref()).is_some();
    if wave_slot {
        if let (Some(i), Some(wave)) = (detail, detail.and_then(|i| i.wave.as_ref())) {
            if let Some(pr) = i.probe.as_ref() {
                let wave_rect = Rect::from_min_max(Pos2::new(thumb.left(), thumb.bottom() + 8.0), Pos2::new(thumb.right(), thumb.bottom() + 36.0));
                draw_inspector_wave(ui.painter(), wave, wave_rect, pr.duration);
            }
        }
    }
    let frame_tex: Vec<_> = detail
        .map(|i| {
            i.thumbs
                .iter()
                .filter_map(|th| th.tex.as_ref().map(|t| (th.at, t.id())))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    drop(info);
    ui.add_space(if wave_slot { 36.0 } else { 8.0 });
    if !frame_tex.is_empty() {
        ui.label(
            RichText::new(tr!("Fotogramas", "Frames", "Quadros"))
                .size(12.5)
                .color(muted()),
        );
        ui.add_space(4.0);
        let n = frame_tex.len().min(8);
        let gap = 4.0_f32;
        let thumb_w = ((w - gap * (n as f32 - 1.0)).max(32.0) / n as f32).min(56.0);
        let thumb_h_frames = (thumb_w * 9.0 / 16.0).round();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for (_, tex_id) in frame_tex.iter().take(n) {
                let (r, _) = ui.allocate_exact_size(Vec2::new(thumb_w, thumb_h_frames), Sense::hover());
                ui.painter().image(
                    *tex_id,
                    r,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
        });
        ui.add_space(8.0);
    }

    // La estrella va primero desde la derecha: el nombre usa lo que queda y se corta con «…».
    ui.allocate_ui_with_layout(Vec2::new(w, 26.0), Layout::right_to_left(egui::Align::Center), |ui| {
        let fav = app.is_favorite(&asset.path);
        let tip = if fav {
            tr!("Quitar de favoritos", "Remove from favorites", "Remover dos favoritos")
        } else {
            tr!("Marcar favorito", "Mark favorite", "Marcar favorito")
        };
        let (rect, resp) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::click());
        if ui.is_rect_visible(rect) {
            let col = if fav { accent() } else if resp.hovered() { text() } else { muted() };
            let shapes = glyph(if fav { Glyph::StarFilled } else { Glyph::Star }, rect.center(), 17.0, col);
            paint_pressed(ui, rect.center(), press(ui, &resp), PRESS_DEPTH_ICON, shapes);
        }
        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip).clicked() {
            app.toggle_favorite(&asset.path);
        }
        ui.with_layout(Layout::left_to_right(egui::Align::Center), |ui| {
            ui.add(egui::Label::new(RichText::new(&asset.title).family(bold()).size(15.0).color(text())).truncate()).on_hover_text(&asset.title);
        });
    });
    ui.add_space(4.0);
    let mut rows: Vec<(&str, String)> = Vec::new();
    if let Some(pr) = app.loader.probe(&asset.path) {
        rows.push((tr!("Duración", "Duration", "Duração"), super::panels::fmt_len(pr.duration)));
        rows.push((tr!("Resolución", "Resolution", "Resolução"), format!("{}×{} · {:.0} fps", pr.width, pr.height, pr.fps())));
        let audio = if pr.audio.is_some() { tr!("1 pista", "1 track", "1 faixa") } else { tr!("Sin audio", "No audio", "Sem áudio") };
        rows.push((tr!("Audio", "Audio", "Áudio"), audio.to_string()));
    }
    let mut size = fmt_bytes(asset.size as f64);
    if asset.imported {
        size.push_str(tr!(" · importado", " · imported", " · importado"));
    }
    rows.push((tr!("Tamaño", "Size", "Tamanho"), size));
    if let Ok(stamp) = asset.path.metadata().and_then(|m| m.modified()) {
        rows.push((tr!("Fecha", "Date", "Data"), format_stamp(stamp)));
    }
    for (label, value) in rows {
        info_row(ui, w, label, &value);
    }
    ui.add_space(10.0);
    let path = asset.path.clone();
    let full = Vec2::new(w, 0.0);
    if icon_button(ui, Glyph::Plus, tr!("Agregar a la línea", "Add to timeline", "Adicionar à linha"), Kind::Secondary, full).clicked() {
        actions.push(LibraryDo::Add(vec![path.clone()]));
    }
    if icon_button(ui, Glyph::Scissors, tr!("Recortar y editar", "Trim and edit", "Recortar e editar"), Kind::Secondary, full).clicked() {
        actions.push(LibraryDo::AddEdit(vec![path.clone()]));
    }
    const PAIR_GAP: f32 = 8.0;
    let half = Vec2::new((w - PAIR_GAP) / 2.0, 0.0);
    let (copy, open) = (tr!("Copiar archivo", "Copy file", "Copiar arquivo"), tr!("Abrir carpeta", "Open folder", "Abrir pasta"));
    let mut file_buttons = |ui: &mut egui::Ui, size: Vec2| {
        if button_sized(ui, copy, Kind::Secondary, size).clicked() {
            actions.push(LibraryDo::Copy(vec![path.clone()]));
        }
        if let Some(parent) = path.parent() {
            if button_sized(ui, open, Kind::Secondary, size).clicked() {
                open_folder(parent);
            }
        }
    };
    // Uno al lado del otro solo si los dos textos entran enteros; si no, uno debajo del otro.
    let font = egui::TextStyle::Button.resolve(ui.style());
    let text_w = half.x - 2.0 * ui.spacing().button_padding.x;
    if [copy, open].iter().all(|t| !one_line(ui.painter(), t.to_string(), font.clone(), text_w).elided) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = PAIR_GAP;
            file_buttons(ui, half);
        });
    } else {
        file_buttons(ui, full);
    }
    ui.add_space(8.0);
    ui.label(
        RichText::new(tr!("Límite para Discord", "Discord size limit", "Limite para o Discord"))
            .size(12.0)
            .color(muted()),
    );
    ui.horizontal(|ui| {
        let sel = format!("{} MB", app.discord_copy_limit_mb);
        egui::ComboBox::from_id_salt("discord_copy_limit_lib")
            .selected_text(sel)
            .width(88.0)
            .show_ui(ui, |ui| {
                for mb in crate::discord::DISCORD_LIMITS_MB {
                    if ui.selectable_label(app.discord_copy_limit_mb == mb, format!("{mb} MB")).clicked() {
                        app.discord_copy_limit_mb = mb;
                    }
                }
            });
    });
    ui.add_space(4.0);
    let cap = app.discord_copy_cap_bytes();
    let limit_mb = app.discord_copy_limit_mb;
    if let Some((plan, _exact)) = app.discord_path_copy_estimate(&path) {
        let fits = plan.bytes as u64 <= cap;
        if !fits {
            ui.label(
                RichText::new(trf!(
                    "No entra en Discord ({} MB): se exportará «Por tamaño» al copiar.",
                    "Doesn't fit Discord ({} MB): exports “By size” when copying.",
                    "Não cabe no Discord ({} MB): exporta “Por tamanho” ao copiar.",
                    limit_mb
                ))
                .size(12.0)
                .color(danger()),
            );
        }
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
    } else if asset.size > cap {
        ui.label(
            RichText::new(trf!(
                "No entra en Discord ({} MB): se exportará «Por tamaño» al copiar.",
                "Doesn't fit Discord ({} MB): exports “By size” when copying.",
                "Não cabe no Discord ({} MB): exporta “Por tamanho” ao copiar.",
                limit_mb
            ))
            .size(12.0)
            .color(danger()),
        );
    }
    if button_sized(ui, tr!("Copiar para Discord", "Copy for Discord", "Copiar para o Discord"), Kind::Accent, full).clicked() {
        app.copy_for_discord(path.clone());
    }
}

/// Dato del clip: qué es a la izquierda y cuánto a la derecha.
fn info_row(ui: &mut egui::Ui, w: f32, label: &str, value: &str) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(w, 16.0), Sense::hover());
    let font = egui::FontId::proportional(12.5);
    let p = ui.painter();
    let label = p.text(r.left_center(), egui::Align2::LEFT_CENTER, label, font.clone(), muted());
    let value = one_line(p, value.to_owned(), font, r.right() - label.right() - 12.0);
    p.galley(Pos2::new(r.right() - value.size().x, r.center().y - value.size().y / 2.0), value, text());
}

fn draw_inspector_wave(painter: &egui::Painter, samples: &crate::clipcache::Wave, rect: Rect, duration_ns: i64) {
    if duration_ns <= 0 || rect.width() < 2.0 {
        return;
    }
    painter.rect_filled(rect, 4.0, control());
    let mid = rect.center().y;
    let half = rect.height() / 2.0 - 2.0;
    let stroke = Stroke::new(1.0_f32, crate::ui_kit::theme::wave());
    let w = rect.width();
    let mut x = rect.left();
    while x < rect.right() {
        let t0 = ((x - rect.left()) / w * duration_ns as f32) as i64;
        let t1 = ((x - rect.left() + 1.0) / w * duration_ns as f32) as i64;
        let (peak, _) = samples.range(t0, t1.max(t0 + 1));
        let h = (peak * half).max(0.5);
        painter.line_segment([Pos2::new(x, mid - h), Pos2::new(x, mid + h)], stroke);
        x += 1.0;
    }
}

fn format_stamp(stamp: std::time::SystemTime) -> String {
    let off = library::local_offset_secs_at(stamp);
    let (_, m, d) = library::local_day(stamp, off);
    let hm = library::fmt_local_hm(stamp, off);
    format!("{d}/{m} · {hm}")
}