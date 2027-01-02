use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use super::{push_capped, Piece, Snapshot, Track, TrackKind, TrackRole, MIN_LEN};
use crate::editor::library;
use crate::editor::media::{self, Curve, Frame};
use crate::editor::EditorApp;
use crate::i18n::{tr, trf};
impl EditorApp {
    pub(in crate::editor) fn total(&self) -> i64 {
        self.tracks.iter().map(Track::end).max().unwrap_or(0)
    }

    pub(in crate::editor) fn is_empty(&self) -> bool {
        self.tracks.iter().all(|t| t.clips.is_empty())
    }

    /// Como recién abierto: sin piezas, marcadores ni proporción elegida (una edición nueva no cambiaría nada).
    pub(in crate::editor) fn is_blank(&self) -> bool {
        self.is_empty() && self.markers.is_empty() && self.ratio.is_none()
    }

    /// Pista y lugar de la pieza `id`.
    pub(in crate::editor) fn find(&self, id: u64) -> Option<(usize, usize)> {
        self.tracks.iter().enumerate().find_map(|(ti, t)| t.clips.iter().position(|p| p.id == id).map(|i| (ti, i)))
    }

    /// Los clips elegidos, cada uno con su pareja si está unido (como `group`), en el orden de las pistas.
    pub(in crate::editor) fn selected_groups(&self) -> Vec<Vec<(usize, usize)>> {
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
    pub(in crate::editor) fn selection(&self) -> Vec<(usize, usize)> {
        let mut v = self.selected_groups().concat();
        v.sort_unstable();
        v
    }

    /// La pieza elegida, si hay un solo clip elegido (su pareja va con ella).
    pub(in crate::editor) fn single(&self) -> Option<(usize, usize)> {
        match self.selected_groups().as_slice() {
            [g] => g.iter().copied().find(|&(ti, i)| self.selected.contains(&self.tracks[ti].clips[i].id)),
            _ => None,
        }
    }

    /// Elige solo la pieza `id` (con su pareja).
    pub(in crate::editor) fn select_only(&mut self, id: u64) {
        self.selected = BTreeSet::from([id]);
    }

    /// Suma la pieza `id` (con su pareja) a lo elegido o, si ya estaba, la saca.
    pub(in crate::editor) fn toggle_selected(&mut self, id: u64) {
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
    pub(in crate::editor) fn select_all(&mut self) {
        self.selected = self.tracks.iter().flat_map(|t| t.clips.iter().map(|p| p.id)).collect();
    }

    /// La pieza `id` y, si está unida, su pareja de la otra pista: lo que se edita junto.
    pub(in crate::editor) fn group(&self, id: u64) -> Vec<(usize, usize)> {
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
    pub(in crate::editor) fn is_selected(&self, p: &Piece) -> bool {
        self.selected.contains(&p.id) || (p.link != 0 && self.tracks.iter().flat_map(|t| &t.clips).any(|c| c.link == p.link && self.selected.contains(&c.id)))
    }

    /// La pieza que se ve (o se oye) en `t`: la de más arriba en la línea de tiempo.
    pub(in crate::editor) fn piece_at(&self, t: i64) -> Option<(usize, usize)> {
        self.display_order().into_iter().find_map(|ti| self.tracks[ti].clips.iter().rposition(|p| p.covers(t)).map(|i| (ti, i)))
    }

    /// Pistas en el orden en que se ven, de arriba hacia abajo: las de video de la última a la primera
    /// (la de más arriba tapa a las de abajo) y después las de audio.
    pub(in crate::editor) fn display_order(&self) -> Vec<usize> {
        let of = |k: TrackKind| (0..self.tracks.len()).filter(move |&i| self.tracks[i].kind == k);
        of(TrackKind::Video).rev().chain(of(TrackKind::Audio)).collect()
    }

    pub(in crate::editor) fn count(&self, kind: TrackKind) -> usize {
        self.tracks.iter().filter(|t| t.kind == kind).count()
    }

    /// "Video 2", "Audio 1": el número entre las pistas de su tipo. La pista de la cámara además dice su
    /// rol ("Video 2 · Cámara"), para que se entienda que ahí va el PiP de la segunda pantalla.
    pub(in crate::editor) fn track_name(&self, ti: usize) -> String {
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

    pub(in crate::editor) fn has_audio(&self, path: &Path) -> bool {
        self.loader.probe(path).is_some_and(|p| p.audio.is_some())
    }

    pub(super) fn new_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    /// La primera pista de ese tipo; si no hay, una nueva.
    pub(super) fn first_track(&mut self, kind: TrackKind) -> usize {
        if let Some(ti) = self.tracks.iter().position(|t| t.kind == kind) {
            return ti;
        }
        let id = self.new_id();
        self.tracks.push(Track::new(id, kind));
        self.tracks.len() - 1
    }

    /// Cómo está la línea ahora.
    pub(in crate::editor) fn snapshot(&self) -> Snapshot {
        Snapshot { tracks: self.tracks.clone(), markers: self.markers.clone(), ratio: self.ratio, cam: self.cam.clone() }
    }

    /// Guarda cómo estaba la línea (`before`) para poder deshacer el cambio que se hizo o se va a hacer.
    pub(in crate::editor) fn record(&mut self, before: Snapshot) {
        self.save_soon();
        push_capped(&mut self.undo, before);
        self.redo.clear();
    }

    /// Como `record`, para un cambio que solo tocó las pistas (`before`).
    pub(in crate::editor) fn record_undo(&mut self, before: Vec<Track>) {
        let s = Snapshot { tracks: before, ..self.snapshot() };
        self.record(s);
    }

    /// Como `record`, para un cambio que solo movió marcadores (`before`).
    pub(in crate::editor) fn record_markers(&mut self, before: Vec<i64>) {
        if before != self.markers {
            let s = Snapshot { markers: before, ..self.snapshot() };
            self.record(s);
        }
    }

    pub(in crate::editor) fn push_undo(&mut self) {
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
    pub(in crate::editor) fn reopen(&mut self, s: Snapshot) {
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
    pub(in crate::editor) fn new_edit(&mut self) {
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

    pub(in crate::editor) fn undo(&mut self) {
        if let Some(prev) = self.undo.pop() {
            let pos = self.pos();
            let now = self.restore(prev);
            self.redo.push(now);
            self.after_edit(pos);
        }
    }

    pub(in crate::editor) fn redo(&mut self) {
        if let Some(next) = self.redo.pop() {
            let pos = self.pos();
            let now = self.restore(next);
            push_capped(&mut self.undo, now);
            self.after_edit(pos);
        }
    }

    /// Quita de la línea, y de lo que se puede deshacer, las piezas de archivos que ya no existen (`gone`).
    pub(in crate::editor) fn forget_files(&mut self, gone: &[PathBuf]) {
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
        // Un archivo borrado no conserva la estrella: si un número se reutiliza, no la hereda.
        let before = self.favorites.len();
        self.favorites.retain(|p| !gone.contains(p));
        if self.favorites.len() != before {
            library::save_favorites(&self.favorites);
            self.favorites_gen += 1;
        }
        let pos = self.pos();
        self.after_edit(pos);
    }

    /// Un archivo cambió de lugar (`from` -> `to`): las piezas que lo usan lo siguen. Su cámara (el `.cam.mp4`
    /// que lo acompaña y se movió con él) también, en las pistas y en el historial.
    pub(in crate::editor) fn moved_file(&mut self, from: &Path, to: &Path) {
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
        // La estrella de favorito acompaña al archivo (mover un clip o renombrar su carpeta no la pierde).
        if library::rekey_favorites(&mut self.favorites, from, to) {
            library::save_favorites(&self.favorites);
            self.favorites_gen += 1;
        }
        let pos = self.pos();
        self.after_edit(pos);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::media::Overlay;
    use eframe::egui;

    fn test_app() -> EditorApp {
        let mut app = EditorApp::new(egui::Context::default(), None);
        // Sin esto, el escaneo de fondo queda volando al terminar el test (y el catálogo cambia debajo).
        #[cfg(feature = "devtools")]
        app.wait_scan();
        app
    }

    #[test]
    fn moved_file_keeps_favorite() {
        let mut app = test_app();
        let from = PathBuf::from("C:/clips/clip.mp4");
        let to = PathBuf::from("C:/clips/Juego/clip.mp4");
        app.favorites.clear();
        app.favorites.insert(from.clone());
        let gen = app.favorites_gen;
        app.moved_file(&from, &to);
        assert!(!app.favorites.contains(&from));
        assert!(app.favorites.contains(&to));
        assert!(app.favorites_gen > gen);
    }

    #[test]
    fn forget_files_removes_favorite() {
        let mut app = test_app();
        let gone = PathBuf::from("C:/clips/VALORANT 3.mp4");
        app.favorites.clear();
        app.favorites.insert(gone.clone());
        let gen = app.favorites_gen;
        app.forget_files(&[gone.clone()]);
        assert!(!app.favorites.contains(&gone));
        assert!(app.favorites_gen > gen);
    }

    #[test]
    fn undo_redo_empty_is_noop() {
        let mut app = test_app();
        let before = app.snapshot();
        app.undo();
        assert_eq!(app.markers, before.markers);
        assert_eq!(app.ratio, before.ratio);
        assert!(app.undo.is_empty() && app.redo.is_empty());
        app.redo();
        assert_eq!(app.markers, before.markers);
        assert!(app.undo.is_empty() && app.redo.is_empty());
    }

    #[test]
    fn undo_restores_tracks_markers_ratio_and_cam() {
        let mut app = test_app();
        let before = app.snapshot();
        app.record(before);
        app.markers.push(5_000_000);
        app.ratio = Some((9, 16));
        app.cam = Some(Overlay::new());
        app.tracks[0].clips.push(Piece {
            id: 42,
            path: PathBuf::from("dummy.mp4"),
            start: 0,
            len: MIN_LEN,
            src_in: 0,
            speed: 1.0,
            gain: 1.0,
            muted: false,
            link: 0,
            fade_in: 0,
            fade_out: 0,
            curves: (Curve::Even, Curve::Even),
            frame: Frame::default(),
        });

        app.undo();
        assert!(app.markers.is_empty());
        assert_eq!(app.ratio, None);
        assert!(app.cam.is_none());
        assert!(app.tracks[0].clips.is_empty());
        assert_eq!(app.redo.len(), 1);

        app.redo();
        assert_eq!(app.markers, vec![5_000_000]);
        assert_eq!(app.ratio, Some((9, 16)));
        assert!(app.cam.is_some());
        assert_eq!(app.tracks[0].clips.len(), 1);
        assert_eq!(app.tracks[0].clips[0].id, 42);
    }

    #[test]
    fn new_change_after_undo_clears_redo_stack() {
        let mut app = test_app();
        app.push_undo();
        app.markers.push(1_000_000);
        app.undo();
        assert_eq!(app.redo.len(), 1);

        app.push_undo();
        app.markers.push(2_000_000);
        assert!(app.redo.is_empty());
        assert_eq!(app.markers, vec![2_000_000]);
    }

    #[test]
    fn undo_history_is_capped_at_undo_max() {
        let mut app = test_app();
        for i in 0..125i64 {
            app.push_undo();
            app.markers = vec![i];
        }
        assert_eq!(app.undo.len(), 100);
        // El snapshot más antiguo que sobrevivió corresponde al estado previo a i=25 (markers = [24]).
        assert_eq!(app.undo[0].markers, vec![24]);
        assert_eq!(app.undo[99].markers, vec![123]);
    }

    #[test]
    fn record_markers_ignores_unchanged_and_records_diff() {
        let mut app = test_app();
        app.markers = vec![3_000_000];
        app.record_markers(vec![3_000_000]);
        assert!(app.undo.is_empty());

        app.record_markers(Vec::new());
        assert_eq!(app.undo.len(), 1);
        app.undo();
        assert!(app.markers.is_empty());
    }

    #[test]
    fn new_edit_is_undoable_and_blank_is_noop() {
        let mut app = test_app();
        app.new_edit();
        assert!(app.undo.is_empty());

        app.markers.push(7_000_000);
        app.ratio = Some((1, 1));
        app.new_edit();
        assert!(app.markers.is_empty());
        assert_eq!(app.ratio, None);
        assert_eq!(app.undo.len(), 1);

        app.undo();
        assert_eq!(app.markers, vec![7_000_000]);
        assert_eq!(app.ratio, Some((1, 1)));
    }
}
