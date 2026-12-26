//! Escribe el clip a MP4 con el Sink Writer de Media Foundation. Video y audio ya vienen comprimidos (el audio lo
//! comprime `track` mientras se graba): se copian tal cual, sin recodificar.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use anyhow::Result;
use windows::core::{implement, HSTRING};
use windows::Win32::Foundation::E_INVALIDARG;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVE_FILE_FLAGS};

use super::aac::AAC_FRAME;
use super::encoder::{Bytes, Packet};
use super::track;
use crate::mf::{time_of, Mf};

pub struct Job {
    pub path: PathBuf,
    pub video_type: Vec<u8>,
    pub packets: Vec<Packet>,
    pub base: i64,
    pub frame_dur: i64,
    pub audio: Option<track::Clip>,
    /// Dónde empieza esta pista en la línea de tiempo del clip principal (negativo = va atrasado): el editor
    /// lo usa para alinear la cámara del `.cam.mp4` sin volver a calcularla. None = es el clip principal.
    pub cam_src: Option<i64>,
}

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Resultado de reemplazar un clip existente con uno extendido.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum ReplaceOutcome {
    Replaced(PathBuf),
    SavedAsNew(PathBuf),
}

impl ReplaceOutcome {
    pub(super) fn path(&self) -> &Path {
        match self {
            ReplaceOutcome::Replaced(p) | ReplaceOutcome::SavedAsNew(p) => p,
        }
    }
}

/// Ruta temporal en la misma carpeta, con extensión `.mp4` (para el Sink Writer) y marca `clippy-tmp`
/// (para que la biblioteca del editor la ignore mientras se escribe).
pub(super) fn temp_path_for(target: &Path) -> PathBuf {
    let stem = target.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "clip".into());
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    target.with_file_name(format!("{stem}.reach-{seq}.clippy-tmp.mp4"))
}

fn move_file(src: &Path, dst: &Path, replace: bool) -> std::io::Result<()> {
    let from = HSTRING::from(src.as_os_str());
    let to = HSTRING::from(dst.as_os_str());
    let flags = if replace { MOVEFILE_REPLACE_EXISTING } else { MOVE_FILE_FLAGS(0) };
    unsafe { MoveFileExW(&from, &to, flags) }.map_err(|e| std::io::Error::from_raw_os_error(e.code().0))
}

/// Intenta reemplazar `target` con `tmp`. Si `target` está abierto/bloqueado, no lo toca y mueve `tmp`
/// a un nombre nuevo provisto por `reserve_new`.
pub(super) fn replace_or_fallback<F, G>(tmp: &Path, target: &Path, reserve_new: F) -> Result<ReplaceOutcome>
where
    F: FnOnce() -> (PathBuf, G),
{
    if move_file(tmp, target, true).is_ok() {
        return Ok(ReplaceOutcome::Replaced(target.to_path_buf()));
    }
    let (alt, _guard) = reserve_new();
    match move_file(tmp, &alt, false) {
        Ok(()) => Ok(ReplaceOutcome::SavedAsNew(alt)),
        Err(e) => {
            let _ = std::fs::remove_file(tmp);
            Err(e.into())
        }
    }
}

fn save_cache(path: &Path, job: &Job) {
    // Forma de onda y fotogramas clave listos para el editor (así abre el clip al instante).
    let kf: Vec<i64> = job.packets.iter().filter(|p| p.key).map(|p| p.pts - job.base).collect();
    match job.cam_src {
        // La cámara guarda su corrimiento: su primer cuadro de archivo `base` toca el instante -cam_src del
        // principal (en `write_inner` los tiempos se pasan a pts - job.base, así que es simétrico).
        Some(src) => crate::clipcache::save_with_cam(path, &Default::default(), &kf, Some(-src)),
        None => crate::clipcache::save(path, job.audio.as_ref().map(|a| &a.wave).unwrap_or(&Default::default()), &kf),
    }
}

pub fn write(job: Job) -> Result<PathBuf> {
    let mf = Mf::init();
    let r = write_inner(&job);
    drop(mf);
    if r.is_err() {
        let _ = std::fs::remove_file(&job.path);
    } else {
        save_cache(&job.path, &job);
    }
    r.map(|_| job.path)
}

