//! Componentes reutilizables del rework visual: tarjetas glass, segmented control con pill
//! deslizante por resorte, toggle elástico, botón glass, slider custom y keycap.

use std::ops::RangeInclusive;

use eframe::egui::{self, Align2, Color32, CursorIcon, FontId, Margin, Pos2, Rect, Response, Sense, Stroke, Ui, Vec2};

use crate::ui::motion::{self, SpringPreset};
use crate::ui::theme::{self, ColorSkin, SurfaceFinish, ThemeTokens, CARD_PADDING, CONTROL_HEIGHT, ROW_GAP};
use crate::ui_kit::theme::{Glyph, Kind};

fn tok() -> ThemeTokens {
    theme::tokens()
}

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round().clamp(0.0, 255.0) as u8;
    Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}

fn alpha(c: Color32, a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (a.clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// Tarjeta glass: tinte translúcido, borde especular superior + inferior y sombra suave.
/// En `Brutalist` usa borde duro y sombra desplazada sin blur (tokens del acabado).
pub fn glass_card(ui: &mut Ui, add: impl FnOnce(&mut Ui)) -> Response {
    glass_card_impl(ui, false, Margin::same(CARD_PADDING), add)
}

/// Tarjeta glass elevada (hero cards, modales, paneles principales).
pub fn glass_card_elevated(ui: &mut Ui, add: impl FnOnce(&mut Ui)) -> Response {
    glass_card_impl(ui, true, Margin::same(CARD_PADDING), add)
}

/// Tarjeta glass con padding interno a medida (paneles del editor con densidad propia).
pub fn glass_card_padded(ui: &mut Ui, padding: Margin, add: impl FnOnce(&mut Ui)) -> Response {
    glass_card_impl(ui, false, padding, add)
}

fn glass_card_impl(ui: &mut Ui, elevated: bool, padding: Margin, add: impl FnOnce(&mut Ui)) -> Response {
    let t = tok();
    let fill = if elevated { t.panel_elevated_fill } else { t.card_fill };
    let radius = if elevated { t.corner_radius_lg } else { t.corner_radius_md };
    let shadow = if elevated { t.shadow_elevation_2 } else { t.shadow_elevation_1 };
    let frame = egui::Frame::none()
        .fill(fill)
        .stroke(Stroke::new(t.border_width, t.panel_stroke_top))
        .rounding(radius)
        .shadow(shadow)
        .inner_margin(padding);
    let resp = frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = ROW_GAP;
        add(ui);
    });
    // El borde suave lo dibuja el propio Frame (stroke fino y translúcido); no se agregan
    // líneas especulares ni remates duros arriba/abajo para no ensuciar el glass.
    resp.response
}

// --- Segmented control con pill deslizante por spring ---------------------------------

const SEG_H: f32 = CONTROL_HEIGHT;
const SEG_INSET: f32 = 3.0;
const SEG_PAD: f32 = 16.0;
/// Aire a los costados del texto en el segmentado que se ajusta al contenido.
const SEG_PAD_HUG: f32 = 28.0;

fn text_width(ui: &Ui, text: &str) -> f32 {
    ui.painter().layout_no_wrap(text.to_owned(), FontId::proportional(14.0), Color32::PLACEHOLDER).size().x
}

/// Control segmentado con pill que se desliza con física de resorte entre opciones.
/// Si las opciones no entran en una línea, cae a desplegable.
pub fn animated_segmented_control<T: PartialEq + Copy>(ui: &mut Ui, v: &mut T, opts: &[(T, &str)]) -> bool {
    segmented_control(ui, v, opts, false)
}

/// Segmentado del ancho de su contenido (no llena la columna). Si no entra, cae a un desplegable.
pub fn segmented_hug<T: PartialEq + Copy>(ui: &mut Ui, v: &mut T, opts: &[(T, &str)]) -> bool {
    segmented_control(ui, v, opts, true)
}

