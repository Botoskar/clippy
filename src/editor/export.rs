//! Exportar: diálogo, plan (tamaño, calidad, copiar o renderizar) y el trabajo en segundo plano.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use eframe::egui::{self, Align, Layout, RichText};

use crate::log::file_stamp;
use crate::i18n::{tr, trf};
use crate::ui_kit::theme::*;
use super::media::Progress;
use crate::mf::Mf;
use super::library;
use super::media;
use super::EditorApp;

#[derive(Clone, Copy, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(from = "String", into = "&'static str")]
pub(super) enum Quality {
    Recommended,
    High,
    Medium,
    Low,
    MaxSize,
}

impl Quality {
    pub(super) fn id(self) -> &'static str {
        match self {
            Quality::Recommended => "recomendada",
            Quality::High => "alta",
            Quality::Medium => "media",
            Quality::Low => "baja",
            Quality::MaxSize => "tamano",
        }
    }
    fn from_id(s: &str) -> Self {
        match s {
            "alta" => Quality::High,
            "media" => Quality::Medium,
            "baja" => Quality::Low,
            "tamano" => Quality::MaxSize,
            _ => Quality::Recommended,
        }
    }
    /// Bits por píxel por cuadro (H.264, video de juegos).
    fn bits_per_pixel(self) -> f64 {
        match self {
            Quality::High => 0.18,
            Quality::Recommended => 0.13,
            Quality::Medium => 0.10,
            Quality::Low => 0.06,
            Quality::MaxSize => 0.13,
        }
    }
}

/// Tamaños máximos que se ofrecen (MB decimales: 1 MB = 1 000 000 bytes).
pub(super) const SIZE_PRESETS: [u32; 5] = [10, 20, 25, 50, 100];
pub(super) const SIZE_MB_MIN: u32 = 5;
pub(super) const SIZE_MB_MAX: u32 = 500;

pub(super) fn clamp_size_mb(mb: u32) -> u32 {
    mb.clamp(SIZE_MB_MIN, SIZE_MB_MAX)
}

/// Bitrate de video que haría falta para que el archivo quede cerca del tamaño pedido, antes de acotarlo.
/// Misma cuenta que usa el plan: 94 % del tamaño para el video y el contenedor, menos 192 kbps de audio.
pub(super) fn size_video_bitrate(size_mb: u32, total_s: f64) -> f64 {
    size_mb as f64 * 1_000_000.0 * 8.0 * 0.94 / total_s.max(0.1) - 192_000.0
}

/// El bitrate pedido queda por debajo de 300 kbps: la imagen se va a ver mal, pero no se bloquea el export.
pub(super) fn size_bitrate_low(size_mb: u32, total_s: f64) -> bool {
    size_video_bitrate(size_mb, total_s) < 300_000.0
}

/// FPS de "Por tamaño": como mucho 60, y nunca más que el del origen (un clip de 30 fps no se sube a 60).
/// chosen 0 = original.
pub(super) fn size_max_fps(chosen: u32, src_fps: f64) -> f64 {
    let base = if chosen == 0 || chosen as f64 >= src_fps - 0.5 { src_fps } else { chosen as f64 };
    base.clamp(1.0, 60.0)
}

/// Si el archivo ya entra en el tope, no hay reintento. Si se pasa, un solo reintento a 30 fps
/// (o al fps anterior si ya era menor) con el bitrate bajado en proporción al exceso, con 5 % de margen.
/// El mínimo sigue en 300 kbps, igual que el plan de "Por tamaño".
pub(super) fn retry_target(prev_bitrate: u32, prev_fps: u32, cap: u64, actual: u64) -> Option<(u32, u32)> {
    if actual <= cap || actual == 0 {
        return None;
    }
    let bitrate = (prev_bitrate as f64 * (cap as f64 / actual as f64) * 0.95).clamp(300_000.0, 80_000_000.0) as u32;
    let fps = prev_fps.clamp(1, 30);
    Some((fps, bitrate))
}

/// Piso aproximado del encoder H.264 de Media Foundation, medido con Fortnite 8 cuando el bitrate pedido queda por debajo.
/// 1080p30 ~1,55 Mbps, 720p30 ~0,70 Mbps, 480p30 ~0,38 Mbps. A 60 fps el piso sube cerca de un 35 %.
pub(super) fn encoder_floor_bps(short: u32, fps: f64) -> f64 {
    let base = if short >= 1080 {
        1_550_000.0
    } else if short >= 720 {
        700_000.0
    } else {
        380_000.0
    };
    if fps > 45.0 { base * 1.35 } else { base }
}

pub(super) fn estimated_size_bytes(video_bitrate: f64, short: u32, fps: f64, seconds: f64) -> f64 {
    (video_bitrate.max(encoder_floor_bps(short, fps)) + 192_000.0) * seconds / 8.0
}

/// Baja la resolución solo si hace falta para entrar en el tope, sin pasar nunca del lado corto elegido.
/// Si ni la más baja entra, devuelve esa y marca que hay que avisar antes de exportar.
pub(super) fn fit_short_side(chosen_short: u32, fps: f64, video_bitrate: f64, seconds: f64, cap: f64) -> (u32, bool) {
    let mut options = vec![chosen_short.max(2)];
    for h in [720u32, 480] {
        if h < chosen_short {
            options.push(h);
        }
    }
    for h in &options {
        if estimated_size_bytes(video_bitrate, *h, fps, seconds) <= cap {
            return (*h, false);
        }
    }
    (*options.last().unwrap(), true)
}

fn discard_export_files(out: &Path) {
    let _ = std::fs::remove_file(out);
    let retry = out.with_extension("retry.mp4");
    let _ = std::fs::remove_file(&retry);
    let _ = std::fs::remove_file(out.with_extension("clippy-tmp.mp4"));
    let _ = std::fs::remove_file(retry.with_extension("clippy-tmp.mp4"));
}

