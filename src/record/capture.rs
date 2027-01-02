//! Captura de un monitor con DXGI Desktop Duplication. Cuál monitor lo decide `recorder`
//! (el del juego o, si no hay juego, el de la ventana activa) y se puede cambiar sin cortar el buffer.
//! La imagen nunca sale de la GPU: se copia a una textura propia y listo.
//! No se inyecta nada en el juego (compatible con anticheats como Vanguard).

use anyhow::{anyhow, Result};
use windows::core::Interface;
use windows::Win32::Foundation::{HMODULE, LUID, POINT};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_MODE_ROTATION, DXGI_MODE_ROTATION_ROTATE270, DXGI_MODE_ROTATION_ROTATE90};
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::{MonitorFromPoint, HMONITOR, MONITOR_DEFAULTTOPRIMARY};

use super::clock::{now_100ns, qpc_to_100ns};
use super::cursor::Cursor;
use super::hdr::{self, ToSdr};
use super::screen::{self, wide};
use super::wgc::Wgc;
use crate::i18n::tr;
use crate::log::log;

/// Una duplicación que no se pudo abrir se reintenta enseguida durante `QUICK_FOR` (un juego que cambia el modo
/// de video al entrar en pantalla completa la corta un segundo) y después cada 5 s (100 ns).
const QUICK_RETRY: i64 = 2_500_000;
const QUICK_FOR: i64 = 30_000_000;
const RETRY: i64 = 50_000_000;

/// Un juego adelante manda imágenes todo el tiempo: si pasa esto sin ninguna nueva, la captura quedó trabada (100 ns).
const STALL: i64 = 50_000_000;
/// Imágenes nuevas que tiene que haber recibido una sesión para darla por andando (2 s a 60 fps).
const WORKED: u32 = 120;
/// Con HDR, cada cuánto se vuelve a leer el "Brillo del contenido SDR" (100 ns).
const WHITE_EVERY: i64 = 20_000_000;

/// Qué hizo `Capture::aim`.
pub enum Aim {
    /// Sigue igual (ya era ese monitor, o no se puede cambiar sin reiniciar y no hacía falta).
    Same,
    Switched,
    /// Hay que reiniciar la captura: el monitor está en otra GPU o el video tiene que tomar su resolución.
    Restart,
    /// Se perdió la placa al abrir ese monitor: hay que volver a empezar grabando este (el de antes).
    Lost(HMONITOR),
}

/// Se perdió la placa de video (reinicio del driver, cuelgue, placa desconectada): ese dispositivo no vuelve y la
/// sesión empieza de nuevo con otro. El motivo ya quedó en el log; no llega a la pantalla.
#[derive(Debug)]
pub struct DeviceLost;

impl std::fmt::Display for DeviceLost {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("se perdió la placa de video")
    }
}

impl std::error::Error for DeviceLost {}

/// Última imagen del monitor (BGRA, sin rotar), en la GPU.
pub struct Frame {
    pub tex: ID3D11Texture2D,
    pub rotation: DXGI_MODE_ROTATION,
    /// La forma con la que se ve en el monitor (ya girada): la del panel si Windows la estira
    /// (resolución estirada), si no la de la imagen.
    pub shape: (u32, u32),
}

/// Un monitor visto desde una GPU.
struct Output {
    monitor: HMONITOR,
    output: IDXGIOutput1,
    name: String,
    /// Tamaño del video para este monitor (ver `outputs`).
    width: u32,
    height: u32,
}

