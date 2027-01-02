//! Biblioteca de videos: lista los clips de la carpeta (y de sus subcarpetas) + los importados, los mueve y los
//! manda a la Papelera, y en segundo plano calcula duración, miniatura de portada, tira de miniaturas y forma de
//! onda para la línea de tiempo.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use std::os::windows::ffi::OsStrExt;
use std::time::SystemTime;

use eframe::egui;

use super::media::{self, Probe};
use crate::i18n::{tr, trf};
use crate::mf::Mf;
use super::player::Video;
use crate::log::app_dir;

use crate::clipcache::Wave;
pub const VIDEO_EXTS: [&str; 6] = ["mp4", "mov", "m4v", "mkv", "wmv", "avi"];

/// Una carpeta dentro de la de los clips.
#[derive(Clone)]
pub struct Folder {
    pub path: PathBuf,
    pub name: String,
    /// Videos que tiene.
    pub count: usize,
    /// Es una carpeta de juego (su nombre coincide con el de un juego conocido). En la fila Carpetas se
    /// oculta: la representa el chip del juego, que además recibe lo que se le arrastra.
    pub is_game: bool,
}

/// Tipo de un clip de la biblioteca (calculado: importado, exportado o clip común).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash)]
pub enum ClipKind {
    #[default]
    Clip,
    Imported,
    Exported,
}

#[derive(Clone)]
pub struct Asset {
    pub path: PathBuf,
    pub title: String,
    pub size: u64,
    pub modified: SystemTime,
    pub imported: bool,
    /// Juego del clip (nombre de la carpeta del grabador), si se reconoció.
    pub game: Option<String>,
    pub kind: ClipKind,
    /// Sale de la carpeta de exportación: solo se lista con el filtro «Exportados» (no en «Todos» ni en el resto).
    pub export_only: bool,
}

#[derive(Default)]
pub struct Info {
    pub probe: Option<Probe>,
    pub error: Option<String>,
    pub cover: Option<egui::TextureHandle>,
    /// Portada de 512 px solo para las casillas grandes de Bento visibles; se suelta al salir de pantalla.
    pub cover_big: Option<egui::TextureHandle>,
    /// La tira: todas las miniaturas que va a tener, ordenadas por tiempo. La imagen de cada una llega
    /// después, primero las que se ven.
    pub thumbs: Vec<Thumb>,
    /// Miniaturas que la línea de tiempo muestra y todavía no llegaron (de izquierda a derecha): van primero.
    pub wanted: Vec<usize>,
    pub wave: Option<Wave>,
    pub keyframes: Option<Vec<i64>>,
    /// Corrimiento del `.cam.mp4` que acompaña (lo sabe el que grabó), si hay y está en la caché.
    pub cam_src: Option<i64>,
    /// Tamaño y fecha del `.cam.mp4` y tamaño de su archivo de caché cuando se leyó su corrimiento: si
    /// cambia alguno, o la caché aparece o desaparece con el `.cam` igual, se vuelve a leer. También
    /// recuerda la falta: sin corrimiento no se reabre la caché por cada consulta. De la caché va el
    /// tamaño y no la fecha porque leerla la marca como usada y le cambia la fecha (el tamaño queda igual).
    cam_stamp: Option<((u64, SystemTime), Option<u64>)>,
    /// Tamaño y fecha del archivo cuando se leyó: si cambian, se vuelve a leer.
    stamp: Option<(u64, SystemTime)>,
    cover_requested: bool,
    cover_big_requested: bool,
    strip_requested: bool,
    wave_requested: bool,
}

/// Una miniatura de la tira: de dónde se saca, el fotograma clave anterior y la imagen cuando ya está.
#[derive(Clone)]
pub struct Thumb {
    pub at: i64,
    key: i64,
    pub tex: Option<egui::TextureHandle>,
}

type Infos = Arc<Mutex<HashMap<PathBuf, Info>>>;
type Queue = Arc<(Mutex<VecDeque<PathBuf>>, Condvar)>;

/// Búsquedas/aperturas de video de la vista previa en curso. Mientras haya alguna, los hilos de fondo que leen
/// del disco (tiras de miniaturas y formas de onda) esperan, para no competir por el disco con la búsqueda.
static PLAYBACK_IO: AtomicUsize = AtomicUsize::new(0);

/// Marca una búsqueda/apertura de video en curso; al soltarse (también si hay error o se cancela) la desmarca.
pub(super) struct PlaybackIo;

impl PlaybackIo {
    pub(super) fn begin() -> PlaybackIo {
        PLAYBACK_IO.fetch_add(1, Ordering::AcqRel);
        PlaybackIo
    }
}

