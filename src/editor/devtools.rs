//! Pruebas del editor sin ventana (solo con `--features devtools`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui::{self, Pos2, Rangef, Rect};

use super::library;
use super::media::{self, Clip, Edit, Frame, Progress, Sizing};
use super::panels::CORNER_IN;
use crate::mf::Mf;
use super::player::Player;
use super::media::Curve;
use super::timeline::{Piece, Track, TrackKind, TrackRole, MAX_TRACKS};
use super::{EditorApp, HelpTab};

/// Pruebas sin ventana:
/// `--test-export <salida.mp4> <pista> <archivo> <ini_s> <fin_s> [<pista> <archivo> <ini_s> <fin_s> ...]` (ver `parts`)
/// `--test-frame <archivo> <t_s> <salida.ppm>`
/// `--test-session <archivo>` (ver `test_session`)
/// `--test-copy <archivo> <carpeta>` (como un importado soltado en una carpeta)
/// `--test-drop <imán 0|1> <pista> <inicio_s> <archivo>...` (videos soltados en la línea de tiempo)
/// Con ventana: `--editor` con `CLIPPY_TEST_POINTER` (ver `test_pointer`) mueve el mouse y aprieta solo.
fn secs(s: &str) -> i64 {
    (s.parse::<f64>().unwrap_or(0.0) * 1e7) as i64
}

/// Con CLIPPY_FRAME="cuartos,espejo,izq,arriba,der,abajo,encaje" (ej. "1,1,0,0,0.5,1,0"; encaje 0 entera,
/// 1 llenar, 2 estirar), la imagen de todas las piezas girada, espejada, recortada y encajada así.
fn test_frame() -> Frame {
    let Ok(v) = std::env::var("CLIPPY_FRAME") else { return Frame::default() };
    let n: Vec<f32> = v.split(',').map(|x| x.trim().parse().unwrap_or(0.0)).collect();
    let at = |i: usize, d: f32| n.get(i).copied().unwrap_or(d);
    Frame { turns: at(0, 0.0) as u8, flip: at(1, 0.0) != 0.0, crop: [at(2, 0.0), at(3, 0.0), at(4, 1.0), at(5, 1.0)], sizing: [Sizing::Whole, Sizing::Fill, Sizing::Stretch][(at(6, 0.0) as usize).min(2)] }
}

/// Con CLIPPY_RATIO="9:16", el lienzo con esa proporción.
fn test_ratio() -> Option<media::Ratio> {
    let v = std::env::var("CLIPPY_RATIO").ok()?;
    let (w, h) = v.split_once(':')?;
    Some((w.parse().ok()?, h.parse().ok()?))
}

/// Piezas por pista ("v1", "a1"...), ordenadas por inicio y con sus fundidos cruzados. Cada parte:
/// `<pista>[:<inicio_s>[:<volumen 0..2>[:<aparece_s>[:<se_va_s>]]]] <archivo> <ini_s> <fin_s>`. `<pista>` es v1,
/// v2... (imagen), a1, a2... (sonido), c1, c2... (las dos unidas, como entra un clip: en vN y aN) o k1, k2...
/// (la pista de cámara: sus piezas van encima de todo, dentro de la caja del overlay, y el archivo es el
/// `.cam.mp4`); sin inicio va después de la anterior de su pista. El `id` de cada pieza es el número de parte
/// (las unidas lo comparten).
fn parts(args: &[String]) -> BTreeMap<String, Vec<Clip>> {
    let mut tracks: BTreeMap<String, Vec<Clip>> = BTreeMap::new();
    for (k, c) in args.chunks(4).enumerate() {
        let mut tok = c[0].split(':');
        let name = tok.next().unwrap_or("c1");
        let names = match name.strip_prefix('c') {
            Some(n) => vec![format!("v{n}"), format!("a{n}")],
            None => vec![name.to_string()],
        };
        let at = tok.next().filter(|s| !s.is_empty()).map(secs);
        let gain = tok.next().filter(|s| !s.is_empty()).and_then(|g| g.parse().ok()).unwrap_or(1.0);
        let fade = (tok.next().map_or(0, secs), tok.next().map_or(0, secs));
        let start = at.unwrap_or_else(|| tracks.get(&names[0]).and_then(|l| l.last()).map_or(0, Clip::end));
        for n in names {
            // Con CLIPPY_SPEED, todas a esa velocidad (el mismo tramo del archivo dura menos o más).
            let speed: f64 = std::env::var("CLIPPY_SPEED").ok().and_then(|v| v.parse().ok()).unwrap_or(1.0);
            let src_in = secs(&c[2]);
            let len = if speed > 0.0 { ((secs(&c[3]) - src_in) as f64 / speed) as i64 } else { secs(&c[3]) - src_in };
            let frame = test_frame();
            let clip = Clip { id: k as u64 + 1, path: PathBuf::from(&c[1]), start, len, src_in, speed, fade, xfade: (0, 0), gain, curves: Default::default(), frame };
            tracks.entry(n).or_default().push(clip);
        }
    }
    for list in tracks.values_mut() {
        list.sort_by_key(|c| c.start);
        let overlaps = media::overlaps(&list.iter().map(|c| (c.start, c.end())).collect::<Vec<_>>());
        for (c, o) in list.iter_mut().zip(overlaps) {
            c.xfade = o;
        }
    }
    tracks
}

