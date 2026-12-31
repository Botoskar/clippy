//! Reproductor de vista previa: video decodificado por GPU (si se puede) y audio por WASAPI.
//! Dos hilos (video y audio) siguen un mismo reloj.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use eframe::egui;
use windows::core::Interface;
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

use super::media::{self, d3d_manager, pack, reader, seek, AUDIO, EOS, VIDEO};
use super::stretch::Stretch;
use crate::i18n::tr;
use crate::mf::{self, frames_at, Mf};

/// Límites de la caché LRU local del hilo de video (por reproductor).
const CACHE_MAX_FRAMES: usize = 32;
/// Presupuesto de bytes compartido por todas las cachés de cuadros del proceso: el editor puede tener
/// dos reproductores a la vez (principal + cámara) y sin presupuesto común retienen el doble.
const CACHE_BUDGET_BYTES: usize = 64 * 1024 * 1024;
/// Bytes de cuadros retenidos por todas las cachés (cada hilo de video suma y resta lo suyo).
static CACHE_GLOBAL_BYTES: AtomicUsize = AtomicUsize::new(0);
/// Si el destino está adelante dentro de este margen, se decodifica sin re-seek.
const SAME_GOP_MAX_AHEAD: i64 = 6_000_000;

/// Coeficientes de la conversión BT.709 en 1/65536 (rango limitado): R = 1.164·Y + 1.793·V,
/// G = 1.164·Y − 0.213·U − 0.533·V, B = 1.164·Y + 2.112·U. Única fuente de verdad: los usan
/// el camino escalar, el AVX2 y las expectativas de los tests.
const NV12_KY: i32 = 76289;
const NV12_KRV: i32 = 117486;
const NV12_KGU: i32 = -13977;
const NV12_KGV: i32 = -34924;
const NV12_KBU: i32 = 138439;

/// Reloj de reproducción compartido (100 ns): si avanza, desde dónde y cuándo, y a qué velocidad (1 = normal).
pub struct Clock(Mutex<(bool, Instant, i64, f64)>);

impl Clock {
    pub fn new() -> Self {
        Clock(Mutex::new((false, Instant::now(), 0, 1.0)))
    }
    fn at(g: &(bool, Instant, i64, f64)) -> i64 {
        if g.0 {
            g.2 + (g.1.elapsed().as_nanos() as f64 / 100.0 * g.3) as i64
        } else {
            g.2
        }
    }
    pub fn pos(&self) -> i64 {
        Self::at(&self.0.lock().unwrap())
    }
    pub fn playing(&self) -> bool {
        self.0.lock().unwrap().0
    }
    pub fn set(&self, pos: i64, playing: bool) {
        let mut g = self.0.lock().unwrap();
        *g = (playing, Instant::now(), pos, g.3);
    }
    /// Cambia la velocidad sin saltar.
    pub fn set_rate(&self, rate: f64) {
        let mut g = self.0.lock().unwrap();
        *g = (g.0, Instant::now(), Self::at(&g), rate);
    }
    fn stop_at(&self, pos: i64) {
        self.set(pos, false);
    }
}

pub struct Shared {
    /// Último cuadro, ya en el formato de egui: la textura lo comparte sin copiarlo.
    pub frame: Mutex<Option<Arc<egui::ColorImage>>>,
    pub gen: AtomicU64,
    /// Generación de búsqueda (`seek_gen`) que produjo el último cuadro publicado.
    pub frame_gen: AtomicU64,
    /// Marca de tiempo (100 ns) del último cuadro publicado (-1 si todavía no hay).
    pub frame_ts: AtomicI64,
    pub error: Mutex<Option<String>>,
}

impl Default for Shared {
    fn default() -> Self {
        Self {
            frame: Mutex::new(None),
            gen: AtomicU64::new(0),
            frame_gen: AtomicU64::new(0),
            frame_ts: AtomicI64::new(-1),
            error: Mutex::new(None),
        }
    }
}

enum VCmd {
    Seek(i64, u64),
    Play,
    Pause,
    ClearCache,
}

enum ACmd {
    Play(i64),
    Pause,
}

pub struct Player {
    pub clock: Arc<Clock>,
    pub shared: Arc<Shared>,
    pub duration: i64,
    /// Duración estimada de un cuadro en unidades de 100 ns.
    pub frame_dur: i64,
    seek_gen: Arc<AtomicU64>,
    gain: Arc<AtomicU32>,
    /// Velocidad (bits de un f64): el sonido dura más o menos sin cambiar de tono.
    speed: Arc<AtomicU64>,
    vtx: Option<Sender<VCmd>>,
    atx: Option<Sender<ACmd>>,
}

impl Player {
    /// Con `video` solo se decodifica la imagen (una pieza de una pista de video); sin él, solo el sonido.
    pub fn open(path: PathBuf, probe: &media::Probe, ctx: egui::Context, video: bool) -> Player {
        let clock = Arc::new(Clock::new());
        let shared = Arc::new(Shared::default());
        let seek_gen = Arc::new(AtomicU64::new(0));
        let fps = probe.fps();
        let frame_dur = if fps >= 1.0 { (1e7 / fps).round() as i64 } else { 166_667 };
        // Vista previa a 960 px de ancho como máximo: alcanza y es liviana.
        let pw = probe.width.clamp(2, 960) & !1;
        let ph = ((pw as u64 * probe.height as u64 / probe.width.max(1) as u64) as u32).max(2) & !1;

        let vtx = video.then(|| {
            let (vtx, vrx) = mpsc::channel();
            let (path, clock, shared, seek_gen, ctx) = (path.clone(), clock.clone(), shared.clone(), seek_gen.clone(), ctx.clone());
            std::thread::spawn(move || video_thread(path, pw, ph, clock, vrx, shared, seek_gen, ctx));
            vtx
        });
        let gain = Arc::new(AtomicU32::new(1.0f32.to_bits()));
        let speed = Arc::new(AtomicU64::new(1.0f64.to_bits()));
        let atx = if !video && probe.audio.is_some() {
            let (atx, arx) = mpsc::channel();
            let (path, clock, gain, speed, dur) = (path.clone(), clock.clone(), gain.clone(), speed.clone(), probe.duration);
            std::thread::spawn(move || audio_thread(path, arx, clock, dur, gain, speed));
            Some(atx)
        } else {
            None
        };
        Player { clock, shared, duration: probe.duration, frame_dur, seek_gen, gain, speed, vtx, atx }
    }

    pub fn pos(&self) -> i64 {
        self.clock.pos().clamp(0, self.duration)
    }

    pub fn playing(&self) -> bool {
        self.clock.playing()
    }

    pub fn latest_seek_gen(&self) -> u64 {
        self.seek_gen.load(Ordering::Acquire)
    }

    pub fn play(&self) {
        let p = self.pos();
        self.clock.set(p, true);
        self.send(VCmd::Play);
        if let Some(a) = &self.atx {
            let _ = a.send(ACmd::Play(p));
        }
    }

    pub fn pause(&self) {
        let p = self.pos();
        self.clock.stop_at(p);
        self.send(VCmd::Pause);
        if let Some(a) = &self.atx {
            let _ = a.send(ACmd::Pause);
        }
    }

    /// Borra el aviso de la vista previa (al reutilizar el reproductor para otra pieza).
    pub fn clear_error(&self) {
        *self.shared.error.lock().unwrap() = None;
    }

    pub fn clear_cache(&self) {
        self.send(VCmd::ClearCache);
    }

    fn send(&self, c: VCmd) {
        if let Some(v) = &self.vtx {
            let _ = v.send(c);
        }
    }

    /// Volumen de la vista previa (0 = mudo, 1 = normal, 2 = doble).
    pub fn set_gain(&self, g: f32) {
        self.gain.store(g.to_bits(), Ordering::Relaxed);
    }

