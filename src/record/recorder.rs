//! Hilo de grabación: captura -> NV12 -> encoder -> buffer en RAM. Guarda clips a pedido.
//! Se despierta exactamente `fps` veces por segundo con un temporizador de alta resolución (y cada 2 ms mientras haya
//! cuadros esperando al encoder). El video se guarda en GOPs con la memoria compactada; el audio se va comprimiendo a
//! AAC en una pista aparte (y si algo falla, PCM mezclado al vuelo).

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::Result;
use windows::Win32::Foundation::{FILETIME, HANDLE};
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::System::Memory::{HeapOptimizeResources, HeapSetInformation};
use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, GetProcessTimes, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
};

use super::aac::AAC_FRAME;
use super::audio::{self, Audio, AudioBuf, Source};
use super::capture::{Aim, Capture, DeviceLost};
use super::clock::{now_100ns, Timer};
use super::convert::Converter;
use super::encoder::{Bytes, Device, Encoder, Packet};
use super::track::{self, Input, Track};
use super::{game, mux, screen};
use crate::config::{CaptureMode, Config};
use crate::editor::library::{clean_name, next_stem};
use crate::i18n::{tr, trf};
use crate::log::log;
use crate::mf::{frames_at, time_of, Mf};
use crate::ui_kit::sound;

pub enum Cmd {
    /// Guardar un clip; lleva cuándo se pidió (para anotar cuánto tardó en llegar).
    Save(Instant),
    /// Cambios que no necesitan reiniciar el video (duración, audio, sonido, carpeta).
    Update(Config),
    Stop,
}

/// La bandeja solo usa algunos datos; los modos de prueba (`devtools`) los imprimen todos.
#[cfg_attr(not(feature = "devtools"), allow(dead_code))]
pub enum Event {
    /// Empezó a grabar, codificando con esto.
    Started(Device),
    Saved(std::path::PathBuf),
    /// Clip extendido con reach-back: `replaced == true` si reemplazó el primero, `false` si se guardó aparte
    /// porque el primero estaba abierto.
    Extended { path: std::path::PathBuf, replaced: bool },
    SaveFailed(String),
    Error(String),
    /// Cambió el juego detectado (nombre del ejecutable sin ".exe").
    Game(Option<String>),
    /// El juego está adelante y Windows no le pasa sus imágenes a Clippy: los clips solo tienen el escritorio. Lleva
    /// el motivo, o None cuando se ve de nuevo o cambia el juego.
    GameHidden(Option<String>),
}

pub type Notify = Arc<dyn Fn(Event) + Send + Sync>;

pub struct Recorder {
    tx: mpsc::Sender<Cmd>,
    handle: Option<JoinHandle<()>>,
}

impl Recorder {
    pub fn start(cfg: Config, notify: Notify) -> Self {
        // Lo que se usó para guardar el clip (las muestras y la cola del Sink Writer, el MP4 a medio escribir) ya se
        // soltó cuando el hilo que guarda avisa que terminó.
        let notify: Notify = Arc::new(move |ev| {
            if matches!(ev, Event::Saved(_) | Event::Extended { .. }) {
                give_back_memory();
            }
            notify(ev)
        });
        let (tx, rx) = mpsc::channel();
        let handle = std::thread::Builder::new()
            .name("clippy-rec".into())
            .spawn(move || thread_main(cfg, rx, notify))
            .ok();
        Self { tx, handle }
    }

    pub fn save(&self) {
        if self.tx.send(Cmd::Save(Instant::now())).is_err() {
            log("guardar: se descarta, el hilo de grabación ya terminó");
        }
    }

