//! Reproducción: un reloj para la línea de tiempo y un reproductor por cada pieza que se ve o se oye
//! en ese momento (o que está por empezar): uno muestra la imagen de una pieza de video, otro hace sonar una
//! de audio. Los que se sueltan se guardan un rato para la próxima pieza del mismo archivo. Varias piezas
//! suenan juntas: Windows mezcla su audio.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use eframe::egui;

use super::media::{self, layers};
use super::player::Player;
use super::EditorApp;
use crate::i18n::{tr, trf};

/// Cuadro de 60 fps, para cuando no se sabe el fps del archivo.
pub(super) const UNKNOWN_FRAME: i64 = 166_667;
/// Mientras se reproduce, las piezas que empiezan dentro de este tiempo ya se abren y se buscan.
const PREROLL: i64 = 3_000_000;
/// Reproductores sin usar que se guardan para la próxima pieza del mismo archivo.
const IDLE_MAX: usize = 4;

/// Reproductor de una pieza (o, en `idle`, esperando otra del mismo archivo).
pub(super) struct Voice {
    piece: u64,
    pub(super) path: PathBuf,
    /// Muestra la imagen (si no, hace sonar el audio).
    video: bool,
    player: Player,
    /// Ya arrancó a la par de la línea; si no, espera quieto en el inicio de la pieza.
    live: bool,
}

/// Una imagen de la vista previa: la pieza y cuánto se ve (la de arriba de un fundido, menos de 1).
pub(super) struct Layer {
    pub(super) tex: egui::TextureHandle,
    pub(super) alpha: f32,
    src: (u64, u64),
}

impl Layer {
    /// La pieza que muestra.
    pub(super) fn piece(&self) -> u64 {
        self.src.0
    }
}

/// Lo que necesita una pieza en este momento.
struct Want {
    id: u64,
    path: PathBuf,
    video: bool,
    /// Está bajo el cursor (si no, está por empezar).
    active: bool,
    src: i64,
    gain: f32,
    speed: f64,
}

impl EditorApp {
    /// Duración de un cuadro (100 ns) de ese archivo: los clips pueden ser de 30, 60 o 120 fps.
    /// Redondeada para arriba: avanzar N cuadros cae justo pasando el borde del cuadro N, no antes.
    pub(super) fn frame_len(&self, path: &Path) -> i64 {
        let fps = self.loader.probe(path).map_or(0.0, |p| p.fps());
        if fps >= 1.0 {
            (1e7 / fps).ceil() as i64
        } else {
            UNKNOWN_FRAME
        }
    }

    /// Duración de un cuadro de la pieza que está bajo el cursor de reproducción.
    pub(super) fn frame_at_cursor(&self) -> i64 {
        self.piece_at(self.pos()).map_or(UNKNOWN_FRAME, |(ti, i)| self.frame_len(&self.tracks[ti].clips[i].path))
    }

    pub(super) fn pos(&self) -> i64 {
        // Mientras se arrastra el cursor manda el mouse: el video lo sigue con un poco de demora.
        if let Some(t) = self.scrub_t {
            return t;
        }
        self.clock.pos().clamp(0, self.total())
    }

    pub(super) fn seek(&mut self, t: i64) {
        let t = t.clamp(0, self.total());
        self.clock.set(t, self.playing);
        self.sync(true);
    }

    fn play(&mut self) {
        if self.is_empty() {
            return;
        }
        let mut t = self.pos();
        let last = self.piece_at(self.total() - 1).map_or(UNKNOWN_FRAME, |(ti, i)| self.frame_len(&self.tracks[ti].clips[i].path));
        if t >= self.total() - last {
            t = 0;
        }
        self.playing = true;
        self.clock.set(t, true);
        self.sync(true);
    }

    pub(super) fn pause(&mut self) {
        let pos = self.pos();
        self.playing = false;
        super::library::clear_playback_active();
        self.clock.set(pos, false);
        for v in &self.voices {
            v.player.pause();
        }
        if let Some((_, p)) = self.cam_voice.as_ref() {
            p.pause();
        }
    }

    pub(super) fn toggle_play(&mut self) {
        if self.playing {
            self.pause();
        } else {
            self.play();
        }
    }

    /// En cada cuadro: frenar al final y acomodar los reproductores a lo que hay bajo el cursor.
    pub(super) fn tick(&mut self) {
        if self.playing && self.pos() >= self.total() {
            self.pause();
        }
        // Señal de reproducción para los hilos de fondo (onda y tira): se renueva en cada cuadro mientras
        // se reproduce y se apaga al pausar o terminar; si la ventana deja de marcar, vence sola.
        if self.playing {
            super::library::touch_playback_active();
        } else {
            super::library::clear_playback_active();
        }
        self.sync(false);
    }