impl Drop for PlaybackIo {
    fn drop(&mut self) {
        PLAYBACK_IO.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Espera mientras la vista previa está buscando o abriendo un video. Sin bloqueos: solo mira el contador.
pub(super) fn yield_to_playback() {
    wait_for_playback_io(PLAYBACK_YIELD_MAX);
}

/// Espera máxima de un hilo de fondo: si una vista previa queda trabada con el contador arriba, igual sigue.
const PLAYBACK_YIELD_MAX: Duration = Duration::from_secs(5);

/// Espera mientras la vista previa busca o abre un video, como mucho `max_wait`.
fn wait_for_playback_io(max_wait: Duration) {
    let start = std::time::Instant::now();
    while !playback_wait_over(PLAYBACK_IO.load(Ordering::Acquire), start.elapsed(), max_wait) {
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// La espera termina cuando no queda ninguna búsqueda/apertura en curso o cuando se agotó `max_wait`.
fn playback_wait_over(busy: usize, waited: Duration, max_wait: Duration) -> bool {
    busy == 0 || waited >= max_wait
}

/// Último tick de la reproducción, en ms monotónicos desde `PLAYBACK_EPOCH` más 1 (0 = no se está
/// reproduciendo). No es un contador: es una marca de tiempo que vence sola.
static PLAYBACK_TICK: AtomicU64 = AtomicU64::new(0);
static PLAYBACK_EPOCH: OnceLock<Instant> = OnceLock::new();

/// La reproducción se considera activa mientras el último tick tenga menos de esto. Si la ventana deja de
/// marcar (se cierra el reproductor o se traba), la señal vence sola y los hilos de fondo siguen.
const PLAYBACK_ACTIVE_TTL_MS: u64 = 500;

fn playback_now_ms() -> u64 {
    PLAYBACK_EPOCH.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// Marca que se está reproduciendo ahora (la ventana lo hace en cada cuadro mientras reproduce).
pub(super) fn touch_playback_active() {
    PLAYBACK_TICK.store(playback_now_ms() + 1, Ordering::Release);
}

/// Apaga la señal ya, sin esperar a que venza (al pausar o terminar el clip).
pub(super) fn clear_playback_active() {
    PLAYBACK_TICK.store(0, Ordering::Release);
}

/// Si la marca `tick` sigue activa en el instante `now_ms`.
fn playback_tick_active(tick: u64, now_ms: u64) -> bool {
    tick != 0 && (now_ms + 1).saturating_sub(tick) < PLAYBACK_ACTIVE_TTL_MS
}

/// Si se está reproduciendo: hubo un tick hace menos de 500 ms.
pub(super) fn playback_active() -> bool {
    playback_tick_active(PLAYBACK_TICK.load(Ordering::Acquire), playback_now_ms())
}

/// Espera mientras se está reproduciendo, para que la forma de onda y las tiras de miniaturas dejen el disco
/// a la vista previa. Sin tope propio: la señal vence sola. Sin bloqueos: solo mira la marca de tiempo.
/// No cambia la espera de `yield_to_playback` (búsquedas y aperturas).
pub(super) fn wait_while_playing() {
    while playback_active() {
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Ancho en píxeles de la portada base (tarjetas, lista y tira).
const COVER_WIDTH: u32 = 256;
/// Ancho de la portada grande, pedida solo para las casillas grandes de Bento visibles.
const COVER_BIG_WIDTH: u32 = 512;
/// Hilos para las portadas grandes (son pocas y de a una casilla visible a la vez).
const COVER_BIG_THREADS: usize = 2;

/// Hilos que sacan portadas a la vez: con una biblioteca grande, cuatro las hacen en la mitad de tiempo que uno.
const COVER_THREADS: usize = 4;

/// Cada cosa en su fila, para que ninguna espere a otra: portadas (varios hilos) y tiras (un hilo que
/// atiende primero lo que se ve de cualquier clip; también carga los metadatos de los pedidos de sólo
/// onda, sin armar la tira). Las formas de onda van en su propia fila (decodificar audio es pesado).
pub struct Loader {
    pub info: Infos,
    covers: Queue,
    covers_big: Queue,
    strips: Queue,
}

impl Loader {
    pub fn new(ctx: egui::Context) -> Self {
        let info = Infos::default();
        std::thread::spawn(crate::clipcache::prune);
        let (covers, covers_big, strips, waves) = (Queue::default(), Queue::default(), Queue::default(), Queue::default());
        for _ in 0..COVER_THREADS {
            let (info, queue, ctx) = (info.clone(), covers.clone(), ctx.clone());
            std::thread::spawn(move || worker(info, queue, ctx, cover));
        }
        for _ in 0..COVER_BIG_THREADS {
            let (info, queue, ctx) = (info.clone(), covers_big.clone(), ctx.clone());
            std::thread::spawn(move || worker(info, queue, ctx, cover_big));
        }
        {
            let (info, queue, ctx) = (info.clone(), waves.clone(), ctx.clone());
            std::thread::spawn(move || worker(info, queue, ctx, wave));
        }
        {
            let (info, queue, ctx) = (info.clone(), strips.clone(), ctx.clone());
            std::thread::spawn(move || strip_worker(info, queue, waves, ctx));
        }
        Self { info, covers, covers_big, strips }
    }

    /// Pone el archivo primero en la fila: lo último que se pidió es lo que se está mirando.
    fn push(queue: &Queue, path: &Path) {
        let (q, cv) = &**queue;
        q.lock().unwrap().push_front(path.to_path_buf());
        cv.notify_one();
    }

    /// Pide la portada (para una tarjeta que se está viendo: va primero en la fila).
    /// `stamp` es el tamaño y la fecha del archivo: si cambiaron desde la última vez (por ejemplo,
    /// un clip que la grabadora estaba terminando de escribir), se vuelve a leer todo.
    pub fn want_cover(&self, path: &Path, stamp: (u64, SystemTime)) {
        let mut info = self.info.lock().unwrap();
        let e = info.entry(path.to_path_buf()).or_default();
        let mut strip = false;
        let mut wave = false;
        if e.stamp != Some(stamp) {
            // El archivo cambió: se vuelve a leer todo, pero los pedidos que había siguen en pie (la
            // tira y la onda se vuelven a armar con lo nuevo; la portada se reencola sola más abajo).
            strip = e.strip_requested;
            wave = e.wave_requested;
            *e = Info { stamp: Some(stamp), ..Info::default() };
        }
        let cover = !e.cover_requested && e.cover.is_none() && e.error.is_none();
        e.cover_requested = true;
        e.strip_requested |= strip;
        e.wave_requested |= wave;
        drop(info);
        // Un solo trabajo en la fila de tiras alcanza: si hay tira pedida, el worker la arma (y de paso
        // carga la onda); si sólo había onda, carga los metadatos sin armar la tira.
        if strip || wave {
            Self::push(&self.strips, path);
        }
        if cover {
            Self::push(&self.covers, path);
        }
    }

    /// Saca de la cola de portadas los pedidos que ya no están visibles y resetea `cover_requested`
    /// (si todavía no tienen portada ni error) para que vuelvan a pedirse al volver a verlos.
    /// No toca la tira ni la forma de onda.
    pub fn prune_covers(&self, visible: &HashSet<&Path>) -> usize {
        let removed: Vec<PathBuf> = {
            let mut q = self.covers.0.lock().unwrap();
            let mut kept = VecDeque::with_capacity(q.len());
            let mut dropped = Vec::new();
            while let Some(p) = q.pop_front() {
                if visible.contains(p.as_path()) {
                    kept.push_back(p);
                } else {
                    dropped.push(p);
                }
            }
            *q = kept;
            dropped
        };
        let count = removed.len();
        if count > 0 {
            let mut info = self.info.lock().unwrap();
            for p in removed {
                if let Some(e) = info.get_mut(&p) {
                    if e.cover.is_none() && e.error.is_none() {
                        e.cover_requested = false;
                    }
                }
            }
        }
        count
    }

    /// Pide la tira de miniaturas y la forma de onda (prioridad: está en la línea de tiempo).
    /// Pide la portada grande (512 px) para una casilla grande de Bento que se está viendo.
    pub fn want_cover_big(&self, path: &Path, stamp: (u64, SystemTime)) {
        let mut info = self.info.lock().unwrap();
        let e = info.entry(path.to_path_buf()).or_default();
        let mut strip = false;
        let mut wave = false;
        let mut base = false;
        let mut changed = false;
        if e.stamp != Some(stamp) {
            strip = e.strip_requested;
            wave = e.wave_requested;
            base = e.cover_requested;
            *e = Info { stamp: Some(stamp), ..Info::default() };
            changed = true;
        }
        let big = !e.cover_big_requested && e.cover_big.is_none() && e.error.is_none();
        e.cover_big_requested = true;
        e.cover_requested |= base;
        e.strip_requested |= strip;
        e.wave_requested |= wave;
        drop(info);
        if changed {
            if strip || wave {
                Self::push(&self.strips, path);
            }
            if base {
                Self::push(&self.covers, path);
            }
        }
        if big {
            Self::push(&self.covers_big, path);
        }
    }

    /// Suelta las portadas grandes de las casillas que ya no están visibles (el TextureHandle se libera)
    /// y saca de la fila las que todavía no habían llegado. Las que siguen visibles no se tocan.
    pub fn release_big_covers(&self, visible: &HashSet<&Path>) {
        {
            let mut q = self.covers_big.0.lock().unwrap();
            let mut kept = VecDeque::with_capacity(q.len());
            while let Some(p) = q.pop_front() {
                if visible.contains(p.as_path()) {
                    kept.push_back(p);
                }
            }
            *q = kept;
        }
        let mut dropped_tex = Vec::new();
        {
            let mut info = self.info.lock().unwrap();
            for (p, e) in info.iter_mut() {
                if visible.contains(p.as_path()) {
                    continue;
                }
                if let Some(t) = e.cover_big.take() {
                    dropped_tex.push(t);
                }
                e.cover_big_requested = false;
            }
        }
        drop(dropped_tex);
    }

    pub fn want_strip(&self, path: &Path) {
        let mut info = self.info.lock().unwrap();
        let e = info.entry(path.to_path_buf()).or_default();
        if !e.strip_requested {
            e.strip_requested = true;
            drop(info);
            Self::push(&self.strips, path);
        }
    }

    /// Pide sólo la forma de onda y los metadatos (lo que una tarjeta de la grilla muestra): no arma la
    /// tira de miniaturas, que sólo hacen falta en el inspector y en la línea de tiempo.
    /// Contrato: en la grilla `want_cover` se llama antes que `want_wave`, así que un clip pedido desde la
    /// línea de tiempo ya llega con `strip_requested` en true y con la onda en camino: acá no se encola
    /// nada (el job de tira carga los metadatos/onda de paso; encolar de nuevo sólo duplica la fila y
    /// puede rearmar la tira descartando el avance que tenía).
    pub fn want_wave(&self, path: &Path) {
        let mut info = self.info.lock().unwrap();
        let e = info.entry(path.to_path_buf()).or_default();
        // Con la onda ya en memoria (por ejemplo, cargada por un want_strip de la línea de tiempo) o con
        // la tira ya pedida, no hay nada que hacer acá.
        let push = !e.wave_requested && e.wave.is_none() && !e.strip_requested;
        e.wave_requested = true;
        drop(info);
        if push {
            Self::push(&self.strips, path);
        }
    }

    /// El corrimiento anotado para la cámara de `path` (lo grabó la grabadora en la caché del `.cam.mp4`).
    /// Se recuerda por tamaño y fecha del `.cam` y de su archivo de caché (también la falta de
    /// corrimiento): mirarlos es solo stat; leer y parsear el JSON (que además le cambia la fecha a la
    /// caché) es lo que se evita, y esto se pregunta hasta por cuadro de la vista previa.
    pub fn cam_src(&self, path: &Path) -> Option<i64> {
        let cam = media::cam_path(path)?;
        let stamp = (|| {
            let m = std::fs::metadata(&cam).ok()?;
            let cache = std::fs::metadata(crate::clipcache::cache_file(&cam)).ok().map(|m| m.len());
            Some(((m.len(), m.modified().unwrap_or(SystemTime::UNIX_EPOCH)), cache))
        })();
        if let Some(e) = self.info.lock().unwrap().get(&cam) {
            if e.cam_stamp == stamp {
                return e.cam_src;
            }
        }
        let c = crate::clipcache::load(&cam).and_then(|(_, _, c)| c);
        let mut info = self.info.lock().unwrap();
        let e = info.entry(cam).or_default();
        e.cam_src = c;
        e.cam_stamp = stamp;
        c
    }

    pub fn probe(&self, path: &Path) -> Option<Probe> {
        if let Some(p) = self.info.lock().unwrap().get(path).and_then(|i| i.probe.clone()) {
            return Some(p);
        }
        let p = media::probe(path).ok()?;
        self.info.lock().unwrap().entry(path.to_path_buf()).or_default().probe = Some(p.clone());
        Some(p)
    }

    /// Portada y duración ya cargadas (sin leer el archivo), para las filas de la paleta de búsqueda.
    pub fn cover_and_duration(&self, path: &Path) -> (Option<egui::TextureId>, Option<i64>) {
        let info = self.info.lock().unwrap();
        let Some(i) = info.get(path) else { return (None, None) };
        (i.cover.as_ref().map(|t| t.id()), i.probe.as_ref().map(|p| p.duration))
    }
}

fn worker(info: Infos, queue: Queue, ctx: egui::Context, job: fn(&Path, &Infos, &egui::Context)) {
    let _mf = Mf::init();
    loop {
        let p = {
            let (q, cv) = &*queue;
            let mut q = q.lock().unwrap();
            while q.is_empty() {
                q = cv.wait(q).unwrap();
            }
            q.pop_front().unwrap()
        };
        // Portadas y formas de onda ceden el disco mientras la vista previa busca o abre un video. La fila ya
        // se soltó arriba: no se espera con ningún bloqueo tomado.
        yield_to_playback();
        job(&p, &info, &ctx);
        ctx.request_repaint();
    }
}

fn ensure_probe(p: &Path, info: &Mutex<HashMap<PathBuf, Info>>) -> Option<Probe> {
    if let Some(pr) = info.lock().unwrap().get(p).and_then(|i| i.probe.clone()) {
        return Some(pr);
    }
    match media::probe(p) {
        Ok(pr) => {
            info.lock().unwrap().entry(p.to_path_buf()).or_default().probe = Some(pr.clone());
            Some(pr)
        }
        Err(e) => {
            info.lock().unwrap().entry(p.to_path_buf()).or_default().error = Some(e.to_string());
            None
        }
    }
}

fn cover(p: &Path, info: &Infos, ctx: &egui::Context) {
    let Some(pr) = ensure_probe(p, info) else { return };
    if let Some(img) = cover_image(p, &pr) {
        let tex = ctx.load_texture(format!("cover:{}", p.display()), img, egui::TextureOptions::LINEAR);
        info.lock().unwrap().entry(p.to_path_buf()).or_default().cover = Some(tex);
    } else {
        // Se leyó el archivo pero no se pudo decodificar (por ejemplo HEVC sin su extensión): queda marcado
        // como error, así la tarjeta dice "No se puede leer" en vez de "Cargando…" para siempre. No se reintenta.
        info.lock().unwrap().entry(p.to_path_buf()).or_default().error = Some(decode_error(&pr));
    }
}

fn cover_big(p: &Path, info: &Infos, ctx: &egui::Context) {
    let Some(pr) = ensure_probe(p, info) else { return };
    if let Some(img) = cover_image_w(p, &pr, COVER_BIG_WIDTH) {
        let tex = ctx.load_texture(format!("cover_big:{}", p.display()), img, egui::TextureOptions::LINEAR);
        info.lock().unwrap().entry(p.to_path_buf()).or_default().cover_big = Some(tex);
    }
}

/// Motivo de un clip que se lee pero no se puede decodificar (mismo texto que muestra la vista previa).
fn decode_error(pr: &Probe) -> String {
    if pr.codec() == "HEVC" {
        tr!(
            "Windows no puede decodificar este video HEVC. Instalá \"Extensiones de video HEVC\" desde Microsoft Store.",
            "Windows can't decode this HEVC video. Install \"HEVC Video Extensions\" from the Microsoft Store.",
            "O Windows não consegue decodificar este vídeo HEVC. Instale \"Extensões de Vídeo HEVC\" pela Microsoft Store."
        )
    } else {
        tr!(
            "Windows no puede decodificar este video.",
            "Windows can't decode this video.",
            "O Windows não consegue decodificar este vídeo."
        )
    }
    .to_string()
}

/// Portada: el fotograma clave anterior al segundo 1 (o a la mitad, si el clip es más corto), que sale de un
/// solo cuadro. Por CPU: para una imagen suelta, abrir el decodificador por CPU tarda unos 60 ms y por GPU 300.
/// Se saca a 512 px de ancho para que la casilla grande de Bento no se vea borrosa.
/// La base se saca a 256 px de ancho; la casilla grande de Bento pide aparte la de 512.
pub(super) fn cover_image(p: &Path, pr: &Probe) -> Option<egui::ColorImage> {
    cover_image_w(p, pr, COVER_WIDTH)
}

fn cover_image_w(p: &Path, pr: &Probe, width: u32) -> Option<egui::ColorImage> {
    let (w, h) = fit(pr, width);
    let mut v = Video::open_cpu(p, w, h).ok()?;
    v.key_frame_before((pr.duration / 2).min(10_000_000)).ok().flatten()
}

/// Intervalo entre avances parciales de la forma de onda mientras se decodifica.
const WAVE_PARTIAL_INTERVAL: Duration = Duration::from_millis(300);

/// Si `p` ya tiene forma de onda en memoria. Los parciales los publica un solo hilo (el de las ondas), así que
/// una onda presente al empezar un trabajo ya está terminada (o es la vacía que deja un error).
fn wave_ready(p: &Path, info: &Infos) -> bool {
    info.lock().unwrap().get(p).is_some_and(|e| e.wave.is_some())
}

/// Ejecuta la decodificación progresiva de la forma de onda: publica parciales sin tocar la caché
/// y guarda en disco solo cuando termina entera; un error nunca se guarda y deja una onda vacía, para que
/// la pista salga de "Cargando audio…". Si `p` ya tiene onda (por ejemplo, un segundo pedido del mismo
/// clip), no decodifica ni toca la que hay.
fn run_wave<F, P, S>(p: &Path, info: &Infos, decode: F, mut on_repaint: P, mut save_cache: S) -> bool
where
    F: FnOnce(&mut dyn FnMut(Wave)) -> anyhow::Result<Wave>,
    P: FnMut(),
    S: FnMut(&Path, &Wave),
{
    if wave_ready(p, info) {
        return true;
    }
    let mut publish = |partial: Wave| {
        if partial.is_empty() {
            return;
        }
        info.lock().unwrap().entry(p.to_path_buf()).or_default().wave = Some(partial);
        on_repaint();
    };
    match decode(&mut publish) {
        Ok(full) => {
            save_cache(p, &full);
            info.lock().unwrap().entry(p.to_path_buf()).or_default().wave = Some(full);
            on_repaint();
            true
        }
        Err(_) => {
            info.lock().unwrap().entry(p.to_path_buf()).or_default().wave = Some(Wave::default());
            on_repaint();
            false
        }
    }
}

/// Forma de onda de un clip que no la tiene en la caché (los importados): decodifica todo el audio.
fn wave(p: &Path, info: &Infos, ctx: &egui::Context) {
    // Un segundo pedido del mismo clip, con la onda ya hecha: no se vuelve a leer nada.
    if wave_ready(p, info) {
        return;
    }
    let kf = info.lock().unwrap().get(p).and_then(|e| e.keyframes.clone());
    yield_to_playback();
    wait_while_playing();
    let kf = kf.unwrap_or_else(|| media::keyframes(p).unwrap_or_default());
    yield_to_playback();
    wait_while_playing();
    run_wave(
        p,
        info,
        |on_partial| media::waveform_progressive(p, WAVE_PARTIAL_INTERVAL, on_partial),
        || ctx.request_repaint(),
        |path, full| crate::clipcache::save(path, full, &kf),
    );
}

/// Decodificadores de tira abiertos a la vez, como mucho: abrir uno tarda unos 300 ms, pero cada uno ocupa
/// memoria de video. Si hace falta otro, se cierra el que hace más que no se usa.
const OPEN_STRIPS: usize = 3;

/// Una tira en curso: qué miniaturas faltan y su decodificador (abierto mientras hace falta).
pub(super) struct Strip {
    path: PathBuf,
    plan: Vec<Thumb>,
    size: (u32, u32),
    done: Vec<bool>,
    next: usize,
    video: Option<Video>,
    used: u64,
}

impl Strip {
    pub(super) fn new(path: &Path, plan: Vec<Thumb>, pr: &Probe) -> Strip {
        let done = vec![false; plan.len()];
        Strip { path: path.to_path_buf(), plan, size: fit(pr, 160), done, next: 0, video: None, used: 0 }
    }

    /// La primera de `wanted` (las que la pantalla muestra vacías) que falte.
    fn urgent(&self, wanted: &[usize]) -> Option<usize> {
        wanted.iter().copied().find(|&i| i < self.done.len() && !self.done[i])
    }

    /// La siguiente que falte, en orden.
    pub(super) fn in_order(&mut self) -> Option<usize> {
        while self.next < self.done.len() && self.done[self.next] {
            self.next += 1;
        }
        (self.next < self.done.len()).then_some(self.next)
    }

    /// Saca la imagen de la miniatura `i`. Si sigue en el mismo tramo que la anterior, lee hacia adelante
    /// sin volver a buscar, así que recorrer la tira en orden decodifica cada cuadro una sola vez.
    pub(super) fn frame(&mut self, i: usize) -> Option<egui::ColorImage> {
        self.done[i] = true;
        if self.video.is_none() {
            match Video::open(&self.path, self.size.0, self.size.1, true) {
                Ok(v) => self.video = Some(v),
                Err(_) => {
                    // No se puede decodificar: no hay tira.
                    self.done.fill(true);
                    return None;
                }
            }
        }
        let t = &self.plan[i];
        self.video.as_mut()?.frame_ahead(t.at, t.key).ok().flatten()
    }
}

/// Carga los metadatos del clip: probe (o error), claves y corrimiento de cámara de la caché, y la forma
/// de onda (de la caché si está; si no, la encola en su fila). No arma la tira: los pedidos de sólo onda
/// terminan acá, sin decodificar miniaturas.
fn load_clip_meta(p: &Path, info: &Infos, waves: &Queue, ctx: &egui::Context) -> Option<(Probe, Vec<i64>)> {
    let pr = ensure_probe(p, info)?;
    let (wave, kf, cam_src) = match crate::clipcache::load(p) {
        Some((w, k, c)) => {
            let wave = if w.is_empty() { None } else { Some(w) };
            let kf = if k.is_empty() { media::keyframes(p).unwrap_or_default() } else { k };
            (wave, kf, c)
        }
        None => (None, media::keyframes(p).unwrap_or_default(), None),
    };
    {
        let mut i = info.lock().unwrap();
        let e = i.entry(p.to_path_buf()).or_default();
        e.keyframes = Some(kf.clone());
        e.cam_src = cam_src;
        match wave {
            Some(w) => e.wave = Some(w),
            None => Loader::push(waves, p),
        }
    }
    ctx.request_repaint();
    Some((pr, kf))
}

/// Arma la tira de un clip: los metadatos y, sobre ellos, el plan de miniaturas (una por segundo, 150 como
/// mucho, cada una sobre el fotograma clave más cercano si hay uno a menos de medio paso).
fn start_strip(p: &Path, info: &Infos, waves: &Queue, ctx: &egui::Context) -> Option<Strip> {
    let (pr, kf) = load_clip_meta(p, info, waves, ctx)?;
    let plan = strip_plan(pr.duration, &kf);
    info.lock().unwrap().entry(p.to_path_buf()).or_default().thumbs = plan.clone();
    ctx.request_repaint();
    Some(Strip::new(p, plan, &pr))
}

/// Hilo de las tiras: atiende todas las que hay en la línea de tiempo a la vez. Primero las miniaturas que la
/// pantalla muestra vacías, de cualquier clip; cuando no falta ninguna, sigue en orden con la tira pedida
/// más recientemente.
fn strip_worker(info: Infos, queue: Queue, waves: Queue, ctx: egui::Context) {
    let _mf = Mf::init();
    let mut strips: Vec<Strip> = Vec::new();
    let mut tick = 0;
    loop {
        let new: Vec<PathBuf> = {
            let (q, cv) = &*queue;
            let mut q = q.lock().unwrap();
            while q.is_empty() && strips.is_empty() {
                q = cv.wait(q).unwrap();
            }
            q.drain(..).collect()
        };
        yield_to_playback();
        // Mientras se reproduce, la tira espera sin bloqueos tomados y sigue desde donde estaba.
        wait_while_playing();
        // La fila tiene lo más reciente adelante: se agregan de la más vieja a la más nueva, cada una primera.
        // Un pedido de sólo onda (grilla) carga los metadatos y nada más; uno de tira (inspector o línea de
        // tiempo) arma además el plan de miniaturas.
        for p in new.into_iter().rev() {
            let strip = info.lock().unwrap().get(&p).is_some_and(|e| e.strip_requested);
            if strip {
                strips.retain(|s| s.path != p);
                if let Some(s) = start_strip(&p, &info, &waves, &ctx) {
                    strips.insert(0, s);
                }
            } else {
                load_clip_meta(&p, &info, &waves, &ctx);
            }
        }
        let urgent = {
            let i = info.lock().unwrap();
            strips.iter().enumerate().find_map(|(k, s)| Some((k, s.urgent(&i.get(&s.path)?.wanted)?)))
        };
        let Some((k, t)) = urgent.or_else(|| strips.iter_mut().enumerate().find_map(|(k, s)| Some((k, s.in_order()?)))) else {
            strips.clear();
            continue;
        };
        yield_to_playback();
        wait_while_playing();
        tick += 1;
        strips[k].used = tick;
        if strips[k].video.is_none() && strips.iter().filter(|s| s.video.is_some()).count() >= OPEN_STRIPS {
            if let Some(old) = strips.iter_mut().filter(|s| s.video.is_some()).min_by_key(|s| s.used) {
                old.video = None;
            }
        }
        let s = &mut strips[k];
        if let Some(img) = s.frame(t) {
            let at = s.plan[t].at;
            let tex = ctx.load_texture(format!("strip:{}:{at}", s.path.display()), img, egui::TextureOptions::LINEAR);
            // Si el archivo cambió mientras tanto, la tira es otra: esta imagen ya no va.
            if let Some(th) = info.lock().unwrap().get_mut(&s.path).and_then(|e| e.thumbs.get_mut(t)).filter(|th| th.at == at) {
                th.tex = Some(tex);
            }
            ctx.request_repaint();
        }
        // Las terminadas sueltan su decodificador.
        strips.retain(|s| s.done.contains(&false));
    }
}

/// Cuánto después de un fotograma clave se pide el cuadro: el índice del archivo da su tiempo redondeado
/// y sin el corrimiento de los cuadros B, y pedirlo justo encima podría hacer buscar desde el clave anterior.
const KEY_MARGIN: i64 = 500_000; // 50 ms

/// Las miniaturas que va a tener la tira: una por segundo (150 como mucho), cada una sobre el fotograma
/// clave más cercano si hay uno a menos de medio paso (así sale de un solo cuadro).
pub(super) fn strip_plan(duration: i64, keys: &[i64]) -> Vec<Thumb> {
    let step = (duration / 150).max(10_000_000);
    let mut plan: Vec<Thumb> = Vec::new();
    let mut t = 0;
    while t < duration {
        let prev = plan.last().map_or(i64::MIN, |p| p.at);
        let from = keys.partition_point(|&k| k <= t - step / 2);
        let near = keys[from..].iter().copied().take_while(|&k| k < t + step / 2).filter(|&k| k > prev).min_by_key(|&k| (k - t).abs());
        let at = near.map_or(t, |k| (k + KEY_MARGIN).min(duration - 1));
        // Sin índice de claves no se sabe hasta dónde conviene seguir leyendo: se busca cada vez.
        let key = keys[..keys.partition_point(|&k| k <= at)].last().copied().unwrap_or(at);
        plan.push(Thumb { at, key, tex: None });
        t += step;
    }
    plan
}

/// La miniatura que muestra un cuadro de la línea de tiempo que abarca `lo..=hi` del archivo: de las que caen
/// adentro, la más barata de sacar (y entre esas, la más cercana al centro); si el cuadro abarca menos que la
/// distancia entre miniaturas, la más cercana. Es siempre la misma llegue cuando llegue, así el cuadro queda
/// vacío hasta que está y después no cambia de imagen.
pub fn thumb_for(thumbs: &[Thumb], lo: i64, hi: i64) -> Option<usize> {
    let (a, b) = (thumbs.partition_point(|t| t.at < lo), thumbs.partition_point(|t| t.at <= hi));
    let c = (lo + hi) / 2;
    let dist = |i: usize| (thumbs[i].at - c).abs();
    if a < b {
        return (a..b).min_by_key(|&i| (thumbs[i].at - thumbs[i].key, dist(i)));
    }
    [a.checked_sub(1), Some(a)].into_iter().flatten().filter(|&i| i < thumbs.len()).min_by_key(|&i| dist(i))
}

fn fit(p: &Probe, w: u32) -> (u32, u32) {
    let w = w.min(p.width.max(2)) & !1;
    let h = ((w as u64 * p.height as u64 / p.width.max(1) as u64) as u32).max(2) & !1;
    (w, h)
}

// --- Lista de archivos ---------------------------------------------------------------

fn library_file() -> PathBuf {
    app_dir().join("library.json")
}

#[derive(serde::Serialize, serde::Deserialize, Default, Clone)]
pub struct LibraryStore {
    #[serde(default)]
    pub imported: Vec<PathBuf>,
    #[serde(default)]
    pub favorites: Vec<PathBuf>,
}

pub fn load_library_store() -> LibraryStore {
    let Some(s) = std::fs::read_to_string(library_file()).ok() else {
        return LibraryStore::default();
    };
    if let Ok(store) = serde_json::from_str::<LibraryStore>(&s) {
        return store;
    }
  serde_json::from_str::<Vec<PathBuf>>(&s)
        .map(|imported| LibraryStore { imported, ..LibraryStore::default() })
        .unwrap_or_default()
}

fn save_library_store(store: &LibraryStore) {
    let _ = crate::log::write_file("library.json", &serde_json::to_string_pretty(store).unwrap_or_default());
}

pub fn load_imported() -> Vec<PathBuf> {
    load_library_store().imported
}

pub fn save_imported(v: &[PathBuf]) {
    let mut store = load_library_store();
    store.imported = v.to_vec();
    save_library_store(&store);
}

pub fn load_favorites() -> std::collections::HashSet<PathBuf> {
    load_library_store().favorites.into_iter().collect()
}

pub fn save_favorites(fav: &std::collections::HashSet<PathBuf>) {
    let mut store = load_library_store();
    store.favorites = fav.iter().cloned().collect();
    store.favorites.sort_unstable();
    save_library_store(&store);
}

#[derive(serde::Serialize, serde::Deserialize)]
struct ExportMeta {
    source_bytes: u64,
}

pub fn write_export_meta(out: &Path, source_bytes: u64) {
    let p = export_meta_path(out);
    let m = ExportMeta { source_bytes };
    let _ = std::fs::write(p, serde_json::to_string(&m).unwrap_or_default());
}

pub fn read_export_source_bytes(out: &Path) -> Option<u64> {
    let p = export_meta_path(out);
    let v: ExportMeta = serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok()?;
    (v.source_bytes > 0).then_some(v.source_bytes)
}

fn export_meta_path(out: &Path) -> PathBuf {
    out.with_extension("clippy-meta.json")
}

/// El `.cam.mp4` de una segunda pantalla: "Clippy 4.cam.mp4" junto a "Clippy 4.mp4". No se lista solo en la
/// biblioteca: es la cámara del clip principal.
pub fn is_cam(p: &Path) -> bool {
    let mp4 = p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("mp4"));
    mp4 && p.file_stem().and_then(|s| s.to_str()).is_some_and(|s| s.to_lowercase().ends_with(".cam"))
}

/// De un `.cam.mp4` al clip principal; de un principal a su cámara.
pub fn cam_pair(p: &Path) -> PathBuf {
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("mp4").to_string();
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_string();
    match stem.strip_suffix(".cam") {
        Some(base) => p.with_file_name(format!("{base}.{ext}")),
        None => p.with_file_name(format!("{stem}.cam.{ext}")),
    }
}

pub fn is_video(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| VIDEO_EXTS.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

/// Nombre de carpeta de exportación (biblioteca y `scan_library` la omiten).
pub fn is_exports_dir_name(name: &str) -> bool {
    matches!(name.to_ascii_lowercase().as_str(), "exportados" | "exports")
}

/// Archivo temporal de copia o exportación en curso.
pub fn is_temp_clip_path(p: &Path) -> bool {
    p.to_string_lossy().contains("clippy-tmp")
}

/// Subcarpeta de la raíz de clips que no entra en `scan_library`.
pub fn skip_library_subdir(root: &Path, dir: &Path) -> bool {
    dir.parent() == Some(root)
        && dir
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(is_exports_dir_name)
}

/// Está dentro de la carpeta de exportados de la biblioteca.
pub fn under_exports(root: &Path, p: &Path) -> bool {
    p.strip_prefix(root).ok().and_then(|rel| rel.components().next()).and_then(|c| c.as_os_str().to_str()).is_some_and(is_exports_dir_name)
}

/// Video que la biblioteca puede listar (no cámara `.cam`, temporal ni exportado).
pub fn listable_clip(root: &Path, p: &Path) -> bool {
    is_video(p) && !is_cam(p) && !is_temp_clip_path(p) && !under_exports(root, p)
}

/// Videos de `dir` que se muestran (el archivo temporal de una exportación en curso y las cámaras `.cam.mp4`
/// de las segundas pantallas, que acompañan a su clip, no).
fn videos_in(dir: &Path) -> impl Iterator<Item = PathBuf> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| is_video(p) && !is_cam(p) && !is_temp_clip_path(p))
}

fn clip_kind(p: &Path, imported: bool) -> ClipKind {
    if imported {
        ClipKind::Imported
    } else if p.file_stem().and_then(|s| s.to_str()).is_some_and(is_clippy_export_stem) {
        ClipKind::Exported
    } else {
        ClipKind::Clip
    }
}

fn asset_from_path(p: PathBuf, imported: bool, game: Option<String>) -> Option<Asset> {
    std::fs::metadata(&p).ok().map(|m| {
        let kind = clip_kind(&p, imported);
        Asset {
            title: pretty_name(&p),
            size: m.len(),
            modified: m.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            path: p,
            imported,
            game,
            kind,
            export_only: false,
        }
    })
}

/// `s` empieza con `prefix` sin distinguir mayúsculas; devuelve el resto.
fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let mut rest = s;
    for pc in prefix.chars() {
        let mut it = rest.chars();
        let c = it.next()?;
        if !c.to_lowercase().eq(pc.to_lowercase()) {
            return None;
        }
        rest = it.as_str();
    }
    Some(rest)
}

fn is_number_groups(x: &str, groups: usize) -> bool {
    let g: Vec<&str> = x.split('-').collect();
    g.len() == groups && g.iter().all(|d| !d.is_empty() && d.chars().all(|c| c.is_ascii_digit()))
}

/// `rest` tiene la forma `fecha_hora` del grabador (`2026-11-15_23-38-30`).
fn is_date_time_suffix(rest: &str) -> bool {
    let mut it = rest.split('_');
    let (Some(d), Some(t), None) = (it.next(), it.next(), it.next()) else {
        return false;
    };
    is_number_groups(d, 3) && is_number_groups(t, 3)
}

/// Saca el sufijo de copia que agrega Windows al duplicar un archivo: " (2)", " (3)"...
fn strip_copy_suffix(s: &str) -> &str {
    if let Some(open) = s.rfind(" (") {
        if let Some(num) = s[open + 2..].strip_suffix(')') {
            if !num.is_empty() && num.chars().all(|c| c.is_ascii_digit()) {
                return &s[..open];
            }
        }
    }
    s
}

/// Nombre de clip de un juego según el grabador: "<juego> N" o "<juego>_fecha_hora" (con o sin sufijo de copia).
fn stem_matches_game(stem: &str, game: &str) -> bool {
    let stem = strip_copy_suffix(stem);
    let Some(rest) = strip_prefix_ci(stem, game) else {
        return false;
    };
    if let Some(r) = rest.strip_prefix(' ') {
        return !r.is_empty() && r.chars().all(|c| c.is_ascii_digit());
    }
    if let Some(r) = rest.strip_prefix('_') {
        return is_date_time_suffix(r);
    }
    false
}

fn is_reserved_game_name(name: &str) -> bool {
    matches!(name.to_lowercase().as_str(), "clipez" | "clippy")
}

fn sort_known_games(known: &mut [String]) {
    known.sort_by(|a, b| b.chars().count().cmp(&a.chars().count()).then_with(|| a.to_lowercase().cmp(&b.to_lowercase())));
}

/// Juego de un clip por el prefijo de su nombre, si es uno de los juegos conocidos.
fn infer_game(p: &Path, known: &[String]) -> Option<String> {
    let stem = p.file_stem()?.to_str()?;
    known.iter().find(|g| stem_matches_game(stem, g)).cloned()
}

/// Nombres de carpeta que son juegos conocidos. Una carpeta lo sigue siendo aunque sus clips se hayan movido
/// a otra parte: alcanza con que algún clip de la biblioteca (de cualquier carpeta, de la raíz o importado)
/// tenga su prefijo del grabador, "<juego> N" o "<juego>_fecha_hora" (con o sin sufijo de copia " (2)").
fn known_games(subs: &[(String, PathBuf, Vec<PathBuf>)], other_clips: &[PathBuf]) -> Vec<String> {
    let mut known: Vec<String> = subs
        .iter()
        .filter(|(name, _, _)| {
            !is_reserved_game_name(name)
                && other_clips.iter().chain(subs.iter().flat_map(|s| s.2.iter())).any(|p| {
                    p.file_stem().and_then(|s| s.to_str()).is_some_and(|s| stem_matches_game(s, name))
                })
        })
        .map(|(name, _, _)| name.clone())
        .collect();
    sort_known_games(&mut known);
    known
}

/// Un solo recorrido que reemplaza `scan` + `scan_all` (antes se leía todo dos veces): deja lo que se ve
/// (`dir` None = la de los clips, con sus carpetas; `dir` Some = adentro de esa carpeta), y el catálogo
/// completo (raíz, un nivel de subcarpetas e importados). Los más nuevos primero. Cada archivo se hace
/// `stat` una sola vez: lo que se ve reaprovecha los datos del catálogo.
pub fn scan_library(root: &Path, dir: Option<&Path>, imported: &[PathBuf]) -> (Vec<Folder>, Vec<Asset>, Vec<Asset>) {
    let mut folders: Vec<Folder> = Vec::new();
    let mut catalog: Vec<Asset> = Vec::new();
    let mut seen = HashSet::new();
    // La raíz se lee una sola vez: sus videos (catálogo) y sus subcarpetas (la misma lista que llena el
    // catálogo da el número de la carpeta).
    let mut root_videos: Vec<PathBuf> = Vec::new();
    let mut d_is_root_or_sub = dir == Some(root);
    let mut subs: Vec<(String, PathBuf, Vec<PathBuf>)> = Vec::new();
    for e in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let p = e.path();
        if is_video(&p) && !is_cam(&p) && !is_temp_clip_path(&p) {
            root_videos.push(p.clone());
        }
        if e.file_type().is_ok_and(|t| t.is_dir()) && !skip_library_subdir(root, &p) {
            if dir == Some(p.as_path()) {
                d_is_root_or_sub = true;
            }
            let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let videos: Vec<PathBuf> = videos_in(&p).collect();
            subs.push((name, p, videos));
        }
    }
    let mut all_clips = root_videos.clone();
    for p in imported {
        if p.exists() {
            all_clips.push(p.clone());
        }
    }
    let known = known_games(&subs, &all_clips);
    let is_game_folder = |name: &str| known.iter().any(|g| g.eq_ignore_ascii_case(name));
    for (name, path, videos) in &subs {
        let is_game = is_game_folder(name);
        for p in videos {
            // El prefijo del nombre (si es un juego conocido) manda sobre la carpeta.
            let game = infer_game(p, &known).or_else(|| is_game.then(|| name.clone()));
            push_asset(&mut seen, &mut catalog, root, p.clone(), false, game);
        }
        folders.push(Folder { name: name.clone(), count: videos.len(), path: path.clone(), is_game });
    }
    for p in root_videos {
        let game = infer_game(&p, &known);
        push_asset(&mut seen, &mut catalog, root, p, false, game);
    }
    for p in imported {
        if p.exists() {
            let game = infer_game(p, &known);
            push_asset(&mut seen, &mut catalog, root, p.clone(), true, game);
        }
    }
    // Lo que se ve ahora: reaprovecha el catálogo (las raíces y las subcarpetas ya están con su stat); solo
    // se hace stat extra para una carpeta de afuera, importados no listables y la carpeta Exportados.
    let mut assets: Vec<Asset> = Vec::new();
    match dir {
        // En la raíz o en una subcarpeta de la raíz: son entradas del catálogo con esa carpeta.
        Some(d) if d_is_root_or_sub => {
            assets.extend(catalog.iter().filter(|a| a.path.parent() == Some(d)).cloned());
        }
        // Carpeta de afuera (o Exportados): sus videos con su stat, deduplicados.
        Some(d) => {
            let mut vistos = HashSet::new();
            for p in videos_in(d) {
                if vistos.insert(p.clone()) {
                    let game = infer_game(&p, &known);
                    if let Some(a) = asset_from_path(p, false, game) {
                        assets.push(a);
                    }
                }
            }
        }
        // La raíz: sus videos y todos los importados. Un importado que vive adentro de una subcarpeta de
        // la raíz entra al catálogo con su flag en false (el catálogo lo agota antes), pero en el panel
        // se ve como importado: se marca acá, como lo ponía `scan`. Los empates de fecha pueden quedar
        // en otro orden (la lista igual se ordena por fecha).
        None => {
            let importados: HashSet<&PathBuf> = imported.iter().collect();
            assets.extend(catalog.iter().filter(|a| a.path.parent() == Some(root) || a.imported || importados.contains(&a.path)).map(|a| {
                let mut a = a.clone();
                if importados.contains(&a.path) && a.path.parent() != Some(root) {
                    a.imported = true;
                    a.kind = ClipKind::Imported;
                }
                a
            }));
            let mut vistos = HashSet::new();
            for p in imported {
                if p.exists() && !listable_clip(root, p) && vistos.insert(p.clone()) {
                    let game = infer_game(p, &known);
                    if let Some(a) = asset_from_path(p.clone(), true, game) {
                        assets.push(a);
                    }
                }
            }
        }
    }
    folders.sort_by_key(|f| f.name.to_lowercase());
    assets.sort_by_key(|a| std::cmp::Reverse(a.modified));
    catalog.sort_by_key(|a| std::cmp::Reverse(a.modified));
    (folders, assets, catalog)
}

/// Un video para el catálogo: solo los listables, sin repetir (con su stat).
fn push_asset(seen: &mut HashSet<PathBuf>, catalog: &mut Vec<Asset>, root: &Path, p: PathBuf, imported: bool, game: Option<String>) {
    if !listable_clip(root, &p) || seen.contains(&p) {
        return;
    }
    if let Some(a) = asset_from_path(p, imported, game) {
        seen.insert(a.path.clone());
        catalog.push(a);
    }
}

/// Las carpetas de adentro de la de los clips (`root`) y los videos que se ven: en la de los clips (`dir` None), los
/// suyos y los importados; dentro de una carpeta, los de ella. Los más nuevos primero.
/// Para la biblioteca completa se usa `scan_library` (un solo recorrido); esta queda para listar una carpeta suelta.
pub fn scan(root: &Path, dir: Option<&Path>, imported: &[PathBuf]) -> (Vec<Folder>, Vec<Asset>) {
    let mut v: Vec<Asset> = Vec::new();
    let mut seen = HashSet::new();
    // Juegos conocidos: carpetas de la raíz cuyo nombre aparece como prefijo de algún clip de la biblioteca
    // (no hace falta que el clip siga adentro de la carpeta).
    let mut subs: Vec<(String, PathBuf, Vec<PathBuf>)> = Vec::new();
    let mut root_videos: Vec<PathBuf> = Vec::new();
    for e in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let p = e.path();
        if e.file_type().is_ok_and(|t| t.is_dir()) && !skip_library_subdir(root, &p) {
            let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
            subs.push((name, p.clone(), videos_in(&p).collect()));
        } else if is_video(&p) && !is_cam(&p) && !is_temp_clip_path(&p) {
            root_videos.push(p);
        }
    }
    let mut all_clips = root_videos;
    for p in imported {
        if p.exists() {
            all_clips.push(p.clone());
        }
    }
    let known = known_games(&subs, &all_clips);
    let owner_game = dir.and_then(|d| {
        let name = d.file_name()?.to_string_lossy().into_owned();
        known.iter().find(|g| g.eq_ignore_ascii_case(&name)).cloned()
    });
    let mut add = |p: PathBuf, imported: bool, game: Option<String>| {
        if seen.contains(&p) {
            return;
        }
        if let Some(a) = asset_from_path(p, imported, game) {
            seen.insert(a.path.clone());
            v.push(a);
        }
    };
    for p in videos_in(dir.unwrap_or(root)) {
        // El prefijo del nombre (si es un juego conocido) manda sobre la carpeta.
        let game = infer_game(&p, &known).or_else(|| owner_game.clone());
        add(p, false, game);
    }
    if dir.is_none() {
        for p in imported {
            let game = infer_game(p, &known);
            add(p.clone(), true, game);
        }
    }
    let mut folders: Vec<Folder> = subs
        .into_iter()
        .map(|(name, path, videos)| {
            let is_game = known.iter().any(|g| g.eq_ignore_ascii_case(&name));
            Folder { path, name, count: videos.len(), is_game }
        })
        .collect();
    folders.sort_by_key(|f| f.name.to_lowercase());
    v.sort_by_key(|a| std::cmp::Reverse(a.modified));
    (folders, v)
}

/// Export con prefijo Clippy cuando la carpeta de salida es la raíz de clips o está fuera de ella.
pub fn is_clippy_export_stem(stem: &str) -> bool {
    stem.starts_with("ClipEz_edit_")
        || stem.starts_with("ClipEz_discord_")
        || stem.starts_with("Clippy_edit_")
        || stem.starts_with("Clippy_discord_")
}

/// Hay que listar solo `Clippy_edit_*` y `Clippy_discord_*` (carpeta de export = raíz de clips o ruta externa).
pub fn export_scan_strict_filter(export_dir: &Path, clips_root: &Path) -> bool {
    export_dir == clips_root || !export_dir.starts_with(clips_root)
}

/// Videos en la carpeta de exportación, del más nuevo al más viejo (vista Salida).
pub fn scan_exports(export_dir: &Path, clips_root: &Path) -> Vec<Asset> {
    if !export_dir.is_dir() {
        return Vec::new();
    }
    let strict = export_scan_strict_filter(export_dir, clips_root);
    let mut v: Vec<Asset> = videos_in(export_dir)
        .filter(|p| {
            if !strict {
                return true;
            }
            p.file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(is_clippy_export_stem)
        })
        .filter_map(|p| asset_from_path(p, false, None))
        .collect();
    v.sort_by_key(|a| std::cmp::Reverse(a.modified));
    v
}

/// Suma al catálogo lo que da `scan_exports` (los exportados de la carpeta de salida) marcados como
/// `export_only`: se ven solo con el filtro «Exportados», no en «Todos» ni en los otros filtros. No toca la
/// vista Salida, que sigue usando `scan_exports` por su cuenta. Mantiene el orden de más nuevo a más viejo.
pub fn add_exports_to_catalog(catalog: &mut Vec<Asset>, export_dir: &Path, clips_root: &Path) {
    let mut seen: HashSet<PathBuf> = catalog.iter().map(|a| a.path.clone()).collect();
    let mut added = false;
    for mut a in scan_exports(export_dir, clips_root) {
        if !seen.insert(a.path.clone()) {
            continue;
        }
        a.kind = ClipKind::Exported;
        a.export_only = true;
        catalog.push(a);
        added = true;
    }
    if added {
        catalog.sort_by_key(|a| std::cmp::Reverse(a.modified));
    }
}

/// Filtro por tipo (o en edición) de la fila 1 de la vista Biblioteca.
#[derive(Clone, PartialEq, Eq, Debug, Default, Hash)]
pub enum LibFilter {
    #[default]
    All,
    Clips,
    Imported,
    Exported,
    /// Clips que están en la línea de tiempo.
    Edited,
}

impl LibFilter {
    pub fn matches(&self, a: &Asset, on_timeline: &HashSet<PathBuf>) -> bool {
        match self {
            // Los de la carpeta de exportación solo aparecen con el filtro «Exportados».
            LibFilter::All => !a.export_only,
            LibFilter::Clips => a.kind == ClipKind::Clip,
            LibFilter::Imported => a.kind == ClipKind::Imported,
            LibFilter::Exported => a.kind == ClipKind::Exported,
            LibFilter::Edited => !a.export_only && on_timeline.contains(&a.path),
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            LibFilter::All => tr!("Todos", "All", "Todos"),
            LibFilter::Clips => tr!("Clips", "Clips", "Clipes"),
            LibFilter::Imported => tr!("Importados", "Imported", "Importados"),
            LibFilter::Exported => tr!("Exportados", "Exported", "Exportados"),
            LibFilter::Edited => tr!("En edición", "In edit", "Em edição"),
        }
    }
}

/// Juego elegido en la fila 2 (clave en minúsculas).
#[derive(Clone, PartialEq, Eq, Debug, Default, Hash)]
pub enum GameSel {
    #[default]
    Any,
    NoGame,
    Game(String),
}

impl GameSel {
    pub fn matches(&self, game: Option<&str>) -> bool {
        match self {
            GameSel::Any => true,
            GameSel::NoGame => game.is_none(),
            GameSel::Game(key) => game.is_some_and(|g| g.to_lowercase() == *key),
        }
    }
}

/// Filtros activos que se combinan (y no se persisten).
#[derive(Clone, PartialEq, Eq, Debug, Default, Hash)]
pub struct Facets {
    pub folder: Option<PathBuf>,
    pub game: GameSel,
    pub favorites: bool,
    pub day: Option<(i32, u32, u32)>,
}

impl Facets {
    pub fn is_empty(&self) -> bool {
        self.folder.is_none() && self.game == GameSel::Any && !self.favorites && self.day.is_none()
    }
}

pub fn folder_matches(a: &Asset, folder: Option<&Path>) -> bool {
    folder.is_none_or(|dir| a.path.parent() == Some(dir))
}

pub fn day_matches(a: &Asset, day: Option<(i32, u32, u32)>, offset_secs: i32) -> bool {
    day.is_none_or(|d| local_day(a.modified, offset_secs) == d)
}

#[cfg(test)]
pub fn filter_section(
    assets: &[Asset],
    indices: Vec<usize>,
    filter: &LibFilter,
    facets: &Facets,
    on_timeline: &HashSet<PathBuf>,
    favorites: &HashSet<PathBuf>,
) -> Vec<usize> {
    let offset = local_offset_secs();
    indices
        .into_iter()
        .filter(|&i| {
            let a = &assets[i];
            filter.matches(a, on_timeline)
                && folder_matches(a, facets.folder.as_deref())
                && facets.game.matches(a.game.as_deref())
                && (!facets.favorites || favorites.contains(&a.path))
                && day_matches(a, facets.day, offset)
        })
        .collect()
}

pub fn sort_uses_day_groups(sort: LibSort) -> bool {
    matches!(sort, LibSort::ModifiedDesc | LibSort::ModifiedAsc)
}

pub fn build_catalog_cells(assets: &[Asset], indices: &[usize], sort: LibSort) -> Vec<GridCell> {
    if sort_uses_day_groups(sort) {
        catalog_grid_cells(&group_by_local_day(assets, indices, local_offset_secs()))
    } else {
        indices.iter().copied().map(GridCell::Asset).collect()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash, serde::Serialize, serde::Deserialize)]
pub enum LibSort {
    #[default]
    ModifiedDesc,
    ModifiedAsc,
    TitleAsc,
    TitleDesc,
}

/// Vista de Mis clips: cuadrícula de tarjetas, lista de filas o mosaico Bento por día.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash, serde::Serialize, serde::Deserialize)]
pub enum LibView {
    #[default]
    Grid,
    List,
    Bento,
}

impl LibView {
    pub const CHOICES: [LibView; 3] = [LibView::Grid, LibView::List, LibView::Bento];

    pub fn label(self) -> &'static str {
        match self {
            LibView::Grid => tr!("Cuadrícula", "Grid", "Grade"),
            LibView::List => tr!("Lista", "List", "Lista"),
            LibView::Bento => tr!("Bento", "Bento", "Bento"),
        }
    }

    pub fn glyph(self) -> crate::ui_kit::theme::Glyph {
        use crate::ui_kit::theme::Glyph;
        match self {
            LibView::Grid => Glyph::Grid,
            LibView::List => Glyph::List,
            LibView::Bento => Glyph::Bento,
        }
    }
}

impl LibSort {
    pub fn label(self) -> &'static str {
        match self {
            LibSort::ModifiedDesc => tr!("Más recientes", "Newest first", "Mais recentes"),
            LibSort::ModifiedAsc => tr!("Más antiguos", "Oldest first", "Mais antigos"),
            LibSort::TitleAsc => tr!("Nombre A–Z", "Name A–Z", "Nome A–Z"),
            LibSort::TitleDesc => tr!("Nombre Z–A", "Name Z–A", "Nome Z–A"),
        }
    }