fn segmented_control<T: PartialEq + Copy>(ui: &mut Ui, v: &mut T, opts: &[(T, &str)], hug: bool) -> bool {
    let width = ui.available_width();
    let pad = if hug { SEG_PAD_HUG } else { SEG_PAD };
    let need: Vec<f32> = opts.iter().map(|(_, l)| text_width(ui, l) + pad).collect();
    let total_need = need.iter().sum::<f32>() + 2.0 * SEG_INSET;
    if total_need > width {
        return if hug {
            crate::ui_kit::theme::dropdown_width(ui, v, opts, crate::ui_kit::theme::DROPDOWN_W)
        } else {
            crate::ui_kit::theme::dropdown(ui, v, opts)
        };
    }
    let t = tok();
    let radius = if t.finish == SurfaceFinish::Brutalist { t.corner_radius_md.min(2.0) } else { (SEG_H * 0.5).min(t.pill_radius) };
    let w = if hug { total_need } else { width };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, SEG_H), Sense::hover());
    let inner = rect.shrink(SEG_INSET);
    let n = opts.len().max(1) as f32;
    let equal = inner.width() / n;
    let spare = ((inner.width() - need.iter().sum::<f32>()) / n).max(0.0);
    let fits = need.iter().all(|&w| w <= equal);
    let mut edges = vec![inner.left()];
    for w in &need {
        let x = *edges.last().unwrap() + if fits { equal } else { w + spare };
        edges.push(ui.painter().round_to_pixel(x));
    }
    *edges.last_mut().unwrap() = inner.right();
    let cells: Vec<Rect> = edges.windows(2).map(|e| Rect::from_x_y_ranges(e[0]..=e[1], inner.y_range())).collect();

    let mut changed = false;
    let resps: Vec<Response> = cells
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let r = ui.interact(c.expand(SEG_INSET), resp.id.with(i), Sense::click());
            if r.clicked() && *v != opts[i].0 {
                *v = opts[i].0;
                changed = true;
            }
            if ui.is_enabled() { r.on_hover_cursor(CursorIcon::PointingHand) } else { r }
        })
        .collect();
    if !ui.is_rect_visible(rect) {
        return changed;
    }

    // Track glass: relleno sutil, sin contorno duro en los acabados suaves.
    let p = ui.painter();
    p.rect_filled(rect, radius, t.control_fill);
    if t.finish == SurfaceFinish::Brutalist {
        p.rect_stroke(rect.shrink(t.border_width * 0.5), radius, Stroke::new(t.border_width, t.panel_stroke_bottom));
    }

    // Pill position animada (coordenadas normalizadas 0..1 para sobrevivir cambios de ancho).
    let Some(sel) = opts.iter().position(|(o, _)| o == v) else {
        return changed;
    };
    let dt = motion::frame_dt(ui.ctx());
    let l_target = ((cells[sel].left() - inner.left()) / inner.width().max(1.0)).clamp(0.0, 1.0);
    let r_target = ((cells[sel].right() - inner.left()) / inner.width().max(1.0)).clamp(0.0, 1.0);
    let l = motion::animate_spring(ui.ctx(), resp.id.with("pill_l"), l_target, dt, SpringPreset::Pill);
    let r = motion::animate_spring(ui.ctx(), resp.id.with("pill_r"), r_target, dt, SpringPreset::Pill);
    // La pill se dibuja con el acento exacto del tema, limpia: sin líneas blancas ni sombra superpuesta.
    // Se limita al track para que el overshoot del spring no se escape por los bordes.
    let pill_l = (inner.left() + l * inner.width()).clamp(inner.left(), inner.right());
    let pill_r = (inner.left() + r * inner.width()).clamp(inner.left(), inner.right());
    let pill = Rect::from_min_max(Pos2::new(pill_l, inner.top()), Pos2::new(pill_r, inner.bottom()));
    let pill_radius = if t.finish == SurfaceFinish::Brutalist { t.corner_radius_md.min(2.0) } else { radius - SEG_INSET };

    p.rect_filled(pill, pill_radius, t.seg_active);
    if t.finish == SurfaceFinish::Brutalist {
        p.rect_stroke(pill.shrink(1.0), pill_radius, Stroke::new(t.border_width, t.panel_stroke_bottom));
    }

    let font = FontId::proportional(14.0);
    for (i, ((_, label), cell)) in opts.iter().zip(&cells).enumerate() {
        let center = cell.center();
        let hov = resps[i].hovered() && ui.is_enabled();
        let base_col = if hov { t.text_primary } else { t.text_secondary };
        p.text(center, Align2::CENTER_CENTER, *label, font.clone(), base_col);
        // Texto de la elegida donde la tapa la pill (también mientras se desliza).
        if sel == i {
            p.with_clip_rect(pill).text(center, Align2::CENTER_CENTER, *label, font.clone(), t.seg_active_fg);
        }
    }
    changed
}

