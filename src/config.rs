//! Configuración persistente (%APPDATA%\Clippy\config.json).

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use crate::i18n::{self, tr, Language};
use crate::log::app_dir;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::UI::Shell::{FOLDERID_Videos, SHGetKnownFolderPath, KF_FLAG_DEFAULT};

/// Qué imagen se graba. En config.json se guarda como "pantalla" / "juegos".
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
#[serde(from = "String", into = "&'static str")]
pub enum CaptureMode {
    /// Todo el monitor del juego (sin juego, el de la ventana activa).
    #[default]
    Screen,
    /// Solo el juego en pantalla completa mientras se ve (si no, negro).
    GamesOnly,
}

impl From<String> for CaptureMode {
    fn from(s: String) -> Self {
        if s == "juegos" {
            CaptureMode::GamesOnly
        } else {
            CaptureMode::Screen
        }
    }
}

impl From<CaptureMode> for &'static str {
    fn from(m: CaptureMode) -> Self {
        match m {
            CaptureMode::Screen => "pantalla",
            CaptureMode::GamesOnly => "juegos",
        }
    }
}

/// Con qué codificador se graba. En config.json se guarda como "h264" / "av1".
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
#[serde(from = "String", into = "&'static str")]
pub enum Codec {
    /// El de siempre: se reproduce en cualquier PC, celular, Discord o WhatsApp.
    #[default]
    H264,
    /// HEVC por hardware: pesa menos que H.264 (para reproducirlo puede hacer falta su extensión).
    Hevc,
    /// AV1 por hardware: mismo video pesa bastante menos. Si la placa no tiene, graba H.264.
    Av1,
}

impl From<String> for Codec {
    fn from(s: String) -> Self {
        match s.as_str() {
            "av1" => Codec::Av1,
            "hevc" => Codec::Hevc,
            _ => Codec::H264,
        }
    }
}

impl From<Codec> for &'static str {
    fn from(c: Codec) -> Self {
        match c {
            Codec::H264 => "h264",
            Codec::Hevc => "hevc",
            Codec::Av1 => "av1",
        }
    }
}

/// Con H.265 se codifica a este porcentaje de los Mbps de la calidad elegida: la misma imagen que H.264.
const HEVC_PERCENT: u32 = 65;
/// Con AV1 igual (de fábrica la eficiencia de AV1 es algo mejor que la de HEVC; validar con tools/medir.ps1).
const AV1_PERCENT: u32 = 60;

impl Codec {
    pub fn label(self) -> &'static str {
        match self {
            Codec::H264 => "H.264",
            Codec::Hevc => "HEVC",
            Codec::Av1 => "AV1",
        }
    }

    /// Bitrate (bits por segundo) para la calidad elegida en Mbps.
    pub fn bitrate(self, quality_mbps: u32) -> u32 {
        let percent = match self {
            Codec::H264 => 100,
            Codec::Hevc => HEVC_PERCENT,
            Codec::Av1 => AV1_PERCENT,
        };
        quality_mbps * percent * 10_000
    }
}

