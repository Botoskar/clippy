//! Vista Mis clips (Biblioteca): filtros, carpetas, grilla central e inspector del clip elegido.

use eframe::egui::{self, Align, Color32, Layout, Margin, Pos2, Rect, RichText, Sense, Stroke, Vec2};

use crate::i18n::{tr, trf};
use crate::ui::theme::{COLUMN_GAP, CONTROL_HEIGHT, ROW_GAP};
use crate::ui_kit::theme::*;
use crate::ui_kit::window::{open_folder, open_recycle_bin};

use super::browser::{Dragged, LibraryDo, Target};
use super::library::{self, Asset, LibFilter, LibSort};
use super::shortcuts::{self, Act};
use super::EditorApp;

const INSPECTOR_W: f32 = 280.0;
const TITLE_W: f32 = 136.0;
const HEADER_CONTROL_GAP: f32 = 7.0;
/// Si al buscador y los controles de arriba no les queda este ancho, orden e Importar bajan a una segunda fila.
const HEADER_COMPACT_W: f32 = 390.0;

pub(super) fn draw(app: &mut EditorApp, ui: &mut egui::Ui) {
    if ui.input(|i| i.pointer.any_pressed()) {
        app.browser.focus = ui.rect_contains_pointer(ui.max_rect());
    }
    let mut actions: Vec<LibraryDo> = Vec::new();
    let prev_q = app.browser.query.clone();
    let prev_filter = app.browser.lib_filter.clone();
    let prev_sort = app.browser.lib_sort;

    let row_w = ui.available_width();
    let usable = (row_w - COLUMN_GAP).max(0.0);
    let insp_w = INSPECTOR_W.min(usable * 0.36).clamp(200.0, INSPECTOR_W);
    let center_w = (usable - insp_w).max(160.0);
    let header_h = CONTROL_HEIGHT;
    let mid_w = (row_w - TITLE_W - 2.0 * COLUMN_GAP - insp_w).max(120.0);
    let compact_header = mid_w < HEADER_COMPACT_W;

    // Fila superior: título, buscador/controles y «Detalles» sobre la columna del inspector.
    ui.allocate_ui_with_layout(Vec2::new(row_w, header_h), Layout::left_to_right(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.set_width(row_w);
        ui.allocate_ui_with_layout(Vec2::new(TITLE_W, header_h), Layout::left_to_right(Align::Center), |ui| {
            ui.set_width(TITLE_W);
            ui.add(egui::Label::new(RichText::new(tr!("Mis clips", "My clips", "Meus clipes")).family(bold()).size(17.0).color(text())).truncate());
        });
        ui.add_space(COLUMN_GAP);
        ui.allocate_ui_with_layout(Vec2::new(mid_w, header_h), Layout::left_to_right(Align::Center), |ui| {
            ui.set_width(mid_w);
            if compact_header {
                search_box(ui, app, (mid_w - 2.0).max(100.0));
            } else {
                center_bar(ui, app);
            }
        });
        ui.add_space(COLUMN_GAP);
        ui.allocate_ui_with_layout(Vec2::new(insp_w, header_h), Layout::left_to_right(Align::Center), |ui| {
            ui.set_width(insp_w);
            ui.label(RichText::new(tr!("Detalles", "Details", "Detalhes")).family(bold()).size(17.0).color(text()));
        });
    });
    ui.add_space(ROW_GAP);
    filters_row(ui, app);
    ui.add_space(6.0);
    folders_row(ui, app, &mut actions);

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
            if compact_header {
                ui.allocate_ui_with_layout(Vec2::new(center_w, header_h), Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = HEADER_CONTROL_GAP;
                    sort_import_controls(ui, app);
                });
            }
            selection_bar(ui, app, &mut actions);
            egui::ScrollArea::vertical()
                .id_salt("lib_center_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| app.draw_catalog_grid(ui, &mut actions));
        });
        ui.add_space(COLUMN_GAP);
        ui.allocate_ui_with_layout(Vec2::new(insp_w, cols_h), Layout::top_down(Align::Min), |ui| {
            ui.set_width(insp_w);
            egui::ScrollArea::vertical()
                .id_salt("lib_inspector_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| inspector(ui, app, &mut actions));
        });
    });

    if app.browser.query != prev_q || app.browser.lib_filter != prev_filter || app.browser.lib_sort != prev_sort {
        app.clear_shift_anchor();
        app.prune_catalog_selection();
    }
    app.finish_library_actions(actions);
}

