//! Caché por archivo de la forma de onda y los fotogramas clave (para que el editor cargue al instante).
//! La grabadora la escribe al guardar cada clip; el editor la calcula una vez para videos importados.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::log::app_dir;

/// Un valor de forma de onda cada 5 ms (240 muestras a 48 kHz): con zoom se ve el detalle real.
pub const WAVE_BUCKET: i64 = 50_000;
/// Cambia cuando cambia el formato de la caché: las viejas se ignoran y se vuelven a calcular.
const CACHE_VERSION: u32 = 3;
/// Una caché que no se usa hace este tiempo se borra (el clip seguramente ya no existe o se movió).
const UNUSED_FOR: Duration = Duration::from_secs(60 * 24 * 60 * 60);

#[derive(Serialize, Deserialize)]
struct Cached {
    #[serde(default)]
    v: u32,
    size: u64,
    modified: u64,
    /// Pico y RMS de cada `WAVE_BUCKET`, 0..255, en hexadecimal (la mitad de largo que una lista JSON).
    peak: String,
    rms: String,
    keyframes: Vec<i64>,
    /// Dónde empieza en el archivo la cámara que acompaña (si este clip la tiene): para alinearla en el editor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cam_src: Option<i64>,
}

/// Forma de onda como la guardan los editores: pico y volumen medio (RMS) de cada `WAVE_BUCKET`, 0..255.
///
/// `gen` es un número que cambia en cada forma de onda nueva (parcial, completa o leída de la caché): le sirve
/// al editor para saber cuándo rearmar lo que dibuja. Dos ondas con el mismo contenido son iguales aunque
/// difieran en `gen`.
#[derive(Clone)]
#[cfg_attr(test, derive(Debug))]
pub struct Wave {
    gen: u64,
    peak: Vec<u8>,
    rms: Vec<u8>,
}

/// Una vacía, con número propio: ni siquiera dos ondas vacías comparten número (cada una invalida su caché
/// por separado). `gen` no vuelve a 0 en ninguna forma de onda nueva.
impl Default for Wave {
    fn default() -> Self {
        wave_with_gen(Vec::new(), Vec::new())
    }
}

/// Número de la próxima forma de onda nueva: uno distinto por cada onda que se arma.
static NEXT_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

impl PartialEq for Wave {
    fn eq(&self, o: &Self) -> bool {
        self.peak == o.peak && self.rms == o.rms
    }
}
impl Eq for Wave {}

/// Una forma de onda nueva (parcial, completa o leída de la caché), con número propio.
fn wave_with_gen(peak: Vec<u8>, rms: Vec<u8>) -> Wave {
    Wave { gen: NEXT_GEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed), peak, rms }
}

impl Wave {
    pub fn is_empty(&self) -> bool {
        self.peak.is_empty()
    }

    /// Cantidad de valores.
    #[cfg(feature = "devtools")]
    pub fn len(&self) -> usize {
        self.peak.len()
    }

    /// El número que cambia cuando esta forma de onda se reemplaza por otra (para cachés de dibujo).
    pub fn gen(&self) -> u64 {
        self.gen
    }

    /// (pico, RMS) entre 0 y 1 de lo que suena entre `t0` y `t1` (100 ns): el pico más alto del tramo y
    /// su volumen medio de verdad (raíz de la media de los cuadrados). Lee todos los valores del tramo:
    /// es exacto y, aun con una hora de audio en pantalla, cuesta menos de medio milisegundo por cuadro.
    pub fn range(&self, t0: i64, t1: i64) -> (f32, f32) {
        let n = self.peak.len().min(self.rms.len());
        let i0 = ((t0.max(0) / WAVE_BUCKET) as usize).min(n);
        let i1 = (((t1.max(0) + WAVE_BUCKET - 1) / WAVE_BUCKET) as usize).max(i0 + 1).min(n);
        let (p, r) = (&self.peak[i0..i1], &self.rms[i0..i1]);
        let peak = p.iter().copied().max().unwrap_or(0);
        let sq: u64 = r.iter().map(|&v| (v as u32 * v as u32) as u64).sum();
        let rms = (sq as f32 / r.len().max(1) as f32).sqrt();
        (peak as f32 / 255.0, rms / 255.0)
    }
}

/// Arma la forma de onda a medida que llegan las muestras (estéreo, 48 kHz).
#[derive(Clone)]
pub struct WaveBuilder {
    peak: Vec<u8>,
    rms: Vec<u8>,
    cur: u16,
    sum: f64,
    n: usize,
}

/// Muestras por valor de la forma de onda.
const PER: usize = crate::mf::frames_at(WAVE_BUCKET) as usize;

impl WaveBuilder {
    pub fn new() -> Self {
        Self { peak: Vec::new(), rms: Vec::new(), cur: 0, sum: 0.0, n: 0 }
    }

