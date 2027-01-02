//! Vista Salida: exportaciones recientes, peso y acciones (copiar, ver, carpeta, Discord manual).

use eframe::egui::{self, Align, Layout, RichText, Sense, Vec2};

use crate::i18n::{tr, trf};
use crate::ui::theme::{CONTROL_HEIGHT, ROW_GAP, SECTION_GAP};
use crate::ui_kit::theme::*;
use crate::ui_kit::window::open_folder;

use super::export::copy_feedback;
use super::library::{self, Asset};
use super::EditorApp;

const THUMB_W: f32 = 160.0;
/// Alto del título y la fila de datos de una exportación.
const META_H: f32 = 50.0;

pub(super) fn draw(app: &mut EditorApp, ui: &mut egui::Ui) {
    ui.vertical(|ui| {
        ui.add_space(ROW_GAP);
        ui.spacing_mut().item_spacing.y = 4.0;
        ui.label(RichText::new(tr!("Exportados", "Exported", "Exportados")).family(bold()).size(22.0).color(text()));
        let dir_txt = app.export_output_dir().display().to_string();
        ui.add(egui::Label::new(RichText::new(trf!("Carpeta: {}", "Folder: {}", "Pasta: {}", dir_txt)).size(12.5).color(muted())).truncate());
        let cap = app.discord_copy_cap_bytes();
        let limit_mb = app.discord_copy_limit_mb;
        ui.label(
            RichText::new(trf!(
                "Límite Discord en esta sesión: {} MB",
                "Discord limit this session: {} MB",
                "Limite do Discord nesta sessão: {} MB",
                limit_mb
            ))
            .size(12.5)
            .color(muted()),
        );
        ui.add_space(SECTION_GAP);

        if app.outbox_assets.is_empty() {
            empty_state(
                ui,
                Glyph::Export,
                tr!("No hay exportaciones todavía.", "No exports yet.", "Ainda não há exportações."),
                tr!(
                    "Cuando exportes un clip, va a aparecer acá.",
                    "When you export a clip, it will show up here.",
                    "Quando exportar um clipe, ele vai aparecer aqui."
                ),
            );
            return;
        }

        let rows: Vec<Asset> = app.outbox_assets.clone();
        for (i, asset) in rows.iter().enumerate() {
            crate::ui::widgets::glass_card(ui, |ui| export_row(ui, app, asset, cap, limit_mb));
            if i + 1 < rows.len() {
                ui.add_space(ROW_GAP);
            }
        }
        ui.add_space(ROW_GAP);
    });
}

#[derive(Clone, Copy)]
enum OutboxAction {
    Copy,
    Watch,
    Folder,
    Discord,
}

fn action_items(app: &EditorApp, file_size: u64) -> Vec<(String, Option<Glyph>, OutboxAction)> {
    let mb = (file_size as f64) / 1_000_000.0;
    let size_mb = if mb >= 10.0 { format!("{mb:.0}") } else { format!("{mb:.1}") };
    let copy_lbl = trf!(
        "Copiar archivo de {} MB",
        "Copy {} MB file",
        "Copiar arquivo de {} MB",
        size_mb
    );
    let mut items = vec![
        (copy_lbl, None, OutboxAction::Copy),
        (tr!("Ver video", "Watch video", "Ver vídeo").to_string(), None, OutboxAction::Watch),
        (
            tr!("Abrir carpeta", "Open folder", "Abrir pasta").to_string(),
            Some(Glyph::Folder),
            OutboxAction::Folder,
        ),
    ];
    if app.cfg.discord_enabled {
        items.push((
            tr!("Enviar a Discord", "Send to Discord", "Enviar ao Discord").to_string(),
            None,
            OutboxAction::Discord,
        ));
    }
    items
}

fn action_row_width(ui: &egui::Ui, items: &[(String, Option<Glyph>, OutboxAction)], gap: f32) -> f32 {
    items.iter().map(|(label, glyph, _)| button_width(ui, *glyph, label)).sum::<f32>()
        + gap * items.len().saturating_sub(1) as f32
}

fn export_thumb(ui: &mut egui::Ui, app: &mut EditorApp, asset: &Asset, thumb_h: f32, rad: f32, tok: &crate::ui::theme::ThemeTokens) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(THUMB_W, thumb_h), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, rad, control());
    app.loader.want_cover(&asset.path, (asset.size, asset.modified));
    if let Some(t) = app.loader.info.lock().unwrap().get(&asset.path).and_then(|i| i.cover.as_ref()) {
        p.add(cover_shape(t.id(), rect, rad));
    }
    p.rect_stroke(rect.shrink(0.5), rad, egui::Stroke::new(tok.border_width.max(1.0), tok.panel_stroke_bottom));
}