impl EditorApp {
    /// Con `CLIPPY_TEST_TIMELINE` (las mismas partes que `--test-export`, con `|` entre cada dato) el editor
    /// arranca con esa línea de tiempo: para sacar capturas sin tocar el mouse.
    pub(super) fn load_test_timeline(&mut self) {
        let Ok(spec) = std::env::var("CLIPPY_TEST_TIMELINE") else { return };
        let args: Vec<String> = spec.split('|').map(str::to_string).collect();
        let tracks = parts(&args);
        let shared = |id: u64| tracks.values().flatten().filter(|c| c.id == id).count() > 1;
        self.tracks.clear();
        // Id de cada pieza y su número de parte.
        let mut parts_of: Vec<(u64, u64)> = Vec::new();
        for (name, list) in &tracks {
            let is_cam = name.starts_with('k');
            let kind = if name.starts_with('v') || is_cam { TrackKind::Video } else { TrackKind::Audio };
            let n: usize = name[1..].parse().unwrap_or(1);
            let same = |t: &Track| t.kind == kind && (t.role == TrackRole::Camera) == is_cam;
            while self.tracks.iter().filter(|t| same(t)).count() < n {
                self.next_id += 1;
                let mut t = Track::new(self.next_id, kind);
                if is_cam {
                    t.role = TrackRole::Camera;
                }
                self.tracks.push(t);
            }
            let ti = (0..self.tracks.len()).filter(|&i| same(&self.tracks[i])).nth(n - 1).unwrap();
            for c in list {
                self.next_id += 1;
                let link = if shared(c.id) { 1000 + c.id } else { 0 };
                let (fade_in, fade_out) = c.fade;
                let p = Piece { id: self.next_id, path: c.path.clone(), start: c.start, len: c.len, src_in: c.src_in, speed: c.speed, gain: c.gain, muted: false, link, fade_in, fade_out, curves: c.curves, frame: c.frame };
                self.tracks[ti].clips.push(p);
                parts_of.push((self.next_id, c.id));
                self.loader.want_strip(&c.path);
            }
        }
        // La pista de cámara queda arriba de las de video normales; las de audio, al final.
        self.tracks.sort_by_key(|t| match (t.kind, t.role) {
            (TrackKind::Video, TrackRole::Normal) => 0,
            (TrackKind::Video, TrackRole::Camera) => 1,
            (TrackKind::Audio, _) => 2,
        });
        if self.count(TrackKind::Video) == 0 {
            self.tracks.insert(0, Track::new(1, TrackKind::Video));
        }
        // Con piezas de cámara, el estilo de su caja: el de CLIPPY_TEST_CAM o el de fábrica.
        let has_cam_pieces = self.tracks.iter().any(|t| t.role == TrackRole::Camera && !t.clips.is_empty());
        if has_cam_pieces || std::env::var_os("CLIPPY_TEST_CAM").is_some() {
            let mut ov = media::Overlay::new();
            if let Ok(cam) = std::env::var("CLIPPY_TEST_CAM") {
                let mut it = cam.split(',');
                ov.corner = it.next().and_then(|s| s.parse().ok()).unwrap_or(ov.corner);
                ov.size = it.next().and_then(|s| s.parse().ok()).unwrap_or(ov.size);
            }
            self.cam = Some(ov);
        }
        // Con CLIPPY_TEST_SELECT="1,3", elegidas las piezas de esas partes; si no, la primera.
        let chosen: Vec<u64> = std::env::var("CLIPPY_TEST_SELECT").unwrap_or_default().split(',').filter_map(|k| k.trim().parse().ok()).collect();
        self.selected = if chosen.is_empty() {
            self.tracks.iter().flat_map(|t| t.clips.first()).next().map(|p| p.id).into_iter().collect()
        } else {
            parts_of.iter().filter(|(_, part)| chosen.contains(part)).map(|(id, _)| *id).collect()
        };
        self.ratio = test_ratio();
        self.next_id += 1000;
        // Con CLIPPY_TEST_DIALOG=exportar, ayuda o recortar, arranca con ese diálogo abierto (o recortando la imagen).
        match std::env::var("CLIPPY_TEST_DIALOG").as_deref() {
            Ok("exportar") => self.export(),
            Ok("ayuda") => self.open_help(HelpTab::Keys),
            Ok("recortar") => self.start_crop(),
            _ => {}
        }
    }
}

