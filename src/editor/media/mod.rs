//! Lectura de clips y exportación (cortar/unir) con Media Foundation. Sin FFmpeg.
//!
//! - Modo copia: los paquetes H.264/HEVC y AAC se copian tal cual (instantáneo, sin pérdida).
//!   El inicio de cada parte cae en el fotograma clave anterior.
//! - Modo recodificar: arma el video cuadro a cuadro (por GPU): corte exacto, varias pistas,
//!   fundidos entre piezas que se superponen y clips de distinta resolución o formato.

use std::path::Path;

use anyhow::{anyhow, Result};
use windows::core::{Interface, HSTRING, GUID, PROPVARIANT};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Media::MediaFoundation::*;

use crate::i18n::tr;

mod audio;
mod model;
mod pipeline;

#[cfg(feature = "devtools")]
pub use audio::waveform;
pub use audio::waveform_progressive;
pub use model::*;
pub use pipeline::{cam_info, cam_path, export, on_keyframe, ExportOpts, Progress, Target};
pub const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
pub const AUDIO: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
pub const ANY: u32 = MF_SOURCE_READER_ANY_STREAM.0 as u32;
pub const SOURCE: u32 = MF_SOURCE_READER_MEDIASOURCE.0 as u32;
pub const EOS: u32 = MF_SOURCE_READERF_ENDOFSTREAM.0 as u32;

/// `low_latency`: el decodificador entrega cada cuadro apenas lo tiene (para cuadros sueltos).
pub unsafe fn reader(path: &Path, video_processing: bool, d3d: Option<&IMFDXGIDeviceManager>, low_latency: bool) -> Result<IMFSourceReader> {
    let mut a = None;
    MFCreateAttributes(&mut a, 4)?;
    let a = a.unwrap();
    if video_processing {
        a.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
    }
    if low_latency {
        a.SetUINT32(&MF_LOW_LATENCY, 1)?;
    }
    if let Some(m) = d3d {
        a.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, m)?;
        a.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
    }
    Ok(MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), &a)?)
}

/// Dispositivo de la GPU para Media Foundation: decodificar, escalar y codificar sin pasar por la CPU.
pub unsafe fn d3d_manager() -> Result<IMFDXGIDeviceManager> {
    let mut device = None;
    D3D11CreateDevice(
        None,
        D3D_DRIVER_TYPE_HARDWARE,
        HMODULE::default(),
        D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT,
        None,
        D3D11_SDK_VERSION,
        Some(&mut device),
        None,
        None,
    )?;
    let device = device.ok_or_else(|| anyhow!("sin D3D11"))?;
    if let Ok(mt) = device.cast::<ID3D11Multithread>() {
        let _ = mt.SetMultithreadProtected(true);
    }
    let mut token = 0u32;
    let mut mgr = None;
    MFCreateDXGIDeviceManager(&mut token, &mut mgr)?;
    let mgr = mgr.unwrap();
    mgr.ResetDevice(&device, token)?;
    Ok(mgr)
}

pub unsafe fn seek(r: &IMFSourceReader, t: i64) -> Result<()> {
    r.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(t.max(0)))?;
    Ok(())
}

fn unpack(v: u64) -> (u32, u32) {
    ((v >> 32) as u32, v as u32)
}

pub fn pack(a: u32, b: u32) -> u64 {
    ((a as u64) << 32) | b as u64
}

/// Lo que se sabe de un archivo sin decodificarlo.
#[derive(Clone, Debug, Default)]
pub struct Probe {
    pub duration: i64,
    pub width: u32,
    pub height: u32,
    /// Cuadros por segundo como fracción (60/1, 30000/1001...). 0/0 si el archivo no lo dice.
    pub frame_rate: (u32, u32),
    /// Formato del video (H.264, HEVC...).
    pub subtype: GUID,
    /// Encabezado del video (SPS/PPS): si cambia entre dos clips no se pueden unir sin recodificar.
    pub seq: Vec<u8>,
    /// Formato del audio (tipo, muestras por segundo, canales), si tiene.
    pub audio: Option<(GUID, u32, u32)>,
}

impl Probe {
    pub fn fps(&self) -> f64 {
        let (n, d) = self.frame_rate;
        if d > 0 {
            n as f64 / d as f64
        } else {
            0.0
        }
    }

    pub fn codec(&self) -> &'static str {
        if self.subtype == MFVideoFormat_H264 {
            "H.264"
        } else if self.subtype == MFVideoFormat_HEVC {
            "HEVC"
        } else if self.subtype == MFVideoFormat_AV1 {
            "AV1"
        } else {
            tr!("otro", "other", "outro")
        }
    }

    /// Mismo formato de video y de audio: los clips se pueden unir copiando los paquetes.
    pub fn same_format(&self, o: &Probe) -> bool {
        self.subtype == o.subtype && (self.width, self.height) == (o.width, o.height) && self.seq == o.seq && self.audio == o.audio
    }
}

