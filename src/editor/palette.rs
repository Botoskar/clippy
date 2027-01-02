//! Paleta de búsqueda global (Ctrl+K / Cmd+K): clips, juegos y acciones.
//! Se abre desde cualquier vista del editor y también desde Ajustes (donde elegir algo abre el editor).
//! No anima: se dispara con teclado y se usa decenas de veces por día.

use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use eframe::egui::{self, Align, Align2, Color32, FontId, Layout, Margin, Pos2, Rect, RichText, Sense, Shape, Stroke, Vec2};

use crate::i18n::{tr, trf};
use crate::ui_kit::theme::*;

use super::library::{self, Asset, Loader};

/// Cuántos clips muestra como mucho la paleta.
pub const MAX_CLIPS: usize = 8;
const PANEL_W: f32 = 600.0;
const INPUT_H: f32 = 52.0;
const ROW_CLIP: f32 = 50.0;
const ROW_SMALL: f32 = 36.0;
const HEADER_H: f32 = 26.0;
const FOOTER_H: f32 = 30.0;

/// Desde dónde se abre la paleta: en Ajustes lo elegido abre el editor.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Place {
    Editor,
    Settings,
}

/// Acciones globales que se pueden buscar y ejecutar desde la paleta.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    GoLibrary,
    GoEdit,
    GoOutbox,
    OpenSettings,
    OpenFolder,
    Import,
    SaveClip,
    Help,
}

impl Action {
    pub fn label(self) -> &'static str {
        match self {
            Action::GoLibrary => tr!("Ir a Mis clips", "Go to My clips", "Ir para Meus clipes"),
            Action::GoEdit => tr!("Ir a Editar", "Go to Edit", "Ir para Editar"),
            Action::GoOutbox => tr!("Ir a Exportados", "Go to Exported", "Ir para Exportados"),
            Action::OpenSettings => tr!("Abrir Ajustes", "Open Settings", "Abrir Ajustes"),
            Action::OpenFolder => tr!("Abrir la carpeta de clips", "Open the clips folder", "Abrir a pasta de clipes"),
            Action::Import => tr!("Importar videos", "Import videos", "Importar vídeos"),
            Action::SaveClip => tr!("Guardar clip", "Save clip", "Salvar clipe"),
            Action::Help => tr!("Atajos y ayuda", "Shortcuts and help", "Atalhos e ajuda"),
        }
    }

    fn glyph(self) -> Glyph {
        match self {
            Action::GoLibrary => Glyph::Film,
            Action::GoEdit => Glyph::Scissors,
            Action::GoOutbox => Glyph::Export,
            Action::OpenSettings => Glyph::Gear,
            Action::OpenFolder => Glyph::Folder,
            Action::Import => Glyph::Plus,
            Action::SaveClip => Glyph::Save,
            Action::Help => Glyph::Keyboard,
        }
    }
}

/// Acciones disponibles según la ventana; en Ajustes las de navegación abren el editor.
/// "Guardar clip" solo se ofrece si la grabadora está activa (cerrada o en pausa fallaría en silencio).
pub fn action_list(place: Place, save_clip_available: bool) -> Vec<Action> {
    match place {
        Place::Editor => {
            let mut out = vec![
                Action::GoLibrary,
                Action::GoEdit,
                Action::GoOutbox,
                Action::OpenSettings,
                Action::Import,
            ];
            if save_clip_available {
                out.push(Action::SaveClip);
            }
            out.extend([Action::Help, Action::OpenFolder]);
            out
        }
        Place::Settings => vec![Action::GoLibrary, Action::GoEdit, Action::GoOutbox, Action::OpenFolder],
    }
}

/// Una fila de resultado de la paleta.
#[derive(Clone, Debug)]
pub enum Item {
    Clip { path: PathBuf, title: String, game: Option<String>, imported: bool, export_only: bool, size: u64, modified: SystemTime },
    Game { key: String, name: String, count: usize },
    Action(Action),
}

/// Lo que eligió el usuario en la paleta.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Chosen {
    Clip { path: PathBuf, export_only: bool },
    Game { key: String },
    Action(Action),
}

impl Item {
    fn chosen(&self) -> Chosen {
        match self {
            Item::Clip { path, export_only, .. } => Chosen::Clip { path: path.clone(), export_only: *export_only },
            Item::Game { key, .. } => Chosen::Game { key: key.clone() },
            Item::Action(a) => Chosen::Action(*a),
        }
    }
}

