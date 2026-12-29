//! Animación de activación del easter egg: video embebido "XASTE EASTER EGG" (1280×720, 24 fps, 10 s)
//! con su propio audio, a pantalla completa y sin bordes.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use anyhow::{anyhow, Result};
use eframe::egui::{self, Color32, Pos2, Rect, TextureOptions};
use windows::core::{Interface, HSTRING};
use windows::Win32::Media::MediaFoundation::*;

use crate::mf::Mf;
use crate::ui_kit::icon;

const VIDEO_WAV: &[u8] = include_bytes!("../../assets/xaste-anim.mp4");
const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const ANY: u32 = MF_SOURCE_READER_ANY_STREAM.0 as u32;
/// Duración del video (10,03 s) en nanosegundos.
const DURATION_NS: u64 = 10_030_000_000;

pub fn run() {
    let mut options = eframe::NativeOptions::default();
    let viewport = egui::ViewportBuilder::default()
        .with_title("Xaste 8")
        .with_decorations(false)
        .with_window_level(egui::WindowLevel::AlwaysOnTop)
        .with_icon(Arc::new(icon::window_icon()));
    #[cfg(feature = "devtools")]
    let viewport = match test_bounds() {
        Some((pos, size)) => viewport.with_position(pos).with_inner_size(size),
        None => viewport.with_fullscreen(true),
    };
    #[cfg(not(feature = "devtools"))]
    let viewport = viewport.with_fullscreen(true);
    options.viewport = viewport;
    let _ = eframe::run_native("Xaste 8", options, Box::new(|_| Ok(Box::new(Splash::new()))));
}

/// Prueba (devtools): `CLIPPY_TEST_POS=x,y` + `CLIPPY_TEST_WINDOW=ancho x alto` (para probar en el monitor LG).
#[cfg(feature = "devtools")]
fn test_bounds() -> Option<(Pos2, egui::Vec2)> {
    let p = crate::ui_kit::window::test_position()?;
    let s = crate::ui_kit::window::test_window()?;
    Some((egui::pos2(p[0] as f32, p[1] as f32), egui::Vec2::new(s[0], s[1])))
}

struct Splash {
    player: Option<VideoPlayer>,
    /// Próximo cuadro ya decodificado (timestamp en 100 ns, imagen).
    next: Option<(i64, egui::ColorImage)>,
    tex: Option<egui::TextureHandle>,
    start: Option<Instant>,
    path: PathBuf,
    failed: bool,
}

impl Splash {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("ClipEz-xaste-anim-{}.mp4", std::process::id()));
        let player = match std::fs::write(&path, VIDEO_WAV).map_err(|e| anyhow!(e.to_string())).and_then(|_| VideoPlayer::open(&path)) {
            Ok(p) => Some(p),
            Err(e) => {
                crate::log::log(&format!("animación Xaste: {e}"));
                None
            }
        };
        Self { player, next: None, tex: None, start: None, path, failed: false }
    }

    /// Decodifica todos los cuadros cuyo tiempo ya llegó y actualiza la textura.
    fn advance(&mut self, ctx: &egui::Context, elapsed_ns: u64) -> bool {
        loop {
            if self.next.is_none() {
                match self.player.as_mut().map(VideoPlayer::next) {
                    Some(Ok(Some(frame))) => self.next = Some(frame),
                    Some(Ok(None)) | None => break,
                    Some(Err(e)) => {
                        crate::log::log(&format!("animación Xaste: {e}"));
                        return false;
                    }
                }
            }
            // El timestamp de Media Foundation viene en unidades de 100 ns; `elapsed_ns` en nanosegundos.
            let due = self.next.as_ref().is_some_and(|(ts, _)| (*ts as u64).saturating_mul(100) <= elapsed_ns);
            if !due {
                break;
            }
            if let Some((_, img)) = self.next.take() {
                match &mut self.tex {
                    Some(t) => t.set(img, TextureOptions::LINEAR),
                    None => self.tex = Some(ctx.load_texture("xaste_video", img, TextureOptions::LINEAR)),
                }
            }
        }
        true
    }
}

impl Drop for Splash {
    fn drop(&mut self) {
        // Primero soltar el lector (si no, Windows no deja borrar el archivo temporal).
        self.player = None;
        let _ = std::fs::remove_file(&self.path);
    }
}

