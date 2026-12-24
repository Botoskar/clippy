//! Biblioteca de videos: lista los clips de la carpeta (y de sus subcarpetas) + los importados, los mueve y los
//! manda a la Papelera, y en segundo plano calcula duración, miniatura de portada, tira de miniaturas y forma de
//! onda para la línea de tiempo.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;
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
}

pub struct Asset {
    pub path: PathBuf,
    pub title: String,
    pub size: u64,
    pub modified: SystemTime,
    pub imported: bool,
}

#[derive(Default)]
pub struct Info {
    pub probe: Option<Probe>,
    pub error: Option<String>,
    pub cover: Option<egui::TextureHandle>,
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
    strip_requested: bool,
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

/// Hilos que sacan portadas a la vez: con una biblioteca grande, cuatro las hacen en la mitad de tiempo que uno.
const COVER_THREADS: usize = 4;

/// Cada cosa en su fila, para que ninguna espere a otra: portadas (varios hilos), tiras (un hilo que atiende
/// primero lo que se ve de cualquier clip) y formas de onda (un hilo: decodificar audio es pesado).
pub struct Loader {
    pub info: Infos,
    covers: Queue,
    strips: Queue,
}

impl Loader {
    pub fn new(ctx: egui::Context) -> Self {
        let info = Infos::default();
        std::thread::spawn(crate::clipcache::prune);
        let (covers, strips, waves) = (Queue::default(), Queue::default(), Queue::default());
        for _ in 0..COVER_THREADS {
            let (info, queue, ctx) = (info.clone(), covers.clone(), ctx.clone());
            std::thread::spawn(move || worker(info, queue, ctx, cover));
        }
        {
            let (info, queue, ctx) = (info.clone(), waves.clone(), ctx.clone());
            std::thread::spawn(move || worker(info, queue, ctx, wave));
        }
        {
            let (info, queue, ctx) = (info.clone(), strips.clone(), ctx.clone());
            std::thread::spawn(move || strip_worker(info, queue, waves, ctx));
        }
        Self { info, covers, strips }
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
        if e.stamp != Some(stamp) {
            strip = e.strip_requested;
            *e = Info { stamp: Some(stamp), ..Info::default() };
        }
        let cover = !e.cover_requested;
        e.cover_requested = true;
        e.strip_requested |= strip;
        drop(info);
        if strip {
            Self::push(&self.strips, path);
        }
        if cover {
            Self::push(&self.covers, path);
        }
    }

    /// Pide la tira de miniaturas y la forma de onda (prioridad: está en la línea de tiempo).
    pub fn want_strip(&self, path: &Path) {
        let mut info = self.info.lock().unwrap();
        let e = info.entry(path.to_path_buf()).or_default();
        if !e.strip_requested {
            e.strip_requested = true;
            drop(info);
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
pub(super) fn cover_image(p: &Path, pr: &Probe) -> Option<egui::ColorImage> {
    let (w, h) = fit(pr, 256);
    let mut v = Video::open_cpu(p, w, h).ok()?;
    v.key_frame_before((pr.duration / 2).min(10_000_000)).ok().flatten()
}

/// Forma de onda de un clip que no la tiene en la caché (los importados): decodifica todo el audio.
fn wave(p: &Path, info: &Infos, ctx: &egui::Context) {
    let kf = info.lock().unwrap().get(p).and_then(|e| e.keyframes.clone());
    yield_to_playback();
    let kf = kf.unwrap_or_else(|| media::keyframes(p).unwrap_or_default());
    yield_to_playback();
    let wave = media::waveform(p).unwrap_or_default();
    crate::clipcache::save(p, &wave, &kf);
    info.lock().unwrap().entry(p.to_path_buf()).or_default().wave = Some(wave);
    ctx.request_repaint();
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

/// Arma la tira de un clip: el plan de miniaturas (con los fotogramas clave de la caché o del índice del
/// archivo, que salen enseguida) y, si la forma de onda no está en la caché, la pide a su fila.
fn start_strip(p: &Path, info: &Infos, waves: &Queue, ctx: &egui::Context) -> Option<Strip> {
    let pr = ensure_probe(p, info)?;
    let (wave, kf, cam_src) = match crate::clipcache::load(p) {
        Some((w, k, c)) => (Some(w), k, c),
        None => (None, media::keyframes(p).unwrap_or_default(), None),
    };
    let plan = strip_plan(pr.duration, &kf);
    {
        let mut i = info.lock().unwrap();
        let e = i.entry(p.to_path_buf()).or_default();
        e.keyframes = Some(kf);
        e.cam_src = cam_src;
        e.thumbs = plan.clone();
        match wave {
            Some(w) => e.wave = Some(w),
            None => Loader::push(waves, p),
        }
    }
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
        // La fila tiene lo más reciente adelante: se agregan de la más vieja a la más nueva, cada una primera.
        for p in new.into_iter().rev() {
            strips.retain(|s| s.path != p);
            if let Some(s) = start_strip(&p, &info, &waves, &ctx) {
                strips.insert(0, s);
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

pub fn load_imported() -> Vec<PathBuf> {
    std::fs::read_to_string(library_file())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_imported(v: &[PathBuf]) {
    let _ = std::fs::create_dir_all(app_dir());
    let _ = std::fs::write(library_file(), serde_json::to_string_pretty(v).unwrap_or_default());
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

/// Videos de `dir` que se muestran (el archivo temporal de una exportación en curso y las cámaras `.cam.mp4`
/// de las segundas pantallas, que acompañan a su clip, no).
fn videos_in(dir: &Path) -> impl Iterator<Item = PathBuf> {
    std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| is_video(p) && !is_cam(p) && !p.to_string_lossy().contains("clippy-tmp"))
}

/// Las carpetas de adentro de la de los clips (`root`) y los videos que se ven: en la de los clips (`dir` None), los
/// suyos y los importados; dentro de una carpeta, los de ella. Los más nuevos primero.
pub fn scan(root: &Path, dir: Option<&Path>, imported: &[PathBuf]) -> (Vec<Folder>, Vec<Asset>) {
    let mut v: Vec<Asset> = Vec::new();
    let mut seen = HashSet::new();
    let mut add = |p: PathBuf, imported: bool| {
        if !seen.insert(p.clone()) {
            return;
        }
        if let Ok(m) = std::fs::metadata(&p) {
            v.push(Asset {
                title: pretty_name(&p),
                size: m.len(),
                modified: m.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                path: p,
                imported,
            });
        }
    };
    for p in videos_in(dir.unwrap_or(root)) {
        add(p, false);
    }
    if dir.is_none() {
        for p in imported {
            add(p.clone(), true);
        }
    }
    let rd = std::fs::read_dir(root).into_iter().flatten().flatten();
    let mut folders: Vec<Folder> = rd
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| Folder { name: e.file_name().to_string_lossy().into_owned(), count: videos_in(&e.path()).count(), path: e.path() })
        .collect();
    folders.sort_by_key(|f| f.name.to_lowercase());
    v.sort_by_key(|a| std::cmp::Reverse(a.modified));
    (folders, v)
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
/// hay ahí, "VALORANT 4" después de "VALORANT 3". Sin juego, "Clippy 4".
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

/// Los clips sin juego se llaman "Clippy N".
const NO_GAME: &str = "Clippy";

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
    if who != NO_GAME && folder.as_deref() != Some(who.as_str()) {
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
}