/// Puntaje de coincidencia (menor es mejor): 0 exacto, 1 prefijo, 2 empieza una palabra, 3 contiene.
/// No distingue mayúsculas ni acentos. `q` tiene que venir ya plegada con `library::fold_search`.
pub fn text_rank(text: &str, q: &str) -> Option<u8> {
    if q.is_empty() {
        return Some(0);
    }
    let t = library::fold_search(text);
    if t == q {
        Some(0)
    } else if t.starts_with(q) {
        Some(1)
    } else if t.split(|c: char| !c.is_alphanumeric()).any(|w| !w.is_empty() && w.starts_with(q)) {
        Some(2)
    } else if t.contains(q) {
        Some(3)
    } else {
        None
    }
}

/// Clips que coinciden con la búsqueda, ordenados por relevancia y luego por más recientes.
/// Sin texto, devuelve los más recientes (hasta `limit`). Vacío si nada coincide.
pub fn search_clips(assets: &[Asset], query: &str, limit: usize) -> Vec<usize> {
    let q = library::fold_search(query.trim());
    let mut hits: Vec<(usize, u8, SystemTime, String, String)> = Vec::new();
    for (i, a) in assets.iter().enumerate() {
        let rank = if q.is_empty() {
            0
        } else {
            let file = a.path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            let title_r = text_rank(&a.title, &q);
            let file_r = text_rank(file, &q).map(|r| r.saturating_add(4));
            match (title_r, file_r) {
                (Some(x), Some(y)) => x.min(y),
                (Some(x), None) => x,
                (None, Some(y)) => y,
                (None, None) => continue,
            }
        };
        hits.push((i, rank, a.modified, library::fold_search(&a.title), a.path.to_string_lossy().to_lowercase()));
    }
    if q.is_empty() {
        hits.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.3.cmp(&b.3)).then_with(|| a.4.cmp(&b.4)));
    } else {
        hits.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| b.2.cmp(&a.2)).then_with(|| a.3.cmp(&b.3)).then_with(|| a.4.cmp(&b.4)));
    }
    hits.into_iter().take(limit).map(|h| h.0).collect()
}

/// Juegos distintos del catálogo que coinciden con la búsqueda: (clave en minúsculas, nombre, clips).
pub fn search_games(assets: &[Asset], query: &str) -> Vec<(String, String, usize)> {
    let mut map: HashMap<String, (String, usize)> = HashMap::new();
    for a in assets {
        if let Some(g) = &a.game {
            let key = g.to_lowercase();
            let e = map.entry(key).or_insert_with(|| (g.clone(), 0));
            e.1 += 1;
        }
    }
    let q = library::fold_search(query.trim());
    let mut rows: Vec<(String, String, usize, u8)> = map
        .into_iter()
        .filter_map(|(key, (name, count))| {
            let rank = if q.is_empty() { Some(0) } else { text_rank(&name, &q) }?;
            Some((key, name, count, rank))
        })
        .collect();
    rows.sort_by(|a, b| {
        a.3.cmp(&b.3)
            .then_with(|| b.2.cmp(&a.2))
            .then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase()))
            .then_with(|| a.0.cmp(&b.0))
    });
    rows.into_iter().map(|(k, n, c, _)| (k, n, c)).collect()
}

/// Acciones que coinciden con la búsqueda (sin texto: todas las de ese lugar, en orden fijo).
pub fn search_actions(place: Place, query: &str, save_clip_available: bool) -> Vec<Action> {
    let q = library::fold_search(query.trim());
    let mut rows: Vec<(Action, u8, usize)> = action_list(place, save_clip_available)
        .into_iter()
        .enumerate()
        .filter_map(|(i, a)| {
            let rank = if q.is_empty() { Some(0) } else { text_rank(a.label(), &q) }?;
            Some((a, rank, i))
        })
        .collect();
    rows.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.2.cmp(&b.2)));
    rows.into_iter().map(|r| r.0).collect()
}

/// Arma todas las filas: clips (hasta 8), juegos y acciones, en ese orden.
pub fn build_items(assets: &[Asset], query: &str, place: Place, save_clip_available: bool) -> Vec<Item> {
    let mut items = Vec::new();
    for i in search_clips(assets, query, MAX_CLIPS) {
        let a = &assets[i];
        items.push(Item::Clip {
            path: a.path.clone(),
            title: a.title.clone(),
            game: a.game.clone(),
            imported: a.imported,
            export_only: a.export_only,
            size: a.size,
            modified: a.modified,
        });
    }
    for (key, name, count) in search_games(assets, query) {
        items.push(Item::Game { key, name, count });
    }
    for a in search_actions(place, query, save_clip_available) {
        items.push(Item::Action(a));
    }
    items
}

