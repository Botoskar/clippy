//! Reinicio del cliente para el easter egg de Xaste: espera que se cierren la bandeja, los ajustes y el
//! editor, y vuelve a abrir la bandeja. Al desactivar suena primero la campanilla descendente (el proceso
//! queda vivo mientras suena el WAV, porque PlaySoundW asíncrono se corta al terminar el proceso).

use std::time::{Duration, Instant};

use super::mode::{tray_running, Mode, Window};
use crate::easter;
use crate::log::log;
use crate::ui_kit::sound;

/// Cuánto dura el WAV de desactivación (2,0 s) con margen para que no se corte la cola.
const SOUND_MS: u64 = 2200;

pub fn run(with_sound: bool) -> i32 {
    let start = Instant::now();
    if with_sound {
        sound::play_deactivate();
    }
    // Igual que el actualizador: esperar a que la bandeja y las ventanas terminen de cerrarse.
    for _ in 0..100 {
        if !tray_running() && !Window::Settings.running() && !Window::Editor.running() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    if with_sound {
        if let Some(rest) = Duration::from_millis(SOUND_MS).checked_sub(start.elapsed()) {
            std::thread::sleep(rest);
        }
    }
    // Al activar (Xaste activo) se abre en primer plano: la animación termina y se ve la ventana con el logo.
    // Al desactivar vuelve en silencio a la bandeja.
    let background = !easter::enabled_raw();
    log(&format!("reinicio para aplicar el easter egg (fondo={background})"));
    Mode::Tray { background }.launch();
    0
}