    /// Una muestra estéreo.
    pub fn push(&mut self, l: i16, r: i16) {
        self.cur = self.cur.max(l.unsigned_abs()).max(r.unsigned_abs());
        let (fl, fr) = (l as f64, r as f64);
        self.sum += (fl * fl + fr * fr) / 2.0;
        self.n += 1;
        if self.n == PER {
            self.flush();
        }
    }

    /// Silencio hasta el valor `len` (por ejemplo si el audio empieza más tarde que el video).
    pub fn pad_to_time(&mut self, t: i64) {
        let len = (t.max(0) / WAVE_BUCKET) as usize;
        while self.peak.len() < len {
            self.peak.push(0);
            self.rms.push(0);
        }
    }

    fn flush(&mut self) {
        let to_u8 = |v: f64| (v / 32768.0 * 255.0).round().clamp(0.0, 255.0) as u8;
        self.peak.push(to_u8(self.cur as f64));
        self.rms.push(to_u8((self.sum / self.n.max(1) as f64).sqrt()));
        self.cur = 0;
        self.sum = 0.0;
        self.n = 0;
    }

    /// Cantidad de valores ya cerrados.
    pub fn len(&self) -> usize {
        self.peak.len()
    }

    /// Copia de lo decodificado hasta ahora, para mostrar avance mientras se termina de leer.
    pub fn snapshot(&self) -> Wave {
        wave_with_gen(self.peak.clone(), self.rms.clone())
    }

    /// Saca los valores ya cerrados (la grabadora arma la forma de onda de a poco, mientras graba).
    pub fn take(&mut self) -> impl Iterator<Item = (u8, u8)> + '_ {
        self.peak.drain(..).zip(self.rms.drain(..))
    }

    pub fn finish(mut self) -> Wave {
        if self.n > 0 {
            self.flush();
        }
        Wave { gen: NEXT_GEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed), peak: self.peak, rms: self.rms }
    }
}

/// Una forma de onda hecha de valores (pico, RMS) ya calculados.
impl FromIterator<(u8, u8)> for Wave {
    fn from_iter<I: IntoIterator<Item = (u8, u8)>>(it: I) -> Self {
        let (peak, rms) = it.into_iter().unzip();
        wave_with_gen(peak, rms)
    }
}

fn to_hex(v: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(v.len() * 2);
    for &b in v {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 15) as usize] as char);
    }
    s
}

fn from_hex(s: &str) -> Option<Vec<u8>> {
    (0..s.len()).step_by(2).map(|i| s.get(i..i + 2).and_then(|h| u8::from_str_radix(h, 16).ok())).collect()
}

fn cache_dir() -> PathBuf {
    app_dir().join("cache")
}

/// Archivo de la caché de `p` (mientras `p` existe: su ruta canónica es la clave).
pub fn cache_file(p: &Path) -> PathBuf {
    // Ruta canónica: la misma clave aunque la ruta venga escrita con otras barras o mayúsculas.
    let canon = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    // FNV-1a: da lo mismo en cualquier versión de Rust (el hash de la biblioteca estándar puede cambiar).
    let h = canon.to_string_lossy().to_lowercase().bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3));
    cache_dir().join(format!("{h:016x}.json"))
}

fn cached_has_cam_src(path: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(path) else { return false };
    serde_json::from_str::<Cached>(&text).is_ok_and(|c| c.cam_src.is_some())
}

/// Si el JSON tiene `cam_src`, vacía onda y fotogramas pero conserva metadatos y el corrimiento de cámara.
fn strip_wave_cache(path: &Path) -> std::io::Result<bool> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Ok(false);
    };
    let Ok(mut c) = serde_json::from_str::<Cached>(&text) else {
        return Ok(false);
    };
    if c.cam_src.is_none() {
        return Ok(false);
    }
    c.peak.clear();
    c.rms.clear();
    c.keyframes.clear();
    let body = serde_json::to_string(&c).unwrap_or_default();
    std::fs::write(path, body)?;
    Ok(true)
}