    pub const CHOICES: [LibSort; 4] = [LibSort::ModifiedDesc, LibSort::ModifiedAsc, LibSort::TitleAsc, LibSort::TitleDesc];
}

/// Pasa a minúsculas y saca los acentos (para buscar sin distinguir mayúsculas ni tildes).
pub fn fold_search(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if ('\u{300}'..='\u{36f}').contains(&c) {
            continue;
        }
        let lower = c.to_lowercase().next().unwrap_or(c);
        let base = match lower {
            'á' | 'à' | 'ä' | 'â' | 'ã' | 'å' | 'ā' | 'ă' | 'ą' => 'a',
            'ç' | 'ć' | 'č' => 'c',
            'ď' | 'đ' => 'd',
            'é' | 'è' | 'ë' | 'ê' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => 'e',
            'í' | 'ì' | 'ï' | 'î' | 'ī' | 'ĭ' | 'į' | 'ı' => 'i',
            'ł' => 'l',
            'ñ' | 'ń' | 'ň' => 'n',
            'ó' | 'ò' | 'ö' | 'ô' | 'õ' | 'ø' | 'ō' | 'ŏ' | 'ő' => 'o',
            'ŕ' | 'ř' => 'r',
            'ś' | 'š' | 'ş' => 's',
            'ť' | 'ţ' => 't',
            'ú' | 'ù' | 'ü' | 'û' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => 'u',
            'ý' | 'ÿ' => 'y',
            'ź' | 'ż' | 'ž' => 'z',
            other => other,
        };
        out.push(base);
    }
    out
}

