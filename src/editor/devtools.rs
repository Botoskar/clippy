//! Pruebas del editor sin ventana (solo con `--features devtools`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui::{self, Pos2, Rangef, Rect};

use super::library;
use super::media::{self, Clip, Edit, Frame, Placed, Progress, Sizing};
use super::panels::CORNER_IN;
use super::preview::{TestCanvasLayout, KEEP_VISIBLE, SnapGuides};
use crate::mf::Mf;
use super::player::Player;
use super::media::Curve;
use super::timeline::{Piece, Track, TrackKind, TrackRole, MAX_TRACKS};
use super::{EditorApp, HelpTab};

/// Pruebas sin ventana:
/// `--test-export <salida.mp4> <pista> <archivo> <ini_s> <fin_s> [<pista> <archivo> <ini_s> <fin_s> ...]` (ver `parts`)
/// `--test-frame <archivo> <t_s> <salida.ppm>`
/// `--test-session <archivo>` (ver `test_session`)
/// `--test-layout` (ver `test_layout`)
/// `--test-canvas <archivo>` (ver `test_canvas`)
/// `--test-copy <archivo> <carpeta>` (como un importado soltado en una carpeta)
/// `--test-drop <imán 0|1> <pista> <inicio_s> <archivo>...` (videos soltados en la línea de tiempo)
/// Con ventana: `--editor` con `CLIPPY_TEST_POINTER` (ver `test_pointer`) mueve el mouse y aprieta solo.
fn secs(s: &str) -> i64 {
    (s.parse::<f64>().unwrap_or(0.0) * 1e7) as i64
}

/// Con CLIPPY_FRAME="cuartos,espejo,izq,arriba,der,abajo,encaje,offset_x,offset_y,escala_x,escala_y" (ej.
/// "1,1,0,0,0.5,1,0,0.25,-0.2,0.5,0.5"; encaje 0 entera, 1 llenar, 2 estirar; offset en fracciones del lienzo
/// y escala como multiplicador del tamaño base), la imagen de todas las piezas girada, espejada, recortada,
/// encajada y encuadrada así. Con 7 valores funciona como antes (offset [0,0], escala [1,1]).
fn test_frame() -> Frame {
    let Ok(v) = std::env::var("CLIPPY_FRAME") else { return Frame::default() };
    let n: Vec<f32> = v.split(',').map(|x| x.trim().parse().unwrap_or(0.0)).collect();
    let at = |i: usize, d: f32| n.get(i).copied().unwrap_or(d);
    Frame {
        turns: at(0, 0.0) as u8,
        flip: at(1, 0.0) != 0.0,
        crop: [at(2, 0.0), at(3, 0.0), at(4, 1.0), at(5, 1.0)],
        sizing: [Sizing::Whole, Sizing::Fill, Sizing::Stretch][(at(6, 0.0) as usize).min(2)],
        offset: [at(7, 0.0), at(8, 0.0)],
        scale: [at(9, 1.0), at(10, 1.0)],
    }
}

/// Con CLIPPY_RATIO="9:16", el lienzo con esa proporción.
fn test_ratio() -> Option<media::Ratio> {
    let v = std::env::var("CLIPPY_RATIO").ok()?;
    let (w, h) = v.split_once(':')?;
    Some((w.parse().ok()?, h.parse().ok()?))
}

/// Con CLIPPY_TEST_CAM="esquina,tamaño[,corrimiento[,corrida_x,corrida_y[,escala_x,escala_y[,izq,arriba,der,abajo]]]]",
/// la caja de la cámara con su encuadre y el corrimiento de sus piezas (en segundos de archivo). Lo que
/// falta o no se entiende queda neutro (esquina 2 abajo a la derecha, mediana, sin corrida, a su tamaño base,
/// entera); sin la variable, None.
fn test_cam() -> Option<(media::Overlay, i64)> {
    let cam = std::env::var("CLIPPY_TEST_CAM").ok()?;
    let n: Vec<f64> = cam.split(',').map(|x| x.trim().parse::<f64>().unwrap_or(f64::NAN)).collect();
    let at = |i: usize, d: f64| n.get(i).copied().filter(|v| v.is_finite()).unwrap_or(d);
    let pair = |a: usize, b: usize, d: [f32; 2]| match (n.get(a).copied().filter(|v| v.is_finite()), n.get(b).copied().filter(|v| v.is_finite())) {
        (Some(x), Some(y)) => [x as f32, y as f32],
        _ => d,
    };
    let mut ov = media::Overlay::new();
    ov.corner = at(0, 2.0) as u8;
    ov.size = at(1, 0.2) as f32;
    let off = at(2, 0.0);
    ov.offset = pair(3, 4, ov.offset);
    ov.scale = pair(5, 6, ov.scale);
    if (7..11).all(|i| n.get(i).copied().filter(|v| v.is_finite()).is_some()) {
        ov.crop = [n[7] as f32, n[8] as f32, n[9] as f32, n[10] as f32];
    }
    Some((ov, (off * 1e7) as i64))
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
            let (ov, _) = test_cam().unwrap_or((media::Overlay::new(), 0));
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

/// El lienzo de la vista previa de `CLIPPY_TEST_TIMELINE`... no: de un clip, con un mouse y un teclado de mentira.
struct SimCanvas {
    ctx: egui::Context,
    app: EditorApp,
    time: f64,
    mods: egui::Modifiers,
    at: Pos2,
}

impl SimCanvas {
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
            app.tick();
            app.update_texture();
            egui::CentralPanel::default()
                .frame(egui::Frame::none().fill(crate::ui_kit::theme::BG).inner_margin(egui::Margin::same(18.0)))
                .show(ctx, |ui| app.preview(ui));
        });
    }

    fn move_to(&mut self, p: Pos2) {
        self.at = p;
        self.frame(vec![egui::Event::PointerMoved(p)]);
    }

    fn button(&mut self, pressed: bool) {
        let e = egui::Event::PointerButton { pos: self.at, button: egui::PointerButton::Primary, pressed, modifiers: self.mods };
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

    /// Agarra en `from`, arrastra `delta` en pasos y suelta.
    fn drag(&mut self, from: Pos2, delta: egui::Vec2, steps: u32) {
        self.move_to(from);
        self.button(true);
        for k in 1..=steps {
            self.move_to(from + delta * (k as f32 / steps as f32));
        }
        self.button(false);
        self.frame(Vec::new());
        self.frame(Vec::new());
    }
}

/// Dónde quedó el lienzo en el último cuadro.
fn canvas_layout(sim: &SimCanvas) -> TestCanvasLayout {
    sim.ctx.data(|d| d.get_temp(egui::Id::new("test_canvas_layout"))).expect("sin lienzo anotado")
}