/// Borra las cachés que no se usaron en mucho tiempo (de clips borrados o movidos).
pub fn prune() {
    let Some(limit) = SystemTime::now().checked_sub(UNUSED_FOR) else { return };
    let Ok(rd) = std::fs::read_dir(cache_dir()) else { return };
    for e in rd.flatten() {
        if e.metadata().and_then(|m| m.modified()).is_ok_and(|t| t < limit) {
            let path = e.path();
            if cached_has_cam_src(&path) {
                continue;
            }
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Borra todas las cachés de miniaturas/ondas (no toca los `.mp4`).
pub fn clear_all() -> std::io::Result<usize> {
    let Ok(rd) = std::fs::read_dir(cache_dir()) else {
        return Ok(0);
    };
    let mut n = 0usize;
    for e in rd.flatten() {
        let path = e.path();
        if !path.is_file() {
            continue;
        }
        let touched = strip_wave_cache(&path)? || std::fs::remove_file(&path).is_ok();
        if touched {
            n += 1;
        }
    }
    Ok(n)
}

fn file_stamp(p: &Path) -> Option<(u64, u64)> {
    let m = std::fs::metadata(p).ok()?;
    let t = m.modified().ok()?.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_secs();
    Some((m.len(), t))
}

/// (forma de onda, fotogramas clave en 100 ns) si la caché corresponde a este archivo tal como está.
pub fn load(p: &Path) -> Option<(Wave, Vec<i64>, Option<i64>)> {
    let (size, modified) = file_stamp(p)?;
    let f = cache_file(p);
    let c: Cached = serde_json::from_str(&std::fs::read_to_string(&f).ok()?).ok()?;
    if c.v != CACHE_VERSION || c.size != size || c.modified != modified {
        return None;
    }
    let (peak, rms) = if c.peak.is_empty() && c.rms.is_empty() {
        (Vec::new(), Vec::new())
    } else {
        let (peak, rms) = (from_hex(&c.peak)?, from_hex(&c.rms)?);
        if peak.len() != rms.len() {
            return None;
        }
        (peak, rms)
    };
    // Marcarla como usada, para que `prune` no la borre.
    if let Ok(file) = std::fs::File::options().write(true).open(&f) {
        let _ = file.set_modified(SystemTime::now());
    }
    Some((wave_with_gen(peak, rms), c.keyframes, c.cam_src))
}

pub fn save(p: &Path, wave: &Wave, keyframes: &[i64]) {
    // La onda se recalcula sola; el corrimiento de la cámara no. Si esta caché ya lo tenía, se conserva.
    save_with_cam(p, wave, keyframes, stored_cam_src(p))
}

/// `cam_src` ya guardado para `p`, aunque la onda esté vacía o el archivo haya cambiado de sello.
fn stored_cam_src(p: &Path) -> Option<i64> {
    let text = std::fs::read_to_string(cache_file(p)).ok()?;
    serde_json::from_str::<Cached>(&text).ok()?.cam_src
}

/// Como `save`, con el corrimiento del `.cam.mp4` que acompaña (ver `cam_src`).
pub fn save_with_cam(p: &Path, wave: &Wave, keyframes: &[i64], cam_src: Option<i64>) {
    let Some((size, modified)) = file_stamp(p) else { return };
    let c = Cached {
        v: CACHE_VERSION,
        size,
        modified,
        peak: to_hex(&wave.peak),
        rms: to_hex(&wave.rms),
        keyframes: keyframes.to_vec(),
        cam_src,
    };
    let f = cache_file(p);
    if let Some(d) = f.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(f, serde_json::to_string(&c).unwrap_or_default());
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn write_cam_cache(dir: &Path, name: &str, cam_src: Option<i64>) -> PathBuf {
        let p = dir.join(name);
        let c = Cached {
            v: CACHE_VERSION,
            size: 1,
            modified: 1,
            peak: "ff".into(),
            rms: "ff".into(),
            keyframes: vec![1_000_000],
            cam_src,
        };
        std::fs::create_dir_all(dir).unwrap();
        let mut f = std::fs::File::create(&p).unwrap();
        write!(f, "{}", serde_json::to_string(&c).unwrap()).unwrap();
        p
    }

    #[test]
    fn wave_default_always_gets_a_fresh_gen() {
        // Ninguna forma de onda nueva comparte número con otra (ni aun las vacías), para que las cachés de
        // dibujo no sirvan una onda vieja.
        assert_ne!(Wave::default().gen(), Wave::default().gen());
        assert_ne!(Wave::default().gen(), Wave { gen: 0, peak: vec![], rms: vec![] }.gen());
        assert_eq!(Wave::default(), Wave::default()); // y el igual sigue siendo por contenido
    }

    #[test]
    fn clear_all_strips_wave_but_keeps_cam_src() {
        let d = cache_dir();
        let path = write_cam_cache(&d, "keep_cam.json", Some(5_000_000));
        let bare = write_cam_cache(&d, "no_cam.json", None);

        let _ = clear_all().unwrap();
        assert!(path.is_file());
        assert!(!bare.is_file());

        let c: Cached = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(c.cam_src, Some(5_000_000));
        assert_eq!(c.size, 1);
        assert_eq!(c.modified, 1);
        assert!(c.peak.is_empty() && c.rms.is_empty() && c.keyframes.is_empty());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn save_keeps_existing_cam_src() {
        let dir = std::env::temp_dir().join(format!("clippy-cam-src-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let media = dir.join("clip.cam.mp4");
        std::fs::write(&media, b"cam").unwrap();
        let wave = Wave { gen: NEXT_GEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed), peak: vec![1, 2], rms: vec![1, 2] };
        save_with_cam(&media, &wave, &[10], Some(42));
        save(&media, &wave, &[10, 20]);
        let kept = load(&media).and_then(|(_, _, c)| c);
        assert_eq!(kept, Some(42));
        let cache = cache_file(&media);
        let _ = std::fs::remove_file(&media);
        let _ = std::fs::remove_file(&cache);
    }
}