pub struct Capture {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    pub luid: LUID,
    /// Tamaño del video, fijo durante la sesión (antes de achicarlo según los ajustes): otro monitor
    /// se escala adentro sin deformarse.
    pub width: u32,
    pub height: u32,
    /// Es una textura nueva cuando cambia el tamaño o la rotación de la imagen.
    pub latest: Option<Frame>,
    adapter: IDXGIAdapter1,
    gpu: String,
    out: Output,
    dup: Option<IDXGIOutputDuplication>,
    rotation: DXGI_MODE_ROTATION,
    /// La forma del panel si Windows estira la imagen hasta llenarlo (None si la encaja con bandas o no se sabe).
    stretch: Option<(u32, u32)>,
    retry_at: i64,
    /// Desde cuándo no abre la duplicación.
    failing_since: Option<i64>,
    /// Ya se avisó en el log que no abre (para no repetirlo cada 5 s).
    failing: bool,
    /// Último monitor que no se pudo seguir sin reiniciar (para avisarlo una sola vez).
    skipped: Option<HMONITOR>,
    /// Monitores que hicieron perder la placa al pasar a ellos: no se vuelven a probar.
    lost_on: Vec<HMONITOR>,
    /// Imágenes nuevas recibidas en la sesión (hasta `WORKED`), cuándo llegó la última y cuántas veces se perdió
    /// la duplicación desde entonces.
    new_frames: u32,
    last_new: i64,
    dup_lost: u32,
    /// Se pidió el cursor (`set_cursor`) y con qué se dibuja (None si apagado o si no se pudo preparar).
    cursor_on: bool,
    cursor: Option<Cursor>,
    /// Con el monitor en HDR, el blanco de lo SDR (ver `screen::hdr_white`) y cuándo volver a leerlo: se puede cambiar
    /// mientras graba sin que se corte la duplicación.
    white: Option<f32>,
    white_at: i64,
    to_sdr: Option<ToSdr>,
    /// Ya se anotó que no se pudo capturar en 16 bits (para no repetirlo en cada reapertura).
    hdr_failed: bool,
    /// Cuántas veces la captura volvió a dibujar algo en la imagen (el cursor cambia de lugar, se dibuja o se borra):
    /// si cambió, la última imagen que ya convirtió el encoder no es la más nueva y la imagen nueva hay que
    /// volver a convertirla, aunque lo que capturó Windows sea la misma imagen de antes.
    pub version: u64,
    /// Marca (en 100 ns) del último cuadro nuevo aceptado. La duplicación recién abierta puede mandar de nuevo la
    /// última composición que Windows hizo del escritorio (por ejemplo, el menú de un juego que ya pasó a pantalla
    /// completa): es un cuadro viejo que en el clip se ve como un parpadeo a una ventana que ya no está. Con la marca
    /// anterior a la última aceptada, o a la reapertura, se lo rechaza.
    last_present: i64,
    /// Cuándo se abrió la duplicación actual (0 = se acepta cualquier marca, como al cambiar de monitor: su último
    /// cuadro puede ser anterior a la apertura).
    opened_at: i64,
    /// La captura de Windows (WGC), el camino primario sin duplicación: None si se usa la duplicación.
    wgc: Option<Wgc>,
    /// Ya se anotó que la captura de Windows no se pudo abrir (para no repetirlo en cada reapertura).
    wgc_failed: bool,
}

