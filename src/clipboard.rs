//! Copiar archivos al portapapeles de Windows como si se copiaran desde el Explorador (CF_HDROP),
//! así se pueden pegar con Ctrl+V en una carpeta, en Discord, etc.

use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{GlobalFree, HANDLE};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE, GMEM_ZEROINIT};
use windows::Win32::System::Ole::CF_HDROP;
use windows::Win32::UI::Shell::DROPFILES;

/// Por qué no se pudo copiar.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CopyError {
    /// La ruta está vacía o tiene un NUL adentro.
    Invalid,
    /// El archivo ya no está.
    Missing,
    /// Otro programa tiene abierto el portapapeles.
    Busy,
    /// Falló la memoria o Windows rechazó el dato.
    Failed,
}

/// Copia un archivo al portapapeles.
pub fn copy_file(path: &Path) -> Result<(), CopyError> {
    copy_files(&[path.to_path_buf()])
}

/// Copia uno o más archivos al portapapeles (CF_HDROP admite varios).
pub fn copy_files(paths: &[PathBuf]) -> Result<(), CopyError> {
    if paths.is_empty() {
        return Err(CopyError::Invalid);
    }
    let mut ready = Vec::with_capacity(paths.len());
    for p in paths {
        ready.push(prepare(p)?);
    }
    let bytes = hdrop_bytes(&ready)?;
    unsafe { put_hdrop(&bytes) }
}

/// Ruta absoluta de Windows, sin el prefijo de verbatim, y que exista como archivo.
fn prepare(path: &Path) -> Result<PathBuf, CopyError> {
    if path.as_os_str().is_empty() {
        return Err(CopyError::Invalid);
    }
    if path.as_os_str().encode_wide().any(|c| c == 0) {
        return Err(CopyError::Invalid);
    }
    if !path.is_file() {
        return Err(CopyError::Missing);
    }
    let abs = std::path::absolute(path).map_err(|_| CopyError::Invalid)?;
    let text = abs.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        return Ok(PathBuf::from(rest));
    }
    Ok(abs)
}

/// Arma el bloque DROPFILES + rutas UTF-16, cada una terminada en NUL y una NUL extra al final.
pub(crate) fn hdrop_bytes(paths: &[PathBuf]) -> Result<Vec<u8>, CopyError> {
    if paths.is_empty() {
        return Err(CopyError::Invalid);
    }
    let header = std::mem::size_of::<DROPFILES>();
    let mut wide: Vec<u16> = Vec::new();
    for p in paths {
        let w: Vec<u16> = p.as_os_str().encode_wide().collect();
        if w.is_empty() || w.contains(&0) {
            return Err(CopyError::Invalid);
        }
        wide.extend_from_slice(&w);
        wide.push(0);
    }
    wide.push(0);
    let mut out = vec![0u8; header + wide.len() * 2];
    out[0..4].copy_from_slice(&(header as u32).to_le_bytes());
    out[16..20].copy_from_slice(&1i32.to_le_bytes());
    for (i, u) in wide.iter().enumerate() {
        let at = header + i * 2;
        out[at..at + 2].copy_from_slice(&u.to_le_bytes());
    }
    Ok(out)
}

struct ClipboardGuard;

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

