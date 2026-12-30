use std::path::Path;
use std::time::{Duration, Instant};

use eframe::egui;

use crate::editor::media;
use crate::editor::EditorApp;
/// `--test-seek <archivo>`: mide latencia de búsqueda en frío, repetida, ráfaga de scrub y micro-seeks de cámara.
pub(super) fn test_seek(clip: &Path) -> i32 {
    if !clip.exists() {
        println!("ERROR no se encuentra {clip:?}");
        return 1;
    }
    let ctx = egui::Context::default();
    crate::ui_kit::theme::setup_style(&ctx);
    let mut app = EditorApp::new(ctx.clone(), None);
    app.wait_scan();
    app.set_view(crate::editor::shell::View::Edit);
    app.add_to_timeline(clip);
    let has_cam = media::cam_path(clip).is_some();
    if has_cam {
        app.cam_enable();
    }
    app.tick();

    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(5) {
        app.tick();
        let m_ok = app.test_main_gen().unwrap_or(0) > 0;
        let c_ok = !has_cam || app.test_cam_gen().unwrap_or(0) > 0;
        if m_ok && c_ok {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let dur_s = app.total() as f64 / 1e7;
    let fps = app.loader.probe(clip).map_or(0.0, |p| p.fps());
    println!("SEEK_BENCH clip={} dur_s={:.3} fps={:.2} has_cam={}", clip.display(), dur_s, fps, has_cam);

    let clamp_t = |s: f64| -> i64 {
        let hi = (dur_s - 0.5).max(0.5);
        (s.clamp(0.5, hi) * 1e7) as i64
    };

    let stats = |v: &[f64]| -> (f64, f64, f64, f64) {
        if v.is_empty() {
            return (0.0, 0.0, 0.0, 0.0);
        }
        let mut s = v.to_vec();
        s.sort_by(|a, b| a.total_cmp(b));
        let p50 = s[s.len() / 2];
        let p95 = s[((s.len() as f64 * 0.95).ceil() as usize).saturating_sub(1).min(s.len() - 1)];
        let max = *s.last().unwrap();
        let avg = s.iter().sum::<f64>() / s.len() as f64;
        (p50, p95, max, avg)
    };

    let wait_both = |app: &EditorApp, gm0: u64, gc0: u64, timeout: Duration| -> (Option<f64>, Option<f64>) {
        let start = Instant::now();
        let mut dm = None;
        let mut dc = if has_cam { None } else { Some(0.0) };
        while start.elapsed() < timeout {
            if dm.is_none() && app.test_main_gen().unwrap_or(0) > gm0 {
                dm = Some(start.elapsed().as_secs_f64() * 1000.0);
            }
            if dc.is_none() && app.test_cam_gen().unwrap_or(0) > gc0 {
                dc = Some(start.elapsed().as_secs_f64() * 1000.0);
            }
            if dm.is_some() && dc.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_micros(250));
        }
        (dm, dc)
    };

    let cold_pos = [1.0, 12.0, 3.0, 19.0, 7.0, 15.0, 2.0, 21.0, 5.0, 17.0, 9.0, 23.0];

    // 1) Frío (cold seeks)
    let (mut cold_m, mut cold_c) = (Vec::new(), Vec::new());
    for &s in &cold_pos {
        let gm0 = app.test_main_gen().unwrap_or(0);
        let gc0 = app.test_cam_gen().unwrap_or(0);
        app.seek(clamp_t(s));
        let (dm, dc) = wait_both(&app, gm0, gc0, Duration::from_secs(5));
        if let Some(ms) = dm {
            cold_m.push(ms);
        }
        if has_cam {
            if let Some(ms) = dc {
                cold_c.push(ms);
            }
        }
    }
    let (p50, p95, max, avg) = stats(&cold_m);
    println!("COLD_MAIN n={} p50={:.2}ms p95={:.2}ms max={:.2}ms avg={:.2}ms", cold_m.len(), p50, p95, max, avg);
    if has_cam {
        let (p50, p95, max, avg) = stats(&cold_c);
        println!("COLD_CAM  n={} p50={:.2}ms p95={:.2}ms max={:.2}ms avg={:.2}ms", cold_c.len(), p50, p95, max, avg);
    }

    // 2) Repetidos (warm/cache seeks)
    let (mut warm_m, mut warm_c) = (Vec::new(), Vec::new());
    for &s in &cold_pos {
        let gm0 = app.test_main_gen().unwrap_or(0);
        let gc0 = app.test_cam_gen().unwrap_or(0);
        app.seek(clamp_t(s));
        let (dm, dc) = wait_both(&app, gm0, gc0, Duration::from_secs(5));
        if let Some(ms) = dm {
            warm_m.push(ms);
        }
        if has_cam {
            if let Some(ms) = dc {
                warm_c.push(ms);
            }
        }
    }
    let (p50, p95, max, avg) = stats(&warm_m);
    println!("WARM_MAIN n={} p50={:.2}ms p95={:.2}ms max={:.2}ms avg={:.2}ms", warm_m.len(), p50, p95, max, avg);
    if has_cam {
        let (p50, p95, max, avg) = stats(&warm_c);
        println!("WARM_CAM  n={} p50={:.2}ms p95={:.2}ms max={:.2}ms avg={:.2}ms", warm_c.len(), p50, p95, max, avg);
    }

    // 3) Ráfaga de scrub rápido (15 seeks espaciados 25 ms)
    let burst = [2.0, 14.0, 3.5, 16.0, 5.0, 12.5, 6.5, 17.5, 8.0, 11.0, 9.5, 15.0, 4.0, 13.0, 18.0];
    for &s in &burst[..burst.len() - 1] {
        app.seek(clamp_t(s));
        std::thread::sleep(Duration::from_millis(25));
    }
    let gm_last = app.test_main_gen().unwrap_or(0);
    let gc_last = app.test_cam_gen().unwrap_or(0);
    let t_last = Instant::now();
    app.seek(clamp_t(*burst.last().unwrap()));

    let mut m_seen = gm_last;
    let mut c_seen = gc_last;
    let mut m_last_ms = 0.0;
    let mut c_last_ms = 0.0;
    let mut m_last_at = t_last;
    let mut c_last_at = t_last;
    let quiet = Duration::from_millis(350);
    while t_last.elapsed() < Duration::from_secs(5) {
        let gm = app.test_main_gen().unwrap_or(0);
        if gm > m_seen {
            m_seen = gm;
            m_last_ms = t_last.elapsed().as_secs_f64() * 1000.0;
            m_last_at = Instant::now();
        }
        if has_cam {
            let gc = app.test_cam_gen().unwrap_or(0);
            if gc > c_seen {
                c_seen = gc;
                c_last_ms = t_last.elapsed().as_secs_f64() * 1000.0;
                c_last_at = Instant::now();
            }
        }
        let m_done = m_seen > gm_last && m_last_at.elapsed() >= quiet;
        let c_done = !has_cam || (c_seen > gc_last && c_last_at.elapsed() >= quiet);
        if m_done && c_done {
            break;
        }
        std::thread::sleep(Duration::from_micros(500));
    }
    let m_pubs = m_seen.saturating_sub(gm_last);
    let c_pubs = c_seen.saturating_sub(gc_last);
    println!("SCRUB_MAIN final_ms={:.2}ms publishes_after_last={} stale_published={}", m_last_ms, m_pubs, m_pubs.saturating_sub(1));
    let final_t = clamp_t(*burst.last().unwrap());
    if let Some((_, fg, sg, fts)) = app.test_main_state() {
        let diff_ms = (fts - final_t).abs() as f64 / 1e4;
        println!("SCRUB_MAIN_VERIFY frame_gen={} latest_seek_gen={} fresh={} frame_ts_s={:.3} target_s={:.3} diff_ms={:.2}", fg, sg, fg == sg, fts as f64 / 1e7, final_t as f64 / 1e7, diff_ms);
    }
    if has_cam {
        println!("SCRUB_CAM  final_ms={:.2}ms publishes_after_last={} stale_published={}", c_last_ms, c_pubs, c_pubs.saturating_sub(1));
        if let Some((_, fg, sg, fts)) = app.test_cam_state() {
            println!("SCRUB_CAM_VERIFY  frame_gen={} latest_seek_gen={} fresh={} frame_ts_s={:.3}", fg, sg, fg == sg, fts as f64 / 1e7);
        }
    }

    // 4) Micro-seeks dentro del mismo cuadro (.cam): 10 pasos de +0.001 s (+10_000 en 100ns)
    if has_cam {
        let base = clamp_t(10.0);
        let gm0 = app.test_main_gen().unwrap_or(0);
        let gc0 = app.test_cam_gen().unwrap_or(0);
        app.seek(base);
        let _ = wait_both(&app, gm0, gc0, Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(250));

        let gc_tick0 = app.test_cam_gen().unwrap_or(0);
        for k in 1..=10i64 {
            app.scrub_t = Some(base + k * 10_000);
            app.tick();
            std::thread::sleep(Duration::from_millis(40));
        }
        app.scrub_t = None;
        std::thread::sleep(Duration::from_millis(250));
        let cam_via_tick = app.test_cam_gen().unwrap_or(0).saturating_sub(gc_tick0);

        let gm0 = app.test_main_gen().unwrap_or(0);
        let gc0 = app.test_cam_gen().unwrap_or(0);
        app.seek(base);
        let _ = wait_both(&app, gm0, gc0, Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(250));

        let gc_seek0 = app.test_cam_gen().unwrap_or(0);
        for k in 1..=10i64 {
            app.seek(base + k * 10_000);
            std::thread::sleep(Duration::from_millis(40));
        }
        std::thread::sleep(Duration::from_millis(250));
        let cam_via_seek = app.test_cam_gen().unwrap_or(0).saturating_sub(gc_seek0);
        println!("MICRO_CAM steps=10 step_ms=1.0 via_tick_publishes={} via_seek_publishes={}", cam_via_tick, cam_via_seek);
    }

    0
}
