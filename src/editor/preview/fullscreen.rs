use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Color32, CursorIcon, FontId, Layout, Pos2, Rect, RichText, Sense, Shape, Vec2};

use super::{Fullscreen, FS_BAR_H, FS_PAD, IDLE_HIDE};
use crate::editor::panels::SEEK_EVERY;
use crate::editor::shortcuts::{self, Act};
use crate::editor::EditorApp;
use crate::i18n::tr;
use crate::ui_kit::theme::*;
impl EditorApp {
    /// Entra o sale de la pantalla completa (sin clips no hay nada que ver).
    pub(in crate::editor) fn toggle_fullscreen(&mut self) {
        if self.fullscreen.is_some() {
            self.exit_fullscreen();
        } else if !self.is_empty() {
            let (now, max) = self.ctx.input(|i| (i.time, i.viewport().maximized.unwrap_or(false)));
            if self.palette.active {
                self.palette.close(&self.ctx);
            }
            self.ctx.memory_mut(|m| m.close_popup());
            self.ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
            self.fullscreen = Some(Fullscreen { was_maximized: max, since: now, moved: now, scrubbing: false });
        }
    }

    /// Vuelve a la ventana como estaba.
    pub(in crate::editor) fn exit_fullscreen(&mut self) {
        let Some(fs) = self.fullscreen.take() else { return };
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        if fs.was_maximized {
            self.ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
        }
        if fs.scrubbing {
            if let Some(t) = self.scrub_t.take() {
                self.seek(t);
            }
        }
    }

    /// Pantalla completa: el lienzo con negro alrededor y la barra de abajo mientras se mueve el mouse.
    pub(in crate::editor) fn fullscreen_view(&mut self, ui: &mut egui::Ui) {
        let full = ui.max_rect();
        ui.painter().rect_filled(full, 0.0, Color32::BLACK);
        self.canvas_view(ui, full);
        let bar = Rect::from_min_max(Pos2::new(full.left(), full.bottom() - FS_BAR_H), full.max);
        let (now, moved, hover) = ui.input(|i| (i.time, i.pointer.delta() != Vec2::ZERO || i.pointer.any_pressed(), i.pointer.hover_pos()));
        let Some(fs) = self.fullscreen.as_mut() else { return };
        if moved {
            fs.moved = now;
        }
        // Con el mouse encima de la barra (o arrastrando la de tiempo) no se esconde.
        let held = fs.scrubbing || hover.is_some_and(|h| bar.contains(h));
        let idle = now - fs.moved;
        let show = held || idle < IDLE_HIDE;
        if show && !held {
            // Un solo cuadro más, cuando toca esconderla.
            ui.ctx().request_repaint_after(Duration::from_secs_f64(IDLE_HIDE - idle));
        }
        let a = if reduced_motion() {
            f32::from(u8::from(show))
        } else {
            ui.ctx().animate_bool_with_time_and_easing(egui::Id::new("fs_bar").with(fs.since.to_bits()), show, T_FADE, ease_out)
        };
        if !show {
            ui.ctx().set_cursor_icon(CursorIcon::None);
        }
        if a > 0.0 {
            self.fullscreen_bar(ui, bar, a);
        }
    }