impl Capture {
    /// Captura `monitor` (si no hay, ya no existe o está en `lost_on`, el principal u otro). Prueba cada GPU que lo ve:
    /// en notebooks con dos GPUs la que lo enumera primero no siempre puede duplicarlo.
    pub fn new(monitor: Option<HMONITOR>, lost_on: &[HMONITOR]) -> Result<Self> {
        #[cfg(feature = "devtools")]
        SESSIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1()? };
        let mut all = Vec::new();
        let mut i = 0;
        while let Ok(adapter) = unsafe { factory.EnumAdapters1(i) } {
            i += 1;
            all.extend(outputs(&adapter).into_iter().map(|o| (adapter.clone(), o)));
        }
        let primary = unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) };
        let usable = |m: &HMONITOR| !lost_on.contains(m) && all.iter().any(|(_, o)| o.monitor == *m);
        let want = monitor.into_iter().chain([primary]).chain(all.iter().map(|(_, o)| o.monitor)).find(usable).unwrap_or(primary);
        let mut last = anyhow!(tr!("no se encontró ningún monitor para grabar", "no monitor found to record", "nenhum monitor encontrado para gravar"));
        for (adapter, out) in all.into_iter().filter(|(_, o)| o.monitor == want) {
            let name = out.name.clone();
            match Self::open_on(adapter, out, lost_on) {
                Ok(c) => return Ok(c),
                Err(e) => {
                    log(&format!("no se pudo capturar {name}: {e}"));
                    last = e;
                }
            }
        }
        Err(last)
    }

    fn open_on(adapter: IDXGIAdapter1, out: Output, lost_on: &[HMONITOR]) -> Result<Self> {
        unsafe {
            let adesc = adapter.GetDesc1()?;
            let mut device = None;
            let mut context = None;
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            let device = device.ok_or_else(|| anyhow!("sin dispositivo D3D11"))?;
            let context = context.ok_or_else(|| anyhow!("sin contexto D3D11"))?;
            // El encoder de Media Foundation usa el mismo dispositivo desde sus propios hilos.
            if let Ok(mt) = device.cast::<ID3D11Multithread>() {
                let _ = mt.SetMultithreadProtected(true);
            }
            let mut cap = Capture {
                device,
                context,
                luid: adesc.AdapterLuid,
                width: out.width,
                height: out.height,
                latest: None,
                adapter,
                gpu: wide(&adesc.Description),
                out,
                dup: None,
                rotation: DXGI_MODE_ROTATION::default(),
                stretch: None,
                retry_at: 0,
                failing_since: None,
                failing: false,
                skipped: None,
                lost_on: lost_on.to_vec(),
                new_frames: 0,
                last_new: 0,
                dup_lost: 0,
                cursor_on: false,
                cursor: None,
                white: None,
                white_at: 0,
                to_sdr: None,
                hdr_failed: false,
                version: 0,
                last_present: 0,
                opened_at: 0,
                wgc: None,
                wgc_failed: false,
            };
            cap.open()?;
            Ok(cap)
        }
    }

    /// El monitor que se graba.
    pub fn monitor(&self) -> HMONITOR {
        self.out.monitor
    }

    /// Si desde `since` (o desde la última imagen nueva, si es después) pasaron `STALL` sin ninguna imagen nueva,
    /// cuántas veces se perdió la duplicación en ese tiempo.
    pub fn stalled(&self, now: i64, since: i64) -> Option<u32> {
        (now - self.last_new.max(since) > STALL).then_some(self.dup_lost)
    }

    /// Llegó una imagen nueva después de `t` (con el reloj de `poll`).
    pub fn got_frame_after(&self, t: i64) -> bool {
        self.last_new > t
    }

    /// La sesión llegó a capturar (si después se traba, es que algo la trabó, no que nunca anduvo).
    pub fn worked(&self) -> bool {
        self.new_frames >= WORKED
    }

    /// El modo de video del monitor cambió desde que se abrió la captura (pantalla completa exclusiva).
    /// Compara resolución y Hz actuales contra el modo guardado del escritorio: un juego que pone
    /// 1920x1080 a 60 Hz en un escritorio de 1920x1080 a 200 Hz también es exclusiva.
    pub fn mode_changed(&self) -> bool {
        match (screen::desktop_mode(&self.out.name), screen::current_mode(&self.out.name)) {
            (Some(saved), Some(now)) => saved != now,
            _ => screen::desktop(&self.out.name).is_some_and(|d| d != (self.width, self.height) && d != (self.height, self.width)),
        }
    }

    /// Llegan imágenes nuevas después de `since` y el modo de video del monitor es el del escritorio: la del
    /// juego. En la versión anterior se contaba cuántas imágenes cambian casi todo el monitor; acá alcanza
    /// con ver que la captura manda imágenes frescas y que el modo no cambió.
    pub fn flowing(&self, now: i64, since: i64) -> bool {
        now - since > STALL && self.got_frame_after(now - STALL) && !self.mode_changed()
    }

    /// "\\.\DISPLAY2 (NVIDIA GeForce RTX 2060)", para el log.
    pub fn describe(&self) -> String {
        format!("{} ({})", self.out.name, self.gpu)
    }

    /// Si se perdió la placa, por qué (`GetDeviceRemovedReason`), para el log.
    fn removed(&self) -> Option<String> {
        let code = unsafe { self.device.GetDeviceRemovedReason() }.err()?.code();
        let why = match code {
            DXGI_ERROR_DEVICE_HUNG => "se colgó con comandos de Clippy",
            DXGI_ERROR_DEVICE_REMOVED => "se desconectó la placa o se actualizó el driver",
            // Lo que reciben las apps que no la colgaron cuando Windows reinicia la placa (TDR).
            DXGI_ERROR_DEVICE_RESET => "se reinició la placa por un cuelgue o un reinicio del driver",
            DXGI_ERROR_DRIVER_INTERNAL_ERROR => "error interno del driver",
            _ => "motivo desconocido",
        };
        Some(format!("{why}, {code}"))
    }

    /// Anota que se perdió la placa (`why`, y `after`: el error que lo mostró) y devuelve `DeviceLost`.
    fn lost(&self, why: &str, after: &dyn std::fmt::Display) -> anyhow::Error {
        log(&format!("se perdió la placa de video grabando {} ({why}; {after}): se vuelve a empezar con otro dispositivo", self.describe()));
        DeviceLost.into()
    }

    /// Si `r` falló porque se perdió la placa, devuelve `DeviceLost` (la conversión y el encoder usan este dispositivo).
    pub fn check<T>(&self, r: Result<T>) -> Result<T> {
        r.map_err(|e| match self.removed() {
            Some(why) => self.lost(&why, &e),
            None => e,
        })
    }

    fn open(&mut self) -> Result<()> {
        self.dup = None;
        self.wgc = None;
        // El cuadro de la sesión anterior (si hubo) ya no sirve: la vista directa se suelta con la captura.
        if let Some(t) = &mut self.to_sdr {
            t.forget_frame();
        }
        // El filtro de marcas viejas arranca de cero con cada apertura: la marca de cada backend no se
        // compara con la del otro.
        self.last_present = 0;
        // Con HDR va derecho a la duplicación: su captura en 16 bits ya pasa a SDR; la de Windows va en 8 bits.
        // Prueba (CLIPPY_NO_WGC=1): siempre por duplicación, para comparar caminos de captura.
        if screen::hdr_white(&self.out.name).is_none() && std::env::var_os("CLIPPY_NO_WGC").is_none() {
            match self.open_wgc() {
                Ok(w) => {
                    // Con la captura de Windows el filtro es solo de monotonicidad: acepta cualquier marca.
                    self.opened_at = 0;
                    self.rotation = DXGI_MODE_ROTATION::default();
                    // El compositor manda el modo de video (1440x960 en un juego estirado): si Windows estira
                    // la imagen hasta llenar el panel, el video toma la forma del panel, como con la duplicación.
                    self.stretch = screen::all().into_iter().find(|s| s.name == self.out.name && !s.keeps_shape).map(|s| s.panel);
                    self.wgc = Some(w);
                    return Ok(());
                }
                Err(e) => {
                    if !std::mem::replace(&mut self.wgc_failed, true) {
                        log(&format!("{}: sin captura de Windows ({e}): se usa la duplicación", self.out.name));
                    }
                }
            }
        }
        let (dup, white) = match self.duplicate_hdr() {
            Some((dup, white)) => (Some(dup), Some(white)),
            None => (Some(unsafe { self.out.output.DuplicateOutput(&self.device)? }), None),
        };
        let dup = dup.unwrap();
        self.set_white(white);
        self.rotation = unsafe { dup.GetDesc() }.Rotation;
        self.dup = Some(dup);
        // Los cuadros de antes de la apertura pueden ser una composición vieja del escritorio: no aceptarlos.
        self.opened_at = now_100ns();
        if let Some(c) = &mut self.cursor {
            c.reset();
        }
        // Se vuelve a abrir cada vez que un juego cambia el modo de video: ahí se ve si se estira.
        self.stretch = screen::all().into_iter().find(|s| s.name == self.out.name && !s.keeps_shape).map(|s| s.panel);
        Ok(())
    }

    /// Abre la captura de Windows del monitor actual. El cursor lo compone Windows: se prueba con el estado
    /// que corresponde ahora, y si no se puede, no hay captura WGC.
    fn open_wgc(&mut self) -> Result<Wgc> {
        if screen::rotated(&self.out.name) {
            anyhow::bail!("el monitor está girado y la duplicación lo endereza");
        }
        let on = self.cursor_on;
        Wgc::open(self.out.monitor, &self.device, Some(on))
    }

    /// Si el monitor está en HDR, la duplicación en 16 bits y el blanco de lo SDR. None si no está en HDR o si no se pudo
    /// (se captura en 8 bits, como siempre).
    fn duplicate_hdr(&mut self) -> Option<(IDXGIOutputDuplication, f32)> {
        let white = screen::hdr_white(&self.out.name)?;
        let formats = [hdr::FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM];
        match self.out.output.cast::<IDXGIOutput5>().and_then(|o| unsafe { o.DuplicateOutput1(&self.device, 0, &formats) }) {
            Ok(dup) => Some((dup, white)),
            Err(e) => {
                if !std::mem::replace(&mut self.hdr_failed, true) {
                    log(&format!("{} está en HDR pero no se pudo capturar en 16 bits ({e}): el clip puede salir más claro", self.out.name));
                }
                None
            }
        }
    }

    /// Anota si cambió el HDR o su blanco (con HDR apagado, nada: el log queda como siempre).
    fn set_white(&mut self, white: Option<f32>) {
        if white == self.white {
            return;
        }
        match white {
            Some(w) => log(&format!("{} en HDR (contenido SDR a {:.0} nits): se captura en 16 bits y se pasa a SDR", self.out.name, w * 80.0)),
            None => {
                log(&format!("{} sin HDR", self.out.name));
                self.to_sdr = None;
            }
        }
        self.white = white;
    }

    /// Pasa a grabar `monitor`. Con `native` el video tiene que quedar a la resolución de ese
    /// monitor (el del juego): si no coincide, pide reiniciar. Sin `native`, un monitor de otra
    /// resolución se escala adentro del video y uno de otra GPU se deja pasar (reiniciar perdería el buffer).
    pub fn aim(&mut self, monitor: HMONITOR, native: bool) -> Aim {
        let same_size = |o: &Output| (o.width, o.height) == (self.width, self.height);
        if monitor == self.out.monitor && (!native || same_size(&self.out)) {
            return Aim::Same;
        }
        if self.lost_on.contains(&monitor) {
            // Ni por el juego: se volvería a perder la placa.
            return self.skip(monitor, false, "hizo perder la placa de video");
        }
        let Some(out) = outputs(&self.adapter).into_iter().find(|o| o.monitor == monitor) else {
            return self.skip(monitor, native, "está en otra GPU");
        };
        let restart = native && !same_size(&out);
        let prev = std::mem::replace(&mut self.out, out);
        // Se abre aunque haya que reiniciar: así se sabe antes si ese monitor hace perder la placa.
        match self.open() {
            Ok(()) if restart => {
                log(&format!("{} tiene otra resolución ({}x{}): reiniciando la captura", self.out.name, self.out.width, self.out.height));
                Aim::Restart
            }
            Ok(()) => {
                log(&format!("grabando {}", self.describe()));
                (self.failing, self.failing_since) = (false, None);
                self.skipped = None;
                // El último cuadro del monitor nuevo puede ser anterior a la apertura: aceptarlo igual.
                (self.opened_at, self.last_present) = (0, 0);
                Aim::Switched
            }
            Err(e) => {
                // Se vuelve al monitor de antes; `poll` reabre su duplicación.
                let failed = std::mem::replace(&mut self.out, prev);
                self.dup = None;
                if let Some(t) = &mut self.to_sdr {
                    t.forget_frame();
                }
                self.retry_at = 0;
                if let Some(why) = self.removed() {
                    log(&format!(
                        "se perdió la placa de video al abrir {} ({why}; {e}): se vuelve a empezar grabando {} y no se prueba más ese monitor",
                        failed.name, self.out.name
                    ));
                    return Aim::Lost(self.out.monitor);
                }
                self.skip(monitor, native, &format!("no se pudo capturar con esta GPU ({e})"))
            }
        }
    }

    /// Prende o apaga el seguimiento del cursor. Apagado no se pide ni su forma. Al prenderlo se vuelve a abrir la
    /// duplicación: Desktop Duplication manda la forma solo cuando cambia, y al abrirse manda la de ahora. Con la
    /// captura de Windows el cursor lo compone Windows: es una propiedad de la sesión, no abre nada.
    pub fn set_cursor(&mut self, on: bool) {
        if on == std::mem::replace(&mut self.cursor_on, on) {
            return;
        }
        if let Some(w) = &mut self.wgc {
            w.set_cursor(on);
            log(if on { "cursor del mouse: compuesto por Windows" } else { "cursor del mouse: apagado" });
            return;
        }
        if !on {
            self.draw_cursor(false);
            self.cursor = None;
            log("cursor del mouse: apagado");
            return;
        }
        match Cursor::new(&self.device) {
            Ok(c) => {
                self.cursor = Some(c);
                (self.dup, self.retry_at) = (None, 0);
                log("cursor del mouse: se dibuja mientras no haya un juego");
            }
            Err(e) => log(&format!("cursor del mouse: no se puede dibujar ({e})")),
        }
    }

    /// Deja la imagen con el cursor si `show` (y se pidió con `set_cursor`), o sin él. Si no se puede dibujar, se
    /// sigue grabando sin cursor. Con la captura de Windows, el cursor compuesto se prende y apaga.
    pub fn draw_cursor(&mut self, show: bool) {
        if let Some(w) = &mut self.wgc {
            w.set_cursor(show);
            return;
        }
        let (Some(c), Some(f)) = (&mut self.cursor, &self.latest) else { return };
        match c.draw(&self.context, f, show) {
            Ok(false) => {}
            Ok(true) => self.version += 1,
            Err(e) => {
                log(&format!("cursor del mouse: no se puede dibujar ({e})"));
                self.cursor = None;
            }
        }
    }

    /// Si la captura volvió a dibujar algo en la imagen desde la última vez (paso el cursor, se dibujó o se
    /// borró), la imagen nueva hay que volver a convertirla aunque sea la misma que la última.
    // Se consume en la Fase 4 (`editor/`), cuando el editor muestre el video que va quedando.
    #[allow(dead_code)]
    pub fn changed(&self, version: u64) -> bool {
        version != self.version
    }

    fn skip(&mut self, monitor: HMONITOR, native: bool, why: &str) -> Aim {
        if native {
            log(&format!("el monitor del juego {why}: reiniciando la captura"));
            return Aim::Restart;
        }
        if self.skipped != Some(monitor) {
            self.skipped = Some(monitor);
            log(&format!("la ventana activa está en un monitor que {why}: sigo grabando {}", self.out.name));
        }
        Aim::Same
    }

    /// Toma la imagen más reciente si hubo cambios (no bloquea). Devuelve `DeviceLost` si se perdió la placa.
    pub fn poll(&mut self, now: i64) -> Result<()> {
        #[cfg(feature = "devtools")]
        if test_lost(now) {
            return Err(self.lost("prueba CLIPPY_TEST_LOST", &"sin error"));
        }
        if self.dup.is_none() && self.wgc.is_none() {
            if now < self.retry_at {
                return Ok(());
            }
            // Escritorio seguro (UAC, bloqueo), cambio de modo u otra app que ocupa la duplicación. Si se perdió la
            // placa, reintentar con este dispositivo no sirve.
            if let Err(e) = self.open() {
                if let Some(why) = self.removed() {
                    return Err(self.lost(&why, &e));
                }
                let since = *self.failing_since.get_or_insert(now);
                let quick = now - since < QUICK_FOR;
                self.retry_at = now + if quick { QUICK_RETRY } else { RETRY };
                if !quick && !self.failing {
                    self.failing = true;
                    log(&format!("no se puede capturar {} ({e}): el video queda congelado, reintento cada 5 s", self.out.name));
                }
                return Ok(());
            }
            self.failing_since = None;
            if std::mem::take(&mut self.failing) {
                log(&format!("captura de {} recuperada", self.out.name));
            }
        }
        if self.white.is_some() && now >= self.white_at {
            self.white_at = now + WHITE_EVERY;
            // Si se apagó el HDR, la duplicación se pierde y al reabrirla se ve.
            if let Some(w) = screen::hdr_white(&self.out.name) {
                self.set_white(Some(w));
            }
        }
        // Con la captura de Windows (sin HDR): cuadros nuevos del compositor, sin duplicación ni marcas viejas.
        // La marca del cuadro va siempre creciendo: un cuadro repetido no se copia.
        if self.wgc.as_ref().is_some_and(Wgc::closed) {
            self.wgc = None;
            if let Some(t) = &mut self.to_sdr {
                t.forget_frame();
            }
            self.retry_at = now;
        }
        let got_wgc = self.wgc.as_mut().map(|w| w.poll());
        if let Some(got) = got_wgc {
            match got {
                Ok(Some((tex, t, _frame))) => {
                    if t > self.last_present {
                        let r = self.copy(&tex);
                        self.check(r)?;
                        self.last_present = t;
                    }
                    self.new_frames = (self.new_frames + 1).min(WORKED);
                    (self.last_new, self.dup_lost) = (now, 0);
                }
                Ok(None) => {}
                Err(e) => {
                    log(&format!("captura de Windows: {e}"));
                    self.wgc = None;
                    if let Some(t) = &mut self.to_sdr {
                        t.forget_frame();
                    }
                    self.retry_at = now;
                }
            }
            return Ok(());
        }
        let dup = self.dup.clone().unwrap();
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut res: Option<IDXGIResource> = None;
        let got = unsafe { dup.AcquireNextFrame(0, &mut info, &mut res) };
        #[cfg(feature = "devtools")]
        let got = test_stall(now, got, &dup);
        match got {
            Ok(()) => {
                if let Some(c) = &mut self.cursor {
                    c.update(&dup, &info);
                }
                // Un cuadro con contenido, con la marca en 100 ns del momento en que se presentó. Los cuadros solo
                // con cursor llegan con `LastPresentTime` en 0.
                let present = (info.LastPresentTime != 0).then(|| qpc_to_100ns(info.LastPresentTime));
                // La composición vieja que manda la duplicación recién abierta tiene una marca anterior a la
                // reapertura, o a un cuadro ya aceptado: no copiarla (el cuadro anterior sigue en `latest`). Cuenta
                // como actividad igual, para no tomar la sesión como trabada.
                let fresh = present.is_some_and(|t| t > self.last_present && t >= self.opened_at);
                let r = if fresh {
                    match res {
                        Some(res) => res.cast::<ID3D11Texture2D>().map_err(Into::into).and_then(|t| self.copy(&t)),
                        None => Ok(()),
                    }
                } else {
                    Ok(())
                };
                unsafe {
                    let _ = dup.ReleaseFrame();
                }
                self.check(r)?;
                if info.LastPresentTime != 0 {
                    if fresh {
                        self.last_present = present.unwrap();
                    }
                    self.new_frames = (self.new_frames + 1).min(WORKED);
                    (self.last_new, self.dup_lost) = (now, 0);
                }
            }
            Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => {}
            Err(e) => {
                if let Some(why) = self.removed() {
                    return Err(self.lost(&why, &e));
                }
                // Se pierde en cada cambio de modo o Alt+Tab y se reabre en el cuadro siguiente. Si queda trabada,
                // lo nota `stalled`.
                if e.code() == DXGI_ERROR_ACCESS_LOST {
                    self.dup_lost += 1;
                } else {
                    log(&format!("duplicación de {}: {e}", self.out.name));
                }
                self.dup = None;
                if let Some(t) = &mut self.to_sdr {
                    t.forget_frame();
                }
                self.retry_at = now;
            }
        }
        Ok(())
    }

    fn copy(&mut self, frame: &ID3D11Texture2D) -> Result<()> {
        unsafe {
            let mut d = D3D11_TEXTURE2D_DESC::default();
            frame.GetDesc(&mut d);
            let turned = matches!(self.rotation, DXGI_MODE_ROTATION_ROTATE90 | DXGI_MODE_ROTATION_ROTATE270);
            let image = if turned { (d.Height, d.Width) } else { (d.Width, d.Height) };
            let shape = self.stretch.unwrap_or(image);
            // En HDR llega en 16 bits y se guarda ya pasada a SDR, en 8 bits como siempre.
            let hdr = d.Format == hdr::FORMAT;
            let format = if hdr { DXGI_FORMAT_B8G8R8A8_UNORM } else { d.Format };
            let fits = self.latest.as_ref().is_some_and(|f| {
                let mut l = D3D11_TEXTURE2D_DESC::default();
                f.tex.GetDesc(&mut l);
                (f.rotation, f.shape) == (self.rotation, shape) && (l.Width, l.Height, l.Format) == (d.Width, d.Height, format)
            });
            if !fits {
                d.Format = format;
                d.MipLevels = 1;
                d.ArraySize = 1;
                d.Usage = D3D11_USAGE_DEFAULT;
                d.BindFlags = (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32;
                d.CPUAccessFlags = 0;
                d.MiscFlags = 0;
                let mut t = None;
                self.device.CreateTexture2D(&d, None, Some(&mut t))?;
                let tex = t.ok_or_else(|| anyhow!("sin textura de captura"))?;
                if shape.0 as u64 * image.1 as u64 != shape.1 as u64 * image.0 as u64 {
                    log(&format!("{} a {}x{}: estirado a la forma del monitor ({}x{})", self.out.name, image.0, image.1, shape.0, shape.1));
                }
                self.latest = Some(Frame { tex, rotation: self.rotation, shape });
            }
            if let Some(f) = &self.latest {
                if hdr {
                    let to_sdr = match &mut self.to_sdr {
                        Some(t) => t,
                        slot => slot.insert(ToSdr::new(&self.device)?),
                    };
                    to_sdr.run(&self.context, frame, &f.tex, self.white.unwrap_or(1.0))?;
                } else {
                    self.context.CopyResource(&f.tex, frame);
                }
                self.version += 1;
                if let Some(c) = &mut self.cursor {
                    c.forget();
                }
            }
        }
        Ok(())
    }
}

