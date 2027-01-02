//! Captura de un monitor con Windows.Graphics.Capture, el camino moderno del compositor (el que usan los
//! grabadores estilo ShadowPlay): la imagen sale del `Direct3D11CaptureFramePool` y no pasa por la
//! duplicación de DXGI, que en Windows 11 24H2+ se pierde todo el tiempo con juegos en pantalla completa
//! exclusiva y en cada reapertura puede mandar una composición vieja del escritorio (el parpadeo de un
//! cuadro a una ventana que ya no está). Sin proceso de por medio: da lo mismo Riot Client, Discord o el
//! escritorio; la sesión solo se reabre si cambia la topología de pantallas (el monitor avisó `Closed`).
//!
//! Sin borde amarillo (`IsBorderRequired = false`) y con el cursor compuesto por Windows, que se prende y
//! apaga según se pida (con un juego adelante, fuera). Si Windows no permite alguna de las dos cosas,
//! `open` falla y la captura usa la duplicación de DXGI, como siempre. Con HDR también se usa la
//! duplicación: su captura en 16 bits ya está resuelta.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use anyhow::Result;
use windows::core::Interface;
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Graphics::Capture::{Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;

use crate::log::log;

/// Cuántos cuadros guarda el pool: el triple buffer del compositor.
const BUFFERS: i32 = 3;

/// Intervalo mínimo entre cuadros que se le pide a la captura, en 100 ns (1 ms: sin tope en la práctica).
const MIN_INTERVAL: i64 = 10_000;

pub struct Wgc {
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    /// Del cierre de este aviso depende la reapertura (cambio de topología de pantallas).
    _item: GraphicsCaptureItem,
    _token: windows::Foundation::EventRegistrationToken,
    closed: Arc<AtomicBool>,
    /// El tamaño con el que se creó (o recreó) el pool: si llega un cuadro de otro, se recrea.
    size: SizeInt32,
    /// Última marca de cuadro entregada (100 ns): los cuadros repetidos no se devuelven.
    last_time: i64,
    /// Último estado que se le pidió al cursor de la sesión (para no setearlo cada cuadro).
    cursor: Option<bool>,
    /// El dispositivo DirectX de la captura: se suelta al final (ver `Drop`).
    d3d: IDirect3DDevice,
}

impl Drop for Wgc {
    fn drop(&mut self) {
        // Secuencia de cierre (la de las muestras de Windows): quitar el aviso de `Closed`, cerrar la sesión
        // (suelta al compositor y desconecta el broker) y después el pool (termina su hilo interno). Los campos
        // se sueltan en orden de declaración, con `d3d` último: el pool y la sesión todavía lo usan mientras se
        // cierran. Sin los `Close` explícitos, el pool free-threaded se queda con su hilo y la sesión con la
        // conexión al broker: cada reapertura deja hilos y handles colgados hasta que el proceso muere.
        let _ = self._item.RemoveClosed(self._token);
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

impl Wgc {
    /// Captura `monitor`. `cursor`: si el cursor va compuesto en la imagen (al abrirse se prueba con el
    /// estado que corresponde: si Windows no lo permite, no hay captura WGC y se usa la duplicación).
    pub fn open(monitor: HMONITOR, device: &ID3D11Device, cursor: Option<bool>) -> Result<Self> {
        unsafe {
            let dxgi: IDXGIDevice = device.cast()?;
            let d3d: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&dxgi)?.cast()?;
            let interop: IGraphicsCaptureItemInterop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
            let item: GraphicsCaptureItem = interop.CreateForMonitor(monitor)?;
            let size = item.Size()?;
            let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&d3d, DirectXPixelFormat::B8G8R8A8UIntNormalized, BUFFERS, size)?;
            let session = pool.CreateCaptureSession(&item)?;
            // Sin el borde amarillo: si Windows no deja, toda la captura WGC queda descartada.
            session.SetIsBorderRequired(false)?;
            // El cursor compuesto por Windows: al abrirse se prueba con el estado que va a tener.
            session.SetIsCursorCaptureEnabled(cursor.unwrap_or(false))?;
            let closed = Arc::new(AtomicBool::new(false));
            let flag = closed.clone();
            let token = item.Closed(&TypedEventHandler::new(move |_, _| {
                flag.store(true, Ordering::Relaxed);
                Ok(())
            }))?;
            // Sin esto Windows entrega como mucho un cuadro cada ~16,7 ms (en un monitor de 200 Hz, cada 20 ms: 50 por
            // segundo) y el video repite cuadros. Las versiones de Windows que no lo tienen devuelven error y siguen igual.
            let _ = session.SetMinUpdateInterval(TimeSpan { Duration: MIN_INTERVAL });
            session.StartCapture()?;
            eprintln!("wgc-open: ok");
            Ok(Self { pool, session, _item: item, _token: token, closed, size, last_time: 0, cursor, d3d })
        }
    }

    /// Windows avisó que cerró la captura (cambio de monitor, de topología): hay que reabrir.
    pub fn closed(&self) -> bool {
        self.closed.load(Ordering::Relaxed)
    }

    /// Prende o apaga el cursor compuesto. No abre nada de nuevo: es una propiedad de la sesión.
    pub fn set_cursor(&mut self, on: bool) {
        if self.cursor == Some(on) {
            return;
        }
        if let Err(e) = self.session.SetIsCursorCaptureEnabled(on) {
            log(&format!("cursor del mouse en la captura de Windows: no se puede cambiar ({e})"));
            return;
        }
        self.cursor = Some(on);
    }

    /// Saca los cuadros nuevos que haya (no bloquea) y se queda con el más nuevo: el video va a cuadros
    /// fijos, los intermedios no los ve nadie. Devuelve la textura con su marca (100 ns) y el cuadro, que hay que
    /// soltar recién después de copiarla: al soltarlo, el pool puede volver a escribir encima.
    pub fn poll(&mut self) -> Result<Option<(ID3D11Texture2D, i64, Direct3D11CaptureFrame)>> {
        let mut newest: Option<(ID3D11Texture2D, i64, Direct3D11CaptureFrame)> = None;
        for _ in 0..8 {
            let frame = match self.pool.TryGetNextFrame() {
                Ok(f) => f,
                Err(_) => break,
            };
            // TimeSpan es en 100 ns; los cuadros repetidos (sin composición nueva) tienen la misma marca.
            let t = frame.SystemRelativeTime().map(|ts| ts.Duration).unwrap_or(0);
            if t <= self.last_time {
                continue;
            }
            let surface = frame.Surface()?;
            let tex: ID3D11Texture2D = unsafe {
                let access: IDirect3DDxgiInterfaceAccess = surface.cast()?;
                access.GetInterface()?
            };
            // El monitor cambió de modo (o se estiró): el pool se recrea con el nuevo tamaño, sin cortar
            // la sesión. El cuadro viejo no se copia: ya no representa lo que se ve.
            let content = frame.ContentSize().unwrap_or_default();
            if (content.Width, content.Height) != (self.size.Width, self.size.Height) {
                self.size = content;
                self.pool.Recreate(&self.d3d, DirectXPixelFormat::B8G8R8A8UIntNormalized, BUFFERS, content)?;
                newest = None;
                log(&format!("la captura de Windows pasa a {}x{}", content.Width, content.Height));
            } else {
                newest = Some((tex, t, frame));
            }
        }
        match newest {
            Some((tex, t, frame)) => {
                self.last_time = t;
                Ok(Some((tex, t, frame)))
            }
            None => Ok(None),
        }
    }
}


