//! Pedidos de navegación entre procesos: la ventana que manda escribe `nav-editor.json` o
//! `nav-ajustes.json` en la carpeta de la app (destino + hora) y abre (o trae al frente) la otra
//! ventana; la que arranca o recibe el aviso lo lee, lo borra y lo aplica si sigue vigente.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::app::mode::{Mode, Window};
use crate::log::app_dir;

/// Un pedido más viejo que esto (o con hora muy adelantada) se ignora.
pub const MAX_AGE_SECS: u64 = 15;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Dest {
    MisClips,
    Editor,
    Exported,
    Settings,
}

#[derive(Serialize, Deserialize)]
struct Request {
    dest: Dest,
    time: u64,
}

fn file_name(win: Window) -> &'static str {
    match win {
        Window::Editor => "nav-editor.json",
        Window::Settings => "nav-ajustes.json",
    }
}

fn file_path(win: Window) -> PathBuf {
    app_dir().join(file_name(win))
}

/// Escribe el pedido para el editor y lo abre (si ya está abierto, ese proceso lo trae al frente).
pub fn open_editor(dest: Dest) {
    write(Window::Editor, dest);
    Mode::Editor(None).launch();
}

/// Escribe el pedido para Ajustes y lo abre (si ya está abierto, ese proceso lo trae al frente).
pub fn open_settings() {
    write(Window::Settings, Dest::Settings);
    Mode::Settings.launch();
}

fn write(win: Window, dest: Dest) {
    let req = Request { dest, time: now_secs() };
    // Temporal + rename: la otra ventana nunca lee un pedido a medio escribir.
    let _ = crate::log::write_file(file_name(win), &serde_json::to_string(&req).unwrap_or_default());
}

/// Lee y borra el pedido pendiente de esta ventana, si sigue vigente.
pub fn take(win: Window) -> Option<Dest> {
    take_from(&file_path(win), now_secs())
}

fn take_from(path: &Path, now: u64) -> Option<Dest> {
    let text = std::fs::read_to_string(path).ok()?;
    let _ = std::fs::remove_file(path);
    parse(&text, now)
}

fn parse(text: &str, now: u64) -> Option<Dest> {
    let req: Request = serde_json::from_str(text).ok()?;
    (now.abs_diff(req.time) <= MAX_AGE_SECS).then_some(req.dest)
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("clipez-nav-test-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("nav-editor.json")
    }

    #[test]
    fn valid_request_is_read_and_deleted() {
        let path = temp_path("valido");
        std::fs::write(&path, r#"{"dest":"exported","time":1000}"#).unwrap();
        assert_eq!(take_from(&path, 1000), Some(Dest::Exported));
        assert!(!path.exists(), "el archivo se borra al leerlo");
        // Exactamente 15 s todavía vale.
        std::fs::write(&path, r#"{"dest":"mis-clips","time":1000}"#).unwrap();
        assert_eq!(take_from(&path, 1015), Some(Dest::MisClips));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn old_request_is_ignored_and_deleted() {
        let path = temp_path("viejo");
        std::fs::write(&path, r#"{"dest":"editor","time":1000}"#).unwrap();
        assert_eq!(take_from(&path, 1016), None);
        assert!(!path.exists(), "también se borra para no dejarlo colgado");
        // Una hora muy adelantada tampoco vale.
        std::fs::write(&path, r#"{"dest":"settings","time":5000}"#).unwrap();
        assert_eq!(take_from(&path, 1000), None);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn broken_request_is_ignored_and_deleted() {
        let path = temp_path("roto");
        for broken in ["", "{", "no es json", r#"{"dest":"volver","time":1000}"#, r#"{"dest":"editor"}"#] {
            std::fs::write(&path, broken).unwrap();
            assert_eq!(take_from(&path, 1000), None, "no debería aceptar {broken:?}");
            assert!(!path.exists());
        }
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn missing_file_is_none() {
        let path = temp_path("falta");
        assert_eq!(take_from(&path, 1000), None);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn write_leaves_a_valid_request_and_no_temp() {
        // `write` escribe con `log::write_file` (temporal + rename) en la carpeta de la app de test.
        write(Window::Settings, Dest::Exported);
        let tmp = crate::log::app_dir().join("nav-ajustes.json.tmp");
        assert!(!tmp.exists(), "el temporal no tiene que quedar");
        assert_eq!(take(Window::Settings), Some(Dest::Exported));
        assert!(!file_path(Window::Settings).exists(), "take lo borra al leerlo");
    }
}