fn edit_id() -> egui::Id {
    egui::Id::new("palette_query")
}

/// Estado de la paleta (abierta o cerrada, texto escrito, fila elegida y resultados cacheados).
#[derive(Default)]
pub struct Palette {
    pub active: bool,
    query: String,
    sel: usize,
    focus: bool,
    scroll_sel: bool,
    last_query: String,
    cache_key: Option<u64>,
    items: Vec<Item>,
}

impl Palette {
    pub fn open(&mut self) {
        self.active = true;
        self.query.clear();
        self.last_query.clear();
        self.sel = 0;
        self.focus = true;
        self.scroll_sel = false;
        self.cache_key = None;
        self.items.clear();
    }

    pub fn close(&mut self, ctx: &egui::Context) {
        if !self.active {
            return;
        }
        self.active = false;
        self.focus = false;
        self.scroll_sel = false;
        // Soltar el foco del campo para que los atajos del editor vuelvan enseguida.
        ctx.memory_mut(|m| m.stop_text_input());
    }
}

fn section_header(ui: &mut egui::Ui, width: f32, text: &str) {
    let tok = crate::ui::theme::tokens();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, HEADER_H), Sense::hover());
    ui.painter().text(
        Pos2::new(rect.left() + 18.0, rect.center().y + 2.0),
        Align2::LEFT_CENTER,
        text,
        FontId::new(11.5, bold()),
        tok.text_faint,
    );
}

fn clip_meta(game: Option<&str>, imported: bool, size: u64, modified: SystemTime) -> String {
    let who = match game {
        Some(g) => g.to_string(),
        None if imported => tr!("Importado", "Imported", "Importado").to_string(),
        None => tr!("Sin juego", "No game", "Sem jogo").to_string(),
    };
    let off = library::local_offset_secs();
    let (_, m, d) = library::local_day(modified, off);
    let hm = library::fmt_local_hm(modified, off);
    format!("{who} · {d}/{m} {hm} · {}", fmt_bytes(size as f64))
}