/// Dónde quedó la línea de tiempo en el último cuadro (la anota `draw_tracks`), para que `--test-ui` sepa dónde tocar.
#[derive(Clone)]
pub(super) struct TestLayout {
    /// x del inicio de la línea y px por segundo.
    pub(super) x0: f32,
    pub(super) pps: f32,
    pub(super) rows: Vec<(usize, Rangef)>,
    pub(super) ruler: Rect,
    /// Lo que se ve de las pistas.
    pub(super) view: Rect,
}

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
fn test_ui(steps: &[String]) -> i32 {
    let ctx = egui::Context::default();
    crate::ui_kit::theme::setup_style(&ctx);
    let app = EditorApp::new(ctx.clone(), None);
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
    pub(super) fn test_pointer(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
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

pub fn test_cli(args: &[String]) -> i32 {
    let _mf = Mf::init();
    match args.first().map(|s| s.as_str()) {
        Some("--test-ui") => test_ui(&args[1..]),
        Some("--test-export") => {
            let out = PathBuf::from(&args[1]);
            let tracks = parts(&args[2..]);
            let mut edit = Edit { ratio: test_ratio(), ..Edit::default() };
            for (name, list) in tracks {
                if name.starts_with('k') {
                    edit.cam_clips.extend(list);
                } else if name.starts_with('v') {
                    edit.video.push(list);
                } else {
                    edit.audio.push(list);
                }
            }
            let cfg = crate::config::load();
            let target = std::env::var("CLIPPY_TARGET").ok().map(|v| {
                let p: Vec<&str> = v.split(',').collect();
                media::Target {
                    height: p.first().and_then(|x| x.parse().ok()).unwrap_or(0),
                    fps: p.get(1).and_then(|x| x.parse().ok()).unwrap_or(0),
                    bitrate: (p.get(2).and_then(|x| x.parse::<f64>().ok()).unwrap_or(8.0) * 1e6) as u32,
                    constant: p.get(3) == Some(&"c"),
                }
            });
            // Con CLIPPY_TEST_CAM="esquina,tamaño[,corrimiento]": la cámara visible toda la línea, con una
            // pieza por cada pieza de video (alineadas, con el corrimiento sumado al arranque del archivo,
            // como las crea el editor). El `.cam.mp4` tiene que estar junto al video de cada pieza. Con
            // partes "k1" (pista de cámara) no: esas ya dicen qué se ve y dónde, y esto solo da la esquina
            // y el tamaño de su caja.
            if let Ok(cam) = std::env::var("CLIPPY_TEST_CAM") {
                let mut it = cam.split(',');
                let corner = it.next().and_then(|s| s.parse().ok()).unwrap_or(2);
                let size = it.next().and_then(|s| s.parse().ok()).unwrap_or(0.2);
                let off = it.next().and_then(|s| s.parse().ok()).unwrap_or(0);
                edit.cam = Some(media::Overlay { corner, size, visible: Vec::new() });
                if edit.cam_clips.is_empty() {
                    for c in edit.video.iter().flatten() {
                        let Some(cp) = media::cam_path(&c.path) else { continue };
                        edit.cam_clips.push(Clip {
                            id: c.id,
                            path: cp,
                            start: c.start,
                            len: c.len,
                            src_in: c.src_in + off,
                            speed: c.speed,
                            fade: (0, 0),
                            xfade: (0, 0),
                            gain: 0.0,
                            curves: Default::default(),
                            frame: Default::default(),
                        });
                    }
                    edit.cam_clips.sort_by_key(|c| c.start);
                }
            }
            if !edit.cam_clips.is_empty() && edit.cam.is_none() {
                edit.cam = Some(media::Overlay::new());
            }
            let opts = media::ExportOpts { bitrate: cfg.bitrate_mbps * 1_000_000, target };
            let t = Instant::now();
            match media::export(&edit, &out, &opts, &Progress::new()) {
                Ok(m) => {
                    println!("OK {m} en {:.2} s", t.elapsed().as_secs_f64());
                    0
                }
                Err(e) => {
                    println!("ERROR {e:?}");
                    1
                }
            }
        }
        Some("--test-copy") => {
            // Copia un video a una carpeta como un importado soltado ahí: cuánto va, dónde quedó y su caché.
            let (from, dir) = (PathBuf::from(&args[1]), PathBuf::from(&args[2]));
            let mut seen = Vec::new();
            let t = Instant::now();
            match library::copy_into(&from, &dir, |f| {
                if seen.last().is_none_or(|&l: &f32| f - l >= 0.1) {
                    seen.push(f);
                }
            }) {
                Ok(to) => {
                    let cache = crate::clipcache::cache_file(&to).exists();
                    println!("OK {} en {:.2} s, progreso {seen:?}, caché {cache}, original {}", to.display(), t.elapsed().as_secs_f64(), from.exists());
                    0
                }
                Err(e) => {
                    println!("ERROR {e}");
                    1
                }
            }
        }
        Some("--test-drop") => {
            // Suelta videos de la biblioteca en una línea de tiempo (la de CLIPPY_TEST_TIMELINE) como al arrastrarlos:
            // `--test-drop <imán 0|1> <pista> <inicio_s> <archivo>...`, con la pista en el orden en que se ven (0 = la
            // de arriba). Anota cómo queda, y cómo queda después de un solo deshacer.
            let mut app = EditorApp::new(egui::Context::default(), None);
            app.prefs.magnet = args[1] == "1";
            let rows = app.display_order();
            let over = rows.get(args[2].parse::<usize>().unwrap_or(0)).copied().unwrap_or(0);
            let paths: Vec<PathBuf> = args[4..].iter().map(PathBuf::from).collect();
            // Como la línea de tiempo: la parte de ese tipo a la pista elegida y la otra a la primera de su tipo.
            let first = |k: TrackKind| app.tracks.iter().position(|t| t.kind == k);
            let (vt, at) = match app.tracks[over].kind {
                TrackKind::Video => (over, first(TrackKind::Audio)),
                TrackKind::Audio => (first(TrackKind::Video).unwrap_or(0), Some(over)),
            };
            let show = |app: &EditorApp| {
                for t in &app.tracks {
                    let kind = if t.kind == TrackKind::Video { "video" } else { "audio" };
                    let pieces: Vec<String> = t.clips.iter().map(|p| format!("{} {:.2}-{:.2} u{}", p.path.file_stem().unwrap_or_default().to_string_lossy(), p.start as f64 / 1e7, p.end() as f64 / 1e7, p.link)).collect();
                    println!("  {kind}: {}", pieces.join(" | "));
                }
            };
            println!("antes:");
            show(&app);
            let new = app.drop_videos(&paths, secs(&args[3]), vt, at);
            println!("soltados {} (elegidas {:?}):", new.len(), app.selected.iter().map(|s| new.iter().position(|n| n.0 == *s)).collect::<Vec<_>>());
            show(&app);
            app.undo();
            println!("con un deshacer:");
            show(&app);
            0
        }
        Some("--test-strip") => {
            let path = PathBuf::from(&args[1]);
            let t = Instant::now();
            let pr = media::probe(&path).unwrap();
            println!("probe: {:?}", t.elapsed());
            let t = Instant::now();
            let w = media::waveform(&path).unwrap();
            println!("forma de onda ({} valores): {:?}", w.len(), t.elapsed());
            let t = Instant::now();
            let k = media::keyframes(&path).unwrap();
            println!("fotogramas clave ({}): {:?}", k.len(), t.elapsed());
            let t = Instant::now();
            let c = crate::clipcache::load(&path);
            println!("caché: {} en {:?}", if c.is_some() { "encontrada" } else { "no hay" }, t.elapsed());
            let t = Instant::now();
            let mut s = library::Strip::new(&path, library::strip_plan(pr.duration, &k), &pr);
            let mut n = 0;
            while let Some(i) = s.in_order() {
                n += s.frame(i).is_some() as usize;
            }
            println!("{n} miniaturas (abriendo el decodificador): {:?}", t.elapsed());
            0
        }
        Some("--test-session") => test_session(&PathBuf::from(&args[1])),
        Some("--test-covers") => {
            // Portadas de varios archivos, como las saca la biblioteca: una por una y en varios hilos.
            for threads in [1, 4] {
                let t = Instant::now();
                let next = std::sync::atomic::AtomicUsize::new(1);
                std::thread::scope(|s| {
                    for _ in 0..threads {
                        s.spawn(|| {
                            let _mf = Mf::init();
                            while let Some(f) = args.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                                let path = PathBuf::from(f);
                                let pr = media::probe(&path).unwrap();
                                library::cover_image(&path, &pr).unwrap();
                            }
                        });
                    }
                });
                println!("{} portadas ({threads} hilos): {:?}", args.len() - 1, t.elapsed());
            }
            0
        }
        Some("--test-frame") => {
            let path = PathBuf::from(&args[1]);
            let probe = media::probe(&path).unwrap();
            let p = Player::open(path, &probe, egui::Context::default(), true);
            std::thread::sleep(Duration::from_millis(800));
            p.seek(secs(&args[2]));
            std::thread::sleep(Duration::from_millis(800));
            if let Some(e) = p.shared.error.lock().unwrap().clone() {
                println!("ERROR {e}");
                return 1;
            }
            let f = p.shared.frame.lock().unwrap().clone();
            match f {
                Some(f) => {
                    let [w, h] = f.size;
                    let mut ppm = format!("P6 {w} {h} 255\n").into_bytes();
                    for px in &f.pixels {
                        ppm.extend_from_slice(&[px.r(), px.g(), px.b()]);
                    }
                    std::fs::write(&args[3], ppm).unwrap();
                    println!("OK {w}x{h}");
                    0
                }
                None => {
                    println!("ERROR sin cuadro");
                    1
                }
            }
        }
        _ => 2,
    }
}

/// La edición guardada en session.json, con un editor sin ventana (correr con `APPDATA` propio, porque la borra):
/// vuelve igual al reabrir, se guarda sola un rato después de cada cambio aunque el proceso muera, un clip abierto
/// con el editor se suma, "Nueva edición" se deshace, las piezas de un archivo que ya no está se sacan con aviso y
/// un JSON roto arranca vacío. Imprime cada paso; sale con 1 si alguno falla.
fn test_session(clip: &Path) -> i32 {
    let ctx = egui::Context::default();
    let open = |file: Option<PathBuf>| EditorApp::new(ctx.clone(), file);
    let edit = |app: &EditorApp| serde_json::to_string(&app.snapshot()).unwrap_or_default();
    let pieces = |app: &EditorApp| app.tracks.iter().flat_map(|t| t.clips.clone()).collect::<Vec<Piece>>();
    let file = crate::log::app_dir().join("session.json");
    let saved = || std::fs::read_to_string(&file).unwrap_or_default();
    let mut failed = 0;
    let mut check = |what: &str, ok: bool| {
        println!("{} {what}", if ok { "OK   " } else { "FALLA" });
        failed += !ok as i32;
    };
    let _ = std::fs::remove_file(&file);

    // Editar y cerrar: vuelve la misma edición, con el cursor y el zoom.
    let mut a = open(Some(clip.to_path_buf()));
    check("abrir con un clip lo pone en la línea", !pieces(&a).is_empty());
    a.seek(a.total() / 2);
    a.split();
    a.toggle_marker();
    a.set_ratio(Some((9, 16)));
    a.zoom = 3.0;
    check("un cambio no se escribe en el acto", saved().is_empty());
    a.save_session(); // al cerrar la ventana
    let (before, pos) = (edit(&a), a.pos());
    drop(a);
    let mut b = open(None);
    check("al reabrir vuelve la misma edición", edit(&b) == before);
    check("vuelven el cursor y el zoom", b.pos() == pos && b.zoom == 3.0);

    // Un cambio se guarda solo, SAVE_DELAY después; si el proceso muere ahí, no se pierde.
    let t = b.total();
    b.seek(t / 4);
    b.split();
    b.autosave();
    check("justo después del cambio todavía no escribe", !saved().contains(&edit(&b)));
    std::thread::sleep(super::session::SAVE_DELAY + Duration::from_millis(100));
    b.autosave();
    check("pasado el rato se guarda solo", saved().contains(&edit(&b)));

    // Con el botón del mouse apretado (arrastrando) no escribe aunque ya sea hora; al soltarlo, sí.
    let mouse = |down: bool| {
        let pos = egui::pos2(10.0, 10.0);
        let mut raw = egui::RawInput::default();
        raw.events.push(egui::Event::PointerMoved(pos));
        raw.events.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: down, modifiers: Default::default() });
        let _ = ctx.run(raw, |_| {});
    };
    mouse(true);
    b.toggle_marker();
    std::thread::sleep(super::session::SAVE_DELAY + Duration::from_millis(100));
    b.autosave();
    check("arrastrando no escribe", !saved().contains(&edit(&b)));
    mouse(false);
    b.autosave();
    check("al soltar se guarda", saved().contains(&edit(&b)));

    let (before, had) = (edit(&b), pieces(&b));
    drop(b); // sin guardar al cerrar: como si se matara el proceso
    let c = open(None);
    check("matando el proceso vuelve todo", edit(&c) == before);
    drop(c);

    // Abrir un clip con una edición en curso lo suma sin tocar lo que había.
    let mut d = open(Some(clip.to_path_buf()));
    let now = pieces(&d);
    check("un clip abierto se suma a la edición", now.len() > had.len() && had.iter().all(|p| now.contains(p)));

    // Nueva edición vacía la línea y se deshace.
    let before = edit(&d);
    d.new_edit();
    check("nueva edición vacía la línea", d.is_blank());
    d.undo();
    check("y se puede deshacer", edit(&d) == before);

    // Un archivo que ya no está: sus piezas se sacan y se avisa cuál.
    let gone = crate::log::app_dir().join("borrado.mp4");
    let _ = std::fs::copy(clip, &gone);
    d.add_to_timeline(&gone);
    let n = pieces(&d).len();
    d.save_session();
    drop(d);
    let mut removed = false;
    for _ in 0..20 {
        removed = std::fs::remove_file(&gone).is_ok();
        if removed {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    check("se borró el archivo de prueba", removed);
    let e = open(None);
    let msg = e.message.as_ref().map(|m| m.1.clone()).unwrap_or_default();
    println!("      aviso: {msg}");
    check("sus piezas se sacan", pieces(&e).len() == n - 2 && pieces(&e).iter().all(|p| p.path != gone));
    check("y el aviso dice de qué archivo", msg.contains("borrado.mp4"));
    drop(e);

    // Una sesión de la versión vieja (la cámara como overlay con tramos visibles) se migra a la pista de
    // cámara con piezas reales, con el corrimiento de la grabadora, y no se duplica al reabrir.
    let main = crate::log::app_dir().join("par.mp4");
    let camf = crate::log::app_dir().join("par.cam.mp4");
    std::fs::copy(clip, &main).unwrap();
    std::fs::copy(clip, &camf).unwrap();
    // La caché del .cam con el corrimiento que anota la grabadora (para el .cam de la copia y el del
    // clip original: la sesión restaurada apunta a ese).
    let write_cam_cache = |p: &Path| {
        let m = std::fs::metadata(p).unwrap();
        let cache = serde_json::json!({
            "v": 3,
            "size": m.len(),
            "modified": m.modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs(),
            "peak": "",
            "rms": "",
            "keyframes": [],
            "cam_src": 8283333i64,
        });
        std::fs::write(crate::clipcache::cache_file(p), cache.to_string()).unwrap();
    };
    write_cam_cache(&camf);
    if let Some(orig_cam) = media::cam_path(clip) {
        write_cam_cache(&orig_cam);
    }
    let mut g = open(None);
    let had_cam = g.cam_track().map(|ti| g.tracks[ti].clips.len()).unwrap_or(0);
    let had_total = g.total();
    g.add_to_timeline(&main);
    // Agregar un clip con su .cam al lado agrega a la pista de cámara una pieza alineada (la pista ya
    // existía de la sesión restaurada: se reutiliza, con su corrimiento).
    let auto: Vec<&Piece> = g.cam_track().map(|ti| g.tracks[ti].clips.iter().skip(had_cam).collect()).unwrap_or_default();
    check(
        "agregar un clip con .cam agrega su pieza de cámara",
        auto.len() == 1 && auto[0].start == had_total && auto[0].len > 0 && auto[0].src_in == 8283333 && g.cam_track().is_some_and(|ti| g.tracks[ti].hidden),
    );
    // Como lo guardaba la versión vieja: sin pista de cámara, con el overlay y sus tramos visibles. Dos
    // tramos sobre una pieza principal reordenada/recortada: cada cruce es una pieza, con el instante
    // de la línea corrido al archivo (como la sesión real del usuario).
    g.tracks.retain(|t| t.role != TrackRole::Camera);
    g.cam = Some(media::Overlay { corner: 2, size: 0.2, visible: vec![(0, secs("1")), (secs("2"), secs("5"))] });
    g.save_session();
    drop(g);
    let mut h = open(None);
    let cam_pieces: Vec<Piece> = h.tracks.iter().filter(|t| t.role == TrackRole::Camera).flat_map(|t| t.clips.clone()).collect();
    for p in &cam_pieces {
        println!("      cámara: {:.2}-{:.2} s, archivo desde {:.3} s", p.start as f64 / 1e7, p.end() as f64 / 1e7, p.src_in as f64 / 1e7);
    }
    check("la sesión vieja migra a una pieza de cámara por tramo", cam_pieces.len() == 2);
    check(
        "con los tramos y el corrimiento bien",
        cam_pieces.len() == 2
            && cam_pieces[0].start == 0
            && cam_pieces[0].len == secs("1")
            && cam_pieces[0].src_in == 8283333
            && cam_pieces[1].start == secs("2")
            && cam_pieces[1].len == secs("3")
            && cam_pieces[1].src_in == secs("2") + 8283333,
    );
    check("y la pista de cámara se ve", h.cam_track().is_some_and(|ti| !h.tracks[ti].hidden));
    h.save_session();
    drop(h);
    let h2 = open(None);
    let n2 = h2.tracks.iter().filter(|t| t.role == TrackRole::Camera).flat_map(|t| t.clips.clone()).count();
    check("al reabrir no se duplica", n2 == 2);
    drop(h2);

    // Mostrar u ocultar la cámara en un tramo (el clic derecho): mostrar agrega piezas donde falta sin
    // tocar las que hay; ocultar las recorta; todo se deshace.
    let spans = |a: &EditorApp| -> Vec<(i64, i64)> {
        a.cam_track()
            .map(|ti| a.tracks[ti].clips.iter().map(|p| (p.start, p.end())).collect())
            .unwrap_or_default()
    };
    let mut k = open(None);
    check("la sesión migrada tiene sus dos piezas", spans(&k) == vec![(0, secs("1")), (secs("2"), secs("5"))]);
    k.cam_show(secs("6"), secs("10"), true);
    check(
        "mostrarla en un tramo agrega una pieza donde falta",
        spans(&k) == vec![(0, secs("1")), (secs("2"), secs("5")), (secs("6"), secs("10"))],
    );
    k.cam_show(0, secs("3"), false);
    check(
        "ocultarla en un tramo recorta sus piezas",
        spans(&k) == vec![(secs("3"), secs("5")), (secs("6"), secs("10"))],
    );
    k.undo();
    check(
        "y se deshace",
        spans(&k) == vec![(0, secs("1")), (secs("2"), secs("5")), (secs("6"), secs("10"))],
    );
    // Ocultar un tramo no toca lo que está antes o después: la pieza de antes no se estira hasta el
    // tramo (el hueco queda), la de después conserva su id y su fundido de entrada, y la que pisa el
    // tramo se parte como al dividir.
    let ct = k.cam_track().unwrap();
    let at = k.tracks[ct].clips.iter().position(|p| p.start == secs("6")).unwrap();
    k.tracks[ct].clips[at].fade_in = secs("1");
    let (id_after, id_mid) = (k.tracks[ct].clips[at].id, k.tracks[ct].clips.iter().find(|p| p.start == secs("2")).unwrap().id);
    k.cam_show(secs("7"), secs("10"), false);
    check(
        "ocultar un tramo no estira la pieza de antes ni borra el hueco",
        spans(&k) == vec![(0, secs("1")), (secs("2"), secs("5")), (secs("6"), secs("7"))],
    );
    k.undo();
    k.cam_show(secs("3"), secs("4"), false);
    let after: Vec<(u64, i64)> = k.tracks[k.cam_track().unwrap()]
        .clips
        .iter()
        .filter(|p| p.start == secs("6"))
        .map(|p| (p.id, p.fade_in))
        .collect();
    let left: Vec<u64> = k.tracks[k.cam_track().unwrap()].clips.iter().filter(|p| p.start == secs("2")).map(|p| p.id).collect();
    check(
        "solo la pieza que pisa el tramo se parte; la de después conserva id y fundido",
        spans(&k) == vec![(0, secs("1")), (secs("2"), secs("3")), (secs("4"), secs("5")), (secs("6"), secs("10"))]
            && after == vec![(id_after, secs("1"))]
            && left == vec![id_mid],
    );
    k.undo();
    check(
        "y también se deshace",
        spans(&k) == vec![(0, secs("1")), (secs("2"), secs("5")), (secs("6"), secs("10"))],
    );
    drop(k);

    // Resincronizar la cámara con el principal (la acción explícita): si ya está alineada, no cambia nada;
    // si sus piezas se descuadraron, las vuelve a alinear con el corrimiento de la grabadora. Y la pista
    // de cámara se nombra como pista de video con su rol ("Video 2 · Cámara").
    let mut r = open(None);
    let Some(ct) = r.cam_track() else { panic!("sin pista de cámara para la prueba") };
    check("la pista de cámara se nombra con su rol", r.track_name(ct).contains("·"));
    // Primera pasada: deja las piezas de cámara alineadas con los principales (la sesión puede traer
    // piezas de más de las pruebas anteriores). La segunda ya no tiene nada que cambiar.
    let (changed, approx) = r.cam_resync();
    check("la primera resincronización no queda aproximada", !approx);
    let mains: Vec<Piece> = r
        .tracks
        .iter()
        .filter(|t| t.kind == TrackKind::Video && t.role == TrackRole::Normal)
        .flat_map(|t| t.clips.iter().cloned())
        .filter(|p| media::cam_path(&p.path).is_some())
        .collect();
    let expect: Vec<(i64, i64)> = mains.iter().map(|p| (p.start, p.end())).collect();
    let offs: Vec<i64> = mains.iter().map(|p| p.src_in + 8283333).collect();
    check(
        "resincronizar re-alinea con el principal (o no cambia nada si ya está)",
        !changed || (spans(&r) == expect && r.tracks[r.cam_track().unwrap()].clips.iter().map(|p| p.src_in).collect::<Vec<i64>>() == offs),
    );
    let before = edit(&r);
    let (changed, approx) = r.cam_resync();
    check("alineada, resincronizar no cambia nada", !changed && !approx && edit(&r) == before);
    let ct2 = r.cam_track().unwrap();
    r.tracks[ct2].clips.clear();
    let (changed, approx) = r.cam_resync();
    let srcs: Vec<i64> = r.tracks[ct2].clips.iter().map(|p| p.src_in).collect();
    check("resincronizar reconstruye las piezas del principal", changed && !approx && spans(&r) == expect);
    check("con el corrimiento que anotó la grabadora", srcs == offs);
    r.undo();
    drop(r);

    // Principales en dos pistas de video (pisan el mismo tramo): la comparación con lo que hay es de
    // multiconjunto, así que resincronizar dos veces seguidas deja la segunda sin cambios (idempotente).
    let mut m = open(None);
    m.cam_resync();
    m.add_track(TrackKind::Video);
    let vt2 = m.tracks.iter().position(|t| t.kind == TrackKind::Video && t.role == TrackRole::Normal && t.clips.is_empty()).unwrap();
    let pr = m.loader.probe(clip).unwrap();
    m.next_id += 1;
    m.tracks[vt2].clips.push(Piece {
        id: m.next_id,
        path: clip.to_path_buf(),
        start: secs("2"),
        len: pr.duration.min(secs("8")),
        src_in: 0,
        speed: 1.0,
        gain: 1.0,
        muted: false,
        link: 0,
        fade_in: 0,
        fade_out: 0,
        curves: (Curve::Linear, Curve::Linear),
        frame: Frame::default(),
    });
    m.tracks[vt2].clips.sort_by_key(|p| p.start);
    let (changed, _) = m.cam_resync();
    check("resincronizar con principales en dos pistas alinea las dos", changed);
    let before = edit(&m);
    let (changed, approx) = m.cam_resync();
    check("y resincronizar de nuevo no cambia nada", !changed && !approx && edit(&m) == before);
    drop(m);

    // Sin pista de cámara, resincronizar (la acción manual del usuario) la crea a la vista; no como la
    // auto-detección de un clip nuevo, que nace oculta.
    let mut n = open(None);
    n.tracks.retain(|t| t.role != TrackRole::Camera);
    let (changed, _) = n.cam_resync();
    check(
        "resincronizar sin pista la crea y a la vista",
        changed && n.cam_track().is_some_and(|ti| !n.tracks[ti].hidden && !n.tracks[ti].clips.is_empty()),
    );
    drop(n);

    // Sin lugar para crear la pista de cámara (ya hay el máximo de pistas de video): resincronizar no
    // cambia nada, avisa el motivo y no anota un paso de deshacer vacío.
    let mut q = open(None);
    q.tracks.retain(|t| t.role != TrackRole::Camera);
    while q.count(TrackKind::Video) < MAX_TRACKS {
        q.add_track(TrackKind::Video);
    }
    q.undo.clear();
    let (changed, _) = q.cam_resync();
    let msg = q.message.as_ref().map(|m| m.1.clone()).unwrap_or_default();
    check(
        "sin lugar para la pista, resincronizar avisa y no cambia nada",
        !changed && msg.contains("lugar") && q.undo.is_empty(),
    );
    drop(q);

    // La biblioteca mueve y renombra el par (principal + .cam) junto: la cámara toma el nombre final del
    // principal (nunca un "Y.cam (2).mp4" que la biblioteca no entendería) y sus cachés van con ellos.
    let lib = crate::log::app_dir().join("par-lib");
    let _ = std::fs::remove_dir_all(&lib);
    std::fs::create_dir_all(lib.join("a")).unwrap();
    std::fs::create_dir_all(lib.join("b")).unwrap();
    let pa = lib.join("a").join("A.mp4");
    let ca = lib.join("a").join("A.cam.mp4");
    std::fs::copy(clip, &pa).unwrap();
    std::fs::copy(clip, &ca).unwrap();
    write_cam_cache(&ca);
    write_cam_cache(&pa);
    let (to, cam_to) = library::move_into(&pa, &lib.join("b")).unwrap();
    check(
        "mover lleva el par junto, con el nombre del destino",
        to == lib.join("b").join("A.mp4") && cam_to.as_ref() == Some(&lib.join("b").join("A.cam.mp4")),
    );
    check(
        "las cachés de los dos van con ellos",
        crate::clipcache::cache_file(&to).exists() && crate::clipcache::cache_file(cam_to.as_ref().unwrap()).exists(),
    );
    println!("      cachés: {to:?} {} cam {:?} {}", crate::clipcache::cache_file(&to).exists(), cam_to, crate::clipcache::cache_file(cam_to.as_ref().unwrap()).exists());
    let to2 = library::rename_cam_pair(&to, &lib.join("b").join("B.mp4")).unwrap();
    check(
        "renombrar al principal renombra a la cámara con él",
        to2 == lib.join("b").join("B.mp4") && library::cam_pair(&to2).exists() && !lib.join("b").join("A.cam.mp4").exists(),
    );
    // Con el nombre de cámara ocupado, el principal pasa a la variante libre siguiente en vez de dejar
    // un "B.cam (2).mp4" roto.
    let orphan = lib.join("b").join("C.cam.mp4");
    std::fs::copy(clip, &orphan).unwrap();
    let to3 = library::rename_cam_pair(&to2, &lib.join("b").join("C.mp4")).unwrap();
    check(
        "con la cámara ocupada, el principal toma la variante libre",
        to3 == lib.join("b").join("C (2).mp4") && library::cam_pair(&to3).exists(),
    );
    // Renombrar una carpeta migra también las cachés de los .cam que van adentro.
    let pd = lib.join("a").join("D.mp4");
    let cd = lib.join("a").join("D.cam.mp4");
    std::fs::copy(clip, &pd).unwrap();
    std::fs::copy(clip, &cd).unwrap();
    write_cam_cache(&cd);
    let moved = library::rename_folder(&lib.join("a"), &lib.join("a2")).unwrap();
    let mut names: Vec<String> = moved.iter().map(|(p, _)| p.file_name().unwrap_or_default().to_string_lossy().into_owned()).collect();
    names.sort();
    check(
        "renombrar la carpeta lleva videos y cámaras con sus cachés",
        names == vec!["D.cam.mp4".to_string(), "D.mp4".to_string()]
            && lib.join("a2").join("D.cam.mp4").exists()
            && crate::clipcache::cache_file(&lib.join("a2").join("D.cam.mp4")).exists(),
    );
    let _ = std::fs::remove_dir_all(&lib);

    // Un JSON roto: arranca vacío y lo anota en clippy.log.
    let _ = std::fs::write(&file, "{roto");
    let f = open(None);
    let log = std::fs::read_to_string(crate::log::app_dir().join("clippy.log")).unwrap_or_default();
    check("con el JSON roto arranca vacío", f.is_empty() && f.message.is_none());
    check("y lo anota en clippy.log", log.contains("session.json no se entiende"));
    failed.min(1)
}