/// Duración del clip que se puede elegir. El máximo real de cada PC sale de su RAM (`max_seconds`).
pub const MIN_SECONDS: u32 = 5;
pub const MAX_SECONDS: u32 = 600;
/// Segundos hacia atrás que suma la doble pulsación de guardar (reach-back).
pub const REACH_BACK_SECS: u32 = 10;
/// Ventana (en segundos) tras guardar un clip en la que una segunda pulsación lo extiende.
pub const REACH_BACK_WINDOW_SECS: u32 = 10;
/// Parte de la RAM total que puede ocupar el buffer en el peor caso (1/4).
const RAM_SHARE: u64 = 4;
/// Audio en crudo de cada canal en el buffer (bytes por segundo).
const AUDIO_BYTES_PER_SEC: u64 = 192_000;
/// Calidad de video (Mbps) que se puede elegir a mano en "Personalizada".
pub const MIN_MBPS: u32 = 5;
pub const MAX_MBPS: u32 = 150;
/// Resoluciones del clip que se pueden elegir (lado corto en px; 0 = como el monitor).
pub const RESOLUTIONS: [u32; 4] = [0, 1440, 1080, 720];

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
#[serde(default)]
pub struct Config {
    pub enabled: bool,
    pub output_dir: PathBuf,
    pub seconds: u32,
    /// Si se aprieta guardar de nuevo dentro de 10 s, extiende el clip 10 s hacia atrás y hasta la segunda pulsación.
    pub reach_back_enabled: bool,
    pub hotkey_vk: u32,
    /// MOD_ALT = 1, MOD_CONTROL = 2, MOD_SHIFT = 4
    pub hotkey_mods: u32,
    pub fps: u32,
    pub bitrate_mbps: u32,
    /// Codificador de video: H.264 (el de siempre) o AV1 por hardware (clips más livianos).
    pub codec: Codec,
    /// Lado corto del video en px (720, 1080, 1440), con la forma del monitor y sin pasar de su resolución; 0 = la del
    /// monitor.
    pub resolution: u32,
    /// Monitor que se graba ("\\.\DISPLAY2", como lo nombra Windows); vacío = automático (el del juego o el
    /// de la ventana activa). Si ese monitor no está conectado, también automático.
    pub monitor: String,
    /// Segunda grabación en otro monitor (la "cámara" para editar encima), desactivada por defecto: apagada no
    /// consume nada.
    pub secondary_enabled: bool,
    /// Monitor de la segunda grabación; vacío = otro monitor distinto al principal si hay 2 o más conectados.
    pub secondary_monitor: String,
    /// Cuadros por segundo de la segunda grabación (30 o 60): más bajos que los de la principal porque no es
    /// la que se publica, y así la placa no lo nota.
    pub secondary_fps: u32,
    /// Audio del juego (el proceso en pantalla completa que se detecta solo, ver `game`).
    pub game_audio: bool,
    pub game_volume: u32,
    /// Audio del escritorio (todo lo demás: Discord, música, etc.).
    pub desktop_audio: bool,
    pub desktop_volume: u32,
    /// Micrófono (apagado por defecto). `mic_device` vacío = el predeterminado de Windows.
    pub mic_audio: bool,
    pub mic_volume: u32,
    pub mic_device: String,
    pub capture_mode: CaptureMode,
    /// Dibujar el cursor del mouse en el video (apagado por defecto; ver `cursor_on`).
    pub cursor: bool,
    pub sound_on_save: bool,
    /// Notificación de Windows con cada clip guardado (un clic la abre en el editor).
    pub notify_on_save: bool,
    /// Atajo global para pausar/reanudar la grabación (vk 0 = sin asignar).
    pub toggle_vk: u32,
    pub toggle_mods: u32,
    /// Atajo global para abrir el editor (vk 0 = sin asignar).
    pub editor_vk: u32,
    pub editor_mods: u32,
    /// Atajo global para abrir la carpeta de clips (vk 0 = sin asignar).
    pub folder_vk: u32,
    pub folder_mods: u32,
    /// Idioma de la interfaz ("auto" = el de Windows).
    pub language: Language,
}

/// Atajos globales: funcionan en cualquier momento, incluso dentro del juego.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GlobalAction {
    SaveClip,
    ToggleRecording,
    OpenEditor,
    OpenFolder,
}

impl GlobalAction {
    pub const ALL: [GlobalAction; 4] =
        [GlobalAction::SaveClip, GlobalAction::ToggleRecording, GlobalAction::OpenEditor, GlobalAction::OpenFolder];

    /// Id para RegisterHotKey / WM_HOTKEY.
    pub fn id(self) -> i32 {
        self as i32 + 1
    }

    pub fn from_id(id: i32) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.id() == id)
    }

    pub fn label(self) -> &'static str {
        match self {
            GlobalAction::SaveClip => tr!("Guardar clip", "Save clip", "Salvar clipe"),
            GlobalAction::ToggleRecording => tr!("Pausar / reanudar grabación", "Pause / resume recording", "Pausar / retomar gravação"),
            GlobalAction::OpenEditor => tr!("Abrir el editor", "Open the editor", "Abrir o editor"),
            GlobalAction::OpenFolder => tr!("Abrir la carpeta de clips", "Open the clips folder", "Abrir a pasta de clipes"),
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: true,
            output_dir: default_output_dir(),
            seconds: 30,
            reach_back_enabled: true,
            hotkey_vk: 0x78, // F9
            hotkey_mods: 0,
            fps: 60,
            bitrate_mbps: 30, // "Media"
            codec: Codec::H264,
            resolution: 0,
            game_audio: true,
            game_volume: 100,
            desktop_audio: true,
            desktop_volume: 100,
            mic_audio: false,
            mic_volume: 100,
            mic_device: String::new(),
            capture_mode: CaptureMode::Screen,
            cursor: false,
            sound_on_save: true,
            notify_on_save: true,
            toggle_vk: 0,
            toggle_mods: 0,
            editor_vk: 0,
            editor_mods: 0,
            folder_vk: 0,
            folder_mods: 0,
            language: Language::Auto,
            monitor: String::new(),
            secondary_enabled: false,
            secondary_monitor: String::new(),
            secondary_fps: 30,
        }
    }
}

