//! Tema de la interfaz y animaciones (`ui.json` en la carpeta de la app). No va en `config.json`.

use std::path::PathBuf;
use std::time::SystemTime;

use eframe::egui;
use serde::{Deserialize, Serialize};

use crate::log::{app_dir, write_file};

const FILE: &str = "ui.json";

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
  #[default]
  Dark,
  Light,
  System,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(default)]
pub struct UiPrefs {
  pub theme: ThemeMode,
  pub reduce_animations: bool,
  pub surface_finish: crate::ui::theme::SurfaceFinish,
  pub color_skin: crate::ui::theme::ColorSkin,
}

impl Default for UiPrefs {
  fn default() -> Self {
    Self {
      theme: ThemeMode::Dark,
      reduce_animations: false,
      surface_finish: crate::ui::theme::SurfaceFinish::Liquid,
      color_skin: crate::ui::theme::ColorSkin::Default,
    }
  }
}

impl UiPrefs {
  /// Preferencias de fábrica para una instalación sin `ui.json`: oscuro, acabado Estudio y skin Esmeralda.
  /// No es `Default` a propósito: un `ui.json` existente (aunque le falten campos) sigue usando Liquid/Default.
  pub fn fresh() -> Self {
    Self {
      theme: ThemeMode::Dark,
      reduce_animations: false,
      surface_finish: crate::ui::theme::SurfaceFinish::Studio,
      color_skin: crate::ui::theme::ColorSkin::Emerald,
    }
  }
}

impl ThemeMode {
  pub fn label(self) -> &'static str {
    match self {
      ThemeMode::Dark => crate::i18n::tr!("Oscuro", "Dark", "Escuro"),
      ThemeMode::Light => crate::i18n::tr!("Claro", "Light", "Claro"),
      ThemeMode::System => crate::i18n::tr!("Sistema", "System", "Sistema"),
    }
  }
}

pub fn ui_path() -> PathBuf {
  app_dir().join(FILE)
}

pub fn ui_mtime() -> Option<SystemTime> {
  std::fs::metadata(ui_path()).and_then(|m| m.modified()).ok()
}

/// Marca de cambio para recargar sin leer el archivo en cada cuadro.
pub fn ui_sig() -> u64 {
  ui_mtime()
    .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
    .map(|d| d.as_nanos() as u64)
    .unwrap_or(0)
}

pub fn load() -> UiPrefs {
  match std::fs::read_to_string(ui_path()) {
    Ok(s) => serde_json::from_str(s.trim_start_matches('\u{feff}')).unwrap_or_default(),
    // Sin ui.json (primera vez): el look nuevo de fábrica. Si el archivo existe, manda lo que diga.
    Err(e) if e.kind() == std::io::ErrorKind::NotFound => UiPrefs::fresh(),
    // Cualquier otro error de lectura (permisos, etc.): preferencias de siempre.
    Err(_) => UiPrefs::default(),
  }
}

pub fn save(prefs: &UiPrefs) {
  if let Ok(s) = serde_json::to_string_pretty(prefs) {
    let _ = write_file(FILE, &s);
  }
}

pub fn resolve_dark(theme: ThemeMode) -> bool {
  match theme {
    ThemeMode::Dark => true,
    ThemeMode::Light => false,
    ThemeMode::System => system_prefers_dark(),
  }
}

/// Valor de `AppsUseLightTheme` (o marcador si falla la lectura), para detectar cambios de Windows.
pub fn system_theme_token() -> u32 {
  use windows::core::PCWSTR;
  use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};

  let subkey = wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
  let value = wide("AppsUseLightTheme");
  let mut data = 0u32;
  let mut size = std::mem::size_of::<u32>() as u32;
  let ok = unsafe {
    RegGetValueW(
      HKEY_CURRENT_USER,
      PCWSTR(subkey.as_ptr()),
      PCWSTR(value.as_ptr()),
      RRF_RT_REG_DWORD,
      None,
      Some(&mut data as *mut u32 as *mut _),
      Some(&mut size),
    )
    .is_ok()
  };
  if ok { data } else { u32::MAX }
}

/// El editor consulta el tema por cuadro; leer el registro cuesta ~30 µs por llamada,
/// así que con "Sistema" solo sondeamos a este intervalo (el cambio igual se detecta en <=2 s).
const SYSTEM_THEME_CHECK_MS: u64 = 2000;
static LAST_SYS_THEME_CHECK_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn now_unix_ms() -> u64 {
  SystemTime::now()
    .duration_since(SystemTime::UNIX_EPOCH)
    .map(|d| d.as_millis() as u64)
    .unwrap_or(0)
}