unsafe fn put_hdrop(bytes: &[u8]) -> Result<(), CopyError> {
    let hmem = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, bytes.len()).map_err(|_| CopyError::Failed)?;
    if hmem.is_invalid() {
        return Err(CopyError::Failed);
    }
    let ptr = GlobalLock(hmem);
    if ptr.is_null() {
        let _ = GlobalFree(hmem);
        return Err(CopyError::Failed);
    }
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr as *mut u8, bytes.len());
    let _ = GlobalUnlock(hmem);

    let mut opened = false;
    for i in 0..4 {
        if OpenClipboard(None).is_ok() {
            opened = true;
            break;
        }
        if i < 3 {
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
    }
    if !opened {
        let _ = GlobalFree(hmem);
        return Err(CopyError::Busy);
    }
    let _guard = ClipboardGuard;
    if EmptyClipboard().is_err() {
        let _ = GlobalFree(hmem);
        return Err(CopyError::Failed);
    }
    match SetClipboardData(CF_HDROP.0 as u32, HANDLE(hmem.0)) {
        Ok(h) if !h.is_invalid() => Ok(()),
        _ => {
            let _ = GlobalFree(hmem);
            Err(CopyError::Failed)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use windows::Win32::System::DataExchange::GetClipboardData;
    use windows::Win32::UI::Shell::DragQueryFileW;

    static CLIP: Mutex<()> = Mutex::new(());

    fn wide_at(bytes: &[u8], start: usize) -> Vec<u16> {
        bytes[start..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect()
    }

    #[test]
    fn dropfiles_layout_spaces_and_accents() {
        let path = PathBuf::from(r"C:\Videos\clip prueba acentó ñ.mp4");
        let bytes = hdrop_bytes(&[path.clone()]).unwrap();
        let header = std::mem::size_of::<DROPFILES>();
        assert_eq!(header, 20);
        assert_eq!(u32::from_le_bytes(bytes[0..4].try_into().unwrap()), header as u32);
        assert_eq!(i32::from_le_bytes(bytes[16..20].try_into().unwrap()), 1);
        let wide = wide_at(&bytes, header);
        let expect: Vec<u16> = path.as_os_str().encode_wide().collect();
        assert_eq!(&wide[..expect.len()], expect.as_slice());
        assert_eq!(wide[expect.len()], 0);
        assert_eq!(wide[expect.len() + 1], 0);
        assert_eq!(wide.len(), expect.len() + 2);
        assert!(wide[..expect.len()].contains(&('ó' as u16)));
        assert!(wide[..expect.len()].contains(&('ñ' as u16)));
    }

    #[test]
    fn dropfiles_rejects_interior_nul_and_empty() {
        use std::ffi::OsString;
        use std::os::windows::ffi::OsStringExt;
        let bad = PathBuf::from(OsString::from_wide(&[b'a' as u16, 0, b'b' as u16]));
        assert_eq!(hdrop_bytes(&[bad]), Err(CopyError::Invalid));
        assert_eq!(hdrop_bytes(&[]), Err(CopyError::Invalid));
        assert_eq!(hdrop_bytes(&[PathBuf::new()]), Err(CopyError::Invalid));
    }

    fn read_drop_list() -> Vec<String> {
        unsafe {
            let mut opened = false;
            for _ in 0..20 {
                if OpenClipboard(None).is_ok() {
                    opened = true;
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
            assert!(opened, "no se pudo abrir el portapapeles para leer");
            let _guard = ClipboardGuard;
            let h = GetClipboardData(CF_HDROP.0 as u32).expect("CF_HDROP");
            let drop = windows::Win32::UI::Shell::HDROP(h.0);
            let n = DragQueryFileW(drop, 0xFFFF_FFFF, None);
            let mut out = Vec::new();
            for i in 0..n {
                let len = DragQueryFileW(drop, i, None) as usize;
                let mut buf = vec![0u16; len + 1];
                let got = DragQueryFileW(drop, i, Some(&mut buf));
                out.push(String::from_utf16_lossy(&buf[..got as usize]));
            }
            out
        }
    }

    #[test]
    #[ignore = "modifica el portapapeles de Windows"]
    fn live_copy_roundtrip_spaces_and_accents() {
        let _lock = CLIP.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("clippy-clip-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("clip prueba acentó ñ.mp4");
        std::fs::write(&file, b"x").unwrap();
        copy_file(&file).expect("copy_file");
        let got = read_drop_list();
        let expect = prepare(&file).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(got, vec![expect.to_string_lossy().to_string()]);
    }

    #[test]
    fn missing_file_returns_error() {
        let missing = std::env::temp_dir().join("clippy-no-existe-acentó ñ.mp4");
        assert_eq!(copy_file(&missing), Err(CopyError::Missing));
    }
}
