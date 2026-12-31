//! Despierta una ventana cuando algo cambia afuera, sin repintar en reposo: archivos que escribe otro
//! proceso de Clippy (config.json, el registro de la grabadora), clips nuevos en la carpeta (o en la de un
//! juego) y la grabadora que se abre o se cierra. Un hilo espera esos avisos de Windows; la ventana pregunta
//! `take_event` en cada cuadro y solo relee lo de afuera cuando hace falta. El aviso distingue cambios en la
//! carpeta de la app (`app`, logs/config/sesión/bandeja) de cambios en la carpeta de clips (`clips`), para no
//! reescanear la biblioteca (que recorre directorios) cada vez que se escribe un log.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eframe::egui;
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Storage::FileSystem::{
    FindCloseChangeNotification, FindFirstChangeNotificationW, FindNextChangeNotification, FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME,
    FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE,
};
use windows::Win32::System::Threading::{CreateEventW, OpenProcess, SetEvent, WaitForMultipleObjects, INFINITE, PROCESS_SYNCHRONIZE};

use crate::app::mode::tray_pid;
use crate::log::app_dir;

/// Mientras falte algo por mirar (una carpeta que todavía no existe, la grabadora cerrada),
/// el hilo vuelve a buscarlo cada tanto. No repinta: solo avisa si apareció.
const RETRY_MS: u32 = 2000;

/// Bit del aviso para cambios en la carpeta de la app (logs, config, sesión) o en la bandeja.
const APP_BIT: u32 = 1;
/// Bit del aviso para cambios en la carpeta de los clips.
const CLIPS_BIT: u32 = 2;

/// Qué cambió desde afuera. `app` cubre la carpeta de la app y la bandeja; `clips`, la carpeta de clips.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WatchEvent {
    pub app: bool,
    pub clips: bool,
}

/// Decodifica los bits pendientes en un aviso (helper puro, testeable).
fn decode_bits(bits: u32) -> WatchEvent {
    WatchEvent { app: bits & APP_BIT != 0, clips: bits & CLIPS_BIT != 0 }
}

struct Shared {
    /// Carpeta de los clips (con sus subcarpetas). La de la app se mira sin subcarpetas: la caché cambia seguido.
    clips: Mutex<PathBuf>,
    /// Bits del aviso pendiente (`APP_BIT | CLIPS_BIT`); arranca con los dos: primer aviso.
    bits: AtomicU32,
    /// Evento para que el hilo vuelva a armar lo que mira (cambió la carpeta de los clips).
    wake: isize,
}

pub struct Watcher(Arc<Shared>);

impl Watcher {
    /// `tray`: avisar también cuando la grabadora se abre o se cierra.
    pub fn new(ctx: egui::Context, clips: PathBuf, tray: bool) -> Watcher {
        let wake = unsafe { CreateEventW(None, false, false, PCWSTR::null()) }.map_or(0, |h| h.0 as isize);
        let shared = Arc::new(Shared { clips: Mutex::new(clips), bits: AtomicU32::new(APP_BIT | CLIPS_BIT), wake });
        if wake != 0 {
            let s = shared.clone();
            std::thread::spawn(move || run(&s, &ctx, tray));
        }
        Watcher(shared)
    }

    /// Cambia la carpeta de los clips que se mira (si se eligió otra).
    pub fn set_clips(&self, clips: &Path) {
        let mut d = self.0.clips.lock().unwrap();
        if *d != clips {
            *d = clips.to_path_buf();
            unsafe {
                let _ = SetEvent(HANDLE(self.0.wake as *mut _));
            }
        }
    }

    /// ¿Qué cambió desde la última vez que se preguntó? (la primera vez, todo).
    pub fn take_event(&self) -> WatchEvent {
        decode_bits(self.0.bits.swap(0, Ordering::Relaxed))
    }
}

fn run(s: &Shared, ctx: &egui::Context, watch_tray: bool) {
    let wake = HANDLE(s.wake as *mut _);
    let set = |bit: u32| {
        s.bits.fetch_or(bit, Ordering::Relaxed);
        ctx.request_repaint();
    };
    loop {
        // Cada handle guarda su bit: notes[0] mira app_dir (`app`) y notes[1] la carpeta de clips
        // (`clips`). Si algún FindFirst falla, se lo saltea con su bit (en la práctica app_dir
        // siempre existe, se crea al arrancar; el caso raro es no mirar los clips).
        let dirs = [(app_dir(), APP_BIT, false), (s.clips.lock().unwrap().clone(), CLIPS_BIT, true)];
        let filter = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_SIZE;
        let notes: Vec<(HANDLE, u32)> = dirs
            .iter()
            .filter_map(|(d, bit, tree)| unsafe { FindFirstChangeNotificationW(&HSTRING::from(d.as_os_str()), *tree, filter).ok().map(|h| (h, *bit)) })
            .collect();
        let tray = if watch_tray { tray_pid().and_then(|pid| unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid).ok() }) } else { None };
        let mut handles = vec![wake];
        handles.extend(notes.iter().map(|(h, _)| *h));
        handles.extend(tray);
        let missing = notes.len() < dirs.len() || (watch_tray && tray.is_none());
        loop {
            let r = unsafe { WaitForMultipleObjects(&handles, false, if missing { RETRY_MS } else { INFINITE }) };
            if r == WAIT_TIMEOUT {
                // ¿Apareció lo que faltaba? Se vuelve a armar; si es la grabadora, la ventana se entera.
                if watch_tray && tray.is_none() && tray_pid().is_some() {
                    set(APP_BIT);
                }
                break;
            }
            let i = r.0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
            if i == 0 {
                break; // wake: cambió la carpeta a mirar; se rearma sin avisar
            }
            if i > handles.len() - 1 {
                std::thread::sleep(Duration::from_millis(RETRY_MS as u64)); // falló la espera
                break;
            }
            if i > notes.len() {
                set(APP_BIT); // la bandeja se abrió o se cerró
                break; // se cerró (o cambió) la grabadora
            }
            let (h, bit) = notes[i - 1];
            set(bit);
            unsafe {
                let _ = FindNextChangeNotification(h);
            }
        }
        unsafe {
            for (h, _) in notes {
                let _ = FindCloseChangeNotification(h);
            }
            if let Some(t) = tray {
                let _ = CloseHandle(t);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodifica_los_bits_del_aviso() {
        assert_eq!(decode_bits(0), WatchEvent::default());
        assert_eq!(decode_bits(APP_BIT), WatchEvent { app: true, clips: false });
        assert_eq!(decode_bits(CLIPS_BIT), WatchEvent { app: false, clips: true });
        // El aviso inicial prende los dos bits: Ajustes carga los tamaños y el editor puede consumirlo.
        assert_eq!(decode_bits(APP_BIT | CLIPS_BIT), WatchEvent { app: true, clips: true });
    }
}