/// Helper puro para tests: corresponde sondear el registro en este cuadro.
fn registry_check_due(now_ms: u64, last_check_ms: u64) -> bool {
  now_ms.saturating_sub(last_check_ms) >= SYSTEM_THEME_CHECK_MS
}

/// Si el tema es Sistema y Windows cambió claro/oscuro, vuelve a aplicar el estilo.
/// Sondea el registro a lo sumo cada `SYSTEM_THEME_CHECK_MS`, no por cuadro.
pub fn sync_system_theme(ctx: &egui::Context, prefs: &UiPrefs, last: &mut Option<u32>) {
  if prefs.theme != ThemeMode::System {
    *last = None;
    return;
  }
  let now = now_unix_ms();
  let last_check = LAST_SYS_THEME_CHECK_MS.load(std::sync::atomic::Ordering::Relaxed);
  if !registry_check_due(now, last_check) {
    return;
  }
  LAST_SYS_THEME_CHECK_MS.store(now, std::sync::atomic::Ordering::Relaxed);
  let tok = system_theme_token();
  if last.replace(tok) != Some(tok) {
    apply_appearance(ctx, prefs);
  }
}

pub fn apply_appearance(ctx: &egui::Context, prefs: &UiPrefs) {
  let dark = resolve_dark(prefs.theme);
  crate::ui::theme::set_active(dark, prefs.color_skin, prefs.surface_finish);
  crate::ui::theme::apply_reduced_motion(prefs.reduce_animations);
  crate::ui_kit::theme::set_user_reduce_animations(prefs.reduce_animations);
  let egui_theme = match prefs.theme {
    ThemeMode::Dark => egui::ThemePreference::Dark,
    ThemeMode::Light => egui::ThemePreference::Light,
    ThemeMode::System => egui::ThemePreference::System,
  };
  ctx.options_mut(|o| o.theme_preference = egui_theme);
  // Barra de título nativa acorde al tema de la app (en Windows, oscura con tema oscuro).
  ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(if dark { egui::SystemTheme::Dark } else { egui::SystemTheme::Light }));
  crate::ui_kit::theme::apply_style(ctx, dark);
}

fn system_prefers_dark() -> bool {
  use windows::core::PCWSTR;
  use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};

  let key = HKEY_CURRENT_USER;
  let subkey = wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
  let value = wide("AppsUseLightTheme");
  let mut data = 0u32;
  let mut size = std::mem::size_of::<u32>() as u32;
  let ok = unsafe {
    RegGetValueW(
      key,
      PCWSTR(subkey.as_ptr()),
      PCWSTR(value.as_ptr()),
      RRF_RT_REG_DWORD,
      None,
      Some(&mut data as *mut u32 as *mut _),
      Some(&mut size),
    )
    .is_ok()
  };
  if ok {
    data == 0
  } else {
    true
  }
}