pub fn probe(path: &Path) -> Result<Probe> {
    unsafe {
        let r = reader(path, false, None, false)?;
        let duration = r
            .GetPresentationAttribute(SOURCE, &MF_PD_DURATION)
            .ok()
            .and_then(|p| u64::try_from(&p).ok())
            .unwrap_or(0) as i64;
        let vt = r.GetNativeMediaType(VIDEO, 0).map_err(|_| anyhow!(tr!("el archivo no tiene video", "the file has no video", "o arquivo não tem vídeo")))?;
        let (width, height) = unpack(vt.GetUINT64(&MF_MT_FRAME_SIZE).unwrap_or(0));
        let mut seq = Vec::new();
        if let Ok(n) = vt.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER) {
            seq = vec![0u8; n as usize];
            let _ = vt.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut seq, None);
        }
        let audio = r.GetNativeMediaType(AUDIO, 0).ok().map(|at| {
            (
                at.GetGUID(&MF_MT_SUBTYPE).unwrap_or_default(),
                at.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND).unwrap_or(0),
                at.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS).unwrap_or(0),
            )
        });
        Ok(Probe {
            duration,
            width,
            height,
            frame_rate: unpack(vt.GetUINT64(&MF_MT_FRAME_RATE).unwrap_or(0)),
            subtype: vt.GetGUID(&MF_MT_SUBTYPE).unwrap_or_default(),
            seq,
            audio,
        })
    }
}

/// Marcas de tiempo de los fotogramas clave. En MP4 se leen del índice del archivo
/// (milisegundos); si no se puede, se recorren los cuadros sin decodificarlos.
pub fn keyframes(path: &Path) -> Result<Vec<i64>> {
    if let Some(k) = mp4_keyframes(path) {
        return Ok(k);
    }
    unsafe {
        let r = reader(path, false, None, false)?;
        r.SetStreamSelection(ANY, false)?;
        r.SetStreamSelection(VIDEO, true)?;
        let mut v = Vec::new();
        loop {
            let (mut flags, mut ts, mut s) = (0u32, 0i64, None);
            r.ReadSample(VIDEO, 0, None, Some(&mut flags), Some(&mut ts), Some(&mut s))?;
            if let Some(s) = s {
                if s.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) != 0 {
                    v.push(ts);
                }
            }
            if flags & EOS != 0 {
                break;
            }
        }
        if v.is_empty() {
            v.push(0);
        }
        Ok(v)
    }
}

// --- Índice MP4 (moov/trak/.../stss + stts) -------------------------------------------

fn mp4_keyframes(path: &Path) -> Option<Vec<i64>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let mut pos = 0u64;
    // Buscar la caja "moov" entre las de primer nivel sin leer los datos de video.
    let moov = loop {
        if pos + 8 > len {
            return None;
        }
        f.seek(SeekFrom::Start(pos)).ok()?;
        let mut h = [0u8; 16];
        f.read_exact(&mut h[..8]).ok()?;
        let mut size = u32::from_be_bytes(h[..4].try_into().ok()?) as u64;
        let mut header = 8u64;
        if size == 1 {
            f.read_exact(&mut h[8..16]).ok()?;
            size = u64::from_be_bytes(h[8..16].try_into().ok()?);
            header = 16;
        } else if size == 0 {
            size = len - pos;
        }
        if size < header {
            return None;
        }
        if &h[4..8] == b"moov" {
            let mut buf = vec![0u8; (size - header) as usize];
            f.read_exact(&mut buf).ok()?;
            break buf;
        }
        pos += size;
    };
    for trak in boxes(&moov).filter(|(t, _)| t == b"trak").map(|(_, b)| b) {
        let mdia = child(trak, b"mdia")?;
        let hdlr = child(mdia, b"hdlr")?;
        if hdlr.get(8..12)? != b"vide" {
            continue;
        }
        let mdhd = child(mdia, b"mdhd")?;
        let timescale = if mdhd[0] == 1 { be32(mdhd, 20)? } else { be32(mdhd, 12)? } as i64;
        let stbl = child(child(mdia, b"minf")?, b"stbl")?;
        let stts = child(stbl, b"stts")?;
        // Tiempo (en unidades del track) de cada cuadro.
        let mut times = Vec::new();
        let mut t = 0i64;
        for i in 0..be32(stts, 4)? as usize {
            let count = be32(stts, 8 + i * 8)?;
            let delta = be32(stts, 12 + i * 8)? as i64;
            for _ in 0..count {
                times.push(t);
                t += delta;
            }
        }
        let to_100ns = |x: i64| x * 10_000_000 / timescale.max(1);
        let keys: Vec<i64> = match child(stbl, b"stss") {
            Some(stss) => (0..be32(stss, 4)? as usize)
                .filter_map(|i| be32(stss, 8 + i * 4))
                .filter_map(|n| times.get((n as usize).checked_sub(1)?).copied())
                .map(to_100ns)
                .collect(),
            None => times.iter().copied().map(to_100ns).collect(), // sin tabla: todos son clave
        };
        return (!keys.is_empty()).then_some(keys);
    }
    None
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn boxes(mut b: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
    std::iter::from_fn(move || {
        if b.len() < 8 {
            return None;
        }
        let size = u32::from_be_bytes(b[..4].try_into().ok()?) as usize;
        let typ: [u8; 4] = b[4..8].try_into().ok()?;
        let (hdr, size) = if size == 1 {
            (16, u64::from_be_bytes(b.get(8..16)?.try_into().ok()?) as usize)
        } else if size == 0 {
            (8, b.len())
        } else {
            (8, size)
        };
        if size < hdr || size > b.len() {
            return None;
        }
        let body = &b[hdr..size];
        b = &b[size..];
        Some((typ, body))
    })
}

fn child<'a>(b: &'a [u8], typ: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(b).find(|(t, _)| t == typ).map(|(_, body)| body)
}