/// Exporta y, si "Por tamaño" se pasó del tope, reintenta una vez en el mismo hilo, con el mismo
/// progreso y la misma cancelación. El reintento se escribe al lado y solo reemplaza la salida si terminó bien.
fn export_with_size_retry(
    edit: &media::Edit,
    out: &Path,
    opts: &media::ExportOpts,
    prog: &Progress,
    cap: Option<u64>,
) -> anyhow::Result<String> {
    let mode = media::export(edit, out, opts, prog)?;
    let Some(cap) = cap else { return Ok(mode) };
    let actual = std::fs::metadata(out).map(|m| m.len()).unwrap_or(0);
    let Some(target) = opts.target else { return Ok(mode) };
    let Some((fps, bitrate)) = retry_target(target.bitrate, target.fps, cap, actual) else { return Ok(mode) };
    if prog.cancel.load(std::sync::atomic::Ordering::Relaxed) {
        discard_export_files(out);
        anyhow::bail!("cancelado");
    }
    crate::log::log(&format!("exportar: {actual} bytes > tope {cap}, reintento a {fps} fps y {bitrate} bps"));
    let retry_out = out.with_extension("retry.mp4");
    let _ = std::fs::remove_file(&retry_out);
    let seconds = (edit.len() as f64 / 1e7).max(0.1);
    let current_short = if target.height == 0 { 1080 } else { target.height };
    let (retry_height, _) = fit_short_side(current_short, fps as f64, bitrate as f64, seconds, cap as f64);
    crate::log::log(&format!("exportar: reintento a {retry_height}p, {fps} fps y {bitrate} bps"));
    let retry_opts = media::ExportOpts {
        bitrate,
        target: Some(media::Target { height: retry_height, fps, bitrate, constant: true }),
    };
    match media::export(edit, &retry_out, &retry_opts, prog) {
        Ok(retry_mode) => {
            let _ = std::fs::remove_file(out);
            std::fs::rename(&retry_out, out)?;
            Ok(retry_mode)
        }
        Err(e) => {
            let _ = std::fs::remove_file(&retry_out);
            let _ = std::fs::remove_file(retry_out.with_extension("clippy-tmp.mp4"));
            if prog.cancel.load(std::sync::atomic::Ordering::Relaxed) {
                discard_export_files(out);
                Err(e)
            } else {
                crate::log::log(&format!("exportar: el reintento falló ({e:?}), se conserva el primer archivo"));
                Ok(mode)
            }
        }
    }
}
pub(super) struct ExportDialog {
    name: String,
    dir: PathBuf,
    height: u32,
    fps: u32,
    quality: Quality,
    size_mb: u32,
}

pub(super) struct ExportPlan {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) fps: f64,
    pub(super) bitrate: u32,
    pub(super) constant: bool,
    /// Some(true) = se copia sin recodificar, Some(false) = se renderiza, None = todavía no se sabe.
    pub(super) copy: Option<bool>,
    pub(super) bytes: f64,
    pub(super) seconds: f64,
    pub(super) original: bool,
    pub(super) low_quality: bool,
    /// "Por tamaño": ni 480p (o la resolución elegida, si es menor) entra en el tope.
    pub(super) size_wont_fit: bool,
}

pub(super) struct ExportJob {
    pub(super) progress: Arc<Progress>,
    pub(super) out: PathBuf,
    /// Tope en bytes y en MB si la calidad es "Por tamaño".
    pub(super) size_cap: Option<(u64, u32)>,
    /// Tope de Discord para copiar al portapapeles al terminar (nunca sube al webhook).
    pub(super) copy_limit: Option<u64>,
    /// Archivos fuente (exportación en curso los bloquea en la biblioteca aunque no estén en la línea de tiempo).
    pub(super) sources: Vec<PathBuf>,
}

impl EditorApp {
    /// Abre el diálogo de exportación (con las últimas opciones usadas).
    pub(super) fn export(&mut self) {
        if self.is_empty() || self.job.is_some() {
            return;
        }
        self.pause();
        self.export_dlg = Some(ExportDialog {
            name: format!("ClipEz_edit_{}", file_stamp()),
            dir: self.export_output_dir(),
            height: self.prefs.export_height,
            fps: self.prefs.export_fps,
            quality: self.prefs.export_quality,
            size_mb: clamp_size_mb(self.prefs.export_size_mb),
        });
    }

    /// Abre el diálogo de exportación precargado en "Por tamaño" para entrar en el límite de Discord,
    /// sin reemplazar nunca el archivo original. Desde biblioteca: si la línea de tiempo está vacía carga el clip;
    /// si ya tiene contenido, solo avisa.
    pub(super) fn export_for_discord(&mut self, path: PathBuf, limit_mb: u32, from_library: bool) {
        if self.job.is_some() {
            return;
        }
        self.discord_oversize = None;
        if from_library {
            if !self.is_empty() {
                self.set_message(Some((
                    false,
                    tr!(
                        "La línea de tiempo ya tiene contenido. Vaciala o agregá el clip a mano para exportarlo «Por tamaño».",
                        "The timeline already has content. Clear it or add the clip manually to export “By size”.",
                        "A linha do tempo já tem conteúdo. Esvazie-a ou adicione o clipe manualmente para exportar “Por tamanho”."
                    )
                    .into(),
                    None,
                )));
                return;
            }
            self.add_to_timeline(&path);
            if self.is_empty() {
                return;
            }
            self.pause();
            let target_mb = clamp_size_mb(limit_mb.saturating_sub(1));
            self.export_dlg = Some(ExportDialog {
                name: format!("ClipEz_discord_{}", file_stamp()),
                dir: self.export_output_dir(),
                height: self.prefs.export_height,
                fps: self.prefs.export_fps,
                quality: Quality::MaxSize,
                size_mb: target_mb,
            });
            return;
        }
        let Some(edit) = self.edit_for_paths(std::slice::from_ref(&path)) else {
            return;
        };
        self.pause();
        self.start_discord_size_export(&edit, limit_mb, vec![path]);
    }

    /// Dónde se exporta: la carpeta de la última vez o, la primera, "Exportados" dentro de la de clips, así lo
    /// exportado no se mezcla con los clips. El nombre sale del idioma de ese momento y queda guardado.
    pub(super) fn export_output_dir(&self) -> PathBuf {
        let rel = self.prefs.export_dir.clone().unwrap_or_else(|| tr!("Exportados", "Exports", "Exportados").into());
        if rel.as_os_str().is_empty() {
            return self.cfg.output_dir.clone();
        }
        self.cfg.output_dir.join(rel) // si `rel` es absoluta, queda ella sola
    }

