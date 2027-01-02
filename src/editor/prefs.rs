//! Preferencias propias del editor (%APPDATA%\Clippy\editor.json): atajos de teclado, últimas
//! opciones de exportación, tamaño de los paneles y el imán. Solo el editor las lee y las escribe.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::export::Quality;
use super::library::{LibSort, LibView};
use super::shortcuts::Keys;
use crate::log::app_dir;

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
#[serde(default)]
pub(super) struct Prefs {
    /// Atajos que el usuario cambió (id de acción -> combinación).
    #[serde(alias = "editor_keys")]
    pub(super) keys: Keys,
    /// Últimas opciones de exportación (0 = como el original).
    pub(super) export_height: u32,
    pub(super) export_fps: u32,
    pub(super) export_quality: Quality,
    pub(super) export_size_mb: u32,
    /// Carpeta de la última exportación: relativa a la de clips si está adentro (así la sigue si cambia),
    /// absoluta si no. None = todavía no se exportó nada (ver `EditorApp::export_dir`).
    pub(super) export_dir: Option<PathBuf>,
    /// Tamaño de los paneles (puntos), como los dejó el usuario arrastrando sus bordes.
    pub(super) library_w: f32,
    pub(super) props_w: f32,
    pub(super) timeline_h: f32,
    /// Parte del alto de las pistas que usan las de video (el resto es de las de audio).
    pub(super) lane_split: f32,
    /// Imán: las piezas de cada pista quedan pegadas una detrás de la otra.
    pub(super) magnet: bool,
    /// Orden de la vista Mis clips (los filtros no se guardan).
    pub(super) lib_sort: LibSort,
    /// Vista de Mis clips: cuadrícula, lista o Bento.
    pub(super) lib_view: LibView,
    /// Panel de detalles abierto en Mis clips.
    pub(super) lib_details: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            keys: Keys::new(),
            export_height: 0,
            export_fps: 0,
            export_quality: Quality::Recommended,
            export_size_mb: 25,
            export_dir: None,
            library_w: 320.0,
            props_w: 290.0,
            timeline_h: 268.0,
            lane_split: 0.6,
            magnet: true,
            lib_sort: LibSort::ModifiedDesc,
            lib_view: LibView::Grid,
            lib_details: true,
        }
    }
}

const FILE: &str = "editor.json";

fn path() -> PathBuf {
    app_dir().join(FILE)
}

fn read(p: &Path) -> Option<Prefs> {
    let s = std::fs::read_to_string(p).ok()?;
    serde_json::from_str(s.trim_start_matches('\u{feff}')).ok()
}

impl Prefs {
    pub(super) fn load() -> Prefs {
        if let Some(p) = read(&path()) {
            return p;
        }
        // Antes (hasta 0.2.0) se guardaban en config.json, con los mismos nombres salvo `editor_keys`.
        let p = read(&crate::config::config_path()).unwrap_or_default();
        p.save();
        p
    }

    pub(super) fn save(&self) {
        let _ = crate::log::write_file(FILE, &serde_json::to_string_pretty(self).unwrap_or_default());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_editor_json_gets_default_sort_view_and_details() {
        let old: Prefs = serde_json::from_str(r#"{"export_height":1080,"magnet":false}"#).unwrap();
        assert_eq!(old.export_height, 1080);
        assert!(!old.magnet);
        assert_eq!(old.lib_sort, LibSort::ModifiedDesc);
        assert_eq!(old.lib_view, LibView::Grid);
        assert!(old.lib_details);
        // Lo nuevo se guarda y se vuelve a leer igual.
        let mut p = old.clone();
        p.lib_sort = LibSort::TitleAsc;
        p.lib_view = LibView::Bento;
        p.lib_details = false;
        let back: Prefs = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(back.lib_sort, LibSort::TitleAsc);
        assert_eq!(back.lib_view, LibView::Bento);
        assert!(!back.lib_details);
        let list: Prefs = serde_json::from_str(r#"{"lib_view":"List"}"#).unwrap();
        assert_eq!(list.lib_view, LibView::List);
    }
}
