use std::path::PathBuf;

use super::{Piece, Track, TrackKind, TrackRole, MAX_TRACKS, MIN_LEN};
use crate::editor::media::{self, Curve, Frame, Overlay};
use crate::editor::EditorApp;
use crate::i18n::{tr, trf};
impl EditorApp {
    /// El estilo de la cámara (esquina y tamaño de su caja), si alguna vez se encendió.
    pub(in crate::editor) fn cam_of(&self) -> Option<&Overlay> {
        self.cam.as_ref()
    }

    /// Si alguna pieza de video normal tiene su `.cam.mp4` al lado: de cualquiera puede salir la cámara,
    /// no solo de la primera. Se recuerda: preguntarlo recorre la línea y consulta el disco por cada pieza
    /// (en un HDD son decenas de ms), y el panel lo pregunta en cada cuadro mientras hay un clip elegido.
    /// Se olvida al cambiar la línea (`after_edit`) y cuando el vigilante avisa que cambió la carpeta de clips
    /// (`request_scan`). Un `.cam.mp4` que aparezca o desaparezca en una carpeta importada fuera del vigilante
    /// se refleja recién en el próximo `after_edit` o `request_scan` (por ejemplo, al editar o refrescar).
    pub(in crate::editor) fn has_cam(&mut self) -> bool {
        if let Some(v) = self.has_cam_cache {
            return v;
        }
        let v = self
            .tracks
            .iter()
            .filter(|t| t.kind == TrackKind::Video && t.role == TrackRole::Normal)
            .any(|t| t.clips.iter().any(|p| media::cam_path(&p.path).is_some()));
        self.has_cam_cache = Some(v);
        v
    }

    /// La pista de cámara (índice), si ya está.
    pub(in crate::editor) fn cam_track(&self) -> Option<usize> {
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
            self.set_message(Some((false, self.cam_track_full_msg(), None)));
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
    pub(super) fn add_cam_for(&mut self, main: &Piece) {
        let Some(p) = self.cam_piece(main) else { return };
        if let Some(ct) = self.cam_track_new(true) {
            self.tracks[ct].clips.push(p);
            self.tracks[ct].sort();
        }
    }

    /// Enciende la cámara: la pista Camera a la vista y, si no tiene ninguna pieza, una por cada tramo de
    /// video principal con su `.cam.mp4`. Lo que la pista ya tiene no se toca: los recortes quedan.
    pub(in crate::editor) fn cam_enable(&mut self) {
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
    pub(in crate::editor) fn set_cam(&mut self, f: impl FnOnce(&mut Overlay)) {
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
    pub(in crate::editor) fn set_cam_raw(&mut self, ov: Overlay) {
        if self.cam.is_some() {
            self.cam = Some(ov);
        }
    }

    /// La pieza de cámara elegida (ella misma o su pareja), si hay un solo clip elegido y es de la pista de
    /// cámara: su caja se ajusta desde el panel y el lienzo, su imagen no.
    pub(in crate::editor) fn selected_cam(&self) -> Option<(usize, usize)> {
        let (ti, i) = self.single()?;
        self.group(self.tracks[ti].clips[i].id)
            .into_iter()
            .find(|&(ti, _)| self.tracks[ti].kind == TrackKind::Video && self.tracks[ti].role == TrackRole::Camera)
    }

    /// La pieza de cámara que se ve en `t` (la de arriba si dos se pisan), si la pista de cámara está a la
    /// vista; None si no se ve nada.
    pub(in crate::editor) fn cam_piece_at(&self, t: i64) -> Option<u64> {
        let ti = self.cam_track()?;
        if self.tracks[ti].hidden {
            return None;
        }
        self.tracks[ti].clips.iter().filter(|p| p.covers(t)).max_by_key(|p| p.start).map(|p| p.id)
    }

    /// Esconde la cámara: la pista queda (con sus piezas y recortes), se vuelve a ver con su botón del ojo o
    /// con «Mostrar la cámara».
    pub(in crate::editor) fn clear_cam(&mut self) {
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
    pub(in crate::editor) fn cam_remove(&mut self) {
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
    pub(in crate::editor) fn cam_resync(&mut self) -> (bool, bool) {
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
            self.set_message(Some((false, self.cam_track_full_msg(), None)));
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
    pub(in crate::editor) fn cam_resync_action(&mut self) {
        let (changed, approx) = self.cam_resync();
        if changed && approx {
            self.set_message(Some((
                false,
                tr!(
                    "La cámara quedó alineada de forma aproximada: la grabadora no anotó el corrimiento de alguna segunda pantalla.",
                    "The camera was roughly aligned: the recorder didn't note the offset of a second screen.",
                    "A câmera ficou alinhada aproximadamente: a gravadora não anotou o deslocamento de alguma segunda tela."
                )
                .into(),
                None,
            )));
        } else if !changed && self.message.is_none() {
            // Sin cambios y sin aviso de otro motivo (por ejemplo, «no queda lugar», que ya dejó
            // `cam_resync`): recién ahí corresponde decir que ya estaba alineada.
            self.set_message(Some((
                false,
                tr!(
                    "La cámara ya está alineada con el video principal.",
                    "The camera is already aligned with the main video.",
                    "A câmera já está alinhada com o vídeo principal."
                )
                .into(),
                None,
            )));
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
    pub(in crate::editor) fn cam_show(&mut self, a: i64, b: i64, on: bool) {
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::timeline::{Track, MIN_LEN};

    #[test]
    fn has_cam_is_cached_and_forgotten_when_the_timeline_changes() {
        let dir = std::env::temp_dir().join(format!("clippy-has-cam-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let main = dir.join("clip.mp4");
        let cam = dir.join("clip.cam.mp4");
        std::fs::write(&main, b"x").unwrap();
        let mut app = EditorApp::new(eframe::egui::Context::default(), None);
        #[cfg(feature = "devtools")]
        app.wait_scan();
        app.tracks = vec![Track::new(1, TrackKind::Video), Track::new(2, TrackKind::Audio)];
        app.tracks[0].clips.push(Piece {
            id: 10,
            path: main,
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
        assert!(!app.has_cam());
        // Aparece el .cam al lado: sin cambios en la línea (ni aviso del vigilante) se recuerda lo anterior.
        std::fs::write(&cam, b"x").unwrap();
        assert!(!app.has_cam());
        // Cualquier edición olvida lo recordado y vuelve a mirar el disco.
        app.after_edit(0);
        assert!(app.has_cam());
        std::fs::remove_file(&cam).unwrap();
        app.after_edit(0);
        assert!(!app.has_cam());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