    /// Abre, ubica y suelta reproductores según lo que se ve y se oye en el cursor (y lo que está por
    /// empezar); pone el volumen de cada uno con sus fundidos y anota qué muestra la vista previa.
    /// `reseek`: el cursor saltó, todos se vuelven a buscar.
    fn sync(&mut self, reseek: bool) {
        let t = self.pos();
        let playing = self.playing;
        // Lo mismo que se exporta: las pistas de video visibles y lo que suena, con sus fundidos.
        let edit = self.edit();
        let mut want = Vec::new();
        let lists = edit.video.iter().map(|l| (l, true)).chain(edit.audio.iter().map(|l| (l, false)));
        for (list, video) in lists {
            for c in list {
                let active = c.covers(t);
                if !active && !(playing && c.start > t && c.start - t < PREROLL) {
                    continue;
                }
                if !video && (c.gain <= 0.0 || !self.has_audio(&c.path)) {
                    continue;
                }
                let gain = if !video && active { c.gain_at(t) } else { 0.0 };
                let src = if active { c.src_at(t) } else { c.src_in };
                want.push(Want { id: c.id, path: c.path.clone(), video, active, src, gain, speed: c.speed });
            }
        }

        // Soltar lo que ya no hace falta.
        let mut i = 0;
        while i < self.voices.len() {
            if want.iter().any(|w| w.id == self.voices[i].piece) {
                i += 1;
                continue;
            }
            let v = self.voices.remove(i);
            v.player.pause();
            v.player.clear_cache();
            self.idle.push(v);
        }
        if self.idle.len() > IDLE_MAX {
            self.idle.drain(..self.idle.len() - IDLE_MAX);
        }

        for w in want {
            let (vi, fresh) = match self.voices.iter().position(|v| v.piece == w.id) {
                Some(i) => (i, false),
                None => {
                    let reuse = self.idle.iter().position(|v| v.path == w.path && v.video == w.video);
                    let mut v = match reuse {
                        Some(k) => {
                            let v = self.idle.remove(k);
                            // Un aviso del uso anterior no debe aparecer en esta pieza.
                            v.player.clear_error();
                            v
                        }
                        None => {
                            let Some(pr) = self.loader.probe(&w.path) else { continue };
                            let player = Player::open(w.path.clone(), &pr, self.ctx.clone(), w.video);
                            Voice { piece: 0, path: w.path.clone(), video: w.video, player, live: false }
                        }
                    };
                    v.piece = w.id;
                    self.voices.push(v);
                    (self.voices.len() - 1, true)
                }
            };
            let v = &mut self.voices[vi];
            v.player.set_speed(w.speed);
            if fresh || reseek || (v.live && !w.active) {
                v.player.seek(w.src);
                if w.active && playing {
                    if !v.player.playing() {
                        v.player.play();
                    }
                } else {
                    v.player.pause();
                }
                v.live = w.active;
            } else if w.active && !v.live {
                // Llegó su momento: ya está buscada en el inicio de la pieza.
                if playing {
                    v.player.play();
                }
                v.live = true;
            }
            v.player.set_gain(w.gain);
        }

        // Vista previa: las capas que se ven en el cursor, de abajo hacia arriba sobre negro.
        let shown: Vec<(u64, f32)> = layers(&edit.video, t).into_iter().map(|(ti, i, a)| (edit.video[ti][i].id, a)).collect();
        // Al llegar al final queda la última imagen.
        if !shown.is_empty() || t < self.total() {
            self.shown = shown;
        }
        // La cámara de la segunda pantalla (si hay y toca): busca en su .cam.mp4 el cuadro del cursor.
        self.cam_tick(reseek, &edit);
    }

    pub(super) fn update_texture(&mut self) {
        if self.is_empty() {
            self.layers.clear();
            return;
        }
        self.layers.truncate(self.shown.len());
        for (k, &(id, alpha)) in self.shown.iter().enumerate() {
            let Some(v) = self.voices.iter().find(|v| v.piece == id) else { continue };
            let gen = v.player.shared.gen.load(Ordering::Acquire);
            if v.player.shared.frame_gen.load(Ordering::Acquire) < v.player.latest_seek_gen() {
                continue;
            }
            let src = (id, gen);
            if let Some(l) = self.layers.get_mut(k) {
                l.alpha = alpha;
                if l.src == src {
                    continue;
                }
            }
            let Some(img) = v.player.shared.frame.lock().unwrap().clone() else { continue };
            let n = self.layers.len();
            match self.layers.get_mut(k) {
                Some(l) => {
                    l.tex.set(img, egui::TextureOptions::LINEAR);
                    l.src = src;
                }
                None if k == n => {
                    let tex = self.ctx.load_texture(format!("preview{k}"), img, egui::TextureOptions::LINEAR);
                    self.layers.push(Layer { tex, alpha, src });
                }
                None => {}
            }
        }
    }