/// Índices en `assets` cuyo título o nombre de archivo contiene `query` (sin distinguir mayúsculas ni acentos).
pub fn filter_indices(assets: &[Asset], query: &str) -> Vec<usize> {
    let q = query.trim();
    if q.is_empty() {
        return (0..assets.len()).collect();
    }
    let q = fold_search(q);
    (0..assets.len())
        .filter(|&i| {
            let a = &assets[i];
            fold_search(&a.title).contains(&q)
                || a.path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .is_some_and(|n| fold_search(n).contains(&q))
        })
        .collect()
}

pub fn sort_indices(assets: &[Asset], indices: &mut [usize], sort: LibSort) {
    indices.sort_by(|&a, &b| {
        let (x, y) = (&assets[a], &assets[b]);
        match sort {
            LibSort::ModifiedDesc => y.modified.cmp(&x.modified),
            LibSort::ModifiedAsc => x.modified.cmp(&y.modified),
            LibSort::TitleAsc => x.title.to_ascii_lowercase().cmp(&y.title.to_ascii_lowercase()),
            LibSort::TitleDesc => y.title.to_ascii_lowercase().cmp(&x.title.to_ascii_lowercase()),
        }
    });
}

/// Día civil local a partir de `SystemTime` (`offset_secs`: segundos al este de UTC).
pub fn local_day(utc: SystemTime, offset_secs: i32) -> (i32, u32, u32) {
    let secs = utc.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_secs() as i64 + offset_secs as i64;
    civil_from_days(secs.div_euclid(86_400) as i32)
}

/// Algoritmo estándar: día civil desde el epoch (1970-01-01).
fn civil_from_days(days: i32) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = (if z >= 0 { z } else { z - 146_097 }) / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    (year, m as u32, d as u32)
}

/// Segundos al este de UTC para un instante concreto (en Windows respeta DST).
pub fn local_offset_secs_at(utc: SystemTime) -> i32 {
    #[cfg(windows)]
    {
        if let Some((y, mo, d, h, mi, s)) = local_wall_clock(utc) {
            let utc_secs = utc.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
            let local_secs = i64::from(days_from_civil(y, mo, d)) * 86_400 + i64::from(h) * 3600 + i64::from(mi) * 60 + i64::from(s);
            return (local_secs - utc_secs) as i32;
        }
    }
    timezone_bias_offset_secs()
}

pub fn local_offset_secs() -> i32 {
    local_offset_secs_at(SystemTime::now())
}

#[cfg(windows)]
fn local_wall_clock(utc: SystemTime) -> Option<(i32, u32, u32, u32, u32, u32)> {
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows::Win32::System::Time::{FileTimeToSystemTime, GetTimeZoneInformation, SystemTimeToTzSpecificLocalTime, TIME_ZONE_INFORMATION};
    let secs = utc.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_secs();
    let ft_ticks = (secs + 11_644_473_600u64).saturating_mul(10_000_000);
    let ft = FILETIME {
        dwLowDateTime: ft_ticks as u32,
        dwHighDateTime: (ft_ticks >> 32) as u32,
    };
    let mut utc_st = SYSTEMTIME::default();
    unsafe { FileTimeToSystemTime(&ft, &mut utc_st).ok() };
    let mut tzi = TIME_ZONE_INFORMATION::default();
    unsafe { GetTimeZoneInformation(&mut tzi) };
    let mut loc = SYSTEMTIME::default();
    unsafe { SystemTimeToTzSpecificLocalTime(Some(&tzi), &utc_st, &mut loc).ok() };
    Some((i32::from(loc.wYear), u32::from(loc.wMonth), u32::from(loc.wDay), u32::from(loc.wHour), u32::from(loc.wMinute), u32::from(loc.wSecond)))
}

#[cfg(windows)]
fn timezone_bias_offset_secs() -> i32 {
    use windows::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
    unsafe {
        let mut tzi = TIME_ZONE_INFORMATION::default();
        GetTimeZoneInformation(&mut tzi);
        -tzi.Bias * 60
    }
}

#[cfg(not(windows))]
fn timezone_bias_offset_secs() -> i32 {
    0
}

/// Día civil → días desde el epoch Unix (algoritmo estándar, inverso de `civil_from_days`).
fn days_from_civil(year: i32, month: u32, day: u32) -> i32 {
    let mut y = year;
    let mut m = month as i32;
    if m <= 2 {
        y -= 1;
        m += 12;
    }
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (m - 3) + 2) / 5 + day as i32 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Resumen de un día en el encabezado de la lista: qué día es y cuántos clips y bytes junta.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DayHeader {
    pub day: (i32, u32, u32),
    pub count: usize,
    pub bytes: u64,
}

/// Día de la semana con lunes = 0 … domingo = 6.
pub fn weekday_mon0(ymd: (i32, u32, u32)) -> u32 {
    (days_from_civil(ymd.0, ymd.1, ymd.2) + 3).rem_euclid(7) as u32
}

pub fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// Cantidad de días del mes (`month` 1..=12; 0 si no es un mes válido).
pub fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// Suma `delta` meses a (año, mes) cruzando años hacia adelante o atrás.
pub fn shift_month(year: i32, month: u32, delta: i32) -> (i32, u32) {
    let idx = year * 12 + (month as i32 - 1) + delta;
    (idx.div_euclid(12), idx.rem_euclid(12) as u32 + 1)
}

/// Grilla del calendario: 6 semanas de 7 días con la semana empezando el lunes; `None` en los huecos.
pub fn month_cells(year: i32, month: u32) -> Vec<Option<u32>> {
    let first = weekday_mon0((year, month, 1)) as usize;
    let n = days_in_month(year, month) as usize;
    let mut out = vec![None; 42];
    for d in 0..n {
        out[first + d] = Some(d as u32 + 1);
    }
    out
}

/// Días (año, mes, día locales) que tienen al menos un clip de `indices`.
pub fn days_with_clips(assets: &[Asset], indices: &[usize], offset_secs: i32) -> HashSet<(i32, u32, u32)> {
    indices.iter().map(|&i| local_day(assets[i].modified, offset_secs)).collect()
}

/// Nombre del mes en el idioma de la interfaz (en minúsculas en español y portugués).
pub fn month_name(month: u32) -> &'static str {
    match month {
        1 => tr!("enero", "January", "janeiro"),
        2 => tr!("febrero", "February", "fevereiro"),
        3 => tr!("marzo", "March", "março"),
        4 => tr!("abril", "April", "abril"),
        5 => tr!("mayo", "May", "maio"),
        6 => tr!("junio", "June", "junho"),
        7 => tr!("julio", "July", "julho"),
        8 => tr!("agosto", "August", "agosto"),
        9 => tr!("septiembre", "September", "setembro"),
        10 => tr!("octubre", "October", "outubro"),
        11 => tr!("noviembre", "November", "novembro"),
        12 => tr!("diciembre", "December", "dezembro"),
        _ => "",
    }
}

/// Nombre corto del mes para el chip del filtro por fecha.
pub fn month_short(month: u32) -> &'static str {
    match month {
        1 => tr!("ene", "Jan", "jan"),
        2 => tr!("feb", "Feb", "fev"),
        3 => tr!("mar", "Mar", "mar"),
        4 => tr!("abr", "Apr", "abr"),
        5 => tr!("may", "May", "mai"),
        6 => tr!("jun", "Jun", "jun"),
        7 => tr!("jul", "Jul", "jul"),
        8 => tr!("ago", "Aug", "ago"),
        9 => tr!("sep", "Sep", "set"),
        10 => tr!("oct", "Oct", "out"),
        11 => tr!("nov", "Nov", "nov"),
        12 => tr!("dic", "Dec", "dez"),
        _ => "",
    }
}

/// Nombre del día de la semana (lunes = 0).
pub fn weekday_name(w: u32) -> &'static str {
    match w % 7 {
        0 => tr!("lunes", "Monday", "segunda-feira"),
        1 => tr!("martes", "Tuesday", "terça-feira"),
        2 => tr!("miércoles", "Wednesday", "quarta-feira"),
        3 => tr!("jueves", "Thursday", "quinta-feira"),
        4 => tr!("viernes", "Friday", "sexta-feira"),
        5 => tr!("sábado", "Saturday", "sábado"),
        _ => tr!("domingo", "Sunday", "domingo"),
    }
}

/// Nombre corto del día de la semana (lunes = 0), para la cabecera del calendario.
pub fn weekday_short(w: u32) -> &'static str {
    match w % 7 {
        0 => tr!("Lun", "Mon", "Seg"),
        1 => tr!("Mar", "Tue", "Ter"),
        2 => tr!("Mié", "Wed", "Qua"),
        3 => tr!("Jue", "Thu", "Qui"),
        4 => tr!("Vie", "Fri", "Sex"),
        5 => tr!("Sáb", "Sat", "Sáb"),
        _ => tr!("Dom", "Sun", "Dom"),
    }
}

fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// Título del mes y año para la cabecera del calendario ("Enero de 2026").
pub fn month_title(year: i32, month: u32) -> String {
    let name = capitalize(month_name(month));
    trf!("{name} de {year}", "{name} {year}", "{name} de {year}")
}

/// Etiqueta corta de una fecha ("25 dic" o "25 dic 2025" si no es del año en curso).
pub fn day_chip_label(ymd: (i32, u32, u32), today: (i32, u32, u32)) -> String {
    let (y, m, d) = ymd;
    let mon = month_short(m);
    if y == today.0 {
        trf!("{d} {mon}", "{mon} {d}", "{d} {mon}")
    } else {
        trf!("{d} {mon} {y}", "{mon} {d}, {y}", "{d} {mon} {y}")
    }
}

pub fn day_heading(ymd: (i32, u32, u32), today: (i32, u32, u32), yesterday: (i32, u32, u32)) -> String {
    if ymd == today {
        return tr!("Hoy", "Today", "Hoje").into();
    }
    if ymd == yesterday {
        return tr!("Ayer", "Yesterday", "Ontem").into();
    }
    let (y, m, d) = ymd;
    let wd = capitalize(weekday_name(weekday_mon0(ymd)));
    let month = month_name(m);
    let date = trf!("{wd}, {d} de {month}", "{wd}, {month} {d}", "{wd}, {d} de {month}");
    if y == today.0 {
        date
    } else {
        trf!("{date} de {y}", "{date}, {y}", "{date} de {y}")
    }
}

/// Cuántos clips y cuánto pesan: "2 clips · 1,10 GB".
pub fn day_meta(h: &DayHeader) -> String {
    let c = crate::ui_kit::theme::fmt_count(h.count);
    let clips = if h.count == 1 {
        tr!("1 clip", "1 clip", "1 clipe").to_string()
    } else {
        trf!("{c} clips", "{c} clips", "{c} clipes")
    };
    format!("{clips} · {}", crate::ui_kit::theme::fmt_bytes(h.bytes as f64))
}

