//! Easter egg de Xaste: secuencia Ctrl+Alt+. + "xaste8", logo alternativo permanente y animación.
//!
//! La activación se guarda en un archivo aparte (`xaste.flag`) y no en `config.json`: así la ventana de
//! Ajustes abierta no la pisa al cerrarse durante el reinicio.

pub mod logo_snow;
pub mod splash;

use std::path::PathBuf;
use std::sync::OnceLock;

use crate::app::keys::{modifier, MOD_ALT, MOD_CTRL};
use crate::log::app_dir;

const FLAG: &str = "xaste.flag";
const SPLASH_FLAG: &str = "xaste-splash.flag";

fn flag_path() -> PathBuf {
    app_dir().join(FLAG)
}

fn splash_path() -> PathBuf {
    app_dir().join(SPLASH_FLAG)
}

/// ¿Está activo el easter egg? Se lee una vez por proceso: al activarlo o desactivarlo se reinicia el cliente.
pub fn enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(enabled_raw)
}

/// Estado leído del disco ahora (para el proceso de reinicio y la bandeja).
pub fn enabled_raw() -> bool {
    flag_path().exists()
}

/// Activa o desactiva el logo de Xaste en disco. Es la única marca de estado del easter egg: sobrevive
/// aunque se cierren todos los procesos, y solo `Ctrl + Alt + E` la borra.
pub fn set_enabled(on: bool) {
    if on {
        let _ = crate::log::write_file(FLAG, "1");
    } else {
        let _ = std::fs::remove_file(flag_path());
        let _ = std::fs::remove_file(splash_path());
    }
}

/// Pide que el próximo arranque de la bandeja muestre la animación una vez.
pub fn request_splash() {
    let _ = crate::log::write_file(SPLASH_FLAG, "1");
}

/// Consume la animación pendiente: true una sola vez.
pub fn take_splash() -> bool {
    splash_path().exists() && std::fs::remove_file(splash_path()).is_ok()
}

/// Eventos que dispara la secuencia de teclas.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Event {
    /// Ctrl + Alt + . (o Ctrl + Alt + X): arranca la secuencia y suena la fanfarria de activación.
    Start,
    /// Tecla correcta de "xaste8": `step` es la posición (0 = x, 1 = a, ...), para subir el tono.
    Key(u8),
    /// Se completó "xaste8": `step` es la posición de la última tecla (5 = 8).
    Complete(u8),
    /// Ctrl + Alt + E : desactiva el easter egg.
    Disable,
}

/// Letras de "xaste8" como códigos virtuales de Windows.
const WORD: [u32; 6] = [0x58, 0x41, 0x53, 0x54, 0x45, 0x38];
const VK_OEM_PERIOD: u32 = 0xBE;
const VK_X: u32 = 0x58;
const VK_E: u32 = 0x45;
const VK_NUMPAD8: u32 = 0x68;

/// Máquina de estados de la secuencia. Cualquier tecla que no corresponda reinicia desde cero.
#[derive(Default)]
pub struct Sequence {
    /// Cuántas letras de `WORD` se escribieron; None = esperando Ctrl + Alt + . (o Ctrl + Alt + X).
    stage: Option<usize>,
}