#[allow(clippy::too_many_arguments)]
fn clip_row(
    ui: &mut egui::Ui,
    width: f32,
    path: &Path,
    title: &str,
    game: Option<&str>,
    imported: bool,
    size: u64,
    modified: SystemTime,
    selected: bool,
    scroll_to: bool,
    loader: Option<&Loader>,
) -> bool {
    let tok = crate::ui::theme::tokens();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, ROW_CLIP), Sense::click());
    if scroll_to {
        ui.scroll_to_rect(rect, Some(Align::Center));
    }
    if ui.is_rect_visible(rect) {
        let bg_rect = rect.shrink2(Vec2::new(8.0, 2.0));
        let rad = tok.corner_radius_md.min(10.0);
        let mut shapes = Vec::new();
        if selected {
            shapes.push(Shape::rect_filled(bg_rect, rad, tok.nav_active));
            shapes.push(Shape::rect_stroke(bg_rect.shrink(0.5), rad, Stroke::new(tok.border_width.min(1.0), tok.panel_stroke_top)));
        } else if resp.hovered() || resp.is_pointer_button_down_on() {
            shapes.push(Shape::rect_filled(bg_rect, rad, tok.control_hover));
        }
        let thumb = Rect::from_min_size(Pos2::new(bg_rect.left() + 8.0, rect.center().y - 18.0), Vec2::new(64.0, 36.0));
        let thumb_rad = tok.corner_radius_sm.min(6.0);
        let (cover, dur) = loader.map_or((None, None), |l| l.cover_and_duration(path));
        if let Some(tex) = cover {
            shapes.push(cover_shape(tex, thumb, thumb_rad));
        } else {
            shapes.push(Shape::rect_filled(thumb, thumb_rad, tok.control_fill));
            shapes.extend(glyph(Glyph::Film, thumb.center(), 16.0, tok.text_muted));
        }
        if let Some(d) = dur.filter(|d| *d > 0) {
            let badge_text = fmt_clock((d / 10_000_000).max(0) as u64);
            let bg = ui.painter().layout_no_wrap(badge_text, FontId::new(10.0, bold()), Color32::PLACEHOLDER);
            let badge = Rect::from_min_size(
                Pos2::new(thumb.right() - bg.size().x - 10.0, thumb.bottom() - bg.size().y - 6.0),
                bg.size() + Vec2::new(8.0, 4.0),
            );
            shapes.push(Shape::rect_filled(badge, 3.0, BADGE));
            shapes.push(Shape::galley(Pos2::new(badge.left() + 4.0, badge.top() + 2.0), bg, WHITE));
        }
        let text_x = thumb.right() + 12.0;
        let right_reserve = if selected { 58.0 } else { 12.0 };
        let text_w = (bg_rect.right() - right_reserve - text_x).max(40.0);
        let title_g = one_line(ui.painter(), title.to_owned(), FontId::new(13.5, bold()), text_w);
        shapes.push(Shape::galley(Pos2::new(text_x, rect.center().y - 15.0), title_g, tok.text_primary));
        let meta_g = one_line(ui.painter(), clip_meta(game, imported, size, modified), FontId::proportional(11.5), text_w);
        shapes.push(Shape::galley(Pos2::new(text_x, rect.center().y + 3.0), meta_g, tok.text_faint));
        if selected {
            let kr = Rect::from_center_size(Pos2::new(bg_rect.right() - 12.0 - 21.0, rect.center().y), Vec2::new(42.0, 20.0));
            shapes.push(Shape::rect_filled(kr, 5.0, tok.control_fill));
            shapes.push(Shape::rect_stroke(kr.shrink(0.5), 5.0, Stroke::new(1.0_f32, tok.panel_stroke_top)));
            let g = ui.painter().layout_no_wrap(tr!("Enter", "Enter", "Enter").to_string(), FontId::new(10.0, bold()), Color32::PLACEHOLDER);
            shapes.push(Shape::galley(Pos2::new(kr.center().x - g.size().x / 2.0, kr.center().y - g.size().y / 2.0), g, tok.text_muted));
        }
        paint_pressed(ui, rect.center(), press(ui, &resp), PRESS_DEPTH, shapes);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

fn game_row(ui: &mut egui::Ui, width: f32, key: &str, name: &str, count: usize, selected: bool, scroll_to: bool) -> bool {
    let tok = crate::ui::theme::tokens();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, ROW_SMALL), Sense::click());
    if scroll_to {
        ui.scroll_to_rect(rect, Some(Align::Center));
    }
    if ui.is_rect_visible(rect) {
        let bg_rect = rect.shrink2(Vec2::new(8.0, 1.0));
        let rad = tok.corner_radius_md.min(10.0);
        let mut shapes = Vec::new();
        if selected {
            shapes.push(Shape::rect_filled(bg_rect, rad, tok.nav_active));
            shapes.push(Shape::rect_stroke(bg_rect.shrink(0.5), rad, Stroke::new(tok.border_width.min(1.0), tok.panel_stroke_top)));
        } else if resp.hovered() || resp.is_pointer_button_down_on() {
            shapes.push(Shape::rect_filled(bg_rect, rad, tok.control_hover));
        }
        let sq = Rect::from_center_size(Pos2::new(bg_rect.left() + 8.0 + 14.0, rect.center().y), Vec2::splat(26.0));
        let sq_rad = tok.corner_radius_sm.min(6.0);
        shapes.push(Shape::rect_filled(sq, sq_rad, game_color(key)));
        let initial = name.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().next().unwrap_or(c)).unwrap_or('?');
        let ig = ui.painter().layout_no_wrap(initial.to_string(), FontId::new(12.0, bold()), Color32::PLACEHOLDER);
        shapes.push(Shape::galley(sq.center() - ig.size() / 2.0, ig, WHITE));
        let text_x = sq.right() + 10.0;
        let count_g = ui.painter().layout_no_wrap(fmt_count(count), FontId::proportional(12.0), Color32::PLACEHOLDER);
        let count_x = bg_rect.right() - 12.0 - count_g.size().x;
        shapes.push(Shape::galley(Pos2::new(count_x, rect.center().y - count_g.size().y / 2.0), count_g, tok.text_faint));
        let name_g = one_line(ui.painter(), name.to_owned(), FontId::proportional(13.5), (count_x - 12.0 - text_x).max(40.0));
        shapes.push(Shape::galley(Pos2::new(text_x, rect.center().y - name_g.size().y / 2.0), name_g, tok.text_primary));
        paint_pressed(ui, rect.center(), press(ui, &resp), PRESS_DEPTH, shapes);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