/// Agrupa índices (ya ordenados) por día local; cada grupo trae su día, cuántos clips y cuánto pesan.
pub fn group_by_local_day(assets: &[Asset], indices: &[usize], offset_secs: i32) -> Vec<(DayHeader, Vec<usize>)> {
    let mut out: Vec<(DayHeader, Vec<usize>)> = Vec::new();
    for &i in indices {
        let day = local_day(assets[i].modified, offset_secs);
        if out.last().is_some_and(|(h, _)| h.day == day) {
            let (h, v) = out.last_mut().unwrap();
            h.count += 1;
            h.bytes += assets[i].size;
            v.push(i);
        } else {
            out.push((DayHeader { day, count: 1, bytes: assets[i].size }, vec![i]));
        }
    }
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GridCell {
    Folder(usize),
    Asset(usize),
    DayHeader(DayHeader),
}

pub fn panel_grid_cells(folder_count: usize, asset_count: usize) -> Vec<GridCell> {
    let mut cells = Vec::with_capacity(folder_count + asset_count);
    cells.extend((0..folder_count).map(GridCell::Folder));
    cells.extend((0..asset_count).map(GridCell::Asset));
    cells
}

pub fn catalog_grid_cells(groups: &[(DayHeader, Vec<usize>)]) -> Vec<GridCell> {
    let mut cells = Vec::new();
    for (h, idxs) in groups {
        cells.push(GridCell::DayHeader(h.clone()));
        cells.extend(idxs.iter().copied().map(GridCell::Asset));
    }
    cells
}

/// Columnas de la grilla según ancho disponible.
pub fn grid_columns(available_width: f32, min_card_w: f32, gap: f32) -> usize {
    if available_width < min_card_w {
        return 1;
    }
    (((available_width + gap) / (min_card_w + gap)).floor() as usize).clamp(2, 8)
}

pub const GRID_HEADER_H: f32 = 30.0;

/// Alto del texto debajo de la miniatura de la cuadrícula, aire entre tarjetas y entre filas.
pub const CARD_TEXT_H: f32 = 42.0;
pub const GAP: f32 = 16.0;
pub const ROW_GAP: f32 = 10.0;
pub const GRID_MIN_CARD_W: f32 = 160.0;

/// Lista: alto de la fila y medida de la miniatura (168×94, centrada a lo alto) y aire entre filas.
pub const LIST_ROW_H: f32 = 108.0;
pub const LIST_THUMB_W: f32 = 168.0;
pub const LIST_THUMB_H: f32 = 94.0;
pub const LIST_GAP: f32 = 8.0;

/// Bento: con 720 px o más, bloque de 4 columnas (grande 2×2 y cuatro chicos); debajo de 720, grande a
/// todo el ancho y chicos en 2 columnas; debajo de 360, una sola columna.
pub const BENTO_WIDE_MIN: f32 = 720.0;
pub const BENTO_TWO_MIN: f32 = 360.0;
pub const BENTO_GAP: f32 = 12.0;
pub const BENTO_BLOCK_GAP: f32 = 20.0;
pub const BENTO_DAY_GAP: f32 = 16.0;
/// Alto máximo del bloque Bento en modo de 4 columnas (en pantallas anchas no crece más).
pub const BENTO_MAX_BLOCK_H: f32 = 320.0;

/// Medida de las casillas de un bloque Bento: ancho y alto de la casilla chica según el ancho disponible.
fn bento_small(width: f32) -> (f32, f32) {
    if width >= BENTO_WIDE_MIN {
        let w = ((width - 3.0 * BENTO_GAP) / 4.0).floor().max(1.0);
        let max_small_h = ((BENTO_MAX_BLOCK_H - BENTO_GAP) / 2.0).floor().max(1.0);
        (w, (w * 9.0 / 16.0).round().clamp(1.0, max_small_h))
    } else if width >= BENTO_TWO_MIN {
        let w = ((width - BENTO_GAP) / 2.0).floor().max(1.0);
        (w, (w * 9.0 / 16.0).round().max(1.0))
    } else {
        (width, (width * 9.0 / 16.0).round().max(1.0))
    }
}

/// Alto que ocupa un bloque Bento de `count` clips (1 a 5) a este ancho.
fn bento_block_height(count: usize, width: f32) -> f32 {
    let (_, small_h) = bento_small(width);
    if width >= BENTO_WIDE_MIN {
        2.0 * small_h + BENTO_GAP
    } else if width >= BENTO_TWO_MIN {
        let big_h = (width * 9.0 / 16.0).round().clamp(1.0, BENTO_MAX_BLOCK_H);
        if count <= 1 {
            big_h
        } else {
            let rows = (count - 1).div_ceil(2) as f32;
            big_h + BENTO_GAP + rows * small_h + (rows - 1.0) * BENTO_GAP
        }
    } else {
        count as f32 * small_h + count.saturating_sub(1) as f32 * BENTO_GAP
    }
}

/// Ubica un bloque Bento (el primero es el grande y el resto, chicos) en `rects`, desde la altura `y`.
/// `big_right` alterna el lado del grande en modo de 4 columnas; en los angostos el grande va arriba.
fn place_bento_block(rects: &mut [egui::Rect], width: f32, y: f32, big_right: bool) {
    use eframe::egui::{Pos2, Rect, Vec2};
    let (small_w, small_h) = bento_small(width);
    if width >= BENTO_WIDE_MIN {
        let big_w = 2.0 * small_w + BENTO_GAP;
        let big_h = 2.0 * small_h + BENTO_GAP;
        let big_x = if big_right { width - big_w } else { 0.0 };
        rects[0] = Rect::from_min_size(Pos2::new(big_x, y), Vec2::new(big_w, big_h));
        let free_x = if big_right { 0.0 } else { big_w + BENTO_GAP };
        for (k, r) in rects.iter_mut().enumerate().skip(1) {
            let j = k - 1;
            let x = free_x + (j % 2) as f32 * (small_w + BENTO_GAP);
            let yy = y + (j / 2) as f32 * (small_h + BENTO_GAP);
            *r = Rect::from_min_size(Pos2::new(x, yy), Vec2::new(small_w, small_h));
        }
    } else if width >= BENTO_TWO_MIN {
        let big_h = (width * 9.0 / 16.0).round().clamp(1.0, BENTO_MAX_BLOCK_H);
        rects[0] = Rect::from_min_size(Pos2::new(0.0, y), Vec2::new(width, big_h));
        let top = y + big_h + BENTO_GAP;
        for (k, r) in rects.iter_mut().enumerate().skip(1) {
            let j = k - 1;
            let x = (j % 2) as f32 * (small_w + BENTO_GAP);
            let yy = top + (j / 2) as f32 * (small_h + BENTO_GAP);
            *r = Rect::from_min_size(Pos2::new(x, yy), Vec2::new(small_w, small_h));
        }
    } else {
        for (k, r) in rects.iter_mut().enumerate() {
            let yy = y + k as f32 * (small_h + BENTO_GAP);
            *r = Rect::from_min_size(Pos2::new(0.0, yy), Vec2::new(width, small_h));
        }
    }
}

fn layout_bento(cells: &[GridCell], width: f32) -> (Vec<egui::Rect>, f32) {
    use eframe::egui::{Pos2, Rect, Vec2};
    let mut rects = vec![Rect::NOTHING; cells.len()];
    let mut y = 0.0_f32;
    let mut i = 0usize;
    let mut anything = false;
    let mut blocks_in_day = 0usize;
    while i < cells.len() {
        if let GridCell::DayHeader(_) = &cells[i] {
            if anything {
                y += BENTO_DAY_GAP;
            }
            rects[i] = Rect::from_min_size(Pos2::new(0.0, y), Vec2::new(width, GRID_HEADER_H));
            y += GRID_HEADER_H + BENTO_GAP;
            anything = true;
            blocks_in_day = 0;
            i += 1;
            continue;
        }
        // Todas las celdas de este día (hasta el próximo encabezado), en bloques de 5.
        let start = i;
        while i < cells.len() && !matches!(cells[i], GridCell::DayHeader(_)) {
            i += 1;
        }
        let day = &mut rects[start..i];
        let mut b = 0usize;
        while b < day.len() {
            let count = (day.len() - b).min(5);
            if blocks_in_day > 0 {
                y += BENTO_BLOCK_GAP;
            }
            place_bento_block(&mut day[b..b + count], width, y, blocks_in_day % 2 == 1);
            y += bento_block_height(count, width);
            blocks_in_day += 1;
            anything = true;
            b += count;
        }
    }
    (rects, y)
}

/// Layout puro de las tres vistas de Mis clips: un rect por celda (en el orden de `cells`) y el alto
/// total del contenido desplazable, para conservar selección, recuadro, arrastre y virtualización.
pub fn layout_cells(cells: &[GridCell], view: LibView, width: f32) -> (Vec<egui::Rect>, f32) {
    use eframe::egui::{Pos2, Rect, Vec2};
    let width = width.max(1.0);
    match view {
        LibView::Grid => {
            let columns = grid_columns(width, GRID_MIN_CARD_W, GAP);
            let col_w = ((width - GAP * (columns - 1) as f32) / columns as f32).floor().max(1.0);
            let card_h = (col_w * 9.0 / 16.0).round() + CARD_TEXT_H;
            layout_grid(cells, columns, col_w, card_h, GAP, ROW_GAP)
        }
        LibView::List => {
            let mut rects = Vec::with_capacity(cells.len());
            let mut y = 0.0_f32;
            let mut after_header = false;
            let mut any_row = false;
            for cell in cells {
                if let GridCell::DayHeader(_) = cell {
                    if any_row || after_header {
                        y += LIST_GAP;
                    }
                    rects.push(Rect::from_min_size(Pos2::new(0.0, y), Vec2::new(width, GRID_HEADER_H)));
                    y += GRID_HEADER_H;
                    after_header = true;
                } else {
                    if after_header {
                        y += LIST_GAP;
                        after_header = false;
                    }
                    if any_row {
                        y += LIST_GAP;
                    }
                    rects.push(Rect::from_min_size(Pos2::new(0.0, y), Vec2::new(width, LIST_ROW_H)));
                    y += LIST_ROW_H;
                    any_row = true;
                }
            }
            (rects, y)
        }
        LibView::Bento => layout_bento(cells, width),
    }
}

/// Posición de cada celda en coordenadas del contenido desplazable.
pub fn layout_grid(cells: &[GridCell], columns: usize, col_w: f32, card_h: f32, gap_x: f32, gap_y: f32) -> (Vec<egui::Rect>, f32) {
    use eframe::egui::{Pos2, Rect, Vec2};
    let columns = columns.max(1);
    let full_w = columns as f32 * col_w + (columns - 1) as f32 * gap_x;
    let mut rects = Vec::with_capacity(cells.len());
    let mut col = 0usize;
    let mut y = 0.0f32;
    for cell in cells {
        match cell {
            GridCell::DayHeader(_) => {
                if col > 0 {
                    y += card_h + gap_y;
                    col = 0;
                }
                rects.push(Rect::from_min_size(Pos2::new(0.0, y), Vec2::new(full_w, GRID_HEADER_H)));
                y += GRID_HEADER_H + gap_y;
            }
            GridCell::Folder(_) | GridCell::Asset(_) => {
                let x = col as f32 * (col_w + gap_x);
                rects.push(Rect::from_min_size(Pos2::new(x, y), Vec2::new(col_w, card_h)));
                col += 1;
                if col >= columns {
                    col = 0;
                    y += card_h + gap_y;
                }
            }
        }
    }
    let total = if col > 0 { y + card_h } else { y };
    (rects, total)
}

/// Índices de `cells` que son `Asset`, en orden visible (selección con Shift / recuadro).
pub fn visible_asset_slots(cells: &[GridCell]) -> Vec<usize> {
    cells.iter().enumerate().filter_map(|(i, c)| matches!(c, GridCell::Asset(_)).then_some(i)).collect()
}

/// Hora local corta (p. ej. en tarjetas chicas de «Hoy»).
pub fn fmt_local_hm(utc: SystemTime, offset_secs: i32) -> String {
    let secs = utc.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_secs() as i64 + i64::from(offset_secs);
    let sod = secs.rem_euclid(86_400);
    format!("{:02}:{:02}", sod / 3600, (sod / 60) % 60)
}

/// Rango Shift + clic entre `anchor` y el slot `to`, sin salirse de `asset_slots` (ancla por ruta).
pub fn shift_select_paths(
    asset_slots: &[usize],
    cells: &[GridCell],
    assets: &[Asset],
    anchor: &std::path::Path,
    to: usize,
) -> Option<Vec<PathBuf>> {
    let from = asset_slots.iter().position(|&si| {
        matches!(cells.get(si), Some(GridCell::Asset(ai)) if assets[*ai].path == anchor)
    })?;
    if to >= asset_slots.len() {
        return None;
    }
    let (lo, hi) = (from.min(to), from.max(to));
    let mut v = Vec::new();
    for &si in &asset_slots[lo..=hi] {
        if let GridCell::Asset(ai) = &cells[si] {
            v.push(assets[*ai].path.clone());
        }
    }
    Some(v)
}

/// Repite `op` un rato si falla: el editor (o el que lee las miniaturas) puede tener el archivo abierto un
/// instante más.
fn retry<T>(mut op: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    let mut left = 20;
    loop {
        match op() {
            Err(_) if left > 0 => {
                left -= 1;
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            r => return r,
        }
    }
}

/// Acompaña un favorito cuando su archivo cambia de ruta (`from` -> `to`). Devuelve si cambió algo.
pub fn rekey_favorites(favorites: &mut HashSet<PathBuf>, from: &Path, to: &Path) -> bool {
    if from == to {
        return false;
    }
    if favorites.remove(from) {
        favorites.insert(to.to_path_buf());
        true
    } else {
        false
    }
}

/// Manda un archivo o una carpeta a la Papelera de reciclaje. Si ese disco no tiene Papelera, Windows avisa
/// antes de borrar para siempre.
pub fn recycle(p: &Path) -> std::io::Result<()> {
    use windows::Win32::UI::Shell::*;
    let from: Vec<u16> = p.as_os_str().encode_wide().chain([0, 0]).collect();
    retry(|| {
        let mut op = SHFILEOPSTRUCTW {
            wFunc: FO_DELETE,
            pFrom: windows::core::PCWSTR(from.as_ptr()),
            fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI | FOF_WANTNUKEWARNING).0 as u16,
            ..Default::default()
        };
        let r = unsafe { SHFileOperationW(&mut op) };
        if r == 0 && !op.fAnyOperationsAborted.as_bool() && !p.exists() {
            Ok(())
        } else {
            Err(std::io::Error::other(trf!(
                "no se pudo mandar a la Papelera ({r})",
                "couldn't send it to the Recycle Bin ({r})",
                "não foi possível mandar para a Lixeira ({r})"
            )))
        }
    })
}

/// Los nombres libres para el video `p` en la carpeta `dir`: el suyo y, si ya hay uno que se llama igual,
/// con " (2)", " (3)"...
fn free_names(p: &Path, dir: &Path) -> impl Iterator<Item = PathBuf> {
    let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = p.extension().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let dir = dir.to_path_buf();
    (1..).map(move |n| dir.join(if n == 1 { format!("{stem}.{ext}") } else { format!("{stem} ({n}).{ext}") })).filter(|to| !to.exists())
}

/// Le cambia el nombre al video `from` (pasa a `to`, ya validado y libre) y su `.cam.mp4` lo sigue con el
/// mismo nombre (si el principal queda `Y.mp4`, la cámara queda `Y.cam.mp4`): el par se reconoce por el
/// stem, así que nunca queda un `Y.cam (2).mp4` que la biblioteca no entendería. Si el nombre de cámara
/// de `to` ya está ocupado, el principal pasa a la variante libre siguiente (`Y (2).mp4`) para no pisar el
/// de otro par, y devuelve dónde quedó; None si no se pudo (o `from` no es un archivo, como al llamarlo
/// para una carpeta).
pub fn rename_cam_pair(from: &Path, to: &Path) -> Option<PathBuf> {
    if !from.is_file() || to.exists() {
        return None;
    }
    let cam = cam_pair(from);
    let dir = to.parent().unwrap_or(to).to_path_buf();
    // El nombre final del principal: `to`, a menos que su cámara esté ocupada y convenga otra variante.
    let main_to = if cam.exists() {
        free_names(to, &dir).find(|c| !cam_pair(c).exists()).unwrap_or_else(|| to.to_path_buf())
    } else {
        to.to_path_buf()
    };
    let cache = crate::clipcache::cache_file(from);
    if retry(|| std::fs::rename(from, &main_to)).is_err() {
        return None;
    }
    let _ = std::fs::rename(&cache, crate::clipcache::cache_file(&main_to));
    if cam.exists() {
        let cam_to = cam_pair(&main_to);
        // Clave de la caché antes del rename: después, la ruta canónica ya no es la misma.
        let cam_cache = crate::clipcache::cache_file(&cam);
        if std::fs::rename(&cam, &cam_to).is_err() {
            // Sin la cámara junto al nuevo nombre el par queda roto: el principal vuelve a su lugar (con su
            // caché) y no se cambia nada.
            let _ = std::fs::rename(&main_to, from);
            let _ = std::fs::rename(crate::clipcache::cache_file(&main_to), &cache);
            crate::log::log(&format!("biblioteca: no se pudo mover la cámara de {} junto a su nuevo nombre", from.display()));
            return None;
        }
        let _ = std::fs::rename(cam_cache, crate::clipcache::cache_file(&cam_to));
    }
    Some(main_to)
}

/// Mueve un video a la carpeta `dir` (si ahí hay uno que se llama igual, le agrega un número). Su caché se
/// va con él y su `.cam.mp4` lo acompaña (ver `rename_cam_pair`). Devuelve dónde quedó el principal y, si
/// se movió, dónde quedó su cámara.
pub fn move_into(p: &Path, dir: &Path) -> std::io::Result<(PathBuf, Option<PathBuf>)> {
    let cam = cam_pair(p);
    let has_cam = cam.exists();
    // Si la cámara acompaña, el principal toma un nombre cuya cámara esté libre: el destino del `.cam`
    // sale del nombre final del principal (principal "Y.mp4" -> cámara "Y.cam.mp4"), nunca de su nombre
    // original, para que el par quede junto y reconocible aunque haya colisión y se renombre.
    let to = if has_cam {
        free_names(p, dir).find(|c| !cam_pair(c).exists()).unwrap_or_else(|| free_names(p, dir).next().unwrap_or_default())
    } else {
        free_names(p, dir).next().unwrap_or_default()
    };
    let cache = crate::clipcache::cache_file(p);
    retry(|| std::fs::rename(p, &to))?;
    let _ = std::fs::rename(cache, crate::clipcache::cache_file(&to));
    // La cámara de la segunda pantalla acompaña al principal (con nombre nuevo que no pise nada). La clave
    // de su caché se saca antes de moverla: después del rename la ruta canónica ya no es la misma.
    let mut cam_to = None;
    if has_cam {
        let dest = cam_pair(&to);
        let cam_cache = crate::clipcache::cache_file(&cam);
        if retry(|| std::fs::rename(&cam, &dest)).is_ok() {
            let _ = std::fs::rename(cam_cache, crate::clipcache::cache_file(&dest));
            cam_to = Some(dest);
        }
    }
    Ok((to, cam_to))
}

/// Copia un video a la carpeta `dir` (como `move_into`, el original no se toca) y avisa a `progress` (de 0 a 1)
/// mientras tanto: un clip largo pesa varios GB. Es la copia de `std::fs::copy` (`CopyFileExW`, que mantiene la
/// fecha del archivo, así su caché sigue valiendo) con su aviso de progreso. Se copia con un nombre que la
/// biblioteca no muestra y recién al final toma el suyo, sin pisar uno que haya aparecido mientras tanto.
pub fn copy_into(p: &Path, dir: &Path, mut progress: impl FnMut(f32)) -> std::io::Result<PathBuf> {
    use windows::core::HSTRING;
    use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS, HANDLE};
    use windows::Win32::Storage::FileSystem::*;
    // De Win32_System_WindowsProgramming (no hace falta sumar todo ese módulo por dos números).
    const COPY_FILE_FAIL_IF_EXISTS: u32 = 1;
    const PROGRESS_CONTINUE: u32 = 0;

    unsafe extern "system" fn report(total: i64, done: i64, _: i64, _: i64, _: u32, _: LPPROGRESS_ROUTINE_CALLBACK_REASON, _: HANDLE, _: HANDLE, data: *const std::ffi::c_void) -> u32 {
        let progress = &mut *(data as *mut &mut dyn FnMut(f32));
        progress(if total > 0 { done as f32 / total as f32 } else { 0.0 });
        PROGRESS_CONTINUE
    }

    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = dir.join(format!("{stem}.{}-{n}.clippy-tmp", std::process::id()));
    let mut cb: &mut dyn FnMut(f32) = &mut progress;
    let data = &mut cb as *mut &mut dyn FnMut(f32) as *const std::ffi::c_void;
    if let Err(e) = unsafe { CopyFileExW(&HSTRING::from(p.as_os_str()), &HSTRING::from(tmp.as_os_str()), Some(report), Some(data), None, COPY_FILE_FAIL_IF_EXISTS) } {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    for to in free_names(p, dir) {
        // Sin MOVEFILE_REPLACE_EXISTING: si otro tomó ese nombre recién, se prueba el siguiente.
        match unsafe { MoveFileExW(&HSTRING::from(tmp.as_os_str()), &HSTRING::from(to.as_os_str()), MOVE_FILE_FLAGS(0)) } {
            Ok(()) => {
                let _ = std::fs::copy(crate::clipcache::cache_file(p), crate::clipcache::cache_file(&to));
                // Si el original tiene su .cam.mp4 al lado, la copia lo lleva también (y su caché), con el
                // nombre del destino. Si ese nombre ya está ocupado, no se pisa: el original conserva el suyo.
                let cam = cam_pair(p);
                if cam.exists() {
                    let cam_to = cam_pair(&to);
                    if !cam_to.exists() {
                        let _ = std::fs::copy(&cam, &cam_to);
                        let _ = std::fs::copy(crate::clipcache::cache_file(&cam), crate::clipcache::cache_file(&cam_to));
                    } else {
                        crate::log::log(&format!("biblioteca: la copia de {} quedó sin su cámara: {} ya existía", to.display(), cam_to.display()));
                    }
                }
                return Ok(to);
            }
            Err(e) if e.code() == ERROR_ALREADY_EXISTS.to_hresult() || e.code() == ERROR_FILE_EXISTS.to_hresult() => continue,
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                return Err(e.into());
            }
        }
    }
    unreachable!("free_names no termina")
}