    /// Peso que usará «Copiar para Discord» (mismo camino que la acción) y si es el tamaño exacto del archivo.
    pub(super) fn discord_copy_estimate(&self) -> Option<(ExportPlan, bool)> {
        let limit_mb = if crate::discord::DISCORD_LIMITS_MB.contains(&self.discord_copy_limit_mb) {
            self.discord_copy_limit_mb
        } else {
            crate::discord::DEFAULT_LIMIT_MB
        };
        let cap = crate::discord::limit_bytes(limit_mb);
        if let Some((ti, i)) = self.single() {
            let (vt, vi) = self.export_piece_video(ti, i);
            let p = &self.tracks[vt].clips[vi];
            if self.piece_intact_for_file_copy(p) {
                if let Ok(m) = std::fs::metadata(&p.path) {
                    if m.len() <= cap {
                        let plan = ExportPlan {
                            width: 0,
                            height: 0,
                            fps: 0.0,
                            bitrate: 0,
                            constant: false,
                            copy: Some(true),
                            bytes: m.len() as f64,
                            seconds: (p.len as f64 / 1e7).max(0.1),
                            original: true,
                            low_quality: false,
                            size_wont_fit: false,
                        };
                        return Some((plan, true));
                    }
                }
            }
            let edit = self.edit_for_piece(vt, vi)?;
            let d = Self::discord_maxsize_dialog(limit_mb);
            return self.export_plan_for(&edit, &d).map(|plan| (plan, false));
        }
        let edit = self.edit();
        let d_rec = ExportDialog {
            name: String::new(),
            dir: PathBuf::new(),
            height: self.prefs.export_height,
            fps: self.prefs.export_fps,
            quality: Quality::Recommended,
            size_mb: clamp_size_mb(self.prefs.export_size_mb),
        };
        if let Some(plan) = self.export_plan_for(&edit, &d_rec) {
            if plan.bytes as u64 <= cap {
                return Some((plan, false));
            }
        }
        let d = Self::discord_maxsize_dialog(limit_mb);
        self.export_plan_for(&edit, &d).map(|plan| (plan, false))
    }

    /// Misma estimación que «Copiar para Discord» para un archivo de la biblioteca (sin tocar la línea de tiempo).
    pub(super) fn discord_path_copy_estimate(&self, path: &std::path::Path) -> Option<(ExportPlan, bool)> {
        let limit_mb = if crate::discord::DISCORD_LIMITS_MB.contains(&self.discord_copy_limit_mb) {
            self.discord_copy_limit_mb
        } else {
            crate::discord::DEFAULT_LIMIT_MB
        };
        let cap = crate::discord::limit_bytes(limit_mb);
        let file_len = std::fs::metadata(path).ok()?.len();
        if file_len <= cap {
            let total_s = self
                .loader
                .probe(path)
                .map(|p| (p.duration as f64 / 1e7).max(0.1))
                .unwrap_or(0.1);
            let plan = ExportPlan {
                width: 0,
                height: 0,
                fps: 0.0,
                bitrate: 0,
                constant: false,
                copy: Some(true),
                bytes: file_len as f64,
                seconds: total_s,
                original: true,
                low_quality: false,
                size_wont_fit: false,
            };
            return Some((plan, true));
        }
        let edit = self.edit_for_paths(&[path.to_path_buf()])?;
        let d = Self::discord_maxsize_dialog(limit_mb);
        self.export_plan_for(&edit, &d).map(|plan| (plan, false))
    }

    fn discord_maxsize_dialog(limit_mb: u32) -> ExportDialog {
        ExportDialog {
            name: String::new(),
            dir: PathBuf::new(),
            height: 0,
            fps: 0,
            quality: Quality::MaxSize,
            size_mb: clamp_size_mb(limit_mb.saturating_sub(1)),
        }
    }

    /// Inspector Editar: una pieza (con sus ediciones) o toda la línea de tiempo.
    pub(super) fn copy_for_discord_inspector(&mut self) {
        if let Some((ti, i)) = self.single() {
            self.copy_piece_for_discord(ti, i);
        } else {
            self.copy_timeline_for_discord();
        }
    }

    fn copy_piece_for_discord(&mut self, ti: usize, i: usize) {
        if self.job.is_some() {
            return;
        }
        let (vt, vi) = self.export_piece_video(ti, i);
        let p = self.tracks[vt].clips[vi].clone();
        let limit_mb = if crate::discord::DISCORD_LIMITS_MB.contains(&self.discord_copy_limit_mb) {
            self.discord_copy_limit_mb
        } else {
            crate::discord::DEFAULT_LIMIT_MB
        };
        let cap = crate::discord::limit_bytes(limit_mb);
        let intact = self.piece_intact_for_file_copy(&p);
        if intact {
            if let Ok(m) = std::fs::metadata(&p.path) {
                if m.len() <= cap {
                    self.set_message(Some(copy_feedback(crate::clipboard::copy_file(&p.path), p.path)));
                    return;
                }
            }
        }
        let Some(edit) = self.edit_for_piece(vt, vi) else {
            self.set_message(Some((
                false,
                tr!(
                    "No se pudo preparar el video para exportar.",
                    "Couldn't prepare the video for export.",
                    "Não foi possível preparar o vídeo para exportação."
                )
                .into(),
                None,
            )));
            return;
        };
        let mut sources = vec![p.path.clone()];
        for c in &edit.cam_clips {
            if !sources.contains(&c.path) {
                sources.push(c.path.clone());
            }
        }
        self.start_discord_size_export(&edit, limit_mb, sources);
    }

    pub(super) fn timeline_source_paths(&self) -> Vec<PathBuf> {
        let mut v = Vec::new();
        for t in &self.tracks {
            for c in &t.clips {
                if !v.contains(&c.path) {
                    v.push(c.path.clone());
                }
                if !library::is_cam(&c.path) {
                    let cam = library::cam_pair(&c.path);
                    if cam.exists() && !v.contains(&cam) {
                        v.push(cam);
                    }
                }
            }
        }
        v
    }