fn action_row(ui: &mut egui::Ui, width: f32, action: Action, selected: bool, scroll_to: bool) -> bool {
    let tok = crate::ui::theme::tokens();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, ROW_SMALL), Sense::click());
    if scroll_to {
        ui.scroll_to_rect(rect, Some(Align::Center));
    }
    if ui.is_rect_visible(rect) {
        let bg_rect = rect.shrink2(Vec2::new(8.0, 1.0));
        let rad = tok.corner_radius_md.min(10.0);
        let mut shapes = Vec::new();
        if selected {
            shapes.push(Shape::rect_filled(bg_rect, rad, tok.nav_active));
            shapes.push(Shape::rect_stroke(bg_rect.shrink(0.5), rad, Stroke::new(tok.border_width.min(1.0), tok.panel_stroke_top)));
        } else if resp.hovered() || resp.is_pointer_button_down_on() {
            shapes.push(Shape::rect_filled(bg_rect, rad, tok.control_hover));
        }
        let icon_x = bg_rect.left() + 18.0;
        shapes.extend(glyph(action.glyph(), Pos2::new(icon_x, rect.center().y), 15.0, if selected { tok.accent } else { tok.text_muted }));
        let text_x = icon_x + 20.0;
        let right_reserve = if selected { 58.0 } else { 12.0 };
        let text_w = (bg_rect.right() - right_reserve - text_x).max(40.0);
        let g = one_line(ui.painter(), action.label().to_owned(), FontId::proportional(13.5), text_w);
        shapes.push(Shape::galley(Pos2::new(text_x, rect.center().y - g.size().y / 2.0), g, tok.text_primary));
        if selected {
            let kr = Rect::from_center_size(Pos2::new(bg_rect.right() - 12.0 - 21.0, rect.center().y), Vec2::new(42.0, 20.0));
            shapes.push(Shape::rect_filled(kr, 5.0, tok.control_fill));
            shapes.push(Shape::rect_stroke(kr.shrink(0.5), 5.0, Stroke::new(1.0_f32, tok.panel_stroke_top)));
            let g = ui.painter().layout_no_wrap(tr!("Enter", "Enter", "Enter").to_string(), FontId::new(10.0, bold()), Color32::PLACEHOLDER);
            shapes.push(Shape::galley(Pos2::new(kr.center().x - g.size().x / 2.0, kr.center().y - g.size().y / 2.0), g, tok.text_muted));
        }
        paint_pressed(ui, rect.center(), press(ui, &resp), PRESS_DEPTH, shapes);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

fn empty_results(ui: &mut egui::Ui, width: f32, query: &str) {
    let tok = crate::ui::theme::tokens();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 112.0), Sense::hover());
    let p = ui.painter();
    p.extend(glyph(Glyph::Search, Pos2::new(rect.center().x, rect.top() + 30.0), 20.0, tok.text_faint));
    p.text(
        Pos2::new(rect.center().x, rect.top() + 58.0),
        Align2::CENTER_CENTER,
        tr!("Sin resultados", "No results", "Sem resultados"),
        FontId::new(14.0, bold()),
        tok.text_primary,
    );
    let q = query.trim();
    let hint = if q.is_empty() {
        tr!("Escribí para buscar clips, juegos o acciones.", "Type to search clips, games or actions.", "Digite para buscar clipes, jogos ou ações.").to_string()
    } else {
        trf!("No hay nada que coincida con «{q}».", "Nothing matches “{q}”.", "Nada coincide com “{q}”.")
    };
    p.text(Pos2::new(rect.center().x, rect.top() + 80.0), Align2::CENTER_CENTER, hint, FontId::proportional(12.5), tok.text_muted);
}