    /// Barra de pantalla completa (con opacidad `a`): reproducir, el tiempo, la barra para moverse y salir.
    fn fullscreen_bar(&mut self, ui: &mut egui::Ui, bar: Rect, a: f32) {
        // Una sombra de abajo hacia arriba para que se lea sobre cualquier imagen.
        let mut m = egui::Mesh::default();
        let (top, bottom) = (Color32::TRANSPARENT, BADGE.gamma_multiply(a));
        for (pos, col) in [(bar.left_top(), top), (bar.right_top(), top), (bar.right_bottom(), bottom), (bar.left_bottom(), bottom)] {
            m.colored_vertex(pos, col);
        }
        m.add_triangle(0, 1, 2);
        m.add_triangle(0, 2, 3);
        ui.painter().add(Shape::mesh(m));
        // Un clic en la barra (fuera de los controles) no pausa el video.
        ui.interact(bar, ui.id().with("fs_bar"), Sense::click());

        let row = Rect::from_min_max(Pos2::new(bar.left() + FS_PAD, bar.bottom() - FS_PAD - 40.0), Pos2::new(bar.right() - FS_PAD, bar.bottom() - FS_PAD));
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(row).layout(Layout::left_to_right(Align::Center)));
        ui.multiply_opacity(a);
        ui.spacing_mut().item_spacing.x = 16.0;
        let tip = format!("{} ({})", Act::PlayPause.label(), shortcuts::short(&self.prefs.keys, Act::PlayPause));
        if play_button(&mut ui, self.playing, 40.0).on_hover_text(tip).clicked() {
            self.toggle_play();
        }
        // El ancho del tiempo más largo, así la barra no se mueve mientras cambian los números. Los dígitos de
        // Jakarta son proporcionales: la plantilla de ceros del total a ambos lados es el peor caso.
        let total = self.total();
        let font = FontId::proportional(15.0);
        let time = format!("{}  /  {}", fmt_time(self.pos()), fmt_time(total));
        let zeros = format!("{0}  /  {0}", digit_template(&fmt_time(total)));
        let widest = ui
            .painter()
            .layout_no_wrap(time.clone(), font.clone(), on_video())
            .size()
            .x
            .max(ui.painter().layout_no_wrap(zeros, font, on_video()).size().x);
        ui.allocate_ui_with_layout(egui::vec2(widest, 40.0), Layout::left_to_right(Align::Center), |ui| {
            // `allocate_ui_with_layout` asigna el tamaño final del contenido: sin fijar el mínimo, el tiempo
            // más corto achica la caja y corre la barra de tiempo.
            ui.set_min_width(widest);
            ui.label(RichText::new(time).size(15.0).color(on_video()));
        });
        let mut exit = false;
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            exit = icon_only_button(ui, Glyph::ExitFullscreen, Kind::Ghost, tr!("Salir de pantalla completa (Esc)", "Exit fullscreen (Esc)", "Sair da tela cheia (Esc)")).clicked();
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 40.0), Sense::click_and_drag());
            self.seek_bar(ui, rect, &resp);
        });
        if exit {
            self.exit_fullscreen();
        }
    }

    /// Barra para moverse por el video: el cursor sigue al mouse en cada cuadro y el video, como mucho cada
    /// `SEEK_EVERY` (como al arrastrar el cursor en la línea de tiempo).
    fn seek_bar(&mut self, ui: &egui::Ui, rect: Rect, resp: &egui::Response) {
        let total = self.total().max(1);
        let t_at = |x: f32| (((x - rect.left()) / rect.width()).clamp(0.0, 1.0) as f64 * total as f64) as i64;
        let x_at = |t: i64| rect.left() + rect.width() * (t as f32 / total as f32).clamp(0.0, 1.0);
        let down = resp.is_pointer_button_down_on();
        if let (true, Some(h)) = (down, resp.interact_pointer_pos()) {
            let t = t_at(h.x);
            if self.scrub_t != Some(t) {
                self.scrub_t = Some(t);
                ui.ctx().request_repaint(); // el tiempo de la barra se dibujó antes que esto
            }
            if t != self.clock.pos() {
                if ui.input(|i| i.pointer.any_pressed()) || self.last_seek.elapsed() > SEEK_EVERY {
                    self.seek(t);
                    self.last_seek = Instant::now();
                } else {
                    ui.ctx().request_repaint_after(SEEK_EVERY);
                }
            }
        } else if self.fullscreen.as_ref().is_some_and(|f| f.scrubbing) {
            if let Some(t) = self.scrub_t.take() {
                if t != self.clock.pos() {
                    self.seek(t);
                }
            }
        }
        if let Some(fs) = self.fullscreen.as_mut() {
            fs.scrubbing = down;
        }

        let hot = down || resp.hovered();
        let h = if hot { 6.0 } else { 4.0 };
        let track = Rect::from_center_size(rect.center(), egui::vec2(rect.width(), h));
        let x = x_at(self.pos());
        let p = ui.painter();
        p.rect_filled(track, h / 2.0, WHITE.gamma_multiply(0.3));
        p.rect_filled(Rect::from_min_max(track.min, Pos2::new(x, track.bottom())), h / 2.0, WHITE);
        for &m in &self.markers {
            p.rect_filled(Rect::from_center_size(Pos2::new(x_at(m), track.center().y), egui::vec2(2.0, h + 6.0)), 1.0, muted());
        }
        if hot {
            p.circle_filled(Pos2::new(x, track.center().y), 7.0, WHITE);
        }
        // El tiempo bajo el mouse, arriba de la barra.
        if let Some(hp) = resp.hover_pos().filter(|_| !down) {
            let g = p.layout_no_wrap(fmt_time(t_at(hp.x)), FontId::proportional(13.0), on_video());
            let r = Rect::from_center_size(Pos2::new(hp.x, rect.top() - 6.0 - g.size().y / 2.0), g.size() + egui::vec2(12.0, 6.0));
            let r = r.translate(egui::vec2((rect.left() - r.left()).max(0.0) + (rect.right() - r.right()).min(0.0), 0.0));
            p.rect_filled(r, 4.0, BADGE);
            p.galley(r.center() - g.size() / 2.0, g, on_video());
        }
        if resp.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
    }
}