    /// «Copiar para Discord» de la línea de tiempo entera (sin modificar piezas).
    pub(super) fn copy_timeline_for_discord(&mut self) {
        if self.job.is_some() || self.is_empty() {
            return;
        }
        let edit = self.edit();
        let limit_mb = if crate::discord::DISCORD_LIMITS_MB.contains(&self.discord_copy_limit_mb) {
            self.discord_copy_limit_mb
        } else {
            crate::discord::DEFAULT_LIMIT_MB
        };
        let cap = crate::discord::limit_bytes(limit_mb);
        let d = ExportDialog {
            name: format!("ClipEz_discord_{}", file_stamp()),
            dir: self.export_output_dir(),
            height: self.prefs.export_height,
            fps: self.prefs.export_fps,
            quality: Quality::Recommended,
            size_mb: clamp_size_mb(self.prefs.export_size_mb),
        };
        let Some(plan) = self.export_plan_for(&edit, &d) else {
            self.set_message(Some((
                false,
                tr!("No hay video para exportar.", "There's no video to export.", "Não há vídeo para exportar.").into(),
                None,
            )));
            return;
        };
        if plan.bytes as u64 <= cap {
            if self.prefs.export_dir.is_none() {
                self.prefs.export_dir = Some(tr!("Exportados", "Exports", "Exportados").into());
                self.prefs.save();
            }
            self.pause();
            self.set_message(None);
            self.start_export(&edit, &d, &plan, Some(cap), self.timeline_source_paths());
            return;
        }
        self.start_discord_size_export(&edit, limit_mb, self.timeline_source_paths());
    }

    fn start_discord_size_export(&mut self, edit: &media::Edit, limit_mb: u32, sources: Vec<PathBuf>) {
        if self.prefs.export_dir.is_none() {
            self.prefs.export_dir = Some(tr!("Exportados", "Exports", "Exportados").into());
            self.prefs.save();
        }
        let cap = crate::discord::limit_bytes(limit_mb);
        let target_mb = clamp_size_mb(limit_mb.saturating_sub(1));
        let d = ExportDialog {
            name: format!("ClipEz_discord_{}", file_stamp()),
            dir: self.export_output_dir(),
            height: 0,
            fps: 0,
            quality: Quality::MaxSize,
            size_mb: target_mb,
        };
        let Some(plan) = self.export_plan_for(edit, &d) else {
            self.set_message(Some((
                false,
                tr!("No hay video para exportar.", "There's no video to export.", "Não há vídeo para exportar.").into(),
                None,
            )));
            return;
        };
        self.pause();
        self.set_message(None);
        self.start_export(edit, &d, &plan, Some(cap), sources);
    }

    /// «Copiar para Discord»: al portapapeles si entra; si no, exporta «Por tamaño» sin tocar la línea de tiempo.
    pub(super) fn copy_for_discord(&mut self, path: PathBuf) {
        if self.job.is_some() {
            return;
        }
        let limit_mb = if crate::discord::DISCORD_LIMITS_MB.contains(&self.discord_copy_limit_mb) {
            self.discord_copy_limit_mb
        } else {
            crate::discord::DEFAULT_LIMIT_MB
        };
        let cap = crate::discord::limit_bytes(limit_mb);
        let file_len = match std::fs::metadata(&path) {
            Ok(m) => m.len(),
            Err(_) => {
                self.set_message(Some((
                    false,
                    tr!("No se pudo leer el archivo.", "Couldn't read the file.", "Não foi possível ler o arquivo.").into(),
                    None,
                )));
                return;
            }
        };
        if file_len <= cap {
            self.set_message(Some(copy_feedback(crate::clipboard::copy_file(&path), path)));
            return;
        }
        let Some(edit) = self.edit_for_paths(std::slice::from_ref(&path)) else {
            self.set_message(Some((
                false,
                tr!(
                    "No se pudo preparar el video para exportar.",
                    "Couldn't prepare the video for export.",
                    "Não foi possível preparar o vídeo para exportação."
                )
                .into(),
                None,
            )));
            return;
        };
        self.start_discord_size_export(&edit, limit_mb, vec![path]);
    }

    /// Lo que va a salir con las opciones del diálogo (línea de tiempo actual).
    fn export_plan(&self, d: &ExportDialog) -> Option<ExportPlan> {
        self.export_plan_for(&self.edit(), d)
    }

    /// Plan de exportación para un `Edit` dado (línea de tiempo o armado aparte).
    fn export_plan_for(&self, edit: &media::Edit, d: &ExportDialog) -> Option<ExportPlan> {
        let src = self.loader.probe(&edit.first_video()?.path)?;
        let total_s = (edit.len() as f64 / 1e7).max(0.1);
        let src_fps = src.fps().max(1.0);
        let (mut ow, mut oh) = media::canvas_size((src.width, src.height), edit.ratio, d.height);
        let mut ofps = if d.fps == 0 || d.fps as f64 >= src_fps - 0.5 { src_fps } else { d.fps as f64 };
        if d.quality == Quality::MaxSize {
            ofps = size_max_fps(d.fps, src_fps);
        }
        let original = d.height == 0 && d.fps == 0 && d.quality == Quality::Recommended;

        // ¿Se puede copiar sin recodificar? Una sola pista de piezas pegadas, del mismo formato y con
        // cortes en fotogramas clave; con la cámara visible en algún tramo, no (hay que componerla).
        let info = self.loader.info.lock().unwrap();
        let parts = edit.copy_parts((src.width, src.height));
        let mut copy = Some(original && parts.is_some() && !edit.cam_on());
        for p in parts.unwrap_or_default() {
            let i = info.get(&p.path);
            let same = i.and_then(|i| i.probe.as_ref()).is_some_and(|q| q.same_format(&src));
            if !same {
                copy = Some(false);
            }
            match i.and_then(|i| i.keyframes.as_ref()) {
                Some(k) => {
                    if !media::on_keyframe(k, p.src_in) {
                        copy = Some(false);
                    }
                }
                None => {
                    if copy == Some(true) {
                        copy = None; // todavía no se sabe
                    }
                }
            }
        }
        let copy_size: f64 = parts
            .unwrap_or_default()
            .iter()
            .map(|p| {
                let size = std::fs::metadata(&p.path).map_or(0, |m| m.len()) as f64;
                let dur = info.get(&p.path).and_then(|i| i.probe.as_ref()).map(|q| q.duration).unwrap_or(1).max(1) as f64;
                size * p.len as f64 / dur
            })
            .sum();
        drop(info);

        let (bitrate, constant) = match d.quality {
            Quality::MaxSize => {
                let bits = size_video_bitrate(clamp_size_mb(d.size_mb), total_s);
                (bits.clamp(300_000.0, 80_000_000.0) as u32, true)
            }
            q => {
                let b = ow as f64 * oh as f64 * ofps * q.bits_per_pixel();
                (b.clamp(1_500_000.0, 80_000_000.0) as u32, false)
            }
        };
        let mut size_wont_fit = false;
        if d.quality == Quality::MaxSize {
            let chosen_short = ow.min(oh);
            let cap = clamp_size_mb(d.size_mb) as f64 * 1_000_000.0;
            let (short, _) = fit_short_side(chosen_short, ofps, bitrate as f64, total_s, cap);
            let (_, wont) = fit_short_side(chosen_short, ofps.min(30.0), bitrate as f64, total_s, cap);
            size_wont_fit = wont;
            if short != chosen_short {
                let (w, h) = media::canvas_size((src.width, src.height), edit.ratio, short);
                ow = w;
                oh = h;
            }
        }
        let render_bytes = (bitrate as f64 + 192_000.0) * total_s / 8.0;
        let low = (bitrate as f64) / (ow as f64 * oh as f64 * ofps) < 0.045;
        Some(ExportPlan {
            width: ow,
            height: oh,
            fps: ofps,
            bitrate,
            constant,
            copy,
            bytes: if copy == Some(true) { copy_size } else { render_bytes },
            seconds: total_s,
            original,
            low_quality: low,
            size_wont_fit,
        })
    }