// --- Toggle elástico --------------------------------------------------------------------

/// Switch tipo iOS con thumb de resorte y color que interpola al acento.
pub fn animated_toggle(ui: &mut Ui, on: &mut bool) -> Response {
    let t = tok();
    let (w, h) = (46.0, 26.0);
    let (rect, mut resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    if !ui.is_rect_visible(rect) {
        return resp.on_hover_cursor(CursorIcon::PointingHand);
    }
    let target = if *on { 1.0 } else { 0.0 };
    let dt = motion::frame_dt(ui.ctx());
    let prog = motion::animate_spring(ui.ctx(), resp.id.with("toggle"), target, dt, SpringPreset::Toggle);
    let press = crate::ui_kit::theme::press(ui, &resp);
    let radius = if t.finish == SurfaceFinish::Brutalist { t.corner_radius_sm.min(2.0) } else { h * 0.5 };
    let track = mix(t.toggle_off, t.accent, prog.clamp(0.0, 1.0));
    let p = ui.painter();
    if *on && t.finish != SurfaceFinish::Brutalist {
        p.rect_filled(rect.expand(3.0), radius + 3.0, alpha(t.accent, 0.18 * prog.clamp(0.0, 1.0)));
    }
    p.rect_filled(rect, radius, track);
    if t.finish == SurfaceFinish::Brutalist {
        p.rect_stroke(rect.shrink(1.0), radius, Stroke::new(t.border_width, t.panel_stroke_bottom));
    }
    if !ui.is_enabled() {
        p.rect_filled(rect, radius, alpha(t.bg_canvas, 0.45));
    }
    let r = h * 0.5 - 3.0;
    let travel = (rect.left() + h * 0.5 + 1.0)..=(rect.right() - h * 0.5 - 1.0);
    let x = egui::lerp(travel, prog.clamp(-0.08, 1.08));
    let thumb_r = r * (1.0 - 0.12 * press);
    let thumb_col = if *on { t.on_accent } else if t.dark { mix(t.text_muted, Color32::WHITE, 0.25) } else { Color32::WHITE };
    p.circle_filled(egui::pos2(x, rect.center().y + 1.0), thumb_r, alpha(Color32::BLACK, 0.22));
    p.circle_filled(egui::pos2(x, rect.center().y), thumb_r, thumb_col);
    if t.finish == SurfaceFinish::Brutalist {
        p.circle_stroke(egui::pos2(x, rect.center().y), thumb_r, Stroke::new(t.border_width, t.panel_stroke_bottom));
    }
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

// --- Botón / keycap (delegan en la implementación compartida de theme) ------------------

/// Botón glass con variantes Primary/Secondary/Ghost/Danger/Selected.
pub fn glass_button(ui: &mut Ui, glyph: Option<Glyph>, text: &str, kind: Kind, size: Vec2) -> Response {
    crate::ui_kit::theme::button_full(ui, glyph, text, kind, size)
}

/// Tecla física glass (F9, Ctrl+Alt+E...): glow de acento mientras espera entrada.
pub fn keybind_cap(ui: &mut Ui, label: &str, waiting: bool) -> Response {
    crate::ui_kit::theme::keycap(ui, label, waiting)
}

// --- Slider glass -----------------------------------------------------------------------

/// Slider glass para enteros con pista translúcida, progreso con glow y thumb elástico.
pub fn glass_slider(ui: &mut Ui, value: &mut u32, range: RangeInclusive<u32>, suffix: &str) -> Response {
    let (min, max) = (*range.start(), *range.end());
    let mut fv = *value as f32;
    let resp = slider_impl(ui, &mut fv, min as f32, max.max(min + 1) as f32, suffix);
    if resp.changed() {
        *value = (fv.round() as u32).clamp(min, max);
    }
    resp
}

fn slider_impl(ui: &mut Ui, value: &mut f32, min: f32, max: f32, suffix: &str) -> Response {
    let t = tok();
    let enabled = ui.is_enabled();
    let width = ui.available_width().max(80.0);
    let (row, _) = ui.allocate_exact_size(Vec2::new(width, CONTROL_HEIGHT), Sense::hover());
    let val_w = 64.0_f32.min(width * 0.32);
    let track = Rect::from_min_max(
        Pos2::new(row.left() + 6.0, row.center().y - 3.5),
        Pos2::new(row.right() - val_w - 10.0, row.center().y + 3.5),
    );
    let id = ui.id().with(row.left().to_bits()).with(row.top().to_bits());
    let mut resp = ui.interact(Rect::from_min_max(Pos2::new(row.left(), row.top()), Pos2::new(track.right() + 8.0, row.bottom())), id, if enabled { Sense::click_and_drag() } else { Sense::hover() });
    let span = (max - min).max(f32::EPSILON);
    let mut changed = false;
    if enabled && (resp.clicked() || resp.dragged()) {
        if let Some(pos) = resp.interact_pointer_pos() {
            let u = ((pos.x - track.left()) / track.width().max(1.0)).clamp(0.0, 1.0);
            let next = (min + u * span).round();
            if (next - *value).abs() > f32::EPSILON {
                *value = next;
                changed = true;
            }
            ui.memory_mut(|m| m.request_focus(id));
        }
    }
    if enabled && resp.has_focus() {
        let mut next = *value;
        ui.input(|i| {
            if i.key_pressed(egui::Key::ArrowLeft) || i.key_pressed(egui::Key::ArrowDown) {
                next -= 1.0;
            }
            if i.key_pressed(egui::Key::ArrowRight) || i.key_pressed(egui::Key::ArrowUp) {
                next += 1.0;
            }
        });
        next = next.clamp(min, max);
        if (next - *value).abs() > f32::EPSILON {
            *value = next;
            changed = true;
        }
    }
    if changed {
        resp.mark_changed();
    }
    if ui.is_rect_visible(row) {
        let norm = ((*value - min) / span).clamp(0.0, 1.0);
        let dt = motion::frame_dt(ui.ctx());
        let active = if resp.dragged() { 1.3 } else if resp.hovered() || resp.has_focus() { 1.12 } else { 1.0 };
        let scale = motion::animate_spring(ui.ctx(), id.with("thumb"), active, dt, SpringPreset::Hover);
        let p = ui.painter();
        let radius = if t.finish == SurfaceFinish::Brutalist { 0.0 } else { track.height() * 0.5 };
        p.rect_filled(track, radius, t.control_fill);
        let fill_rect = Rect::from_min_max(track.min, Pos2::new(track.left() + track.width() * norm, track.bottom()));
        if norm > 0.001 && fill_rect.width() > 0.5 {
            if t.finish != SurfaceFinish::Brutalist {
                p.rect_filled(fill_rect.expand2(egui::vec2(0.0, 2.0)), radius + 2.0, alpha(t.accent, 0.16));
            }
            p.rect_filled(fill_rect, radius, if enabled { t.accent } else { t.text_muted });
        }
        if t.finish == SurfaceFinish::Brutalist {
            p.rect_stroke(track.expand(1.0), 0.0, Stroke::new(t.border_width, t.panel_stroke_bottom));
            p.rect_filled(fill_rect, 0.0, if enabled { t.accent } else { t.text_muted });
        }
        let thumb_pos = Pos2::new(track.left() + track.width() * norm, track.center().y);
        let r = (if t.finish == SurfaceFinish::Brutalist { 6.0 } else { 8.0 }) * scale;
        if t.finish != SurfaceFinish::Brutalist {
            p.circle_filled(thumb_pos + egui::vec2(0.0, 1.5), r, alpha(Color32::BLACK, 0.25));
        }
        p.circle_filled(thumb_pos, r, if enabled { t.text_primary } else { t.text_muted });
        if resp.has_focus() {
            p.circle_stroke(thumb_pos, r + 3.0, Stroke::new(1.5_f32, t.accent));
        }
        if t.finish == SurfaceFinish::Brutalist {
            p.circle_stroke(thumb_pos, r, Stroke::new(t.border_width, t.panel_stroke_bottom));
        }
        let label = format!("{}{}", value.round() as i64, suffix);
        p.text(Pos2::new(row.right() - 2.0, row.center().y), Align2::RIGHT_CENTER, label, FontId::proportional(13.0), if enabled { t.text_secondary } else { t.text_muted });
    }
    resp
}

/// Lado del círculo de cada swatch de skin (compartido con la fila de Ajustes).
pub const SKIN_SWATCH: f32 = 26.0;

/// Fila de swatches para vista previa de skins (usada en Apariencia y selector rápido).
pub fn skin_swatch(ui: &mut Ui, skin: ColorSkin, dark: bool, selected: bool) -> Response {
    let t = tok();
    let size = SKIN_SWATCH;
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    if ui.is_rect_visible(rect) {
        let (c1, c2) = skin.swatch(dark);
        let dt = motion::frame_dt(ui.ctx());
        let target = if selected { 1.0 } else if resp.hovered() { 0.65 } else { 0.0 };
        let pop = motion::animate_spring(ui.ctx(), resp.id.with("pop"), target, dt, SpringPreset::Bounce);
        let r = size * 0.5 * (0.92 + 0.12 * pop);
        let p = ui.painter();
        if selected {
            p.circle_filled(rect.center(), r + 3.0, alpha(t.accent, 0.22));
        }
        p.circle_filled(rect.center(), r, c1);
        p.circle_filled(rect.center() + egui::vec2(size * 0.16, size * 0.14), r * 0.42, c2);
        p.circle_stroke(rect.center(), r, Stroke::new(if selected { 2.5_f32 } else { 1.0 }, if selected { t.accent } else { t.panel_stroke_bottom }));
    }
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_helpers_mix_and_alpha() {
        let a = Color32::from_rgb(0, 0, 0);
        let b = Color32::from_rgb(255, 255, 255);
        assert_eq!(mix(a, b, 0.5), Color32::from_rgb(128, 128, 128));
        let half = alpha(Color32::from_rgb(200, 100, 50), 0.5);
        let [r, g, bl, a] = half.to_srgba_unmultiplied();
        let near = |x: u8, y: u8| (x as i32 - y as i32).abs() <= 2;
        assert!(near(r, 200) && near(g, 100) && near(bl, 50), "color {r},{g},{bl}");
        assert!((a as i32 - 128).abs() <= 1);
    }

    #[test]
    fn seven_skin_swatches_fit_in_style_popup() {
        assert_eq!(ColorSkin::ALL.len(), 7);
        let n = ColorSkin::ALL.len() as f32;
        let w = n * SKIN_SWATCH + (n - 1.0) * 8.0;
        // El popup de Estilo del editor fija 300 px de ancho interno.
        assert!(w <= 300.0, "los {n} swatches ocupan {w} px");
    }

    #[test]
    fn widgets_instantiate_headless_without_panicking() {
        // Ejercita los widgets en un contexto egui headless (sin ventana) para validar tamaños/ids.
        let ctx = egui::Context::default();
        crate::ui_kit::theme::apply_style(&ctx, true);
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut seg = 1u32;
                let changed = animated_segmented_control(ui, &mut seg, &[(1, "Uno"), (2, "Dos"), (3, "Tres")]);
                assert!(!changed);
                let _ = segmented_hug(ui, &mut seg, &[(1, "Uno"), (2, "Dos")]);
                // Angosto: el segmentado que se ajusta al contenido cae a desplegable sin romper nada.
                ui.scope(|ui| {
                    ui.set_max_width(90.0);
                    let mut hug = 1u32;
                    let _ = segmented_hug(ui, &mut hug, &[(1, "Uno"), (2, "Dos")]);
                });
                let mut on = false;
                let _ = animated_toggle(ui, &mut on);
                let _ = glass_slider(ui, &mut 50u32, 0..=100, "%");
                let _ = glass_button(ui, None, "Aceptar", Kind::Primary, Vec2::new(120.0, 34.0));
                let _ = keybind_cap(ui, "F9", false);
                let _ = glass_card(ui, |ui| {
                    ui.label("tarjeta");
                });
                let _ = skin_swatch(ui, ColorSkin::Ruby, true, true);
            });
        });
    }
}
