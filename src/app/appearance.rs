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
  let Ok(s) = std::fs::read_to_string(ui_path()) else {
    return UiPrefs::default();
  };
  serde_json::from_str(s.trim_start_matches('\u{feff}')).unwrap_or_default()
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

/// Si el tema es Sistema y Windows cambió claro/oscuro, vuelve a aplicar el estilo.
pub fn sync_system_theme(ctx: &egui::Context, prefs: &UiPrefs, last: &mut Option<u32>) {
  if prefs.theme != ThemeMode::System {
    *last = None;
    return;
  }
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

  #[test]
  fn ui_json_roundtrip_uses_test_app_dir() {
    let p = ui_path();
    let _ = fs::remove_file(&p);
    let prefs = UiPrefs {
      theme: ThemeMode::Light,
      reduce_animations: true,
      surface_finish: crate::ui::theme::SurfaceFinish::Obsidian,
      color_skin: crate::ui::theme::ColorSkin::Oxid,
    };
    save(&prefs);
    assert!(p.starts_with(std::env::temp_dir()));
    assert_eq!(load(), prefs);
    let _ = fs::remove_file(&p);
  }

  #[test]
  fn legacy_ui_json_defaults_new_skin_and_finish() {
    let prefs: UiPrefs = serde_json::from_str(r#"{"theme":"dark","reduce_animations":true}"#).unwrap();
    assert!(prefs.reduce_animations);
    assert_eq!(prefs.surface_finish, crate::ui::theme::SurfaceFinish::Liquid);
    assert_eq!(prefs.color_skin, crate::ui::theme::ColorSkin::Default);
  }
}