    pub(super) fn export_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.export_dlg.take() else { return };
        let edit = self.edit();
        let src = edit.first_video().and_then(|c| self.loader.probe(&c.path));
        // Las resoluciones son del lado corto (1080p también en un video vertical).
        let (src_h, src_fps) = src
            .as_ref()
            .map(|s| {
                let (w, h) = media::canvas_size((s.width, s.height), edit.ratio, 0);
                (w.min(h), s.fps().round() as u32)
            })
            .unwrap_or((1080, 60));
        let plan = self.export_plan(&d);
        let max_h = (ctx.screen_rect().height() - 240.0).max(200.0);
        let mut action = 0;
        let title = tr!("Exportar video", "Export video", "Exportar vídeo");
        let sub = tr!("Elegí cómo querés guardar tu video.", "Choose how you want to save your video.", "Escolha como quer salvar seu vídeo.");
        let x = modal(ctx, "export", title, sub, 720.0, |ui| {
            modal_body(ui, |ui| {
                // Con la ventana baja, el cuerpo se desplaza y los botones de abajo siguen a la vista.
                egui::ScrollArea::vertical().max_height(max_h).auto_shrink([false, true]).show(ui, |ui| {
                    caption(ui, tr!("Archivo", "File", "Arquivo"));
                    row(ui, tr!("Nombre", "Name", "Nome"), 170.0, |ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut d.name)
                                .desired_width(ui.available_width() - 50.0)
                                .margin(egui::vec2(10.0, 7.0))
                                .font(egui::FontId::proportional(14.0)),
                        );
                        ui.label(RichText::new(".mp4").color(muted()));
                    });
                    row(ui, tr!("Guardar en", "Save to", "Salvar em"), 170.0, |ui| {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if button(ui, tr!("Cambiar", "Change", "Alterar"), Kind::Secondary).clicked() {
                                let dialog = rfd::FileDialog::new().set_title(tr!("Carpeta de destino", "Destination folder", "Pasta de destino"));
                                if let Some(p) = dialog.set_directory(&d.dir).pick_folder() {
                                    d.dir = p;
                                }
                            }
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                ui.add(egui::Label::new(RichText::new(d.dir.display().to_string()).color(muted())).truncate());
                            });
                        });
                    });
                    ui.add_space(10.0);
                    caption(ui, tr!("Formato", "Format", "Formato"));
                    let orig_res = format!("Original · {src_h}p");
                    let mut res_opts: Vec<(u32, String)> = vec![(0, orig_res)];
                    for h in [1440u32, 1080, 720] {
                        if h < src_h {
                            res_opts.push((h, format!("{h}p")));
                        }
                    }
                    row(ui, tr!("Resolución", "Resolution", "Resolução"), 170.0, |ui| {
                        let opts: Vec<(u32, &str)> = res_opts.iter().map(|(v, l)| (*v, l.as_str())).collect();
                        choice(ui, &mut d.height, &opts);
                    });
                    let orig_fps = format!("Original · {src_fps}");
                    let mut fps_opts: Vec<(u32, String)> = vec![(0, orig_fps)];
                    for f in [60u32, 30] {
                        if f < src_fps {
                            fps_opts.push((f, f.to_string()));
                        }
                    }
                    row(ui, tr!("Cuadros por segundo", "Frames per second", "Quadros por segundo"), 170.0, |ui| {
                        let opts: Vec<(u32, &str)> = fps_opts.iter().map(|(v, l)| (*v, l.as_str())).collect();
                        choice(ui, &mut d.fps, &opts);
                    });
                    row(ui, tr!("Calidad", "Quality", "Qualidade"), 170.0, |ui| {
                        dropdown(
                            ui,
                            &mut d.quality,
                            &[
                                (Quality::Recommended, tr!("Recomendada", "Recommended", "Recomendada")),
                                (Quality::High, tr!("Alta", "High", "Alta")),
                                (Quality::Medium, tr!("Media", "Medium", "Média")),
                                (Quality::Low, tr!("Baja", "Low", "Baixa")),
                                (Quality::MaxSize, tr!("Por tamaño", "By size", "Por tamanho")),
                            ],
                        );
                    });
                    if d.quality == Quality::MaxSize {
                        row(ui, tr!("Tamaño máximo", "Maximum size", "Tamanho máximo"), 170.0, |ui| {
                            seg(ui, &mut d.size_mb, &SIZE_PRESETS.map(|mb| (mb, match mb { 10 => "10 MB", 20 => "20 MB", 25 => "25 MB", 50 => "50 MB", _ => "100 MB" })));
                            ui.add_space(8.0);
                            ui.label(RichText::new(tr!("Otro", "Other", "Outro")).color(muted()));
                            let mut custom = d.size_mb as f64;
                            if ui.add(egui::DragValue::new(&mut custom).range(SIZE_MB_MIN as f64..=SIZE_MB_MAX as f64).speed(1.0).suffix(" MB")).changed() {
                                d.size_mb = clamp_size_mb(custom.round() as u32);
                            }
                        });
                    }
                    ui.add_space(10.0);
                    note_box(ui, |ui| match &plan {
                        Some(p) => {
                            let format = if p.copy == Some(true) {
                                format!("{}×{} · {:.0} fps · {}", p.width, p.height, p.fps, tr!("igual al original", "same as the original", "igual ao original"))
                            } else {
                                format!("{}×{} · {:.0} fps · {:.1} Mbps · MP4 H.264", p.width, p.height, p.fps, p.bitrate as f64 / 1e6)
                            };
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(format).family(bold()).color(text()));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.label(RichText::new(format!("~{}", fmt_bytes(p.bytes))).family(bold()).size(16.0).color(text()));
                                });
                            });
                            let how = match p.copy {
                                Some(true) => tr!(
                                    "Se copia sin recodificar: es instantáneo y no pierde calidad.",
                                    "It's copied without re-encoding: instant and lossless.",
                                    "É copiado sem recodificar: é instantâneo e não perde qualidade."
                                )
                                .to_string(),
                                None => tr!(
                                    "Si los cortes caen en fotogramas clave se copia al instante; si no, se renderiza con la GPU.",
                                    "If the cuts land on keyframes it's copied instantly; if not, it's rendered on the GPU.",
                                    "Se os cortes caírem em quadros-chave é copiado na hora; se não, é renderizado na GPU."
                                )
                                .to_string(),
                                Some(false) => {
                                    let secs = fmt_secs((p.seconds / 3.0).ceil().max(1.0) as u32);
                                    match p.original {
                                        true => trf!(
                                            "Se renderiza con la GPU para cortar justo donde marcaste: tarda unos {secs}.",
                                            "It's rendered on the GPU to cut exactly where you marked: takes about {secs}.",
                                            "É renderizado na GPU para cortar exatamente onde você marcou: leva uns {secs}."
                                        ),
                                        false => trf!(
                                            "Se renderiza con la GPU: tarda unos {secs}.",
                                            "It's rendered on the GPU: takes about {secs}.",
                                            "É renderizado na GPU: leva uns {secs}."
                                        ),
                                    }
                                }
                            };
                            let len = fmt_time((p.seconds * 1e7) as i64);
                            ui.label(RichText::new(trf!("Duración {len} · {how}", "Duration {len} · {how}", "Duração {len} · {how}")).size(12.5).color(muted()));
                            if d.quality == Quality::MaxSize && p.size_wont_fit {
                                ui.label(
                                    RichText::new(tr!(
                                        "Ni bajando a 480p y 30 fps este video entra en ese tamaño. Podés exportar igual, pero puede quedar más grande que el tope.",
                                        "Even at 480p and 30 fps this video does not fit that size. You can still export, but it may end up larger than the limit.",
                                        "Nem em 480p e 30 fps este vídeo cabe nesse tamanho. Você ainda pode exportar, mas pode ficar maior que o limite."
                                    ))
                                        .size(12.5)
                                        .color(danger()),
                                );
                            }
                            if d.quality == Quality::MaxSize && size_bitrate_low(clamp_size_mb(d.size_mb), p.seconds) {
                                ui.label(
                                    RichText::new(tr!(
                                        "Con ese tamaño el bitrate queda por debajo de 300 kbps y la imagen se va a ver muy mal. Podés exportar igual.",
                                        "At that size the bitrate falls below 300 kbps and the picture will look very bad. You can still export.",
                                        "Com esse tamanho o bitrate fica abaixo de 300 kbps e a imagem vai ficar muito ruim. Você ainda pode exportar."
                                    ))
                                        .size(12.5)
                                        .color(danger()),
                                );
                            }
                            if p.low_quality {
                                ui.label(
                                    RichText::new(tr!(
                                        "Con ese tamaño la imagen se va a ver con poca calidad. Probá bajar la resolución o los cuadros por segundo.",
                                        "At that size the picture will look low quality. Try lowering the resolution or the frames per second.",
                                        "Com esse tamanho a imagem vai ficar com pouca qualidade. Tente baixar a resolução ou os quadros por segundo."
                                    ))
                                        .size(12.5)
                                        .color(danger()),
                                );
                            }
                        }
                        None => {
                            let msg = tr!(
                                "No hay video para exportar: mostrá una pista de video o agregá un clip.",
                                "There's no video to export: show a video track or add a clip.",
                                "Não há vídeo para exportar: mostre uma faixa de vídeo ou adicione um clipe."
                            );
                            ui.label(RichText::new(msg).color(danger()));
                        }
                    });
                });
            });
            modal_footer(ui, |ui| {
                if button_sized(ui, tr!("Restablecer", "Reset", "Restaurar"), Kind::Secondary, egui::vec2(0.0, 38.0))
                    .on_hover_text(tr!("Volver a Original / Recomendada", "Back to Original / Recommended", "Voltar para Original / Recomendada"))
                    .clicked()
                {
                    d.height = 0;
                    d.fps = 0;
                    d.quality = Quality::Recommended;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let ok = plan.is_some() && !d.name.trim().is_empty();
                    let r = ui.add_enabled_ui(ok, |ui| icon_button(ui, Glyph::Export, tr!("Exportar", "Export", "Exportar"), Kind::Secondary, egui::vec2(130.0, 38.0))).inner;
                    if r.clicked() {
                        action = 2;
                    }
                    if button_sized(ui, tr!("Cancelar", "Cancel", "Cancelar"), Kind::Secondary, egui::vec2(120.0, 38.0)).clicked() {
                        action = 1;
                    }
                });
            });
        });
        if x {
            action = 1;
        }
        let enter = ctx.input(|i| i.key_pressed(egui::Key::Enter));
        if action == 1 {
            return;
        }
        if action == 2 || (enter && plan.is_some() && !d.name.trim().is_empty()) {
            if let Some(p) = plan {
                self.remember_export(&d);
                let edit = self.edit();
                self.start_export(&edit, &d, &p, None, Vec::new());
            }
            return;
        }
        self.export_dlg = Some(d);
    }

    fn remember_export(&mut self, d: &ExportDialog) {
        self.prefs.export_height = d.height;
        self.prefs.export_fps = d.fps;
        self.prefs.export_quality = d.quality;
        self.prefs.export_size_mb = clamp_size_mb(d.size_mb);
        let rel = d.dir.strip_prefix(&self.cfg.output_dir).map(Path::to_path_buf);
        self.prefs.export_dir = Some(rel.unwrap_or_else(|_| d.dir.clone()));
        self.prefs.save();
    }

    fn start_export(&mut self, edit: &media::Edit, d: &ExportDialog, plan: &ExportPlan, copy_limit: Option<u64>, sources: Vec<PathBuf>) {
        let clean = library::clean_name(&d.name);
        let _ = std::fs::create_dir_all(&d.dir); // la de Exportados no existe hasta la primera exportación
        let mut out = d.dir.join(format!("{clean}.mp4"));
        let mut n = 2;
        while out.exists() {
            out = d.dir.join(format!("{clean} ({n}).mp4"));
            n += 1;
        }
        let edit = edit.clone();
        let target = (!plan.original).then_some(media::Target {
            height: if d.quality == Quality::MaxSize { plan.width.min(plan.height) } else { d.height },
            fps: if d.quality == Quality::MaxSize { plan.fps.round().max(1.0) as u32 } else { d.fps },
            bitrate: plan.bitrate,
            constant: plan.constant,
        });
        let opts = media::ExportOpts { bitrate: plan.bitrate, target };
        let size_cap = (d.quality == Quality::MaxSize).then_some((clamp_size_mb(d.size_mb) as u64 * 1_000_000, clamp_size_mb(d.size_mb)));
        let progress = Arc::new(Progress::new());
        {
            let (p, out, ctx) = (progress.clone(), out.clone(), self.ctx.clone());
            std::thread::spawn(move || {
                let _mf = Mf::init();
                let r = export_with_size_retry(&edit, &out, &opts, &p, size_cap.map(|c| c.0));
                if let Err(e) = &r {
                    crate::log::log(&format!("exportar: {e:?}"));
                }
                *p.result.lock().unwrap() = Some(r.map_err(|e| e.to_string()));
                ctx.request_repaint();
            });
        }
        if copy_limit.is_none() {
            self.set_message(None);
        }
        self.job = Some(ExportJob { progress, out, size_cap, copy_limit, sources });
    }

    pub(super) fn poll_export(&mut self) {
        let Some(job) = &self.job else { return };
        let res = job.progress.result.lock().unwrap().take();
        match res {
            Some(Ok(mode)) => {
                let job = self.job.take().unwrap();
                if !job.sources.is_empty() {
                    let source_bytes: u64 = job
                        .sources
                        .iter()
                        .filter_map(|p| std::fs::metadata(p).ok().map(|m| m.len()))
                        .sum();
                    if source_bytes > 0 {
                        library::write_export_meta(&job.out, source_bytes);
                    }
                }
                if let Some(cap) = job.copy_limit {
                    let actual = std::fs::metadata(&job.out).map(|m| m.len()).unwrap_or(0);
                    if actual <= cap {
                        self.set_message(Some(copy_feedback(crate::clipboard::copy_file(&job.out), job.out)));
                    } else {
                        let mb = format!("{:.1}", actual as f64 / 1_000_000.0);
                        let lim = format!("{:.0}", cap as f64 / 1_000_000.0);
                        self.set_message(Some((
                            false,
                            trf!(
                                "Exporté el video ({mb} MB) pero sigue siendo más grande que el límite de Discord ({lim} MB).",
                                "Exported the video ({mb} MB) but it's still larger than Discord's limit ({lim} MB).",
                                "Exportei o vídeo ({mb} MB), mas ainda é maior que o limite do Discord ({lim} MB)."
                            ),
                            Some(job.out),
                        )));
                    }
                    self.request_scan();
                    return;
                }
                let name = job.out.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                let over = job.size_cap.and_then(|(cap, mb)| {
                    let actual = std::fs::metadata(&job.out).ok()?.len();
                    (actual > cap).then_some((actual, mb))
                });
                if let Some((actual, mb)) = over {
                    let size = format!("{:.1}", actual as f64 / 1_000_000.0);
                    let msg = trf!(
                        "Listo: {name}, pero quedó en {size} MB y el tope era {mb} MB.",
                        "Done: {name}, but it ended up at {size} MB and the limit was {mb} MB.",
                        "Pronto: {name}, mas ficou em {size} MB e o limite era {mb} MB."
                    );
                    self.set_message(Some((false, msg, Some(job.out))));
                } else {
                    self.set_message(Some((true, trf!("Listo: {name} ({mode})", "Done: {name} ({mode})", "Pronto: {name} ({mode})"), Some(job.out))));
                }
                self.request_scan();
            }
            Some(Err(e)) => {
                let canceled = job.progress.cancel.load(std::sync::atomic::Ordering::Relaxed);
                let msg = if canceled {
                    tr!("Exportación cancelada.", "Export canceled.", "Exportação cancelada.").to_string()
                } else {
                    trf!("No se pudo exportar: {e}", "Couldn't export: {e}", "Não foi possível exportar: {e}")
                };
                self.set_message(Some((false, msg, None)));
                self.job = None;
            }
            None => self.ctx.request_repaint_after(Duration::from_millis(100)),
        }
    }
}