    pub fn update(&self, cfg: Config) {
        let _ = self.tx.send(Cmd::Update(cfg));
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        let _ = self.tx.send(Cmd::Stop);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

enum End {
    Stop,
    /// Volver a empezar grabando este monitor (el del juego).
    Restart(HMONITOR),
    /// Se perdió la placa al pasar a `on`: volver a empezar grabando `back` (el de antes) y no probar más `on`.
    Lost { on: HMONITOR, back: HMONITOR },
}

/// Qué monitor graba cada sesión al empezar.
#[derive(Default)]
struct Target {
    /// El del juego que pidió reiniciar (ya se graba a su resolución: no se vuelve a pedir) o el de antes de perder
    /// la placa. Si no hay, el del juego o el de la ventana activa.
    monitor: Option<HMONITOR>,
    /// Los que hicieron perder la placa al pasar a ellos: no se vuelven a probar.
    lost_on: Vec<HMONITOR>,
    /// El juego está adelante y no llegan sus imágenes (ya se avisó). Sigue entre sesiones: reiniciar no lo arregla
    /// enseguida, así que se reintenta cada vez más espaciado.
    hidden: Option<Hidden>,
}

struct Hidden {
    /// El juego del aviso: si cambia, el aviso ya no vale.
    game: Option<String>,
    retry_at: Instant,
    wait: Duration,
}

/// Con el juego oculto, cuánto se espera hasta el primer reintento y hasta cuánto se va duplicando la espera.
const HIDDEN_RETRY: Duration = Duration::from_secs(30);
const HIDDEN_RETRY_MAX: Duration = Duration::from_secs(300);

/// Avisa que no se ve `game` en `on` (para el log) y por qué. Se reintenta en `HIDDEN_RETRY`.
fn hide(target: &mut Target, notify: &Notify, game: Option<String>, why: Why, on: &str) {
    log(&format!("el juego está adelante y no llegan sus imágenes de {on} ({}): se avisa", why.log()));
    notify(Event::GameHidden(Some(why.reason(game.as_deref()))));
    target.hidden = Some(Hidden { game, retry_at: Instant::now() + HIDDEN_RETRY, wait: HIDDEN_RETRY });
}

/// Deja de avisar que no se ve el juego (`why` va al log).
fn unhide(target: &mut Target, notify: &Notify, why: &str) {
    if target.hidden.take().is_some() {
        log(&format!("{why}: se deja de avisar que no se ve el juego"));
        notify(Event::GameHidden(None));
    }
}

/// Por qué no se ve el juego.
#[derive(Clone, Copy)]
enum Why {
    /// El juego pidió que no se capture su ventana (`game::Detector::blocks_capture`).
    Blocked,
    /// El modo de video del monitor no es el del escritorio: pantalla completa exclusiva.
    Exclusive,
    /// No llegan sus imágenes y no se sabe por qué.
    Unknown,
}

impl Why {
    /// Para el log.
    fn log(self) -> &'static str {
        match self {
            Why::Blocked => "el juego pidió que no se capture su ventana",
            Why::Exclusive => "el modo de video no es el del escritorio, pantalla completa exclusiva",
            Why::Unknown => "el modo de video es el del escritorio",
        }
    }

    /// Para la pantalla, en el idioma de la interfaz.
    fn reason(self, game: Option<&str>) -> String {
        let g = game.unwrap_or(tr!("el juego", "the game", "o jogo"));
        let text = match self {
            Why::Blocked => trf!(
                "{g} no deja capturar su ventana, así que los clips solo muestran lo que hay detrás. Cerrar y volver a abrir {g} normalmente lo arregla.",
                "{g} is keeping its window out of screen capture, so clips only have what's behind it. Restarting {g} usually fixes it.",
                "{g} está impedindo a captura da janela, então os clipes mostram só o que está atrás. Reiniciar {g} costuma resolver."
            ),
            Why::Exclusive => trf!(
                "{g} está en pantalla completa exclusiva, así que Windows no se lo muestra a ClipEz y los clips solo tienen el escritorio. Poné el modo de pantalla de {g} en «sin bordes» o «ventana a pantalla completa».",
                "{g} is in exclusive full screen, so Windows doesn't show it to ClipEz and clips only have the desktop. Set {g}'s display mode to borderless or windowed fullscreen.",
                "{g} está em tela cheia exclusiva, então o Windows não mostra para o ClipEz e os clipes têm só a área de trabalho. Coloque o modo de tela do {g} em «sem bordas» ou «janela em tela cheia»."
            ),
            Why::Unknown => trf!(
                "Windows no le muestra {g} a ClipEz, así que los clips solo tienen el escritorio. Si {g} está en pantalla completa exclusiva, probá «sin bordes»; ClipEz sigue intentando solo.",
                "Windows isn't showing {g} to ClipEz, so clips only have the desktop. If {g} is in exclusive full screen, try borderless; ClipEz keeps trying by itself.",
                "O Windows não mostra {g} para o ClipEz, então os clipes têm só a área de trabalho. Se {g} estiver em tela cheia exclusiva, tente «sem bordas»; o ClipEz continua tentando sozinho."
            ),
        };
        // Al principio de la frase, "El juego" / "The game" / "O jogo".
        let mut chars = text.chars();
        match chars.next() {
            Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
            None => text,
        }
    }
}

/// Cada cuánto se vuelve a intentar grabar después de un error.
const RETRY: Duration = Duration::from_secs(3);

fn thread_main(mut cfg: Config, rx: Receiver<Cmd>, notify: Notify) {
    let _mf = Mf::init();
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
    }
    #[cfg(feature = "devtools")]
    crate::devtools::crash_at("grabadora");
    let mut target = Target::default();
    // El último error avisado: mientras se repita en cada reintento, no se vuelve a anotar ni avisar.
    let mut failing = None;
    // Una vez que el encoder rechazó un tamaño que no es múltiplo de 16, se graba siempre alineado.
    let mut align = false;
    let reserver = StemReserver::default();
    loop {
        let mut untested = None;
        match session(&mut cfg, &rx, &notify, &mut target, &mut failing, align, &mut untested, &reserver) {
            Ok(End::Stop) => break,
            Ok(End::Restart(m)) => target.monitor = Some(m),
            Ok(End::Lost { on, back }) => {
                target.lost_on.push(on);
                target.monitor = Some(back);
            }
            // Quick Sync acepta el tamaño al configurarse y falla con el primer cuadro si no está alineado: Intel pide
            // ancho múltiplo de 16 y algunos drivers de 2022 (HD 620) ancho y alto múltiplos de 4. 1366x768 no cumple
            // ninguno de los dos: se reintenta al toque, alineado a 16 (con el mismo monitor).
            Err(e) if !e.is::<DeviceLost>() && untested.is_some_and(|s| align16(s) != s) => {
                let (w, h) = untested.unwrap();
                let (aw, ah) = align16((w, h));
                log(&format!("el encoder no acepta {w}x{h} ({e:?}): se graba a {aw}x{ah}"));
                align = true;
            }
            Err(e) => {
                target.monitor = None;
                let msg = e.to_string();
                // Si se perdió la placa ya se anotó por qué: se vuelve a grabar con otro dispositivo sin avisar (si no
                // arranca, eso sí se avisa).
                if !e.is::<DeviceLost>() && failing.as_ref() != Some(&msg) {
                    log(&format!("error de captura: {e:?} (se reintenta cada {} s)", RETRY.as_secs()));
                    notify(Event::Error(msg.clone()));
                    failing = Some(msg);
                }
                match rx.recv_timeout(RETRY) {
                    Ok(Cmd::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                    Ok(Cmd::Update(c)) => cfg = c,
                    Ok(Cmd::Save(_)) => {
                        let m = tr!("ClipEz no está grabando en este momento", "ClipEz isn't recording right now", "O ClipEz não está gravando agora");
                        log(&format!("guardar: se descarta, {m}"));
                        notify(Event::SaveFailed(m.into()));
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                }
            }
        }
    }
    // En pausa (o antes de volver a empezar con otros ajustes) los buffers ya se soltaron.
    give_back_memory();
}

/// Le devuelve a Windows la memoria que los heaps del proceso tienen libre. El heap se queda con lo que se suelta para
/// volver a usarlo, así que después de un pico (guardar un clip) o de soltar los buffers (dejar de grabar) seguiría
/// contando como RAM privada aunque nadie lo use. Windows 8.1 o más nuevo; en los anteriores no hace nada.
fn give_back_memory() {
    // HEAP_OPTIMIZE_RESOURCES_INFORMATION { Version: 1, Flags: 0 }; sin heap: todos los del proceso.
    let info = [1u32, 0];
    unsafe {
        let _ = HeapSetInformation(HANDLE::default(), HeapOptimizeResources, Some(info.as_ptr().cast()), size_of_val(&info));
    }
}

/// Milisegundos desde que se abrió este proceso, para el log del arranque.
fn since_launch_ms() -> i64 {
    let t = |f: FILETIME| ((f.dwHighDateTime as i64) << 32 | f.dwLowDateTime as i64) / 10_000;
    let [mut created, mut exit, mut kernel, mut user] = [FILETIME::default(); 4];
    unsafe {
        if GetProcessTimes(GetCurrentProcess(), &mut created, &mut exit, &mut kernel, &mut user).is_err() {
            return -1;
        }
        t(GetSystemTimeAsFileTime()) - t(created)
    }
}

/// RAM privada del proceso (la del Administrador de tareas), en MB.
fn private_mb() -> usize {
    let mut m = PROCESS_MEMORY_COUNTERS_EX { cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32, ..Default::default() };
    unsafe {
        let _ = K32GetProcessMemoryInfo(GetCurrentProcess(), &mut m as *mut _ as *mut PROCESS_MEMORY_COUNTERS, m.cb);
    }
    m.PrivateUsage >> 20
}

/// Lo que tarda el aviso de "clip guardado" en empezar a sonar y llegar a la captura (100 ns):
/// se silencia en el canal escritorio junto con el sonido.
const SOUND_LATENCY: i64 = 2_050_000;

/// Una fuente de audio que no se pudo abrir se reintenta cada 5 s.
const AUDIO_RETRY: i64 = 50_000_000;

/// Un canal de audio (juego, escritorio o micrófono) con su propio buffer.
#[derive(Default)]
struct Channel {
    audio: Option<Audio>,
    buf: AudioBuf,
    /// Fuentes que no se pudieron abrir y desde cuándo se pueden reintentar.
    failed: Vec<(Source, i64)>,
}

impl Channel {
    /// Deja abierta `want` o, si no se puede, `fallback`. La fuente nueva se abre antes de soltar
    /// la anterior: un reintento que falla no corta el audio que ya se estaba grabando.
    fn sync(&mut self, want: Option<Source>, fallback: Option<Source>, now: i64, name: &str) {
        let sources = [want, fallback];
        let sources = || sources.iter().flatten();
        if sources().next().is_none() {
            self.audio = None;
            self.buf = AudioBuf::default();
            return;
        }
        // Solo se recuerdan las fallas de lo que se pide ahora (no se acumulan juegos viejos).
        self.failed.retain(|(s, _)| sources().any(|w| w == s));
        for src in sources() {
            if self.audio.as_ref().is_some_and(|a| a.source == *src) {
                return;
            }
            if self.failed.iter().any(|(s, at)| s == src && now < *at) {
                continue;
            }
            match Audio::open(src.clone()) {
                Ok(a) => {
                    log(&format!("audio {name}: {src:?}"));
                    self.failed.retain(|(s, _)| s != src);
                    self.audio = Some(a);
                    return;
                }
                Err(e) => match self.failed.iter_mut().find(|(s, _)| s == src) {
                    Some(f) => f.1 = now + AUDIO_RETRY,
                    None => {
                        log(&format!("no se pudo abrir el audio {name} ({src:?}): {e}"));
                        self.failed.push((src.clone(), now + AUDIO_RETRY));
                    }
                },
            }
        }
        self.audio = None;
    }

    fn poll(&mut self, t0: i64) {
        if let Some(a) = self.audio.as_mut() {
            if let Err(e) = a.poll(&mut self.buf, t0) {
                log(&format!("audio: {e}"));
                self.audio = None;
            }
        }
    }
}

struct AudioState {
    game_ch: Channel,
    desktop: Channel,
    mic: Channel,
    game: game::Detector,
    output: audio::DefaultOutput,
    next_check: i64,
    /// Ventanas (100 ns) donde sonó el aviso de "clip guardado": se silencian en el canal escritorio.
    masks: Vec<(i64, i64)>,
    /// La pista de los clips, mezclada y comprimida mientras se graba (None con el audio apagado).
    track: Option<Track>,
    /// Si no se pudo abrir el encoder de audio, desde cuándo se reintenta.
    track_retry: i64,
}

/// Los canales prendidos, con su volumen, para la mezcla.
fn inputs<'a>(cfg: &Config, game: &'a Channel, mic: &'a Channel, desktop: &'a Channel) -> [Option<Input<'a>>; 3] {
    let input = |on: bool, c: &'a Channel, volume: u32, masked: bool| on.then_some(Input { buf: &c.buf, gain: volume as f32 / 100.0, masked });
    [
        input(cfg.game_audio, game, cfg.game_volume, false),
        input(cfg.mic_audio, mic, cfg.mic_volume, false),
        input(cfg.desktop_audio, desktop, cfg.desktop_volume, true),
    ]
}

impl AudioState {
    fn sync(&mut self, cfg: &Config, now: i64) {
        if now >= self.next_check {
            self.next_check = now + 30_000_000;
            // Si cambió el dispositivo de salida por defecto, reabrir la captura del sistema.
            if let Some(a) = &self.desktop.audio {
                if a.source == Source::System && a.device_id != self.output.id() {
                    self.desktop.audio = None;
                }
            }
        }
        let pid = self.game.pid();
        let game = pid.filter(|_| cfg.game_audio).map(Source::Only);
        self.game_ch.sync(game, None, now, "juego");
        self.mic.sync(cfg.mic_audio.then(|| Source::Mic(cfg.mic_device.clone())), None, now, "micrófono");
        // Escritorio = todo menos el juego; si no se puede excluir al juego, todo el sistema.
        let (desk, fallback) = match pid {
            Some(p) => (Source::AllBut(p), Some(Source::System)),
            None => (Source::System, None),
        };
        let on = cfg.desktop_audio;
        self.desktop.sync(on.then_some(desk), fallback.filter(|_| on), now, "escritorio");
    }

    /// Pasa a cada canal lo que llegó de su captura.
    fn poll(&mut self, t0: i64) {
        self.game_ch.poll(t0);
        self.desktop.poll(t0);
        self.mic.poll(t0);
    }

