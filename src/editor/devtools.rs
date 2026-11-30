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
use super::timeline::{Piece, Track, TrackKind};
use super::EditorApp;

/// Pruebas sin ventana:
/// `--test-export <salida.mp4> <pista> <archivo> <ini_s> <fin_s> [<pista> <archivo> <ini_s> <fin_s> ...]` (ver `parts`)
/// `--test-frame <archivo> <t_s> <salida.ppm>`
/// `--test-session <archivo>` (ver `test_session`)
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
/// v2... (imagen), a1, a2... (sonido) o c1, c2... (las dos unidas, como entra un clip: en vN y aN); sin inicio
/// va después de la anterior de su pista. El `id` de cada pieza es el número de parte (las unidas lo comparten).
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
            let kind = if name.starts_with('v') { TrackKind::Video } else { TrackKind::Audio };
            let n: usize = name[1..].parse().unwrap_or(1);
            while self.count(kind) < n {
                self.next_id += 1;
                self.tracks.push(Track::new(self.next_id, kind));
            }
            let ti = (0..self.tracks.len()).filter(|&i| self.tracks[i].kind == kind).nth(n - 1).unwrap();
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
        if self.count(TrackKind::Video) == 0 {
            self.tracks.insert(0, Track::new(1, TrackKind::Video));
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

pub fn test_cli(args: &[String]) -> i32 {
    let _mf = Mf::init();
    match args.first().map(|s| s.as_str()) {
        Some("--test-ui") => test_ui(&args[1..]),
        Some("--test-export") => {
            let out = PathBuf::from(&args[1]);
            let tracks = parts(&args[2..]);
            let mut edit = Edit { ratio: test_ratio(), ..Edit::default() };
            for (name, list) in tracks {
                if name.starts_with('v') {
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

    // Un JSON roto: arranca vacío y lo anota en clippy.log.
    let _ = std::fs::write(&file, "{roto");
    let f = open(None);
    let log = std::fs::read_to_string(crate::log::app_dir().join("clippy.log")).unwrap_or_default();
    check("con el JSON roto arranca vacío", f.is_empty() && f.message.is_none());
    check("y lo anota en clippy.log", log.contains("session.json no se entiende"));
    failed.min(1)
}