/// Dibuja la paleta si está abierta y devuelve lo elegido con Enter o clic (cierra la paleta).
#[allow(clippy::too_many_arguments)]
pub fn show(
    ctx: &egui::Context,
    pal: &mut Palette,
    assets: &[Asset],
    data_gen: u64,
    place: Place,
    loader: Option<&Loader>,
    key_hint: &str,
    save_clip_available: bool,
) -> Option<Chosen> {
    if !pal.active {
        return None;
    }
    let lang = crate::i18n::lang() as u8;
    let mut h = DefaultHasher::new();
    pal.query.hash(&mut h);
    data_gen.hash(&mut h);
    (place as u8).hash(&mut h);
    save_clip_available.hash(&mut h);
    lang.hash(&mut h);
    let key = h.finish();
    if pal.last_query != pal.query {
        pal.last_query = pal.query.clone();
        pal.sel = 0;
        pal.scroll_sel = true;
    }
    if pal.cache_key != Some(key) {
        pal.items = build_items(assets, &pal.query, place, save_clip_available);
        pal.cache_key = Some(key);
    }
    let len = pal.items.len();
    if pal.sel >= len {
        pal.sel = len.saturating_sub(1);
    }
    if let Some(ld) = loader {
        for item in &pal.items {
            if let Item::Clip { path, size, modified, .. } = item {
                ld.want_cover(path, (*size, *modified));
            }
        }
    }

    // Teclado: se consume antes del campo para que el texto no vea flechas, Enter ni Esc.
    let mut close = false;
    let mut activate = false;
    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        close = true;
    }
    if len > 0 {
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown)) {
            pal.sel = (pal.sel + 1) % len;
            pal.scroll_sel = true;
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp)) {
            pal.sel = (pal.sel + len - 1) % len;
            pal.scroll_sel = true;
        }
    }
    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)) {
        activate = len > 0;
    }

    let tok = crate::ui::theme::tokens();
    let screen = ctx.screen_rect();
    let width = PANEL_W.min(screen.width() - 24.0).max(280.0);
    let x = screen.center().x - width / 2.0;
    let y = (screen.top() + (screen.height() * 0.08).clamp(20.0, 64.0)).max(screen.top() + 12.0);
    let max_list_h = (screen.bottom() - y - 20.0 - INPUT_H - 1.0 - FOOTER_H).clamp(120.0, 460.0);

    let mut outside_click = false;
    egui::Area::new(egui::Id::new("palette_backdrop"))
        .order(egui::Order::Middle)
        .fixed_pos(screen.min)
        .fade_in(false)
        .show(ctx, |ui| {
            let resp = ui.allocate_response(screen.size(), Sense::click());
            ui.painter().rect_filled(screen, 0.0, SCRIM.gamma_multiply(0.35));
            if resp.clicked() {
                outside_click = true;
            }
        });

    let mut clicked_idx: Option<usize> = None;
    let query_empty = pal.query.trim().is_empty();
    let n_clips = pal.items.iter().filter(|i| matches!(i, Item::Clip { .. })).count();
    let n_games = pal.items.iter().filter(|i| matches!(i, Item::Game { .. })).count();
    let n_actions = pal.items.len().saturating_sub(n_clips + n_games);
    let scroll_sel = pal.scroll_sel;
    let sel = pal.sel;

    egui::Area::new(egui::Id::new("palette_panel"))
        .order(egui::Order::Foreground)
        .fixed_pos(Pos2::new(x, y))
        .fade_in(false)
        .show(ctx, |ui| {
            egui::Frame::none()
                .fill(tok.overlay_fill)
                .stroke(Stroke::new(tok.border_width, tok.panel_stroke_top))
                .rounding(tok.corner_radius_lg.min(14.0))
                .shadow(tok.shadow_elevation_2)
                .inner_margin(Margin::same(0.0))
                .show(ui, |ui| {
                    ui.set_width(width);
                    ui.spacing_mut().item_spacing = Vec2::ZERO;
                    let p = ui.painter().clone();
                    let (row_rect, _) = ui.allocate_exact_size(Vec2::new(width, INPUT_H), Sense::hover());
                    p.extend(glyph(Glyph::Search, Pos2::new(row_rect.left() + 18.0, row_rect.center().y), 16.0, tok.text_muted));
                    let key_g = p.layout_no_wrap(key_hint.to_owned(), FontId::new(11.0, bold()), tok.text_faint);
                    let key_w = (key_g.size().x + 12.0).max(28.0);
                    let key_rect = Rect::from_center_size(Pos2::new(row_rect.right() - 14.0 - key_w / 2.0, row_rect.center().y), Vec2::new(key_w, 22.0));
                    p.rect_filled(key_rect, 5.0, tok.control_fill);
                    p.rect_stroke(key_rect.shrink(0.5), 5.0, Stroke::new(1.0_f32, tok.panel_stroke_top));
                    p.galley(Pos2::new(key_rect.center().x - key_g.size().x / 2.0, key_rect.center().y - key_g.size().y / 2.0), key_g, tok.text_faint);
                    let text_x = row_rect.left() + 36.0;
                    let text_w = (key_rect.left() - 12.0 - text_x).max(40.0);
                    let edit_rect = Rect::from_min_size(Pos2::new(text_x, row_rect.center().y - 12.0), Vec2::new(text_w, 24.0));
                    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(edit_rect).layout(Layout::top_down(Align::Min)));
                    let edit = child.add(
                        egui::TextEdit::singleline(&mut pal.query)
                            .id(edit_id())
                            .frame(false)
                            .lock_focus(true)
                            .desired_width(text_w)
                            .margin(Margin::symmetric(0.0, 2.0))
                            .font(FontId::proportional(15.0))
                            .text_color(tok.text_primary)
                            .hint_text(RichText::new(tr!("Buscar clips, juegos y acciones", "Search clips, games and actions", "Buscar clipes, jogos e ações")).color(tok.text_muted)),
                    );
                    // Tab y flechas se quedan en el campo: el foco no se escapa a los botones de atrás.
                    ui.memory_mut(|m| {
                        m.set_focus_lock_filter(
                            edit.id,
                            egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: false },
                        );
                    });
                    if pal.focus {
                        edit.request_focus();
                        pal.focus = false;
                    }
                    let (div, _) = ui.allocate_exact_size(Vec2::new(width, 1.0), Sense::hover());
                    p.rect_filled(Rect::from_min_size(div.min, Vec2::new(width, 1.0)), 0.0, tok.panel_stroke_top);

                    if pal.items.is_empty() {
                        empty_results(ui, width, &pal.query);
                    } else {
                        egui::ScrollArea::vertical()
                            .id_salt("palette_scroll")
                            .max_height(max_list_h)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.set_width(width);
                                let mut idx = 0usize;
                                if n_clips > 0 {
                                    section_header(ui, width, if query_empty { tr!("Tus últimos clips", "Your latest clips", "Seus últimos clipes") } else { tr!("Clips", "Clips", "Clipes") });
                                    for _ in 0..n_clips {
                                        let selected = idx == sel;
                                        let it = &pal.items[idx];
                                        if let Item::Clip { path, title, game, imported, size, modified, .. } = it {
                                            if clip_row(ui, width, path, title, game.as_deref(), *imported, *size, *modified, selected, selected && scroll_sel, loader) {
                                                clicked_idx = Some(idx);
                                            }
                                        }
                                        idx += 1;
                                    }
                                }
                                if n_games > 0 {
                                    section_header(ui, width, tr!("Juegos", "Games", "Jogos"));
                                    for _ in 0..n_games {
                                        let selected = idx == sel;
                                        let it = &pal.items[idx];
                                        if let Item::Game { key, name, count } = it {
                                            if game_row(ui, width, key, name, *count, selected, selected && scroll_sel) {
                                                clicked_idx = Some(idx);
                                            }
                                        }
                                        idx += 1;
                                    }
                                }
                                if n_actions > 0 {
                                    section_header(ui, width, tr!("Acciones", "Actions", "Ações"));
                                    for _ in 0..n_actions {
                                        let selected = idx == sel;
                                        let it = &pal.items[idx];
                                        if let Item::Action(a) = it {
                                            if action_row(ui, width, *a, selected, selected && scroll_sel) {
                                                clicked_idx = Some(idx);
                                            }
                                        }
                                        idx += 1;
                                    }
                                }
                            });
                    }
                    let (fdiv, _) = ui.allocate_exact_size(Vec2::new(width, 1.0), Sense::hover());
                    p.rect_filled(Rect::from_min_size(fdiv.min, Vec2::new(width, 1.0)), 0.0, tok.panel_stroke_top);
                    let (frect, _) = ui.allocate_exact_size(Vec2::new(width, FOOTER_H), Sense::hover());
                    p.text(
                        Pos2::new(frect.left() + 18.0, frect.center().y),
                        Align2::LEFT_CENTER,
                        tr!("↑↓ mover · Enter abrir · Esc cerrar", "↑↓ move · Enter open · Esc close", "↑↓ mover · Enter abrir · Esc fechar"),
                        FontId::proportional(11.5),
                        tok.text_faint,
                    );
                });
        });

    close |= outside_click;
    let chosen = if close {
        None
    } else {
        clicked_idx.or(activate.then_some(sel)).and_then(|i| pal.items.get(i)).map(Item::chosen)
    };
    if close || chosen.is_some() {
        pal.close(ctx);
    } else {
        pal.scroll_sel = false;
    }
    chosen
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::library::{fold_search, ClipKind};
    use std::time::{Duration, UNIX_EPOCH};

    fn asset(path: &str, title: &str, secs: u64, game: Option<&str>) -> Asset {
        Asset {
            path: PathBuf::from(path),
            title: title.into(),
            size: 10,
            modified: UNIX_EPOCH + Duration::from_secs(secs),
            imported: false,
            game: game.map(str::to_owned),
            kind: ClipKind::Clip,
            export_only: false,
        }
    }

    #[test]
    fn search_folds_case_and_accents_and_orders_by_match_then_recent() {
        assert_eq!(fold_search("Cámara ÑANDÚ"), "camara nandu");
        let assets = vec![
            asset("C:/c/01.mp4", "Cámara rápida", 300, None),
            asset("C:/c/02.mp4", "Otra cosa", 900, None),
            asset("C:/c/03.mp4", "CAMARA", 100, None),
            asset("C:/c/04.mp4", "Cámara lenta", 400, None),
            asset("C:/c/05.mp4", "Ñandú clip", 500, None),
            asset("C:/clips/camara extra.mp4", "Sin título", 600, None),
        ];
        // Exacto primero aunque sea más viejo; después prefijo, de más nuevo a más viejo.
        assert_eq!(search_clips(&assets, "camara", 8), vec![2, 3, 0, 5]);
        // Sin distinguir mayúsculas ni acentos, y el nombre del archivo también cuenta.
        assert_eq!(search_clips(&assets, "CAMARA", 8), vec![2, 3, 0, 5]);
        assert_eq!(search_clips(&assets, "Cámara", 8), vec![2, 3, 0, 5]);
        assert_eq!(search_clips(&assets, "nandu", 8), vec![4]);
        assert_eq!(search_clips(&assets, "extra", 8), vec![5]);
        assert!(search_clips(&assets, "zzz", 8).is_empty());
        // Sin texto: los más recientes, con tope.
        assert_eq!(search_clips(&assets, "", 3), vec![1, 5, 4]);
    }

    #[test]
    fn search_respects_eight_clip_limit_and_title_beats_filename() {
        let assets: Vec<Asset> = (0..12)
            .map(|i| asset(&format!("C:/c/{i:02}.mp4"), &format!("Clip {i:02}"), 100 + i as u64, None))
            .collect();
        assert_eq!(search_clips(&assets, "", 8), vec![11, 10, 9, 8, 7, 6, 5, 4]);
        let both = vec![asset("C:/c/target.mp4", "No coincide", 10, None), asset("C:/c/otro.mp4", "Target", 5, None)];
        assert_eq!(search_clips(&both, "target", 8), vec![1, 0]);
        assert_eq!(search_clips(&both, "target", 1), vec![1]);
    }

    #[test]
    fn search_games_filters_ignores_case_and_counts_by_game() {
        let assets = vec![
            asset("C:/c/a.mp4", "A", 1, Some("VALORANT")),
            asset("C:/c/b.mp4", "B", 2, Some("Fortnite")),
            asset("C:/c/c.mp4", "C", 3, Some("VALORANT")),
            asset("C:/c/d.mp4", "D", 4, Some("Ñoño")),
            asset("C:/c/e.mp4", "E", 5, None),
        ];
        let all = search_games(&assets, "");
        assert_eq!(all[0], ("valorant".into(), "VALORANT".into(), 2));
        assert_eq!(all.len(), 3);
        assert_eq!(search_games(&assets, "val"), vec![("valorant".into(), "VALORANT".into(), 2)]);
        assert_eq!(search_games(&assets, "FORT"), vec![("fortnite".into(), "Fortnite".into(), 1)]);
        assert_eq!(search_games(&assets, "nono"), vec![("ñoño".into(), "Ñoño".into(), 1)]);
        assert!(search_games(&assets, "minecraft").is_empty());
    }

    #[test]
    fn text_rank_orders_exact_prefix_word_then_contains() {
        assert_eq!(text_rank("Importar videos", "importar videos"), Some(0));
        assert_eq!(text_rank("Importar videos", "importar"), Some(1));
        assert_eq!(text_rank("Vamos a importar", "importar"), Some(2));
        assert_eq!(text_rank("Reimportar", "importar"), Some(3));
        assert_eq!(text_rank("Otra cosa", "importar"), None);
        let items = build_items(&[asset("C:/c/a.mp4", "Valorant 1", 10, Some("Valorant"))], "zzzz", Place::Editor, true);
        assert!(items.is_empty());
    }
}