    /// La cámara en el tiempo del cursor: qué pieza de la pista de cámara lo cubre y en qué instante de su
    /// `.cam.mp4` sale de `cam_info`, lo mismo que usa la exportación (sus huecos y recortes mandan).
    /// Abre su reproductor si hace falta (el archivo de la pieza), busca y publica su cuadro en `cam_layer`,
    /// con la opacidad de sus fundidos en `cam_alpha`. Mismo reloj que el principal, sin sonido propio. Si en
    /// este instante no se ve, suelta el cuadro anterior. Al cruzar a otra pieza reabre (o rebusca, si
    /// comparten archivo); si nada cambió, no se toca el reproductor. `edit` es el mismo que ya armó `sync`
    /// (no se vuelve a construir por cada cuadro).
    fn cam_tick(&mut self, reseek: bool, edit: &media::Edit) {
        let t = self.pos();
        self.cam_alpha = 1.0;
        self.cam_warn = None;
        let Some((_, c, src)) = media::cam_info(edit, t) else {
            self.cam_alpha = 0.0;
            if edit.cam_clips.is_empty() {
                // Sin ninguna pieza de cámara, el reproductor no hace falta: se suelta el archivo.
                self.cam_voice = None;
            } else if let Some((_, pr)) = self.cam_voice.as_mut() {
                pr.pause();
            }
            self.cam_layer = None;
            self.cam_seeked = None;
            // Sin cámara en este instante no hay error vigente: si vuelve a verse, se reintenta.
            self.cam_error = None;
            self.cam_warn = None;
            self.cam_warn_of = None;
            return;
        };
        self.cam_alpha = c.alpha(t);
        // El archivo de la pieza de cámara (el mismo puede acompañar a varias piezas).
        let cam = c.path.clone();
        if self.cam_voice.as_ref().is_none_or(|(p, _)| p != &cam) {
            // Ya avisó que este archivo no se deja abrir: no reintentar en cada cuadro.
            if self.cam_error.as_ref().is_some_and(|(bad, _)| bad == &cam) {
                return;
            }
            if !cam.exists() {
                // Se lo llevaron o se borró desde que se creó la pista: aviso claro, distinto del de apertura.
                let name = cam.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                crate::log::log(&format!("cámara: no está el archivo {}", cam.display()));
                let msg = trf!(
                    "No se encontró el archivo de la segunda pantalla ({name}).",
                    "Couldn't find the second screen file ({name}).",
                    "Não foi encontrado o arquivo da segunda tela ({name})."
                );
                self.cam_error = Some((cam, msg));
                if let Some((_, pr)) = self.cam_voice.as_mut() {
                    pr.pause();
                }
                self.cam_layer = None;
                return;
            }
            let Some(cpr) = self.loader.probe(&cam) else {
                let name = cam.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                crate::log::log(&format!("cámara: no se pudo abrir {}", cam.display()));
                let msg = trf!(
                    "No se pudo abrir la cámara ({name}).",
                    "Couldn't open the camera ({name}).",
                    "Não foi possível abrir a câmera ({name})."
                );
                self.cam_error = Some((cam, msg));
                if let Some((_, pr)) = self.cam_voice.as_mut() {
                    pr.pause();
                }
                self.cam_layer = None;
                return;
            };
            let player = Player::open(cam.clone(), &cpr, self.ctx.clone(), true);
            player.pause();
            self.cam_voice = Some((cam.clone(), player));
            self.cam_layer = None;
            self.cam_seeked = None;
        }
        // La apertura del reproductor falla en su hilo: el error aparece acá, se avisa una sola vez.
        let err = self.cam_voice.as_ref().and_then(|(_, p)| p.shared.error.lock().unwrap().clone());
        if let Some(e) = err {
            let name = cam.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            crate::log::log(&format!("cámara: no se pudo decodificar {}: {e}", cam.display()));
            let msg = trf!(
                "No se pudo decodificar la cámara ({name}): {e}",
                "Couldn't decode the camera ({name}): {e}",
                "Não foi possível decodificar a câmera ({name}): {e}"
            );
            self.cam_error = Some((cam, msg));
            self.cam_voice = None;
            self.cam_layer = None;
            return;
        }
        self.cam_error = None;
        // Sincronización aproximada: la caché del .cam que acompaña a la pieza principal de este instante no
        // dice el corrimiento que anotó la grabadora (la pieza quedó alineada sin él). Se avisa mientras se
        // ve esa pieza: se mira una sola vez por pieza, no en cada cuadro (cam_path y cam_src leen archivos).
        if self.cam_warn_of != Some(c.id) {
            self.cam_warn_of = Some(c.id);
            self.cam_warn = None;
            let main = edit.video.iter().flatten().find(|m| m.covers(t) && media::cam_path(&m.path).as_deref() == Some(cam.as_path()));
            if let Some(m) = main {
                if self.loader.cam_src(&m.path).is_none() {
                    self.cam_warn = Some(
                        tr!(
                            "La segunda pantalla está sincronizada de forma aproximada: la grabadora no anotó su corrimiento.",
                            "The second screen is only roughly in sync: the recorder didn't note its offset.",
                            "A segunda tela está aproximadamente sincronizada: a gravadora não anotou o deslocamento."
                        )
                        .into(),
                    );
                }
            }
        }
        let Some((_, player)) = &mut self.cam_voice else { return };
        // A la velocidad de la pieza: la cámara dura lo mismo que el principal en la línea.
        player.set_speed(c.speed);
        // El instante del archivo de la cámara que toca en `t`, con su corrimiento ya adentro.
        let src = src.clamp(0, player.duration);
        // Buscar solo si cambia el tramo, el cursor salta o (en pausa) se movió: en marcha sigue su
        // reloj, que arrancó en el mismo t0 que el principal; quieta, no se repite la misma búsqueda.
        let frame_idx = src / player.frame_dur.max(1);
        let new_piece = self.cam_seeked.is_none_or(|(id, _)| id != c.id);
        let same_frame = self.cam_seeked == Some((c.id, frame_idx));
        let need_seek = new_piece || (self.playing && reseek) || (!self.playing && !same_frame);
        if need_seek {
            player.seek(src);
            self.cam_seeked = Some((c.id, frame_idx));
            if self.playing {
                if !player.playing() {
                    player.play();
                }
            } else {
                player.pause();
            }
        } else if !self.playing && player.playing() {
            player.pause();
        }
        let gen = player.shared.gen.load(Ordering::Acquire);
        let fresh = player.shared.frame_gen.load(Ordering::Acquire) >= player.latest_seek_gen();
        let need = fresh && self.cam_layer.as_ref().is_none_or(|(_, g)| *g != gen);
        if need {
            if let Some(img) = player.shared.frame.lock().unwrap().clone() {
                match &mut self.cam_layer {
                    Some((tex, g)) => {
                        tex.set(img, egui::TextureOptions::LINEAR);
                        *g = gen;
                    }
                    None => {
                        let tex = self.ctx.load_texture("cam", img, egui::TextureOptions::LINEAR);
                        self.cam_layer = Some((tex, gen));
                    }
                }
            }
        }
    }