    /// Velocidad de la vista previa (1 = normal, 0 = imagen quieta).
    pub fn set_speed(&self, s: f64) {
        if self.speed.swap(s.to_bits(), Ordering::Relaxed) != s.to_bits() {
            self.clock.set_rate(s);
        }
    }

    pub fn seek(&self, t: i64) {
        let t = t.clamp(0, self.duration);
        let playing = self.playing();
        self.clock.set(t, playing);
        let gen = self.seek_gen.fetch_add(1, Ordering::AcqRel) + 1;
        self.send(VCmd::Seek(t, gen));
        if playing {
            if let Some(a) = &self.atx {
                let _ = a.send(ACmd::Play(t));
            }
        }
    }
}

// --- Video ------------------------------------------------------------------------

struct CacheEntry {
    ts: i64,
    end: i64,
    img: Arc<egui::ColorImage>,
    bytes: usize,
}

/// Caché LRU local del hilo de video, acotada por cantidad de cuadros y bytes.
struct FrameCache {
    entries: VecDeque<CacheEntry>,
    bytes: usize,
}

impl FrameCache {
    fn new() -> Self {
        Self { entries: VecDeque::with_capacity(CACHE_MAX_FRAMES), bytes: 0 }
    }

    fn clear(&mut self) {
        CACHE_GLOBAL_BYTES.fetch_sub(self.bytes, Ordering::Relaxed);
        self.entries.clear();
        self.bytes = 0;
    }

    fn get(&mut self, t: i64) -> Option<(i64, Arc<egui::ColorImage>)> {
        let idx = self.entries.iter().position(|e| e.ts <= t && t < e.end)?;
        let e = self.entries.remove(idx)?;
        let out = (e.ts, Arc::clone(&e.img));
        self.entries.push_back(e);
        Some(out)
    }

    fn insert(&mut self, ts: i64, d: i64, img: Arc<egui::ColorImage>) {
        let end = ts.saturating_add(d.max(1));
        if let Some(idx) = self.entries.iter().position(|e| e.ts == ts) {
            let mut e = self.entries.remove(idx).unwrap();
            e.end = e.end.max(end);
            e.img = img;
            self.entries.push_back(e);
            return;
        }
        let bytes = img.pixels.len().saturating_mul(std::mem::size_of::<egui::Color32>());
        // Si el presupuesto global está lleno y el hueco lo da otra caché, se desborda a lo sumo por
        // un cuadro (la entrada propia entra igual, para no perder el cuadro actual).
        while self.entries.len() >= CACHE_MAX_FRAMES
            || (CACHE_GLOBAL_BYTES.load(Ordering::Relaxed) + bytes > CACHE_BUDGET_BYTES && !self.entries.is_empty())
        {
            if let Some(old) = self.entries.pop_front() {
                self.bytes = self.bytes.saturating_sub(old.bytes);
                CACHE_GLOBAL_BYTES.fetch_sub(old.bytes, Ordering::Relaxed);
            }
        }
        self.bytes += bytes;
        CACHE_GLOBAL_BYTES.fetch_add(bytes, Ordering::Relaxed);
        self.entries.push_back(CacheEntry { ts, end, img, bytes });
    }
}

impl Drop for FrameCache {
    fn drop(&mut self) {
        CACHE_GLOBAL_BYTES.fetch_sub(self.bytes, Ordering::Relaxed);
    }
}

enum DecodeResult {
    Frame(i64, i64, egui::ColorImage),
    None,
    Cancelled,
}

pub(super) struct Video {
    r: IMFSourceReader,
    w: u32,
    h: u32,
    stride: i32,
    /// El decodificador entrega NV12 (lo normal): la conversión a RGB se hace acá, mucho más rápida que la de MF.
    nv12: bool,
    /// Hasta dónde se leyó: el fin del último cuadro que salió del decodificador.
    read: Option<i64>,
    /// Rango [ts, ts + d) del último cuadro entregado por next().
    last_span: Option<(i64, i64)>,
}

impl Video {
    /// Decodificador por CPU, para un cuadro suelto (la portada): abre en unos 60 ms contra 300 por GPU.
    pub(super) fn open_cpu(path: &std::path::Path, w: u32, h: u32) -> Result<Video> {
        unsafe { Self::configure(path, w, h, None, true) }
    }

    /// Con `still` es para cuadros sueltos (portada, miniaturas): el decodificador entrega cada cuadro
    /// apenas lo tiene en vez de juntar varios, y cada búsqueda sale unos 20 ms más rápido.
    pub(super) fn open(path: &std::path::Path, w: u32, h: u32, still: bool) -> Result<Video> {
        unsafe {
            // Primero por GPU; si algo falla, decodificación por CPU.
            if let Ok(mgr) = d3d_manager() {
                if let Ok(mut v) = Self::configure(path, w, h, Some(&mgr), still) {
                    if matches!(v.next(), Ok(Some(_))) {
                        seek(&v.r, 0)?;
                        v.read = None;
                        v.last_span = None;
                        return Ok(v);
                    }
                }
            }
            Self::configure(path, w, h, None, still)
        }
    }

    unsafe fn configure(path: &std::path::Path, w: u32, h: u32, mgr: Option<&IMFDXGIDeviceManager>, still: bool) -> Result<Video> {
        let r = reader(path, true, mgr, still)?;
        r.SetStreamSelection(media::ANY, false)?;
        r.SetStreamSelection(VIDEO, true)?;
        // Primero NV12: es lo que entrega el decodificador sin conversión (la conversión de MF a RGB
        // cuesta unos 13 ms por cuadro; la propia, menos de 3). Si no se puede, RGB32 por hardware de MF.
        // Rango: se asume BT.709 con rango limitado (16..235 / 16..240), lo estándar en HD. Un clip
        // full-range (raro) se vería con un poco más de contraste; consultar MF_MT_VIDEO_NOMINAL_RANGE
        // y duplicar la conversión no valía el costo.
        for (sub, nv12) in [(MFVideoFormat_NV12, true), (MFVideoFormat_RGB32, false)] {
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            t.SetGUID(&MF_MT_SUBTYPE, &sub)?;
            t.SetUINT64(&MF_MT_FRAME_SIZE, pack(w, h))?;
            if r.SetCurrentMediaType(VIDEO, None, &t).is_err() {
                continue;
            }
            // Verificación tolerante: si falla la consulta, NV12 se rechaza (se va al fallback RGB32);
            // RGB32 es el camino seguro de siempre y se acepta aunque la consulta falle.
            let real = r
                .GetCurrentMediaType(VIDEO)
                .ok()
                .and_then(|cur| cur.GetGUID(&MF_MT_SUBTYPE).ok());
            if real.is_some_and(|real| real != sub) {
                continue;
            }
            if nv12 {
                // NV12 solo si el tamaño es par (bloques 2x2) y el pitch reportado es positivo
                // (top-down, lo normal); un pitch <= 0 no se puede leer con la conversión propia.
                if !(w.is_multiple_of(2) && h.is_multiple_of(2)) {
                    continue;
                }
                let reported = cur_ok_stride(&r);
                if reported.is_some_and(|s| s <= 0) {
                    continue;
                }
            }
            let stride = reported_or_default(&r, if nv12 { w } else { w * 4 });
            return Ok(Video { r, w, h, stride, nv12, read: None, last_span: None });
        }
        Err(anyhow!(tr!(
            "Windows no puede decodificar este video. Si es HEVC, instalá \"Extensiones de video HEVC\" desde Microsoft Store.",
            "Windows can't decode this video. If it's HEVC, install \"HEVC Video Extensions\" from the Microsoft Store.",
            "O Windows não consegue decodificar este vídeo. Se for HEVC, instale \"Extensões de Vídeo HEVC\" pela Microsoft Store."
        )))
    }

