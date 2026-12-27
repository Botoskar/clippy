//! Carpeta de datos de la app (%APPDATA%\Clippy), registro (clippy.log), por qué se cerró el proceso (pánicos y
//! falta de memoria) y marcas de tiempo.

use std::fs::File;
use std::io::Write;
use std::path::PathBuf;

use windows::Win32::System::SystemInformation::GetLocalTime;

pub fn app_dir() -> PathBuf {
    // En tests, carpeta temporal propia del proceso: ningún test escribe config, caché ni logs en el %APPDATA% real.
    #[cfg(test)]
    {
        std::env::temp_dir()
            .join(format!("clippy-test-appdata-{}", std::process::id()))
            .join("Clippy")
    }
    #[cfg(not(test))]
    {
        real_app_dir()
    }
}

#[cfg(not(test))]
fn real_app_dir() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("Clippy")
}

/// Escribe `name` en la carpeta de la app sin dejarlo nunca a medias: primero `name.tmp`, que se manda al disco,
/// y recién ahí se pone en su lugar. Si se corta la luz queda el archivo de antes o el nuevo, nunca uno roto.
pub fn write_file(name: &str, contents: &str) -> std::io::Result<()> {
    let dir = app_dir();
    std::fs::create_dir_all(&dir)?;
    let tmp = dir.join(format!("{name}.tmp"));
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(contents.as_bytes())?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, dir.join(name))
}

fn timestamp() -> String {
    let t = unsafe { GetLocalTime() };
    // Con milisegundos: así se mide cuánto tarda cada paso (atajo -> grabadora -> clip guardado, ver `perf`).
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds
    )
}

pub fn file_stamp() -> String {
    let t = unsafe { GetLocalTime() };
    format!(
        "{:04}-{:02}-{:02}_{:02}-{:02}-{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    )
}

/// clippy.log, para escribir al final. Pasado el tope se vacía: no se borra, porque el stderr de cada proceso
/// abierto (`keep_crashes`) sigue apuntando a este mismo archivo.
fn open() -> Option<File> {
    let dir = app_dir();
    let _ = std::fs::create_dir_all(&dir);
    let p = dir.join("clippy.log");
    if std::fs::metadata(&p).is_ok_and(|m| m.len() > 512 * 1024) {
        let _ = File::options().write(true).open(&p).and_then(|f| f.set_len(0));
    }
    File::options().create(true).append(true).open(&p).ok()
}

pub fn log(msg: &str) {
    match open() {
        Some(mut f) => {
            let _ = writeln!(f, "[{}] {}", timestamp(), msg);
        }
        // Si otro programa tiene el registro tomado (antivirus, indexador), la línea no se pierde del todo.
        None => eprintln!("[{}] {msg}", timestamp()),
    }
    #[cfg(debug_assertions)]
    eprintln!("{msg}");
}

/// Deja escrito en clippy.log por qué se cierra el proceso (`process`: grabadora, ajustes, editor...) si es por un
/// error: cada pánico, con su hilo, archivo y línea, y lo que Rust escribe en stderr antes de cortar, como "memory
/// allocation of N bytes failed" (eso no pasa por ningún hook). En un exe de ventana stderr no va a ningún lado; con
/// consola (debug) se queda en la consola.
pub fn keep_crashes(process: &'static str) {
    #[cfg(not(debug_assertions))]
    if let Some(f) = open() {
        use std::os::windows::io::IntoRawHandle;
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::System::Console::{SetStdHandle, STD_ERROR_HANDLE};
        // El archivo queda abierto hasta que se cierra el proceso.
        unsafe {
            let _ = SetStdHandle(STD_ERROR_HANDLE, HANDLE(f.into_raw_handle()));
        }
    }
    // Reemplaza al de Rust, que escribiría lo mismo en stderr (saldría dos veces). Después sigue el abort de siempre.
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let at = info.location().map(|l| format!(" en {}:{}:{}", l.file(), l.line(), l.column())).unwrap_or_default();
        let msg = info.payload_as_str().unwrap_or("(sin texto)");
        log(&format!("pánico ({process}, hilo {}){at}: {msg}", thread.name().unwrap_or("sin nombre")));
    }));
}