    /// El error del reproductor de lo que se está mostrando, si no pudo abrir el archivo.
    pub(super) fn preview_error(&self) -> Option<String> {
        let &(id, _) = self.shown.last()?;
        self.voices.iter().find(|v| v.piece == id).and_then(|v| v.player.shared.error.lock().unwrap().clone())
    }

    /// Suelta los reproductores de esos archivos (que los tienen abiertos), para poder moverlos o borrarlos.
    pub(super) fn release_files(&mut self, paths: &[PathBuf]) {
        self.voices.retain(|v| !paths.contains(&v.path));
        self.idle.retain(|v| !paths.contains(&v.path));
        if self.cam_voice.as_ref().is_some_and(|(p, _)| paths.contains(p)) {
            self.cam_voice = None;
            self.cam_layer = None;
            self.cam_seeked = None;
        }
    }

    pub(super) fn step(&mut self, dt: i64) {
        if self.playing {
            self.pause();
        }
        let t = self.pos() + dt;
        self.seek(t);
    }

    #[cfg(feature = "devtools")]
    pub(super) fn test_main_gen(&self) -> Option<u64> {
        let &(id, _) = self.shown.last()?;
        let v = self.voices.iter().find(|v| v.piece == id)?;
        Some(v.player.shared.gen.load(Ordering::Acquire))
    }

    #[cfg(feature = "devtools")]
    pub(super) fn test_cam_gen(&self) -> Option<u64> {
        let (_, p) = self.cam_voice.as_ref()?;
        Some(p.shared.gen.load(Ordering::Acquire))
    }

    #[cfg(feature = "devtools")]
    pub(super) fn test_main_state(&self) -> Option<(u64, u64, u64, i64)> {
        let &(id, _) = self.shown.last()?;
        let v = self.voices.iter().find(|v| v.piece == id)?;
        let p = &v.player;
        Some((p.shared.gen.load(Ordering::Acquire), p.shared.frame_gen.load(Ordering::Acquire), p.latest_seek_gen(), p.shared.frame_ts.load(Ordering::Acquire)))
    }

    #[cfg(feature = "devtools")]
    pub(super) fn test_cam_state(&self) -> Option<(u64, u64, u64, i64)> {
        let (_, p) = self.cam_voice.as_ref()?;
        Some((p.shared.gen.load(Ordering::Acquire), p.shared.frame_gen.load(Ordering::Acquire), p.latest_seek_gen(), p.shared.frame_ts.load(Ordering::Acquire)))
    }
}
