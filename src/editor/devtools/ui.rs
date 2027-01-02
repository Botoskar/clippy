use std::path::PathBuf;

use eframe::egui::{self, Pos2, Rect};

use super::{secs, TestLayout};
use crate::editor::panels::CORNER_IN;
use crate::editor::timeline::TrackKind;
use crate::editor::EditorApp;
/// La línea de tiempo del editor sin ventana, con un mouse y un teclado de mentira.
struct Sim {
    ctx: egui::Context,
    app: EditorApp,
    time: f64,
    mods: egui::Modifiers,
    at: Pos2,
}

impl Sim {
    fn frame(&mut self, events: Vec<egui::Event>) {
        self.time += 1.0 / 60.0;
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1400.0, 420.0))),
            time: Some(self.time),
            predicted_dt: 1.0 / 60.0,
            modifiers: self.mods,
            events,
            ..Default::default()
        };
        let app = &mut self.app;
        let _ = self.ctx.run(raw, |ctx| {
            app.shortcuts(ctx);
            egui::CentralPanel::default().show(ctx, |ui| app.timeline_panel(ui));
        });
    }

    /// Dónde está `<t>` (segundos, o `fin`: el costado derecho de la vista; con `+3px` o `-5px`, corrido esos píxeles)
    /// en la pista `v1`, `a2`... (a media altura; con `^`, a la de las esquinas de arriba) o en la regla.
    fn point(&self, t: &str, lane: &str) -> Pos2 {
        let l: TestLayout = self.ctx.data(|d| d.get_temp(egui::Id::new("test_layout"))).expect("sin línea de tiempo");
        let (t, dx) = match t.strip_suffix("px").and_then(|s| s.rfind(['+', '-']).filter(|&i| i > 0).map(|i| s.split_at(i))) {
            Some((t, d)) => (t, d.parse().expect("píxeles")),
            None => (t, 0.0),
        };
        let x = dx + if t == "fin" { l.view.right() - 4.0 } else { l.x0 + secs(t) as f32 / 1e7 * l.pps };
        if lane == "regla" {
            return Pos2::new(x, l.ruler.center().y);
        }
        let (lane, top) = lane.strip_suffix('^').map_or((lane, false), |l| (l, true));
        let kind = if lane.starts_with('v') { TrackKind::Video } else { TrackKind::Audio };
        let n: usize = lane[1..].parse().unwrap_or(1);
        let ti = (0..self.app.tracks.len()).filter(|&i| self.app.tracks[i].kind == kind).nth(n - 1).expect("no hay esa pista");
        let row = l.rows.iter().find(|r| r.0 == ti).expect("pista sin lugar").1;
        Pos2::new(x, if top { row.min + CORNER_IN } else { row.center() })
    }

    fn move_to(&mut self, p: Pos2) {
        self.at = p;
        self.frame(vec![egui::Event::PointerMoved(p)]);
    }

    fn button(&mut self, button: egui::PointerButton, pressed: bool) {
        let e = egui::Event::PointerButton { pos: self.at, button, pressed, modifiers: self.mods };
        self.frame(vec![e]);
    }

    fn key(&mut self, combo: &str) {
        let mut mods = egui::Modifiers::NONE;
        let mut name = String::new();
        for part in combo.split('+') {
            match part {
                "ctrl" => mods = mods | egui::Modifiers::COMMAND,
                "shift" => mods = mods | egui::Modifiers::SHIFT,
                k => name = k[..1].to_uppercase() + &k[1..],
            }
        }
        let key = egui::Key::from_name(&name).expect("tecla desconocida");
        self.mods = mods;
        for pressed in [true, false] {
            self.frame(vec![egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: mods }]);
        }
        self.mods = egui::Modifiers::NONE;
    }

    /// Hace un paso de `--test-ui`.
    fn step(&mut self, step: &str) {
        let (mods, step) = match step.split_once('+').filter(|(m, _)| *m == "ctrl" || *m == "shift") {
            Some(("ctrl", s)) => (egui::Modifiers::COMMAND, s),
            Some((_, s)) => (egui::Modifiers::SHIFT, s),
            None => (egui::Modifiers::NONE, step),
        };
        let a: Vec<&str> = step.split(':').collect();
        match a[0] {
            "clic" | "derecho" => {
                let p = self.point(a[1], a[2]);
                let button = if a[0] == "clic" { egui::PointerButton::Primary } else { egui::PointerButton::Secondary };
                self.move_to(p);
                self.mods = mods;
                self.button(button, true);
                self.button(button, false);
            }
            "arrastrar" => {
                let (from, to) = (self.point(a[1], a[2]), self.point(a[3], a[4]));
                self.move_to(from);
                self.mods = mods;
                self.button(egui::PointerButton::Primary, true);
                for k in 1..=12 {
                    self.move_to(from + (to - from) * (k as f32 / 12.0));
                }
                for _ in 0..a.get(5).and_then(|n| n.parse().ok()).unwrap_or(0) {
                    self.frame(Vec::new());
                }
                self.button(egui::PointerButton::Primary, false);
            }
            "tecla" => self.key(a[1]),
            "cursor" => self.app.seek(secs(a[1])),
            "iman" => self.app.prefs.magnet = a[1] == "si",
            "zoom" => self.app.zoom = a[1].parse().unwrap_or(1.0),
            other => panic!("paso desconocido: {other}"),
        }
        self.mods = egui::Modifiers::NONE;
        self.frame(Vec::new());
        self.frame(Vec::new());
    }

    /// Cómo quedó: el cursor, lo elegido y cada pista (`*` elegida, `~` unida a su pareja).
    fn print(&self) {
        let a = &self.app;
        println!("  cursor {:.2} s · {} clips elegidos · {} pasos para deshacer", a.pos() as f64 / 1e7, a.selected_groups().len(), a.undo.len());
        for ti in a.display_order() {
            let pieces: Vec<String> = a.tracks[ti]
                .clips
                .iter()
                .map(|p| {
                    let name = p.path.file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                    let marks = [(a.is_selected(p), "*"), (p.link != 0, "~"), (p.muted, " mudo"), (p.still(), " quieto")];
                    let mut marks: String = marks.iter().filter(|m| m.0).map(|m| m.1).collect();
                    if p.fade_in > 0 || p.fade_out > 0 {
                        marks += &format!(" negro {:.1}/{:.1}", p.fade_in as f64 / 1e7, p.fade_out as f64 / 1e7);
                    }
                    format!("[{name} {:.1}-{:.1}{marks}]", p.start as f64 / 1e7, p.end() as f64 / 1e7)
                })
                .collect();
            println!("  {}: {}", a.track_name(ti), pieces.join(" "));
        }
    }
}

