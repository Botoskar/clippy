//! Vista Salida: exportaciones recientes, peso y acciones (copiar, ver, carpeta, Discord manual).

use std::path::PathBuf;

use eframe::egui::{self, Color32, Pos2, Rect, RichText, Sense, Vec2};

use crate::i18n::{tr, trf};
use crate::ui_kit::theme::*;
use crate::ui_kit::window::open_folder;

use super::export::copy_feedback;
use super::library::{self, Asset};
use super::EditorApp;

const THUMB_W: f32 = 160.0;

pub(super) fn draw(app: &mut EditorApp, ui: &mut egui::Ui) {
    ui.vertical(|ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr!("Salida", "Outbox", "Saída")).family(bold()).size(20.0).color(text()));
            ui.add_space(12.0);
            let dir = app.export_output_dir();
            let dir_txt = dir.display().to_string();
            ui.label(
                RichText::new(trf!("Carpeta: {}", "Folder: {}", "Pasta: {}", dir_txt))
                    .size(12.0)
                    .color(muted()),
            );
        });
        ui.add_space(8.0);
        let cap = app.discord_copy_cap_bytes();
        let limit_mb = app.discord_copy_limit_mb;
        ui.label(
            RichText::new(trf!(
                "Límite Discord en esta sesión: {} MB",
                "Discord limit this session: {} MB",
                "Limite do Discord nesta sessão: {} MB",
                limit_mb
            ))
            .size(12.0)
            .color(muted()),
        );
        ui.add_space(10.0);

        if app.outbox_assets.is_empty() {
            ui.vertical_centered(|ui| {
                ui.add_space(ui.available_height() * 0.25);
                ui.label(RichText::new(tr!("No hay exportaciones todavía.", "No exports yet.", "Ainda não há exportações.")).color(muted()));
                ui.add_space(6.0);
                ui.label(
                    RichText::new(tr!(
                        "Cuando exportes un clip, va a aparecer acá.",
                        "When you export a clip, it will show up here.",
                        "Quando exportar um clipe, ele vai aparecer aqui."
                    ))
                    .color(muted())
                    .size(12.0),
                );
            });
            return;
        }

        let rows: Vec<Asset> = app.outbox_assets.clone();
        egui::ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
            for asset in &rows {
                export_row(ui, app, asset, cap, limit_mb);
                ui.add_space(6.0);
            }
        });
    });
}

fn export_row(ui: &mut egui::Ui, app: &mut EditorApp, asset: &Asset, cap: u64, limit_mb: u32) {
    let fits = asset.size <= cap;
    let thumb_h = (THUMB_W * 9.0 / 16.0).round();
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(THUMB_W, thumb_h), Sense::hover());
        ui.painter().rect_filled(rect, 6.0, control());
        app.loader.want_cover(&asset.path, (asset.size, asset.modified));
        if let Some(t) = app.loader.info.lock().unwrap().get(&asset.path).and_then(|i| i.cover.as_ref()) {
            ui.painter().image(t.id(), rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
        }
        ui.add_space(12.0);
        ui.vertical(|ui| {
            ui.set_width(ui.available_width().max(200.0));
            ui.label(RichText::new(&asset.title).size(15.0).color(text()));
            ui.add_space(4.0);
            let size_txt = fmt_bytes(asset.size as f64);
            ui.label(RichText::new(size_txt).size(13.0).color(muted()));
            if let Some(src) = library::read_export_source_bytes(&asset.path) {
                if src > asset.size {
                    let pct = (1.0 - asset.size as f64 / src as f64) * 100.0;
                    if pct >= 0.5 {
                        let pct = format!("{pct:.0}");
                        ui.label(
                            RichText::new(trf!(
                                "{pct}% más liviano que el original",
                                "{pct}% lighter than the original",
                                "{pct}% mais leve que o original"
                            ))
                            .size(12.0)
                            .color(accent()),
                        );
                    }
                }
            }
            let badge = if fits {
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
            ui.label(RichText::new(badge).size(12.0).color(if fits { accent() } else { danger() }));
            ui.add_space(8.0);
            action_buttons(ui, app, asset.path.clone(), asset.size);
        });
    });
    ui.separator();
}

fn action_buttons(ui: &mut egui::Ui, app: &mut EditorApp, path: PathBuf, file_size: u64) {
    let mb = (file_size as f64) / 1_000_000.0;
    let size_mb = if mb >= 10.0 { format!("{mb:.0}") } else { format!("{mb:.1}") };
    let copy_lbl = trf!(
        "Copiar archivo de {} MB",
        "Copy {} MB file",
        "Copiar arquivo de {} MB",
        size_mb
    );
    ui.horizontal_wrapped(|ui| {
        if button(ui, &copy_lbl, Kind::Secondary).clicked() {
            app.set_message(Some(copy_feedback(crate::clipboard::copy_file(&path), path.clone())));
        }
        if button(ui, tr!("Ver video", "Watch video", "Ver vídeo"), Kind::Secondary).clicked() {
            let _ = std::process::Command::new("explorer").arg(&path).spawn();
        }
        if icon_button(ui, Glyph::Folder, tr!("Abrir carpeta", "Open folder", "Abrir pasta"), Kind::Secondary, Vec2::ZERO).clicked() {
            if let Some(d) = path.parent() {
                open_folder(d);
            }
        }
        if app.cfg.discord_enabled && button(ui, tr!("Enviar a Discord", "Send to Discord", "Enviar ao Discord"), Kind::Secondary).clicked() {
            app.start_discord_upload(path, false);
        }
    });
}