//! Guion de prueba de ventana (`CLIPPY_TEST_POINTER` en el editor, `CLIPPY_TEST_POINTER_AJUSTES` en Ajustes):
//! el mouse y el teclado de verdad no cuentan y la ventana hace lo que dice el guion, un paso por cuadro.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use eframe::egui::{self, Pos2};

/// Un paso del guion.
#[derive(Clone)]
enum Step {
    /// Esperar tantos cuadros.
    Wait(u32),
    /// Esperar tantos segundos (desde que empieza la espera, o hasta ese momento si ya empezó).
    Pause(f64, Option<f64>),
    /// Llevar el mouse ahí (en puntos de la ventana) en tantos cuadros, en línea recta.
    Glide(Pos2, u32),
    Down,
    Up,
    /// Apretar y soltar una tecla (con Ctrl o Shift si están apretados).
    Key(egui::Key),
    /// Escribir texto, como al tipear.
    Text(String),
    /// Girar la rueda del mouse `dy` puntos (positivo = hacia arriba).
    Wheel(f32),
    /// Ctrl y Shift apretados (o sueltos) desde acá.
    Mods(egui::Modifiers),
    /// Captura de la ventana (BMP) en esa ruta.
    Shot(PathBuf),
    /// Anota en clippy.log lo que quiera contar la ventana (solo el editor).
    Dump,
    Quit,
}

/// El guion: lo que falta y dónde está el mouse.
struct Script {
    steps: VecDeque<Step>,
    at: Pos2,
    mods: egui::Modifiers,
    shot: Option<PathBuf>,
}

/// Los guiones ya leídos, por variable de entorno (None = la variable no estaba definida).
static SCRIPTS: Mutex<Vec<(String, Option<Script>)>> = Mutex::new(Vec::new());

/// Lee `var`: pasos separados por `;` (`move x y [cuadros]`, `down`, `up`, `key Escape`, `text hola`,
/// `wheel -40`, `wait cuadros`, `pause ms`, `ctrl`, `shift`, `nomods`, `shot ruta.bmp`, `dump`, `quit`).
/// Las coordenadas son puntos de la ventana (con `CLIPPY_TEST_WINDOW` el tamaño queda fijo).
fn parse_script(spec: &str) -> Script {
    let mut steps = VecDeque::new();
    for s in spec.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        let w: Vec<&str> = s.split_whitespace().collect();
        let num = |i: usize| w.get(i).and_then(|x| x.parse::<f32>().ok()).unwrap_or(0.0);
        steps.push_back(match w[0] {
            "move" => Step::Glide(egui::pos2(num(1), num(2)), num(3).max(1.0) as u32),
            "down" => Step::Down,
            "up" => Step::Up,
            "key" => Step::Key(w.get(1).and_then(|k| egui::Key::from_name(k)).unwrap_or(egui::Key::Escape)),
            "text" => Step::Text(s.strip_prefix("text").unwrap_or("").trim_start().to_string()),
            "wheel" => Step::Wheel(num(1)),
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
    Script { steps, at: Pos2::ZERO, mods: egui::Modifiers::NONE, shot: None }
}

/// Hace un cuadro del guion de la variable `var`: filtra el mouse y el teclado reales y mete los eventos del guion en `raw`.
/// `dump` la llama el paso del mismo nombre (en Ajustes no hay y lo anota en el registro). Devuelve true si el
/// guion pidió cerrar la ventana (`quit`): quien llama decide si la deja cerrar.
pub fn run(var: &str, ctx: &egui::Context, raw: &mut egui::RawInput, dump: Option<&mut dyn FnMut()>) -> bool {
    let mut scripts = SCRIPTS.lock().unwrap();
    let i = match scripts.iter().position(|(v, _)| v == var) {
        Some(i) => i,
        None => {
            let s = std::env::var(var).ok().map(|spec| parse_script(&spec));
            scripts.push((var.to_string(), s));
            scripts.len() - 1
        }
    };
    let Some(s) = scripts[i].1.as_mut() else { return false };
    for e in &raw.events {
        if let egui::Event::Screenshot { image, .. } = e {
            if let Some(path) = s.shot.take() {
                save_bmp(&path, image);
                crate::log::log(&format!("prueba: captura {} ({:?}, {} px por punto)", path.display(), image.size, ctx.pixels_per_point()));
            }
        }
    }
    raw.events.retain(|e| {
        !matches!(
            e,
            egui::Event::PointerMoved(_)
                | egui::Event::PointerButton { .. }
                | egui::Event::PointerGone
                | egui::Event::MouseWheel { .. }
                | egui::Event::Key { .. }
                | egui::Event::Text(_)
                | egui::Event::Paste(_)
                | egui::Event::Copy
                | egui::Event::Cut
                | egui::Event::Ime(_)
        )
    });
    raw.modifiers = s.mods;
    if s.shot.is_some() {
        ctx.request_repaint();
        return false;
    }
    let Some(step) = s.steps.pop_front() else { return false };
    let mods = s.mods;
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: mods };
    let key = |key, pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: mods };
    let mut close = false;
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
        Step::Text(text) => raw.events.push(egui::Event::Text(text)),
        Step::Wheel(dy) => raw.events.push(egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0.0, dy), modifiers: mods }),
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
        Step::Dump => match dump {
            Some(f) => f(),
            None => crate::log::log(&format!("{var}: dump solo vale en el editor")),
        },
        Step::Quit => {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            close = true;
        }
    }
    ctx.request_repaint();
    close
}

/// BMP de 24 bits de una captura (sin sumar dependencias para escribir PNG).
fn save_bmp(path: &Path, img: &egui::ColorImage) {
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
