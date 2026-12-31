//! Banco del editor sin ventana (solo con `--features devtools`): mide el costo por cuadro de la ventana
//! completa con una línea de tiempo grande, y la latencia de disco de las sondas y los `exists`.
//!
//! `--test-editor-bench [<clips> [<largo_s>]]` (por defecto 100 clips de 5 s): arma una línea de tiempo con
//! clips reales de `CLIPPY_BENCH_DIR` (por defecto `F:\Videos\Clippy`), cada uno como video + audio unidos,
//! con la primera pieza elegida (como al entrar a editar). Los metadatos y las formas de onda se cargan en
//! memoria de antemano para medir sólo el costo de la interfaz y no el de los hilos de fondo. `CLIPPY_BENCH_ZOOM`
//! fija el zoom de la línea (por defecto 1 = entra entera).
//!
//! Usa un `APPDATA` temporal propio (`%TEMP%\clippy-editor-bench-<pid>`, ver `isolate_editor_bench_appdata`):
//! no lee ni escribe el `%APPDATA%` real del usuario (config, sesión ni log) aunque se lo corra sin variables.

use std::path::{Path, PathBuf};
use std::time::Instant;

use eframe::egui::{self, Pos2, Rect};

use super::TestLayout;
use crate::clipcache::Wave;
use crate::editor::media::{Curve, Frame as FrameEdit, Probe};
use crate::editor::shell::View;
use crate::editor::timeline::{Piece, Track, TrackKind};
use crate::editor::EditorApp;

fn find_clips(dir: &Path, out: &mut Vec<PathBuf>, need: usize) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        if out.len() >= need {
            return;
        }
        let p = e.path();
        if p.is_dir() {
            find_clips(&p, out, need);
        } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("mp4")) && !p.file_name().unwrap().to_string_lossy().contains(".cam.") {
            out.push(p);
        }
    }
}

fn stats(mut v: Vec<f64>) -> (f64, f64, f64, f64) {
    if v.is_empty() {
        return (0.0, 0.0, 0.0, 0.0);
    }
    v.sort_by(|a, b| a.total_cmp(b));
    let p50 = v[v.len() / 2];
    let p95 = v[((v.len() as f64 * 0.95).ceil() as usize).saturating_sub(1).min(v.len() - 1)];
    let max = *v.last().unwrap();
    let avg = v.iter().sum::<f64>() / v.len() as f64;
    (avg, p50, p95, max)
}

fn raw_input(size: egui::Vec2, time: f64, events: Vec<egui::Event>) -> egui::RawInput {
    egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
        time: Some(time),
        predicted_dt: 1.0 / 60.0,
        events,
        ..Default::default()
    }
}

fn frame(ctx: &egui::Context, app: &mut EditorApp, size: egui::Vec2, time: &mut f64, events: Vec<egui::Event>) -> f64 {
    *time += 1.0 / 60.0;
    let raw = raw_input(size, *time, events);
    let t = Instant::now();
    let _ = ctx.run(raw, |ctx| app.update_ui(ctx));
    t.elapsed().as_secs_f64() * 1000.0
}

