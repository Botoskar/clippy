use std::path::Path;
use std::time::Duration;

use eframe::egui::{self, Pos2, Rect};

use super::secs;
use crate::editor::media::{self, Curve, Frame, Placed};
use crate::editor::timeline::{Piece, TrackKind, TrackRole};
use crate::editor::preview::{SnapGuides, TestCanvasLayout, KEEP_VISIBLE};
use crate::editor::EditorApp;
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
                .frame(egui::Frame::none().fill(crate::ui_kit::theme::bg()).inner_margin(egui::Margin::same(18.0)))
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
pub(super) fn test_canvas(clip: &Path) -> i32 {
    use crate::editor::media::{SCALE_MAX, SCALE_MIN};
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