/// Le cambia el nombre a una carpeta (`from` -> `to`); las cachés de sus videos se van con ellos, las de
/// las cámaras `.cam.mp4` también (no salen en `videos_in` pero acompañan a su principal). Devuelve dónde
/// quedó cada video (cámaras incluidas, para que la línea de tiempo actualice sus piezas).
pub fn rename_folder(from: &Path, to: &Path) -> std::io::Result<Vec<(PathBuf, PathBuf)>> {
    let videos: Vec<(PathBuf, PathBuf)> = std::fs::read_dir(from)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| is_video(p) && !p.to_string_lossy().contains("clippy-tmp"))
        .map(|p| (p.clone(), crate::clipcache::cache_file(&p)))
        .collect();
    retry(|| std::fs::rename(from, to))?;
    Ok(videos
        .into_iter()
        .map(|(p, cache)| {
            let new = to.join(p.file_name().unwrap_or_default());
            let _ = std::fs::rename(cache, crate::clipcache::cache_file(&new));
            (p, new)
        })
        .collect())
}

/// Un nombre de carpeta que Windows acepta: sin caracteres prohibidos, puntos o espacios al final ni nombres
/// reservados.
pub fn folder_name_ok(name: &str) -> bool {
    let n = name.trim();
    !n.is_empty() && !n.ends_with('.') && !n.chars().any(|c| BAD_NAME.contains(c) || c.is_control()) && !reserved(n)
}

/// `name` como nombre de archivo o carpeta que Windows acepta: los caracteres prohibidos pasan a "_", se sacan
/// los espacios y puntos de los bordes, se corta en `NAME_MAX` caracteres y a los nombres reservados ("CON",
/// "NUL.mp4") se les suma "_" antes del primer punto. Puede quedar vacío.
pub fn clean_name(name: &str) -> String {
    let s: String = name.chars().map(|c| if BAD_NAME.contains(c) || c.is_control() { '_' } else { c }).collect();
    let edge = |c: char| c == '.' || c.is_whitespace();
    let mut s: String = s.trim_matches(edge).chars().take(NAME_MAX).collect();
    s.truncate(s.trim_end_matches(edge).len());
    if reserved(&s) {
        // Antes de la extensión: "NUL_.mp4" ya no es reservado, "NUL.mp4_" sí.
        s.insert(s.find('.').unwrap_or(s.len()), '_');
    }
    s
}

/// Windows reserva estos nombres para dispositivos, con o sin extensión: "CON", "nul.mp4", "COM1".
fn reserved(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    let numbered = |prefix: &str| stem.strip_prefix(prefix).is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit());
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL") || numbered("COM") || numbered("LPT")
}

/// Largo máximo de un nombre: deja lugar a la carpeta de clips, " (2).mp4" y los 260 caracteres de una ruta.
const NAME_MAX: usize = 80;

/// Caracteres que Windows no deja usar en un nombre de archivo o carpeta.
const BAD_NAME: &str = "<>:\"/\\|?*";

/// Nombre (sin extensión) del próximo clip de `game` en `dir`: el juego y un número que sigue al más alto que ya
/// hay ahí, "VALORANT 4" después de "VALORANT 3". Sin juego, "ClipEz 4".
pub fn next_stem(dir: &Path, game: Option<&str>) -> String {
    let who = game.map(clean_name).filter(|g| !g.is_empty()).unwrap_or_else(|| NO_GAME.into());
    let prefix = format!("{} ", who.to_lowercase());
    let last = videos_in(dir)
        .filter_map(|p| {
            let stem = p.file_stem()?.to_string_lossy().to_lowercase();
            stem.strip_prefix(&prefix)?.parse::<u32>().ok()
        })
        .max()
        .unwrap_or(0);
    format!("{who} {}", last + 1)
}

/// Los clips sin juego se llaman "ClipEz N". Los de antes del cambio de nombre siguen como "Clippy N".
const NO_GAME: &str = "ClipEz";

fn nameless(who: &str) -> bool {
    who == NO_GAME || who == "Clippy"
}