fn make_app(ctx: &egui::Context, clips: &[PathBuf], n: usize, len: i64) -> EditorApp {
    let mut app = EditorApp::new(ctx.clone(), None);
    app.wait_scan();
    app.cfg.output_dir = std::env::temp_dir().join("clippy-bench-vacio");
    app.assets.clear();
    app.catalog.clear();
    app.tracks = vec![Track::new(1, TrackKind::Video), Track::new(2, TrackKind::Audio)];
    let mut next_id = 2u64;
    let mut unique: Vec<PathBuf> = Vec::new();
    for i in 0..n {
        let path = clips[i % clips.len()].clone();
        if !unique.contains(&path) {
            unique.push(path.clone());
        }
        let start = i as i64 * len;
        next_id += 1;
        let vid = next_id;
        next_id += 1;
        let aud = next_id;
        let link = (i as u64) + 1;
        let base = Piece {
            id: vid,
            path: path.clone(),
            start,
            len,
            src_in: 0,
            speed: 1.0,
            gain: 1.0,
            muted: false,
            link,
            fade_in: 0,
            fade_out: 0,
            curves: (Curve::Linear, Curve::Linear),
            frame: FrameEdit::default(),
        };
        app.tracks[0].clips.push(base.clone());
        app.tracks[1].clips.push(Piece { id: aud, curves: (Curve::Even, Curve::Even), ..base });
    }
    app.next_id = next_id + 100;
    if let Some(p) = app.tracks[0].clips.first() {
        app.selected.insert(p.id);
    }
    // Metadatos ya cargados (los hilos de fondo los traerían de todos modos): así se mide la interfaz.
    let mut info = app.loader.info.lock().unwrap();
    for p in &unique {
        let e = info.entry(p.clone()).or_default();
        e.probe = Some(Probe {
            duration: len,
            width: 1920,
            height: 1080,
            frame_rate: (60, 1),
            subtype: windows::core::GUID::zeroed(),
            seq: Vec::new(),
            audio: Some((windows::core::GUID::zeroed(), 48000, 2)),
        });
        e.wave = Some(Wave::default());
    }
    drop(info);
    app.set_view(View::Edit);
    app.prev_view = View::Edit;
    app.zoom = std::env::var("CLIPPY_BENCH_ZOOM").ok().and_then(|v| v.parse().ok()).unwrap_or(1.0);
    app
}

pub(super) fn test_editor_bench(args: &[String]) -> i32 {
    // Antes de cualquier app_dir()/config/EditorApp::new: APPDATA temporal propio, nunca el real.
    let appdata = super::isolate_editor_bench_appdata();
    println!("BENCH APPDATA temporal: {}", appdata.display());
    let code = run_editor_bench(args, &appdata);
    let _ = std::fs::remove_dir_all(&appdata);
    if appdata.exists() {
        println!("BENCH aviso: quedó la carpeta temporal {} (algún archivo sigue abierto)", appdata.display());
    }
    code
}