/// Escribe el clip extendido a un temporal en la misma carpeta y solo después de `Finalize` OK intenta
/// reemplazar `job.path`. Nunca toca el primer clip si falla la escritura o si está abierto.
pub(super) fn write_replace<F, G>(mut job: Job, reserve_new: F) -> Result<ReplaceOutcome>
where
    F: FnOnce() -> (PathBuf, G),
{
    let target = job.path.clone();
    let tmp = temp_path_for(&target);
    job.path = tmp.clone();
    let mf = Mf::init();
    let r = write_inner(&job);
    drop(mf);
    if let Err(e) = r {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    let outcome = replace_or_fallback(&tmp, &target, reserve_new)?;
    save_cache(outcome.path(), &job);
    Ok(outcome)
}

/// Escribe a un temporal y reemplaza `job.path` solo tras `Finalize` OK. Si el destino está bloqueado o falla,
/// borra solo el temporal y deja el archivo original y su caché intactos (sin crear nombres huérfanos).
pub(super) fn write_replace_in_place(mut job: Job) -> Result<PathBuf> {
    let target = job.path.clone();
    let tmp = temp_path_for(&target);
    job.path = tmp.clone();
    let mf = Mf::init();
    let r = write_inner(&job);
    drop(mf);
    if let Err(e) = r {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    if let Err(e) = move_file(&tmp, &target, true) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    save_cache(&target, &job);
    Ok(target)
}

unsafe fn media_type(blob: &[u8]) -> Result<IMFMediaType> {
    let t = MFCreateMediaType()?;
    MFInitAttributesFromBlob(&t, blob)?;
    Ok(t)
}

/// Muestra que lee los bytes del paquete directo del buffer de la grabadora: con el Sink Writer sin freno
/// (`MF_SINK_WRITER_DISABLE_THROTTLING`) todas las muestras del clip pueden quedar en su cola antes de llegar al disco,
/// y con copias eso era el clip entero duplicado en RAM mientras se guardaba.
unsafe fn sample(p: &Packet, time: i64, dur: i64) -> Result<IMFSample> {
    let buf: IMFMediaBuffer = View { len: AtomicU32::new(p.data.len() as u32), data: p.data.clone() }.into();
    let s = MFCreateSample()?;
    s.AddBuffer(&buf)?;
    s.SetSampleTime(time)?;
    s.SetSampleDuration(dur.max(1))?;
    if p.key {
        s.SetUINT32(&MFSampleExtension_CleanPoint, 1)?;
    }
    Ok(s)
}

/// Un `IMFMediaBuffer` de solo lectura sobre los bytes de un paquete (el Sink Writer solo los lee para escribirlos).
#[implement(IMFMediaBuffer)]
struct View {
    data: Bytes,
    len: AtomicU32,
}

impl IMFMediaBuffer_Impl for View_Impl {
    fn Lock(&self, ppbbuffer: *mut *mut u8, pcbmaxlength: *mut u32, pcbcurrentlength: *mut u32) -> windows::core::Result<()> {
        unsafe {
            if ppbbuffer.is_null() {
                return Err(E_INVALIDARG.into());
            }
            *ppbbuffer = self.data.as_ptr() as *mut u8;
            if !pcbmaxlength.is_null() {
                *pcbmaxlength = self.data.len() as u32;
            }
            if !pcbcurrentlength.is_null() {
                *pcbcurrentlength = self.len.load(Ordering::Relaxed);
            }
        }
        Ok(())
    }

    fn Unlock(&self) -> windows::core::Result<()> {
        Ok(())
    }

    fn GetCurrentLength(&self) -> windows::core::Result<u32> {
        Ok(self.len.load(Ordering::Relaxed))
    }

    fn SetCurrentLength(&self, len: u32) -> windows::core::Result<()> {
        if len as usize > self.data.len() {
            return Err(E_INVALIDARG.into());
        }
        self.len.store(len, Ordering::Relaxed);
        Ok(())
    }

    fn GetMaxLength(&self) -> windows::core::Result<u32> {
        Ok(self.data.len() as u32)
    }
}

/// Duración de cada paquete: hasta el siguiente (el último, `last`).
fn durations(p: &[Packet], base: i64, last: i64) -> impl Iterator<Item = (&Packet, i64, i64)> {
    p.iter().enumerate().map(move |(i, x)| (x, x.pts - base, p.get(i + 1).map_or(last, |n| n.pts - x.pts)))
}

fn write_inner(job: &Job) -> Result<()> {
    if let Some(dir) = job.path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    unsafe {
        let mut attrs = None;
        MFCreateAttributes(&mut attrs, 2)?;
        let attrs = attrs.unwrap();
        attrs.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)?;
        attrs.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)?;

        let url = HSTRING::from(job.path.as_os_str());
        let writer = MFCreateSinkWriterFromURL(&url, None, &attrs)?;
        let vtype = media_type(&job.video_type)?;
        let vs = writer.AddStream(&vtype)?;
        writer.SetInputMediaType(vs, &vtype, None)?;
        let audio = match &job.audio {
            Some(a) => {
                let atype = media_type(&a.type_blob)?;
                let s = writer.AddStream(&atype)?;
                writer.SetInputMediaType(s, &atype, None)?;
                Some((s, &a.packets[..]))
            }
            None => None,
        };
        writer.BeginWriting()?;

        // En orden de tiempo, intercalados.
        let mut video = durations(&job.packets, job.base, job.frame_dur).peekable();
        let mut sound = audio.map(|(s, p)| (s, durations(p, job.base, time_of(AAC_FRAME as i64)).peekable()));
        loop {
            let vt = video.peek().map(|v| v.1);
            let at = sound.as_mut().and_then(|(_, a)| a.peek().map(|x| x.1));
            let write_audio = match (vt, at) {
                (None, None) => break,
                (Some(v), Some(a)) => a < v,
                (None, Some(_)) => true,
                (Some(_), None) => false,
            };
            if write_audio {
                let (s, a) = sound.as_mut().unwrap();
                let (p, t, d) = a.next().unwrap();
                writer.WriteSample(*s, &sample(p, t, d)?)?;
            } else {
                let (p, t, d) = video.next().unwrap();
                writer.WriteSample(vs, &sample(p, t, d)?)?;
            }
        }
        writer.Finalize()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("clippy-mux-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn replace_or_fallback_replaces_when_target_is_unlocked() {
        let dir = temp_dir("replace-ok");
        let target = dir.join("Clippy 1.mp4");
        let tmp = temp_path_for(&target);
        std::fs::write(&target, b"old-clip").unwrap();
        std::fs::write(&tmp, b"extended-clip").unwrap();

        let out = replace_or_fallback(&tmp, &target, || (dir.join("Clippy 2.mp4"), ())).unwrap();
        assert_eq!(out, ReplaceOutcome::Replaced(target.clone()));
        assert_eq!(std::fs::read(&target).unwrap(), b"extended-clip");
        assert!(!tmp.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn replace_or_fallback_saves_as_new_when_target_is_open_without_delete_share() {
        let dir = temp_dir("replace-locked");
        let target = dir.join("Clippy 1.mp4");
        let alt = dir.join("Clippy 2.mp4");
        let tmp = temp_path_for(&target);
        std::fs::write(&target, b"original-intact").unwrap();
        std::fs::write(&tmp, b"extended-version").unwrap();

        // FILE_SHARE_READ (1) sin FILE_SHARE_DELETE (4): igual que un reproductor/editor con el clip abierto.
        let _lock = std::fs::OpenOptions::new().read(true).share_mode(1).open(&target).unwrap();

        let out = replace_or_fallback(&tmp, &target, || (alt.clone(), ())).unwrap();
        assert_eq!(out, ReplaceOutcome::SavedAsNew(alt.clone()));
        assert_eq!(std::fs::read(&target).unwrap(), b"original-intact");
        assert_eq!(std::fs::read(&alt).unwrap(), b"extended-version");
        assert!(!tmp.exists());

        drop(_lock);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_replace_failure_deletes_only_temp_and_keeps_original() {
        let dir = temp_dir("replace-fail");
        let target = dir.join("Clippy 1.mp4");
        std::fs::write(&target, b"original-must-survive").unwrap();

        // video_type inválido: falla en write_inner antes de Finalize.
        let job = Job {
            path: target.clone(),
            video_type: vec![0, 1, 2],
            packets: Vec::new(),
            base: 0,
            frame_dur: 166_666,
            audio: None,
            cam_src: None,
        };
        let err = write_replace(job, || (dir.join("Clippy 2.mp4"), ()));
        assert!(err.is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"original-must-survive");
        let leftover_tmp = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().contains("clippy-tmp"));
        assert!(!leftover_tmp);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