impl From<String> for Quality {
    fn from(s: String) -> Self {
        Quality::from_id(&s)
    }
}

impl From<Quality> for &'static str {
    fn from(q: Quality) -> Self {
        q.id()
    }
}

/// Resolución y cuadros por segundo: con una sola opción (un clip chico o lento) no hay nada que elegir, así que va como
/// texto y no como un selector con su única opción resaltada.
fn choice<T: PartialEq + Copy>(ui: &mut egui::Ui, v: &mut T, opts: &[(T, &str)]) {
    match opts {
        [(only, label)] => {
            *v = *only;
            ui.label(RichText::new(*label).color(text()));
        }
        _ => {
            seg(ui, v, opts);
        }
    }
}

/// Mensaje del aviso después de copiar un archivo al portapapeles. Conserva la ruta para que sigan los botones.
pub(super) fn copy_feedback(result: Result<(), crate::clipboard::CopyError>, path: PathBuf) -> (bool, String, Option<PathBuf>) {
    match result {
        Ok(()) => (true, tr!("Archivo copiado", "File copied", "Arquivo copiado").to_string(), Some(path)),
        Err(crate::clipboard::CopyError::Busy) => (
            false,
            tr!(
                "No se pudo copiar: el portapapeles está ocupado. Probá de nuevo.",
                "Couldn't copy: the clipboard is busy. Try again.",
                "Não foi possível copiar: a área de transferência está ocupada. Tente de novo."
            )
            .to_string(),
            Some(path),
        ),
        Err(crate::clipboard::CopyError::Missing) => (
            false,
            tr!("No se pudo copiar: el archivo ya no está.", "Couldn't copy: the file is gone.", "Não foi possível copiar: o arquivo não está mais lá.").to_string(),
            Some(path),
        ),
        Err(_) => (
            false,
            tr!("No se pudo copiar el archivo.", "Couldn't copy the file.", "Não foi possível copiar o arquivo.").to_string(),
            Some(path),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_include_20_and_keep_the_others() {
        assert_eq!(SIZE_PRESETS, [10, 20, 25, 50, 100]);
    }

    #[test]
    fn custom_size_is_clamped_to_5_through_500() {
        assert_eq!(clamp_size_mb(0), 5);
        assert_eq!(clamp_size_mb(4), 5);
        assert_eq!(clamp_size_mb(5), 5);
        assert_eq!(clamp_size_mb(20), 20);
        assert_eq!(clamp_size_mb(500), 500);
        assert_eq!(clamp_size_mb(501), 500);
    }

    #[test]
    fn low_bitrate_warning_for_long_small_export_only() {
        // 300 s a 5 MB: 5e6 * 8 * 0.94 / 300 - 192000 = -66666... < 300 kbps
        assert!(size_bitrate_low(5, 300.0));
        // 30 s a 10 MB y 60 s a 20 MB quedan muy por encima de 300 kbps
        assert!(!size_bitrate_low(10, 30.0));
        assert!(!size_bitrate_low(20, 60.0));
        let bits = size_video_bitrate(10, 30.0);
        assert!(bits > 300_000.0);
        let bytes = (bits + 192_000.0) * 30.0 / 8.0;
        assert!(bytes <= 10_000_000.0, "{bytes}");
        let bits20 = size_video_bitrate(20, 60.0);
        let bytes20 = (bits20 + 192_000.0) * 60.0 / 8.0;
        assert!(bytes20 <= 20_000_000.0, "{bytes20}");
    }

    #[test]
    fn max_size_fps_is_capped_at_60_without_upscaling() {
        assert_eq!(size_max_fps(0, 197.68), 60.0);
        assert_eq!(size_max_fps(120, 197.68), 60.0);
        assert_eq!(size_max_fps(60, 197.68), 60.0);
        assert_eq!(size_max_fps(30, 197.68), 30.0);
        assert_eq!(size_max_fps(0, 30.0), 30.0);
        assert_eq!(size_max_fps(60, 30.0), 30.0);
    }

    #[test]
    fn retry_target_scales_bitrate_and_drops_to_30_fps() {
        assert_eq!(retry_target(2_315_000, 60, 10_000_000, 10_000_000), None);
        assert_eq!(retry_target(2_315_000, 60, 10_000_000, 9_000_000), None);
        let (fps, bitrate) = retry_target(2_315_000, 60, 10_000_000, 15_305_637).unwrap();
        assert_eq!(fps, 30);
        let expect = (2_315_000.0 * (10_000_000.0 / 15_305_637.0) * 0.95) as u32;
        assert_eq!(bitrate, expect);
        let (fps24, _) = retry_target(2_315_000, 24, 10_000_000, 15_000_000).unwrap();
        assert_eq!(fps24, 24);
    }

    #[test]
    fn size_fit_lowers_resolution_but_never_raises_it() {
        // 120 s a 10 MB: el bitrate de video pedido queda cerca de 435 kbps.
        let bits = size_video_bitrate(10, 120.0).clamp(300_000.0, 80_000_000.0);
        let (short, _) = fit_short_side(1080, 60.0, bits, 120.0, 10_000_000.0);
        assert_eq!(short, 480);
        let (short30, wont) = fit_short_side(1080, 30.0, bits, 120.0, 10_000_000.0);
        assert_eq!(short30, 480);
        assert!(!wont);
        let (short720, _) = fit_short_side(720, 30.0, bits, 120.0, 10_000_000.0);
        assert!(short720 <= 720);
        let (short480, _) = fit_short_side(480, 30.0, bits, 120.0, 10_000_000.0);
        assert_eq!(short480, 480);
        // 30 s a 10 MB entra en 1080p.
        let bits30 = size_video_bitrate(10, 30.0).clamp(300_000.0, 80_000_000.0);
        let (keep, wont30) = fit_short_side(1080, 60.0, bits30, 30.0, 10_000_000.0);
        assert_eq!(keep, 1080);
        assert!(!wont30);
    }

    #[test]
    fn cancelling_retry_removes_first_output_and_retry_file() {
        let dir = std::env::temp_dir().join(format!("clippy-cancel-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("clip.mp4");
        std::fs::write(&out, b"first").unwrap();
        std::fs::write(out.with_extension("retry.mp4"), b"retry").unwrap();
        std::fs::write(out.with_extension("clippy-tmp.mp4"), b"tmp").unwrap();
        discard_export_files(&out);
        assert!(!out.exists());
        assert!(!out.with_extension("retry.mp4").exists());
        assert!(!out.with_extension("clippy-tmp.mp4").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