/// `--test-ui <paso> [<paso>...]`: la línea de tiempo de `CLIPPY_TEST_TIMELINE`, sin ventana, con el mouse y el teclado
/// de mentira; imprime cómo queda después de cada paso (con los fundidos a negro de entrada/salida). `<t>` va en
/// segundos de la línea (o `fin`: el costado derecho de la vista), con `+3px` o `-5px` para correrlo, y `<pista>` es v1,
/// a1... (`v1^`: a la altura de las esquinas de arriba, los fundidos) o `regla`. Pasos: `clic:<t>:<pista>`, `derecho:<t>:<pista>` (clic derecho), `arrastrar:<t>:<pista>:<t>:<pista>[:<cuadros
/// quieto antes de soltar>]` (los dos también con `ctrl+` o `shift+` adelante), `tecla:<combinación>` (`ctrl+a`,
/// `delete`, `ctrl+z`...), `cursor:<t>`, `iman:si|no` y `zoom:<veces>`.
pub(super) fn test_ui(steps: &[String]) -> i32 {
    let ctx = egui::Context::default();
    crate::ui_kit::theme::setup_style(&ctx);
    let mut app = EditorApp::new(ctx.clone(), None);
    app.wait_scan();
    app.set_view(crate::editor::shell::View::Edit);
    let mut sim = Sim { ctx, app, time: 0.0, mods: egui::Modifiers::NONE, at: Pos2::ZERO };
    sim.frame(Vec::new());
    sim.frame(Vec::new());
    println!("al empezar");
    sim.print();
    for s in steps {
        sim.step(s);
        println!("{s}");
        sim.print();
    }
    0
}

impl EditorApp {
    /// Con `CLIPPY_TEST_POINTER`, el mouse de verdad no cuenta y el editor hace lo que dice el guion, un paso por
    /// cuadro: para probar arrastres y sacar capturas en el momento justo sin tocar el mouse. `dump` anota en
    /// clippy.log la línea de tiempo y la biblioteca.
    pub(in crate::editor) fn test_pointer(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        let mut dump = || {
            let mut out = String::from("prueba: línea de tiempo\n");
            for t in &self.tracks {
                let kind = if t.kind == TrackKind::Video { "video" } else { "audio" };
                out += &format!("  pista {kind}:");
                for p in &t.clips {
                    let name = p.path.iter().rev().take(2).collect::<Vec<_>>().into_iter().rev().collect::<PathBuf>().display().to_string();
                    out += &format!(" [{name} {:.2}-{:.2} unión {}]", p.start as f64 / 1e7, p.end() as f64 / 1e7, p.link);
                }
                out += "\n";
            }
            out += &format!("  elegida {:?}, deshacer {}, imán {}\n", self.selected, self.undo.len(), self.prefs.magnet);
            out += &format!("  biblioteca {:?}: {:?}\n", self.browser.dir, self.assets.iter().map(|a| a.title.clone()).collect::<Vec<_>>());
            out += &format!("  importados {:?}\n  aviso {:?}", self.imported, self.message.as_ref().map(|m| &m.1));
            crate::log::log(&out);
        };
        let close = crate::ui_kit::test_script::run("CLIPPY_TEST_POINTER", ctx, raw, Some(&mut dump));
        if close {
            self.allow_close = true;
        }
    }
}