    /// Siguiente cuadro decodificado: (pts, duración, muestra). None al final.
    fn next(&mut self) -> Result<Option<(i64, i64, IMFSample)>> {
        unsafe {
            let mut empty = 0u32;
            loop {
                let (mut flags, mut ts, mut s) = (0u32, 0i64, None);
                self.r.ReadSample(VIDEO, 0, None, Some(&mut flags), Some(&mut ts), Some(&mut s))?;
                // MF_SOURCE_READERF_ERROR: el lector quedó en error y no va a entregar más cuadros.
                if flags & (MF_SOURCE_READERF_ERROR.0 as u32) != 0 {
                    return Err(anyhow!(no_frame_error()));
                }
                if let Some(s) = s {
                    let d = s.GetSampleDuration().unwrap_or(166_666);
                    let end = ts.saturating_add(d.max(1));
                    self.read = Some(end);
                    self.last_span = Some((ts, end));
                    return Ok(Some((ts, d, s)));
                }
                if flags & EOS != 0 {
                    return Ok(None);
                }
                // Lectura sin cuadro y sin fin de archivo (tick, cambio de tipo...): se reintenta, pero con tope,
                // para que un lector que nunca entrega nada no deje el hilo de video girando para siempre.
                empty += 1;
                if empty_reads_exceeded(empty) {
                    return Err(anyhow!(no_frame_error()));
                }
            }
        }
    }

    fn to_image(&self, s: &IMFSample) -> Result<egui::ColorImage> {
        let (w, h) = (self.w as usize, self.h as usize);
        let mut pixels = vec![egui::Color32::BLACK; w * h];
        unsafe {
            let b = s.ConvertToContiguousBuffer()?;
            let copy = |base: *const u8, pitch: isize, out: &mut [egui::Color32]| {
                for y in 0..h {
                    let src = std::slice::from_raw_parts(base.offset(y as isize * pitch), w * 4);
                    for (d, s) in out[y * w..(y + 1) * w].iter_mut().zip(src.as_chunks::<4>().0) {
                        *d = egui::Color32::from_rgb(s[2], s[1], s[0]);
                    }
                }
            };
            if let Ok(b2) = b.cast::<IMF2DBuffer>() {
                let mut p = std::ptr::null_mut();
                let mut pitch = 0i32;
                b2.Lock2D(&mut p, &mut pitch)?;
                // La conversión propia exige pitch top-down (positivo): NV12 en MF nunca llega con
                // pitch <= 0 (configure lo valida), pero si pasara, mejor fallar que leer de más.
                if self.nv12 && pitch <= 0 {
                    b2.Unlock2D()?;
                    return Err(anyhow!("pitch NV12 inválido ({pitch}); sin conversión segura"));
                }
                if self.nv12 {
                    nv12_to_rgb(p, pitch, w, h, &mut pixels);
                } else {
                    copy(p, pitch as isize, &mut pixels);
                }
                b2.Unlock2D()?;
            } else {
                let mut p = std::ptr::null_mut();
                b.Lock(&mut p, None, None)?;
                let pitch = self.stride as isize;
                let base = if pitch < 0 { p.offset(-pitch * (h as isize - 1)) } else { p };
                if self.nv12 {
                    if pitch <= 0 {
                        b.Unlock()?;
                        return Err(anyhow!("pitch NV12 inválido ({pitch}); sin conversión segura"));
                    }
                    nv12_to_rgb(base, pitch.abs() as i32, w, h, &mut pixels);
                } else {
                    copy(base, pitch, &mut pixels);
                }
                b.Unlock()?;
            }
        }
        Ok(egui::ColorImage { size: [w, h], pixels })
    }

    fn covers(&self, t: i64) -> bool {
        span_covers(self.last_span, t)
    }

    /// Busca y devuelve el cuadro visible en `t`.
    pub(super) fn frame_at(&mut self, t: i64) -> Result<Option<egui::ColorImage>> {
        unsafe { seek(&self.r, t)? };
        self.read = None;
        self.last_span = None;
        self.decode_to(t)
    }

    /// Como `frame_at`, pero si lo último que se leyó ya pasó `key` (el fotograma clave anterior a `t`)
    /// sigue desde ahí sin buscar: recorrer el clip hacia adelante decodifica cada cuadro una sola vez.
    pub(super) fn frame_ahead(&mut self, t: i64, key: i64) -> Result<Option<egui::ColorImage>> {
        if self.read.is_some_and(|r| r >= key && r <= t) {
            self.decode_to(t)
        } else {
            self.frame_at(t)
        }
    }

    /// El fotograma clave anterior a `t` (o en `t`): sale de un solo cuadro, sin decodificar hasta `t`.
    pub(super) fn key_frame_before(&mut self, t: i64) -> Result<Option<egui::ColorImage>> {
        unsafe { seek(&self.r, t)? };
        self.read = None;
        self.last_span = None;
        self.next()?.map(|(_, _, s)| self.to_image(&s)).transpose()
    }

    fn decode_to(&mut self, t: i64) -> Result<Option<egui::ColorImage>> {
        let mut last = None;
        while let Some((ts, d, s)) = self.next()? {
            let hit = ts + d > t;
            last = Some(s);
            if hit {
                break;
            }
        }
        last.map(|s| self.to_image(&s)).transpose()
    }

    /// Decodifica hasta `t` cancelando enseguida si `seek_gen` cambia.
    /// Si el decodificador ya está justo antes de `t` dentro de `SAME_GOP_MAX_AHEAD`, avanza sin re-seek.
    fn seek_to_cancel(&mut self, t: i64, seek_gen: &AtomicU64, gen: u64) -> Result<DecodeResult> {
        if seek_gen.load(Ordering::Acquire) != gen {
            return Ok(DecodeResult::Cancelled);
        }
        let forward_ok = self.read.is_some_and(|r| r <= t && t - r <= SAME_GOP_MAX_AHEAD);
        if !forward_ok {
            unsafe { seek(&self.r, t)? };
            self.read = None;
            self.last_span = None;
        }
        let mut last: Option<(i64, i64, IMFSample)> = None;
        while let Some((ts, d, s)) = self.next()? {
            if seek_gen.load(Ordering::Acquire) != gen {
                return Ok(DecodeResult::Cancelled);
            }
            let hit = ts + d > t;
            last = Some((ts, d, s));
            if hit {
                break;
            }
        }
        if seek_gen.load(Ordering::Acquire) != gen {
            return Ok(DecodeResult::Cancelled);
        }
        match last {
            Some((ts, d, s)) => Ok(DecodeResult::Frame(ts, d, self.to_image(&s)?)),
            None => Ok(DecodeResult::None),
        }
    }
}

/// Si la búsqueda `g` sigue siendo la última y no publicó cuadro (fin del archivo o error), marca
/// `frame_gen` para que la vista previa deje de esperar un cuadro que no va a llegar. No toca `gen`
/// ni el cuadro guardado: se sigue mostrando el último publicado, sin volver a subir nada.
fn mark_seek_done(shared: &Shared, seek_gen: &AtomicU64, g: u64) {
    if seek_gen.load(Ordering::Acquire) == g {
        shared.frame_gen.fetch_max(g, Ordering::Release);
    }
}

/// Stride reportado por el lector (si se puede consultar), para validar NV12 en `configure`.
unsafe fn cur_ok_stride(r: &IMFSourceReader) -> Option<i32> {
    r.GetCurrentMediaType(VIDEO).ok().and_then(|cur| cur.GetUINT32(&MF_MT_DEFAULT_STRIDE).ok().map(|s| s as i32))
}

/// Stride del lector o el valor por defecto del formato si no se pudo consultar.
unsafe fn reported_or_default(r: &IMFSourceReader, default: u32) -> i32 {
    cur_ok_stride(r).unwrap_or(default as i32)
}

