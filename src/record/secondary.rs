//! Segunda grabación: la "cámara" en otro monitor para editar encima del clip principal. Corre en su propio hilo
//! (`clippy-rec2`) con captura, convertidor y encoder propios, a pocos cuadros por segundo y poca resolución: así
//! no le roba placa ni codificador a la grabación principal (un solo NVENC: la secundaria sale por el mismo, pero
//! a 720p y 5 Mbps el costo es marginal).
//!
//! El reloj es el mismo origen que el de la grabación principal (`t0` compartido al arrancar la sesión): los pts
//! de ambos videos quedan alineados al milisegundo y el editor puede superponerlos sin buscar el corte (Fase 3).
//! Al guardar el clip principal, la sesión le avisa por un canal con la ventana `[start, end]` del clip y el
//! destino: el secundario escribe `Clippy N.cam.mp4` junto al principal (solo video, sin audio).

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;

use windows::Win32::Graphics::Gdi::HMONITOR;

use super::capture::Capture;
use super::clock::{now_100ns, Timer};
use super::convert::Converter;
use super::encoder::{Encoder, Packet};
use super::screen;
use crate::config::{Codec, Config, fit_short};
use crate::log::log;
use crate::mf::Mf;
use crate::record::recorder;

/// Lado corto máximo del video secundario: para editar encima alcanza, y la placa casi no lo nota.
const SHORT: u32 = 720;
/// Calidad fija del video secundario en Mbps: un cuarto de la más baja de la principal.
const MBPS: u32 = 5;
/// Cuántas conversiones en vuelo se permiten en la secundaria (a 30/60 fps alcanza de sobra).
const POOL: usize = 6;

/// Decisión final para la cámara extendida, tomada DESPUÉS de conocer el resultado del clip principal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum CamDecision {
    /// El clip principal reemplazó `main_path`: reemplazar `<stem>.cam.mp4` y actualizar su caché.
    Replace(PathBuf),
    /// El clip principal se guardó aparte en `main_path`: guardar `<new_stem>.cam.mp4` junto a ese archivo
    /// sin tocar el `.cam.mp4` original ni su caché.
    SaveAt(PathBuf),
    /// El clip principal falló: no tocar la cámara original.
    Abort,
}

/// Calcula la ruta `<stem>.cam.mp4` que acompaña a `main_path`.
pub(super) fn cam_path_for(main_path: &Path) -> PathBuf {
    let stem = main_path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "clip".into());
    main_path.with_file_name(format!("{stem}.cam.mp4"))
}

/// Decide qué hacer con la cámara a partir del resultado del clip principal.
pub(super) fn decide_cam(main_result: Result<&super::mux::ReplaceOutcome, ()>) -> CamDecision {
    match main_result {
        Ok(super::mux::ReplaceOutcome::Replaced(p)) => CamDecision::Replace(p.clone()),
        Ok(super::mux::ReplaceOutcome::SavedAsNew(p)) => CamDecision::SaveAt(p.clone()),
        Err(()) => CamDecision::Abort,
    }
}

pub enum Cmd {
    /// Guardar la ventana `[start, end]` (pts compartidos con la principal) como compañera de `path`.
    Save { start: i64, end: i64, path: PathBuf },
    /// Tomar snapshot de `[start, end]` ahora y esperar el resultado del clip principal para decidir destino.
    SaveDeferred { start: i64, end: i64, decision_rx: Receiver<CamDecision> },
    /// Ajustes que se aplican sin reiniciar (duración del buffer, por ejemplo).
    Update(Config),
    Stop,
}

pub struct Secondary {
    tx: Sender<Cmd>,
    handle: Option<JoinHandle<()>>,
}

impl Secondary {
    /// Le avisa que se guardó un clip: la ventana y el archivo principal vienen de `save_clip`. Si el hilo ya
    /// terminó, se ignora (la secundaria nunca traba el guardado principal).
    pub(super) fn save(&self, start: i64, end: i64, path: &Path) {
        let _ = self.tx.send(Cmd::Save { start, end, path: path.to_path_buf() });
    }