/// Título de un clip a partir de su nombre: "VALORANT_2026-11-15_23-38-30" -> "VALORANT · 15/11 · 23:38:30"
/// (en inglés, "VALORANT · 11/15 · 23:38:30"). El juego no se repite si el clip está en la carpeta con su
/// nombre, ni sale en los clips sin juego ("Clippy_..."). Otros nombres quedan como están, como "VALORANT 4".
pub fn pretty_name(p: &Path) -> String {
    let stem = p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let parts: Vec<&str> = stem.split('_').collect();
    let digits = |x: &str, groups: usize| {
        let g: Vec<&str> = x.split('-').collect();
        g.len() == groups && g.iter().all(|d| !d.is_empty() && d.chars().all(|c| c.is_ascii_digit()))
    };
    // La fecha y la hora van juntas ("2026-11-15", "23-38-30"); lo de antes es el juego y lo de después, el número.
    let Some(at) = (1..parts.len().saturating_sub(1)).rev().find(|&i| digits(parts[i], 3) && digits(parts[i + 1], 3)) else {
        return stem;
    };
    let (date, time): (Vec<&str>, Vec<&str>) = (parts[at].split('-').collect(), parts[at + 1].split('-').collect());
    // Día y mes en el orden de cada idioma (en inglés, mes/día).
    let (a, b) = tr!((date[2], date[1]), (date[1], date[2]), (date[2], date[1]));
    let mut title = format!("{a}/{b} · {}:{}:{}", time[0], time[1], time[2]);
    let who = parts[..at].join(" ");
    let folder = p.parent().and_then(|d| d.file_name()).map(|d| d.to_string_lossy().replace('_', " "));
    if !nameless(&who) && folder.as_deref() != Some(who.as_str()) {
        title = format!("{who} · {title}");
    }
    let extra = &parts[at + 2..];
    if !extra.is_empty() {
        title = format!("{title} ({})", extra.join(" "));
    }
    title
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_sort_group_and_grid_layout() {
        let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(1_704_067_200); // 2024-01-01 UTC
        let t1 = t0 + Duration::from_secs(3_600);
        let assets = vec![
            Asset { path: PathBuf::from("a.mp4"), title: "Alpha clip".into(), size: 1, modified: t1, imported: false, game: None, kind: ClipKind::Clip, export_only: false },
            Asset { path: PathBuf::from("b.mp4"), title: "Beta".into(), size: 1, modified: t0, imported: false, game: None, kind: ClipKind::Clip, export_only: false },
        ];
        let mut idx = filter_indices(&assets, "alp");
        assert_eq!(idx, vec![0]);
        sort_indices(&assets, &mut idx, LibSort::TitleAsc);
        assert_eq!(idx, vec![0]);
        let all = filter_indices(&assets, "");
        let groups = group_by_local_day(&assets, &all, 0);
        assert_eq!(groups.len(), 1);
        let cells = catalog_grid_cells(&groups);
        assert!(matches!(cells.first(), Some(GridCell::DayHeader(_))));
        let cols = grid_columns(500.0, 140.0, 16.0);
        assert!(cols >= 2);
        let cells = panel_grid_cells(1, 2);
        let (rects, h) = layout_grid(&cells, 2, 100.0, 80.0, 16.0, 10.0);
        assert_eq!(rects.len(), 3);
        assert!(h > 80.0);
        let slots = visible_asset_slots(&cells);
        assert_eq!(slots, vec![1, 2]);
        assert!(!listable_clip(Path::new("C:/clips"), Path::new("C:/clips/Exportados/x.mp4")));
        assert!(!listable_clip(Path::new("C:/clips"), Path::new("C:/clips/x.cam.mp4")));
        let assets = vec![
            Asset { path: PathBuf::from("a.mp4"), title: "a".into(), size: 1, modified: t0, imported: false, game: None, kind: ClipKind::Clip, export_only: false },
            Asset { path: PathBuf::from("i.mp4"), title: "i".into(), size: 1, modified: t0, imported: true, game: None, kind: ClipKind::Imported, export_only: false },
        ];
        let all = vec![0, 1];
        let mut tl = HashSet::new();
        tl.insert(PathBuf::from("a.mp4"));
        let none = Facets::default();
        assert_eq!(filter_section(&assets, all.clone(), &LibFilter::Imported, &none, &tl, &HashSet::new()), vec![1]);
        assert_eq!(filter_section(&assets, all.clone(), &LibFilter::Edited, &none, &tl, &HashSet::new()), vec![0]);
        let mut fav = HashSet::new();
        fav.insert(PathBuf::from("i.mp4"));
        assert_eq!(filter_section(&assets, all.clone(), &LibFilter::Imported, &Facets { favorites: true, ..Facets::default() }, &tl, &fav), vec![1]);
        assert_eq!(filter_section(&assets, all.clone(), &LibFilter::Clips, &Facets { favorites: true, ..Facets::default() }, &tl, &fav), vec![] as Vec<usize>);
        assert_eq!(build_catalog_cells(&assets, &[0, 1], LibSort::TitleAsc).len(), 2);
        assert!(matches!(build_catalog_cells(&assets, &[0, 1], LibSort::ModifiedDesc).first(), Some(GridCell::DayHeader(_))));
    }

    #[test]
    fn calendar_month_lengths_leap_years_and_week_start() {
        assert!(is_leap_year(2024));
        assert!(is_leap_year(2000));
        assert!(!is_leap_year(1900));
        assert!(!is_leap_year(2026));
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2026, 2), 28);
        assert_eq!(days_in_month(1900, 2), 28);
        assert_eq!(days_in_month(2026, 4), 30);
        assert_eq!(days_in_month(2026, 12), 31);
        // 2026-01-01 es jueves: lunes = 0 → 3. 2024-01-01, lunes; 2023-01-01, domingo.
        assert_eq!(weekday_mon0((2026, 1, 1)), 3);
        assert_eq!(weekday_mon0((2024, 1, 1)), 0);
        assert_eq!(weekday_mon0((2023, 1, 1)), 6);
        // La grilla arranca el lunes: enero de 2026 deja 3 huecos antes del día 1.
        let cells = month_cells(2026, 1);
        assert_eq!(cells.len(), 42);
        assert_eq!(&cells[..5], &[None, None, None, Some(1), Some(2)]);
        assert_eq!(cells[33], Some(31));
        assert!(cells[34..].iter().all(|c| c.is_none()));
        // Febrero de 2024 (bisiesto): 29 días y empieza jueves (3 huecos).
        let feb = month_cells(2024, 2);
        assert_eq!(&feb[..4], &[None, None, None, Some(1)]);
        assert_eq!(feb[31], Some(29));
        assert!(feb[32..].iter().all(|c| c.is_none()));
    }

    #[test]
    fn calendar_shifts_months_across_years() {
        assert_eq!(shift_month(2026, 12, 1), (2027, 1));
        assert_eq!(shift_month(2026, 1, -1), (2025, 12));
        assert_eq!(shift_month(2026, 6, -18), (2024, 12));
        assert_eq!(shift_month(2026, 1, 0), (2026, 1));
    }

    #[test]
    fn days_with_clips_and_day_headers_count_weight_by_local_day() {
        // 2026-01-01 02:00 UTC: con UTC+0 es día 1; con UTC-3 todavía es el 31/12.
        let t = SystemTime::UNIX_EPOCH + Duration::from_secs(1_767_232_800);
        assert_eq!(local_day(t, 0), (2026, 1, 1));
        assert_eq!(local_day(t, -3 * 3600), (2025, 12, 31));
        let assets = vec![
            asset_at("C:/c/a.mp4", "A", t, false, None, ClipKind::Clip),
            asset_at("C:/c/b.mp4", "B", t + Duration::from_secs(1800), false, None, ClipKind::Clip),
            asset_at("C:/c/c.mp4", "C", t + Duration::from_secs(2 * 86_400), false, None, ClipKind::Clip),
        ];
        let days = days_with_clips(&assets, &[0, 1, 2], -3 * 3600);
        assert!(days.contains(&(2025, 12, 31)));
        assert!(days.contains(&(2026, 1, 2)));
        assert_eq!(days.len(), 2);
        let groups = group_by_local_day(&assets, &[0, 1, 2], -3 * 3600);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].0.day, (2025, 12, 31));
        assert_eq!(groups[0].0.count, 2);
        assert_eq!(groups[0].0.bytes, 2);
        assert_eq!(groups[1].0.day, (2026, 1, 2));
        // El encabezado completo nombra el día y dice cuántos clips y cuánto pesan.
        let h = DayHeader { day: (2026, 1, 2), count: 2, bytes: 1_100_000_000 };
        let full = format!("{} · {}", day_heading(h.day, (2026, 1, 3), (2026, 1, 2)), day_meta(&h));
        assert!(full.contains("2 clips"), "{full}");
        assert!(full.contains("1,10 GB"), "{full}");
        assert!(full.starts_with("Ayer"), "{full}");
        let today = DayHeader { day: (2026, 1, 3), count: 1, bytes: 2_000_000 };
        let today_s = format!("{} · {}", day_heading(today.day, (2026, 1, 3), (2026, 1, 2)), day_meta(&today));
        assert!(today_s.starts_with("Hoy · 1 clip"), "{today_s}");
    }

    fn asset_at(path: &str, title: &str, modified: SystemTime, imported: bool, game: Option<&str>, kind: ClipKind) -> Asset {
        Asset {
            path: PathBuf::from(path),
            title: title.into(),
            size: 1,
            modified,
            imported,
            game: game.map(str::to_owned),
            kind,
            export_only: false,
        }
    }

    #[test]
    fn filter_combines_kind_game_favorites_and_accent_insensitive_search() {
        let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let assets = vec![
            asset_at("C:/c/VALORANT 1.mp4", "VALORANT · 15/11 · 23:38:30", t0, false, Some("VALORANT"), ClipKind::Clip),
            asset_at("C:/c/Fortnite 1.mp4", "Fortnite · 15/11 · 23:38:30", t0, false, Some("Fortnite"), ClipKind::Clip),
            asset_at("C:/ext/Cámara Ñandú.mp4", "Cámara Ñandú", t0, true, Some("VALORANT"), ClipKind::Imported),
            asset_at("C:/c/ClipEz_edit_1.mp4", "ClipEz_edit_1", t0, false, None, ClipKind::Exported),
            asset_at("C:/c/ClipEz 1.mp4", "ClipEz 1", t0, false, None, ClipKind::Clip),
        ];
        let all = (0..assets.len()).collect::<Vec<_>>();
        let mut tl = HashSet::from([PathBuf::from("C:/c/VALORANT 1.mp4")]);
        let mut fav = HashSet::from([PathBuf::from("C:/c/VALORANT 1.mp4"), PathBuf::from("C:/ext/Cámara Ñandú.mp4")]);
        // Búsqueda sin mayúsculas ni tildes.
        assert_eq!(filter_indices(&assets, "camara nandu"), vec![2]);
        assert_eq!(filter_indices(&assets, "CAMARA"), vec![2]);
        assert_eq!(filter_indices(&assets, "valorant"), vec![0]);
        // Tipo: clips, importados, exportados y en edición.
        let none = Facets::default();
        assert_eq!(filter_section(&assets, all.clone(), &LibFilter::Clips, &none, &tl, &fav), vec![0, 1, 4]);
        assert_eq!(filter_section(&assets, all.clone(), &LibFilter::Imported, &none, &tl, &fav), vec![2]);
        assert_eq!(filter_section(&assets, all.clone(), &LibFilter::Exported, &none, &tl, &fav), vec![3]);
        assert_eq!(filter_section(&assets, all.clone(), &LibFilter::Edited, &none, &tl, &fav), vec![0]);
        // Juego (clave en minúsculas): solo VALORANT; sin juego, los que no tienen.
        let val = Facets { game: GameSel::Game("valorant".into()), ..Facets::default() };
        assert_eq!(filter_section(&assets, all.clone(), &LibFilter::All, &val, &tl, &fav), vec![0, 2]);
        let nogue = Facets { game: GameSel::NoGame, ..Facets::default() };
        assert_eq!(filter_section(&assets, all.clone(), &LibFilter::All, &nogue, &tl, &fav), vec![3, 4]);
        // Combinado: juego + favoritos + texto + tipo.
        let combo = Facets { game: GameSel::Game("valorant".into()), favorites: true, ..Facets::default() };
        assert_eq!(filter_section(&assets, filter_indices(&assets, "camara"), &LibFilter::Imported, &combo, &tl, &fav), vec![2]);
        let combo_clip = Facets { game: GameSel::Game("valorant".into()), favorites: true, ..Facets::default() };
        assert_eq!(filter_section(&assets, filter_indices(&assets, "valorant"), &LibFilter::Clips, &combo_clip, &tl, &fav), vec![0]);
        // Carpeta y día.
        let folder = Facets { folder: Some(PathBuf::from("C:/c")), ..Facets::default() };
        assert_eq!(filter_section(&assets, all.clone(), &LibFilter::All, &folder, &tl, &fav), vec![0, 1, 3, 4]);
        let off = local_offset_secs();
        let day = local_day(t0, off);
        let day_f = Facets { day: Some(day), ..Facets::default() };
        assert_eq!(filter_section(&assets, all.clone(), &LibFilter::All, &day_f, &tl, &fav).len(), 5);
        let other_day = local_day(t0 + Duration::from_secs(86_400), off);
        let other_f = Facets { day: Some(other_day), ..Facets::default() };
        assert!(filter_section(&assets, all.clone(), &LibFilter::All, &other_f, &tl, &fav).is_empty());
        // Un favorito no está activo por defecto; y el filtro no se pierde al combinarse con la línea de tiempo.
        tl.clear();
        assert_eq!(filter_section(&assets, all.clone(), &LibFilter::Edited, &none, &tl, &fav), vec![] as Vec<usize>);
        fav.clear();
        assert_eq!(filter_section(&assets, all.clone(), &LibFilter::Imported, &Facets { favorites: true, ..Facets::default() }, &tl, &fav), vec![] as Vec<usize>);
    }

    #[test]
    fn favorites_follow_a_moved_or_renamed_clip() {
        let root = std::env::temp_dir().join(format!("clippy-fav-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let old_dir = root.join("Vieja");
        let new_dir = root.join("Nueva");
        std::fs::create_dir_all(&old_dir).unwrap();
        let old_clip = old_dir.join("clip.mp4");
        std::fs::write(&old_clip, b"x").unwrap();
        let mut fav = HashSet::from([old_clip.clone()]);
        // Renombrar la carpeta: cada video cambia de ruta y el favorito lo acompaña.
        let moved = rename_folder(&old_dir, &new_dir).unwrap();
        assert_eq!(moved.len(), 1);
        for (from, to) in &moved {
            rekey_favorites(&mut fav, from, to);
        }
        let new_clip = new_dir.join("clip.mp4");
        assert!(fav.contains(&new_clip));
        assert!(!fav.contains(&old_clip));
        // Mover un archivo individual a otra carpeta.
        let other = root.join("Otra");
        std::fs::create_dir_all(&other).unwrap();
        let (to, _) = move_into(&new_clip, &other).unwrap();
        assert!(rekey_favorites(&mut fav, &new_clip, &to));
        assert!(fav.contains(&to));
        assert!(!fav.contains(&new_clip));
        // Mover algo que no es favorito no cambia nada.
        assert!(!rekey_favorites(&mut fav, Path::new("C:/nada.mp4"), Path::new("C:/otro.mp4")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn scan_detects_games_by_folder_and_prefix_and_excludes_clipez() {
        let root = std::env::temp_dir().join(format!("clippy-games-{}", std::process::id()));
        let ext = std::env::temp_dir().join(format!("clippy-games-ext-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&ext);
        for d in ["VALORANT", "Fortnite", "Común", "ClipEz"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        std::fs::create_dir_all(&ext).unwrap();
        let write = |p: PathBuf| std::fs::write(p, b"x").unwrap();
        write(root.join("VALORANT/VALORANT 1.mp4"));
        write(root.join("Fortnite/Fortnite_2026-11-15_23-38-30.mp4"));
        write(root.join("Común/inner.mp4"));
        write(root.join("Común/VALORANT 7.mp4"));
        write(root.join("ClipEz/ClipEz 1.mp4"));
        write(root.join("ClipEz 2.mp4"));
        write(root.join("Fortnite 4.mp4"));
        write(root.join("ClipEz_edit_2026-01-01_00-00-00.mp4"));
        let imported_clip = ext.join("VALORANT_2026-11-15_23-38-30.mp4");
        write(imported_clip.clone());
        let (folders, _panel, catalog) = scan_library(&root, None, std::slice::from_ref(&imported_clip));
        // Las carpetas comunes siguen como carpetas (también las de juego, que reciben arrastres).
        let names: Vec<&str> = folders.iter().map(|f| f.name.as_str()).collect();
        assert!(names.contains(&"VALORANT") && names.contains(&"Fortnite") && names.contains(&"Común") && names.contains(&"ClipEz"));
        let by_name = |name: &str| catalog.iter().find(|a| a.path.file_name().and_then(|s| s.to_str()) == Some(name)).unwrap();
        assert_eq!(by_name("VALORANT 1.mp4").game.as_deref(), Some("VALORANT"));
        assert_eq!(by_name("VALORANT 1.mp4").kind, ClipKind::Clip);
        assert_eq!(by_name("Fortnite_2026-11-15_23-38-30.mp4").game.as_deref(), Some("Fortnite"));
        assert_eq!(by_name("inner.mp4").game, None);
        assert_eq!(by_name("VALORANT 7.mp4").game.as_deref(), Some("VALORANT"));
        // ClipEz nunca es juego, ni como carpeta ni por prefijo.
        assert_eq!(by_name("ClipEz 1.mp4").game, None);
        assert_eq!(by_name("ClipEz 2.mp4").game, None);
        assert_eq!(by_name("Fortnite 4.mp4").game.as_deref(), Some("Fortnite"));
        // Exportado por prefijo; importado manda sobre exportado.
        assert_eq!(by_name("ClipEz_edit_2026-01-01_00-00-00.mp4").kind, ClipKind::Exported);
        let imp = by_name("VALORANT_2026-11-15_23-38-30.mp4");
        assert_eq!(imp.kind, ClipKind::Imported);
        assert_eq!(imp.game.as_deref(), Some("VALORANT"));
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&ext);
    }

    #[test]
    fn shift_select_paths_uses_anchor_path_not_stale_index() {
        let assets = vec![
            Asset { path: PathBuf::from("a.mp4"), title: "a".into(), size: 1, modified: SystemTime::UNIX_EPOCH, imported: false, game: None, kind: ClipKind::Clip, export_only: false },
            Asset { path: PathBuf::from("b.mp4"), title: "b".into(), size: 1, modified: SystemTime::UNIX_EPOCH, imported: false, game: None, kind: ClipKind::Clip, export_only: false },
            Asset { path: PathBuf::from("c.mp4"), title: "c".into(), size: 1, modified: SystemTime::UNIX_EPOCH, imported: false, game: None, kind: ClipKind::Clip, export_only: false },
        ];
        let cells = vec![
            GridCell::Asset(0),
            GridCell::DayHeader(DayHeader { day: (2026, 1, 1), count: 1, bytes: 1 }),
            GridCell::Asset(1),
            GridCell::Asset(2),
        ];
        let slots = visible_asset_slots(&cells);
        assert_eq!(slots, vec![0, 2, 3]);
        let paths = shift_select_paths(&slots, &cells, &assets, Path::new("b.mp4"), 2).unwrap();
        assert_eq!(paths, vec![PathBuf::from("b.mp4"), PathBuf::from("c.mp4")]);
        assert!(shift_select_paths(&slots, &cells, &assets, Path::new("missing.mp4"), 2).is_none());
        assert!(shift_select_paths(&slots, &cells, &assets, Path::new("b.mp4"), 99).is_none());
    }

    #[test]
    fn scan_exports_strict_prefix_when_root_or_outside() {
        let root = std::env::temp_dir().join(format!("clippy-s6-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("random.mp4"), b"x").unwrap();
        std::fs::write(root.join("Clippy_edit_1.mp4"), b"x").unwrap();
        std::fs::write(root.join("Clippy_discord_2.mp4"), b"x").unwrap();
        std::fs::write(root.join("ClipEz_edit_3.mp4"), b"x").unwrap();
        std::fs::write(root.join("ClipEz_discord_4.mp4"), b"x").unwrap();
        assert!(export_scan_strict_filter(&root, &root));
        let listed = scan_exports(&root, &root);
        let names: Vec<_> = listed.iter().filter_map(|a| a.path.file_name().and_then(|s| s.to_str())).collect();
        assert_eq!(names.len(), 4);
        assert!(names.contains(&"Clippy_edit_1.mp4"));
        assert!(names.contains(&"Clippy_discord_2.mp4"));
        assert!(names.contains(&"ClipEz_edit_3.mp4"));
        assert!(names.contains(&"ClipEz_discord_4.mp4"));

        let sub = root.join("Exportados");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("other.mp4"), b"x").unwrap();
        std::fs::write(sub.join("clip.mp4"), b"x").unwrap();
        assert!(!export_scan_strict_filter(&sub, &root));
        let sub_listed = scan_exports(&sub, &root);
        let sub_names: Vec<_> = sub_listed.iter().filter_map(|a| a.path.file_name().and_then(|s| s.to_str())).collect();
        assert_eq!(sub_names.len(), 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn scan_all_skips_exports_and_one_level() {
        let root = std::env::temp_dir().join(format!("clippy-s3-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("root.mp4"), b"x").unwrap();
        std::fs::create_dir_all(root.join("Game")).unwrap();
        std::fs::write(root.join("Game/inner.mp4"), b"x").unwrap();
        std::fs::create_dir_all(root.join("Game/Deep")).unwrap();
        std::fs::write(root.join("Game/Deep/hidden.mp4"), b"x").unwrap();
        std::fs::create_dir_all(root.join("Exportados")).unwrap();
        std::fs::write(root.join("Exportados/out.mp4"), b"x").unwrap();
        let imported = vec![PathBuf::from("C:/ext/im.mp4")];
        let (folders, panel, catalog) = scan_library(&root, None, &imported);
        let names: Vec<_> = catalog.iter().filter_map(|a| a.path.file_name().and_then(|s| s.to_str())).collect();
        assert!(names.contains(&"root.mp4"));
        assert!(names.contains(&"inner.mp4"));
        assert!(!names.contains(&"hidden.mp4"));
        assert!(!names.contains(&"out.mp4"));
        assert!(!names.iter().any(|n| *n == "im.mp4"));
        // Lo que se ve en la raíz: sus videos con los importados (el importado que no existe, no).
        let panel_names: Vec<_> = panel.iter().filter_map(|a| a.path.file_name().and_then(|s| s.to_str())).collect();
        assert!(panel_names.contains(&"root.mp4"));
        assert!(!panel_names.contains(&"inner.mp4"));
        assert_eq!(folders.iter().find(|f| f.name == "Game").map(|f| f.count), Some(1));
        assert!(!folders.iter().any(|f| f.name.eq_ignore_ascii_case("Exportados")));
        // Vista adentro de una subcarpeta: solo sus videos, con las carpetas y el catálogo completos.
        let (sub_folders, sub_panel, sub_catalog) = scan_library(&root, Some(root.join("Game").as_path()), &imported);
        let sub_names: Vec<_> = sub_panel.iter().filter_map(|a| a.path.file_name().and_then(|s| s.to_str())).collect();
        assert_eq!(sub_names, vec!["inner.mp4"]);
        assert_eq!(sub_folders.len(), folders.len());
        assert!(sub_catalog.iter().any(|a| a.path.file_name().is_some_and(|n| n == "inner.mp4")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn exports_subfolder_go_to_catalog_only_as_export_only() {
        let root = std::env::temp_dir().join(format!("clippy-exports-cat-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Exportados")).unwrap();
        std::fs::write(root.join("clip.mp4"), b"x").unwrap();
        std::fs::write(root.join("Exportados/Clippy_edit_1.mp4"), b"x").unwrap();
        std::fs::write(root.join("Exportados/clip.mp4"), b"x").unwrap();
        let exported = root.join("Exportados");
        let (folders, _panel, mut catalog) = scan_library(&root, None, &[]);
        assert!(!folders.iter().any(|f| f.name.eq_ignore_ascii_case("Exportados")));
        assert!(!catalog.iter().any(|a| a.path.starts_with(&exported)));
        // Lo que da `scan_exports` entra al catálogo marcado export_only; Salida lo sigue listando igual.
        let outbox = scan_exports(&exported, &root);
        assert_eq!(outbox.len(), 2);
        add_exports_to_catalog(&mut catalog, &exported, &root);
        let from_exports: Vec<_> = catalog.iter().filter(|a| a.path.starts_with(&exported)).collect();
        assert_eq!(from_exports.len(), 2);
        assert!(from_exports.iter().all(|a| a.export_only && a.kind == ClipKind::Exported));
        assert_eq!(scan_exports(&exported, &root).len(), 2);
        let none = HashSet::new();
        let all: Vec<_> = catalog.iter().filter(|a| LibFilter::All.matches(a, &none)).collect();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].path, root.join("clip.mp4"));
        let exported_hits = catalog.iter().filter(|a| LibFilter::Exported.matches(a, &none)).count();
        assert_eq!(exported_hits, 2);
        assert_eq!(catalog.iter().filter(|a| LibFilter::Clips.matches(a, &none)).count(), 1);
        assert_eq!(catalog.iter().filter(|a| LibFilter::Imported.matches(a, &none)).count(), 0);
        assert_eq!(catalog.iter().filter(|a| LibFilter::Edited.matches(a, &none)).count(), 0);
        // Volver a sumarlos no duplica.
        add_exports_to_catalog(&mut catalog, &exported, &root);
        assert_eq!(catalog.iter().filter(|a| a.path.starts_with(&exported)).count(), 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn game_detection_prefers_known_prefix_and_keeps_moved_folders_and_copy_suffix() {
        let root = std::env::temp_dir().join(format!("clippy-games2-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["Fortnite", "VALORANT", "Común", "Apex"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        let write = |rel: &str| std::fs::write(root.join(rel), b"x").unwrap();
        // Fortnite tiene un clip de VALORANT: el prefijo conocido manda sobre la carpeta.
        write("Fortnite/VALORANT 7.mp4");
        // VALORANT solo tiene una copia con sufijo " (2)": sigue siendo carpeta de juego.
        write("VALORANT/VALORANT 1 (2).mp4");
        // Fortnite (su clip se movió a Común) y Apex (carpeta sin clips, su clip movido) siguen siendo juegos.
        write("Común/Fortnite 4.mp4");
        write("Común/Apex 2.mp4");
        write("Común/Fortnite_2026-11-15_23-38-30 (2).mp4");
        write("Común/inner.mp4");
        let (folders, _panel, catalog) = scan_library(&root, None, &[]);
        let find = |name: &str| catalog.iter().find(|a| a.path.file_name().and_then(|s| s.to_str()) == Some(name)).unwrap();
        assert_eq!(find("VALORANT 7.mp4").game.as_deref(), Some("VALORANT"));
        assert_eq!(find("VALORANT 1 (2).mp4").game.as_deref(), Some("VALORANT"));
        assert_eq!(find("Fortnite 4.mp4").game.as_deref(), Some("Fortnite"));
        assert_eq!(find("Apex 2.mp4").game.as_deref(), Some("Apex"));
        assert_eq!(find("Fortnite_2026-11-15_23-38-30 (2).mp4").game.as_deref(), Some("Fortnite"));
        assert_eq!(find("inner.mp4").game, None);
        let is_game = |name: &str| folders.iter().find(|f| f.name == name).unwrap().is_game;
        assert!(is_game("Fortnite"));
        assert!(is_game("VALORANT"));
        assert!(is_game("Apex"));
        assert!(!is_game("Común"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn playback_io_guard_counts_nested_and_releases() {
        let base = PLAYBACK_IO.load(Ordering::Acquire);
        {
            let _a = PlaybackIo::begin();
            assert_eq!(PLAYBACK_IO.load(Ordering::Acquire), base + 1);
            let b = PlaybackIo::begin();
            assert_eq!(PLAYBACK_IO.load(Ordering::Acquire), base + 2);
            drop(b);
            assert_eq!(PLAYBACK_IO.load(Ordering::Acquire), base + 1);
        }
        assert_eq!(PLAYBACK_IO.load(Ordering::Acquire), base);
    }

    #[test]
    fn playback_active_signal_expires_on_its_own() {
        // Sin marca: inactiva.
        assert!(!playback_tick_active(0, 10_000));
        // Marca tomada en t = 1000 ms (guardada como 1001).
        let tick = 1_001;
        assert!(playback_tick_active(tick, 1_000));
        assert!(playback_tick_active(tick, 1_499));
        assert!(!playback_tick_active(tick, 1_500));
        assert!(!playback_tick_active(tick, 60_000));

        // Con el reloj real y sin limpiar: vence sola pasados los 500 ms.
        touch_playback_active();
        assert!(playback_active());
        std::thread::sleep(Duration::from_millis(600));
        assert!(!playback_active());
        let start = Instant::now();
        wait_while_playing();
        assert!(start.elapsed() < Duration::from_millis(200));

        // Limpiar la apaga enseguida.
        touch_playback_active();
        assert!(playback_active());
        clear_playback_active();
        assert!(!playback_active());
    }

    #[test]
    fn decode_error_mentions_hevc_extension_only_for_hevc() {
        let mut pr = Probe { subtype: windows::Win32::Media::MediaFoundation::MFVideoFormat_HEVC, ..Probe::default() };
        assert!(decode_error(&pr).contains("HEVC"));
        pr.subtype = windows::Win32::Media::MediaFoundation::MFVideoFormat_H264;
        assert!(!decode_error(&pr).contains("HEVC"));
    }

    #[test]
    fn playback_wait_ends_when_idle_or_after_max_wait() {
        let max = Duration::from_secs(5);
        assert!(playback_wait_over(0, Duration::ZERO, max));
        assert!(!playback_wait_over(1, Duration::from_secs(1), max));
        assert!(playback_wait_over(1, max, max));
        let start = std::time::Instant::now();
        wait_for_playback_io(Duration::from_millis(0));
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    fn inert_loader() -> Loader {
        Loader { info: Infos::default(), covers: Queue::default(), covers_big: Queue::default(), strips: Queue::default() }
    }

    #[test]
    fn want_wave_does_not_request_strip_and_want_strip_does() {
        let loader = inert_loader();
        let a = PathBuf::from("a.mp4");
        let b = PathBuf::from("b.mp4");

        loader.want_wave(&a);
        {
            let info = loader.info.lock().unwrap();
            assert!(info[&a].wave_requested);
            assert!(!info[&a].strip_requested);
        }
        assert_eq!(loader.strips.0.lock().unwrap().len(), 1);
        // Segundo pedido del mismo clip: no vuelve a encolar nada.
        loader.want_wave(&a);
        assert_eq!(loader.strips.0.lock().unwrap().len(), 1);

        loader.want_strip(&b);
        {
            let info = loader.info.lock().unwrap();
            assert!(info[&b].strip_requested);
            assert!(!info[&b].wave_requested);
        }
        assert_eq!(loader.strips.0.lock().unwrap().len(), 2);
        // La tira ya está pedida: un want_wave del mismo clip no encola nada (el job de tira carga
        // los metadatos/onda de paso; duplicar la fila puede rearmar la tira y descartar avance).
        loader.want_wave(&b);
        assert_eq!(loader.strips.0.lock().unwrap().len(), 2);

        // Orden inverso: tira primero, onda después, tampoco duplica.
        let c = PathBuf::from("c.mp4");
        loader.want_strip(&c);
        loader.want_wave(&c);
        assert_eq!(loader.strips.0.lock().unwrap().len(), 3);
    }

    #[test]
    fn want_cover_reset_keeps_both_requests_and_requeues_once() {
        let loader = inert_loader();
        let p = PathBuf::from("clip.mp4");
        loader.want_wave(&p);
        loader.want_strip(&p);
        assert_eq!(loader.strips.0.lock().unwrap().len(), 2);

        // El archivo cambió: se resetea la Info, pero los dos pedidos siguen en pie y se reencolan una
        // sola vez (el worker de tiras carga metadatos siempre, y la tira sólo si se pidió).
        loader.want_cover(&p, (200, SystemTime::UNIX_EPOCH));
        {
            let info = loader.info.lock().unwrap();
            assert!(info[&p].strip_requested);
            assert!(info[&p].wave_requested);
            assert!(info[&p].cover_requested);
        }
        assert_eq!(loader.strips.0.lock().unwrap().len(), 3);
        assert_eq!(loader.covers.0.lock().unwrap().len(), 1);

        // Con la tira ya re-pedida por el reset, un want_wave del mismo clip no agrega nada a la fila.
        loader.want_wave(&p);
        assert_eq!(loader.strips.0.lock().unwrap().len(), 3);

        // Igual para un clip de sólo onda: el reset reencola el pedido (una vez) y el want_wave
        // siguiente ya no agrega nada.
        let q = PathBuf::from("solo_onda.mp4");
        loader.want_wave(&q);
        assert_eq!(loader.strips.0.lock().unwrap().len(), 4);
        loader.want_cover(&q, (300, SystemTime::UNIX_EPOCH));
        assert_eq!(loader.strips.0.lock().unwrap().len(), 5);
        loader.want_wave(&q);
        assert_eq!(loader.strips.0.lock().unwrap().len(), 5);
    }

    #[test]
    fn prune_covers_removes_offscreen_resets_flag_and_keeps_strip_and_wave() {
        let loader = inert_loader();
        let stamp = (100, SystemTime::UNIX_EPOCH);
        let paths: Vec<PathBuf> = (0..5).map(|i| PathBuf::from(format!("clip_{i}.mp4"))).collect();
        for p in &paths {
            loader.want_cover(p, stamp);
        }
        // Simular tira y onda activas en el clip 0 (abierto en línea de tiempo).
        loader.want_strip(&paths[0]);
        let open_wave: Wave = [(10, 5), (20, 10)].into_iter().collect();
        loader.info.lock().unwrap().get_mut(&paths[0]).unwrap().wave = Some(open_wave.clone());

        assert_eq!(loader.covers.0.lock().unwrap().len(), 5);
        let visible: HashSet<&Path> = [paths[3].as_path(), paths[4].as_path()].into_iter().collect();
        let pruned = loader.prune_covers(&visible);
        assert_eq!(pruned, 3);
        assert_eq!(loader.covers.0.lock().unwrap().len(), 2);

        {
            let info = loader.info.lock().unwrap();
            for i in 0..3 {
                assert!(!info[&paths[i]].cover_requested, "clip {i} debe resetear cover_requested");
            }
            for i in 3..5 {
                assert!(info[&paths[i]].cover_requested, "clip {i} visible sigue pedido");
            }
            // Tira y onda del clip abierto intactas.
            assert!(info[&paths[0]].strip_requested);
            assert_eq!(info[&paths[0]].wave, Some(open_wave));
        }
        assert_eq!(loader.strips.0.lock().unwrap().len(), 1);

        // Al volver a ver clip 0, se vuelve a encolar y no queda colgado.
        loader.want_cover(&paths[0], stamp);
        assert_eq!(loader.covers.0.lock().unwrap().len(), 3);
        assert!(loader.info.lock().unwrap()[&paths[0]].cover_requested);
    }

    #[test]
    fn prune_covers_does_not_retry_failed_cover() {
        let loader = inert_loader();
        let stamp = (100, SystemTime::UNIX_EPOCH);
        let bad = PathBuf::from("bad.mp4");
        loader.want_cover(&bad, stamp);
        loader.info.lock().unwrap().get_mut(&bad).unwrap().error = Some("decode failed".into());

        let empty: HashSet<&Path> = HashSet::new();
        let pruned = loader.prune_covers(&empty);
        assert_eq!(pruned, 1);
        assert!(loader.info.lock().unwrap()[&bad].cover_requested);

        loader.want_cover(&bad, stamp);
        assert_eq!(loader.covers.0.lock().unwrap().len(), 0);
    }

    #[test]
    fn wave_partials_never_save_to_cache_and_complete_saves_once() {
        let info = Infos::default();
        let p = PathBuf::from("sample.mp4");
        let p1: Wave = [(10, 5)].into_iter().collect();
        let p2: Wave = [(10, 5), (40, 20)].into_iter().collect();
        let full: Wave = [(10, 5), (40, 20), (80, 40)].into_iter().collect();
        let mut repaints = 0usize;
        let mut saved: Vec<Wave> = Vec::new();

        let ok = run_wave(
            &p,
            &info,
            |on_partial| {
                on_partial(p1.clone());
                assert_eq!(info.lock().unwrap()[&p].wave, Some(p1.clone()));
                on_partial(p2.clone());
                assert_eq!(info.lock().unwrap()[&p].wave, Some(p2.clone()));
                Ok(full.clone())
            },
            || repaints += 1,
            |_, w| saved.push(w.clone()),
        );
        assert!(ok);
        assert_eq!(repaints, 3);
        assert_eq!(saved, vec![full.clone()]);
        assert_eq!(info.lock().unwrap()[&p].wave, Some(full));
    }

    #[test]
    fn wave_error_never_saves_to_cache_and_sets_empty_wave() {
        let info = Infos::default();
        let p = PathBuf::from("broken.mp4");
        let p1: Wave = [(15, 8)].into_iter().collect();
        let mut saved = 0usize;
        let mut repaints = 0usize;

        let ok = run_wave(
            &p,
            &info,
            |on_partial| {
                on_partial(p1.clone());
                assert_eq!(info.lock().unwrap()[&p].wave, Some(p1.clone()));
                Err(anyhow::anyhow!("io error"))
            },
            || repaints += 1,
            |_, _| saved += 1,
        );
        assert!(!ok);
        assert_eq!(saved, 0);
        assert_eq!(repaints, 2);
        assert_eq!(info.lock().unwrap()[&p].wave, Some(Wave::default()));
    }

    #[test]
    fn second_wave_job_keeps_finished_wave_without_decoding_or_saving() {
        let info = Infos::default();
        let p = PathBuf::from("done.mp4");
        let full: Wave = [(10, 5), (40, 20), (80, 40)].into_iter().collect();
        info.lock().unwrap().entry(p.clone()).or_default().wave = Some(full.clone());
        let mut decoded = 0usize;
        let mut saved = 0usize;
        let mut repaints = 0usize;

        let ok = run_wave(
            &p,
            &info,
            |on_partial| {
                decoded += 1;
                on_partial([(1, 1)].into_iter().collect());
                Ok([(1, 1)].into_iter().collect())
            },
            || repaints += 1,
            |_, _| saved += 1,
        );
        assert!(ok);
        assert_eq!(decoded, 0);
        assert_eq!(saved, 0);
        assert_eq!(repaints, 0);
        assert_eq!(info.lock().unwrap()[&p].wave, Some(full));
        assert!(wave_ready(&p, &info));
    }

    /// Celdas de catálogo con `n` clips: repartidos en dos días (con encabezados) si `days`.
    fn layout_test_cells(n: usize, days: bool) -> Vec<GridCell> {
        if !days {
            return (0..n).map(GridCell::Asset).collect();
        }
        let mut cells = vec![GridCell::DayHeader(DayHeader { day: (2026, 1, 1), count: 1, bytes: 1 })];
        let split = n.div_ceil(2);
        cells.extend((0..split).map(GridCell::Asset));
        if split < n {
            cells.push(GridCell::DayHeader(DayHeader { day: (2026, 1, 2), count: 1, bytes: 1 }));
            cells.extend((split..n).map(GridCell::Asset));
        }
        cells
    }

    #[test]
    fn layout_cells_never_overlaps_or_leaves_the_width() {
        let widths = [300.0_f32, 600.0, 900.0, 1400.0];
        for &width in &widths {
            for n in 1..=12 {
                for days in [false, true] {
                    let cells = layout_test_cells(n, days);
                    for view in LibView::CHOICES {
                        let (rects, total) = layout_cells(&cells, view, width);
                        assert_eq!(rects.len(), cells.len(), "{view:?} {width} {n} {days}");
                        assert!(total > 0.0, "{view:?} {width} {n} {days}");
                        for (i, r) in rects.iter().enumerate() {
                            assert!(r.is_finite(), "{view:?} {width} {n} {days} #{i}");
                            assert!(r.width() > 0.0 && r.height() > 0.0, "{view:?} {width} {n} {days} #{i}");
                            assert!(r.left() >= -0.01 && r.top() >= -0.01, "{view:?} {width} {n} {days} #{i}: {r:?}");
                            assert!(r.right() <= width + 0.01, "{view:?} {width} {n} {days} #{i}: {r:?} de {width}");
                            assert!(r.bottom() <= total + 0.01, "{view:?} {width} {n} {days} #{i}: {r:?} de {total}");
                        }
                        for i in 0..rects.len() {
                            for j in i + 1..rects.len() {
                                assert!(!rects[i].intersects(rects[j]), "{view:?} {width} {n} {days}: {i} {j} {:?} {:?}", rects[i], rects[j]);
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn layout_list_rows_and_bento_blocks_follow_the_rules() {
        // Lista: fila de 108 px; con encabezado de día arriba del primero.
        let cells = vec![GridCell::Asset(0), GridCell::Asset(1)];
        let (rows, total) = layout_cells(&cells, LibView::List, 800.0);
        assert_eq!(rows[0].height(), LIST_ROW_H);
        assert_eq!(rows[0].width(), 800.0);
        assert!(rows[1].top() >= rows[0].bottom() + LIST_GAP - 1.0);
        assert_eq!(total, LIST_ROW_H * 2.0 + LIST_GAP);
        assert_eq!((LIST_ROW_H, LIST_THUMB_W, LIST_THUMB_H), (108.0, 168.0, 94.0));
        let (with_header, _) = layout_cells(&layout_test_cells(2, true), LibView::List, 800.0);
        assert_eq!(with_header[0].height(), GRID_HEADER_H);
        assert_eq!(with_header[1].top(), GRID_HEADER_H + LIST_GAP);

        // Bento ancho: bloque de 5 = grande 2×2 (a la izquierda) y cuatro chicos; el siguiente alterna lado.
        let cells10: Vec<GridCell> = (0..10).map(GridCell::Asset).collect();
        let (r, _) = layout_cells(&cells10, LibView::Bento, 900.0);
        let col_w = ((900.0 - 3.0 * BENTO_GAP) / 4.0).floor();
        let small_h = (col_w * 9.0 / 16.0).round();
        let big_w = 2.0 * col_w + BENTO_GAP;
        let big_h = 2.0 * small_h + BENTO_GAP;
        assert_eq!((r[0].width(), r[0].height(), r[0].left()), (big_w, big_h, 0.0));
        for k in 1..5 {
            assert_eq!(r[k].size(), egui::vec2(col_w, small_h));
            assert_eq!(r[k].left(), big_w + BENTO_GAP + ((k - 1) % 2) as f32 * (col_w + BENTO_GAP));
        }
        assert_eq!((r[5].width(), r[5].height(), r[5].right()), (big_w, big_h, 900.0));
        for k in 6..10 {
            assert_eq!(r[k].size(), egui::vec2(col_w, small_h));
            assert!(r[k].right() <= 900.0 - big_w - BENTO_GAP + 0.01);
        }
        // Bloque incompleto (1 a 4): el grande y los que haya.
        for n in 1..=4 {
            let cells: Vec<GridCell> = (0..n).map(GridCell::Asset).collect();
            let (r, _) = layout_cells(&cells, LibView::Bento, 900.0);
            assert_eq!((r[0].width(), r[0].height(), r[0].left()), (big_w, big_h, 0.0));
            for &rect in r.iter().skip(1) {
                assert_eq!(rect.size(), egui::vec2(col_w, small_h));
            }
        }

        // Menos de 720: grande a todo el ancho y chicos en 2 columnas.
        let cells3: Vec<GridCell> = (0..3).map(GridCell::Asset).collect();
        let (r, _) = layout_cells(&cells3, LibView::Bento, 600.0);
        assert_eq!(r[0].width(), 600.0);
        let sw = ((600.0 - BENTO_GAP) / 2.0).floor();
        assert_eq!(r[1].size(), egui::vec2(sw, (sw * 9.0 / 16.0).round()));
        assert_eq!(r[2].left(), sw + BENTO_GAP);
        assert_eq!(r[1].top(), r[2].top());
        assert!(r[1].top() >= r[0].bottom() + BENTO_GAP - 0.01);

        // Menos de 360: una columna (todo a lo ancho).
        let (r, _) = layout_cells(&cells3, LibView::Bento, 300.0);
        for (i, rect) in r.iter().enumerate() {
            assert_eq!(rect.left(), 0.0);
            assert_eq!(rect.width(), 300.0);
            if i > 0 {
                assert!(rect.top() >= r[i - 1].bottom() + BENTO_GAP - 0.01);
            }
        }
    }
}