/// Conversión NV12 → RGB (BT.709, rango limitado 16..235 / 16..240) en punto fijo con redondeo
/// (`+ 1<<15` antes del `>>16`): Y=16 sale negro exacto (0) y el blanco Y=235 sale 255. La salida
/// NV12 del decodificador se convierte acá, unas 8 veces más rápido que la conversión por software
/// de Media Foundation. Un clip full-range (raro) se vería con un poco más de contraste.
///
/// PRECONDICIONES (en `debug_assert`; el aviso de build las garantiza y `configure` valida NV12):
/// `pitch > 0` (top-down) y `pitch >= w` (NV12 en MF nunca llega con pitch negativo ni menor al
/// ancho), y `base` apunta a un plano NV12 contiguo de `pitch * h * 3/2` bytes (`out` debe tener
/// al menos `w * h` píxeles, con `assert` barato por cuadro: si es corto, paniquea en vez de
/// escribir fuera del slice).
///
/// Con AVX2 procesa 4 columnas de croma (8×2 píxeles) por iteración; sin AVX2, escalar. Ambos
/// caminos producen píxeles bit a bit idénticos.
fn nv12_to_rgb(base: *const u8, pitch: i32, w: usize, h: usize, out: &mut [egui::Color32]) {
    assert!(out.len() >= w * h, "out corto: {}/{w}*{h}", out.len());
    debug_assert!(pitch > 0, "pitch NV12 inválido ({pitch})");
    debug_assert!(pitch >= w as i32, "pitch {pitch} < ancho {w}");
    #[cfg(target_arch = "x86_64")]
    if w >= 8 && std::arch::is_x86_feature_detected!("avx2") {
        // SEGURIDAD: `base` apunta a un plano NV12 contiguo de `pitch * h * 3/2` bytes que
        // `to_image` ya obtuvo con Lock2D/Lock (el llamador valida pitch > 0). En el loop se lee
        // hasta `cx * 2 + 7 <= w - 1` en cada fila Y/UV y se escribe hasta
        // `(cy * 2 * w + cx * 2 + 7) * 4 + 3 <= w * h * 4 - 1` de `out` (assert de arriba).
        unsafe { nv12_to_rgb_avx2(base, pitch, w, h, out) };
        return;
    }
    nv12_to_rgb_scalar(base, pitch, w, h, out);
}

/// Camino escalar de referencia: misma matemática, un bloque 2×2 por vez.
fn nv12_to_rgb_scalar(base: *const u8, pitch: i32, w: usize, h: usize, out: &mut [egui::Color32]) {
    let pitch = pitch as isize;
    unsafe {
        let y_base = base;
        let uv_base = base.offset(pitch * h as isize);
        for cy in 0..h / 2 {
            let y_row0 = y_base.offset(cy as isize * 2 * pitch);
            let y_row1 = y_row0.offset(pitch);
            let uv_row = uv_base.offset(cy as isize * pitch);
            let (top, bottom) = out_rows(out, cy, w);
            nv12_block(y_row0, y_row1, uv_row, 0..w / 2, top, bottom);
        }
    }
}

/// Rebanadas de salida de un par de filas de croma: fila superior e inferior, cada una de `w` píxeles.
unsafe fn out_rows(out: &mut [egui::Color32], cy: usize, w: usize) -> (&mut [egui::Color32], &mut [egui::Color32]) {
    let mid = (cy * 2 + 1) * w;
    let (top, bottom) = out.split_at_mut(mid);
    let top = &mut top[cy * 2 * w..mid];
    let bottom = &mut bottom[..w];
    (top, bottom)
}

/// Matemática escalar de un rango de columnas de croma sobre un par de filas (bloques 2×2).
/// Es la única fuente de verdad de la fórmula: la usan el camino escalar y la cola del AVX2.
#[inline(always)]
unsafe fn nv12_block(
    y_row0: *const u8,
    y_row1: *const u8,
    uv_row: *const u8,
    cols: std::ops::Range<usize>,
    top: &mut [egui::Color32],
    bottom: &mut [egui::Color32],
) {
    for cx in cols {
        let u = *uv_row.add(cx * 2) as i32 - 128;
        let v = *uv_row.add(cx * 2 + 1) as i32 - 128;
        let rv = NV12_KRV * v;
        let gu = NV12_KGU * u;
        let gv = NV12_KGV * v;
        let bu = NV12_KBU * u;
        let ya = (*y_row0.add(cx * 2) as i32 - 16) * NV12_KY;
        let yb = (*y_row0.add(cx * 2 + 1) as i32 - 16) * NV12_KY;
        let yc = (*y_row1.add(cx * 2) as i32 - 16) * NV12_KY;
        let yd = (*y_row1.add(cx * 2 + 1) as i32 - 16) * NV12_KY;
        // El 32768 (`1<<15`) antes del `>>16` redondea al más cercano: sin él, Y=235 con
        // croma neutra truncaba a 254 en vez del blanco 255.
        let rgb = |y: i32| {
            egui::Color32::from_rgb(
                clamp8((y + rv + 32768) >> 16),
                clamp8((y + gu + gv + 32768) >> 16),
                clamp8((y + bu + 32768) >> 16),
            )
        };
        top[cx * 2] = rgb(ya);
        top[cx * 2 + 1] = rgb(yb);
        bottom[cx * 2] = rgb(yc);
        bottom[cx * 2 + 1] = rgb(yd);
    }
}

/// Camino AVX2: por cada par de filas procesa 4 columnas de croma (8×2 píxeles) con 8 carriles
/// i32. El redondeo `+32768` y el desplazamiento aritmético se replican tal cual, y la
/// saturación de `packs_epi32` + `packus_epi16` equivale al clamp 0..255 escalar: la salida es
/// bit a bit idéntica al camino escalar (lo verifican los tests). Las columnas de croma que no
/// completan un grupo de 4 quedan para `nv12_block`.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn nv12_to_rgb_avx2(base: *const u8, pitch: i32, w: usize, h: usize, out: &mut [egui::Color32]) {
    use std::arch::x86_64::*;
    let pitch = pitch as isize;
    let uv_base = base.offset(pitch * h as isize);
    let out_px = out.as_mut_ptr() as *mut u8; // cada Color32 son 4 bytes [r, g, b, a]
    let ky = _mm256_set1_epi32(NV12_KY);
    let krv = _mm256_set1_epi32(NV12_KRV);
    let kgu = _mm256_set1_epi32(NV12_KGU);
    let kgv = _mm256_set1_epi32(NV12_KGV);
    let kbu = _mm256_set1_epi32(NV12_KBU);
    let bias = _mm256_set1_epi32(32768);
    let sub16 = _mm256_set1_epi32(16);
    let sub128 = _mm256_set1_epi32(128);
    let alpha = _mm256_set1_epi32(0xFF);
    // Los packs dejan los bytes por canal (RRRR GGGG BBBB AAAA dentro de cada lane de 128 bits);
    // esta máscara los reordena a por píxel ([r0 g0 b0 a0, r1 g1 b1 a1, ...]). Sirve para ambos
    // lanes porque el layout intra-lane es idéntico.
    let pack_shuffle = _mm256_setr_epi8(0, 4, 8, 12, 1, 5, 9, 13, 2, 6, 10, 14, 3, 7, 11, 15, 0, 4, 8, 12, 1, 5, 9, 13, 2, 6, 10, 14, 3, 7, 11, 15);
    // 4 columnas de croma por grupo; el resto (w/2 % 4) va por el camino escalar.
    let full = w / 2 / 4 * 4;
    for cy in 0..h / 2 {
        let y_row0 = base.offset(cy as isize * 2 * pitch);
        let y_row1 = y_row0.offset(pitch);
        let uv_row = uv_base.offset(cy as isize * pitch);
        for cx in (0..full).step_by(4) {
            // 8 bytes de Y en orden de memoria → 8 carriles i32; el carril i corresponde al
            // píxel `cx * 2 + i`, así que los pares comparten croma intercalado igual que la memoria.
            let y0 = _mm256_mullo_epi32(
                _mm256_sub_epi32(_mm256_cvtepu8_epi32(_mm_loadu_si64(y_row0.add(cx * 2))), sub16),
                ky,
            );
            let y1 = _mm256_mullo_epi32(
                _mm256_sub_epi32(_mm256_cvtepu8_epi32(_mm_loadu_si64(y_row1.add(cx * 2))), sub16),
                ky,
            );
            // Croma (u, v) intercalado: cada carril de 32 bits es (u, v) de una columna; los
            // shuffles duplican u y v para cubrir los 2 píxeles de cada par.
            let uv = _mm256_cvtepu8_epi32(_mm_loadu_si64(uv_row.add(cx * 2)));
            let us = _mm256_sub_epi32(_mm256_shuffle_epi32(uv, 0xA0), sub128);
            let vs = _mm256_sub_epi32(_mm256_shuffle_epi32(uv, 0xF5), sub128);
            let rv = _mm256_mullo_epi32(vs, krv);
            let gu = _mm256_mullo_epi32(us, kgu);
            let gv = _mm256_mullo_epi32(vs, kgv);
            let bu = _mm256_mullo_epi32(us, kbu);
            // (y + cromo + redondeo) >> 16, por canal y por fila.
            let row = |y: __m256i| {
                (
                    _mm256_srai_epi32(_mm256_add_epi32(_mm256_add_epi32(y, rv), bias), 16),
                    _mm256_srai_epi32(
                        _mm256_add_epi32(_mm256_add_epi32(_mm256_add_epi32(y, gu), gv), bias),
                        16,
                    ),
                    _mm256_srai_epi32(_mm256_add_epi32(_mm256_add_epi32(y, bu), bias), 16),
                )
            };
            let (r0, g0, b0) = row(y0);
            let (r1, g1, b1) = row(y1);
            // Empaquetado a bytes: carril i de i32 → i16 saturado → u8 saturado (equivale al
            // clamp 0..255), y el orden de packs deja los 32 bytes como [r,g,b,a]×8 de cada fila.
            let pack = |r: __m256i, g: __m256i, b: __m256i| {
                _mm256_shuffle_epi8(
                    _mm256_packus_epi16(_mm256_packs_epi32(r, g), _mm256_packs_epi32(b, alpha)),
                    pack_shuffle,
                )
            };
            _mm256_storeu_si256(out_px.add((cy * 2 * w + cx * 2) * 4) as *mut __m256i, pack(r0, g0, b0));
            _mm256_storeu_si256(out_px.add(((cy * 2 + 1) * w + cx * 2) * 4) as *mut __m256i, pack(r1, g1, b1));
        }
        if full < w / 2 {
            let (top, bottom) = out_rows(out, cy, w);
            nv12_block(y_row0, y_row1, uv_row, full..w / 2, top, bottom);
        }
    }
}