fn run_editor_bench(args: &[String], appdata: &Path) -> i32 {
    let n: usize = args.first().and_then(|s| s.parse().ok()).unwrap_or(100);
    let len_s: f64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(5.0);
    let len = (len_s * 1e7) as i64;
    let mut clips = Vec::new();
    let dir = std::env::var("CLIPPY_BENCH_DIR").unwrap_or_else(|_| r"F:\Videos\Clippy".into());
    find_clips(Path::new(&dir), &mut clips, n);
    if clips.is_empty() {
        println!("ERROR sin clips en {dir}");
        return 1;
    }
    let empty = appdata.join("videos-bench");
    let _ = std::fs::create_dir_all(&empty);
    let cfg_dir = crate::log::app_dir();
    if !cfg_dir.starts_with(appdata) {
        println!("ERROR APPDATA no quedó aislado en la carpeta temporal: {}", cfg_dir.display());
        return 1;
    }
    let _ = std::fs::create_dir_all(&cfg_dir);
    let _ = std::fs::write(cfg_dir.join("config.json"), serde_json::json!({ "output_dir": empty }).to_string());
    let ctx = egui::Context::default();
    crate::ui_kit::theme::setup_style(&ctx);
    let mut app = make_app(&ctx, &clips, n, len);
    let size = egui::vec2(1440.0, 900.0);
    let mut time = 0.0;
    for _ in 0..6 {
        frame(&ctx, &mut app, size, &mut time, Vec::new());
    }
    println!("BENCH clips={n} piezas={} zoom={} len_s={len_s}", n * 2, app.zoom);

    // Cuadro completo en reposo.
    let mut v = Vec::new();
    for _ in 0..40 {
        v.push(frame(&ctx, &mut app, size, &mut time, Vec::new()));
    }
    let (avg, p50, p95, max) = stats(v);
    println!("frame_idle ms: avg={avg:.3} p50={p50:.3} p95={p95:.3} max={max:.3}");

    // Hover moviéndose sobre la línea de tiempo (interacción real: hit/cursor en cada cuadro).
    let lay: TestLayout = ctx.data(|d| d.get_temp(egui::Id::new("test_layout"))).expect("layout");
    let y = lay.rows.first().map_or(lay.view.center().y, |r| r.1.center());
    let mut v = Vec::new();
    for k in 0..40 {
        let x = lay.view.left() + 20.0 + (k as f32 / 40.0) * (lay.view.width() - 40.0);
        v.push(frame(&ctx, &mut app, size, &mut time, vec![egui::Event::PointerMoved(Pos2::new(x, y))]));
    }
    let (avg, p50, p95, max) = stats(v);
    println!("frame_hover ms: avg={avg:.3} p50={p50:.3} p95={p95:.3} max={max:.3}");

    // Solo el panel de la línea de tiempo, sin el resto de la ventana.
    let mut v = Vec::new();
    for _ in 0..40 {
        time += 1.0 / 60.0;
        let raw = raw_input(size, time, Vec::new());
        let t = Instant::now();
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().frame(egui::Frame::none()).show(ctx, |ui| app.timeline_panel(ui));
        });
        v.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    let (avg, p50, p95, max) = stats(v);
    println!("timeline_panel ms: avg={avg:.3} p50={p50:.3} p95={p95:.3} max={max:.3}");

    // Partes sueltas.
    let t = Instant::now();
    for _ in 0..100 {
        app.tick();
    }
    println!("tick ms: {:.3}", t.elapsed().as_secs_f64() * 1000.0 / 100.0);
    let t = Instant::now();
    for _ in 0..200 {
        std::hint::black_box(app.edit());
    }
    println!("edit() ms: {:.3}", t.elapsed().as_secs_f64() * 1000.0 / 200.0);
    let t = Instant::now();
    for _ in 0..200 {
        std::hint::black_box(app.canvas_shape());
    }
    println!("canvas_shape ms: {:.3}", t.elapsed().as_secs_f64() * 1000.0 / 200.0);

    // Reproduciendo (sin decodificar video real): el reloj avanza y sync/update_texture corren cada cuadro.
    app.playing = true;
    app.clock.set(0, true);
    for _ in 0..3 {
        frame(&ctx, &mut app, size, &mut time, Vec::new());
    }
    let mut v = Vec::new();
    for _ in 0..40 {
        let p = app.clock.pos();
        app.clock.set(p + 200_000, true);
        v.push(frame(&ctx, &mut app, size, &mut time, Vec::new()));
    }
    app.pause();
    let (avg, p50, p95, max) = stats(v);
    println!("frame_playing ms: avg={avg:.3} p50={p50:.3} p95={p95:.3} max={max:.3}");

    // Operaciones de edición: dividir.
    app.seek((1.0 * 1e7) as i64);
    let mut split_ms = Vec::new();
    for _ in 0..5 {
        let t0 = Instant::now();
        app.split();
        split_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    println!("split x5 ms: {split_ms:?}");

    // Sonda de disco: lo que cuesta el primer probe de archivos reales y los exists de la sesión.
    let mut v = Vec::new();
    for p in clips.iter().take(n.min(60)) {
        let t = Instant::now();
        let _ = crate::editor::media::probe(p);
        v.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    let (avg, p50, p95, max) = stats(v.clone());
    println!("probe_disco n={} ms: avg={avg:.2} p50={p50:.2} p95={p95:.2} max={max:.2} total={:.1}", v.len(), v.iter().sum::<f64>());
    let t = Instant::now();
    let found = clips.iter().take(n).filter(|p| p.exists()).count();
    println!("exists x{found}: {:.2} ms", t.elapsed().as_secs_f64() * 1000.0);
    0
}