fn wide(s: &str) -> Vec<u16> {
  use std::os::windows::ffi::OsStrExt;
  std::ffi::OsStr::new(s).encode_wide().chain([0]).collect()
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::fs;

  /// Los tests que escriben `ui.json` en la carpeta temporal del proceso no corren a la vez entre sí.
  static UI_FILE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

  #[test]
  fn missing_ui_json_gets_studio_emerald_and_old_file_keeps_its_values() {
    let _g = UI_FILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let p = ui_path();
    let _ = fs::remove_file(&p);
    // Sin ui.json: de fábrica, oscuro + Estudio + Esmeralda.
    let fresh = load();
    assert_eq!(fresh, UiPrefs::fresh());
    assert_eq!(fresh.theme, ThemeMode::Dark);
    assert_eq!(fresh.surface_finish, crate::ui::theme::SurfaceFinish::Studio);
    assert_eq!(fresh.color_skin, crate::ui::theme::ColorSkin::Emerald);
    // UiPrefs::default() sigue igual (Liquid/Default).
    assert_eq!(UiPrefs::default().surface_finish, crate::ui::theme::SurfaceFinish::Liquid);
    assert_eq!(UiPrefs::default().color_skin, crate::ui::theme::ColorSkin::Default);
    // Un ui.json viejo (Obsidian + default, sin campos nuevos) no cambia al cargar.
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(&p, r#"{"theme":"dark","reduce_animations":false,"surface_finish":"obsidian","color_skin":"default"}"#).unwrap();
    let old = load();
    assert_eq!(old.surface_finish, crate::ui::theme::SurfaceFinish::Obsidian);
    assert_eq!(old.color_skin, crate::ui::theme::ColorSkin::Default);
    assert_eq!(old.theme, ThemeMode::Dark);
    // Un ui.json viejo al que le faltan acabado/color tampoco se migra a Estudio/Esmeralda.
    fs::write(&p, r#"{"theme":"light"}"#).unwrap();
    let partial = load();
    assert_eq!(partial.theme, ThemeMode::Light);
    assert_eq!(partial.surface_finish, crate::ui::theme::SurfaceFinish::Liquid);
    assert_eq!(partial.color_skin, crate::ui::theme::ColorSkin::Default);
    let _ = fs::remove_file(&p);
  }

  #[test]
  fn ui_json_roundtrip_uses_test_app_dir() {
    let _g = UI_FILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let p = ui_path();
    let _ = fs::remove_file(&p);
    // Todos los skins (los tres nuevos incluidos) hacen roundtrip por ui.json.
    for (i, skin) in crate::ui::theme::ColorSkin::ALL.into_iter().enumerate() {
      let prefs = UiPrefs {
        theme: if i % 2 == 0 { ThemeMode::Light } else { ThemeMode::Dark },
        reduce_animations: i % 2 == 0,
        surface_finish: crate::ui::theme::SurfaceFinish::Obsidian,
        color_skin: skin,
      };
      save(&prefs);
      assert!(p.starts_with(std::env::temp_dir()));
      assert_eq!(load(), prefs, "roundtrip de {skin:?}");
    }
    let _ = fs::remove_file(&p);
  }

  #[test]
  fn legacy_ui_json_keeps_loading_old_skin_names() {
    // Un ui.json de antes (solo skins viejos en snake_case) sigue cargando igual.
    let old: UiPrefs = serde_json::from_str(r#"{"theme":"light","reduce_animations":false,"surface_finish":"obsidian","color_skin":"oxid"}"#).unwrap();
    assert_eq!(old.color_skin, crate::ui::theme::ColorSkin::Oxid);
    assert_eq!(old.surface_finish, crate::ui::theme::SurfaceFinish::Obsidian);
    assert_eq!(old.theme, ThemeMode::Light);
    let ruby: UiPrefs = serde_json::from_str(r#"{"color_skin":"ruby"}"#).unwrap();
    assert_eq!(ruby.color_skin, crate::ui::theme::ColorSkin::Ruby);
    // Y los skins nuevos se leen por su nombre.
    for (name, skin) in [("onyx", crate::ui::theme::ColorSkin::Onyx), ("pearl", crate::ui::theme::ColorSkin::Pearl), ("aurora", crate::ui::theme::ColorSkin::Aurora)] {
      let p: UiPrefs = serde_json::from_str(&format!(r#"{{"color_skin":"{name}"}}"#)).unwrap();
      assert_eq!(p.color_skin, skin);
      assert_eq!(p.surface_finish, crate::ui::theme::SurfaceFinish::Liquid);
    }
  }

  #[test]
  fn registry_check_due_throttles_and_wraps_safely() {
    let t0 = 1_767_000_000_000u64; // epoch ms realista
    // Cumple intervalo: sondea.
    assert!(registry_check_due(t0, t0 - SYSTEM_THEME_CHECK_MS));
    assert!(registry_check_due(t0, t0 - 10 * SYSTEM_THEME_CHECK_MS));
    // Menos de 2 s: no sondea.
    assert!(!registry_check_due(t0, t0 - 1_500));
    assert!(!registry_check_due(t0, t0));
    // Reloj hacia atrás (cambio de hora): saturating da 0, no fuerza sondeo por un delta masivo;
    // el sondeo se reanuda cuando el reloj real alcanza last + intervalo.
    assert!(!registry_check_due(500, t0));
  }

  #[test]
  fn legacy_ui_json_defaults_new_skin_and_finish() {
    let prefs: UiPrefs = serde_json::from_str(r#"{"theme":"dark","reduce_animations":true}"#).unwrap();
    assert!(prefs.reduce_animations);
    assert_eq!(prefs.surface_finish, crate::ui::theme::SurfaceFinish::Liquid);
    assert_eq!(prefs.color_skin, crate::ui::theme::ColorSkin::Default);
  }
}