fn clamp8(x: i32) -> u8 {
    x.clamp(0, 255) as u8
}

fn publish(shared: &Shared, ctx: &egui::Context, img: Arc<egui::ColorImage>, gen: u64, ts: i64) {
    *shared.frame.lock().unwrap() = Some(img);
    // Llegó un cuadro: un aviso anterior (por ejemplo, "sin cuadro") ya no vale y no debe taparlo.
    *shared.error.lock().unwrap() = None;
    shared.frame_ts.store(ts, Ordering::Release);
    shared.frame_gen.store(gen, Ordering::Release);
    shared.gen.fetch_add(1, Ordering::Release);
    ctx.request_repaint();
}

#[allow(clippy::too_many_arguments)]
fn video_thread(
    path: PathBuf,
    w: u32,
    h: u32,
    clock: Arc<Clock>,
    rx: Receiver<VCmd>,
    shared: Arc<Shared>,
    seek_gen: Arc<AtomicU64>,
    ctx: egui::Context,
) {
    let _mf = Mf::init();
    let open_io = super::library::PlaybackIo::begin();
    let mut v = match Video::open(&path, w, h, true) {
        Ok(v) => v,
        Err(e) => {
            *shared.error.lock().unwrap() = Some(e.to_string());
            ctx.request_repaint();
            return;
        }
    };
    let mut cache = FrameCache::new();
    let mut cur_gen = 0u64;
    if seek_gen.load(Ordering::Acquire) == 0 {
        match v.seek_to_cancel(0, &seek_gen, 0) {
            Ok(DecodeResult::Frame(ts, d, f)) => {
                let img = Arc::new(f);
                cache.insert(ts.min(0), d.max(1), Arc::clone(&img));
                if seek_gen.load(Ordering::Acquire) == 0 {
                    publish(&shared, &ctx, img, 0, ts);
                }
            }
            // Sin cuadro al abrir (por ejemplo, el lector devuelve fin de archivo desde el principio):
            // se avisa en la vista previa en vez de dejarla en negro sin explicación.
            Ok(DecodeResult::None) => show_no_frame(&shared, &ctx, true),
            Err(e) => {
                crate::log::log(&format!("editor: primer cuadro: {e}"));
                show_no_frame(&shared, &ctx, false);
            }
            Ok(DecodeResult::Cancelled) => {}
        }
    }
    drop(open_io);
    let mut playing = false;
    let mut pending: Option<(i64, i64, IMFSample)> = None;
    let mut needs_decoder_seek: Option<i64> = None;

    loop {
        let first = if playing {
            let wait = match &pending {
                Some((ts, _, _)) => ((ts - clock.pos()) / 10_000).clamp(0, 30) as u64,
                None => 0,
            };
            match rx.recv_timeout(Duration::from_millis(wait)) {
                Ok(c) => Some(c),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        } else {
            match rx.recv() {
                Ok(c) => Some(c),
                Err(_) => return,
            }
        };

        let mut seek_to: Option<(i64, u64)> = None;
        for c in first.into_iter().chain(rx.try_iter()) {
            match c {
                VCmd::Play => playing = true,
                VCmd::Pause => playing = false,
                VCmd::ClearCache => cache.clear(),
                VCmd::Seek(t, g) => {
                    if seek_to.is_none_or(|(_, prev)| g >= prev) {
                        seek_to = Some((t, g));
                    }
                }
            }
        }

        if let Some((t, g)) = seek_to {
            pending = None;
            if g < seek_gen.load(Ordering::Acquire) {
                continue;
            }
            cur_gen = g;
            if let Some((ts, img)) = cache.get(t) {
                if seek_gen.load(Ordering::Acquire) == g {
                    publish(&shared, &ctx, img, g, ts);
                    needs_decoder_seek = Some(t);
                }
            } else {
                needs_decoder_seek = None;
                let _io = super::library::PlaybackIo::begin();
                match v.seek_to_cancel(t, &seek_gen, g) {
                    Ok(DecodeResult::Frame(ts, d, f)) => {
                        let img = Arc::new(f);
                        cache.insert(ts, d, Arc::clone(&img));
                        if seek_gen.load(Ordering::Acquire) == g {
                            publish(&shared, &ctx, img, g, ts);
                        }
                    }
                    Ok(DecodeResult::None) => {
                        mark_seek_done(&shared, &seek_gen, g);
                        if shared.frame.lock().unwrap().is_none() {
                            show_no_frame(&shared, &ctx, true);
                        }
                    }
                    Ok(DecodeResult::Cancelled) => {}
                    Err(e) => {
                        crate::log::log(&format!("editor: seek: {e}"));
                        mark_seek_done(&shared, &seek_gen, g);
                        if shared.frame.lock().unwrap().is_none() {
                            show_no_frame(&shared, &ctx, false);
                        }
                    }
                }
            }
        }

        if !playing {
            continue;
        }

        if let Some(pos) = needs_decoder_seek.take() {
            pending = None;
            let target = clock.pos().max(pos);
            if !v.covers(target) {
                let _io = super::library::PlaybackIo::begin();
                match v.seek_to_cancel(target, &seek_gen, cur_gen) {
                    Ok(DecodeResult::Frame(ts, d, f)) => {
                        let img = Arc::new(f);
                        cache.insert(ts, d, Arc::clone(&img));
                        if seek_gen.load(Ordering::Acquire) == cur_gen {
                            publish(&shared, &ctx, img, cur_gen, ts);
                        }
                    }
                    // El cuadro de la caché ya se publicó con esta generación; se reafirma por si acaso.
                    Ok(DecodeResult::None) => mark_seek_done(&shared, &seek_gen, cur_gen),
                    Ok(DecodeResult::Cancelled) => {}
                    Err(e) => {
                        crate::log::log(&format!("editor: seek al reanudar: {e}"));
                        mark_seek_done(&shared, &seek_gen, cur_gen);
                    }
                }
            }
        }

        if pending.is_none() {
            match v.next() {
                Ok(Some(x)) => pending = Some(x),
                Ok(None) | Err(_) => {
                    playing = false;
                    clock.stop_at(clock.pos());
                    continue;
                }
            }
        }
        let now = clock.pos();
        if let Some((ts, _, _)) = &pending {
            if *ts <= now + 20_000 {
                let (ts, d, s) = pending.take().unwrap();
                // Si vamos muy atrasados, se salta el cuadro sin convertirlo.
                if now - ts < 500_000 && seek_gen.load(Ordering::Acquire) == cur_gen {
                    if let Ok(img) = v.to_image(&s) {
                        let img = Arc::new(img);
                        cache.insert(ts, d, Arc::clone(&img));
                        if seek_gen.load(Ordering::Acquire) == cur_gen {
                            publish(&shared, &ctx, img, cur_gen, ts);
                        }
                    }
                }
            }
        }
    }
}

// --- Audio ------------------------------------------------------------------------

/// Lecturas seguidas sin cuadro y sin fin de archivo que se toleran en `Video::next` antes de dar error.
const MAX_EMPTY_READS: u32 = 256;

fn empty_reads_exceeded(empty: u32) -> bool {
    empty > MAX_EMPTY_READS
}

fn no_frame_error() -> String {
    tr!(
        "Windows no pudo decodificar ningún cuadro de este video.",
        "Windows couldn't decode any frame of this video.",
        "O Windows não conseguiu decodificar nenhum quadro deste vídeo."
    )
    .to_string()
}

/// Deja el aviso de "sin cuadro" en la vista previa (`preview_error()`), si no hay otro error ya puesto.
fn show_no_frame(shared: &Shared, ctx: &egui::Context, log: bool) {
    let mut e = shared.error.lock().unwrap();
    if e.is_none() {
        *e = Some(no_frame_error());
        // Solo al pasar de sin error a con error, para no repetir la línea en cada búsqueda fallida.
        if log {
            crate::log::log("editor: sin cuadro");
        }
    }
    drop(e);
    ctx.request_repaint();
}
fn span_covers(span: Option<(i64, i64)>, t: i64) -> bool {
    span.is_some_and(|(a, b)| a <= t && t < b)
}

/// Posición real de inicio del audio al arrancar tras `audio_setup` o espera en cola:
/// si el reloj avanzó mientras se abría WASAPI/MF, arranca en `clock.pos()` para evitar desfase A/V.
fn audio_start_pos(cmd_pos: i64, clock_pos: i64, duration: i64) -> i64 {
    clock_pos.max(cmd_pos).clamp(0, duration.max(0))
}

fn audio_thread(path: PathBuf, rx: Receiver<ACmd>, clock: Arc<Clock>, duration: i64, gain: Arc<AtomicU32>, speed: Arc<AtomicU64>) {
    let _mf = Mf::init();
    let r = unsafe { audio_setup(&path) };
    let Ok((r, client, render, bufsize)) = r else {
        // Sin audio (dispositivo o formato): el video sigue igual.
        for _ in rx.iter() {}
        return;
    };
    let mut feed = Feed::at(0);
    let mut playing = false;
    loop {
        let cmd = if playing {
            match rx.recv_timeout(Duration::from_millis(10)) {
                Ok(c) => Some(c),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => break,
            }
        } else {
            match rx.recv() {
                Ok(c) => Some(c),
                Err(_) => break,
            }
        };
        let mut last = cmd;
        for c in rx.try_iter() {
            last = Some(c);
        }
        unsafe {
            match last {
                Some(ACmd::Play(pos)) => {
                    let _ = client.Stop();
                    let _ = client.Reset();
                    if !clock.playing() {
                        playing = false;
                        continue;
                    }
                    let start = audio_start_pos(pos, clock.pos(), duration);
                    feed = Feed::at(start);
                    let _ = seek(&r, start);
                    playing = true;
                    fill(&r, &render, bufsize, &client, &mut feed, f32::from_bits(gain.load(Ordering::Relaxed)), f64::from_bits(speed.load(Ordering::Relaxed)));
                    if clock.playing() {
                        let _ = client.Start();
                    } else {
                        let _ = client.Reset();
                        playing = false;
                    }
                    continue;
                }
                Some(ACmd::Pause) => {
                    let _ = client.Stop();
                    let _ = client.Reset();
                    playing = false;
                }
                None => {}
            }
            if playing {
                fill(&r, &render, bufsize, &client, &mut feed, f32::from_bits(gain.load(Ordering::Relaxed)), f64::from_bits(speed.load(Ordering::Relaxed)));
            }
        }
    }
    unsafe {
        let _ = client.Stop();
    }
}

unsafe fn audio_setup(path: &std::path::Path) -> Result<(IMFSourceReader, IAudioClient, IAudioRenderClient, u32)> {
    let r = reader(path, false, None, false)?;
    r.SetStreamSelection(media::ANY, false)?;
    r.SetStreamSelection(AUDIO, true)?;
    r.SetCurrentMediaType(AUDIO, None, &mf::pcm_type()?)?;

    let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
    let dev = en.GetDefaultAudioEndpoint(eRender, eConsole)?;
    let client: IAudioClient = dev.Activate(CLSCTX_ALL, None)?;
    client.Initialize(
        AUDCLNT_SHAREMODE_SHARED,
        AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
        1_000_000,
        0,
        &mf::WAVE_FORMAT,
        None,
    )?;
    let render: IAudioRenderClient = client.GetService()?;
    let size = client.GetBufferSize()?;
    Ok((r, client, render, size))
}

/// Audio leído del archivo que todavía no pasó a la placa de sonido, ya a la velocidad de la pieza.
struct Feed {
    stretch: Stretch,
    eos: bool,
}

impl Feed {
    /// Para sonar desde `pos` (100 ns).
    fn at(pos: i64) -> Feed {
        Feed { stretch: Stretch::new(frames_at(pos)), eos: false }
    }
}

/// Llena lo que haya libre en la placa de sonido, a `speed` sin cambiar el tono (ver `stretch`).
unsafe fn fill(r: &IMFSourceReader, render: &IAudioRenderClient, bufsize: u32, client: &IAudioClient, feed: &mut Feed, gain: f32, speed: f64) {
    let Ok(pad) = client.GetCurrentPadding() else { return };
    let free = (bufsize - pad) as usize;
    let Feed { stretch, eos } = feed;
    while !*eos && stretch.missing(free, speed) > 0 {
        let (mut flags, mut ts, mut s) = (0u32, 0i64, None);
        if r.ReadSample(AUDIO, 0, None, Some(&mut flags), Some(&mut ts), Some(&mut s)).is_err() {
            *eos = true;
            break;
        }
        if let Some(s) = s {
            if let Ok(bytes) = mf::sample_bytes(&s) {
                stretch.push(frames_at(ts), &bytes);
            }
        }
        if flags & EOS != 0 {
            *eos = true;
        }
    }
    if *eos {
        stretch.end();
    }
    if free == 0 {
        return;
    }
    let Ok(p) = render.GetBuffer(free as u32) else { return };
    let mut out = vec![[0f32; 2]; free];
    let n = stretch.pull(speed, &mut out);
    let dst = std::slice::from_raw_parts_mut(p as *mut i16, n * 2);
    for (d, s) in dst.as_chunks_mut::<2>().0.iter_mut().zip(&out) {
        *d = [(s[0] * gain).round() as i16, (s[1] * gain).round() as i16];
    }
    let _ = render.ReleaseBuffer(n as u32, 0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_start_pos_catches_up_to_clock_after_setup_delay() {
        assert_eq!(audio_start_pos(0, 4_000_000, 100_000_000), 4_000_000);
        assert_eq!(audio_start_pos(12_000_000, 11_500_000, 100_000_000), 12_000_000);
        assert_eq!(audio_start_pos(5_000_000, 120_000_000, 100_000_000), 100_000_000);
        assert_eq!(audio_start_pos(-100, -50, 100_000_000), 0);
    }

    #[test]
    fn nv12_to_rgb_matches_709_reference() {
        // Un bloque 4x4 con valores de croma y luma conocidos: la conversión debe dar el RGB exacto
        // (redondeado) de la fórmula BT.709 en punto fijo, con Y=16 negro y Y=235 blanco.
        let (w, h) = (4usize, 4usize);
        let pitch = w as i32;
        let mut buf = vec![128u8; pitch as usize * h * 3 / 2]; // u=v=128 (croma neutra)
        for i in 0..w * h {
            buf[i] = [16, 235, 128, 128, 16, 235, 128, 128, 235, 16, 128, 128, 16, 235, 128, 128][i];
        }
        buf[w * h] = 200; // u
        buf[w * h + 1] = 100; // v
        let mut out = vec![egui::Color32::BLACK; w * h];
        nv12_to_rgb(buf.as_ptr(), pitch, w, h, &mut out);
        let expect = |y: i32, u: i32, v: i32| {
            let y = (y - 16) * 76289;
            egui::Color32::from_rgb(
                clamp8((y + 117486 * (v - 128) + 32768) >> 16),
                clamp8((y - 13977 * (u - 128) - 34924 * (v - 128) + 32768) >> 16),
                clamp8((y + 138439 * (u - 128) + 32768) >> 16),
            )
        };
        // Bloques: cy=0 usa la croma (200,100) sobre las filas 0-1; cy=1 la croma neutra sobre las filas 2-3.
        assert_eq!(out[0], expect(16, 200, 100));
        assert_eq!(out[1], expect(235, 200, 100));
        assert_eq!(out[4], expect(16, 200, 100));
        assert_eq!(out[5], expect(235, 200, 100));
        // Las filas 2-3 usan croma neutra (128, 128).
        assert_eq!(out[8], expect(235, 128, 128));
        assert_eq!(out[9], expect(16, 128, 128));
    }

    #[test]
    fn nv12_to_rgb_rounds_to_full_range() {
        // Rango limitado redondeado al completo: negro Y=16 con croma neutra → 0 exacto,
        // blanco Y=235 → 255 exacto (sin el redondeo truncaba a 254), y sin teñido.
        let (w, h) = (2usize, 2usize);
        let mut buf = vec![128u8; w * h * 3 / 2];
        buf[0] = 16;
        buf[1] = 235;
        let mut out = vec![egui::Color32::BLACK; w * h];
        nv12_to_rgb(buf.as_ptr(), w as i32, w, h, &mut out);
        assert_eq!(out[0], egui::Color32::from_rgb(0, 0, 0));
        assert_eq!(out[1], egui::Color32::from_rgb(255, 255, 255));
        // Extremos de croma con luma media (Y=128): saturan con clamp, sin desbordes ni wraps.
        let mut buf2 = vec![128u8; w * h * 3 / 2];
        buf2[w * h] = 0;
        buf2[w * h + 1] = 255;
        let mut out2 = vec![egui::Color32::BLACK; w * h];
        nv12_to_rgb(buf2.as_ptr(), w as i32, w, h, &mut out2);
        for px in &out2 {
            let [r, g, b, _] = px.to_array();
            assert!(r >= 0 && g <= 255 && b <= 255);
            assert_eq!(r, px.r());
        }
        let mut buf3 = vec![128u8; w * h * 3 / 2];
        buf3[w * h] = 255;
        buf3[w * h + 1] = 0;
        let mut out3 = vec![egui::Color32::BLACK; w * h];
        nv12_to_rgb(buf3.as_ptr(), w as i32, w, h, &mut out3);
        for px in &out3 {
            let [r, g, b, _] = px.to_array();
            assert!(r <= 255 && g >= 0 && b >= 0);
        }
    }

    #[test]
    fn nv12_to_rgb_with_padded_pitch() {
        // Pitch con padding (1024 para ancho 960, lo típico del decodificador): cada fila se lee con
        // su stride y el relleno no toca el resultado; tiene que dar igual que sin padding.
        let (w, h) = (4usize, 4usize);
        let padded = w + 8;
        let mut buf = vec![0u8; padded * h * 3 / 2];
        let mut tight = vec![0u8; w * h * 3 / 2];
        for y in 0..h * 3 / 2 {
            for x in 0..w {
                let v = (y * 37 + x * 11) as u8;
                buf[y * padded + x] = v;
                tight[y * w + x] = v;
            }
            for x in w..padded {
                buf[y * padded + x] = 0xAA; // basura de relleno
            }
        }
        let mut a = vec![egui::Color32::BLACK; w * h];
        let mut b = vec![egui::Color32::BLACK; w * h];
        nv12_to_rgb(buf.as_ptr(), padded as i32, w, h, &mut a);
        nv12_to_rgb(tight.as_ptr(), w as i32, w, h, &mut b);
        assert_eq!(a, b);
    }

    #[test]
    fn nv12_to_rgb_gray_stays_gray() {
        // Croma neutra y luma gradiente: r == g == b (sin teñido), y el rango 16..235 es lineal.
        let (w, h) = (4usize, 4usize);
        let pitch = w as i32;
        let mut buf = vec![0u8; pitch as usize * h * 3 / 2];
        for i in 0..w * h {
            buf[i] = 16 + (i as u8) % 220;
        }
        for b in buf[w * h..].iter_mut() {
            *b = 128;
        }
        let mut out = vec![egui::Color32::BLACK; w * h];
        nv12_to_rgb(buf.as_ptr(), pitch, w, h, &mut out);
        for px in out {
            let [r, g, b, _] = px.to_array();
            assert_eq!(r, g);
            assert_eq!(g, b);
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn nv12_to_rgb_simd_matches_scalar_bitwise() {
        // El camino AVX2 (o el que elija el dispatch) tiene que dar exactamente los mismos
        // píxeles que el escalar: tamaños con y sin cola (w/2 % 4), pitch con padding, entrada
        // desalineada (base con offset 1) y salida desalineada (slice con offset 1).
        if !std::arch::is_x86_feature_detected!("avx2") {
            eprintln!("sin AVX2: el dispatch ya es el escalar, este test no cubre el camino SIMD");
            return;
        }
        // 12×4 y 20×6 dejan cola de croma w/2 % 4 == 2; los demás 0 o 3.
        let sizes = [(1920usize, 1080usize), (64, 10), (66, 22), (34, 12), (20, 6), (12, 4), (8, 2), (10, 4), (30, 6)];
        for (w, h) in sizes {
            for padded in [w as i32, (w + 64) as i32] {
                // Entrada desalineada: el mismo plano con 1 byte de offset delante.
                let tight = padded as usize * h * 3 / 2;
                let mut buf = vec![0u8; tight + 1];
                for i in 0..tight {
                    buf[i + 1] = (i as u64 * 2654435761 >> 33) as u8; // pseudo-aleatorio determinista
                }
                let base = unsafe { buf.as_ptr().add(1) };
                // Salida desalineada: slice de Color32 que arranca 1 elemento después.
                let mut out_pad = vec![egui::Color32::BLACK; w * h + 1];
                let mut scalar = vec![egui::Color32::BLACK; w * h];
                nv12_to_rgb(base, padded, w, h, &mut out_pad[1..]);
                nv12_to_rgb_scalar(base, padded, w, h, &mut scalar);
                assert_eq!(&out_pad[1..], &scalar[..], "mismatch {w}x{h} pitch {padded}");
            }
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn nv12_to_rgb_simd_extremes_match_scalar() {
        // Extremos de luma y croma: Y=16/235/0/255 y todas las combinaciones de U/V en
        // 0/128/244/255 (244 y 255 saturan por un lado, 0 por el otro, 128 es croma neutra).
        if !std::arch::is_x86_feature_detected!("avx2") {
            eprintln!("sin AVX2: el dispatch ya es el escalar, este test no cubre el camino SIMD");
            return;
        }
        let (w, h) = (1920usize, 8usize);
        let mut buf = vec![0u8; w * h * 3 / 2];
        let ys = [16u8, 235, 0, 255, 128, 17, 234, 129];
        for (y, row) in buf[..w * h].chunks_mut(w).enumerate() {
            for (x, px) in row.iter_mut().enumerate() {
                *px = ys[(x + y) % ys.len()];
            }
        }
        // Pares (u, v) que recorren las combinaciones de extremos de croma.
        let uvs = [(0u8, 0u8), (0, 128), (0, 255), (128, 0), (128, 255), (244, 0), (244, 128), (244, 255), (255, 0), (255, 128), (255, 255)];
        for (i, pair) in buf[w * h..].chunks_mut(2).enumerate() {
            let (u, v) = uvs[i % uvs.len()];
            pair[0] = u;
            pair[1] = v;
        }
        let mut simd = vec![egui::Color32::BLACK; w * h];
        let mut scalar = vec![egui::Color32::BLACK; w * h];
        nv12_to_rgb(buf.as_ptr(), w as i32, w, h, &mut simd);
        nv12_to_rgb_scalar(buf.as_ptr(), w as i32, w, h, &mut scalar);
        assert_eq!(simd, scalar);
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    #[ignore = "bench de tiempos: cargo test --release -- --ignored --nocapture nv12_bench"]
    fn nv12_bench_scalar_vs_simd() {
        if !std::arch::is_x86_feature_detected!("avx2") {
            println!("sin AVX2: bench no aplica");
            return;
        }
        for (w, h) in [(1920usize, 1080usize), (3840, 2160)] {
            let pitch = (w + 64) as i32; // padding típico del decodificador
            let mut buf = vec![0u8; pitch as usize * h * 3 / 2];
            for i in 0..buf.len() {
                buf[i] = (i as u64 * 2654435761 >> 33) as u8;
            }
            // black_box por iteración sobre entrada y salida para que LLVM no elimine trabajo.
            for (name, run) in [
                ("escalar", 0u8),
                ("dispatch", 1),
            ] {
                let reps = if h > 1080 { 30 } else { 100 };
                let mut out = vec![egui::Color32::BLACK; w * h];
                // Warm-up: 3 iteraciones fuera del cronómetro (cachés y predicción tibias).
                for _ in 0..3 {
                    if run == 0 {
                        nv12_to_rgb_scalar(std::hint::black_box(buf.as_ptr()), pitch, w, h, &mut out);
                    } else {
                        nv12_to_rgb(std::hint::black_box(buf.as_ptr()), pitch, w, h, &mut out);
                    }
                    std::hint::black_box(&out);
                }
                let t0 = std::time::Instant::now();
                for _ in 0..reps {
                    if run == 0 {
                        nv12_to_rgb_scalar(std::hint::black_box(buf.as_ptr()), pitch, w, h, &mut out);
                    } else {
                        nv12_to_rgb(std::hint::black_box(buf.as_ptr()), pitch, w, h, &mut out);
                    }
                    std::hint::black_box(&out);
                }
                std::hint::black_box(&out);
                println!(
                    "{w}x{h} {name}: {:.2} ms/cuadro",
                    t0.elapsed().as_secs_f64() * 1000.0 / reps as f64
                );
            }
        }
    }

    #[test]
    fn span_covers_avoids_redundant_reseek_on_current_frame() {
        let span = Some((10_000_000, 10_166_667));
        assert!(span_covers(span, 10_000_000));
        assert!(span_covers(span, 10_100_000));
        assert!(!span_covers(span, 10_166_667));
        assert!(!span_covers(span, 9_999_999));
        assert!(!span_covers(None, 10_000_000));
    }

    /// Los tests que tocan el contador global de la caché se serializan: corre en paralelo con otros
    /// y si otro test tiene una caché viva a mitad, la aserción del total global podría flakear.
    static CACHE_TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn frame_cache_clear_frees_entries_and_bytes() {
        let _g = CACHE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut cache = FrameCache::new();
        let img = Arc::new(egui::ColorImage::new([16, 16], egui::Color32::BLACK));
        cache.insert(0, 166_667, Arc::clone(&img));
        assert!(cache.bytes > 0);
        assert!(cache.get(10_000).is_some());
        cache.clear();
        // clear() doble no resta doble del global (bytes ya está en 0).
        cache.clear();
        assert_eq!(cache.bytes, 0);
        assert!(cache.get(10_000).is_none());
    }

    // Presupuesto compartido: dos cachés (principal + cámara) con frames del tamaño real de la vista
    // previa (960x540) no superan juntas el cap global de bytes.
    #[test]
    fn shared_frame_cache_respects_global_budget() {
        let _g = CACHE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut a = FrameCache::new();
        let mut b = FrameCache::new();
        let img = Arc::new(egui::ColorImage::new([960, 540], egui::Color32::BLACK));
        for i in 0..64 {
            a.insert(i as i64 * 166_667, 166_667, Arc::clone(&img));
            b.insert(1_000_000_000 + i as i64 * 166_667, 166_667, Arc::clone(&img));
        }
        let frame = img.pixels.len() * 4;
        // El total no pasa del cap (+ un cuadro de tolerancia) y el reparto es parejo.
        assert!(a.bytes + b.bytes <= CACHE_BUDGET_BYTES + frame);
        assert_eq!(a.bytes, b.bytes);
        drop(a);
        drop(b);
        assert_eq!(CACHE_GLOBAL_BYTES.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn empty_reads_are_bounded() {
        assert!(!empty_reads_exceeded(0));
        assert!(!empty_reads_exceeded(MAX_EMPTY_READS));
        assert!(empty_reads_exceeded(MAX_EMPTY_READS + 1));
    }

    #[test]
    fn clear_error_removes_notice() {
        let shared = Arc::new(Shared::default());
        let player = Player {
            clock: Arc::new(Clock::new()),
            shared: shared.clone(),
            duration: 0,
            frame_dur: 166_667,
            seek_gen: Arc::new(AtomicU64::new(0)),
            gain: Arc::new(AtomicU32::new(0)),
            speed: Arc::new(AtomicU64::new(0)),
            vtx: None,
            atx: None,
        };
        *shared.error.lock().unwrap() = Some("viejo".to_string());
        player.clear_error();
        assert!(shared.error.lock().unwrap().is_none());
    }

    #[test]
    fn publish_clears_stale_error() {
        let shared = Shared::default();
        let ctx = egui::Context::default();
        show_no_frame(&shared, &ctx, true);
        assert!(shared.error.lock().unwrap().is_some());
        let img = Arc::new(egui::ColorImage::new([4, 4], egui::Color32::BLACK));
        publish(&shared, &ctx, img, 1, 0);
        assert!(shared.error.lock().unwrap().is_none());
    }

    #[test]
    fn show_no_frame_keeps_first_error_and_clear_error_resets_it() {
        let shared = Shared::default();
        let ctx = egui::Context::default();
        *shared.error.lock().unwrap() = Some("otro".to_string());
        show_no_frame(&shared, &ctx, true);
        assert_eq!(shared.error.lock().unwrap().as_deref(), Some("otro"));
        *shared.error.lock().unwrap() = None;
        show_no_frame(&shared, &ctx, false);
        assert_eq!(shared.error.lock().unwrap().as_deref(), Some(no_frame_error().as_str()));
    }
}