impl eframe::App for Splash {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.failed || self.player.is_none() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        let start = *self.start.get_or_insert_with(|| {
            crate::ui_kit::sound::play_video_audio();
            Instant::now()
        });
        let elapsed_ns = start.elapsed().as_nanos().min(u64::MAX as u128) as u64;
        if elapsed_ns >= DURATION_NS + 150_000_000 || ctx.input(|i| i.key_pressed(egui::Key::Escape) || i.pointer.any_pressed()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        if !self.advance(ctx, elapsed_ns) {
            self.failed = true;
        }
        ctx.request_repaint();
        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(Color32::BLACK))
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                if let Some(tex) = &self.tex {
                    let img = tex.size_vec2();
                    let scale = (rect.width() / img.x).min(rect.height() / img.y);
                    let target = Rect::from_center_size(rect.center(), img * scale);
                    let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
                    ui.painter().image(tex.id(), target, uv, Color32::WHITE);
                }
            });
    }
}

struct VideoPlayer {
    r: IMFSourceReader,
    w: u32,
    h: u32,
    stride: i32,
    eof: bool,
    /// Se declara último para que Media Foundation se apague después de soltar el lector.
    _mf: Mf,
}

impl VideoPlayer {
    fn open(path: &std::path::Path) -> Result<Self> {
        unsafe {
            let mf = Mf::init();
            let mut attrs = None;
            MFCreateAttributes(&mut attrs, 1)?;
            let attrs = attrs.ok_or_else(|| anyhow!("sin atributos de Media Foundation"))?;
            attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
            let r = MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), &attrs)?;
            r.SetStreamSelection(ANY, false)?;
            r.SetStreamSelection(VIDEO, true)?;
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
            r.SetCurrentMediaType(VIDEO, None, &t)?;
            let cur = r.GetCurrentMediaType(VIDEO)?;
            let packed = cur.GetUINT64(&MF_MT_FRAME_SIZE).unwrap_or(0);
            let (w, h) = ((packed >> 32) as u32, packed as u32);
            if w == 0 || h == 0 {
                return Err(anyhow!("el video no informa tamaño"));
            }
            let stride = cur.GetUINT32(&MF_MT_DEFAULT_STRIDE).map(|s| s as i32).unwrap_or((w * 4) as i32);
            Ok(Self { r, w, h, stride, eof: false, _mf: mf })
        }
    }

    /// Siguiente cuadro (`timestamp` en 100 ns, imagen RGB).
    fn next(&mut self) -> Result<Option<(i64, egui::ColorImage)>> {
        if self.eof {
            return Ok(None);
        }
        unsafe {
            let mut empty = 0u32;
            loop {
                let (mut flags, mut ts, mut s) = (0u32, 0i64, None);
                self.r.ReadSample(VIDEO, 0, None, Some(&mut flags), Some(&mut ts), Some(&mut s))?;
                if flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
                    return Err(anyhow!("error al decodificar el video"));
                }
                if let Some(s) = s {
                    let img = self.to_image(&s)?;
                    if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                        self.eof = true;
                    }
                    return Ok(Some((ts, img)));
                }
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                    self.eof = true;
                    return Ok(None);
                }
                empty += 1;
                if empty > 64 {
                    return Err(anyhow!("el video no entrega cuadros"));
                }
            }
        }
    }

    fn to_image(&self, s: &IMFSample) -> Result<egui::ColorImage> {
        let (w, h) = (self.w as usize, self.h as usize);
        let mut pixels = vec![Color32::BLACK; w * h];
        unsafe {
            let b = s.ConvertToContiguousBuffer()?;
            let copy = |base: *const u8, pitch: isize, out: &mut [Color32]| {
                for y in 0..h {
                    let src = std::slice::from_raw_parts(base.offset(y as isize * pitch), w * 4);
                    for (d, s) in out[y * w..(y + 1) * w].iter_mut().zip(src.as_chunks::<4>().0) {
                        *d = Color32::from_rgb(s[2], s[1], s[0]);
                    }
                }
            };
            if let Ok(b2) = b.cast::<IMF2DBuffer>() {
                let mut p = std::ptr::null_mut();
                let mut pitch = 0i32;
                b2.Lock2D(&mut p, &mut pitch)?;
                copy(p, pitch as isize, &mut pixels);
                b2.Unlock2D()?;
            } else {
                let mut p = std::ptr::null_mut();
                b.Lock(&mut p, None, None)?;
                let pitch = self.stride as isize;
                let base = if pitch < 0 { p.offset(-pitch * (h as isize - 1)) } else { p };
                copy(base, pitch, &mut pixels);
                b.Unlock()?;
            }
        }
        Ok(egui::ColorImage { size: [w, h], pixels })
    }
}
