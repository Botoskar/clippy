//! Línea de tiempo: pistas de video y de audio con sus piezas, marcadores, las ediciones y deshacer.
//!
//! Un clip entra como dos piezas unidas, la imagen en una pista de video y el sonido en una de audio:
//! se eligen, mueven, recortan, dividen, aceleran y borran juntas hasta que se las separa.
//!
//! Se pueden elegir varios clips: las acciones (eliminar, dividir, duplicar, congelar, silenciar, separar o unir
//! el audio y moverlos) valen para todos, en un solo paso de deshacer.
//!
//! Con el imán prendido, las piezas de cada pista quedan una detrás de la otra desde el inicio
//! (si dos ya se fundían, siguen igual). Apagado, cada pieza queda donde se la suelta; si se
//! superpone con otra de su pista, lo que se superponen es un fundido cruzado. Con o sin imán, dos
//! vecinas se superponen arrastrando la esquina de arriba de una hacia la otra (`fade`) o con
//! «Fundir con el siguiente» (`crossfade_next`).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::media::{self, Curve, Frame, Overlay, Ratio};

pub(super) const MIN_LEN: i64 = 2_000_000; // 0,2 s
/// Cuánto dura un cuadro congelado recién creado.
pub(super) const FREEZE_LEN: i64 = 30_000_000;
/// Cuánto dura el fundido cruzado de «Fundir con el siguiente».
pub(super) const XFADE_LEN: i64 = 5_000_000;
/// Pasos de deshacer que se guardan.
const UNDO_MAX: usize = 100;
/// Pistas de cada tipo como máximo: más no entran en la línea de tiempo.
pub(super) const MAX_TRACKS: usize = 4;