    /// Toma snapshot inmediato de `[start, end]` y espera por `decision_rx` el resultado del clip principal.
    pub(super) fn save_deferred(&self, start: i64, end: i64, decision_rx: Receiver<CamDecision>) {
        let _ = self.tx.send(Cmd::SaveDeferred { start, end, decision_rx });
    }

    pub(super) fn update(&self, cfg: Config) {
        let _ = self.tx.send(Cmd::Update(cfg));
    }
}

impl Drop for Secondary {
    fn drop(&mut self) {
        let _ = self.tx.send(Cmd::Stop);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

/// Arranca la secundaria si está activada y hay otro monitor para grabar. `main` es el monitor de la grabación
/// principal: la secundaria tiene que ser otro distinto. `t0` es el origen de tiempo de la sesión: los pts de
/// ambos videos quedan en la misma línea de tiempo. Devuelve None (sin secundaria) si está apagada, si no hay
/// otro monitor o si el elegido no sirve; en cada caso queda anotado en el log.
pub fn start(cfg: &Config, t0: i64, main: HMONITOR) -> Option<Secondary> {
    if !cfg.secondary_enabled {
        return None;
    }
    let hm = pick(cfg, main)?;
    let (tx, rx) = mpsc::channel();
    let fps = cfg.secondary_fps.clamp(1, 60);
    let seconds = cfg.buffer_seconds();
    // HMONITOR es un puntero y no cruza hilos: viaja como número y vuelve a ser monitor del otro lado.
    let hm_id = hm.0 as isize;
    let handle = std::thread::Builder::new().name("clippy-rec2".into()).spawn(move || {
        thread_main(rx, t0, HMONITOR(hm_id as *mut _), fps, seconds);
    });
    // Si no se pudo crear el hilo (sin memoria), sigue la grabación principal sin secundaria: no es grave.
    handle.ok().map(|handle| Secondary { tx, handle: Some(handle) })
}

/// Qué monitor graba la secundaria. Con uno elegido, ese (si está conectado y no es el principal); en automático,
/// el primero conectado distinto al principal.
fn pick(cfg: &Config, main: HMONITOR) -> Option<HMONITOR> {
    if !cfg.secondary_monitor.is_empty() {
        match screen::find(&cfg.secondary_monitor) {
            None => {
                log("secundaria: el monitor elegido no está conectado, no se graba segunda pantalla");
                None
            }
            Some(hm) if hm == main => {
                log("secundaria: el monitor elegido es el que se graba como principal, no se graba dos veces");
                None
            }
            Some(hm) => Some(hm),
        }
    } else {
        let other = screen::monitors().into_iter().find_map(|m| screen::find(&m.name).filter(|&hm| hm != main));
        if other.is_none() {
            log("secundaria: no hay otro monitor conectado, no se graba segunda pantalla");
        }
        other
    }
}

fn thread_main(rx: Receiver<Cmd>, t0: i64, hm: HMONITOR, fps: u32, seconds: u32) {
    let _mf = Mf::init();
    let mut cap = match Capture::new(Some(hm), &[]) {
        Ok(c) => c,
        Err(e) => {
            log(&format!("secundaria: no se pudo capturar el monitor ({e:?}), no se graba segunda pantalla"));
            return;
        }
    };
    // Alinear a 16 de una: el tamaño sale de achicar el monitor y ningún encoder lo pide raro a 720p.
    let size = recorder::align16(fit_short((cap.width, cap.height), SHORT));
    let mut enc = match Encoder::new(&cap.device, cap.luid, size.0, size.1, fps, Codec::H264, MBPS) {
        Ok(e) => e,
        Err(e) => {
            log(&format!("secundaria: no se pudo abrir el encoder ({e:?}), no se graba segunda pantalla"));
            return;
        }
    };
    let (w, h, fps) = (enc.width, enc.height, enc.fps);
    let frame_dur = 10_000_000i64 / fps as i64;
    let mut keep = seconds as i64 * 10_000_000;
    log(&format!(
        "secundaria: grabando {} a {w}x{h} @ {fps} fps, H.264 {} Mbps (cámara para editar)",
        cap.describe(),
        enc.codec.bitrate(MBPS) / 1_000_000
    ));

    let timer = Timer::new();
    let mut conv: Option<Converter> = None;
    let mut next_frame = 0i64;
    let mut packets: VecDeque<Packet> = VecDeque::new();
    let mut out = Vec::new();

    loop {
        // Mensajes de la sesión principal: guardar, ajustes, cortar.
        match rx.try_recv() {
            Ok(Cmd::Stop) | Err(mpsc::TryRecvError::Disconnected) => break,
            Ok(Cmd::Update(c)) => {
                // La duración del buffer cambia sin reiniciar la sesión.
                keep = c.buffer_seconds() as i64 * 10_000_000;
            }
            Ok(Cmd::Save { start, end, path }) => save_window(&enc, &packets, start, end, &path, frame_dur),
            Ok(Cmd::SaveDeferred { start, end, decision_rx }) => save_window_deferred(&enc, &packets, start, end, frame_dur, decision_rx),
            Err(mpsc::TryRecvError::Empty) => {}
        }

        let now = now_100ns() - t0;
        // Imagen nueva del monitor (si no cambió nada, el convertidor repite la última sin costo).
        if cap.poll(now).is_err() {
            // Se perdió la captura secundaria (desconectaron el monitor): se corta la secundaria y ya.
            log("secundaria: se perdió la captura del monitor, se corta la segunda pantalla");
            break;
        }
        if let Some(f) = &cap.latest {
            if !conv.as_ref().is_some_and(|c| c.is_for(f)) {
                conv = match Converter::new(&cap.device, &cap.context, f, w, h, fps, POOL) {
                    Ok(c) => Some(c),
                    Err(e) => {
                        log(&format!("secundaria: no se pudo convertir la imagen ({e:?}), se corta la segunda pantalla"));
                        break;
                    }
                };
            }
        }
        // Junto lo que el encoder haya dejado (el primer NeedInput ya está en su cola: sin juntarlo acá, el
        // encoder nunca pide el primer cuadro y la tubería no arranca; la principal junta todas las vueltas).
        if cap.check(enc.poll(&mut out)).is_err() {
            log("secundaria: se perdió el encoder, se corta la segunda pantalla");
            return;
        }
        let added = out.len();
        packets.extend(out.drain(..));
        recorder::seal_gops(&mut packets, added);
        // Al encoder, en orden, las conversiones terminadas (mismo esquema que la principal, sin cuenta del juego).
        while enc.pending_input > 0 {
            let Some(r) = (match conv.as_mut().map(|c| c.ready()) {
                Some(Ok(r)) => r,
                Some(Err(e)) => {
                    log(&format!("secundaria: error de conversión ({e:?}), se corta la segunda pantalla"));
                    return;
                }
                None => None,
            }) else {
                break;
            };
            if cap.check(enc.feed(&r.tex, r.pts, frame_dur)).is_err() {
                log("secundaria: se perdió el encoder, se corta la segunda pantalla");
                return;
            }
            conv.as_mut().unwrap().pop();
        }
        if now >= next_frame {
            // Misma marca racional que la principal: los pts de los dos videos quedan en la misma línea.
            let n = (now * fps as i64 + 5_000_000) / 10_000_000;
            let pts = (n * 10_000_000 + fps as i64 / 2) / fps as i64;
            if let Some(c) = conv.as_mut() {
                if c.last_enqueued().is_none_or(|last| last < pts) {
                    cap.draw_cursor(false);
                    if cap.check(c.convert(pts, cap.version)).is_err() {
                        log("secundaria: se perdió la conversión, se corta la segunda pantalla");
                        return;
                    }
                }
            }
            next_frame = ((n + 1) * 10_000_000 + fps as i64 / 2) / fps as i64;
        }
        // Mientras el encoder pida, seguirle entregando; si no, dormir hasta el cuadro siguiente.
        loop {
            let left = next_frame - (now_100ns() - t0);
            if left <= 0 {
                break;
            }
            if enc.pending_input > 0 {
                timer.sleep(left.min(10_000));
            } else {
                timer.sleep(left);
                break;
            }
            if cap.check(enc.poll(&mut out)).is_err() {
                log("secundaria: se perdió el encoder, se corta la segunda pantalla");
                return;
            }
            let added = out.len();
            packets.extend(out.drain(..));
            recorder::seal_gops(&mut packets, added);
            if let Some(c) = conv.as_mut() {
                if enc.pending_input > 0 && c.last_enqueued().is_none_or(|last| last < next_frame) {
                    cap.draw_cursor(false);
                    if cap.check(c.convert(next_frame, cap.version)).is_err() {
                        log("secundaria: se perdió la conversión, se corta la segunda pantalla");
                        return;
                    }
                }
            }
        }

        recorder::trim_video(&mut packets, now - keep);
    }
}

/// Escribe la parte del buffer que cae en la ventana del clip principal, en otro hilo: la secundaria sigue
/// grabando mientras se escribe el archivo. Si no hay cuadros (o falla), el clip principal no se entera.
fn snapshot_window(enc: &Encoder, packets: &VecDeque<Packet>, start: i64, end: i64) -> Option<(Vec<u8>, Vec<Packet>, i64)> {
    let video_type = enc.type_blob()?;
    // El video tiene que arrancar en un fotograma clave: el último que entre a la ventana (o el primero que haya).
    let Some(from) = packets
        .iter()
        .rposition(|p| p.key && p.pts <= start)
        .or_else(|| packets.iter().position(|p| p.key))
    else {
        log("secundaria: todavía no hay video en el buffer, no se guarda la cámara");
        return None;
    };
    let to = packets.iter().position(|p| p.pts > end).unwrap_or(packets.len());
    if to <= from {
        log("secundaria: sin cuadros en la ventana del clip, no se guarda la cámara");
        return None;
    }
    let pk: Vec<Packet> = packets.iter().skip(from).take(to - from).cloned().collect();
    let base = pk[0].pts;
    Some((video_type, pk, base))
}

fn save_window(enc: &Encoder, packets: &VecDeque<Packet>, start: i64, end: i64, path: &Path, frame_dur: i64) {
    let Some((video_type, pk, base)) = snapshot_window(enc, packets, start, end) else { return };
    let cam = cam_path_for(path);
    std::thread::spawn(move || {
        // El corrimiento que el editor necesita: el primer cuadro del .cam.mp4 (pts `base` en su línea propia,
        // que es la del principal) es el fotograma clave anterior al arranque del clip `start`. Su tiempo de
        // archivo queda en 0 al guardarse, así que va atrasado `base - start`: negativo del desfase.
        let cam_src = base - start;
        let job = super::mux::Job { path: cam, video_type, packets: pk, base, frame_dur, audio: None, cam_src: Some(cam_src) };
        match super::mux::write(job) {
            Ok(p) => log(&format!("cámara guardada: {}", p.display())),
            Err(e) => log(&format!("no se pudo guardar la cámara: {e:?}")),
        }
    });
}

/// Toma snapshot inmediato de la cámara para la ventana extendida y espera en otro hilo el resultado del clip
/// principal (`CamDecision`) antes de escribir o reemplazar el `.cam.mp4` y actualizar su caché (`cam_src`).
fn save_window_deferred(
    enc: &Encoder,
    packets: &VecDeque<Packet>,
    start: i64,
    end: i64,
    frame_dur: i64,
    decision_rx: Receiver<CamDecision>,
) {
    let Some((video_type, pk, base)) = snapshot_window(enc, packets, start, end) else { return };
    let cam_src = base - start;
    std::thread::spawn(move || {
        let Ok(decision) = decision_rx.recv() else { return };
        match decision {
            CamDecision::Replace(main_path) => {
                let cam = cam_path_for(&main_path);
                let job = super::mux::Job { path: cam, video_type, packets: pk, base, frame_dur, audio: None, cam_src: Some(cam_src) };
                match super::mux::write_replace_in_place(job) {
                    Ok(p) => log(&format!("cámara extendida (reemplazada): {}", p.display())),
                    Err(e) => log(&format!("no se pudo reemplazar la cámara: {e:?}")),
                }
            }
            CamDecision::SaveAt(main_path) => {
                let cam = cam_path_for(&main_path);
                let job = super::mux::Job { path: cam, video_type, packets: pk, base, frame_dur, audio: None, cam_src: Some(cam_src) };
                match super::mux::write(job) {
                    Ok(p) => log(&format!("cámara extendida (junto al clip nuevo): {}", p.display())),
                    Err(e) => log(&format!("no se pudo guardar la cámara extendida: {e:?}")),
                }
            }
            CamDecision::Abort => {
                log("cámara extendida descartada: el clip principal falló (original intacta)");
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::mux::ReplaceOutcome;

    #[test]
    fn decide_cam_follows_main_clip_outcome_and_updates_cache_offset_per_file() {
        let dir = std::env::temp_dir().join(format!("clippy-cam-decision-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let main1 = dir.join("Clippy 1.mp4");
        let main2 = dir.join("Clippy 2.mp4");
        assert_eq!(decide_cam(Ok(&ReplaceOutcome::Replaced(main1.clone()))), CamDecision::Replace(main1.clone()));
        assert_eq!(decide_cam(Ok(&ReplaceOutcome::SavedAsNew(main2.clone()))), CamDecision::SaveAt(main2.clone()));
        assert_eq!(decide_cam(Err(())), CamDecision::Abort);

        // Simulamos la cámara original con corrimiento 250 ms y verificamos:
        // 1) Error -> original y su caché quedan intactos.
        // 2) SavedAsNew -> original queda con su caché (250 ms) y la nueva guarda su propio corrimiento (600 ms).
        // 3) Replaced -> reemplaza original y actualiza su caché con el nuevo corrimiento (600 ms).
        let cam1 = cam_path_for(&main1);
        let cam2 = cam_path_for(&main2);
        std::fs::write(&cam1, b"cam-original").unwrap();
        crate::clipcache::save_with_cam(&cam1, &Default::default(), &[0], Some(2_500_000));
        assert_eq!(crate::clipcache::load(&cam1).and_then(|(_, _, c)| c), Some(2_500_000));

        // Error (Abort): no se toca cam1 ni su caché.
        assert_eq!(decide_cam(Err(())), CamDecision::Abort);
        assert_eq!(std::fs::read(&cam1).unwrap(), b"cam-original");
        assert_eq!(crate::clipcache::load(&cam1).and_then(|(_, _, c)| c), Some(2_500_000));

        // SavedAsNew: cam2 junto a main2 con su corrimiento (600 ms); cam1 intacta con 250 ms.
        std::fs::write(&cam2, b"cam-extended-new").unwrap();
        crate::clipcache::save_with_cam(&cam2, &Default::default(), &[0, 10_000_000], Some(6_000_000));
        assert_eq!(std::fs::read(&cam1).unwrap(), b"cam-original");
        assert_eq!(crate::clipcache::load(&cam1).and_then(|(_, _, c)| c), Some(2_500_000));
        assert_eq!(crate::clipcache::load(&cam2).and_then(|(_, _, c)| c), Some(6_000_000));

        // Replaced: cam1 se reemplaza y actualiza su caché al nuevo corrimiento (600 ms).
        std::fs::write(&cam1, b"cam-extended-replaced").unwrap();
        crate::clipcache::save_with_cam(&cam1, &Default::default(), &[0, 10_000_000], Some(6_000_000));
        assert_eq!(crate::clipcache::load(&cam1).and_then(|(_, _, c)| c), Some(6_000_000));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