/// `full` achicado sin deformar (en pares) para que el lado corto no pase de `short`.
pub fn fit_short(full: (u32, u32), short: u32) -> (u32, u32) {
    let s = full.0.min(full.1);
    if short >= s {
        return full;
    }
    let k = |x: u32| ((x as u64 * short as u64 / s as u64) as u32).max(2) & !1;
    (k(full.0), k(full.1))
}

impl Config {
    /// Valores que obligan a reiniciar la captura de video si cambian (se pierde el buffer). El monitor también:
    /// así el video toma la resolución del monitor elegido (la captura lo sigue en la Fase 2).
    ///
    /// La grabación secundaria NO va acá: en la Fase 2 el hilo de grabación arranca y tira su propia captura,
    /// así que los cambios de `secondary_*` se aplican reiniciando la grabación entera (mismo mecanismo que
    /// `video_params`, con una comparación aparte sobre `secondary_enabled`, `secondary_monitor` y
    /// `secondary_fps`).
    pub fn video_params(&self) -> (bool, u32, u32, u32, Codec, String) {
        (
            self.enabled,
            self.fps,
            self.bitrate_mbps,
            self.resolution,
            self.codec,
            self.monitor.clone(),
        )
    }

    /// Valores de la segunda pantalla que obligan a reiniciar la grabación si cambian en caliente: la secundaria
    /// se crea al arrancar la sesión, así que encenderla, apagarla, moverla de monitor o cambiarle los cuadros
    /// vale lo mismo que cambiar el monitor principal.
    pub fn secondary_params(&self) -> (bool, String, u32) {
        (self.secondary_enabled, self.secondary_monitor.clone(), self.secondary_fps)
    }

    /// Tamaño del video (pares) para un monitor que se grabaría a `full`, con la resolución elegida.
    pub fn video_size(&self, full: (u32, u32)) -> (u32, u32) {
        match self.resolution {
            0 => full,
            r => fit_short(full, r),
        }
    }

    /// El cursor va solo con "Toda la pantalla" ("Solo juegos" graba el juego); con un juego detectado, tampoco
    /// (lo decide la grabadora).
    pub fn cursor_on(&self) -> bool {
        self.cursor && self.capture_mode == CaptureMode::Screen
    }

    pub fn audio_on(&self) -> bool {
        self.game_audio || self.desktop_audio || self.mic_audio
    }

    pub fn sanitize(&mut self) {
        if !matches!(self.fps, 30 | 60 | 120 | 200 | 240) {
            self.fps = 60;
        }
        self.bitrate_mbps = self.bitrate_mbps.clamp(MIN_MBPS, MAX_MBPS);
        self.seconds = self.seconds.clamp(MIN_SECONDS, self.max_seconds());
        if !RESOLUTIONS.contains(&self.resolution) {
            self.resolution = 0;
        }
        self.game_volume = self.game_volume.min(100);
        self.desktop_volume = self.desktop_volume.min(100);
        self.mic_volume = self.mic_volume.min(200);
        if self.output_dir.as_os_str().is_empty() {
            self.output_dir = default_output_dir();
        }
        if self.hotkey_vk == 0 || self.hotkey_vk > 0xFE {
            self.hotkey_vk = 0x78;
        }
        self.hotkey_mods &= 0x7;
        self.toggle_mods &= 0x7;
        for a in GlobalAction::ALL {
            if a == GlobalAction::SaveClip {
                continue;
            }
            let (vk, mods) = self.hotkey_mut(a);
            *mods &= 0x7;
            if *vk > 0xFE {
                *vk = 0;
            }
        }
    }

    /// Tecla (vk, mods) de un atajo global; vk 0 = sin asignar.
    pub fn hotkey(&self, a: GlobalAction) -> (u32, u32) {
        match a {
            GlobalAction::SaveClip => (self.hotkey_vk, self.hotkey_mods),
            GlobalAction::ToggleRecording => (self.toggle_vk, self.toggle_mods),
            GlobalAction::OpenEditor => (self.editor_vk, self.editor_mods),
            GlobalAction::OpenFolder => (self.folder_vk, self.folder_mods),
        }
    }

