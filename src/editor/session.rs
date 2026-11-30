//! La edición en curso (%APPDATA%\Clippy\session.json): se guarda sola mientras se edita y al cerrar el editor,
//! y al abrirlo vuelve tal cual. Guarda solo las referencias a los archivos y los números de la edición (ni el
//! deshacer ni los videos).

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::i18n::trf;
use crate::log::{app_dir, log, write_file};
use super::panels::ZOOM_MAX;
use super::timeline::Snapshot;
use super::EditorApp;

const FILE: &str = "session.json";
/// Un cambio se guarda este rato después, y nunca mientras se arrastra: así repetir un atajo o arrastrar no
/// escribe en el disco en cada cuadro, y matar el proceso pierde como mucho esto.
pub(super) const SAVE_DELAY: Duration = Duration::from_secs(2);

#[derive(Serialize, Deserialize)]
struct Session {
    timeline: Snapshot,
    /// Cursor de reproducción, zoom y desplazamiento de la línea de tiempo.
    pos: i64,
    zoom: f32,
    scroll: f32,
}

/// La sesión guardada. Si no se puede leer (archivo roto, de otra versión), se anota y se arranca vacío.
fn load() -> Option<Session> {
    let text = match std::fs::read_to_string(app_dir().join(FILE)) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => {
            log(&format!("editor: no se pudo leer {FILE}, arranca vacío: {e}"));
            return None;
        }
    };
    serde_json::from_str(&text).map_err(|e| log(&format!("editor: {FILE} no se entiende, arranca vacío: {e}"))).ok()
}

impl EditorApp {
    /// Vuelve a la última edición, con el cursor y el zoom donde estaban. Si faltan archivos, saca sus piezas y
    /// devuelve el aviso.
    pub(super) fn restore_session(&mut self) -> Option<String> {
        let s = load()?;
        self.reopen(s.timeline);
        let notice = self.forget_missing();
        self.zoom = s.zoom.clamp(1.0, ZOOM_MAX);
        self.set_scroll = Some(s.scroll.max(0.0));
        self.after_edit(s.pos);
        notice
    }

    /// Saca las piezas de archivos que ya no existen y dice cuántos clips (una imagen con su sonido es uno) y de
    /// qué archivos.
    fn forget_missing(&mut self) -> Option<String> {
        let paths: HashSet<&PathBuf> = self.tracks.iter().flat_map(|t| &t.clips).map(|p| &p.path).collect();
        let gone: Vec<PathBuf> = paths.into_iter().filter(|p| !p.exists()).cloned().collect();
        if gone.is_empty() {
            return None;
        }
        let mut links = HashSet::new();
        let n = self.tracks.iter().flat_map(|t| &t.clips).filter(|p| gone.contains(&p.path) && (p.link == 0 || links.insert(p.link))).count();
        let names: Vec<String> = gone.iter().map(|p| p.file_name().unwrap_or(p.as_os_str()).to_string_lossy().into_owned()).collect();
        log(&format!("editor: faltan archivos de la sesión, se sacan sus piezas: {}", gone.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", ")));
        self.forget_files(&gone);
        let files = names.join(", ");
        Some(if n == 1 {
            trf!("Se quitó 1 clip de {files} porque el archivo ya no está", "Removed 1 clip of {files} because the file is gone", "1 clipe de {files} foi removido porque o arquivo não existe mais")
        } else if gone.len() == 1 {
            trf!("Se quitaron {n} clips de {files} porque el archivo ya no está", "Removed {n} clips of {files} because the file is gone", "{n} clipes de {files} foram removidos porque o arquivo não existe mais")
        } else {
            trf!("Se quitaron {n} clips de {files} porque esos archivos ya no están", "Removed {n} clips of {files} because those files are gone", "{n} clipes de {files} foram removidos porque esses arquivos não existem mais")
        })
    }

    /// La línea cambió: se guarda dentro de SAVE_DELAY (ver `autosave`).
    pub(super) fn save_soon(&mut self) {
        if self.save_at.is_none() {
            self.save_at = Some(Instant::now() + SAVE_DELAY);
            self.ctx.request_repaint_after(SAVE_DELAY);
        }
    }

    /// En cada cuadro: guarda si ya es hora. Mientras se arrastra espera (al soltar hay otro cuadro).
    pub(super) fn autosave(&mut self) {
        let Some(at) = self.save_at else { return };
        if self.ctx.input(|i| i.pointer.any_down()) {
            return;
        }
        let wait = at.saturating_duration_since(Instant::now());
        if wait.is_zero() {
            self.save_session();
        } else {
            self.ctx.request_repaint_after(wait);
        }
    }

    pub(super) fn save_session(&mut self) {
        self.save_at = None;
        let s = Session { timeline: self.snapshot(), pos: self.pos(), zoom: self.zoom, scroll: self.scroll_x };
        let r = serde_json::to_string(&s).map_err(std::io::Error::from).and_then(|json| write_file(FILE, &json));
        if let Err(e) = r {
            log(&format!("editor: no se pudo guardar {FILE}: {e}"));
        }
    }
}