fn filters_row(ui: &mut egui::Ui, app: &mut EditorApp) {
    let (c_all, c_ed, c_imp, c_fav) = app.catalog_view().filter_counts;
    let items = [
        (LibFilter::All, tr!("Todos", "All", "Todos"), c_all),
        (LibFilter::Edited, tr!("Editados", "Edited", "Editados"), c_ed),
        (LibFilter::Imported, tr!("Importados", "Imported", "Importados"), c_imp),
        (LibFilter::Favorites, tr!("Favoritos", "Favorites", "Favoritos"), c_fav),
    ];
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
        for (want, label, count) in items {
            let active = matches!(
                (&app.browser.lib_filter, &want),
                (LibFilter::All, LibFilter::All)
                    | (LibFilter::Edited, LibFilter::Edited)
                    | (LibFilter::Imported, LibFilter::Imported)
                    | (LibFilter::Favorites, LibFilter::Favorites)
            );
            if chip(ui, label, Some(count), active).clicked() {
                app.browser.lib_filter = want;
                app.browser.set_scroll = Some(0.0);
            }
        }
    });
}

/// Alto del chip de carpeta, separación vertical entre filas y filas visibles antes de desplazarse.
const FOLDER_CHIP_H: f32 = 32.0;
const FOLDER_GAP: f32 = 6.0;
const FOLDER_ROWS: f32 = 3.0;

/// Carpetas en el bloque central: se tocan para filtrar y reciben clips arrastrados.
fn folders_row(ui: &mut egui::Ui, app: &mut EditorApp, actions: &mut Vec<LibraryDo>) {
    let folders = app.browser.folders.clone();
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
                        app.browser.lib_filter = LibFilter::Folder(f.path.clone());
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
    let selected = matches!(&app.browser.lib_filter, LibFilter::Folder(p) if p == &f.path);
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
    if name.elided {
        resp.on_hover_text(&f.name).clicked()
    } else {
        resp.clicked()
    }
}

fn search_box(ui: &mut egui::Ui, app: &mut EditorApp, width: f32) {
    let tok = crate::ui::theme::tokens();
    let find_key = shortcuts::short(&app.prefs.keys, Act::Find);
    let find_hint = trf!("Buscar ({find_key})", "Find ({find_key})", "Buscar ({find_key})");
    let edit = ui.add(
        egui::TextEdit::singleline(&mut app.browser.query)
            .desired_width(width.max(100.0))
            .margin(egui::vec2(10.0, 7.0))
            .hint_text(RichText::new(find_hint).color(tok.text_secondary)),
    );
    if app.browser.find_focus {
        app.browser.find_focus = false;
        edit.request_focus();
    }
}

fn sort_import_controls(ui: &mut egui::Ui, app: &mut EditorApp) {
    let key = shortcuts::short(&app.prefs.keys, Act::Import);
    let tip = trf!("Agregar videos de cualquier carpeta ({key})", "Add videos from any folder ({key})", "Adicionar vídeos de qualquer pasta ({key})");
    if icon_button(ui, Glyph::Plus, tr!("Importar", "Import", "Importar"), Kind::Secondary, Vec2::new(0.0, CONTROL_HEIGHT))
        .on_hover_text(tip)
        .clicked()
    {
        app.import_dialog();
    }
    egui::ComboBox::from_id_salt("lib_sort")
        .selected_text(app.browser.lib_sort.label())
        .width(160.0)
        .show_ui(ui, |ui| {
            for s in LibSort::CHOICES {
                if ui.selectable_label(app.browser.lib_sort == s, s.label()).clicked() {
                    app.browser.lib_sort = s;
                }
            }
        });
}

fn center_bar(ui: &mut egui::Ui, app: &mut EditorApp) {
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = HEADER_CONTROL_GAP;
        sort_import_controls(ui, app);
        let rest = ui.available_width().max(100.0);
        search_box(ui, app, rest);
    });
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
        let star = if fav { "★" } else { "☆" };
        let tip = if fav {
            tr!("Quitar de favoritos", "Remove from favorites", "Remover dos favoritos")
        } else {
            tr!("Marcar favorito", "Mark favorite", "Marcar favorito")
        };
        if ui
            .add(egui::Button::new(RichText::new(star).size(18.0).color(if fav { accent() } else { muted() })).frame(false))
            .on_hover_text(tip)
            .clicked()
        {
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