/// Prueba (CLIPPY_TEST_LOST=<segundos>): a esos segundos de grabar se pierde la placa, una sola vez, como en un
/// reinicio del driver.
#[cfg(feature = "devtools")]
fn test_lost(now: i64) -> bool {
    use std::sync::atomic::{AtomicBool, Ordering};
    static DONE: AtomicBool = AtomicBool::new(false);
    let at = std::env::var("CLIPPY_TEST_LOST").ok().and_then(|s| s.parse::<i64>().ok());
    at.is_some_and(|s| now >= s * 10_000_000) && !DONE.swap(true, Ordering::Relaxed)
}

/// Prueba: cuántas veces se creó la captura (la primera sesión es la que se traba con `CLIPPY_TEST_STALL`).
#[cfg(feature = "devtools")]
static SESSIONS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Prueba (CLIPPY_TEST_STALL=<segundos>): pasado ese tiempo de la primera sesión, la duplicación se pierde apenas se
/// abre, como con algunos juegos en pantalla completa exclusiva en Windows 11 24H2.
#[cfg(feature = "devtools")]
fn test_stall(now: i64, got: windows::core::Result<()>, dup: &IDXGIOutputDuplication) -> windows::core::Result<()> {
    let after = std::env::var("CLIPPY_TEST_STALL").ok().and_then(|s| s.parse::<i64>().ok());
    let first = SESSIONS.load(std::sync::atomic::Ordering::Relaxed) == 1;
    if !after.is_some_and(|s| first && now >= s * 10_000_000) {
        return got;
    }
    if got.is_ok() {
        unsafe {
            let _ = dup.ReleaseFrame();
        }
    }
    Err(DXGI_ERROR_ACCESS_LOST.into())
}

