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

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::i18n::{tr, trf};
use super::library;
use super::media::{self, Clip, Curve, Edit, Frame, Overlay, Ratio};
use super::EditorApp;

pub(super) const MIN_LEN: i64 = 2_000_000; // 0,2 s
/// Cuánto dura un cuadro congelado recién creado.
const FREEZE_LEN: i64 = 30_000_000;
/// Cuánto dura el fundido cruzado de «Fundir con el siguiente».
const XFADE_LEN: i64 = 5_000_000;
/// Pasos de deshacer que se guardan.
const UNDO_MAX: usize = 100;
/// Pistas de cada tipo como máximo: más no entran en la línea de tiempo.
pub(super) const MAX_TRACKS: usize = 4;

fn push_capped(stack: &mut Vec<Snapshot>, v: Snapshot) {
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
    fn line_len(&self, src: i64) -> i64 {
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
    fn fit_fades(&mut self) {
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
    fn joins(&self) -> Vec<i64> {
        self.overlaps().iter().map(|f| f.0).collect()
    }

    /// Lo que hay en esta pista se oye.
    pub(super) fn sounds(&self) -> bool {
        self.kind == TrackKind::Audio && !self.muted
    }

    fn sort(&mut self) {
        self.clips.sort_by_key(|p| p.start);
    }

    /// Con el imán: aplica `f` a las piezas y a cuánto se superpone cada una con la anterior
    /// (0 = pegadas) y las vuelve a poner una detrás de la otra desde el inicio.
    fn reflow(&mut self, f: impl FnOnce(&mut Vec<Piece>, &mut Vec<i64>)) {
        let mut ov = self.joins();
        f(&mut self.clips, &mut ov);
        self.relayout(&ov);
    }

    /// Ubica las piezas una detrás de la otra desde el inicio, cada una superpuesta `ov` con la anterior
    /// (nunca más que la mitad de cualquiera de las dos).
    fn relayout(&mut self, ov: &[i64]) {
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
    fn take(&mut self, i: usize, magnet: bool) -> Piece {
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
    fn insert(&mut self, p: Piece, magnet: bool) {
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
    fn put(&mut self, run: Vec<Piece>, magnet: bool) {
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
    fn put_at(&mut self, k: usize, run: Vec<Piece>) {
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
    max: i64,
}

/// Una pieza que se está recortando: dónde está y cómo estaban ella y su pista al empezar.
#[derive(Clone)]
pub(super) struct Trimmed {
    pub(super) at: (usize, usize),
    pub(super) orig: Piece,
    /// Cómo se unía cada pieza de su pista con la anterior (con el imán, eso no cambia al recortar).
    ov: Vec<i64>,
    /// Hasta dónde llega el archivo.
    max: i64,
}

impl EditorApp {
    pub(super) fn total(&self) -> i64 {
        self.tracks.iter().map(Track::end).max().unwrap_or(0)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.tracks.iter().all(|t| t.clips.is_empty())
    }

    /// Como recién abierto: sin piezas, marcadores ni proporción elegida (una edición nueva no cambiaría nada).
    pub(super) fn is_blank(&self) -> bool {
        self.is_empty() && self.markers.is_empty() && self.ratio.is_none()
    }

    /// Pista y lugar de la pieza `id`.
    pub(super) fn find(&self, id: u64) -> Option<(usize, usize)> {
        self.tracks.iter().enumerate().find_map(|(ti, t)| t.clips.iter().position(|p| p.id == id).map(|i| (ti, i)))
    }

    /// Los clips elegidos, cada uno con su pareja si está unido (como `group`), en el orden de las pistas.
    pub(super) fn selected_groups(&self) -> Vec<Vec<(usize, usize)>> {
        let mut out: Vec<Vec<(usize, usize)>> = Vec::new();
        for (ti, t) in self.tracks.iter().enumerate() {
            for (i, p) in t.clips.iter().enumerate() {
                if self.selected.contains(&p.id) && !out.iter().any(|g| g.contains(&(ti, i))) {
                    out.push(self.group(p.id));
                }
            }
        }
        out
    }

    /// Todas las piezas elegidas, con sus parejas, ordenadas por pista y lugar.
    pub(super) fn selection(&self) -> Vec<(usize, usize)> {
        let mut v = self.selected_groups().concat();
        v.sort_unstable();
        v
    }

    /// La pieza elegida, si hay un solo clip elegido (su pareja va con ella).
    pub(super) fn single(&self) -> Option<(usize, usize)> {
        match self.selected_groups().as_slice() {
            [g] => g.iter().copied().find(|&(ti, i)| self.selected.contains(&self.tracks[ti].clips[i].id)),
            _ => None,
        }
    }

    /// Elige solo la pieza `id` (con su pareja).
    pub(super) fn select_only(&mut self, id: u64) {
        self.selected = BTreeSet::from([id]);
    }

    /// Suma la pieza `id` (con su pareja) a lo elegido o, si ya estaba, la saca.
    pub(super) fn toggle_selected(&mut self, id: u64) {
        let Some((ti, i)) = self.find(id) else { return };
        if self.is_selected(&self.tracks[ti].clips[i]) {
            for (tj, j) in self.group(id) {
                self.selected.remove(&self.tracks[tj].clips[j].id);
            }
        } else {
            self.selected.insert(id);
        }
    }

    /// Elige todas las piezas de la línea de tiempo.
    pub(super) fn select_all(&mut self) {
        self.selected = self.tracks.iter().flat_map(|t| t.clips.iter().map(|p| p.id)).collect();
    }

    /// La pieza `id` y, si está unida, su pareja de la otra pista: lo que se edita junto.
    pub(super) fn group(&self, id: u64) -> Vec<(usize, usize)> {
        let Some((ti, i)) = self.find(id) else { return Vec::new() };
        let link = self.tracks[ti].clips[i].link;
        if link == 0 {
            return vec![(ti, i)];
        }
        let mut g = Vec::new();
        for (tj, t) in self.tracks.iter().enumerate() {
            g.extend(t.clips.iter().enumerate().filter(|(_, p)| p.link == link).map(|(j, _)| (tj, j)));
        }
        g
    }

    /// La pieza está elegida, o unida a una elegida.
    pub(super) fn is_selected(&self, p: &Piece) -> bool {
        self.selected.contains(&p.id) || (p.link != 0 && self.tracks.iter().flat_map(|t| &t.clips).any(|c| c.link == p.link && self.selected.contains(&c.id)))
    }

    /// La pieza que se ve (o se oye) en `t`: la de más arriba en la línea de tiempo.
    pub(super) fn piece_at(&self, t: i64) -> Option<(usize, usize)> {
        self.display_order().into_iter().find_map(|ti| self.tracks[ti].clips.iter().rposition(|p| p.covers(t)).map(|i| (ti, i)))
    }

    /// Pistas en el orden en que se ven, de arriba hacia abajo: las de video de la última a la primera
    /// (la de más arriba tapa a las de abajo) y después las de audio.
    pub(super) fn display_order(&self) -> Vec<usize> {
        let of = |k: TrackKind| (0..self.tracks.len()).filter(move |&i| self.tracks[i].kind == k);
        of(TrackKind::Video).rev().chain(of(TrackKind::Audio)).collect()
    }

    pub(super) fn count(&self, kind: TrackKind) -> usize {
        self.tracks.iter().filter(|t| t.kind == kind).count()
    }

    /// "Video 2", "Audio 1": el número entre las pistas de su tipo. La pista de la cámara además dice su
    /// rol ("Video 2 · Cámara"), para que se entienda que ahí va el PiP de la segunda pantalla.
    pub(super) fn track_name(&self, ti: usize) -> String {
        let t = &self.tracks[ti];
        let k = t.kind;
        let n = self.tracks[..=ti].iter().filter(|t| t.kind == k).count();
        let name = match k {
            TrackKind::Video => trf!("Video {n}", "Video {n}", "Vídeo {n}"),
            TrackKind::Audio => trf!("Audio {n}", "Audio {n}", "Áudio {n}"),
        };
        if t.role == TrackRole::Camera {
            format!("{name}{}", tr!(" · Cámara", " · Camera", " · Câmera"))
        } else {
            name
        }
    }

    pub(super) fn has_audio(&self, path: &Path) -> bool {
        self.loader.probe(path).is_some_and(|p| p.audio.is_some())
    }

    fn new_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    /// La primera pista de ese tipo; si no hay, una nueva.
    fn first_track(&mut self, kind: TrackKind) -> usize {
        if let Some(ti) = self.tracks.iter().position(|t| t.kind == kind) {
            return ti;
        }
        let id = self.new_id();
        self.tracks.push(Track::new(id, kind));
        self.tracks.len() - 1
    }

    /// Cómo está la línea ahora.
    pub(super) fn snapshot(&self) -> Snapshot {
        Snapshot { tracks: self.tracks.clone(), markers: self.markers.clone(), ratio: self.ratio, cam: self.cam.clone() }
    }

    /// Guarda cómo estaba la línea (`before`) para poder deshacer el cambio que se hizo o se va a hacer.
    pub(super) fn record(&mut self, before: Snapshot) {
        self.save_soon();
        push_capped(&mut self.undo, before);
        self.redo.clear();
    }

    /// Como `record`, para un cambio que solo tocó las pistas (`before`).
    pub(super) fn record_undo(&mut self, before: Vec<Track>) {
        let s = Snapshot { tracks: before, ..self.snapshot() };
        self.record(s);
    }

    /// Como `record`, para un cambio que solo movió marcadores (`before`).
    pub(super) fn record_markers(&mut self, before: Vec<i64>) {
        if before != self.markers {
            let s = Snapshot { markers: before, ..self.snapshot() };
            self.record(s);
        }
    }

    pub(super) fn push_undo(&mut self) {
        self.record(self.snapshot());
    }

    fn restore(&mut self, s: Snapshot) -> Snapshot {
        let now = self.snapshot();
        self.tracks = s.tracks;
        self.markers = s.markers;
        self.ratio = s.ratio;
        self.cam = s.cam;
        now
    }

    /// Vuelve a la línea `s` guardada (al abrir el editor), sin pasar por deshacer: los números nuevos siguen a los suyos.
    pub(super) fn reopen(&mut self, s: Snapshot) {
        self.restore(s);
        let ids = self.tracks.iter().flat_map(|t| std::iter::once(t.id).chain(t.clips.iter().flat_map(|p| [p.id, p.link])));
        self.next_id = ids.fold(self.next_id, u64::max);
        self.migrate_cam();
    }

    /// Pasa una sesión vieja a la pista de cámara de verdad: cada tramo visible del overlay se cruzaba con las
    /// piezas de video que tienen su `.cam.mp4` al lado y cada cruce se vuelve una pieza de la pista Camera,
    /// con el corrimiento anotado por la grabadora adentro de su `src_in` (si la pieza principal está
    /// reordenada o recortada, lo mismo queda la cámara). Los tramos se limpian: una sesión migrada no vuelve
    /// a migrar. Una sesión sin cámara no cambia nada (la pista, si algún día la hay, nace oculta).
    fn migrate_cam(&mut self) {
        let Some(ov) = self.cam.clone() else { return };
        if ov.visible.is_empty() {
            return;
        }
        if let Some(o) = &mut self.cam {
            o.visible.clear();
        }
        // Ya hay pista de cámara: sus piezas son la verdad, no se toca nada más.
        if self.cam_track().is_some() {
            return;
        }
        let mut clips: Vec<Piece> = Vec::new();
        // Las piezas de video normales primero (después se piden números y se mira la caché).
        let mains: Vec<Piece> = self
            .tracks
            .iter()
            .filter(|t| t.kind == TrackKind::Video && t.role == TrackRole::Normal)
            .flat_map(|t| t.clips.iter().cloned())
            .collect();
        for p in &mains {
            let Some(cam) = media::cam_path(&p.path) else { continue };
            let off = self.loader.cam_src(&p.path).unwrap_or(0);
            for &(a, b) in &ov.visible {
                let (i, j) = (a.max(p.start), b.min(p.end()));
                if j - i < MIN_LEN {
                    continue;
                }
                clips.push(Piece {
                    id: self.new_id(),
                    path: cam.clone(),
                    start: i,
                    len: j - i,
                    src_in: p.src_at(i) + off,
                    speed: p.speed,
                    gain: 1.0,
                    muted: false,
                    link: 0,
                    fade_in: 0,
                    fade_out: 0,
                    curves: (Curve::Even, Curve::Even),
                    frame: Frame::default(),
                });
            }
        }
        if !clips.is_empty() {
            let mut track = Track::new(self.new_id(), TrackKind::Video);
            track.role = TrackRole::Camera;
            track.clips = clips;
            // Visible: en la sesión vieja la cámara se veía en esos tramos.
            let at = self.tracks.iter().rposition(|t| t.kind == TrackKind::Video).map_or(0, |i| i + 1);
            self.tracks.insert(at, track);
        }
    }

    /// Empieza una edición nueva: la línea de tiempo vacía, sin marcadores y con la proporción del primer clip.
    /// Se puede deshacer.
    pub(super) fn new_edit(&mut self) {
        if self.is_blank() {
            return;
        }
        self.push_undo();
        let (v, a) = (self.new_id(), self.new_id());
        self.tracks = vec![Track::new(v, TrackKind::Video), Track::new(a, TrackKind::Audio)];
        self.markers.clear();
        self.ratio = None;
        self.cam = None;
        self.selected.clear();
        self.zoom = 1.0;
        self.zoom_to = None;
        self.set_scroll = Some(0.0);
        self.after_edit(0);
    }

    pub(super) fn undo(&mut self) {
        if let Some(prev) = self.undo.pop() {
            let pos = self.pos();
            let now = self.restore(prev);
            self.redo.push(now);
            self.after_edit(pos);
        }
    }

    pub(super) fn redo(&mut self) {
        if let Some(next) = self.redo.pop() {
            let pos = self.pos();
            let now = self.restore(next);
            push_capped(&mut self.undo, now);
            self.after_edit(pos);
        }
    }

    /// Quita de la línea, y de lo que se puede deshacer, las piezas de archivos que ya no existen (`gone`).
    pub(super) fn forget_files(&mut self, gone: &[PathBuf]) {
        let magnet = self.prefs.magnet;
        for t in &mut self.tracks {
            for i in (0..t.clips.len()).rev() {
                if gone.contains(&t.clips[i].path) {
                    // En la pista de cámara el imán nunca corre: sus huecos son a propósito.
                    t.take(i, magnet && t.role != TrackRole::Camera);
                }
            }
        }
        for s in self.undo.iter_mut().chain(self.redo.iter_mut()) {
            for t in &mut s.tracks {
                t.clips.retain(|p| !gone.contains(&p.path));
            }
        }
        let pos = self.pos();
        self.after_edit(pos);
    }

    /// Un archivo cambió de lugar (`from` -> `to`): las piezas que lo usan lo siguen. Su cámara (el `.cam.mp4`
    /// que lo acompaña y se movió con él) también, en las pistas y en el historial.
    pub(super) fn moved_file(&mut self, from: &Path, to: &Path) {
        // `cam_pair` va de un principal a su .cam (al revés devolvería el principal: no es lo que se movió).
        let (cam_from, cam_to) = if library::is_cam(from) {
            (None, None)
        } else {
            (Some(library::cam_pair(from)), Some(library::cam_pair(to)))
        };
        let fix = |t: &mut Vec<Track>| {
            for p in t.iter_mut().flat_map(|t| t.clips.iter_mut()) {
                if p.path == from {
                    p.path = to.to_path_buf();
                } else if cam_from.as_ref().is_some_and(|c| p.path == *c) {
                    p.path = cam_to.clone().unwrap_or_default();
                }
            }
        };
        fix(&mut self.tracks);
        for s in self.undo.iter_mut().chain(self.redo.iter_mut()) {
            fix(&mut s.tracks);
        }
        let pos = self.pos();
        self.after_edit(pos);
    }

    /// Cómo entra un clip entero en `start`: su imagen y, si tiene, su sonido (sin número ni unión todavía).
    /// None si no se puede leer o es demasiado corto.
    fn clip_pieces(&self, path: &Path, start: i64) -> Option<(Piece, Option<Piece>)> {
        let pr = self.loader.probe(path).filter(|pr| pr.duration > MIN_LEN)?;
        let p = Piece {
            id: 0,
            path: path.to_path_buf(),
            start,
            len: pr.duration,
            src_in: 0,
            speed: 1.0,
            gain: 1.0,
            muted: false,
            link: 0,
            fade_in: 0,
            fade_out: 0,
            curves: (Curve::Linear, Curve::Linear),
            frame: Frame::default(),
        };
        let a = pr.audio.is_some().then(|| Piece { curves: (Curve::Even, Curve::Even), ..p.clone() });
        Some((p, a))
    }

    /// Agrega el clip al final de la primera pista de video, con su sonido unido en la primera de audio.
    /// Si tiene su `.cam.mp4` al lado, su cámara entra a la pista Camera (oculta, como si no estuviera).
    pub(super) fn add_to_timeline(&mut self, path: &Path) {
        let Some((mut p, a)) = self.clip_pieces(path, 0) else { return };
        self.push_undo();
        let vt = self.first_track(TrackKind::Video);
        let start = self.tracks[vt].end();
        p.id = self.new_id();
        p.start = start;
        if let Some(a) = a {
            p.link = self.new_id();
            let a = Piece { id: self.new_id(), start, link: p.link, ..a };
            let at = self.first_track(TrackKind::Audio);
            self.tracks[at].put(vec![a], false);
        }
        self.select_only(p.id);
        self.tracks[vt].clips.push(p.clone());
        self.add_cam_for(&p);
        self.loader.want_strip(path);
        self.after_edit(start);
        self.message = None;
    }

    /// Las piezas de los videos `paths` (de la biblioteca) soltados en `start`, uno detrás del otro: la imagen va a la
    /// pista `vt` y el sonido a `at` (None: todavía no hay pista de audio). Es lo que se ve mientras se arrastran sobre
    /// la línea de tiempo y lo que suelta `drop_videos`. Cada una con su pista; la imagen y el sonido de un mismo
    /// video, seguidos.
    pub(super) fn arrivals(&self, paths: &[PathBuf], start: i64, vt: usize, at: Option<usize>) -> Vec<(usize, Piece)> {
        let mut t = start.max(0);
        let mut v = Vec::new();
        for (k, path) in paths.iter().enumerate() {
            let Some((p, a)) = self.clip_pieces(path, t) else { continue };
            t = p.end();
            // Para dibujar: la imagen y el sonido de un video comparten la unión (así el sonido no repite la etiqueta).
            let link = k as u64 + 1;
            v.push((vt, Piece { link: if a.is_some() { link } else { 0 }, ..p }));
            if let (Some(a), Some(at)) = (a, at) {
                v.push((at, Piece { link, ..a }));
            }
        }
        v
    }

    /// Suelta los videos `paths` de la biblioteca en `start` (ver `arrivals`), con la misma regla que al mover una
    /// pieza (`drop_piece`): con el imán, la primera de cada pista en el lugar que le toca a su centro y cada una de
    /// las demás detrás de la anterior; sin él, donde se ven. Se deshacen de una vez. Queda elegida la primera
    /// imagen. Devuelve cada pieza nueva y dónde se veía en la línea antes de soltarla.
    pub(super) fn drop_videos(&mut self, paths: &[PathBuf], start: i64, vt: usize, at: Option<usize>) -> Vec<(u64, i64)> {
        if self.arrivals(paths, start, vt, at).is_empty() {
            return Vec::new();
        }
        self.push_undo();
        // Sin pista de audio, el sonido va a una nueva (como con «+»).
        let at = at.or_else(|| paths.iter().any(|p| self.has_audio(p)).then(|| self.first_track(TrackKind::Audio)));
        let arrivals = self.arrivals(paths, start, vt, at);
        let magnet = self.prefs.magnet;
        let mut ids = Vec::new();
        // La última pieza que llegó a cada pista, y la unión de cada video.
        let mut last: Vec<(usize, u64)> = Vec::new();
        let mut links: Vec<(u64, u64)> = Vec::new();
        for (ti, mut p) in arrivals {
            p.id = self.new_id();
            ids.push((p.id, p.start));
            let want = match last.iter().find(|l| l.0 == ti).and_then(|l| self.find(l.1)) {
                // Su centro justo pasando el de la anterior: con el imán queda pegada detrás de ella.
                Some((tj, j)) if magnet => {
                    let q = &self.tracks[tj].clips[j];
                    q.start + q.len / 2 + 1 - p.len / 2
                }
                _ => p.start,
            };
            if p.link != 0 {
                let id = match links.iter().find(|l| l.0 == p.link) {
                    Some(l) => l.1,
                    None => {
                        let id = self.new_id();
                        links.push((p.link, id));
                        id
                    }
                };
                p.link = id;
            }
            // Entra al final de su pista, suelta (sacarla de ahí no corre nada) y `drop_piece` la ubica.
            let (id, link) = (p.id, p.link);
            p.start = self.tracks[ti].end();
            p.link = 0;
            self.tracks[ti].clips.push(p);
            self.drop_piece(id, ti, want);
            if let Some((tj, j)) = self.find(id) {
                self.tracks[tj].clips[j].link = link;
            }
            last.retain(|l| l.0 != ti);
            last.push((ti, id));
        }
        let first = ids.first().map_or(0, |n| n.0);
        self.select_only(first);
        // Las cámaras de los videos que tienen su `.cam.mp4`, alineadas con cada pieza nueva (ocultas).
        for (id, _) in &ids {
            let at = self.find(*id).filter(|(tj, _)| self.tracks[*tj].kind == TrackKind::Video && self.tracks[*tj].role == TrackRole::Normal);
            if let Some((tj, j)) = at {
                let p = self.tracks[tj].clips[j].clone();
                self.add_cam_for(&p);
            }
        }
        let pos = self.find(first).map_or(0, |(ti, i)| self.tracks[ti].clips[i].start);
        self.after_edit(pos);
        self.message = None;
        ids
    }

    /// Las piezas (una por clip, cada una con su pareja) que se editan con el cursor: las elegidas que están en el
    /// cursor; si no hay, la de más arriba ahí. Con `video`, solo las que tienen imagen (las de cámara no:
    /// congelar o tocarles la imagen no aplica al PiP). Por id: editar una corre
    /// los lugares de las otras.
    fn at_cursor(&self, video: bool) -> Vec<u64> {
        let t = self.pos();
        let ok = |&(ti, i): &(usize, usize)| {
            self.tracks[ti].clips[i].covers(t)
                && (!video || (self.tracks[ti].kind == TrackKind::Video && self.tracks[ti].role == TrackRole::Normal))
        };
        let mut at: Vec<(usize, usize)> = self.selected_groups().into_iter().filter_map(|g| g.into_iter().find(ok)).collect();
        if at.is_empty() {
            at.extend(self.display_order().into_iter().find_map(|ti| self.tracks[ti].clips.iter().rposition(|p| p.covers(t)).map(|i| (ti, i))).filter(ok));
        }
        at.into_iter().map(|(ti, i)| self.tracks[ti].clips[i].id).collect()
    }

    /// Parte en `t` las piezas del grupo de `(ti, i)` que lo cruzan, si a todas les queda al menos MIN_LEN de
    /// cada lado. Devuelve el id de la mitad de la derecha de `(ti, i)`.
    fn split_at(&mut self, (ti, i): (usize, usize), t: i64) -> Option<u64> {
        let parts: Vec<(usize, usize)> = self.group(self.tracks[ti].clips[i].id).into_iter().filter(|&(tj, j)| self.tracks[tj].clips[j].covers(t)).collect();
        let fits = |p: &Piece| t - p.start >= MIN_LEN && p.end() - t >= MIN_LEN;
        if !parts.iter().all(|&(tj, j)| fits(&self.tracks[tj].clips[j])) {
            return None;
        }
        let link = if parts.len() > 1 { self.new_id() } else { 0 };
        let clicked = self.tracks[ti].clips[i].id;
        let mut right = None;
        for (tj, j) in parts {
            let mut b = self.tracks[tj].clips[j].clone();
            b.id = self.new_id();
            b.src_in = b.src_at(t);
            b.len = b.end() - t;
            b.start = t;
            b.link = link;
            b.fade_in = 0;
            if self.tracks[tj].clips[j].id == clicked {
                right = Some(b.id);
            }
            let track = &mut self.tracks[tj];
            let a = &mut track.clips[j];
            a.len = t - a.start;
            a.fade_out = 0;
            a.fit_fades();
            b.fit_fades();
            track.clips.insert(j + 1, b);
            track.sort();
        }
        right
    }

    /// Divide en el cursor las piezas elegidas (con sus parejas) que lo cruzan; si no hay, la de más arriba.
    /// Quedan elegidas las mitades de la derecha.
    pub(super) fn split(&mut self) {
        let t = self.pos();
        let before = self.snapshot();
        let mut right = BTreeSet::new();
        for id in self.at_cursor(false) {
            right.extend(self.find(id).and_then(|at| self.split_at(at, t)));
        }
        if !right.is_empty() {
            self.selected = right;
            self.record(before);
            self.after_edit(t);
        }
    }

    /// Congela el cuadro que se ve en el cursor: parte ahí las piezas de video (las elegidas o la de más arriba) y
    /// mete entre las dos mitades esa imagen quieta por FREEZE_LEN, con su sonido en silencio; lo que sigue en
    /// esas pistas se corre. Una por pista: si no, una correría a la otra. Quedan elegidas las imágenes quietas.
    pub(super) fn freeze(&mut self) {
        let t = self.pos();
        let before = self.snapshot();
        let mut stills = BTreeSet::new();
        let mut used: Vec<usize> = Vec::new();
        let mut first = None;
        for id in self.at_cursor(true) {
            let tracks: Vec<usize> = self.group(id).iter().map(|g| g.0).collect();
            if tracks.iter().any(|t| used.contains(t)) {
                continue;
            }
            if let Some((still, at)) = self.find(id).and_then(|at| self.freeze_at(at, t)) {
                stills.insert(still);
                first.get_or_insert(at);
                used.extend(tracks);
            }
        }
        if let Some(at) = first {
            self.selected = stills;
            self.record(before);
            self.after_edit(at);
        }
    }

    /// Congela en `t` la pieza de video `(ti, i)` (ver `freeze`). Devuelve el id de la imagen quieta y dónde quedó.
    fn freeze_at(&mut self, (ti, i): (usize, usize), t: i64) -> Option<(u64, i64)> {
        let p = self.tracks[ti].clips[i].clone();
        if p.still() {
            return None;
        }
        let magnet = self.prefs.magnet;
        // Cerca de un borde no se parte: la imagen va antes o después de la pieza.
        let at = if self.split_at((ti, i), t).is_some() {
            t
        } else if t - p.start < p.end() - t {
            p.start
        } else {
            p.end()
        };
        let audio = self.find(p.id).map(|(ti, i)| self.group(self.tracks[ti].clips[i].id)).unwrap_or_default().into_iter().find(|&(tj, _)| self.tracks[tj].kind == TrackKind::Audio).map(|(tj, _)| tj);
        let link = if audio.is_some() { self.new_id() } else { 0 };
        let still = Piece { id: self.new_id(), start: at, len: FREEZE_LEN, src_in: p.src_at(t.clamp(p.start, p.end() - 1)), speed: 0.0, link, fade_in: 0, fade_out: 0, ..p };
        let mut tracks = vec![(ti, still.clone())];
        if let Some(ta) = audio {
            let silence = Piece { id: self.new_id(), muted: true, curves: (Curve::Even, Curve::Even), frame: Frame::default(), ..still.clone() };
            tracks.push((ta, silence));
        }
        for (tj, piece) in tracks {
            self.tracks[tj].insert(piece, magnet);
        }
        Some((still.id, at))
    }

    /// Saca lo elegido (con las parejas). Queda elegido lo que pasó a ocupar el lugar de la primera.
    pub(super) fn delete_selected(&mut self) {
        let sel = self.selection();
        let Some(&(ti, i)) = sel.first() else { return };
        self.push_undo();
        let start = sel.iter().map(|&(tj, j)| self.tracks[tj].clips[j].start).min().unwrap_or(0);
        let magnet = self.prefs.magnet;
        // De la última a la primera de cada pista, así los lugares que quedan siguen valiendo.
        for &(tj, j) in sel.iter().rev() {
            // En la pista de cámara el imán nunca corre: sus huecos son a propósito.
            let cam = self.tracks[tj].role == TrackRole::Camera;
            self.tracks[tj].take(j, magnet && !cam);
        }
        let track = &self.tracks[ti];
        self.selected = track.clips.get(i).or(track.clips.last()).map(|p| p.id).into_iter().collect();
        self.after_edit(start);
    }

    /// Copia lo elegido (con las parejas) justo después, a la misma distancia entre sí. Sin el imán, si ahí ya hay
    /// algo, va después de lo último de esas pistas. Quedan elegidas las copias.
    pub(super) fn duplicate_selected(&mut self) {
        let sel = self.selection();
        if sel.is_empty() {
            return;
        }
        self.push_undo();
        let magnet = self.prefs.magnet;
        let first = sel.iter().map(|&(tj, j)| self.tracks[tj].clips[j].start).min().unwrap_or(0);
        let len = sel.iter().map(|&(tj, j)| self.tracks[tj].clips[j].end()).max().unwrap_or(0) - first;
        let free = sel.iter().all(|&(tj, j)| {
            let p = &self.tracks[tj].clips[j];
            let (a, b) = (p.start + len, p.end() + len);
            self.tracks[tj].clips.iter().all(|c| c.end() <= a || c.start >= b)
        });
        let shift = if free || magnet { len } else { sel.iter().map(|&(tj, _)| self.tracks[tj].end()).max().unwrap_or(0) - first };
        // Cada pareja copiada queda unida entre sí, con un número nuevo.
        let mut links: Vec<(u64, u64)> = Vec::new();
        let mut copies: Vec<(usize, Piece)> = Vec::new();
        for &(tj, j) in &sel {
            let mut p = self.tracks[tj].clips[j].clone();
            p.id = self.new_id();
            p.start += shift;
            if p.link != 0 {
                p.link = match links.iter().find(|l| l.0 == p.link) {
                    Some(l) => l.1,
                    None => {
                        let l = self.new_id();
                        links.push((p.link, l));
                        l
                    }
                };
            }
            copies.push((tj, p));
        }
        self.selected = copies.iter().map(|c| c.1.id).collect();
        // `sel` va por pista y lugar: las copias de cada pista ya están en orden.
        for (tj, t) in self.tracks.iter_mut().enumerate() {
            let run: Vec<Piece> = copies.iter().filter(|c| c.0 == tj).map(|c| c.1.clone()).collect();
            if !run.is_empty() {
                t.put(run, magnet && t.role != TrackRole::Camera);
            }
        }
        let start = self.selection().iter().map(|&(tj, j)| self.tracks[tj].clips[j].start).min().unwrap_or(0);
        self.after_edit(start);
    }

    /// La pieza de audio del clip elegido (ella misma o su pareja), si hay uno solo y tiene.
    pub(super) fn selected_audio(&self) -> Option<(usize, usize)> {
        let (ti, i) = self.single()?;
        self.group(self.tracks[ti].clips[i].id).into_iter().find(|&(ti, _)| self.tracks[ti].kind == TrackKind::Audio)
    }

    /// La pieza de video normal del clip elegido (ella misma o su pareja), si hay uno solo y tiene: las de
    /// cámara no (su imagen no se toca: van en su caja tal cual).
    pub(super) fn selected_video(&self) -> Option<(usize, usize)> {
        let (ti, i) = self.single()?;
        self.group(self.tracks[ti].clips[i].id)
            .into_iter()
            .find(|&(ti, _)| self.tracks[ti].kind == TrackKind::Video && self.tracks[ti].role == TrackRole::Normal)
    }

    /// Las piezas de audio de lo elegido (ellas mismas o sus parejas).
    pub(super) fn selected_audios(&self) -> Vec<(usize, usize)> {
        self.selection().into_iter().filter(|&(ti, _)| self.tracks[ti].kind == TrackKind::Audio).collect()
    }

    /// Silencia el sonido de lo elegido o, si ya estaba todo en silencio, lo vuelve a activar.
    pub(super) fn toggle_mute_selected(&mut self) {
        let audio = self.selected_audios();
        if audio.is_empty() {
            return;
        }
        self.push_undo();
        let mute = audio.iter().any(|&(ti, i)| !self.tracks[ti].clips[i].muted);
        for (ti, i) in audio {
            self.tracks[ti].clips[i].muted = mute;
        }
    }

    /// Cambia la velocidad del clip elegido (con su pareja): el mismo tramo del archivo dura menos o más en la línea.
    /// Con el imán, lo que sigue se corre. El que llama guarda cómo estaba para deshacer.
    pub(super) fn set_speed(&mut self, speed: f64) {
        let Some((ti, i)) = self.single() else { return };
        let id = self.tracks[ti].clips[i].id;
        let speed = speed.clamp(media::SPEED_MIN, media::SPEED_MAX);
        let magnet = self.prefs.magnet;
        for (ti, i) in self.group(id) {
            let track = &mut self.tracks[ti];
            let ov = track.joins();
            let p = &mut track.clips[i];
            if p.still() || p.speed == speed {
                continue;
            }
            let span = p.len as f64 * p.speed;
            p.speed = speed;
            p.len = ((span / speed).round() as i64).max(MIN_LEN);
            p.fit_fades();
            if magnet && track.role != TrackRole::Camera {
                track.relayout(&ov);
            }
        }
        let pos = self.pos();
        self.after_edit(pos);
    }

    /// Cambia cómo se ve la imagen de lo elegido (girarla, espejarla, recortarla o cómo entra en el lienzo).
    pub(super) fn edit_frame(&mut self, f: impl FnOnce(&mut Frame)) {
        let Some((ti, i)) = self.selected_video() else { return };
        let mut frame = self.tracks[ti].clips[i].frame;
        f(&mut frame);
        if frame != self.tracks[ti].clips[i].frame {
            self.push_undo();
            self.tracks[ti].clips[i].frame = frame;
        }
    }

    /// Escribe el frame de la pieza `id` sin tocar deshacer (lo usan los arrastres y controles continuos,
    /// que ya guardaron cómo estaba antes de empezar). Las piezas de la pista de cámara no se tocan: su
    /// imagen va en su caja tal cual.
    pub(super) fn set_frame(&mut self, id: u64, frame: Frame) {
        if let Some((ti, i)) = self.find(id) {
            if self.tracks[ti].kind == TrackKind::Video && self.tracks[ti].role == TrackRole::Normal {
                self.tracks[ti].clips[i].frame = frame;
            }
        }
    }

    /// Cambia la proporción del lienzo (None = la del primer clip).
    pub(super) fn set_ratio(&mut self, ratio: Option<Ratio>) {
        if ratio != self.ratio {
            self.push_undo();
            self.ratio = ratio;
        }
    }

    /// El estilo de la cámara (esquina y tamaño de su caja), si alguna vez se encendió.
    pub(super) fn cam_of(&self) -> Option<&Overlay> {
        self.cam.as_ref()
    }

    /// Si alguna pieza de video normal tiene su `.cam.mp4` al lado: de cualquiera puede salir la cámara,
    /// no solo de la primera.
    pub(super) fn has_cam(&self) -> bool {
        self.tracks
            .iter()
            .filter(|t| t.kind == TrackKind::Video && t.role == TrackRole::Normal)
            .any(|t| t.clips.iter().any(|p| media::cam_path(&p.path).is_some()))
    }

    /// La pista de cámara (índice), si ya está.
    pub(super) fn cam_track(&self) -> Option<usize> {
        self.tracks.iter().position(|t| t.kind == TrackKind::Video && t.role == TrackRole::Camera)
    }

    /// Si hay lugar para la pista de cámara (ya está, o entra otra de video).
    fn cam_track_room(&self) -> bool {
        self.cam_track().is_some() || self.count(TrackKind::Video) < MAX_TRACKS
    }

    /// El aviso de que no hay lugar para la pista de la cámara.
    fn cam_track_full_msg(&self) -> String {
        trf!(
            "No queda lugar para la pista de la cámara (hasta {MAX_TRACKS} de video)",
            "There's no room for the camera track (up to {MAX_TRACKS} video tracks)",
            "Não há espaço para a faixa da câmera (até {MAX_TRACKS} de vídeo)"
        )
    }

    /// La pista de cámara, creada si no está (encima de las de video normales; como toda pista de video,
    /// hasta MAX_TRACKS). `hidden`: cómo nace una pista nueva. None si no hay lugar (y avisa).
    fn cam_track_new(&mut self, hidden: bool) -> Option<usize> {
        if let Some(ti) = self.cam_track() {
            return Some(ti);
        }
        if !self.cam_track_room() {
            self.message = Some((false, self.cam_track_full_msg(), None));
            return None;
        }
        let mut t = Track::new(self.new_id(), TrackKind::Video);
        t.role = TrackRole::Camera;
        t.hidden = hidden;
        if self.cam.is_none() {
            self.cam = Some(Overlay::new());
        }
        let at = self.tracks.iter().rposition(|t| t.kind == TrackKind::Video).map_or(0, |i| i + 1);
        self.tracks.insert(at, t);
        Some(at)
    }

    /// La pieza de cámara de `main` (recién llegada a la línea), en el mismo lugar y tramo del archivo, con
    /// el corrimiento que anotó la grabadora en la caché del `.cam.mp4`. Sin audio.
    fn cam_piece(&mut self, main: &Piece) -> Option<Piece> {
        let cam = media::cam_path(&main.path)?;
        self.loader.probe(&cam)?;
        let off = self.loader.cam_src(&main.path).unwrap_or(0);
        Some(Piece {
            id: self.new_id(),
            path: cam,
            start: main.start,
            len: main.len,
            src_in: off + main.src_in,
            speed: main.speed,
            gain: 1.0,
            muted: false,
            link: 0,
            fade_in: 0,
            fade_out: 0,
            curves: (Curve::Even, Curve::Even),
            frame: Frame::default(),
        })
    }

    /// La cámara que acompaña a la pieza `main` de video (recién agregada), a la pista Camera (creada oculta
    /// si no estaba: como hasta ahora, agregar un clip con segunda pantalla no la muestra solo).
    fn add_cam_for(&mut self, main: &Piece) {
        let Some(p) = self.cam_piece(main) else { return };
        if let Some(ct) = self.cam_track_new(true) {
            self.tracks[ct].clips.push(p);
            self.tracks[ct].sort();
        }
    }

    /// Enciende la cámara: la pista Camera a la vista y, si no tiene ninguna pieza, una por cada tramo de
    /// video principal con su `.cam.mp4`. Lo que la pista ya tiene no se toca: los recortes quedan.
    pub(super) fn cam_enable(&mut self) {
        if !self.has_cam() {
            return;
        }
        self.push_undo();
        let empty = self.cam_track().is_none_or(|ti| self.tracks[ti].clips.is_empty());
        let Some(ct) = self.cam_track_new(false) else { return };
        self.tracks[ct].hidden = false;
        if empty {
            self.cam_fill(0, self.total());
        }
        let pos = self.pos();
        self.after_edit(pos);
    }

    /// Cambia el estilo de la caja de la cámara (esquina, tamaño, encuadre) cuando está encendida, en un solo
    /// paso de deshacer y solo si cambió algo.
    pub(super) fn set_cam(&mut self, f: impl FnOnce(&mut Overlay)) {
        let Some(ov) = self.cam.clone() else { return };
        let mut next = ov.clone();
        f(&mut next);
        if next != ov {
            self.push_undo();
            self.cam = Some(next);
        }
    }

    /// Escribe el estilo de la caja de la cámara sin tocar deshacer (lo usan los arrastres y controles
    /// continuos, que ya guardaron cómo estaba antes de empezar). Solo si está encendida.
    pub(super) fn set_cam_raw(&mut self, ov: Overlay) {
        if self.cam.is_some() {
            self.cam = Some(ov);
        }
    }

    /// La pieza de cámara elegida (ella misma o su pareja), si hay un solo clip elegido y es de la pista de
    /// cámara: su caja se ajusta desde el panel y el lienzo, su imagen no.
    pub(super) fn selected_cam(&self) -> Option<(usize, usize)> {
        let (ti, i) = self.single()?;
        self.group(self.tracks[ti].clips[i].id)
            .into_iter()
            .find(|&(ti, _)| self.tracks[ti].kind == TrackKind::Video && self.tracks[ti].role == TrackRole::Camera)
    }

    /// La pieza de cámara que se ve en `t` (la de arriba si dos se pisan), si la pista de cámara está a la
    /// vista; None si no se ve nada.
    pub(super) fn cam_piece_at(&self, t: i64) -> Option<u64> {
        let ti = self.cam_track()?;
        if self.tracks[ti].hidden {
            return None;
        }
        self.tracks[ti].clips.iter().filter(|p| p.covers(t)).max_by_key(|p| p.start).map(|p| p.id)
    }

    /// Esconde la cámara: la pista queda (con sus piezas y recortes), se vuelve a ver con su botón del ojo o
    /// con «Mostrar la cámara».
    pub(super) fn clear_cam(&mut self) {
        let Some(ct) = self.cam_track() else { return };
        if !self.tracks[ct].hidden {
            self.push_undo();
            self.tracks[ct].hidden = true;
        }
        let pos = self.pos();
        self.after_edit(pos);
    }

    /// Quita la cámara del todo: la pista (con sus piezas y sus recortes) y el estilo de su caja. Se deshace
    /// de una; para volver a mostrarla, «Mostrar la cámara» la reconstruye desde los principales.
    pub(super) fn cam_remove(&mut self) {
        let Some(ct) = self.cam_track() else { return };
        self.push_undo();
        self.tracks.remove(ct);
        self.cam = None;
        let pos = self.pos();
        self.after_edit(pos);
    }

    /// Re-alinea las piezas de cámara con las piezas de video principal que tienen su `.cam.mp4` (la acción
    /// explícita del panel y del menú, nunca automática): cada principal vuelve a tener su pieza de cámara
    /// en el mismo tramo (mismo inicio y largo, y el instante del archivo con el corrimiento de la
    /// grabadora), y las piezas de cámaras cuyo principal ya no está, se van. Lo que ya coincidía queda
    /// exactamente como estaba (mismo id, fundidos, curvas y marco). Devuelve (cambió, aproximado):
    /// aproximado = alguna caché del `.cam` no dice el corrimiento y quedó alineada sin él.
    pub(super) fn cam_resync(&mut self) -> (bool, bool) {
        // Cómo quedaría: una pieza por cada principal con `.cam`, en el tramo del principal, ordenadas por
        // el inicio (la comparación con lo que hay no depende de en qué pista quedó cada principal).
        let mains: Vec<Piece> = self
            .tracks
            .iter()
            .filter(|t| t.kind == TrackKind::Video && t.role == TrackRole::Normal)
            .flat_map(|t| t.clips.iter().cloned())
            .collect();
        let mut approx = false;
        let mut want: Vec<Piece> = Vec::new();
        for p in &mains {
            let Some(cam) = media::cam_path(&p.path) else { continue };
            let off = match self.loader.cam_src(&p.path) {
                Some(o) => o,
                None => {
                    approx = true;
                    0
                }
            };
            want.push(Piece {
                id: self.new_id(),
                path: cam,
                start: p.start,
                len: p.len,
                src_in: off + p.src_in,
                speed: p.speed,
                gain: 1.0,
                muted: false,
                link: 0,
                fade_in: 0,
                fade_out: 0,
                curves: (Curve::Even, Curve::Even),
                frame: Frame::default(),
            });
        }
        want.sort_by_key(|p| (p.start, p.end(), p.src_in));
        // Lo que hay ahora, como multiconjunto de (archivo, tramo, instante): da lo mismo el orden y las
        // repeticiones, así que dos principales que pisan el mismo tramo no hacen creer que cambió algo.
        let key = |p: &Piece| (p.path.clone(), p.start, p.len, p.src_in);
        let mut cur_keys: Vec<(PathBuf, i64, i64, i64)> = self
            .cam_track()
            .map(|ti| self.tracks[ti].clips.iter().map(key).collect())
            .unwrap_or_default();
        let mut want_keys: Vec<(PathBuf, i64, i64, i64)> = want.iter().map(key).collect();
        cur_keys.sort();
        want_keys.sort();
        if cur_keys == want_keys {
            return (false, approx);
        }
        // Si la pista tiene que crearse y no queda lugar, no se cambia nada y no se anota ningún undo:
        // el que llama no pisa el aviso de «no queda lugar» con el de «ya está alineada».
        if self.cam_track().is_none() && !self.cam_track_room() {
            self.message = Some((false, self.cam_track_full_msg(), None));
            return (false, approx);
        }
        self.push_undo();
        // Lo que coincidía conserva todo lo que el usuario le hizo (id, fundidos, curvas, marco); cada
        // vieja se empareja una sola vez, para no repetir su id en dos piezas.
        let mut old: Vec<Piece> = self.cam_track().map(|ti| std::mem::take(&mut self.tracks[ti].clips)).unwrap_or_default();
        for w in &mut want {
            if let Some(i) = old.iter().position(|p| key(p) == key(w)) {
                let p = old.remove(i);
                w.id = p.id;
                w.fade_in = p.fade_in;
                w.fade_out = p.fade_out;
                w.curves = p.curves;
                w.frame = p.frame;
            }
        }
        let pos = self.pos();
        if want.is_empty() {
            // Ya no hay ninguna cámara: la pista queda, vacía (y el cambio se guarda como cualquier otro).
            self.after_edit(pos);
            return (true, false);
        }
        // La pista, creada si no estaba (a la vista: el usuario pidió resincronizar, no la auto-detección
        // de un clip nuevo, que es la que nace oculta). El lugar ya se verificó arriba.
        let ct = self.cam_track_new(false).expect("sin lugar para la pista de cámara");
        self.tracks[ct].clips = want;
        self.tracks[ct].sort();
        self.after_edit(pos);
        (true, approx)
    }

    /// La acción de «Resincronizar con el video principal»: la hace y avisa qué pasó (nada que alinear o
    /// alineación aproximada cuando falta el corrimiento anotado de alguna caché).
    pub(super) fn cam_resync_action(&mut self) {
        let (changed, approx) = self.cam_resync();
        if changed && approx {
            self.message = Some((
                false,
                tr!(
                    "La cámara quedó alineada de forma aproximada: la grabadora no anotó el corrimiento de alguna segunda pantalla.",
                    "The camera was roughly aligned: the recorder didn't note the offset of a second screen.",
                    "A câmera ficou alinhada aproximadamente: a gravadora não anotou o deslocamento de alguma segunda tela."
                )
                .into(),
                None,
            ));
        } else if !changed && self.message.is_none() {
            // Sin cambios y sin aviso de otro motivo (por ejemplo, «no queda lugar», que ya dejó
            // `cam_resync`): recién ahí corresponde decir que ya estaba alineada.
            self.message = Some((
                false,
                tr!(
                    "La cámara ya está alineada con el video principal.",
                    "The camera is already aligned with the main video.",
                    "A câmera já está alinhada com o vídeo principal."
                )
                .into(),
                None,
            ));
        }
    }

    /// La cámara en el tramo [a, b] de la línea (sin undo): donde un video principal con su `.cam.mp4` se ve
    /// y la pista de cámara no tiene nada, una pieza nueva alineada con él. Lo que ya hay no se toca.
    fn cam_fill(&mut self, a: i64, b: i64) {
        let Some(ct) = self.cam_track_new(false) else { return };
        self.tracks[ct].hidden = false;
        // Los huecos de [a, b]: lo que ninguna pieza de cámara cubre.
        let mut spans: Vec<(i64, i64)> = self.tracks[ct]
            .clips
            .iter()
            .map(|p| (p.start.clamp(a, b), p.end().clamp(a, b)))
            .filter(|&(x, y)| y > x)
            .collect();
        spans.sort_unstable();
        let mut holes = Vec::new();
        let mut cur = a;
        for (s, e) in spans {
            if s > cur {
                holes.push((cur, s.min(b)));
            }
            cur = cur.max(e);
        }
        if cur < b {
            holes.push((cur, b));
        }
        let mut added: Vec<Piece> = Vec::new();
        // Las piezas de video normales primero (después se piden números y se mira la caché).
        let mains: Vec<Piece> = self
            .tracks
            .iter()
            .filter(|t| t.kind == TrackKind::Video && t.role == TrackRole::Normal)
            .flat_map(|t| t.clips.iter().cloned())
            .collect();
        for p in &mains {
            let Some(base) = self.cam_piece(p) else { continue };
            for &(x, y) in &holes {
                let (i, j) = (x.max(p.start), y.min(p.end()));
                if j - i < MIN_LEN {
                    continue;
                }
                let mut q = base.clone();
                q.id = self.new_id();
                q.start = i;
                q.len = j - i;
                q.src_in = p.src_at(i) + (base.src_in - p.src_in);
                added.push(q);
            }
        }
        self.tracks[ct].clips.extend(added);
        self.tracks[ct].sort();
    }

    /// Saca la cámara del tramo [a, b] de la línea (sin undo): solo se recorta la pieza que pisa el tramo
    /// (lo de cada lado, si alcanza a ser pieza, como al dividir); las de antes y de después del tramo quedan
    /// exactamente como estaban (mismo id y fundidos) y los huecos no se rellenan.
    fn cam_cut(&mut self, a: i64, b: i64) {
        let Some(ct) = self.cam_track() else { return };
        let mut out: Vec<Piece> = Vec::new();
        for p in std::mem::take(&mut self.tracks[ct].clips) {
            let (s, e) = (p.start, p.end());
            // Fuera del tramo: sin tocar.
            if e <= a || s >= b {
                out.push(p);
                continue;
            }
            // Pisa el tramo: la mitad izquierda sigue siendo la misma pieza; la de después, nueva como al
            // dividir; lo de adentro, afuera.
            if a - s >= MIN_LEN {
                let mut l = p.clone();
                l.len = a - s;
                l.fit_fades();
                out.push(l);
            }
            if e - b >= MIN_LEN {
                let mut r = p.clone();
                r.id = self.new_id();
                r.start = b;
                r.len = e - b;
                r.src_in = p.src_at(b);
                r.fade_in = 0;
                r.fit_fades();
                out.push(r);
            }
        }
        self.tracks[ct].clips = out;
        self.tracks[ct].sort();
    }

    /// Muestra (`on`) u oculta la cámara en el tramo [a, b] de la línea: mostrar agrega piezas donde falta
    /// (sin tocar las que ya hay); ocultar las recorta o las saca. Se deshace de una.
    pub(super) fn cam_show(&mut self, a: i64, b: i64, on: bool) {
        let end = self.total();
        let (a, b) = (a.max(0), b.min(end));
        if b <= a {
            return;
        }
        self.push_undo();
        if on {
            self.cam_fill(a, b);
        } else {
            self.cam_cut(a, b);
        }
        let pos = self.pos();
        self.after_edit(pos);
    }

    /// El marcador a menos de `tol` de `t`, si hay.
    pub(super) fn marker_near(&self, t: i64, tol: i64) -> Option<usize> {
        self.markers.iter().enumerate().filter(|(_, &m)| (m - t).abs() <= tol).min_by_key(|(_, &m)| (m - t).abs()).map(|(k, _)| k)
    }

    /// Pone un marcador en el cursor o, si ya hay uno ahí, lo saca.
    pub(super) fn toggle_marker(&mut self) {
        let t = self.pos();
        self.push_undo();
        match self.marker_near(t, self.frame_at_cursor() / 2) {
            Some(k) => {
                self.markers.remove(k);
            }
            None => {
                self.markers.push(t);
                self.markers.sort_unstable();
            }
        }
    }

    /// Con qué se uniría la pieza `(ti, i)` si no está unida: la pieza suelta de la otra clase de pista que
    /// salió del mismo archivo (sus tramos se tocan), la más cercana.
    fn link_partner(&self, (ti, i): (usize, usize)) -> Option<(usize, usize)> {
        let p = &self.tracks[ti].clips[i];
        if p.link != 0 || p.still() {
            return None;
        }
        // Dónde caería en la línea el comienzo del archivo: dos piezas que van a la par lo tienen en el mismo lugar.
        let origin = |c: &Piece| c.start - c.line_len(c.src_in);
        let mut best: Option<((usize, usize), i64)> = None;
        for (tj, t) in self.tracks.iter().enumerate().filter(|(_, t)| t.kind != self.tracks[ti].kind) {
            for (j, c) in t.clips.iter().enumerate() {
                if c.link == 0 && !c.still() && c.path == p.path && c.src_in < p.src_out() && p.src_in < c.src_out() {
                    let gap = (origin(c) - origin(p)).abs();
                    if best.is_none_or(|b| gap < b.1) {
                        best = Some(((tj, j), gap));
                    }
                }
            }
        }
        best.map(|b| b.0)
    }

    /// Algo de lo elegido está unido (se puede separar) o tiene con cuál volver a unirse.
    pub(super) fn can_link(&self) -> bool {
        self.selected_groups().iter().any(|g| g.len() > 1 || self.link_partner(g[0]).is_some())
    }

    /// Algo de lo elegido está unido: el botón separa.
    fn any_linked(&self) -> bool {
        self.selected_groups().iter().any(|g| g.len() > 1)
    }

    /// Qué hace ahora el botón de separar o unir.
    pub(super) fn link_label(&self) -> &'static str {
        if self.any_linked() {
            tr!("Separar audio y video", "Unlink audio and video", "Separar áudio e vídeo")
        } else {
            tr!("Volver a unir audio y video", "Relink audio and video", "Unir áudio e vídeo de novo")
        }
    }

    /// Separa la imagen y el sonido de lo elegido o, si están separados, los vuelve a unir: el sonido
    /// vuelve a quedar a la par de la imagen (y a su velocidad).
    pub(super) fn toggle_link(&mut self) {
        if self.any_linked() {
            self.push_undo();
            for (tj, j) in self.selection() {
                self.tracks[tj].clips[j].link = 0;
            }
            return;
        }
        let before = self.snapshot();
        let ids: Vec<u64> = self.selection().iter().map(|&(ti, i)| self.tracks[ti].clips[i].id).collect();
        let mut linked = false;
        for id in ids {
            // Ya pudo quedar unida a otra de las elegidas.
            let Some((ti, i)) = self.find(id).filter(|&(ti, i)| self.tracks[ti].clips[i].link == 0) else { continue };
            let Some((tj, j)) = self.link_partner((ti, i)) else { continue };
            let link = self.new_id();
            let p = self.tracks[ti].clips[i].clone();
            let c = &mut self.tracks[tj].clips[j];
            let span = c.len as f64 * c.speed;
            c.speed = p.speed;
            c.len = (span / p.speed).round() as i64;
            c.start = p.start + p.line_len(c.src_in - p.src_in);
            c.link = link;
            c.fit_fades();
            self.tracks[ti].clips[i].link = link;
            self.tracks[tj].sort();
            linked = true;
        }
        if linked {
            self.record(before);
            let pos = self.pos();
            self.after_edit(pos);
        }
    }

    /// Cambia la curva de los fundidos `targets` (pieza y si es el de salida).
    pub(super) fn set_curve(&mut self, targets: &[(u64, bool)], curve: Curve) {
        self.push_undo();
        for &(id, out) in targets {
            if let Some((ti, i)) = self.find(id) {
                let c = &mut self.tracks[ti].clips[i].curves;
                if out {
                    c.1 = curve;
                } else {
                    c.0 = curve;
                }
            }
        }
    }

    pub(super) fn add_track(&mut self, kind: TrackKind) {
        if self.count(kind) >= MAX_TRACKS {
            return;
        }
        self.push_undo();
        let id = self.new_id();
        let t = Track::new(id, kind);
        // Una pista de video nueva entra debajo de la de cámara, para que la cámara siga arriba.
        let at = (kind == TrackKind::Video)
            .then(|| self.cam_track())
            .flatten()
            .unwrap_or(self.tracks.len());
        self.tracks.insert(at, t);
    }

    /// Quita la pista y lo que tiene (lo que estaba unido a eso queda suelto). Siempre queda una de video.
    pub(super) fn remove_track(&mut self, ti: usize) {
        if self.tracks[ti].kind == TrackKind::Video && self.count(TrackKind::Video) == 1 {
            return;
        }
        self.push_undo();
        let pos = self.pos();
        let gone = self.tracks.remove(ti);
        for t in &mut self.tracks {
            for p in &mut t.clips {
                if p.link != 0 && gone.clips.iter().any(|g| g.link == p.link) {
                    p.link = 0;
                }
            }
        }
        self.after_edit(pos);
    }

    /// Oculta o muestra una pista de video; silencia o activa una de audio.
    pub(super) fn toggle_track(&mut self, ti: usize) {
        self.push_undo();
        let t = &mut self.tracks[ti];
        match t.kind {
            TrackKind::Video => t.hidden = !t.hidden,
            TrackKind::Audio => t.muted = !t.muted,
        }
    }

    /// Lo que se mueve al arrastrar la pieza `id`: todo lo elegido si ella está elegida; si no, ella con su
    /// pareja. Cada pieza (ordenadas por pista y lugar) con la pista adonde va si la arrastrada cae en `to`: las
    /// de su tipo se corren las mismas pistas que ella (si alguna no entra, ninguna cambia) y las otras quedan en la suya.
    /// Las de cámara solo van a la pista de cámara, y las normales solo a las normales.
    pub(super) fn moved_with(&self, id: u64, to: usize) -> Vec<((usize, usize), usize)> {
        let Some((ti, i)) = self.find(id) else { return Vec::new() };
        let mut parts = if self.is_selected(&self.tracks[ti].clips[i]) { self.selection() } else { self.group(id) };
        parts.sort_unstable();
        let role = self.tracks[ti].role;
        let kind = self.tracks[ti].kind;
        let same: Vec<usize> = (0..self.tracks.len()).filter(|&k| self.tracks[k].kind == kind && self.tracks[k].role == role).collect();
        let rank = |t: usize| same.iter().position(|&k| k == t);
        let d = rank(to).zip(rank(ti)).map_or(0, |(a, b)| a as isize - b as isize);
        let dest = |t: usize| match rank(t) {
            Some(r) => r.checked_add_signed(d).and_then(|r| same.get(r).copied()),
            None => Some(t),
        };
        let fits = parts.iter().all(|&(t, _)| dest(t).is_some());
        parts.into_iter().map(|(t, j)| ((t, j), if fits { dest(t).unwrap_or(t) } else { t })).collect()
    }

    /// Suelta lo que se mueve con la pieza `id` (ver `moved_with`), corrido lo mismo que ella para que empiece en
    /// `start`, con ella en la pista `to` si es de su tipo. Sin el imán mantienen la distancia entre sí; con él,
    /// las de cada pista quedan una detrás de la otra, en el orden que tenían, donde cae el centro de la primera, y
    /// pegadas a sus vecinas. Devuelve si cambió algo.
    pub(super) fn drop_piece(&mut self, id: u64, to: usize, start: i64) -> bool {
        let Some((ti, i)) = self.find(id) else { return false };
        let magnet = self.prefs.magnet;
        let parts = self.moved_with(id, to);
        let shift = start.max(0) - self.tracks[ti].clips[i].start;
        // Que ninguna quede antes del inicio de la línea.
        let shift = parts.iter().map(|&((tj, j), _)| -self.tracks[tj].clips[j].start).fold(shift, i64::max);
        // Con el imán, el lugar de cada pista se decide antes de sacar nada, contra lo que se ve (como la barra): si
        // no, las de la derecha se correrían a ocupar el hueco y un clip movido apenas pasaría detrás del siguiente.
        let mut slots: Vec<(usize, usize)> = Vec::new();
        for &((tj, j), dest) in &parts {
            // En la pista de cámara el imán no corre: sus huecos son a propósito.
            if magnet && self.tracks[dest].role != TrackRole::Camera && !slots.iter().any(|s| s.0 == dest) {
                let p = &self.tracks[tj].clips[j];
                let skip = |k: usize| parts.iter().any(|&(at, _)| at == (dest, k));
                slots.push((dest, self.tracks[dest].slot(p.start + shift + p.len / 2, skip)));
            }
        }
        let before = self.tracks.clone();
        let mut moved: Vec<(usize, Piece)> = Vec::new();
        // De la última a la primera de cada pista, así los lugares que quedan siguen valiendo.
        for &((tj, j), dest) in parts.iter().rev() {
            let cam = self.tracks[tj].role == TrackRole::Camera;
            let mut p = self.tracks[tj].take(j, magnet && !cam);
            p.start += shift;
            moved.push((dest, p));
        }
        moved.sort_by_key(|(t, p)| (*t, p.start));
        let mut moved = moved.into_iter().peekable();
        while let Some((t, p)) = moved.next() {
            let mut run = vec![p];
            while let Some((_, q)) = moved.next_if(|m| m.0 == t) {
                run.push(q);
            }
            match slots.iter().find(|s| s.0 == t) {
                Some(&(_, k)) => self.tracks[t].put_at(k, run),
                None => self.tracks[t].put(run, false),
            }
        }
        self.tracks != before
    }

    /// Lo que se recorta o se funde al arrastrar la pieza `(ti, i)`: ella y su pareja, primero la tocada.
    /// Con `alone` (Alt apretado, como en los editores), solo ella.
    pub(super) fn dragged(&self, ti: usize, i: usize, alone: bool) -> Vec<(usize, usize)> {
        if alone {
            return vec![(ti, i)];
        }
        let mut group = self.group(self.tracks[ti].clips[i].id);
        group.sort_by_key(|&at| at != (ti, i));
        group
    }

    /// Puntos donde se engancha lo que se arrastra con el imán: los bordes y los fundidos de las piezas que no
    /// se están arrastrando (`skip`) y los marcadores.
    pub(super) fn snap_points(&self, skip: &[(usize, usize)]) -> Vec<i64> {
        let mut v = self.markers.clone();
        for (ti, t) in self.tracks.iter().enumerate() {
            for (i, p) in t.clips.iter().enumerate().filter(|&(i, _)| !skip.contains(&(ti, i))) {
                let (a, b) = self.fade_handles(ti, i);
                v.extend([p.start, p.end(), a, b]);
            }
        }
        v
    }

    /// Empieza a recortar las piezas `parts` (ver `dragged`).
    pub(super) fn start_trim(&self, parts: &[(usize, usize)]) -> Vec<Trimmed> {
        parts
            .iter()
            .copied()
            .map(|(tj, j)| {
                let orig = self.tracks[tj].clips[j].clone();
                let max = self.loader.probe(&orig.path).map(|p| p.duration).unwrap_or(orig.src_out());
                Trimmed { at: (tj, j), ov: self.tracks[tj].joins(), max, orig }
            })
            .collect()
    }

    /// Mueve el borde izquierdo (`left`) o derecho de las piezas que se recortan `dt` desde donde estaban,
    /// hasta donde dejen todas. Con el imán, las que siguen en cada pista se corren y cada unión queda como
    /// antes; sin él, nada más se mueve. En la pista de cámara el imán no corre: sus huecos son a propósito
    /// (recortar por la izquierda corre la pieza, como en cualquier pista sin imán).
    pub(super) fn trim(&mut self, parts: &[Trimmed], left: bool, dt: i64) {
        let magnet = self.prefs.magnet;
        let (mut lo, mut hi) = (i64::MIN, i64::MAX);
        for t in parts {
            let o = &t.orig;
            let cam = self.tracks[t.at.0].role == TrackRole::Camera;
            if left {
                // Hasta el comienzo del archivo; sin el imán, tampoco antes del inicio de la línea.
                let room = if magnet && !cam { o.line_len(o.src_in) } else { o.line_len(o.src_in).min(o.start) };
                lo = lo.max(-room);
                hi = hi.min(o.len - MIN_LEN);
            } else {
                lo = lo.max(MIN_LEN - o.len);
                hi = hi.min(o.line_len(t.max - o.src_out()));
            }
        }
        let dt = dt.clamp(lo, hi.max(lo));
        for t in parts {
            let track = &mut self.tracks[t.at.0];
            let cam = track.role == TrackRole::Camera;
            let p = &mut track.clips[t.at.1];
            let o = &t.orig;
            if left {
                p.src_in = o.src_at(o.start + dt);
                p.len = o.len - dt;
                if !magnet || cam {
                    p.start = o.start + dt;
                }
            } else {
                p.len = o.len + dt;
            }
            p.fit_fades();
            if magnet && !cam {
                track.relayout(&t.ov);
            }
        }
    }

    /// Dónde está la esquina de arriba de cada lado de la pieza: en el borde si se funde con la vecina o no
    /// tiene fundido; si no, donde termina su fundido a negro.
    pub(super) fn fade_handles(&self, ti: usize, i: usize) -> (i64, i64) {
        let t = &self.tracks[ti];
        let (p, ov) = (&t.clips[i], t.overlaps()[i]);
        (p.start + if ov.0 > 0 { 0 } else { p.fade_in }, p.end() - if ov.1 > 0 { 0 } else { p.fade_out })
    }

    /// Lo que mide el fundido que se está arrastrando, para mostrarlo: cruzado (true) o a negro.
    pub(super) fn fade_len(&self, f: &Faded, out: bool) -> (bool, i64) {
        let (ti, i) = f.at;
        let ov = self.tracks[ti].overlaps()[i];
        let p = &self.tracks[ti].clips[i];
        match (out, if out { ov.1 } else { ov.0 }) {
            (_, o) if o > 0 => (true, o),
            (true, _) => (false, p.fade_out),
            (false, _) => (false, p.fade_in),
        }
    }

    /// Empieza a arrastrar la esquina de arriba (`out`: la derecha) de la pieza `(ti, i)`. Toca a la vecina de ese
    /// lado si la pisa o queda a menos de `near` (unos píxeles en pantalla: un hueco que no se ve). Cada pieza
    /// tiene sus fundidos: la imagen y el sonido unidos se arrastran juntos, pero con Alt se ajusta uno solo (siguen
    /// a la par: alargar el fundido cruzado no cambia dónde cae cada momento del archivo).
    pub(super) fn start_fade(&self, (ti, i): (usize, usize), out: bool, near: i64) -> Faded {
        let t = &self.tracks[ti];
        let p = &t.clips[i];
        let n = if out { t.clips.get(i + 1).filter(|n| n.start <= p.end().saturating_add(near)) } else { i.checked_sub(1).map(|k| &t.clips[k]).filter(|n| n.end() >= p.start.saturating_sub(near)) };
        let max = self.loader.probe(&p.path).map(|q| q.duration).unwrap_or(p.src_out());
        Faded { at: (ti, i), orig: p.clone(), ov: t.joins(), neighbor: n.map(|n| (n.start, n.len)), max }
    }

    /// Mueve la esquina de arriba (`out`: la derecha) de la pieza `dt` desde donde estaba. Hacia la vecina, se
    /// funden: primero la pieza crece por debajo de la otra con lo que sobra del archivo y, cuando se acaba, la de
    /// después se corre hacia atrás para pisar el final de la de antes (con el imán, lo que sigue se corre con
    /// ella). Un fundido cruzado no pasa de la mitad de la pieza más corta.
    pub(super) fn fade(&mut self, f: &Faded, out: bool, dt: i64) {
        let magnet = self.prefs.magnet;
        let cam = self.tracks[f.at.0].role == TrackRole::Camera;
        let o = &f.orig;
        // Hacia afuera de la pieza es positivo.
        let d = if out { dt } else { -dt };
        let (fade0, other) = if out { (o.fade_out, o.fade_in) } else { (o.fade_in, o.fade_out) };
        let fade_max = (o.len - other).max(0);
        let track = &mut self.tracks[f.at.0];
        let p = &mut track.clips[f.at.1];
        let Some((nb_start, nb_len)) = f.neighbor else {
            let v = (fade0 - d).clamp(0, fade_max);
            if out {
                p.fade_out = v;
            } else {
                p.fade_in = v;
            }
            return;
        };
        // Índice de la unión con la vecina en `ov`.
        let k = if out { f.at.1 + 1 } else { f.at.1 };
        let ov0 = f.ov.get(k).copied().unwrap_or(0);
        // Cuánto puede crecer la pieza hacia ese lado con lo que sobra del archivo.
        let room = o.line_len(if out { f.max - o.src_out() } else { o.src_in });
        // Hueco entre las dos (sin el imán): al fundirse lo cierra la de después, corriéndose.
        let gap = if out { nb_start - o.end() } else { o.start - (nb_start + nb_len) }.max(0);
        // Positivo: cuánto se funde con la vecina; negativo: cuánto tarda en ir a negro. Mientras sobra archivo,
        // hasta la mitad de la vecina; después, tampoco más que la mitad de la pieza.
        let hi = ov0.saturating_add(room).max(o.len.saturating_add(room) / 2).min(nb_len / 2).max(ov0);
        let s = (ov0 - fade0 + d).clamp(-fade_max, hi);
        // Cuánto más (o menos) que al empezar: la pieza crece con lo que sobra y lo que falta lo pone la de después.
        let more = s.max(0) - ov0;
        let grow = more.min(room);
        let shift = if more > 0 { more - grow + gap } else { 0 };
        p.len = o.len + grow;
        if out {
            p.fade_out = (-s).max(0);
        } else {
            p.src_in = o.src_at(o.start - grow);
            p.fade_in = (-s).max(0);
            if !magnet || cam {
                p.start = o.start - grow - shift;
            }
        }
        if magnet && !cam {
            let mut ov = f.ov.clone();
            if let Some(x) = ov.get_mut(k) {
                *x = s.max(0);
            }
            track.relayout(&ov);
        } else if out {
            track.clips[k].start = nb_start - shift;
        }
    }

    /// La pieza que sigue a la elegida en su pista: con la que la funde «Fundir con el siguiente».
    pub(super) fn next_of_selected(&self) -> Option<&Piece> {
        let (ti, i) = self.single()?;
        self.tracks[ti].clips.get(i + 1)
    }

    /// Funde la pieza elegida con la siguiente de su pista (y su pareja con la pareja de esa) en un fundido
    /// cruzado de XFADE_LEN, como si se arrastrara su esquina derecha (ver `fade`). Un hueco entre las dos se
    /// cierra corriendo la siguiente. En la pista de cámara no: el fundido cruzado del PiP no se ve.
    pub(super) fn crossfade_next(&mut self) {
        let Some((ti, i)) = self.single() else { return };
        if self.tracks[ti].role == TrackRole::Camera {
            return;
        }
        let Some((next, link)) = self.next_of_selected().map(|n| (n.id, n.link)) else { return };
        let before = self.tracks.clone();
        for (tj, j) in self.group(self.tracks[ti].clips[i].id) {
            if self.tracks[tj].clips.get(j + 1).is_some_and(|n| n.id == next || (link != 0 && n.link == link)) {
                let f = self.start_fade((tj, j), true, i64::MAX);
                let d = XFADE_LEN - f.ov[j + 1] + f.orig.fade_out;
                self.fade(&f, true, d);
            }
        }
        let pos = self.pos();
        self.commit(Some(before), pos);
    }

    /// Tras cualquier cambio: guardarlo en un rato, pausar, soltar reproductores que ya no se usan y ubicar el cursor.
    /// Las piezas quedan en su lugar de una (deshacer y el teclado no se animan).
    pub(super) fn after_edit(&mut self, pos: i64) {
        self.save_soon();
        self.settle = None;
        self.pause();
        let used: Vec<PathBuf> = self.tracks.iter().flat_map(|t| t.clips.iter().map(|p| p.path.clone())).collect();
        self.idle.retain(|v| used.contains(&v.path));
        for p in &used {
            self.loader.want_strip(p);
        }
        self.seek(pos);
    }

    pub(super) fn commit(&mut self, before: Option<Vec<Track>>, pos: i64) {
        for t in &mut self.tracks {
            t.sort();
        }
        if let Some(b) = before {
            if b != self.tracks {
                self.record_undo(b);
            }
        }
        self.after_edit(pos);
    }

    /// Lo que hay que exportar: las pistas de video visibles y las de audio, con sus fundidos. La cámara de
    /// la segunda pantalla va aparte (`cam_clips`): sus piezas no son capas del lienzo, se componen encima
    /// de todo dentro de la caja del overlay.
    pub(super) fn edit(&self) -> Edit {
        let mut e = Edit { ratio: self.ratio, cam: self.cam.clone(), ..Edit::default() };
        for t in &self.tracks {
            let clips: Vec<Clip> = t
                .clips
                .iter()
                .zip(t.overlaps())
                .map(|(p, xfade)| {
                    let gain = if t.sounds() { p.eff_gain() } else { 0.0 };
                    Clip {
                        id: p.id,
                        path: p.path.clone(),
                        start: p.start,
                        len: p.len,
                        src_in: p.src_in,
                        speed: p.speed,
                        fade: (p.fade_in, p.fade_out),
                        xfade,
                        gain,
                        curves: p.curves,
                        frame: p.frame,
                    }
                })
                .collect();
            match (t.kind, t.role) {
                (TrackKind::Video, TrackRole::Normal) if !t.hidden => e.video.push(clips),
                (TrackKind::Video, TrackRole::Camera) if !t.hidden => e.cam_clips.extend(clips),
                (TrackKind::Video, _) => {}
                (TrackKind::Audio, _) => e.audio.push(clips),
            }
        }
        // La pista de cámara sin estilo (una sesión manualmente editada, por ejemplo) igual se ve.
        if !e.cam_clips.is_empty() && e.cam.is_none() {
            e.cam = Some(Overlay::new());
        }
        e
    }
}