impl Sequence {
    /// Procesa una tecla apretada (código virtual y modificadores MOD_* apretados).
    pub fn key(&mut self, vk: u32, mods: u32) -> Option<Event> {
        // Los modificadores solos no cuentan como error.
        if modifier(vk) != 0 {
            return None;
        }
        let ctrl_alt = mods & (MOD_CTRL | MOD_ALT) == (MOD_CTRL | MOD_ALT);
        let clean = mods & !(MOD_CTRL | MOD_ALT) == 0;
        if ctrl_alt && clean && (vk == VK_OEM_PERIOD || vk == VK_X) {
            self.stage = Some(0);
            return Some(Event::Start);
        }
        if ctrl_alt && clean && vk == VK_E {
            self.stage = None;
            return Some(Event::Disable);
        }
        let i = self.stage?;
        let matches = WORD[i] == vk || (i + 1 == WORD.len() && vk == VK_NUMPAD8);
        if !matches {
            self.stage = None;
            return None;
        }
        let step = i as u8;
        if i + 1 == WORD.len() {
            self.stage = None;
            Some(Event::Complete(step))
        } else {
            self.stage = Some(i + 1);
            Some(Event::Key(step))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CTRL_ALT: u32 = MOD_CTRL | MOD_ALT;
    const X: u32 = 0x58;
    const A: u32 = 0x41;
    const S: u32 = 0x53;
    const T: u32 = 0x54;
    const E: u32 = 0x45;
    const N8: u32 = 0x38;

    fn type_word(seq: &mut Sequence) -> Vec<Event> {
        let mut events = Vec::new();
        for (i, vk) in [X, A, S, T, E, N8].into_iter().enumerate() {
            if i == 5 {
                assert_eq!(seq.key(vk, 0), Some(Event::Complete(5)));
                events.push(Event::Complete(5));
            } else {
                assert_eq!(seq.key(vk, 0), Some(Event::Key(i as u8)));
                events.push(Event::Key(i as u8));
            }
        }
        events
    }

    #[test]
    fn starts_and_completes() {
        let mut s = Sequence::default();
        assert_eq!(s.key(VK_OEM_PERIOD, CTRL_ALT), Some(Event::Start));
        assert_eq!(s.key(0xA2, CTRL_ALT), None); // soltar/apretar Ctrl de nuevo no molesta
        assert_eq!(type_word(&mut s).last(), Some(&Event::Complete(5)));
    }

    #[test]
    fn ctrl_alt_x_also_starts() {
        let mut s = Sequence::default();
        assert_eq!(s.key(X, CTRL_ALT), Some(Event::Start));
        assert_eq!(type_word(&mut s).last(), Some(&Event::Complete(5)));
    }

    #[test]
    fn numpad_eight_also_completes() {
        let mut s = Sequence::default();
        assert_eq!(s.key(VK_OEM_PERIOD, CTRL_ALT), Some(Event::Start));
        for vk in [X, A, S, T, E] {
            assert!(matches!(s.key(vk, 0), Some(Event::Key(_))));
        }
        assert_eq!(s.key(VK_NUMPAD8, 0), Some(Event::Complete(5)));
    }

    #[test]
    fn wrong_key_resets_to_zero() {
        let mut s = Sequence::default();
        assert_eq!(s.key(VK_OEM_PERIOD, CTRL_ALT), Some(Event::Start));
        assert_eq!(s.key(X, 0), Some(Event::Key(0)));
        assert_eq!(s.key(A, 0), Some(Event::Key(1)));
        assert_eq!(s.key(0x5A, 0), None); // Z en vez de S: reinicia
        // Lo que sigue ya no completa sin volver a hacer Ctrl + Alt + .
        for vk in [S, T, E, N8] {
            assert_eq!(s.key(vk, 0), None);
        }
        assert_eq!(s.key(VK_OEM_PERIOD, CTRL_ALT), Some(Event::Start));
        assert_eq!(type_word(&mut s).last(), Some(&Event::Complete(5)));
    }

    #[test]
    fn word_without_start_does_nothing() {
        let mut s = Sequence::default();
        for vk in [X, A, S, T, E, N8] {
            assert_eq!(s.key(vk, 0), None);
        }
    }

    #[test]
    fn extra_modifier_does_not_start() {
        let mut s = Sequence::default();
        assert_eq!(s.key(VK_OEM_PERIOD, CTRL_ALT | 4), None);
        for vk in [X, A, S, T, E, N8] {
            assert_eq!(s.key(vk, 0), None);
        }
    }

    #[test]
    fn ctrl_alt_e_disables() {
        let mut s = Sequence::default();
        assert_eq!(s.key(VK_E, CTRL_ALT), Some(Event::Disable));
    }

    #[test]
    fn start_restarts_mid_word() {
        let mut s = Sequence::default();
        assert_eq!(s.key(VK_OEM_PERIOD, CTRL_ALT), Some(Event::Start));
        assert_eq!(s.key(X, 0), Some(Event::Key(0)));
        assert_eq!(s.key(VK_OEM_PERIOD, CTRL_ALT), Some(Event::Start));
        assert_eq!(type_word(&mut s).last(), Some(&Event::Complete(5)));
    }

    #[test]
    fn single_modifiers_do_not_break_sequence() {
        let mut s = Sequence::default();
        assert_eq!(s.key(VK_OEM_PERIOD, CTRL_ALT), Some(Event::Start));
        assert_eq!(s.key(0xA2, 0), None);
        assert_eq!(s.key(X, 0), Some(Event::Key(0)));
        assert_eq!(s.key(0xA0, 0), None);
        assert_eq!(s.key(A, 0), Some(Event::Key(1)));
        assert_eq!(s.key(S, 0), Some(Event::Key(2)));
        assert_eq!(s.key(T, 0), Some(Event::Key(3)));
        assert_eq!(s.key(E, 0), Some(Event::Key(4)));
        assert_eq!(s.key(N8, 0), Some(Event::Complete(5)));
    }

    #[test]
    fn flag_stays_until_disabled() {
        set_enabled(true);
        request_splash();
        // Simula que la app se cerró y otro proceso la vuelve a abrir: lee el archivo de disco.
        assert!(enabled_raw());
        assert!(flag_path().exists());
        assert!(splash_path().exists());
        set_enabled(false);
        assert!(!enabled_raw());
        assert!(!flag_path().exists());
        assert!(!splash_path().exists());
    }
}