pub(super) fn push_capped(stack: &mut Vec<Snapshot>, v: Snapshot) {
    stack.push(v);
    if stack.len() > UNDO_MAX {
        stack.remove(0);
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum TrackKind {
    Video,
    Audio,
}

/// Para qué sirve una pista de video: las piezas normales, o la cámara de la segunda pantalla (que va
/// encima de todo como imagen en caja, no como capa del lienzo). Las sesiones viejas no lo guardan.
#[derive(Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub(super) enum TrackRole {
    #[default]
    Normal,
    Camera,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Piece {
    pub(super) id: u64,
    pub(super) path: PathBuf,
    /// Dónde empieza en la línea y cuánto dura ahí.
    pub(super) start: i64,
    pub(super) len: i64,
    /// Dónde empieza en el archivo.
    pub(super) src_in: i64,
    /// Cuánto del archivo pasa en cada instante de la línea (ver `media::src_at`); 0 = imagen congelada.
    pub(super) speed: f64,
    pub(super) gain: f32,
    pub(super) muted: bool,
    /// Las piezas con el mismo número (distinto de 0) están unidas: la imagen y el sonido de un clip.
    pub(super) link: u64,
    /// Cuánto tarda en aparecer desde negro (o silencio) y en irse.
    pub(super) fade_in: i64,
    pub(super) fade_out: i64,
    /// Forma del fundido de entrada y del de salida (cada uno se elige con clic derecho sobre él).
    pub(super) curves: (Curve, Curve),
    /// Cómo se ve su imagen en el lienzo (solo cuenta en las pistas de video).
    pub(super) frame: Frame,
}

impl Piece {
    pub(super) fn end(&self) -> i64 {
        self.start + self.len
    }
    pub(super) fn covers(&self, t: i64) -> bool {
        self.start <= t && t < self.end()
    }
    /// El instante del archivo que se ve o se oye en `t` de la línea.
    pub(super) fn src_at(&self, t: i64) -> i64 {
        media::src_at(self.start, self.src_in, self.speed, t)
    }
    pub(super) fn src_out(&self) -> i64 {
        self.src_at(self.end())
    }
    /// Una imagen quieta: el mismo cuadro todo el tiempo.
    pub(super) fn still(&self) -> bool {
        self.speed == 0.0
    }
    /// Cuánto dura en la línea un tramo `src` del archivo (en una imagen quieta, todo lo que se quiera).
    pub(super) fn line_len(&self, src: i64) -> i64 {
        if self.still() {
            i64::MAX / 4
        } else {
            (src as f64 / self.speed).floor() as i64
        }
    }
    pub(super) fn eff_gain(&self) -> f32 {
        if self.muted {
            0.0
        } else {
            self.gain
        }
    }
    /// Que los fundidos a negro entren en la pieza (después de recortarla).
    pub(super) fn fit_fades(&mut self) {
        self.fade_in = self.fade_in.min(self.len);
        self.fade_out = self.fade_out.min(self.len - self.fade_in);
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Track {
    pub(super) id: u64,
    pub(super) kind: TrackKind,
    /// Las pistas de video de cámara van encima de todo (ver `TrackRole`); las viejas sesiones no lo traen.
    #[serde(default)]
    pub(super) role: TrackRole,
    /// Pista de video oculta: no se ve.
    pub(super) hidden: bool,
    /// Pista de audio muda: no suena.
    pub(super) muted: bool,
    /// Ordenadas por inicio.
    pub(super) clips: Vec<Piece>,
}

impl Track {
    pub(super) fn new(id: u64, kind: TrackKind) -> Self {
        Track { id, kind, role: TrackRole::Normal, hidden: false, muted: false, clips: Vec::new() }
    }

    pub(super) fn end(&self) -> i64 {
        self.clips.iter().map(Piece::end).max().unwrap_or(0)
    }

    /// Cuánto se superpone cada pieza con la anterior y con la siguiente: sus fundidos cruzados.
    pub(super) fn overlaps(&self) -> Vec<(i64, i64)> {
        media::overlaps(&self.clips.iter().map(|p| (p.start, p.end())).collect::<Vec<_>>())
    }

    /// Cuánto se superpone cada pieza con la anterior (con el imán, eso se mantiene al cambiar un largo).
    pub(super) fn joins(&self) -> Vec<i64> {
        self.overlaps().iter().map(|f| f.0).collect()
    }

    /// Lo que hay en esta pista se oye.
    pub(super) fn sounds(&self) -> bool {
        self.kind == TrackKind::Audio && !self.muted
    }

    pub(super) fn sort(&mut self) {
        self.clips.sort_by_key(|p| p.start);
    }

    /// Con el imán: aplica `f` a las piezas y a cuánto se superpone cada una con la anterior
    /// (0 = pegadas) y las vuelve a poner una detrás de la otra desde el inicio.
    pub(super) fn reflow(&mut self, f: impl FnOnce(&mut Vec<Piece>, &mut Vec<i64>)) {
        let mut ov = self.joins();
        f(&mut self.clips, &mut ov);
        self.relayout(&ov);
    }

    /// Ubica las piezas una detrás de la otra desde el inicio, cada una superpuesta `ov` con la anterior
    /// (nunca más que la mitad de cualquiera de las dos).
    pub(super) fn relayout(&mut self, ov: &[i64]) {
        let mut end = 0;
        let mut prev = 0;
        for (i, p) in self.clips.iter_mut().enumerate() {
            let o = if i == 0 { 0 } else { ov.get(i).copied().unwrap_or(0).clamp(0, prev.min(p.len) / 2) };
            p.start = end - o;
            end = p.end();
            prev = p.len;
        }
    }

    /// Saca la pieza `i`; con el imán las siguientes se corren a ocupar su lugar.
    pub(super) fn take(&mut self, i: usize, magnet: bool) -> Piece {
        if !magnet {
            return self.clips.remove(i);
        }
        let mut p = None;
        self.reflow(|c, ov| {
            p = Some(c.remove(i));
            ov.remove(i);
            if let Some(o) = ov.get_mut(i) {
                *o = 0;
            }
        });
        p.unwrap()
    }

    /// Mete `p` donde empieza y corre lo que empieza ahí o después lo que dura `p` (con el imán, pegada a sus vecinas).
    pub(super) fn insert(&mut self, p: Piece, magnet: bool) {
        let k = self.clips.iter().filter(|c| c.start < p.start).count();
        if magnet {
            self.reflow(|c, ov| {
                c.insert(k, p);
                ov.insert(k, 0);
                if let Some(o) = ov.get_mut(k + 1) {
                    *o = 0;
                }
            });
        } else {
            for c in self.clips.iter_mut().skip(k) {
                c.start += p.len;
            }
            self.clips.insert(k, p);
        }
    }

    /// Con el imán, el lugar (entre las piezas que no cumplen `skip`) que le toca a una pieza cuyo centro cae en
    /// `center`: detrás de las que tienen el centro antes. Lo usan la barra que se ve al arrastrar y el soltar.
    pub(super) fn slot(&self, center: i64, skip: impl Fn(usize) -> bool) -> usize {
        self.clips.iter().enumerate().filter(|&(k, c)| !skip(k) && c.start + c.len / 2 < center).count()
    }

    /// Pone las piezas `run` (ordenadas por inicio): con el imán, una detrás de la otra en el lugar que le toca al
    /// centro de la primera y pegadas a sus vecinas; sin él, cada una donde dice su inicio.
    pub(super) fn put(&mut self, run: Vec<Piece>, magnet: bool) {
        if !magnet {
            self.clips.extend(run);
            self.sort();
            return;
        }
        let Some(first) = run.first() else { return };
        let k = self.slot(first.start + first.len / 2, |_| false);
        self.put_at(k, run);
    }

    /// Con el imán: mete `run` en el lugar `k`, una detrás de la otra y pegadas a sus vecinas.
    pub(super) fn put_at(&mut self, k: usize, run: Vec<Piece>) {
        let n = run.len();
        self.reflow(|c, ov| {
            c.splice(k..k, run);
            ov.splice(k..k, std::iter::repeat_n(0, n));
            if let Some(o) = ov.get_mut(k + n) {
                *o = 0;
            }
        });
    }
}

/// Cómo estaba la línea de tiempo (pistas, marcadores y proporción), para deshacer y para la sesión guardada.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Snapshot {
    tracks: Vec<Track>,
    markers: Vec<i64>,
    ratio: Option<Ratio>,
    /// Cámara de la segunda pantalla (si el clip principal tiene su `.cam.mp4`).
    cam: Option<Overlay>,
}

/// Una pieza a la que se le cambia un fundido arrastrando una esquina de arriba.
#[derive(Clone)]
pub(super) struct Faded {
    pub(super) at: (usize, usize),
    orig: Piece,
    ov: Vec<i64>,
    /// Inicio y largo de la vecina de ese lado, si la toca: la esquina cambia cuánto se funden y, pasando el
    /// borde, cuánto tarda en ir a negro. Sin vecina, solo lo segundo.
    neighbor: Option<(i64, i64)>,
    pub(super) max: i64,
}

/// Una pieza que se está recortando: dónde está y cómo estaban ella y su pista al empezar.
#[derive(Clone)]
pub(super) struct Trimmed {
    pub(super) at: (usize, usize),
    pub(super) orig: Piece,
    /// Cómo se unía cada pieza de su pista con la anterior (con el imán, eso no cambia al recortar).
    ov: Vec<i64>,
    /// Hasta dónde llega el archivo.
    pub(super) max: i64,
}

mod cam;
mod ops;
mod state;