/// `--test-canvas <archivo>`: mover, escalar y recortar el clip en el lienzo de la vista previa, sin ventana,
/// con el mouse y el teclado de mentira. Sale con 1 si algo falla.
fn test_canvas(clip: &Path) -> i32 {
    use super::media::{SCALE_MAX, SCALE_MIN};
    if !clip.exists() {
        println!("ERROR no se encuentra {clip:?}");
        return 1;
    }
    let ctx = egui::Context::default();
    crate::ui_kit::theme::setup_style(&ctx);
    let mut app = EditorApp::new(ctx.clone(), None);
    app.add_to_timeline(clip);
    let mut sim = SimCanvas { ctx, app, time: 0.0, mods: egui::Modifiers::NONE, at: Pos2::ZERO };
    // El imán no depende de la configuración de quien corre la prueba: apagado para los casos de siempre.
    sim.app.prefs.magnet = false;
    let mut failed = 0;
    let mut check = |what: &str, ok: bool| {
        println!("{} {what}", if ok { "OK   " } else { "FALLA" });
        failed += !ok as i32;
    };
    let id = sim.app.selected.iter().copied().next().expect("sin pieza elegida");
    // Esperar a que el decodificador publique la textura (hasta 5 s).
    let mut ready = false;
    for _ in 0..500 {
        sim.frame(Vec::new());
        if sim.app.layers.iter().any(|l| l.tex.size()[0] > 0) {
            ready = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    check("el clip se ve en el lienzo", ready);
    sim.frame(Vec::new());
    sim.frame(Vec::new());
    check("y su capa quedó anotada con su rectángulo", !canvas_layout(&sim).layers.is_empty());
    let base_undo = sim.app.undo.len();
    let playing0 = sim.app.playing;
    let l = canvas_layout(&sim);
    let tex = sim.app.layers.iter().find(|l| l.piece() == id).map(|l| l.tex.size_vec2()).expect("sin textura");
    let frame_of = |sim: &SimCanvas, id: u64| sim.app.frame_of(id);
    let bounds_of = |sim: &SimCanvas, id: u64, l: &TestCanvasLayout| {
        let f = frame_of(sim, id).unwrap_or_default();
        f.bounds((tex.x, tex.y), (l.cw, l.ch)).unwrap_or_default()
    };
    let (clip_pt, empty_pt) = (l.canvas.center(), Pos2::new((l.area.left() + l.canvas.left()) / 2.0, l.canvas.center().y));

    // 1) Clic en vacío: reproduce y no cambia la selección; otro clic pausa.
    let sel0 = sim.app.selected.contains(&id);
    sim.move_to(empty_pt);
    sim.button(true);
    sim.button(false);
    sim.frame(Vec::new());
    check("clic en vacío reproduce", sim.app.playing != playing0 && sim.app.selected.contains(&id) == sel0);
    sim.button(true);
    sim.button(false);
    sim.frame(Vec::new());
    check("otro clic en vacío pausa", sim.app.playing == playing0);

    // 2) Clic en el clip: lo elige, no toca el cuadro ni el deshacer ni la reproducción.
    sim.app.selected.clear();
    sim.frame(Vec::new());
    sim.move_to(clip_pt);
    sim.button(true);
    sim.frame(Vec::new());
    let chosen_now = sim.app.selected.contains(&id);
    sim.button(false);
    sim.frame(Vec::new());
    sim.frame(Vec::new());
    check(
        "clic en el clip lo elige y nada más",
        chosen_now
            && sim.app.selected.contains(&id)
            && sim.app.playing == playing0
            && frame_of(&sim, id) == Some(Frame::default())
            && sim.app.undo.len() == base_undo
            && sim.app.frame_drag.is_none(),
    );
    // Un micro-movimiento de 2 puntos (menos que el umbral) tampoco cambia nada.
    sim.move_to(clip_pt);
    sim.button(true);
    sim.move_to(clip_pt + egui::vec2(2.0, 0.0));
    sim.button(false);
    sim.frame(Vec::new());
    sim.frame(Vec::new());
    check(
        "un micro-movimiento de 2 puntos no es arrastre",
        frame_of(&sim, id) == Some(Frame::default()) && sim.app.undo.len() == base_undo && sim.app.playing == playing0 && sim.app.frame_drag.is_none(),
    );

    // 3) Ctrl+Z mientras se arrastra no deshace: el atajo queda bloqueado; al soltar queda un paso.
    sim.move_to(clip_pt);
    sim.button(true);
    for k in 1..=12 {
        sim.move_to(clip_pt + egui::vec2(40.0 * k as f32 / 12.0, 0.0));
    }
    sim.frame(Vec::new());
    let active_ok = sim.app.frame_drag.as_ref().is_some_and(|d| d.active);
    let changed_ok = frame_of(&sim, id) != Some(Frame::default());
    sim.key("ctrl+z");
    let guarded = sim.app.undo.len() == base_undo && frame_of(&sim, id) != Some(Frame::default());
    sim.button(false);
    sim.frame(Vec::new());
    sim.frame(Vec::new());
    check(
        "ctrl+z durante el arrastre no deshace",
        active_ok && changed_ok && guarded && sim.app.undo.len() == base_undo + 1 && sim.app.frame_drag.is_none(),
    );
    sim.key("ctrl+z");
    check("y después deshace todo", frame_of(&sim, id) == Some(Frame::default()) && sim.app.undo.len() == base_undo);

    // 4) Mover: el offset va en fracciones del lienzo (40 y -20 puntos de pantalla), la escala no cambia.
    sim.drag(clip_pt, egui::vec2(40.0, -20.0), 12);
    let f = frame_of(&sim, id).unwrap_or_default();
    let near = |a: f32, b: f32| (a - b).abs() < 1e-3;
    let ok = near(f.offset[0], 40.0 / (l.scale * l.cw)) && near(f.offset[1], -20.0 / (l.scale * l.ch)) && f.scale == [1.0, 1.0];
    let ok = ok && sim.app.selected.contains(&id) && sim.app.undo.len() == base_undo + 1 && sim.app.frame_drag.is_none();
    check("arrastrar el cuerpo mueve el encuadre", ok);
    sim.key("ctrl+z");
    check("y deshacer lo devuelve al centro", frame_of(&sim, id) == Some(Frame::default()) && sim.app.undo.len() == base_undo);

    // 5) El clamp: por lejos que se arrastre queda una franja visible de KEEP_VISIBLE (o menos si el clip es chico).
    let keep = |full_w: f32, full_h: f32, k: f32, axis: usize| {
        let (full, side) = if axis == 0 { (full_w, l.cw) } else { (full_h, l.ch) };
        full.min(KEEP_VISIBLE / k).min(side / 2.0)
    };
    let mut clamp_ok = true;
    for (delta, axis) in [((-5000.0, 0.0), 0usize), ((5000.0, 0.0), 0), ((0.0, -5000.0), 1), ((0.0, 5000.0), 1)] {
        sim.drag(clip_pt, egui::vec2(delta.0, delta.1), 6);
        let b = bounds_of(&sim, id, &l);
        let full_w = b[2] - b[0];
        let full_h = b[3] - b[1];
        let k = keep(full_w, full_h, l.scale, axis);
        let vis = if axis == 0 { b[2].min(l.cw) - b[0].max(0.0) } else { b[3].min(l.ch) - b[1].max(0.0) };
        clamp_ok &= vis + 0.01 >= k;
        sim.key("ctrl+z");
    }
    check("por lejos que se corra queda una franja visible", clamp_ok);

    // 6) Esc cancela sin dejar paso; Enter confirma con un solo paso.
    sim.move_to(clip_pt);
    sim.button(true);
    for k in 1..=12 {
        sim.move_to(clip_pt + egui::vec2(60.0 * k as f32 / 12.0, 0.0));
    }
    sim.frame(Vec::new());
    let was_active = sim.app.frame_drag.as_ref().is_some_and(|d| d.active) && frame_of(&sim, id) != Some(Frame::default());
    sim.key("escape");
    sim.button(false);
    sim.frame(Vec::new());
    sim.frame(Vec::new());
    check(
        "Esc cancela el arrastre",
        was_active && frame_of(&sim, id) == Some(Frame::default()) && sim.app.frame_drag.is_none() && sim.app.undo.len() == base_undo && sim.app.playing == playing0,
    );
    // Enter con el mouse aún apretado: confirma con un solo paso y el soltar no agrega otro ni reproduce.
    sim.move_to(clip_pt);
    sim.button(true);
    for k in 1..=12 {
        sim.move_to(clip_pt + egui::vec2(60.0 * k as f32 / 12.0, 0.0));
    }
    sim.frame(Vec::new());
    let holding = sim.app.frame_drag.as_ref().is_some_and(|d| d.active) && frame_of(&sim, id) != Some(Frame::default()) && sim.app.undo.len() == base_undo;
    sim.key("enter");
    let f = frame_of(&sim, id).unwrap_or_default();
    let confirmed = sim.app.undo.len() == base_undo + 1 && sim.app.frame_drag.is_none() && near(f.offset[0], 60.0 / (l.scale * l.cw));
    sim.button(false);
    sim.frame(Vec::new());
    sim.frame(Vec::new());
    check(
        "Enter confirma el arrastre",
        holding && confirmed && sim.app.undo.len() == base_undo + 1 && sim.app.playing == playing0,
    );
    sim.key("ctrl+z");
    check(
        "y deshacer lo borra sin pasos de más",
        frame_of(&sim, id) == Some(Frame::default()) && sim.app.undo.len() == base_undo,
    );

    // FASE 4
    // A) Las 8 agarraderas del clip llenando el lienzo; el borde derecho crece hacia la derecha anclando el izquierdo.
    let handle_at = |l: &TestCanvasLayout, e: [bool; 4]| l.handles.iter().find(|(_, he)| *he == e).map(|(p, _)| *p);
    check("el clip llenando el lienzo tiene sus 8 agarraderas", l.handles.len() == 8);
    let h = handle_at(&l, [false, false, true, false]).expect("sin agarradera derecha");
    sim.drag(h, egui::vec2(40.0, 0.0), 12);
    let f = frame_of(&sim, id).unwrap_or_default();
    let b = bounds_of(&sim, id, &l);
    let ok = near(f.scale[0], 1.0 + 40.0 / (l.scale * l.cw)) && f.scale[1] == 1.0 && near(b[0], 0.0) && near(b[2], l.cw + 40.0 / l.scale) && near(f.offset[0], 40.0 / (l.scale * l.cw) / 2.0) && f.offset[1] == 0.0 && sim.app.undo.len() == base_undo + 1;
    check("el borde derecho agranda anclando el izquierdo", ok);
    sim.key("ctrl+z");
    sim.frame(Vec::new());
    sim.frame(Vec::new());
    let l = canvas_layout(&sim);
    // B) La esquina de arriba a la izquierda crece en los dos ejes anclando la de abajo a la derecha.
    if let Some(h) = handle_at(&l, [true, true, false, false]) {
        sim.drag(h, egui::vec2(-30.0, -18.0), 12);
        let f = frame_of(&sim, id).unwrap_or_default();
        let b = bounds_of(&sim, id, &l);
        let ok = near(f.scale[0], 1.0 + 30.0 / (l.scale * l.cw)) && near(f.scale[1], 1.0 + 18.0 / (l.scale * l.ch)) && near(b[2], l.cw) && near(b[3], l.ch) && f.offset[1] < 0.0 && sim.app.undo.len() == base_undo + 1;
        check("la esquina agranda los dos ejes anclando la opuesta", ok);
        sim.key("ctrl+z");
    } else {
        check("la esquina agranda los dos ejes anclando la opuesta", false);
    }
    sim.frame(Vec::new());
    sim.frame(Vec::new());
    let l = canvas_layout(&sim);

    // C) El clamp de escala en los bordes.
    let mut clamp_ok = true;
    {
        let mut edge = |sim: &mut SimCanvas, e: [bool; 4], delta: egui::Vec2, want: (f32, f32), anchor: (usize, f32)| {
            let Some(h) = handle_at(&canvas_layout(sim), e) else {
                clamp_ok = false;
                return;
            };
            sim.drag(h, delta, 6);
            let f = frame_of(sim, id).unwrap_or_default();
            let b = bounds_of(sim, id, &canvas_layout(sim));
            let ok = (f.scale[0] - want.0).abs() < 1e-5 || (f.scale[1] - want.1).abs() < 1e-5;
            let ok = ok && (b[anchor.0] - anchor.1).abs() < 0.05;
            if !ok {
                println!("      borde {e:?} {delta:?}: scale {:?} bounds {b:?}", f.scale);
            }
            clamp_ok &= ok;
            sim.key("ctrl+z");
            sim.frame(Vec::new());
            sim.frame(Vec::new());
        };
        edge(&mut sim, [false, false, true, false], egui::vec2(6000.0, 0.0), (SCALE_MAX, 0.0), (0, 0.0));
        edge(&mut sim, [true, false, false, false], egui::vec2(2000.0, 0.0), (SCALE_MIN, 0.0), (2, l.cw));
        edge(&mut sim, [false, false, true, false], egui::vec2(-2000.0, 0.0), (SCALE_MIN, 0.0), (0, 0.0));
        edge(&mut sim, [true, false, false, false], egui::vec2(-6000.0, 0.0), (SCALE_MAX, 0.0), (2, l.cw));
        edge(&mut sim, [false, false, false, true], egui::vec2(0.0, 6000.0), (0.0, SCALE_MAX), (1, 0.0));
        // Encoger desde arriba con el borde inferior anclado en el del lienzo: el mínimo pasa a ser la franja
        // visible (KEEP_VISIBLE), no SCALE_MIN.
        edge(
            &mut sim,
            [false, true, false, false],
            egui::vec2(0.0, 2000.0),
            (0.0, (KEEP_VISIBLE / l.scale) / l.ch),
            (3, l.ch),
        );
    }
    check("la escala se clampea en los bordes", clamp_ok);
    sim.frame(Vec::new());
    sim.frame(Vec::new());

    // D) Un clip al doble: sin agarraderas (todo borde queda afuera) y arrastrando el cuerpo no cambia la escala;
    // con una parte afuera, solo el borde que queda adentro es agarrable.
    sim.app.set_frame(id, Frame { scale: [2.0, 2.0], ..Frame::default() });
    sim.frame(Vec::new());
    sim.frame(Vec::new());
    let l = canvas_layout(&sim);
    let f = frame_of(&sim, id).unwrap_or_default();
    let p = f.place((tex.x, tex.y), (l.cw, l.ch)).unwrap_or(Placed { dst: [0.0; 4], uv: [[0.0; 2]; 4] });
    let near_uv = |a: [[f32; 2]; 4], b: [[f32; 2]; 4]| (0..4).all(|i| near(a[i][0], b[i][0]) && near(a[i][1], b[i][1]));
    let ok = p.dst == [0.0, 0.0, l.cw, l.ch]
        && near_uv(p.uv, [[0.25, 0.25], [0.75, 0.25], [0.75, 0.75], [0.25, 0.75]])
        && l.handles.is_empty();
    check("al doble llena el lienzo con uv del centro y sin agarraderas", ok);
    sim.drag(clip_pt, egui::vec2(10.0, 0.0), 6);
    let f = frame_of(&sim, id).unwrap_or_default();
    check(
        "arrastrar el cuerpo al doble conserva la escala",
        near(f.offset[0], 10.0 / (l.scale * l.cw)) && f.scale == [2.0, 2.0] && sim.app.undo.len() == base_undo + 1,
    );
    sim.key("ctrl+z");
    sim.app.set_frame(id, Frame { offset: [0.75, 0.0], scale: [2.0, 2.0], ..Frame::default() });
    sim.frame(Vec::new());
    sim.frame(Vec::new());
    let l = canvas_layout(&sim);
    // El borde izquierdo del recuadro (a 480 px del lienzo) es la única agarradera que quedó adentro.
    let b_full = frame_of(&sim, id).unwrap_or_default().bounds((tex.x, tex.y), (l.cw, l.ch)).unwrap_or_default();
    let want = Pos2::new(l.canvas.min.x + b_full[0] * l.scale, l.canvas.center().y);
    let only_left = l.handles.len() == 1 && l.handles[0].1 == [true, false, false, false] && (l.handles[0].0 - want).length() < 0.5;
    if only_left {
        sim.drag(l.handles[0].0, egui::vec2(20.0, 0.0), 6);
        let f = frame_of(&sim, id).unwrap_or_default();
        let b = bounds_of(&sim, id, &l);
        let ok = near(f.scale[0], 2.0 - 20.0 / (l.scale * l.cw)) && f.scale[1] == 2.0 && near(b[2], 2.25 * l.cw) && f.offset[1] == 0.0 && sim.app.undo.len() == base_undo + 1;
        check("solo el borde adentro del lienzo es agarrable", ok);
        sim.key("ctrl+z");
        sim.frame(Vec::new());
        sim.frame(Vec::new());
        // Encoger fuerte con el borde derecho anclado afuera del lienzo: queda una franja visible de KEEP_VISIBLE.
        let l2 = canvas_layout(&sim);
        if let Some(h) = handle_at(&l2, [true, false, false, false]) {
            let f0 = frame_of(&sim, id).unwrap_or_default();
            let b0 = f0.bounds((tex.x, tex.y), (l2.cw, l2.ch)).unwrap_or_default();
            let fw0 = b0[2] - b0[0];
            let kx = fw0.min(KEEP_VISIBLE / l2.scale).min(l2.cw / 2.0);
            sim.drag(h, egui::vec2(600.0, 0.0), 6);
            let b = bounds_of(&sim, id, &l2);
            let vis = b[2].min(l2.cw) - b[0].max(0.0);
            if vis + 0.05 < kx {
                println!("      encoger fuerte: bounds {b:?}, visible {vis}, mínimo {kx}");
            }
            check("encoger con el ancla afuera deja una franja visible", vis + 0.05 >= kx);
            sim.key("ctrl+z");
            sim.frame(Vec::new());
            sim.frame(Vec::new());
        } else {
            check("encoger con el ancla afuera deja una franja visible", false);
        }
    } else {
        println!("      handles: {:?}", l.handles);
        check("solo el borde adentro del lienzo es agarrable", false);
    }
    sim.app.set_frame(id, Frame::default());
    sim.frame(Vec::new());

    // E) Recortar convive con el encuadre: se aplica o se cancela sin tocar offset ni escala.
    sim.app.set_frame(id, Frame { offset: [0.1, -0.05], scale: [1.2, 0.8], ..Frame::default() });
    sim.frame(Vec::new());
    sim.frame(Vec::new());
    let before = frame_of(&sim, id).unwrap_or_default();
    // Con el mouse apretado sobre el clip (arrastre pendiente), entrar al recorte limpia el arrastre.
    sim.move_to(clip_pt);
    sim.button(true);
    sim.app.start_crop();
    sim.frame(Vec::new());
    check(
        "entrar al recorte limpia el arrastre pendiente",
        sim.app.frame_drag.is_none() && sim.app.crop.is_some(),
    );
    sim.button(false);
    sim.frame(Vec::new());
    let mut crop_ready = false;
    for _ in 0..20 {
        sim.frame(Vec::new());
        if canvas_layout(&sim).crop_img.is_some() && canvas_layout(&sim).crop_shown.is_some() {
            crop_ready = true;
            break;
        }
    }
    check("el recorte muestra su recuadro", crop_ready);
    let cl = canvas_layout(&sim);
    if let Some(shown) = cl.crop_shown {
        sim.drag(shown.left_top(), egui::vec2(40.0, 25.0), 6);
        sim.key("enter");
        sim.frame(Vec::new());
        sim.frame(Vec::new());
        let f = frame_of(&sim, id).unwrap_or_default();
        check(
            "el recorte aplica y conserva el encuadre",
            sim.app.crop.is_none() && f.crop != [0.0, 0.0, 1.0, 1.0] && f.offset == before.offset && f.scale == before.scale && sim.app.undo.len() == base_undo + 1,
        );
        sim.key("ctrl+z");
        sim.frame(Vec::new());
    } else {
        check("el recorte muestra su recuadro", false);
    }
    let before2 = frame_of(&sim, id).unwrap_or_default();
    let undo2 = sim.app.undo.len();
    sim.app.start_crop();
    let mut crop_ready = false;
    for _ in 0..20 {
        sim.frame(Vec::new());
        if canvas_layout(&sim).crop_shown.is_some() {
            crop_ready = true;
            break;
        }
    }
    if crop_ready {
        let cl = canvas_layout(&sim);
        let shown = cl.crop_shown.expect("sin recuadro");
        sim.drag(shown.left_top(), egui::vec2(30.0, 20.0), 6);
        sim.key("escape");
        sim.frame(Vec::new());
        sim.frame(Vec::new());
        let f = frame_of(&sim, id).unwrap_or_default();
        check(
            "cancelar el recorte no cambia nada",
            sim.app.crop.is_none() && f == before2 && sim.app.undo.len() == undo2,
        );
    } else {
        check("cancelar el recorte no cambia nada", false);
    }

    // La cámara en el lienzo: se elige, se mueve, se escala y se recorta como una pieza, con su caja.
    sim.app.cam_enable();
    sim.app.prefs.magnet = false;
    let mut cam_ready = false;
    for _ in 0..500 {
        sim.frame(Vec::new());
        if sim.app.cam_layer.is_some() && canvas_layout(&sim).cam.is_some() {
            cam_ready = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    check("la cámara se ve en su caja", cam_ready);
    let cam_base = sim.app.undo.len();
    let Some(cam_id) = sim.app.cam_piece_at(sim.app.pos()) else { println!("ERROR sin pieza de cámara"); return 1 };
    let near = |a: f32, b: f32| (a - b).abs() < 1e-3;
    let near2 = |a: [f32; 2], b: [f32; 2]| near(a[0], b[0]) && near(a[1], b[1]);
    let l = canvas_layout(&sim);
    let cam_pt = l.cam.expect("sin caja de cámara").center();

    // 1) Un clic sobre la caja la elige (la pieza de cámara) y nada más.
    sim.app.selected.clear();
    sim.frame(Vec::new());
    sim.move_to(cam_pt);
    sim.button(true);
    sim.frame(Vec::new());
    let picked = sim.app.selected.len() == 1 && sim.app.selected.contains(&cam_id);
    sim.button(false);
    sim.frame(Vec::new());
    sim.frame(Vec::new());
    let l = canvas_layout(&sim);
    check(
        "clic en la caja de la cámara la elige y nada más",
        picked && sim.app.selected.contains(&cam_id) && sim.app.playing == playing0 && sim.app.undo.len() == cam_base && l.cam_handles.len() == 8 && sim.app.frame_drag.is_none(),
    );

    // 2) Moverla (sin imán): la corrida es respecto de su caja base.
    sim.drag(cam_pt, egui::vec2(-40.0, -20.0), 12);
    let Some(ov) = sim.app.cam.clone() else { println!("ERROR sin cámara"); return 1 };
    let ok = near2(ov.offset, [-40.0 / (l.scale * l.cw), -20.0 / (l.scale * l.ch)]) && ov.scale == [1.0, 1.0] && ov.crop == [0.0, 0.0, 1.0, 1.0] && sim.app.undo.len() == cam_base + 1 && sim.app.frame_drag.is_none();
    check("arrastrar la caja la corre", ok);
    sim.key("ctrl+z");
    check("y deshacer la vuelve a su caja base", sim.app.cam.as_ref().is_some_and(|o| *o == media::Overlay::new()) && sim.app.undo.len() == cam_base);

    // 3) El borde derecho la agranda anclando el izquierdo; la escala se clampea.
    let l = canvas_layout(&sim);
    let h = l.cam_handles.iter().find(|(_, e)| *e == [false, false, true, false]).map(|(p, _)| *p);
    if let Some(h) = h {
        let lado = media::Overlay::new().place((l.cw, l.ch));
        let lado = lado[2] - lado[0];
        sim.drag(h, egui::vec2(40.0, 0.0), 12);
        let Some(ov) = sim.app.cam.clone() else { return 1 };
        let ok = near(ov.scale[0], 1.0 + 40.0 / (l.scale * lado)) && ov.scale[1] == 1.0 && near(ov.offset[0], 40.0 / (l.scale * l.cw) / 2.0) && near(ov.offset[1], 0.0) && sim.app.undo.len() == cam_base + 1;
        check("el borde derecho de la cámara agranda", ok);
        sim.key("ctrl+z");
        sim.frame(Vec::new());
        sim.frame(Vec::new());
        let l = canvas_layout(&sim);
        let h = l.cam_handles.iter().find(|(_, e)| *e == [false, false, true, false]).map(|(p, _)| *p);
        if let Some(h) = h {
            sim.drag(h, egui::vec2(6000.0, 0.0), 6);
            let ok = sim.app.cam.as_ref().is_some_and(|o| (o.scale[0] - SCALE_MAX).abs() < 1e-5);
            check("la escala de la cámara se clampea", ok);
            sim.key("ctrl+z");
            sim.frame(Vec::new());
            sim.frame(Vec::new());
        } else {
            check("la escala de la cámara se clampea", false);
        }
    } else {
        check("el borde derecho de la cámara agranda", false);
        check("la escala de la cámara se clampea", false);
    }
    sim.app.set_cam_raw(media::Overlay::new());
    sim.frame(Vec::new());

    // 4) El imán pega el borde derecho del clip al del lienzo (con margen de 3 px de pantalla). El clip va
    // corrido y a otra escala para que solo el borde derecho quede cerca de una línea.
    sim.app.prefs.magnet = true;
    sim.app.set_frame(id, Frame { offset: [0.25, 0.0], scale: [0.6, 0.5], ..Frame::default() });
    sim.frame(Vec::new());
    sim.frame(Vec::new());
    let l = canvas_layout(&sim);
    sim.app.select_only(id);
    let clip_pt = l.layers.iter().find(|(p, _, _)| *p == id).map(|(_, _, v)| v.center()).expect("sin capa");
    let b0 = frame_of(&sim, id).unwrap_or_default().bounds((tex.x, tex.y), (l.cw, l.ch)).unwrap_or_default();
    let (w0, _) = (b0[2] - b0[0], b0[3] - b0[1]);
    let want_x = (l.cw - w0 / 2.0 - l.cw / 2.0) / l.cw;
    let delta = egui::vec2((l.cw - 3.0 - b0[2]) * l.scale, 0.0);
    sim.move_to(clip_pt);
    sim.button(true);
    for k in 1..=12 {
        sim.move_to(clip_pt + delta * (k as f32 / 12.0));
    }
    sim.frame(Vec::new());
    let f = frame_of(&sim, id).unwrap_or_default();
    let cl = canvas_layout(&sim);
    let ok = near(f.offset[0], want_x) && f.offset[1] == 0.0 && f.scale == [0.6, 0.5] && cl.snap.v.is_some_and(|v| near(v, l.cw)) && cl.snap.h.is_none();
    check("el imán pega el borde al del lienzo", ok);
    sim.button(false);
    sim.frame(Vec::new());
    sim.frame(Vec::new());
    check(
        "y al soltar queda un paso y sin guías",
        sim.app.undo.len() == cam_base + 1 && canvas_layout(&sim).snap == SnapGuides::default() && sim.app.frame_drag.is_none(),
    );
    sim.key("ctrl+z");
    sim.frame(Vec::new());
    sim.frame(Vec::new());

    // 5) Con Alt apretado, no se pega.
    sim.app.prefs.magnet = true;
    sim.app.set_frame(id, Frame { offset: [0.25, 0.0], scale: [0.6, 0.5], ..Frame::default() });
    sim.frame(Vec::new());
    sim.frame(Vec::new());
    let l = canvas_layout(&sim);
    sim.app.select_only(id);
    let clip_pt = l.layers.iter().find(|(p, _, _)| *p == id).map(|(_, _, v)| v.center()).expect("sin capa");
    sim.mods = egui::Modifiers::ALT;
    sim.move_to(clip_pt);
    sim.button(true);
    for k in 1..=12 {
        sim.move_to(clip_pt + delta * (k as f32 / 12.0));
    }
    sim.frame(Vec::new());
    let f = frame_of(&sim, id).unwrap_or_default();
    let cl = canvas_layout(&sim);
    let ok = near(f.offset[0], want_x - 3.0 / l.cw) && cl.snap.v.is_none() && cl.snap.h.is_none();
    check("con Alt no se pega", ok);
    sim.button(false);
    sim.mods = egui::Modifiers::NONE;
    sim.frame(Vec::new());
    sim.frame(Vec::new());
    sim.key("ctrl+z");
    sim.frame(Vec::new());
    sim.frame(Vec::new());

    // 6) Fuera del umbral del imán, no se pega.
    sim.app.prefs.magnet = true;
    sim.app.set_frame(id, Frame { offset: [0.4, 0.0], scale: [0.6, 0.5], ..Frame::default() });
    sim.frame(Vec::new());
    sim.frame(Vec::new());
    let l = canvas_layout(&sim);
    sim.app.select_only(id);
    let clip_pt = l.layers.iter().find(|(p, _, _)| *p == id).map(|(_, _, v)| v.center()).expect("sin capa");
    sim.drag(clip_pt, egui::vec2(12.0, 0.0), 6);
    let f = frame_of(&sim, id).unwrap_or_default();
    check(
        "lejos de una línea no se pega",
        near(f.offset[0], 0.4 + 12.0 / (l.scale * l.cw)) && canvas_layout(&sim).snap == SnapGuides::default(),
    );
    sim.key("ctrl+z");
    sim.frame(Vec::new());
    sim.frame(Vec::new());

    // 7) El imán en un borde que se arrastra: la escala queda en la del lienzo pegada.
    sim.app.prefs.magnet = true;
    sim.app.set_frame(id, Frame { scale: [0.5, 0.5], ..Frame::default() });
    sim.frame(Vec::new());
    sim.frame(Vec::new());
    let l = canvas_layout(&sim);
    sim.app.select_only(id);
    let h = l.handles.iter().find(|(_, e)| *e == [false, false, true, false]).map(|(p, _)| *p);
    if let Some(h) = h {
        let delta = egui::vec2((l.cw / 4.0) * l.scale - 3.0, 0.0);
        sim.move_to(h);
        sim.button(true);
        for k in 1..=12 {
            sim.move_to(h + delta * (k as f32 / 12.0));
        }
        sim.frame(Vec::new());
        let f = frame_of(&sim, id).unwrap_or_default();
        let cl = canvas_layout(&sim);
        let ok = near(f.scale[0], 0.75) && f.scale[1] == 0.5 && near(f.offset[0], 0.125) && f.offset[1] == 0.0 && cl.snap.v.is_some_and(|v| near(v, l.cw));
        check("el imán pega el borde que se arrastra", ok);
        sim.button(false);
        sim.frame(Vec::new());
        sim.frame(Vec::new());
        check("y al soltar queda un paso", sim.app.undo.len() == cam_base + 1);
        sim.key("ctrl+z");
        sim.frame(Vec::new());
        sim.frame(Vec::new());
    } else {
        check("el imán pega el borde que se arrastra", false);
        sim.app.set_frame(id, Frame::default());
        sim.frame(Vec::new());
    }

    // 7b) El imán pega a la capa de abajo (no solo al lienzo): una pieza en otra pista de video, encima,
    // y la de abajo con su recuadro propio; al soltar queda pegado donde se vio.
    sim.app.prefs.magnet = true;
    sim.app.add_track(TrackKind::Video);
    let vt2 = sim.app.tracks.iter().position(|t| t.kind == TrackKind::Video && t.role == TrackRole::Normal && t.clips.is_empty()).unwrap();
    sim.app.next_id += 1;
    let nueva = Piece {
        id: sim.app.next_id,
        path: clip.to_path_buf(),
        start: 0,
        len: sim.app.total().max(1),
        src_in: 0,
        speed: 1.0,
        gain: 1.0,
        muted: false,
        link: 0,
        fade_in: 10_000_000,
        fade_out: 0,
        curves: (Curve::Linear, Curve::Linear),
        frame: Frame { scale: [0.4, 0.4], ..Frame::default() },
    };
    sim.app.tracks[vt2].clips.push(nueva);
    // Para que las dos capas entren en la vista previa (media::layers corta en la primera opaca), la de
    // arriba nace con un fundido de entrada y el cursor va por el medio del fundido.
    sim.app.seek(secs("0.5"));
    let mut arriba_ready = false;
    for _ in 0..500 {
        sim.frame(Vec::new());
        if canvas_layout(&sim).layers.len() == 2 {
            arriba_ready = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    check("la segunda pista se ve en el lienzo", arriba_ready);
    let arriba = sim.app.next_id;
    // La de abajo con su recuadro propio (distinto del lienzo) para que el imán tenga a dónde pegar.
    sim.app.set_frame(id, Frame { scale: [0.4, 0.4], ..Frame::default() });
    sim.frame(Vec::new());
    sim.frame(Vec::new());
    let l = canvas_layout(&sim);
    // La capa de abajo (la de la pista vieja) queda en [576,324,1344,756] px del lienzo.
    let ab = |r: Rect| [(r.left() - l.canvas.min.x) / l.scale, (r.top() - l.canvas.min.y) / l.scale, (r.right() - l.canvas.min.x) / l.scale, (r.bottom() - l.canvas.min.y) / l.scale];
    let abajo = l.layers.iter().find(|(p, _, _)| *p == id).map(|(_, f, _)| ab(*f)).expect("sin capa de abajo");
    let borde = abajo[2];
    let ok_abajo = near(abajo[0], l.cw * 0.3) && near(borde, l.cw * 0.7) && l.layers.len() == 2;
    sim.app.select_only(arriba);
    sim.app.set_frame(arriba, Frame { offset: [0.25, 0.0], scale: [0.6, 0.5], ..Frame::default() });
    sim.frame(Vec::new());
    sim.frame(Vec::new());
    let l = canvas_layout(&sim);
    let undo_antes = sim.app.undo.len();
    let clip_pt = l.layers.iter().find(|(p, _, _)| *p == arriba).map(|(_, _, v)| v.center()).expect("sin capa de arriba");
    let b0 = frame_of(&sim, arriba).unwrap_or_default().bounds((tex.x, tex.y), (l.cw, l.ch)).unwrap_or_default();
    let delta = egui::vec2((borde - 3.0 - b0[2]) * l.scale, 0.0);
    sim.move_to(clip_pt);
    sim.button(true);
    for k in 1..=12 {
        sim.move_to(clip_pt + delta * (k as f32 / 12.0));
    }
    sim.frame(Vec::new());
    let f = frame_of(&sim, arriba).unwrap_or_default();
    let pegado = near(f.offset[0], (borde - (b0[2] - b0[0]) / 2.0 - l.cw / 2.0) / l.cw) && canvas_layout(&sim).snap.v.is_some_and(|v| near(v, borde));
    sim.button(false);
    sim.frame(Vec::new());
    sim.frame(Vec::new());
    let f = frame_of(&sim, arriba).unwrap_or_default();
    check(
        "el imán pega a la capa de abajo, también al soltar",
        ok_abajo && pegado && near(f.offset[0], (borde - (b0[2] - b0[0]) / 2.0 - l.cw / 2.0) / l.cw) && sim.app.undo.len() == undo_antes + 1,
    );
    sim.key("ctrl+z");
    sim.frame(Vec::new());
    sim.frame(Vec::new());
    sim.app.set_frame(id, Frame::default());
    sim.frame(Vec::new());
    sim.frame(Vec::new());

    // 8) La cámara también se pega: al centro del lienzo.
    sim.app.prefs.magnet = true;
    sim.app.set_cam_raw(media::Overlay::new());
    sim.app.select_only(cam_id);
    sim.frame(Vec::new());
    sim.frame(Vec::new());
    let l = canvas_layout(&sim);
    let c0 = media::Overlay::new().place((l.cw, l.ch));
    let undo_antes_cam = sim.app.undo.len();
    let c0 = Pos2::new((c0[0] + c0[2]) / 2.0, (c0[1] + c0[3]) / 2.0);
    let cam_pt = l.cam.expect("sin caja de cámara").center();
    let delta = egui::vec2((l.cw / 2.0 + 4.0 / l.scale - c0.x) * l.scale, (l.ch / 2.0 - 3.0 / l.scale - c0.y) * l.scale);
    sim.move_to(cam_pt);
    sim.button(true);
    for k in 1..=12 {
        sim.move_to(cam_pt + delta * (k as f32 / 12.0));
    }
    sim.frame(Vec::new());
    let Some(ov) = sim.app.cam.clone() else { return 1 };
    let b = ov.bounds((l.cw, l.ch));
    let side = media::Overlay::new().place((l.cw, l.ch));
    let side = ((side[2] - side[0]) / 2.0, (side[3] - side[1]) / 2.0);
    let cl = canvas_layout(&sim);
    let ok = near(b[0], l.cw / 2.0 - side.0) && near(b[1], l.ch / 2.0 - side.1) && near(b[2], l.cw / 2.0 + side.0) && near(b[3], l.ch / 2.0 + side.1)
        && ov.is_centered((l.cw, l.ch))
        && cl.snap.v.is_some_and(|v| near(v, l.cw / 2.0))
        && cl.snap.h.is_some_and(|v| near(v, l.ch / 2.0));
    check("la cámara se pega al centro del lienzo", ok);
    sim.button(false);
    sim.frame(Vec::new());
    sim.frame(Vec::new());
    check("y al soltar queda un paso y sin guías", sim.app.undo.len() == undo_antes_cam + 1 && canvas_layout(&sim).snap == SnapGuides::default());
    sim.key("ctrl+z");
    sim.frame(Vec::new());
    sim.frame(Vec::new());

    // 9) Recortar la imagen de la cámara: aplica o se cancela sin tocar la corrida ni la escala.
    sim.app.prefs.magnet = false;
    sim.app.set_cam_raw(media::Overlay::new());
    sim.frame(Vec::new());
    sim.frame(Vec::new());
    let cam_antes = sim.app.cam.clone().unwrap_or_default();
    let undo_cam = sim.app.undo.len();
    sim.app.start_crop_cam();
    let mut crop_ready = false;
    for _ in 0..20 {
        sim.frame(Vec::new());
        let cl = canvas_layout(&sim);
        if cl.crop_cam && cl.crop_img.is_some() && cl.crop_shown.is_some() {
            crop_ready = true;
            break;
        }
    }
    check("el recorte de la cámara muestra su recuadro", crop_ready);
    if crop_ready {
        let shown = canvas_layout(&sim).crop_shown.expect("sin recuadro");
        sim.drag(shown.left_top(), egui::vec2(40.0, 25.0), 6);
        sim.key("enter");
        sim.frame(Vec::new());
        sim.frame(Vec::new());
        let Some(ov) = sim.app.cam.clone() else { return 1 };
        check(
            "el recorte de la cámara aplica",
            sim.app.crop.is_none() && ov.crop != [0.0, 0.0, 1.0, 1.0] && ov.offset == cam_antes.offset && ov.scale == cam_antes.scale && sim.app.undo.len() == undo_cam + 1,
        );
        sim.key("ctrl+z");
        sim.frame(Vec::new());
        sim.frame(Vec::new());
        let antes2 = sim.app.cam.clone().unwrap_or_default();
        let undo2 = sim.app.undo.len();
        sim.app.start_crop_cam();
        let mut crop_ready = false;
        for _ in 0..20 {
            sim.frame(Vec::new());
            if canvas_layout(&sim).crop_shown.is_some() {
                crop_ready = true;
                break;
            }
        }
        if crop_ready {
            let shown = canvas_layout(&sim).crop_shown.expect("sin recuadro");
            sim.drag(shown.left_top(), egui::vec2(30.0, 20.0), 6);
            sim.key("escape");
            sim.frame(Vec::new());
            sim.frame(Vec::new());
            check(
                "cancelar el recorte de la cámara no cambia nada",
                sim.app.crop.is_none() && sim.app.cam.as_ref() == Some(&antes2) && sim.app.undo.len() == undo2,
            );
        } else {
            check("cancelar el recorte de la cámara no cambia nada", false);
        }
    } else {
        check("el recorte de la cámara aplica", false);
        check("cancelar el recorte de la cámara no cambia nada", false);
    }

    failed.min(1)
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
        Some("--test-layout") => test_layout(),
        Some("--test-canvas") => test_canvas(Path::new(&args[1])),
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
            // Con CLIPPY_TEST_CAM="esquina,tamaño[,corrimiento[,…]]" (ver `test_cam`): la cámara visible toda
            // la línea, con una pieza por cada pieza de video (alineadas, con el corrimiento sumado al
            // arranque del archivo, como las crea el editor). El `.cam.mp4` tiene que estar junto al video
            // de cada pieza. Con partes "k1" (pista de cámara) no: esas ya dicen qué se ve y dónde, y esto
            // solo da la esquina, el tamaño y el encuadre de su caja.
            if let Some((ov, off)) = test_cam() {
                edit.cam = Some(ov);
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
    g.cam = Some(media::Overlay { corner: 2, size: 0.2, visible: vec![(0, secs("1")), (secs("2"), secs("5"))], ..media::Overlay::new() });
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

    // Posición y tamaño del encuadre (offset/escala del frame): viajan en session.json, un JSON viejo sin
    // esas claves las completa a los valores neutros, y el deshacer los trata como un solo cambio.
    let mut s = open(None);
    let Some(vt) = s.tracks.iter().position(|t| t.kind == TrackKind::Video && t.role == TrackRole::Normal && !t.clips.is_empty()) else { panic!("sin pieza de video para la prueba") };
    let id = s.tracks[vt].clips[0].id;
    s.select_only(id);
    s.edit_frame(|f| f.offset = [0.25, -0.125]);
    s.edit_frame(|f| f.scale = [1.5, 0.75]);
    s.save_session();
    let frames: Vec<(u64, [f32; 2], [f32; 2])> = s.tracks.iter().flat_map(|t| t.clips.iter()).map(|p| (p.id, p.frame.offset, p.frame.scale)).collect();
    drop(s);
    let r = open(None);
    check(
        "el encuadre viaja en session.json",
        r.tracks.iter().flat_map(|t| t.clips.iter()).all(|p| {
            frames.iter().filter(|(id2, _, _)| *id2 == p.id).all(|(_, o, sc)| (p.frame.offset[0] - o[0]).abs() < 1e-3 && (p.frame.offset[1] - o[1]).abs() < 1e-3 && (p.frame.scale[0] - sc[0]).abs() < 1e-3 && (p.frame.scale[1] - sc[1]).abs() < 1e-3)
        }),
    );
    // Como lo guardaba la versión vieja: sin "offset" ni "scale" en ningún frame. Reabrir los completa
    // a neutros sin perder piezas.
    let n3 = pieces(&r).len();
    let mut j: serde_json::Value = serde_json::from_str(&saved()).unwrap();
    fn sin_encuadre(v: &mut serde_json::Value) {
        match v {
            serde_json::Value::Object(m) => {
                m.remove("offset");
                m.remove("scale");
                for (_, x) in m.iter_mut() {
                    sin_encuadre(x);
                }
            }
            serde_json::Value::Array(a) => {
                for x in a {
                    sin_encuadre(x);
                }
            }
            _ => {}
        }
    }
    sin_encuadre(&mut j);
    std::fs::write(&file, j.to_string()).unwrap();
    drop(r);
    let r2 = open(None);
    check(
        "el JSON viejo vuelve con offset [0,0] y escala [1,1]",
        pieces(&r2).len() == n3
            && r2.tracks.iter().flat_map(|t| t.clips.iter()).all(|p| p.frame == Frame::default()),
    );
    // Deshacer con el encuadre: un edit_frame es un paso (undo lo restaura, redo lo re-aplica); los
    // escritos continuos (set_frame) no tocan deshacer hasta que record(before) anota un solo paso.
    let mut f = r2.find(id).map(|(ti, i)| r2.tracks[ti].clips[i].frame).unwrap_or_default();
    f.offset = [0.5, 0.0];
    let mut u = r2;
    u.select_only(id);
    let original = u.find(id).map(|(ti, i)| u.tracks[ti].clips[i].frame).unwrap();
    u.edit_frame(|fr| *fr = f);
    u.undo();
    let back = u.find(id).map(|(ti, i)| u.tracks[ti].clips[i].frame).unwrap();
    check("después de cambiar el encuadre, deshacer lo restaura", back == original);
    u.redo();
    let again = u.find(id).map(|(ti, i)| u.tracks[ti].clips[i].frame).unwrap();
    check("y rehícer lo re-aplica", again == f);
    let steps = u.undo.len();
    let mut f2 = f;
    f2.offset = [0.6, 0.0];
    for _ in 0..5 {
        u.set_frame(id, f2);
    }
    check("los escritos continuos no tocan deshacer", u.undo.len() == steps && u.find(id).map(|(ti, i)| u.tracks[ti].clips[i].frame).unwrap() == f2);
    let before = u.snapshot();
    let mut f3 = f2;
    f3.offset = [0.7, 0.0];
    u.set_frame(id, f3);
    u.record(before);
    check("record(before) anota un solo paso", u.undo.len() == steps + 1);
    u.undo();
    check("y deshacer lo devuelve al antes", u.find(id).map(|(ti, i)| u.tracks[ti].clips[i].frame).unwrap() == f2);
    // Resets: centrar, tamaño 1× y restablecer la imagen, cada uno un paso de deshacer.
    let mut f4 = f2;
    f4.offset = [0.3, 0.2];
    f4.scale = [2.0, 2.0];
    u.set_frame(id, f4);
    u.record(u.snapshot());
    u.edit_frame(|fr| fr.offset = [0.0, 0.0]);
    check(
        "centrar deja el offset en [0,0] y suma un paso",
        u.find(id).map(|(ti, i)| u.tracks[ti].clips[i].frame.offset) == Some([0.0, 0.0]) && u.undo.len() == steps + 2,
    );
    u.edit_frame(|fr| fr.scale = [1.0, 1.0]);
    check(
        "tamaño 1× deja la escala en [1,1] y suma un paso",
        u.find(id).map(|(ti, i)| u.tracks[ti].clips[i].frame.scale) == Some([1.0, 1.0]) && u.undo.len() == steps + 3,
    );
    u.edit_frame(|fr| *fr = Frame::default());
    check("restablecer la imagen deja el frame default", u.find(id).map(|(ti, i)| u.tracks[ti].clips[i].frame) == Some(Frame::default()));
    drop(u);
    // La pista de cámara: su frame no se toca ni por set_frame ni por edit_frame con ella elegida, ni
    // suman deshacer.
    let mut k = open(None);
    let cam_id = k.tracks.iter().filter(|t| t.role == TrackRole::Camera).flat_map(|t| t.clips.iter()).next().map(|p| p.id);
    let Some(cam_id) = cam_id else { panic!("sin pieza de cámara para la prueba") };
    let cam_before = k.find(cam_id).map(|(ti, i)| k.tracks[ti].clips[i].frame).unwrap();
    let steps = k.undo.len();
    k.set_frame(cam_id, Frame { offset: [0.25, 0.0], scale: [2.0, 2.0], ..Frame::default() });
    check(
        "set_frame no toca la pieza de cámara",
        k.find(cam_id).map(|(ti, i)| k.tracks[ti].clips[i].frame) == Some(cam_before) && k.undo.len() == steps,
    );
    k.select_only(cam_id);
    k.edit_frame(|fr| fr.offset = [0.25, 0.0]);
    check(
        "edit_frame con la cámara elegida no toca nada",
        k.find(cam_id).map(|(ti, i)| k.tracks[ti].clips[i].frame) == Some(cam_before) && k.undo.len() == steps,
    );
    drop(k);

    // El encuadre de la caja de la cámara (corrida, escala y recorte): viaja en session.json, un JSON viejo
    // sin esas claves las completa a neutros, y set_cam / los escritos continuos anotan deshacer.
    let mut s = open(None);
    s.set_cam(|o| {
        o.offset = [0.1, -0.05];
        o.scale = [1.5, 0.8];
        o.crop = [0.1, 0.1, 0.9, 0.9];
    });
    s.save_session();
    let cam1 = s.cam.clone();
    drop(s);
    let r = open(None);
    check("el encuadre de la cámara viaja en session.json", r.cam == cam1 && r.cam.is_some());
    // Como lo guardaba la versión vieja: sin offset/scale/crop SOLO en la caja de la cámara.
    let mut j: serde_json::Value = serde_json::from_str(&saved()).unwrap();
    if let Some(c) = j.get_mut("timeline").and_then(|t| t.get_mut("cam")).and_then(|c| c.as_object_mut()) {
        c.remove("offset");
        c.remove("scale");
        c.remove("crop");
    }
    std::fs::write(&file, j.to_string()).unwrap();
    drop(r);
    let mut r2 = open(None);
    check(
        "el JSON viejo de la cámara vuelve con neutros",
        r2.cam.as_ref().is_some_and(|o| o.corner == 2 && o.size == 0.2 && o.offset == [0.0, 0.0] && o.scale == [1.0, 1.0] && o.crop == [0.0, 0.0, 1.0, 1.0]),
    );
    let steps = r2.undo.len();
    r2.set_cam(|o| o.offset = [0.25, 0.0]);
    check("set_cam anota un solo paso", r2.undo.len() == steps + 1);
    r2.undo();
    check("y deshacer la caja", r2.cam.as_ref().is_some_and(|o| o.offset == [0.0, 0.0]));
    let mut ov = r2.cam.clone().unwrap_or_default();
    ov.offset = [0.5, 0.0];
    let before = r2.snapshot();
    r2.set_cam_raw(ov.clone());
    r2.record(before);
    check("los escritos continuos no tocan deshacer hasta record", r2.undo.len() == steps + 1 && r2.cam.as_ref() == Some(&ov));
    r2.undo();
    check("y deshacer la escritura continua", r2.cam.as_ref().is_some_and(|o| o.offset == [0.0, 0.0]));
    drop(r2);
    // Resincronizar re-alinea las piezas y no toca la caja de la cámara con su encuadre.
    let mut m = open(None);
    m.set_cam(|o| {
        o.offset = [0.1, 0.02];
        o.crop = [0.2, 0.2, 0.8, 0.8];
    });
    let caja = m.cam.clone();
    let _ = m.cam_resync();
    check("resincronizar conserva la caja de la cámara", m.cam == caja && m.cam.is_some());
    drop(m);

    // Un JSON roto: arranca vacío y lo anota en clippy.log.
    let _ = std::fs::write(&file, "{roto");
    let f = open(None);
    let log = std::fs::read_to_string(crate::log::app_dir().join("clippy.log")).unwrap_or_default();
    check("con el JSON roto arranca vacío", f.is_empty() && f.message.is_none());
    check("y lo anota en clippy.log", log.contains("session.json no se entiende"));
    failed.min(1)
}

/// `--test-layout`: asserts puros de la geometría de `Frame` (encaje, offset, escala, recorte y giro),
/// de serde (JSON viejo y round-trip) y de la copia sin recodificar. Sin ventana ni archivos.
fn test_layout() -> i32 {
    use super::media::{SCALE_MAX, SCALE_MIN};
    let mut failed = 0;
    let mut check = |what: &str, ok: bool| {
        println!("{} {what}", if ok { "OK   " } else { "FALLA" });
        failed += !ok as i32;
    };
    let near = |a: f32, b: f32| (a - b).abs() < 1e-3;
    let near2 = |a: [f32; 2], b: [f32; 2]| near(a[0], b[0]) && near(a[1], b[1]);
    let near4 = |a: [f32; 4], b: [f32; 4]| a.iter().zip(b.iter()).all(|(x, y)| near(*x, *y));
    let near_uv = |a: [[f32; 2]; 4], b: [[f32; 2]; 4]| (0..4).all(|i| near2(a[i], b[i]));
    let uv_full = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];

    // 1) Default: en un lienzo el doble de ancho, entera y centrada.
    let d = Frame::default();
    let (src, canvas) = ((100.0, 100.0), (200.0, 100.0));
    check("fit_size default entera cuadrada", d.fit_size(src, canvas) == Some((100.0, 100.0)));
    let p = d.place(src, canvas).unwrap();
    check("default place centrada", near4(p.dst, [50.0, 0.0, 150.0, 100.0]) && near_uv(p.uv, uv_full));

    // 2) Offset y escala en fracciones del lienzo: la mitad, corrida a la derecha y arriba.
    let f = Frame { offset: [0.25, -0.2], scale: [0.5, 0.5], ..Frame::default() };
    let s = (1920.0, 1080.0);
    check("fit_size coincide con el lienzo", d.fit_size(s, s) == Some(s));
    check("fit_size con escala no cambia la base", f.fit_size(s, s) == Some(s));
    check("bounds a media escala corrida", f.bounds(s, s).is_some_and(|b| near4(b, [960.0, 54.0, 1920.0, 594.0])));
    check("place ídem, uv completa", f.place(s, s).is_some_and(|p| near4(p.dst, [960.0, 54.0, 1920.0, 594.0]) && near_uv(p.uv, uv_full)));

    // 3) El offset es fracción del lienzo: en un lienzo del doble, el encuadre escala igual.
    check("offset normalizado por lienzo", f.place(s, (3840.0, 2160.0)).is_some_and(|p| near4(p.dst, [1920.0, 108.0, 3840.0, 1188.0]) && near_uv(p.uv, f.place(s, s).unwrap().uv)));

    // 4) Un clip corrido que se sale del lienzo: dst recortado y uv de la parte visible; del todo afuera, None.
    let f = Frame { offset: [0.6, 0.0], ..Frame::default() };
    check("bounds afuera a la derecha", f.bounds(src, canvas).is_some_and(|b| near4(b, [170.0, 0.0, 270.0, 100.0])));
    check("place recorta al lienzo", f.place(src, canvas).is_some_and(|p| near4(p.dst, [170.0, 0.0, 200.0, 100.0])));
    check("uv de la parte visible", f.place(src, canvas).is_some_and(|p| near_uv(p.uv, [[0.0, 0.0], [0.3, 0.0], [0.3, 1.0], [0.0, 1.0]])));
    check("muy corrido a la derecha, nada visible", Frame { offset: [2.0, 0.0], ..Frame::default() }.place(src, canvas).is_none());
    check("muy corrido a la izquierda, nada visible", Frame { offset: [-2.0, 0.0], ..Frame::default() }.place(src, canvas).is_none());
    check("muy corrido abajo, nada visible", Frame { offset: [0.0, 2.0], ..Frame::default() }.place(src, canvas).is_none());

    // 5) La escala se clampea entre SCALE_MIN y SCALE_MAX (0 y 100 inclusive).
    let f = Frame { scale: [100.0, 0.0], ..Frame::default() };
    check("escala 100 y 0 se clampean", f.safe_scale() == [SCALE_MAX, SCALE_MIN]);
    check("ancho clamp alto mínimo", f.place(src, canvas).is_some_and(|p| near4(p.dst, [0.0, 47.5, 200.0, 52.5])));
    check("uv de franja horizontal", f.place(src, canvas).is_some_and(|p| near_uv(p.uv, [[0.375, 0.0], [0.625, 0.0], [0.625, 1.0], [0.375, 1.0]])));
    let f = Frame { scale: [0.0, 100.0], ..Frame::default() };
    check("bounds franja vertical", f.bounds(src, canvas).is_some_and(|b| near4(b, [97.5, -350.0, 102.5, 450.0])));
    check("uv de franja vertical", f.place(src, canvas).is_some_and(|p| near4(p.dst, [97.5, 0.0, 102.5, 100.0]) && near_uv(p.uv, [[0.0, 0.4375], [1.0, 0.4375], [1.0, 0.5625], [0.0, 0.5625]])));

    // 6) NaN e inf no rompen nada: caen a los valores seguros.
    let f = Frame { offset: [f32::NAN, f32::INFINITY], scale: [f32::NAN, f32::NEG_INFINITY], ..Frame::default() };
    check("no finitos caen a valores seguros", f.safe_offset() == [0.0, 0.0] && f.safe_scale() == [1.0, 1.0]);
    check("place sin pánico es la centrada", match (f.place(src, canvas), d.place(src, canvas)) {
        (Some(a), Some(b)) => near4(a.dst, b.dst) && near_uv(a.uv, b.uv),
        (None, None) => true,
        _ => false,
    });

    // 7) Llenar y estirar.
    let f = Frame { sizing: Sizing::Fill, ..Frame::default() };
    check("fill llena el lienzo", f.fit_size(src, canvas) == Some((200.0, 200.0)));
    check("fill recorta arriba y abajo", f.place(src, canvas).is_some_and(|p| near4(p.dst, [0.0, 0.0, 200.0, 100.0]) && near_uv(p.uv, [[0.0, 0.25], [1.0, 0.25], [1.0, 0.75], [0.0, 0.75]])));
    let f = Frame { sizing: Sizing::Stretch, ..Frame::default() };
    check("stretch toma la forma del lienzo", f.fit_size(src, canvas) == Some(canvas) && f.place(src, canvas).is_some_and(|p| near_uv(p.uv, uv_full)));

    // 8) Con recorte y giro, la uv coincide con lo que dice uv_at y src_rect.
    let f = Frame { turns: 1, flip: true, crop: [0.0, 0.0, 0.5, 1.0], offset: [0.25, 0.0], scale: [2.0, 1.0], ..Frame::default() };
    if let Some(p) = f.place(src, canvas) {
        check("uv_at coincide con las esquinas", near2(p.uv_at(0.0, 0.0), p.uv[0]) && near2(p.uv_at(1.0, 0.0), p.uv[1]) && near2(p.uv_at(1.0, 1.0), p.uv[2]) && near2(p.uv_at(0.0, 1.0), p.uv[3]));
        check("src_rect cubre la uv", {
            let r = p.src_rect();
            p.uv.iter().all(|u| u[0] >= r[0] - 1e-3 && u[0] <= r[2] + 1e-3 && u[1] >= r[1] - 1e-3 && u[1] <= r[3] + 1e-3)
        });
    } else {
        check("uv_at coincide con las esquinas", false);
    }

    // 9) is_plain: solo lo que no mueve ni escala la imagen.
    check("default es plain", d.is_plain());
    check("con offset no es plain", !Frame { offset: [0.25, 0.0], ..Frame::default() }.is_plain());
    check("con escala no es plain", !Frame { scale: [1.5, 1.5], ..Frame::default() }.is_plain());
    check("llenar con forma igual sigue plain", Frame { sizing: Sizing::Fill, ..Frame::default() }.is_plain());
    check("girada no es plain", !Frame { turns: 1, ..Frame::default() }.is_plain());
    check("recortada no es plain", !Frame { crop: [0.0, 0.0, 0.5, 1.0], ..Frame::default() }.is_plain());

    // 10) Serde: un JSON viejo (sin offset/escala) completa los defaults, y el nuevo viaja y vuelve igual.
    let old = serde_json::from_str::<Frame>(r#"{"turns":1,"flip":true,"crop":[0.0,0.0,0.5,1.0],"sizing":"Whole"}"#).unwrap();
    check("JSON viejo completa offset y escala", old == Frame { turns: 1, flip: true, crop: [0.0, 0.0, 0.5, 1.0], ..Frame::default() });
    let f = Frame { turns: 2, flip: false, crop: [0.25, 0.0, 0.75, 1.0], sizing: Sizing::Fill, offset: [0.1, -0.3], scale: [1.5, 0.25] };
    check("round-trip con los campos nuevos", serde_json::from_str::<Frame>(&serde_json::to_string(&f).unwrap()).unwrap() == f);

    // 11) Copia sin recodificar: con offset o escala hay que recodificar; con la cámara, también.
    let clip = |frame: Frame| Clip {
        id: 1,
        path: PathBuf::from("clip.mp4"),
        start: 0,
        len: 10_000_000,
        src_in: 0,
        speed: 1.0,
        fade: (0, 0),
        xfade: (0, 0),
        gain: 1.0,
        curves: Default::default(),
        frame,
    };
    let edit = |frame: Frame, cam: bool| Edit {
        video: vec![vec![clip(frame)]],
        audio: Vec::new(),
        cam_clips: if cam { vec![clip(Frame::default())] } else { Default::default() },
        ratio: None,
        cam: cam.then(media::Overlay::new),
    };
    check("plain y sin cámara: copia", edit(Frame::default(), false).copy_parts((1920, 1080)).is_some());
    check("con offset: no copia", edit(Frame { offset: [0.25, 0.0], ..Frame::default() }, false).copy_parts((1920, 1080)).is_none());
    check("con escala: no copia", edit(Frame { scale: [1.5, 1.5], ..Frame::default() }, false).copy_parts((1920, 1080)).is_none());
    check("llenar con forma igual: copia", edit(Frame { sizing: Sizing::Fill, ..Frame::default() }, false).copy_parts((1920, 1080)).is_some());
    check("con cámara: no copia", edit(Frame::default(), true).copy_parts((1920, 1080)).is_none());

    // La caja de la cámara: la caja base, con corrida, escala y recorte (lienzo de 1000×1000).
    let cam_canvas = (1000.0_f32, 1000.0_f32);
    let cam = media::Overlay::new();
    let base = cam.place(cam_canvas);
    check("caja base abajo a la derecha, mediana", base == [770.0, 770.0, 970.0, 970.0]);
    check("sin tocar nada, bounds y placed son la caja base", cam.bounds(cam_canvas) == base && cam.placed(cam_canvas).is_some_and(|p| p.dst == base && near_uv(p.uv, uv_full)));
    check("la caja base no está centrada en el lienzo", !cam.is_centered(cam_canvas));
    let old = serde_json::from_str::<media::Overlay>(r#"{"corner":2,"size":0.2,"visible":[]}"#).unwrap();
    check("JSON viejo de la cámara completa el encuadre", old == cam);
    let f = media::Overlay { corner: 0, size: 0.3, offset: [0.1, -0.05], scale: [1.5, 0.8], crop: [0.1, 0.1, 0.9, 0.9], ..media::Overlay::new() };
    check("round-trip de la cámara con su encuadre", serde_json::from_str::<media::Overlay>(&serde_json::to_string(&f).unwrap()).unwrap() == f);
    let f = media::Overlay { offset: [0.1, -0.05], ..media::Overlay::new() };
    check("corrida: bounds, dst y uv", near4(f.bounds(cam_canvas), [870.0, 720.0, 1070.0, 920.0]) && f.placed(cam_canvas).is_some_and(|p| near4(p.dst, [870.0, 720.0, 1000.0, 920.0]) && near_uv(p.uv, [[0.0, 0.0], [0.65, 0.0], [0.65, 1.0], [0.0, 1.0]])));
    let f = media::Overlay { scale: [0.5, 2.0], ..media::Overlay::new() };
    check("escalada: bounds, dst y uv", near4(f.bounds(cam_canvas), [820.0, 670.0, 920.0, 1070.0]) && f.placed(cam_canvas).is_some_and(|p| near4(p.dst, [820.0, 670.0, 920.0, 1000.0]) && near_uv(p.uv, [[0.0, 0.0], [1.0, 0.0], [1.0, 0.825], [0.0, 0.825]])));
    let f = media::Overlay { crop: [0.25, 0.1, 0.75, 0.9], ..media::Overlay::new() };
    check("recorte: la caja base con la uv del recorte", f.placed(cam_canvas).is_some_and(|p| near4(p.dst, base) && near_uv(p.uv, [[0.25, 0.1], [0.75, 0.1], [0.75, 0.9], [0.25, 0.9]])));
    let f = media::Overlay { offset: [0.1, -0.05], crop: [0.25, 0.1, 0.75, 0.9], ..media::Overlay::new() };
    check("recorte y corrida juntos", f.placed(cam_canvas).is_some_and(|p| near4(p.dst, [870.0, 720.0, 1000.0, 920.0]) && near_uv(p.uv, [[0.25, 0.1], [0.575, 0.1], [0.575, 0.9], [0.25, 0.9]])));
    check("muy corrida, nada visible", media::Overlay { offset: [2.0, 0.0], ..media::Overlay::new() }.placed(cam_canvas).is_none());
    let mut c = cam.clone();
    c.center(cam_canvas);
    check("centrarla deja la caja en el centro", c.offset == [-0.37, -0.37] && c.bounds(cam_canvas) == [400.0, 400.0, 600.0, 600.0] && c.is_centered(cam_canvas));
    let mut c = media::Overlay { size: 0.3, ..media::Overlay::new() };
    c.center(cam_canvas);
    check("centrada con caja grande", c.offset == [-0.32, -0.32] && c.bounds(cam_canvas) == [350.0, 350.0, 650.0, 650.0]);
    let f = media::Overlay { offset: [f32::NAN, f32::INFINITY], scale: [f32::NAN, f32::NEG_INFINITY], crop: [f32::NAN, 0.0, 0.5, 1.0], ..media::Overlay::new() };
    check(
        "no finitos caen a valores seguros",
        f.safe_offset() == [0.0, 0.0] && f.safe_scale() == [1.0, 1.0] && f.safe_crop() == [0.0, 0.0, 1.0, 1.0] && f.placed(cam_canvas).is_some_and(|p| p.dst == base),
    );
    check("la escala se clampea", media::Overlay { scale: [100.0, 0.0], ..media::Overlay::new() }.safe_scale() == [SCALE_MAX, SCALE_MIN]);
    check("recorte chico cae al entero", media::Overlay { crop: [0.5, 0.5, 0.5005, 0.5006], ..media::Overlay::new() }.safe_crop() == [0.0, 0.0, 1.0, 1.0]);

    failed.min(1)
}