    /// Mezcla y comprime la pista de los clips hasta el frame `to` y suelta de los canales lo que ya se mezcló.
    fn advance(&mut self, cfg: &Config, to: i64, now: i64) {
        // Si el hilo estuvo frenado más que el buffer entero (la PC se suspendió), no se comprime ese silencio: se
        // empieza una pista nueva.
        let stalled = frames_at(cfg.seconds as i64 * 10_000_000 + 20_000_000);
        if !cfg.audio_on() || self.track.as_ref().is_some_and(|t| to - t.pos() > stalled) {
            self.track = None;
        } else if self.track.is_none() && now >= self.track_retry {
            match Track::new(to.max(0)) {
                Ok(t) => self.track = Some(t),
                Err(e) => {
                    log(&format!("no se pudo abrir el encoder de audio: {e:?}"));
                    self.track_retry = now + AUDIO_RETRY;
                }
            }
        }
        if let Some(t) = &mut self.track {
            if let Err(e) = t.advance(to, &inputs(cfg, &self.game_ch, &self.mic, &self.desktop), &self.masks) {
                log(&format!("no se pudo comprimir el audio: {e:?}"));
                self.track = None;
                self.track_retry = now + AUDIO_RETRY;
            }
        }
        let done = self.track.as_ref().map_or(to, |t| t.pos());
        for c in [&mut self.game_ch, &mut self.desktop, &mut self.mic] {
            c.buf.trim_before(done);
        }
        self.masks.retain(|m| m.1 > time_of(done));
    }
}

/// Cada cuánto se revisa qué monitor grabar (100 ns).
const AIM_EVERY: i64 = 2_500_000;

/// Cuánto después de empezar a convertir un monitor se controla la imagen para el log (100 ns).
const PROBE_AFTER: i64 = 20_000_000;

/// Mientras haya cuadros esperando al encoder, cada cuánto se le pregunta si quiere otro (100 ns). A 240 fps el
/// cuadro dura 4,17 ms: dormir 2 ms es perder medio cuadro entre pregunta y pregunta.
const FEED_EVERY: i64 = 20_000;
/// Igual, para fps altos (120 o más): 1 ms deja lugar a varias preguntas dentro de un cuadro.
const FEED_EVERY_ALTA: i64 = 10_000;

/// El tamaño más grande que entra en `(w, h)` con los dos lados múltiplos de 16 (la imagen se encaja adentro).
pub(super) fn align16((w, h): (u32, u32)) -> (u32, u32) {
    ((w & !15).max(16), (h & !15).max(16))
}

/// `failing`: el error que se avisó; se olvida al volver a grabar.
/// `align`: grabar a un tamaño múltiplo de 16. `untested`: el tamaño del video mientras el encoder todavía no
/// entregó ningún cuadro (None hasta que se configura y otra vez cuando codifica).
#[allow(clippy::too_many_arguments)]
fn session(
    cfg: &mut Config,
    rx: &Receiver<Cmd>,
    notify: &Notify,
    target: &mut Target,
    failing: &mut Option<String>,
    align: bool,
    untested: &mut Option<(u32, u32)>,
    reserver: &StemReserver,
) -> Result<End> {
    let begun = Instant::now();
    let mut game = game::Detector::default();
    game.poll(0);
    // Qué monitor grabar: el elegido en los ajustes; en automático, el del juego; si no hay juego, el de la ventana
    // activa; si no, el principal.
    let chosen = screen::find(&cfg.monitor);
    let mut cap = Capture::new(chosen.or(target.monitor).or_else(|| game.monitor()).or_else(game::active_monitor), &target.lost_on)?;
    cap.set_cursor(cfg.cursor_on());
    let mut size = cfg.video_size((cap.width, cap.height));
    if align {
        size = align16(size);
    }
    // Si ni se pudo configurar (no hay encoder, otra placa), no es por el tamaño: se avisa como siempre.
    let mut enc = Encoder::new(&cap.device, cap.luid, size.0, size.1, cfg.fps.max(1), cfg.codec, cfg.bitrate_mbps)?;
    // El encoder por procesador puede pedir menos que lo elegido.
    let (w, h, fps) = (enc.width, enc.height, enc.fps);
    let frame_dur = 10_000_000i64 / fps as i64;
    // Cada cuánto se le pregunta al encoder si ya quiere otro cuadro: a fps altos el cuadro es corto (4,17 ms a
    // 240) y preguntar cada 2 ms cuesta medio cuadro de latencia en cada entrega.
    let feed_every = if fps >= 120 { FEED_EVERY_ALTA } else { FEED_EVERY };
    // Imágenes convertidas que se reservan en la placa. El encoder de la placa retiene algunas en su cola y necesita
    // margen; el de procesador copia cada una al recibirla, así que alcanza con las que esperan en la fila.
    let pool = if enc.device() == Device::Cpu { 4 } else { 16 };
    *untested = Some((w, h));
    // Prueba (CLIPPY_TEST_ALIGN16): un encoder que, como Quick Sync, falla en el primer cuadro si el tamaño no
    // es múltiplo de 16.
    #[cfg(feature = "devtools")]
    let reject = std::env::var_os("CLIPPY_TEST_ALIGN16").is_some() && align16((w, h)) != (w, h);
    log(&format!(
        "grabando {} a {w}x{h} @ {fps} fps, {} {} Mbps, buffer {} s (máximo en esta PC: {} s), encoder: {}",
        cap.describe(),
        enc.codec.label(),
        enc.codec.bitrate(cfg.bitrate_mbps) / 1_000_000,
        cfg.seconds,
        cfg.max_seconds(),
        enc.name
    ));
    *failing = None;
    notify(Event::Started(enc.device()));

    let mut conv: Option<Converter> = None;
    let timer = Timer::new();
    let t0 = now_100ns();
    // Segunda pantalla: otro hilo con su propia captura a este mismo t0 (los pts de los dos videos quedan en la
    // misma línea). Solo si está activada y hay otro monitor: apagada, cero costo. Al volver de una pausa o de un
    // cambio que reinicia, se vuelve a crear desde acá con los ajustes nuevos.
    let secondary = super::secondary::start(cfg, t0, cap.monitor());
    let mut au = AudioState {
        game_ch: Channel::default(),
        desktop: Channel::default(),
        mic: Channel::default(),
        game,
        output: audio::DefaultOutput::new(),
        next_check: 0,
        masks: Vec::new(),
        track: None,
        track_retry: 0,
    };
    notify(Event::Game(au.game.name()));
    let mut game_monitor = target.monitor;
    let mut next_aim = 0i64;
    // El juego está en el monitor que se graba (se revisa con `next_aim`): con un monitor elegido puede estar en otro.
    let mut game_on_cap = false;
    // Cuándo controlar la imagen del monitor actual (una vez por cada `Converter`).
    let mut probe_at: Option<i64> = None;
    au.sync(cfg, 0);
    let mut next_frame = 0i64;
    let mut packets: VecDeque<Packet> = VecDeque::new();
    let mut out = Vec::new();
    // Desde cuándo el juego está adelante en el monitor que se graba.
    let mut front_since: Option<i64> = None;
    let (done_tx, done_rx) = mpsc::channel::<WriteDone>();
    let mut next_save_id = 1u64;
    let mut last_save: Option<LastSave> = None;
    let mut pending_guard = PendingGuard::new(done_rx, |pending: PendingReachBack, first_ok| {
        spawn_reach_back(pending, reserver.clone(), notify.clone(), first_ok);
    });
    #[cfg(feature = "devtools")]
    let mut perf = crate::perf::Loop::default();

    loop {
        #[cfg(feature = "devtools")]
        let woke = now_100ns();
        drain_write_done(&pending_guard.done_rx, &mut last_save, &mut pending_guard.pending, reserver, notify);
        loop {
            match rx.try_recv() {
                Ok(Cmd::Stop) | Err(TryRecvError::Disconnected) => return Ok(End::Stop),
                Ok(Cmd::Save(asked)) => {
                    drain_write_done(&pending_guard.done_rx, &mut last_save, &mut pending_guard.pending, reserver, notify);
                    log(&format!("guardar: la grabadora tomó la orden {} ms después del pedido", asked.elapsed().as_millis()));
                    let now = now_100ns() - t0;
                    // Lo último que llegó de cada captura, para completar la pista hasta el final del clip.
                    au.poll(t0);
                    let kind = save_clip(
                        cfg,
                        &packets,
                        &enc,
                        &au,
                        now,
                        asked,
                        frame_dur,
                        notify,
                        secondary.as_ref(),
                        reserver,
                        &done_tx,
                        &mut next_save_id,
                        &mut last_save,
                        &mut pending_guard.pending,
                    );
                    if cfg.sound_on_save {
                        match kind {
                            SaveKind::Normal => {
                                sound::play_saved();
                                au.masks.push((now, now + sound::SAVED_LEN + SOUND_LATENCY));
                            }
                            SaveKind::Extended => {
                                sound::play_extended();
                                au.masks.push((now, now + sound::EXTENDED_LEN + SOUND_LATENCY));
                            }
                            SaveKind::None => {}
                        }
                    }
                }
                Ok(Cmd::Update(c)) => {
                    if c.seconds < cfg.seconds || c.output_dir != cfg.output_dir || !c.reach_back_enabled {
                        last_save = None;
                    }
                    *cfg = c;
                    cap.set_cursor(cfg.cursor_on());
                    au.sync(cfg, now_100ns() - t0);
                    if let Some(sec) = &secondary {
                        sec.update(cfg.clone());
                    }
                }
                Err(TryRecvError::Empty) => break,
            }
        }
        let keep = cfg.buffer_seconds() as i64 * 10_000_000;

        let now = now_100ns() - t0;
        if au.game.poll(now) {
            let name = au.game.name();
            log(&format!("juego detectado: {}", name.as_deref().unwrap_or("ninguno")));
            notify(Event::Game(name));
        }
        if now >= next_aim {
            next_aim = now + AIM_EVERY;
            // Cuando el juego aparece o se muda de monitor, el video toma la resolución de ese monitor.
            // Con un monitor elegido se graba siempre ese, y el juego cuenta solo si está ahí.
            let chosen = screen::find(&cfg.monitor);
            let game_at = au.game.monitor();
            let gm = game_at.filter(|m| chosen.is_none_or(|c| c == *m));
            let native = gm.is_some() && gm != game_monitor;
            game_monitor = gm;
            if let Some(m) = chosen.or(gm).or_else(game::active_monitor) {
                match cap.aim(m, native) {
                    Aim::Restart => return Ok(End::Restart(m)),
                    Aim::Lost(back) => return Ok(End::Lost { on: m, back }),
                    Aim::Same | Aim::Switched => {}
                }
            }
            game_on_cap = game_at == Some(cap.monitor());
            if target.hidden.as_ref().is_some_and(|h| h.game != au.game.name()) {
                unhide(target, notify, "cambió el juego");
            }
            let front = au.game.in_front() && gm == Some(cap.monitor());
            // Si el juego pidió que no se capture su ventana, llega lo que hay detrás: se avisa enseguida y no se
            // reintenta (reiniciar la captura no lo cambia). Si no, un juego adelante manda imágenes todo el tiempo y
            // cada una cambia el monitor entero. Si no llegan, la captura quedó trabada (puede pasar al volver de un
            // Alt+Tab con resolución estirada): reabrirla con el mismo dispositivo no alcanza y el video repetiría la
            // última imagen para siempre. Se empieza de nuevo, como al cambiar un ajuste de video. Si nunca anduvo, o
            // ya se reinició y sigue igual, Windows no le pasa el juego a Clippy: se avisa y se reintenta cada vez más
            // espaciado, sin perder el buffer en cada traba.
            if front {
                let since = *front_since.get_or_insert(now);
                if au.game.blocks_capture() {
                    if target.hidden.is_none() {
                        hide(target, notify, au.game.name(), Why::Blocked, &cap.describe());
                    }
                } else if cap.flowing(now, since) {
                    unhide(target, notify, &format!("llegan imágenes del juego otra vez en {}", cap.describe()));
                } else if let Some(lost) = cap.stalled(now, since) {
                    if cap.worked() && target.hidden.is_none() {
                        log(&format!(
                            "el juego está adelante y no llegan sus imágenes de {} (se perdió {lost} veces): se reinicia la captura",
                            cap.describe()
                        ));
                        return Ok(End::Restart(cap.monitor()));
                    }
                    match &mut target.hidden {
                        None => {
                            let why = if cap.mode_changed() { Why::Exclusive } else { Why::Unknown };
                            hide(target, notify, au.game.name(), why, &format!("{} (se perdió {lost} veces)", cap.describe()));
                        }
                        Some(h) if Instant::now() >= h.retry_at => {
                            h.wait = (h.wait * 2).min(HIDDEN_RETRY_MAX);
                            h.retry_at = Instant::now() + h.wait;
                            log(&format!(
                                "sigue sin verse el juego en {}: se reinicia la captura (próximo intento en {} s)",
                                cap.describe(),
                                h.wait.as_secs()
                            ));
                            return Ok(End::Restart(cap.monitor()));
                        }
                        Some(_) => {}
                    }
                }
            } else {
                front_since = None;
            }
        }
        let visible = cfg.capture_mode == CaptureMode::Screen || (au.game.visible() && game_on_cap);
        // En "Solo juegos" sin el juego a la vista el video va en negro: no se copia una pantalla que se descartaría.
        // La primera imagen sí hace falta, para preparar la conversión.
        if visible || conv.is_none() {
            cap.poll(now)?;
        }
        if let Some(f) = &cap.latest {
            if !conv.as_ref().is_some_and(|c| c.is_for(f)) {
                conv = Some(cap.check(Converter::new(&cap.device, &cap.context, f, w, h, fps, pool))?);
                probe_at = Some(now + PROBE_AFTER);
            }
        }
        au.sync(cfg, now);
        au.poll(t0);

        cap.check(enc.poll(&mut out))?;
        #[cfg(feature = "devtools")]
        {
            let got_at = now_100ns() - t0;
            for p in &out {
                perf.encoded(p.pts, p.data.len(), p.key, got_at);
            }
        }
        let added = out.len();
        packets.extend(out.drain(..));
        seal_gops(&mut packets, added);
        if !packets.is_empty() && untested.take().is_some() {
            log(&format!(
                "primer cuadro codificado: {} ms después de empezar la sesión, {} ms después de abrir Clippy, RAM privada {} MB",
                begun.elapsed().as_millis(),
                since_launch_ms(),
                private_mb()
            ));
        }

        if now >= next_frame {
            // La marca exacta del cuadro `n`: a 240 fps el intervalo no entra entero en 100 ns (41,666.67),
            // así que la marca alterna intervalos largos y cortos: el video no se corre contra el audio por
            // más que grabe.
            let n = (now * fps as i64 + 5_000_000) / 10_000_000;
            let pts = (n * 10_000_000 + fps as i64 / 2) / fps as i64;
            #[cfg(feature = "devtools")]
            if next_frame > 0 {
                perf.missed((pts - next_frame) / frame_dur);
            }
            if let Some(c) = conv.as_mut() {
                // Al encoder, en orden, los cuadros que la GPU ya terminó de convertir (sin esperarla: con el juego al
                // 100 % la conversión queda en la cola detrás de sus cuadros). Si el encoder está ocupado, esperan.
                while enc.pending_input > 0 {
                    let Some(r) = cap.check(c.ready())? else {
                        #[cfg(feature = "devtools")]
                        if c.queued() > 0 {
                            perf.gpu_late();
                        }
                        break;
                    };
                    if r.converted && probe_at.is_some_and(|t| now >= t) {
                        probe_at = None;
                        log(&c.probe(&r.tex));
                    }
                    #[cfg(feature = "devtools")]
                    if reject {
                        anyhow::bail!("encoder de prueba: {w}x{h} no es múltiplo de 16 (0x80004005)");
                    }
                    #[cfg(feature = "devtools")]
                    let fed_at = now_100ns() - t0;
                    cap.check(enc.feed(&r.tex, r.pts, frame_dur))?;
                    #[cfg(feature = "devtools")]
                    perf.fed(r.pts, fed_at);
                    c.pop();
                }
                #[cfg(feature = "devtools")]
                {
                    if enc.pending_input == 0 && c.queued() > 0 {
                        perf.encoder_busy();
                    }
                    if c.full() {
                        perf.dropped();
                    }
                }
                // "Solo juegos" graba la imagen solo si llegó después de que el juego quedó a la vista en el monitor
                // que se graba; mientras tanto, negro. La de antes puede ser otra ventana (la que estaba adelante
                // antes de volver al juego) u otro monitor, y si la captura no manda una nueva (se trabó) quedaría en
                // el clip en vez del juego.
                if c.last_enqueued().is_none_or(|last| last < pts) {
                    if visible {
                        // Con un juego, nunca: muchos dibujan su propio cursor y el de Windows queda quieto en el medio.
                        cap.draw_cursor(au.game.pid().is_none());
                        cap.check(c.convert(pts, cap.version))?;
                    } else {
                        cap.check(c.black(pts))?;
                    }
                }
            }
            next_frame = ((n + 1) * 10_000_000 + fps as i64 / 2) / fps as i64;
        }
        // Hasta el cuadro siguiente: mientras el encoder pida cuadros, seguirle entregando las conversiones
        // terminadas (el de NVIDIA pide de a una, un rato después de recibir la anterior, y las conversiones
        // terminan en cualquier momento). Si no pide más, no hay nada que hacer: dormir hasta el cuadro siguiente
        // y no girar al vatio, porque cada `cap.poll` y cada `CopyResource` compiten con la conversión y el
        // encoder por el contexto inmediato de la placa.
        loop {
            let left = next_frame - (now_100ns() - t0);
            if left <= 0 {
                break;
            }
            if enc.pending_input > 0 {
                timer.sleep(left.min(feed_every));
            } else {
                timer.sleep(left);
                break;
            }
            cap.check(enc.poll(&mut out))?;
            let added = out.len();
            packets.extend(out.drain(..));
            seal_gops(&mut packets, added);
            feed(&mut enc, &mut conv, &cap, frame_dur)?;
            // Conversión temprana: si el encoder sigue pidiendo y ya se le entregó todo, el cuadro que va a pedir
            // es el del cuadro que viene, que hoy se convertiría recién en su cuadro: la GPU tarda en terminar y el
            // encoder se queda esperando (era el techo de ~210 fps). Se convierte ahora con la última imagen
            // capturada, y a esa altura su cuadro ya está listo. `last_enqueued` evita encolarlo dos veces.
            if enc.pending_input > 0 {
                if let Some(c) = conv.as_mut() {
                    if c.last_enqueued().is_none_or(|last| last < next_frame) {
                        if visible {
                            cap.draw_cursor(au.game.pid().is_none());
                            cap.check(c.convert(next_frame, cap.version))?;
                        } else {
                            cap.check(c.black(next_frame))?;
                        }
                    }
                }
            }
        }

        trim_video(&mut packets, now - keep);
        au.advance(cfg, frames_at(now) - track::LAG, now);
        if let Some(t) = &mut au.track {
            t.trim_before(now - keep - 20_000_000);
        }

        #[cfg(feature = "devtools")]
        perf.end(now, now_100ns() - woke, fps, || {
            let mb = |b: usize| b as f64 / 1_048_576.0;
            let video = packets.iter().map(|p| p.data.len()).sum();
            let audio = au.game_ch.buf.bytes() + au.desktop.buf.bytes() + au.mic.buf.bytes() + au.track.as_ref().map_or(0, |t| t.bytes());
            (mb(video), packets.len(), mb(audio))
        });
    }
}

/// Le pasa al encoder, en orden, los cuadros que ya terminaron de convertirse, mientras pida más.
fn feed(enc: &mut Encoder, conv: &mut Option<Converter>, cap: &Capture, frame_dur: i64) -> Result<()> {
    let Some(c) = conv else { return Ok(()) };
    while enc.pending_input > 0 {
        let Some(r) = cap.check(c.ready())? else { break };
        cap.check(enc.feed(&r.tex, r.pts, frame_dur))?;
        c.pop();
    }
    Ok(())
}

/// Junta en un bloque cada GOP que se cerró con uno de los últimos `added` paquetes (un fotograma clave nuevo cierra
/// el GOP anterior). Ver `Bytes`.
pub(super) fn seal_gops(p: &mut VecDeque<Packet>, added: usize) {
    let n = p.len();
    for k in n - added..n {
        if !p[k].key {
            continue;
        }
        if let Some(j) = (0..k).rev().find(|&i| p[i].key) {
            Bytes::seal(p.range_mut(j..k).collect());
        }
    }
}

/// Descarta GOPs completos que ya quedaron fuera de la ventana.
pub(super) fn trim_video(p: &mut VecDeque<Packet>, min_pts: i64) {
    while p.front().is_some_and(|f| !f.key) {
        p.pop_front();
    }
    while let Some(second) = p.iter().skip(1).position(|x| x.key).map(|i| i + 1) {
        if p[second].pts > min_pts {
            break;
        }
        p.drain(..second);
    }
}

const REACH_BACK_100NS: i64 = crate::config::REACH_BACK_SECS as i64 * 10_000_000;
const REACH_BACK_WINDOW: Duration = Duration::from_secs(crate::config::REACH_BACK_WINDOW_SECS as u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SaveKind {
    None,
    Normal,
    Extended,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WriteState {
    Writing,
    DoneOk,
    DoneErr,
}

struct WriteDone {
    id: u64,
    ok: bool,
}

#[derive(Debug, Clone)]
struct LastSave {
    id: u64,
    pressed_at: Instant,
    start: i64,
    path: PathBuf,
    dir: PathBuf,
    game: Option<String>,
    extended: bool,
    state: WriteState,
}

#[derive(Debug, PartialEq, Eq)]
enum SaveDecision {
    NewClip,
    Extend { want_start: i64, defer: bool },
}

trait PendingItem {
    fn first_id(&self) -> u64;
}

struct PendingReachBack {
    first_id: u64,
    first_path: PathBuf,
    dir: PathBuf,
    game: Option<String>,
    video_type: Vec<u8>,
    packets: Vec<Packet>,
    base: i64,
    end: i64,
    frame_dur: i64,
    audio: Option<track::Clip>,
    held: Duration,
    cam_tx: Option<mpsc::Sender<super::secondary::CamDecision>>,
}

impl PendingItem for PendingReachBack {
    fn first_id(&self) -> u64 {
        self.first_id
    }
}

/// Guarda una extensión pendiente para garantizar que se escriba en TODAS las salidas de `session()`
/// (`Stop`, `Restart`, `Lost` y cualquier retorno anticipado con `?`).
struct PendingGuard<T: PendingItem, F: FnOnce(T, bool)> {
    done_rx: Receiver<WriteDone>,
    pending: Option<T>,
    on_flush: Option<F>,
}

impl<T: PendingItem, F: FnOnce(T, bool)> PendingGuard<T, F> {
    fn new(done_rx: Receiver<WriteDone>, on_flush: F) -> Self {
        Self { done_rx, pending: None, on_flush: Some(on_flush) }
    }
}

fn wait_for_first_write(done_rx: &Receiver<WriteDone>, first_id: u64, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
        match done_rx.recv_timeout(rem) {
            Ok(done) if done.id == first_id => return done.ok,
            Ok(_) => {}
            Err(_) => break,
        }
    }
    false
}

impl<T: PendingItem, F: FnOnce(T, bool)> Drop for PendingGuard<T, F> {
    fn drop(&mut self) {
        let Some(pending) = self.pending.take() else { return };
        let first_ok = wait_for_first_write(&self.done_rx, pending.first_id(), Duration::from_secs(5));
        if let Some(f) = self.on_flush.take() {
            f(pending, first_ok);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn decide_save(
    reach_back_enabled: bool,
    has_pending: bool,
    seconds: u32,
    max_seconds: u32,
    now_inst: Instant,
    dir: &Path,
    game: Option<&str>,
    last: Option<&LastSave>,
    keyframe_pts: &[i64],
    end_pts: i64,
) -> SaveDecision {
    if !reach_back_enabled || has_pending {
        return SaveDecision::NewClip;
    }
    let Some(last) = last else {
        return SaveDecision::NewClip;
    };
    if last.extended || last.state == WriteState::DoneErr {
        return SaveDecision::NewClip;
    }
    if now_inst.saturating_duration_since(last.pressed_at) > REACH_BACK_WINDOW {
        return SaveDecision::NewClip;
    }
    if last.dir != dir || last.game.as_deref() != game {
        return SaveDecision::NewClip;
    }
    // Si la duración configurada + 10 s ya supera max_seconds, no entra: clip nuevo sin tocar el primero.
    if seconds.saturating_add(crate::config::REACH_BACK_SECS) > max_seconds {
        return SaveDecision::NewClip;
    }
    let want_start = last.start - REACH_BACK_100NS;
    let actual_base = keyframe_pts
        .iter()
        .copied()
        .rfind(|&pts| pts <= want_start)
        .or_else(|| keyframe_pts.first().copied());
    let Some(base) = actual_base else {
        return SaveDecision::NewClip;
    };
    // Si el primer keyframe disponible ya quedó posterior al inicio del primer clip, extender perdería
    // el comienzo del primero: guardar un clip nuevo y no tocar el primero.
    if base > last.start {
        return SaveDecision::NewClip;
    }
    let max_dur = max_seconds as i64 * 10_000_000;
    if end_pts - base > max_dur {
        return SaveDecision::NewClip;
    }
    SaveDecision::Extend { want_start, defer: last.state == WriteState::Writing }
}

fn drain_write_done(
    done_rx: &Receiver<WriteDone>,
    last_save: &mut Option<LastSave>,
    pending_reach: &mut Option<PendingReachBack>,
    reserver: &StemReserver,
    notify: &Notify,
) {
    while let Ok(done) = done_rx.try_recv() {
        if let Some(last) = last_save.as_mut().filter(|l| l.id == done.id) {
            last.state = if done.ok { WriteState::DoneOk } else { WriteState::DoneErr };
        }
        if pending_reach.as_ref().is_some_and(|p| p.first_id == done.id) {
            if let Some(pending) = pending_reach.take() {
                spawn_reach_back(pending, reserver.clone(), notify.clone(), done.ok);
            }
        }
    }
}

fn spawn_reach_back(pending: PendingReachBack, reserver: StemReserver, notify: Notify, replace_first: bool) {
    std::thread::spawn(move || {
        let ms = |d: Duration| d.as_millis();
        let t = Instant::now();
        let audio = pending.audio.and_then(|a| {
            let _mf = Mf::init();
            a.complete()
        });
        let mixed = t.elapsed();
        if let Some(a) = &audio {
            let (first, last) = (&a.packets[0], &a.packets[a.packets.len() - 1]);
            let ms_f = |t: i64| t as f64 / 10_000.0;
            log(&format!(
                "audio del clip extendido: {} paquetes AAC, de {:+.1} ms a {:+.1} ms del video",
                a.packets.len(),
                ms_f(first.pts - pending.base),
                ms_f(last.pts + time_of(AAC_FRAME as i64) - pending.end)
            ));
        }
        let t = Instant::now();
        if replace_first {
            let job = mux::Job {
                path: pending.first_path,
                video_type: pending.video_type,
                packets: pending.packets,
                base: pending.base,
                frame_dur: pending.frame_dur,
                audio,
                cam_src: None,
            };
            let dir = pending.dir;
            let game = pending.game;
            let cam_tx = pending.cam_tx;
            let outcome = mux::write_replace(job, || {
                let r = reserver.reserve(&dir, game.as_deref());
                (r.path().to_path_buf(), r)
            });
            if let Some(tx) = cam_tx {
                let _ = tx.send(super::secondary::decide_cam(outcome.as_ref().map_err(|_| ())));
            }
            match outcome {
                Ok(mux::ReplaceOutcome::Replaced(p)) => {
                    let (held, mixed, written) = (ms(pending.held), ms(mixed), ms(t.elapsed()));
                    log(&format!("clip extendido (reemplazado): {} (grabación frenada {held} ms, mezcla {mixed} ms, MP4 {written} ms)", p.display()));
                    #[cfg(feature = "devtools")]
                    crate::perf::saved(held as u64, mixed as u64, written as u64);
                    notify(Event::Extended { path: p, replaced: true });
                }
                Ok(mux::ReplaceOutcome::SavedAsNew(p)) => {
                    let (held, mixed, written) = (ms(pending.held), ms(mixed), ms(t.elapsed()));
                    log(&format!("clip extendido (archivo nuevo por archivo abierto): {} (grabación frenada {held} ms, mezcla {mixed} ms, MP4 {written} ms)", p.display()));
                    #[cfg(feature = "devtools")]
                    crate::perf::saved(held as u64, mixed as u64, written as u64);
                    notify(Event::Extended { path: p, replaced: false });
                }
                Err(e) => {
                    log(&format!("no se pudo extender el clip: {e:?}"));
                    notify(Event::SaveFailed(e.to_string()));
                }
            }
        } else {
            let reserved = reserver.reserve(&pending.dir, pending.game.as_deref());
            let path = reserved.path().to_path_buf();
            let cam_tx = pending.cam_tx;
            let job = mux::Job {
                path,
                video_type: pending.video_type,
                packets: pending.packets,
                base: pending.base,
                frame_dur: pending.frame_dur,
                audio,
                cam_src: None,
            };
            match mux::write(job) {
                Ok(p) => {
                    if let Some(tx) = cam_tx {
                        let _ = tx.send(super::secondary::CamDecision::SaveAt(p.clone()));
                    }
                    let (held, mixed, written) = (ms(pending.held), ms(mixed), ms(t.elapsed()));
                    log(&format!("clip extendido guardado como nuevo (el primero falló): {} (grabación frenada {held} ms, mezcla {mixed} ms, MP4 {written} ms)", p.display()));
                    notify(Event::Saved(p));
                }
                Err(e) => {
                    if let Some(tx) = cam_tx {
                        let _ = tx.send(super::secondary::CamDecision::Abort);
                    }
                    log(&format!("no se pudo guardar el clip extendido: {e:?}"));
                    notify(Event::SaveFailed(e.to_string()));
                }
            }
            drop(reserved);
        }
    });
}

/// Arma el trabajo de guardado y lo lanza en otro hilo. Devuelve el tipo de guardado (o None si no había nada).
/// `secondary`: la grabación de la segunda pantalla, si está activa; si el clip sale, se le avisa la ventana
/// `[start, end]` y el archivo del clip para que escriba su compañero `*.cam.mp4`. Si no hay secundaria o su
/// guardado falla, el clip principal no se entera.
#[allow(clippy::too_many_arguments)]
fn save_clip(
    cfg: &Config,
    packets: &VecDeque<Packet>,
    enc: &Encoder,
    au: &AudioState,
    now: i64,
    asked: Instant,
    frame_dur: i64,
    notify: &Notify,
    secondary: Option<&super::secondary::Secondary>,
    reserver: &StemReserver,
    done_tx: &mpsc::Sender<WriteDone>,
    next_save_id: &mut u64,
    last_save: &mut Option<LastSave>,
    pending_reach: &mut Option<PendingReachBack>,
) -> SaveKind {
    let started = Instant::now();
    let clip_len = cfg.seconds as i64 * 10_000_000;
    let no_video = || tr!("todavía no hay video en el buffer", "there's no video in the buffer yet", "ainda não há vídeo no buffer").into();
    let fail = |m: String| {
        log(&format!("guardar: se descarta, {m}"));
        notify(Event::SaveFailed(m));
        SaveKind::None
    };
    // En "Solo juegos" sin un juego abierto, todo el buffer es negro: no se guarda un clip vacío.
    if cfg.capture_mode == CaptureMode::GamesOnly && au.game.pid().is_none() {
        return fail(tr!(
            "No se detectó ningún juego. En el modo «Solo juegos» solo se graba un juego en pantalla completa.",
            "No game detected. In \"Games only\" mode, only a game in full screen is recorded",
            "Nenhum jogo detectado. No modo \"Somente jogos\", só se grava um jogo em tela cheia"
        ).into());
    }
    let Some(video_type) = enc.type_blob() else { return fail(no_video()) };
    let keyframe_pts: Vec<i64> = packets.iter().filter(|p| p.key).map(|p| p.pts).collect();
    if keyframe_pts.is_empty() {
        return fail(no_video());
    }
    let latest_end = packets.back().map_or(keyframe_pts[0], |p| p.pts) + frame_dur;

    // Mientras el juego esté abierto, sus clips van a una carpeta con su nombre adentro de la de los clips (aunque se
    // guarde con Alt+Tab en el escritorio). Sin juego, a la de los clips.
    let game = au.game.name();
    let game_dir = game.as_deref().map(clean_name).filter(|g| !g.is_empty());
    let dir = game_dir.map_or_else(|| cfg.output_dir.clone(), |g| cfg.output_dir.join(g));

    let decision = decide_save(
        cfg.reach_back_enabled,
        pending_reach.is_some(),
        cfg.seconds,
        cfg.max_seconds(),
        asked,
        &dir,
        game.as_deref(),
        last_save.as_ref(),
        &keyframe_pts,
        latest_end,
    );

    match decision {
        SaveDecision::Extend { want_start, defer } => {
            let start = packets
                .iter()
                .rposition(|p| p.key && p.pts <= want_start)
                .or_else(|| packets.iter().position(|p| p.key));
            let Some(start) = start else { return fail(no_video()) };
            let pk: Vec<Packet> = packets.iter().skip(start).cloned().collect();
            let base = pk[0].pts;
            let end = pk.last().map_or(base, |p| p.pts) + frame_dur;
            let secs = (end - base) as f64 / 10_000_000.0;
            let audio = au.track.as_ref().and_then(|t| t.clip(base, end, &inputs(cfg, &au.game_ch, &au.mic, &au.desktop), &au.masks));
            log(&format!(
                "reach-back: {} cuadros en {secs:.1} s ({:.1} por segundo), {} fotogramas clave (defer={defer})",
                pk.len(),
                pk.len() as f64 / secs,
                pk.iter().filter(|p| p.key).count()
            ));
            let cam_tx = secondary.map(|sec| {
                let (tx, rx) = mpsc::channel();
                sec.save_deferred(base, end, rx);
                tx
            });
            let last = last_save.as_mut().unwrap();
            last.extended = true;
            let pending = PendingReachBack {
                first_id: last.id,
                first_path: last.path.clone(),
                dir,
                game,
                video_type,
                packets: pk,
                base,
                end,
                frame_dur,
                audio,
                held: started.elapsed(),
                cam_tx,
            };
            if defer {
                *pending_reach = Some(pending);
            } else {
                spawn_reach_back(pending, reserver.clone(), notify.clone(), true);
            }
            SaveKind::Extended
        }
        SaveDecision::NewClip => {
            let min = now - clip_len;
            let start = packets
                .iter()
                .rposition(|p| p.key && p.pts <= min)
                .or_else(|| packets.iter().position(|p| p.key));
            let Some(start) = start else { return fail(no_video()) };
            // Comparte los bytes con el buffer (cada paquete apunta a su bloque): no copia el video.
            let pk: Vec<Packet> = packets.iter().skip(start).cloned().collect();
            let base = pk[0].pts;
            let end = pk.last().map_or(base, |p| p.pts) + frame_dur;
            let secs = (end - base) as f64 / 10_000_000.0;
            // La pista va un poco detrás del presente: lo que le falta hasta el final del video se mezcla ahora con el audio
            // que ya llegó (sin moverla) y se comprime en el hilo que guarda.
            let audio = au.track.as_ref().and_then(|t| t.clip(base, end, &inputs(cfg, &au.game_ch, &au.mic, &au.desktop), &au.masks));
            log(&format!(
                "clip: {} cuadros en {secs:.1} s ({:.1} por segundo), {} fotogramas clave",
                pk.len(),
                pk.len() as f64 / secs,
                pk.iter().filter(|p| p.key).count()
            ));
            if au.game.pid().is_none() && cfg.game_audio {
                log("clip sin canal de juego: no se detectó ningún juego");
            }

            let reserved = reserver.reserve(&dir, game.as_deref());
            let path = reserved.path().to_path_buf();
            let save_id = *next_save_id;
            *next_save_id += 1;
            *last_save = Some(LastSave {
                id: save_id,
                pressed_at: asked,
                start: base,
                path: path.clone(),
                dir,
                game,
                extended: false,
                state: WriteState::Writing,
            });
            // La cámara de la segunda pantalla sigue la misma ventana: mismo t0, mismo corte. Si después falla (sin
            // cuadros, sin disco), el clip principal ya está en camino y no se toca.
            if let Some(sec) = secondary {
                sec.save(base, end, &path);
            }
            let notify = notify.clone();
            let done_tx = done_tx.clone();
            // Cuánto se frenó el hilo de grabación, cuánto tardó comprimir la cola del audio ("mezcla") y cuánto escribir el MP4
            // (lo lee tools/medir.ps1).
            let held = started.elapsed();
            std::thread::spawn(move || {
                let _reserved = reserved;
                let ms = |d: Duration| d.as_millis();
                let t = Instant::now();
                let audio = audio.and_then(|a| {
                    let _mf = Mf::init();
                    a.complete()
                });
                let mixed = t.elapsed();
                if let Some(a) = &audio {
                    let (first, last) = (&a.packets[0], &a.packets[a.packets.len() - 1]);
                    let ms = |t: i64| t as f64 / 10_000.0;
                    log(&format!(
                        "audio del clip: {} paquetes AAC, de {:+.1} ms a {:+.1} ms del video",
                        a.packets.len(),
                        ms(first.pts - base),
                        ms(last.pts + time_of(AAC_FRAME as i64) - end)
                    ));
                }
                let t = Instant::now();
                let job = mux::Job { path, video_type, packets: pk, base, frame_dur, audio, cam_src: None };
                match mux::write(job) {
                    Ok(p) => {
                        let (held, mixed, written) = (ms(held), ms(mixed), ms(t.elapsed()));
                        log(&format!("clip guardado: {} (grabación frenada {held} ms, mezcla {mixed} ms, MP4 {written} ms)", p.display()));
                        #[cfg(feature = "devtools")]
                        crate::perf::saved(held as u64, mixed as u64, written as u64);
                        let _ = done_tx.send(WriteDone { id: save_id, ok: true });
                        notify(Event::Saved(p));
                    }
                    Err(e) => {
                        log(&format!("no se pudo guardar el clip: {e:?}"));
                        let _ = done_tx.send(WriteDone { id: save_id, ok: false });
                        notify(Event::SaveFailed(e.to_string()));
                    }
                }
            });
            SaveKind::Normal
        }
    }
}

/// Reserva nombres de clip en vuelo para evitar colisiones cuando dos guardados eligen nombre antes de que el
/// primero cree el archivo en disco. Al soltar ReservedPath (cuando el hilo escritor termina), libera la reserva.
/// El próximo número por (carpeta, juego) queda cacheado después del primer escaneo: los guardados siguientes
/// no vuelven a leer toda la carpeta (que en un HDD con miles de clips suma milisegundos al held de
/// "grabación frenada"); sólo prueban candidatos con `exists()` y avanzan si aparece un archivo de afuera.
#[derive(Clone, Default)]
pub(super) struct StemReserver {
    in_flight: Arc<Mutex<HashSet<String>>>,
    /// Por (carpeta, juego tal como llegó): el "WHO" calculado y el próximo número libre sugerido.
    cached_next: Arc<Mutex<HashMap<String, (String, u32)>>>,
}

pub(super) struct ReservedPath {
    path: PathBuf,
    key: String,
    in_flight: Arc<Mutex<HashSet<String>>>,
}

impl ReservedPath {
    pub(super) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for ReservedPath {
    fn drop(&mut self) {
        // Igual que en reserve: un mutex envenenado no deja la clave trabada para siempre.
        let mut set = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
        set.remove(&self.key);
    }
}

/// Sin juego next_stem usa "ClipEz" (constante NO_GAME de library, privada ahí); la repetimos acá para que la
/// clave de caché coincida. Si cambiara en library, el primer escaneo por clave lo resuelve igual.
const NO_GAME_FALLBACK: &str = "ClipEz";

fn path_key(p: &Path) -> String {
    p.to_string_lossy().to_lowercase()
}

impl StemReserver {
    pub(super) fn reserve(&self, dir: &Path, game: Option<&str>) -> ReservedPath {
        // Clave de caché: la carpeta y el juego normalizado igual que next_stem (clean_name + "ClipEz" si
        // queda vacío, en minúsculas). Así "VALORANT", "valorant" y "VALORANT " comparten una sola entrada
        // y pagan un único escaneo inicial.
        let who_key = game
            .map(clean_name)
            .filter(|g| !g.is_empty())
            .unwrap_or_else(|| NO_GAME_FALLBACK.into())
            .to_lowercase();
        let cache_key = format!("{}|{}", path_key(dir), who_key);
        let mut set = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
        let mut cache = self.cached_next.lock().unwrap_or_else(|e| e.into_inner());
        // Primera reserva para esta clave: escanea la carpeta una vez (next_stem) y cachea el resultado.
        let (who, mut n) = match cache.entry(cache_key.clone()) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.get().clone(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                let base = next_stem(dir, game);
                let parsed = base
                    .rsplit_once(' ')
                    .and_then(|(w, num)| num.parse::<u32>().ok().map(|n| (w.to_string(), n)))
                    .unwrap_or((base, 1));
                entry.insert(parsed.clone());
                parsed
            }
        };
        loop {
            let candidate = dir.join(format!("{who} {n}.mp4"));
            let key = path_key(&candidate);
            if !set.contains(&key) && !candidate.exists() {
                set.insert(key.clone());
                // El siguiente guardado arranca desde acá; si un archivo externo ocupa el número, el
                // ciclo de abajo ya avanzó y la caché queda en el número libre que siguió.
                cache.insert(cache_key, (who, n + 1));
                return ReservedPath { path: candidate, key, in_flight: Arc::clone(&self.in_flight) };
            }
            n += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("clippy-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn hidden_reason_for_exclusive_full_screen_is_localized_and_mentions_borderless() {
        crate::i18n::set(crate::i18n::Language::Es);
        let msg = Why::Exclusive.reason(Some("ACOrigins"));
        assert!(msg.starts_with("ACOrigins está en pantalla completa exclusiva"), "{msg}");
        assert!(msg.contains("sin bordes"), "{msg}");
        let no_game = Why::Unknown.reason(None);
        assert!(no_game.starts_with("Windows no le muestra el juego"), "{no_game}");
    }

    #[test]
    fn stem_reserver_assigns_distinct_names_before_files_exist() {
        let dir = temp_dir("stem-distinct");
        let reserver = StemReserver::default();

        let first = reserver.reserve(&dir, Some("VALORANT"));
        let second = reserver.reserve(&dir, Some("VALORANT"));
        let no_game_1 = reserver.reserve(&dir, None);
        let no_game_2 = reserver.reserve(&dir, None);

        assert_eq!(first.path().file_name().unwrap(), "VALORANT 1.mp4");
        assert_eq!(second.path().file_name().unwrap(), "VALORANT 2.mp4");
        assert_eq!(no_game_1.path().file_name().unwrap(), "ClipEz 1.mp4");
        assert_eq!(no_game_2.path().file_name().unwrap(), "ClipEz 2.mp4");

        drop((first, second, no_game_1, no_game_2));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stem_reserver_skips_existing_and_releases_on_drop() {
        let dir = temp_dir("stem-release");
        std::fs::write(dir.join("VALORANT 1.mp4"), b"existing").unwrap();
        let reserver = StemReserver::default();

        let r2 = reserver.reserve(&dir, Some("VALORANT"));
        let r3 = reserver.reserve(&dir, Some("VALORANT"));
        assert_eq!(r2.path().file_name().unwrap(), "VALORANT 2.mp4");
        assert_eq!(r3.path().file_name().unwrap(), "VALORANT 3.mp4");

        std::fs::write(r2.path(), b"written").unwrap();
        drop(r2);
        let r4 = reserver.reserve(&dir, Some("VALORANT"));
        assert_eq!(r4.path().file_name().unwrap(), "VALORANT 4.mp4");

        drop(r3);
        // Con la caché el próximo número ya avanzó a 5 (monotónica por sesión), así que el 3 liberado
        // no se reutiliza hasta el próximo escaneo (primera reserva de una sesión nueva).
        let r3_again = reserver.reserve(&dir, Some("VALORANT"));
        assert_eq!(r3_again.path().file_name().unwrap(), "VALORANT 5.mp4");

        drop((r4, r3_again));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stem_reserver_skips_external_file_colliding_with_cached_number() {
        let dir = temp_dir("stem-external");
        let reserver = StemReserver::default();

        // Primera reserva: escanea (carpeta vacía) y cachea que el próximo es el 2.
        let first = reserver.reserve(&dir, Some("VALORANT"));
        assert_eq!(first.path().file_name().unwrap(), "VALORANT 1.mp4");

        // Un archivo creado de afuera (otro programa, un guardado anterior) ocupa el número cacheado.
        std::fs::write(dir.join("VALORANT 2.mp4"), b"external").unwrap();

        drop(first);
        // Debe saltar el 2 ocupado y actualizar la caché al siguiente libre.
        let second = reserver.reserve(&dir, Some("VALORANT"));
        assert_eq!(second.path().file_name().unwrap(), "VALORANT 3.mp4");

        // La caché quedó en 4: el siguiente sigue la secuencia sin reescanear.
        let third = reserver.reserve(&dir, Some("VALORANT"));
        assert_eq!(third.path().file_name().unwrap(), "VALORANT 4.mp4");

        drop((second, third));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stem_reserver_consecutive_reserves_keep_numbering_without_rescan() {
        let dir = temp_dir("stem-consecutive");
        // Archivos previos de otra sesión: el primer escaneo tiene que arrancar después del último.
        for n in 1..=3 {
            std::fs::write(dir.join(format!("VALORANT {n}.mp4")), b"old").unwrap();
        }
        let reserver = StemReserver::default();

        let reserved: Vec<ReservedPath> = (0..10).map(|_| reserver.reserve(&dir, Some("VALORANT"))).collect();
        for (i, r) in reserved.iter().enumerate() {
            let expected = format!("VALORANT {}.mp4", i + 4);
            assert_eq!(r.path().file_name().unwrap(), expected.as_str(), "reserva {i}");
        }

        // Todos siguen reservados en vuelo: ninguna reserva repite nombre.
        let names: HashSet<_> = reserved.iter().map(|r| r.path().to_string_lossy().to_lowercase()).collect();
        assert_eq!(names.len(), 10);

        drop(reserved);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stem_reserver_shares_cache_for_same_game_different_case() {
        let dir = temp_dir("stem-case");
        let reserver = StemReserver::default();

        // "VALORANT", "valorant" y "VALORANT " son el mismo juego para next_stem: comparten caché y la
        // secuencia no repite nombres entre reservas alternadas.
        let games = ["VALORANT", "valorant", "VALORANT "];
        let reserved: Vec<ReservedPath> = games.iter().cycle().take(6).map(|g| reserver.reserve(&dir, Some(g))).collect();
        let names: HashSet<_> = reserved.iter().map(|r| r.path().to_string_lossy().to_lowercase()).collect();
        assert_eq!(names.len(), 6);
        for (i, r) in reserved.iter().enumerate() {
            assert_eq!(r.path().file_name().unwrap(), format!("VALORANT {}.mp4", i + 1).as_str(), "reserva {i}");
        }

        drop(reserved);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stem_reserver_concurrent_reserves_never_repeat_names() {
        let dir = temp_dir("stem-concurrent");
        let reserver = StemReserver::default();
        let dir2 = dir.clone();
        let dir3 = dir.clone();

        // Dos hilos reservando contra la misma carpeta con el mismo StemReserver: 20 nombres cada uno,
        // ninguno repetido. Cada hilo retiene sus reservas vivas hasta el final (como hace el flujo real
        // mientras el hilo escritor no terminó): así in_flight garantiza unicidad sin archivos en disco.
        let reserver1 = reserver.clone();
        let reserver2 = reserver.clone();
        let h1 = std::thread::spawn(move || {
            (0..20).map(|_| reserver1.reserve(&dir2, Some("VALORANT"))).collect::<Vec<ReservedPath>>()
        });
        let h2 = std::thread::spawn(move || {
            (0..20).map(|_| reserver2.reserve(&dir3, Some("VALORANT"))).collect::<Vec<ReservedPath>>()
        });
        let (a, b) = (h1.join().unwrap(), h2.join().unwrap());
        let all = a.iter().chain(b.iter()).map(|r| r.path().to_string_lossy().to_lowercase()).collect::<HashSet<_>>();
        assert_eq!(all.len(), 40, "nombres repetidos entre hilos");

        drop((a, b));

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn make_last(pressed_at: Instant, start_sec: i64, state: WriteState, extended: bool) -> LastSave {
        LastSave {
            id: 1,
            pressed_at,
            start: start_sec * 10_000_000,
            path: PathBuf::from("C:\\clips\\VALORANT 1.mp4"),
            dir: PathBuf::from("C:\\clips"),
            game: Some("VALORANT".into()),
            extended,
            state,
        }
    }

    #[test]
    fn decide_save_extends_within_window_from_minus_10s_to_second_press() {
        let t1 = Instant::now();
        let t2 = t1 + Duration::from_secs(4);
        let last = make_last(t1, 30, WriteState::DoneOk, false);
        let kfs: Vec<i64> = (0..=65).map(|s| s * 10_000_000).collect();
        let dec = decide_save(true, false, 30, 600, t2, Path::new("C:\\clips"), Some("VALORANT"), Some(&last), &kfs, 64 * 10_000_000);
        assert_eq!(dec, SaveDecision::Extend { want_start: 20 * 10_000_000, defer: false });
    }

    #[test]
    fn decide_save_defers_snapshot_when_first_is_still_writing() {
        let t1 = Instant::now();
        let t2 = t1 + Duration::from_secs(2);
        let last = make_last(t1, 30, WriteState::Writing, false);
        let kfs: Vec<i64> = (0..=65).map(|s| s * 10_000_000).collect();
        let dec = decide_save(true, false, 30, 600, t2, Path::new("C:\\clips"), Some("VALORANT"), Some(&last), &kfs, 62 * 10_000_000);
        assert_eq!(dec, SaveDecision::Extend { want_start: 20 * 10_000_000, defer: true });
    }

    #[test]
    fn decide_save_third_press_is_new_clip() {
        let t1 = Instant::now();
        let t3 = t1 + Duration::from_secs(6);
        let last = make_last(t1, 30, WriteState::DoneOk, true);
        let kfs: Vec<i64> = (0..=70).map(|s| s * 10_000_000).collect();
        let dec = decide_save(true, false, 30, 600, t3, Path::new("C:\\clips"), Some("VALORANT"), Some(&last), &kfs, 66 * 10_000_000);
        assert_eq!(dec, SaveDecision::NewClip);
    }

    #[test]
    fn decide_save_exceeding_max_seconds_saves_new_clip_without_touching_first() {
        let t1 = Instant::now();
        let t2 = t1 + Duration::from_secs(5);
        // Caso 1: seconds ya está al límite de max_seconds (600 + 10 > 600).
        let last = make_last(t1, 30, WriteState::DoneOk, false);
        let kfs: Vec<i64> = (0..=70).map(|s| s * 10_000_000).collect();
        assert_eq!(
            decide_save(true, false, 600, 600, t2, Path::new("C:\\clips"), Some("VALORANT"), Some(&last), &kfs, 65 * 10_000_000),
            SaveDecision::NewClip
        );
        // Caso 2: seconds = 585, max_seconds = 600, pero duración real con +10 s y +8 s de separación = 603 s > 600 s.
        let last2 = make_last(t1, 20, WriteState::DoneOk, false);
        let kfs2: Vec<i64> = (0..=620).map(|s| s * 10_000_000).collect();
        assert_eq!(
            decide_save(true, false, 585, 600, t1 + Duration::from_secs(8), Path::new("C:\\clips"), Some("VALORANT"), Some(&last2), &kfs2, 613 * 10_000_000),
            SaveDecision::NewClip
        );
    }

    #[test]
    fn decide_save_respects_flag_window_game_dir_and_error() {
        let t1 = Instant::now();
        let t2 = t1 + Duration::from_secs(3);
        let last = make_last(t1, 30, WriteState::DoneOk, false);
        let kfs: Vec<i64> = (0..=65).map(|s| s * 10_000_000).collect();
        // Flag apagado.
        assert_eq!(decide_save(false, false, 30, 600, t2, Path::new("C:\\clips"), Some("VALORANT"), Some(&last), &kfs, 63 * 10_000_000), SaveDecision::NewClip);
        // Ventana vencida (> 10 s).
        assert_eq!(decide_save(true, false, 30, 600, t1 + Duration::from_secs(11), Path::new("C:\\clips"), Some("VALORANT"), Some(&last), &kfs, 71 * 10_000_000), SaveDecision::NewClip);
        // Cambió el juego.
        assert_eq!(decide_save(true, false, 30, 600, t2, Path::new("C:\\clips"), Some("CS2"), Some(&last), &kfs, 63 * 10_000_000), SaveDecision::NewClip);
        // Cambió la carpeta.
        assert_eq!(decide_save(true, false, 30, 600, t2, Path::new("C:\\other"), Some("VALORANT"), Some(&last), &kfs, 63 * 10_000_000), SaveDecision::NewClip);
        // El primero falló al escribir.
        let failed = make_last(t1, 30, WriteState::DoneErr, false);
        assert_eq!(decide_save(true, false, 30, 600, t2, Path::new("C:\\clips"), Some("VALORANT"), Some(&failed), &kfs, 63 * 10_000_000), SaveDecision::NewClip);
    }

    #[test]
    fn buffer_retention_matches_flag_and_caps_at_max_seconds() {
        let mut cfg = Config::default();
        cfg.seconds = 30;
        cfg.reach_back_enabled = false;
        assert_eq!(cfg.buffer_seconds(), 30);

        cfg.reach_back_enabled = true;
        assert_eq!(cfg.buffer_seconds(), (30 + 20).min(cfg.max_seconds()));

        cfg.seconds = cfg.max_seconds();
        assert_eq!(cfg.buffer_seconds(), cfg.max_seconds());

        cfg.seconds = cfg.max_seconds().saturating_sub(5);
        assert_eq!(cfg.buffer_seconds(), cfg.max_seconds());
    }

    #[test]
    fn decide_save_does_not_overwrite_pending_reach_back() {
        let t1 = Instant::now();
        let t2 = t1 + Duration::from_secs(2);
        let last = make_last(t1, 30, WriteState::DoneOk, false);
        let kfs: Vec<i64> = (0..=65).map(|s| s * 10_000_000).collect();
        assert_eq!(
            decide_save(true, true, 30, 600, t2, Path::new("C:\\clips"), Some("VALORANT"), Some(&last), &kfs, 62 * 10_000_000),
            SaveDecision::NewClip
        );
    }

    #[test]
    fn decide_save_rejects_when_earliest_keyframe_is_after_first_start() {
        let t1 = Instant::now();
        let t2 = t1 + Duration::from_secs(3);
        let last = make_last(t1, 30, WriteState::DoneOk, false);
        // El buffer recortó y el primer keyframe disponible está en 32 s (> 30 s del inicio del 1.º).
        let kfs: Vec<i64> = (32..=65).map(|s| s * 10_000_000).collect();
        assert_eq!(
            decide_save(true, false, 30, 600, t2, Path::new("C:\\clips"), Some("VALORANT"), Some(&last), &kfs, 63 * 10_000_000),
            SaveDecision::NewClip
        );
    }

    #[test]
    fn pending_guard_flushes_on_early_error_and_restart_exits() {
        struct DummyPending(u64);
        impl PendingItem for DummyPending {
            fn first_id(&self) -> u64 {
                self.0
            }
        }

        // Caso 1: salida por error con `?`.
        let (tx, rx) = mpsc::channel();
        let flushed = Arc::new(Mutex::new(None::<(u64, bool)>));
        let flushed_c = Arc::clone(&flushed);
        let run_err = || -> Result<()> {
            let mut guard = PendingGuard::new(rx, move |p: DummyPending, ok| {
                *flushed_c.lock().unwrap() = Some((p.0, ok));
            });
            guard.pending = Some(DummyPending(7));
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(30));
                let _ = tx.send(WriteDone { id: 7, ok: true });
            });
            anyhow::bail!("simulated session error");
        };
        assert!(run_err().is_err());
        assert_eq!(*flushed.lock().unwrap(), Some((7, true)));

        // Caso 2: salida por Restart/Lost.
        let (tx2, rx2) = mpsc::channel();
        let flushed2 = Arc::new(Mutex::new(None::<(u64, bool)>));
        let flushed2_c = Arc::clone(&flushed2);
        let run_restart = || -> Result<End> {
            let mut guard = PendingGuard::new(rx2, move |p: DummyPending, ok| {
                *flushed2_c.lock().unwrap() = Some((p.0, ok));
            });
            guard.pending = Some(DummyPending(9));
            let _ = tx2.send(WriteDone { id: 9, ok: false });
            Ok(End::Restart(HMONITOR::default()))
        };
        assert!(matches!(run_restart(), Ok(End::Restart(_))));
        assert_eq!(*flushed2.lock().unwrap(), Some((9, false)));
    }
}
