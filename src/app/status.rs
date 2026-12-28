//! Estado de la grabadora para la ventana principal, que corre en otro proceso: con qué codifica, qué juego
//! está grabando y por qué no puede grabar. La bandeja lo escribe en recorder.json solo cuando cambia; la ventana lo relee al
//! enterarse de un cambio en la carpeta de la app.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::i18n::{tr, trf};
use crate::log::app_dir;
use crate::record::Device;

#[derive(Serialize, Deserialize, Default, Clone, PartialEq)]
pub struct Status {
    /// Con qué está grabando (None: en pausa o todavía arrancando).
    pub device: Option<Device>,
    /// Por qué no puede grabar (se reintenta solo).
    pub error: Option<String>,
    /// Juego que detectó la grabadora (lo muestran el tooltip de la bandeja y la ventana principal).
    #[serde(default)]
    pub game: Option<String>,
    /// Por qué los clips no tienen el juego (Windows no le pasa sus imágenes a Clippy; se reintenta solo).
    #[serde(default)]
    pub hidden: Option<String>,
}

/// Estado resumido de la grabadora para la pill del editor y la tarjeta de ajustes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveState {
    Closed,
    Paused,
    Starting,
    Recording,
    GameHidden,
    Error,
}

/// Traduce `recorder.json`, si la bandeja está viva y si la grabación está prendida en config.
pub fn live(main_running: bool, recording_enabled: bool, st: &Status) -> LiveState {
    if !main_running {
        return LiveState::Closed;
    }
    if !recording_enabled {
        return LiveState::Paused;
    }
    if st.error.is_some() {
        return LiveState::Error;
    }
    if st.hidden.is_some() {
        return LiveState::GameHidden;
    }
    if st.device.is_none() {
        return LiveState::Starting;
    }
    LiveState::Recording
}

/// Título corto del estado (ES/EN/PT).
pub fn live_title(state: LiveState) -> &'static str {
    match state {
        LiveState::Closed => tr!("Grabadora cerrada", "Recorder closed", "Gravador fechado"),
        LiveState::Paused => tr!("En pausa", "Paused", "Pausado"),
        LiveState::Starting => tr!("Iniciando…", "Starting…", "Iniciando…"),
        LiveState::Recording => tr!("Grabando", "Recording", "Gravando"),
        LiveState::GameHidden => tr!("No ve el juego", "Can't see the game", "Não vê o jogo"),
        LiveState::Error => tr!("No puede grabar", "Can't record", "Não consegue gravar"),
    }
}

/// Segunda línea: duración **configurada** (`cfg.seconds`), no el buffer real.
pub fn live_detail(state: LiveState, cfg: &Config, st: &Status, hotkey_label: impl FnOnce() -> String) -> String {
    match state {
        LiveState::Closed => tr!(
            "Iniciala desde Ajustes o la bandeja",
            "Start it from Settings or the tray",
            "Inicie pelos Ajustes ou pela bandeja"
        )
        .to_string(),
        LiveState::Paused => tr!(
            "No se está guardando nada",
            "Nothing is being saved",
            "Nada está sendo salvo"
        )
        .to_string(),
        LiveState::Starting => tr!(
            "Preparando captura de pantalla…",
            "Preparing screen capture…",
            "Preparando captura de tela…"
        )
        .to_string(),
        LiveState::Recording => {
            let key = hotkey_label();
            let secs = crate::ui_kit::theme::fmt_secs(cfg.seconds);
            trf!(
                "{key} guarda los últimos {secs}",
                "{key} saves the last {secs}",
                "{key} salva os últimos {secs}"
            )
        }
        LiveState::GameHidden => st.hidden.clone().unwrap_or_default(),
        LiveState::Error => st
            .error
            .as_ref()
            .map(|e| trf!("{e} ClipEz vuelve a intentar solo.", "{e} ClipEz keeps trying by itself.", "{e} O ClipEz tenta de novo sozinho."))
            .unwrap_or_else(|| {
                tr!(
                    "ClipEz vuelve a intentar solo.",
                    "ClipEz keeps trying by itself.",
                    "O ClipEz tenta de novo sozinho."
                )
                .to_string()
            }),
    }
}

fn file() -> PathBuf {
    app_dir().join("recorder.json")
}

pub fn load() -> Status {
    std::fs::read_to_string(file()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

pub fn save(s: &Status) {
    let _ = std::fs::create_dir_all(app_dir());
    let _ = std::fs::write(file(), serde_json::to_string_pretty(s).unwrap_or_default());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on() -> Status {
        Status {
            device: Some(Device::Cpu),
            error: None,
            game: Some("Fortnite".into()),
            hidden: None,
        }
    }

    #[test]
    fn live_closed_without_tray() {
        assert_eq!(live(false, true, &on()), LiveState::Closed);
        assert_eq!(live(false, false, &on()), LiveState::Closed);
    }

    #[test]
    fn live_paused_when_disabled() {
        assert_eq!(live(true, false, &on()), LiveState::Paused);
    }

    #[test]
    fn live_error_beats_hidden_and_starting() {
        let st = Status {
            error: Some("GPU".into()),
            hidden: Some("x".into()),
            device: None,
            ..Default::default()
        };
        assert_eq!(live(true, true, &st), LiveState::Error);
    }

    #[test]
    fn live_game_hidden_without_error() {
        let st = Status {
            hidden: Some("protected".into()),
            device: Some(Device::Cpu),
            ..Default::default()
        };
        assert_eq!(live(true, true, &st), LiveState::GameHidden);
    }

    #[test]
    fn live_starting_without_device() {
        assert_eq!(live(true, true, &Status::default()), LiveState::Starting);
    }

    #[test]
    fn live_recording_with_device() {
        assert_eq!(live(true, true, &on()), LiveState::Recording);
    }

    #[test]
    fn detail_uses_configured_seconds_not_buffer() {
        let mut cfg = Config::default();
        cfg.seconds = 45;
        let d = live_detail(LiveState::Recording, &cfg, &on(), || "F9".into());
        assert!(d.contains("45"), "{d}");
        assert!(d.contains("F9"), "{d}");
    }
}