fn export_meta(ui: &mut egui::Ui, asset: &Asset, fits: bool, limit_mb: u32, tok: &crate::ui::theme::ThemeTokens) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        // La fila mide lo que su texto: con el alto de un botón, la etiqueta se estiraba.
        ui.spacing_mut().interact_size.y = 0.0;
        // Título y datos, centrados contra la miniatura.
        ui.add_space(((ui.available_height() - META_H) / 2.0).max(0.0));
        ui.add(
            egui::Label::new(RichText::new(&asset.title).family(bold()).size(15.0).color(text()))
                .truncate(),
        )
        .on_hover_text(&asset.title);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.label(RichText::new(fmt_bytes(asset.size as f64)).size(13.0).color(muted()));
            let badge_text = if fits {
                trf!(
                    "Entra en Discord ({} MB)",
                    "Fits Discord ({} MB)",
                    "Cabe no Discord ({} MB)",
                    limit_mb
                )
            } else {
                trf!(
                    "No entra en Discord ({} MB)",
                    "Doesn't fit Discord ({} MB)",
                    "Não cabe no Discord ({} MB)",
                    limit_mb
                )
            };
            badge(ui, &badge_text, if fits { tok.success } else { danger() });
            if let Some(src) = library::read_export_source_bytes(&asset.path) {
                if src > asset.size {
                    let pct = (1.0 - asset.size as f64 / src as f64) * 100.0;
                    if pct >= 0.5 {
                        badge(ui, &format!("{pct:.0}% {}", tr!("más liviano", "lighter", "mais leve")), accent());
                    }
                }
            }
        });
    });
}

fn run_actions(
    ui: &mut egui::Ui,
    app: &mut EditorApp,
    path: &std::path::Path,
    items: &[(String, Option<Glyph>, OutboxAction)],
) {
    for (label, glyph, action) in items {
        if crate::ui::widgets::glass_button(ui, *glyph, label, Kind::Secondary, Vec2::new(0.0, CONTROL_HEIGHT)).clicked() {
            match action {
                OutboxAction::Copy => app.set_message(Some(copy_feedback(crate::clipboard::copy_file(path), path.to_path_buf()))),
                OutboxAction::Watch => {
                    let _ = std::process::Command::new("explorer").arg(path).spawn();
                }
                OutboxAction::Folder => {
                    if let Some(d) = path.parent() {
                        open_folder(d);
                    }
                }
                OutboxAction::Discord => app.start_discord_upload(path.to_path_buf(), false),
            }
        }
    }
}

fn export_row(ui: &mut egui::Ui, app: &mut EditorApp, asset: &Asset, cap: u64, limit_mb: u32) {
    let fits = asset.size <= cap;
    let tok = crate::ui::theme::tokens();
    let thumb_h = (THUMB_W * 9.0 / 16.0).round();
    let rad = tok.corner_radius_md.min(12.0);
    let inner_w = ui.available_width();
    let gap = 16.0_f32;
    let btn_gap = 8.0_f32;
    let items = action_items(app, asset.size);
    let actions_w = action_row_width(ui, &items, btn_gap);
    // Si entra, miniatura a la izquierda, texto centrado y acciones en una sola fila a la derecha:
    // la tarjeta queda equilibrada y ocupa todo el ancho. Si no, las acciones bajan a su propia fila.
    let meta_min = 220.0;
    let inline = inner_w >= THUMB_W + gap * 2.0 + meta_min + actions_w;
    if inline {
        ui.allocate_ui_with_layout(egui::vec2(inner_w, thumb_h), Layout::left_to_right(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = gap;
            export_thumb(ui, app, asset, thumb_h, rad, &tok);
            let meta_w = (inner_w - THUMB_W - gap * 2.0 - actions_w).max(120.0);
            ui.allocate_ui_with_layout(egui::vec2(meta_w, thumb_h), Layout::left_to_right(Align::Center), |ui| {
                // Todo el lugar que queda, así las acciones van contra el borde derecho.
                ui.set_min_width(meta_w);
                export_meta(ui, asset, fits, limit_mb, &tok);
            });
            ui.allocate_ui_with_layout(egui::vec2(actions_w, thumb_h), Layout::left_to_right(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = btn_gap;
                run_actions(ui, app, &asset.path, &items);
            });
        });
    } else {
        ui.allocate_ui_with_layout(egui::vec2(inner_w, thumb_h), Layout::left_to_right(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = gap;
            export_thumb(ui, app, asset, thumb_h, rad, &tok);
            export_meta(ui, asset, fits, limit_mb, &tok);
        });
        ui.add_space(ROW_GAP);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = btn_gap;
            run_actions(ui, app, &asset.path, &items);
        });
    }
}
