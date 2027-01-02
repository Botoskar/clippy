//! Pruebas del editor sin ventana (solo con `--features devtools`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui::{self, Rangef, Rect};

use super::library;
use super::media::{self, Clip, Edit, Frame, Progress, Sizing};
use super::player::Player;
use super::timeline::{Piece, Track, TrackKind, TrackRole};
use super::{EditorApp, HelpTab};
use crate::mf::Mf;

mod bench;
mod canvas;
mod layout;
mod seek;
mod session;
mod ui;

use bench::test_editor_bench;
use canvas::test_canvas;
use layout::test_layout;
use seek::test_seek;
use session::test_session;
use ui::test_ui;
/// Pruebas sin ventana:
/// `--test-export <salida.mp4> <pista> <archivo> <ini_s> <fin_s> [<pista> <archivo> <ini_s> <fin_s> ...]` (ver `parts`)
/// `--test-frame <archivo> <t_s> <salida.ppm>`
/// `--test-session <archivo>` (ver `test_session`)
/// `--test-layout` (ver `test_layout`)
/// `--test-editor-bench [<clips> [<largo_s>]]` (ver `bench`; usa un `APPDATA` temporal propio y no toca el real)
/// `--test-canvas <archivo>` (ver `test_canvas`)
/// `--test-copy <archivo> <carpeta>` (como un importado soltado en una carpeta)
/// `--test-drop <imán 0|1> <pista> <inicio_s> <archivo>...` (videos soltados en la línea de tiempo)
/// Con ventana: `CLIPPY_TEST_WINDOW` / `CLIPPY_TEST_POS` (ver `ui_kit::window`) fijan tamaño y posición;
/// `CLIPPY_TEST_VIEW` = `library` | `edit` | `outbox` fuerza la vista del shell.
/// `--editor` con `CLIPPY_TEST_POINTER` (ver `ui_kit::test_script`) mueve el mouse, escribe y aprieta solo.
fn secs(s: &str) -> i64 {
    (s.parse::<f64>().unwrap_or(0.0) * 1e7) as i64
}

/// Deja `APPDATA` apuntando a una carpeta temporal propia de este proceso para `--test-editor-bench` y la
/// devuelve. Se llama en `main` antes de `log::keep_crashes` (que en release abre el log) y otra vez al
/// empezar el banco, así nunca se escribe en el `%APPDATA%` real (logs, config ni session.json del usuario).
/// Si ya apunta a esa carpeta no la borra (el log puede estar abierto); si no, la crea vacía.
pub(crate) fn isolate_editor_bench_appdata() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("clippy-editor-bench-{}", std::process::id()));
    if std::env::var_os("APPDATA").map(PathBuf::from).as_deref() != Some(dir.as_path()) {
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        std::env::set_var("APPDATA", &dir);
    } else {
        let _ = std::fs::create_dir_all(&dir);
    }
    dir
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
        self.set_view(super::shell::View::Edit);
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

pub fn test_cli(args: &[String]) -> i32 {
    let _mf = Mf::init();
    match args.first().map(|s| s.as_str()) {
        Some("--test-ui") => test_ui(&args[1..]),
        Some("--test-editor-bench") => test_editor_bench(&args[1..]),
        Some("--test-layout") => test_layout(),
        Some("--test-canvas") => test_canvas(Path::new(&args[1])),
        Some("--test-seek") => test_seek(Path::new(&args[1])),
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
            app.wait_scan();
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
