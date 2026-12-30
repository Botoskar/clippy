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

/// Un paso de `CLIPPY_TEST_POINTER`.
#[derive(Clone)]
enum Step {
    /// Esperar tantos cuadros.
    Wait(u32),
    /// Esperar tantos segundos (desde que empieza la espera, o hasta ese momento si ya empezó).
    Pause(f64, Option<f64>),
    /// Llevar el mouse ahí (en puntos de la ventana) en tantos cuadros, en línea recta.
    Glide(egui::Pos2, u32),
    Down,
    Up,
    /// Apretar y soltar una tecla (con Ctrl o Shift si están apretados).
    Key(egui::Key),
    /// Ctrl y Shift apretados (o sueltos) desde acá.
    Mods(egui::Modifiers),
    /// Captura de la ventana (BMP) en esa ruta.
    Shot(PathBuf),
    /// Anota en clippy.log la línea de tiempo y la biblioteca.
    Dump,
    Quit,
}

/// El guion del mouse: lo que falta y dónde está.
struct Script {
    steps: std::collections::VecDeque<Step>,
    at: egui::Pos2,
    mods: egui::Modifiers,
    shot: Option<PathBuf>,
}

static SCRIPT: std::sync::Mutex<Option<Script>> = std::sync::Mutex::new(None);

/// Lee `CLIPPY_TEST_POINTER`: pasos separados por `;` (`move x y [cuadros]`, `down`, `up`, `key Escape`, `wait cuadros`,
/// `pause ms`,
/// `ctrl`, `shift`, `nomods`, `shot ruta.bmp`, `dump`, `quit`). Las coordenadas son puntos de la ventana (con `CLIPPY_TEST_WINDOW` el tamaño
/// queda fijo).
fn parse_script(spec: &str) -> Script {
    let mut steps = std::collections::VecDeque::new();
    for s in spec.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        let w: Vec<&str> = s.split_whitespace().collect();
        let num = |i: usize| w.get(i).and_then(|x| x.parse::<f32>().ok()).unwrap_or(0.0);
        steps.push_back(match w[0] {
            "move" => Step::Glide(egui::pos2(num(1), num(2)), num(3).max(1.0) as u32),
            "down" => Step::Down,
            "up" => Step::Up,
            "key" => Step::Key(w.get(1).and_then(|k| egui::Key::from_name(k)).unwrap_or(egui::Key::Escape)),
            "ctrl" => Step::Mods(egui::Modifiers::COMMAND),
            "shift" => Step::Mods(egui::Modifiers::SHIFT),
            "nomods" => Step::Mods(egui::Modifiers::NONE),
            "wait" => Step::Wait(num(1) as u32),
            "pause" => Step::Pause(num(1) as f64 / 1000.0, None),
            "shot" => Step::Shot(PathBuf::from(s[4..].trim())),
            "dump" => Step::Dump,
            "quit" => Step::Quit,
            other => {
                crate::log::log(&format!("CLIPPY_TEST_POINTER: no entiendo «{other}»"));
                Step::Wait(0)
            }
        });
    }
    Script { steps, at: egui::Pos2::ZERO, mods: egui::Modifiers::NONE, shot: None }
}

/// BMP de 24 bits de una captura (sin sumar dependencias para escribir PNG).
fn save_bmp(path: &std::path::Path, img: &egui::ColorImage) {
    let [w, h] = img.size;
    let row = (w * 3).div_ceil(4) * 4;
    let mut b = Vec::with_capacity(54 + row * h);
    let size = (54 + row * h) as u32;
    b.extend_from_slice(b"BM");
    b.extend_from_slice(&size.to_le_bytes());
    b.extend_from_slice(&[0; 4]);
    b.extend_from_slice(&54u32.to_le_bytes());
    b.extend_from_slice(&40u32.to_le_bytes());
    b.extend_from_slice(&(w as i32).to_le_bytes());
    b.extend_from_slice(&(h as i32).to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&24u16.to_le_bytes());
    b.extend_from_slice(&[0; 24]);
    for y in (0..h).rev() {
        for x in 0..w {
            let c = img.pixels[y * w + x];
            b.extend_from_slice(&[c.b(), c.g(), c.r()]);
        }
        b.resize(b.len() + row - w * 3, 0);
    }
    let _ = std::fs::write(path, b);
}

impl EditorApp {
    /// Con `CLIPPY_TEST_POINTER`, el mouse de verdad no cuenta y el editor hace lo que dice el guion, un paso por
    /// cuadro: para probar arrastres y sacar capturas en el momento justo sin tocar el mouse.
    pub(in crate::editor) fn test_pointer(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        let mut guard = SCRIPT.lock().unwrap();
        if guard.is_none() {
            let Ok(spec) = std::env::var("CLIPPY_TEST_POINTER") else { return };
            *guard = Some(parse_script(&spec));
        }
        let Some(s) = guard.as_mut() else { return };
        for e in &raw.events {
            if let egui::Event::Screenshot { image, .. } = e {
                if let Some(path) = s.shot.take() {
                    save_bmp(&path, image);
                    crate::log::log(&format!("prueba: captura {} ({:?}, {} px por punto)", path.display(), image.size, ctx.pixels_per_point()));
                }
            }
        }
        raw.events.retain(|e| !matches!(e, egui::Event::PointerMoved(_) | egui::Event::PointerButton { .. } | egui::Event::PointerGone | egui::Event::MouseWheel { .. }));
        raw.modifiers = s.mods;
        if s.shot.is_some() {
            ctx.request_repaint();
            return;
        }
        let Some(step) = s.steps.pop_front() else { return };
        let mods = s.mods;
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: mods };
        let key = |key, pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: mods };
        match step {
            Step::Wait(n) if n > 1 => s.steps.push_front(Step::Wait(n - 1)),
            Step::Wait(_) => {}
            Step::Pause(secs, until) => {
                let now = raw.time.unwrap_or_else(|| ctx.input(|i| i.time));
                let until = until.unwrap_or(now + secs);
                if now < until {
                    s.steps.push_front(Step::Pause(secs, Some(until)));
                }
            }
            Step::Glide(to, n) => {
                let p = s.at + (to - s.at) / n as f32;
                s.at = p;
                raw.events.push(egui::Event::PointerMoved(p));
                if n > 1 {
                    s.steps.push_front(Step::Glide(to, n - 1));
                }
            }
            Step::Down => raw.events.push(button(s.at, true)),
            Step::Up => raw.events.push(button(s.at, false)),
            Step::Key(k) => raw.events.extend([key(k, true), key(k, false)]),
            Step::Mods(m) => {
                s.mods = m;
                raw.modifiers = m;
            }
            // Con la ventana minimizada no hay imagen (egui_glow entra en pánico si se la pide).
            Step::Shot(path) if ctx.input(|i| i.viewport().minimized == Some(true) || i.screen_rect.width() < 1.0) => {
                crate::log::log(&format!("prueba: sin captura {} (ventana minimizada)", path.display()));
            }
            Step::Shot(path) => {
                s.shot = Some(path);
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot);
            }
            Step::Dump => {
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
            }
            Step::Quit => {
                self.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        ctx.request_repaint();
    }
}