    /// RAM aproximada mientras graba (MB), como la muestra el Administrador de tareas: la app en sí
    /// (unos 40 MB), el audio en crudo y el video. El encoder casi nunca llega al bitrate elegido
    /// (solo con mucho movimiento), así que se cuenta una décima parte: da un número realista, no el máximo.
    pub fn typical_ram_mb(&self) -> u32 {
        let channels = self.game_audio as u32 + self.desktop_audio as u32 + self.mic_audio as u32;
        let audio = channels * self.seconds * (AUDIO_BYTES_PER_SEC / 1000) as u32 / 1000;
        // A más cuadros por segundo, más se acerca el encoder al bitrate elegido (menos margen se descuenta).
        let frac = match self.fps {
            240 => 5,
            200 => 6,
            120 => 7,
            _ => 10,
        };
        let video = self.bitrate_mbps * self.seconds / 8 / frac;
        (40 + audio + video).div_ceil(10) * 10
    }

    /// Duración máxima del clip en esta PC con la calidad elegida (múltiplo de 5 s): aunque el video
    /// llegue al bitrate completo (todo en movimiento), el buffer no pasa de un cuarto de la RAM.
    /// Segundos que mantiene el buffer en RAM: con reach-back encendido, guarda margen para poder retroceder 10 s
    /// durante toda la ventana de 10 s, sin pasar nunca de max_seconds. Apagado, es idéntico a seconds.
    pub fn buffer_seconds(&self) -> u32 {
        if self.reach_back_enabled {
            self.seconds.saturating_add(REACH_BACK_SECS + REACH_BACK_WINDOW_SECS).min(self.max_seconds())
        } else {
            self.seconds
        }
    }

    pub fn max_seconds(&self) -> u32 {
        // Se cuentan los tres canales de audio: así prender el micrófono no recorta la duración.
        let per_sec = self.bitrate_mbps as u64 * 125_000 + 3 * AUDIO_BYTES_PER_SEC;
        let secs = (total_ram() / RAM_SHARE / per_sec).min(MAX_SECONDS as u64) as u32;
        (secs / 5 * 5).max(MIN_SECONDS)
    }

    pub fn hotkey_mut(&mut self, a: GlobalAction) -> (&mut u32, &mut u32) {
        match a {
            GlobalAction::SaveClip => (&mut self.hotkey_vk, &mut self.hotkey_mods),
            GlobalAction::ToggleRecording => (&mut self.toggle_vk, &mut self.toggle_mods),
            GlobalAction::OpenEditor => (&mut self.editor_vk, &mut self.editor_mods),
            GlobalAction::OpenFolder => (&mut self.folder_vk, &mut self.folder_mods),
        }
    }
}

/// RAM física total (bytes). Si Windows no contesta, se asume una PC de 8 GB.
fn total_ram() -> u64 {
    static RAM: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *RAM.get_or_init(|| {
        let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        match unsafe { GlobalMemoryStatusEx(&mut m) } {
            Ok(()) if m.ullTotalPhys > 0 => m.ullTotalPhys,
            _ => 8 << 30,
        }
    })
}

const FILE: &str = "config.json";

pub fn config_path() -> PathBuf {
    app_dir().join(FILE)
}

pub fn exists() -> bool {
    config_path().exists()
}

/// Lee config.json y aplica su idioma a este proceso (así cada ventana y la bandeja lo siguen al recargar).
pub fn load() -> Config {
    let mut cfg: Config = std::fs::read_to_string(config_path())
        .ok()
        .and_then(|s| serde_json::from_str(s.trim_start_matches('\u{feff}')).ok())
        .unwrap_or_default();
    cfg.sanitize();
    i18n::set(cfg.language);
    cfg
}

pub fn save(cfg: &Config) -> std::io::Result<()> {
    crate::log::write_file(FILE, &serde_json::to_string_pretty(cfg).unwrap_or_default())
}

pub fn config_mtime() -> Option<std::time::SystemTime> {
    std::fs::metadata(config_path()).and_then(|m| m.modified()).ok()
}

fn default_output_dir() -> PathBuf {
    unsafe {
        if let Ok(p) = SHGetKnownFolderPath(&FOLDERID_Videos, KF_FLAG_DEFAULT, HANDLE::default()) {
            let s = p.to_string().ok();
            CoTaskMemFree(Some(p.0 as *const _));
            if let Some(s) = s {
                return PathBuf::from(s).join("Clippy");
            }
        }
    }
    std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join("Videos")
        .join("Clippy")
}