/// Monitores conectados al escritorio que ve esta GPU.
fn outputs(adapter: &IDXGIAdapter1) -> Vec<Output> {
    let screens = screen::all();
    let mut v = Vec::new();
    let mut j = 0;
    while let Ok(output) = unsafe { adapter.EnumOutputs(j) } {
        j += 1;
        let (Ok(d), Ok(output)) = (unsafe { output.GetDesc() }, output.cast::<IDXGIOutput1>()) else { continue };
        if !d.AttachedToDesktop.as_bool() {
            continue;
        }
        let name = wide(&d.DeviceName);
        let r = d.DesktopCoordinates;
        // El video sale del tamaño del panel, como se ve en el monitor, aunque Windows o el juego estén más bajos: la
        // imagen se agranda y una resolución estirada sale estirada. Si Windows no dice el panel, del escritorio que
        // eligió el usuario (no del modo que puso un juego).
        let panel = screens.iter().find(|s| s.name == name).map(|s| s.panel);
        let (w, h) = panel.or_else(|| screen::desktop(&name)).unwrap_or(((r.right - r.left) as u32, (r.bottom - r.top) as u32));
        // Pares, como lo pide H.264.
        v.push(Output { monitor: d.Monitor, output, name, width: w.max(2) & !1, height: h.max(2) & !1 });
    }
    v
}
