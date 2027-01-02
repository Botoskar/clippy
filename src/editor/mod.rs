//! Editor de clips estilo CapCut (proceso aparte: `clippy.exe --editor`).
//! Biblioteca a la izquierda, vista previa al centro, ajustes del clip a la derecha y
//! línea de tiempo abajo con pistas de video (miniaturas) y de audio (forma de onda).
//! Al cerrar la ventana el proceso termina.

mod browser;
pub mod library;
mod library_view;
mod outbox;
pub(crate) mod palette;
mod inspector;
mod media;
mod player;
mod prefs;
mod preview;
pub(crate) mod shortcuts;
mod stretch;
mod export;
mod panels;
mod playback;
mod session;
pub mod shell;
mod timeline;
#[cfg(feature = "devtools")]
pub mod devtools;

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Align2, Color32, FontId, Layout, Margin, RichText, Stroke};

use crate::app::appearance::{self, UiPrefs};
use crate::app::mode::{find_tray, Window};
use crate::app::status::{self, Status};
use crate::app::update;
use crate::config::{self, Config};
use crate::i18n::{tr, trf};
use crate::mf::Mf;
use crate::ui_kit::theme::*;
use crate::ui_kit::watch::Watcher;
use crate::ui_kit::window::{maximize_once, single_instance, window_options, DiskSpace};
use crate::ui::theme::{PANEL_GAP, SECTION_GAP, SHADOW_ALLOWANCE};

use shortcuts::Act;
pub(crate) use shortcuts::Combo;
pub(crate) use shortcuts::combo_pressed;

/// Tecla configurada para la paleta (la lee Ajustes, que no carga las preferencias del editor).
pub(crate) fn palette_binding() -> Combo {
    shortcuts::binding(&Prefs::load().keys, Act::Palette)
}

/// Texto de la tecla de la paleta para mostrar en su recuadro ("Ctrl + K").
pub(crate) fn palette_label() -> String {
    shortcuts::short(&Prefs::load().keys, Act::Palette)
}
use library::{Asset, Loader};
use prefs::Prefs;
use player::Clock;
use playback::{Layer, Voice};
use timeline::{Snapshot, Track, TrackKind};
use export::{ExportDialog, ExportJob, ExportPlan};
use panels::{Drag, Menu};
use browser::{Browser, ScanJob};
use media::Overlay;
use preview::{CropEdit, FrameDrag, Fullscreen};

/// Tamaño mínimo de la ventana: el editor entra en modo Biblioteca angosto (~780 px) y la vista
/// de edición conserva los paneles mínimos. También entra maximizada en 1366×768 al 125 %.
const MIN_SIZE: [f32; 2] = [780.0, 540.0];
/// Los paneles se agrandan o achican arrastrando su borde, sin pasar de estos límites (y de un 45 % del
/// ancho o un 60 % del alto de la ventana), así la vista previa nunca desaparece.
const SIDE_MIN: f32 = 220.0;
const TIMELINE_MIN: f32 = 200.0;
const PREVIEW_MIN_W: f32 = 320.0;
/// Lo menos que queda para la vista previa (con su barra de abajo): en una ventana baja, la línea de tiempo cede alto
/// antes de que la imagen desaparezca.
const PREVIEW_MIN_H: f32 = 180.0;
/// Alto de la barra de arriba y aire dentro del panel de la línea de tiempo.
const TIMELINE_PAD: egui::Vec2 = egui::vec2(14.0, 10.0);

pub fn run(file: Option<PathBuf>) {
    let win = Window::Editor;
    let Some(_mutex) = single_instance(&win.mutex(), || win.find()) else { return };
    let title = win.title();
    let _ = eframe::run_native(
        &title,
        window_options(&title, MIN_SIZE),
        Box::new(move |cc| Ok(Box::new(EditorApp::new(cc.egui_ctx.clone(), file)))),
    );
}

/// Envío a Discord en segundo plano (WinHTTP en streaming).
pub(super) struct DiscordUploadJob {
    pub(super) progress: std::sync::Arc<crate::discord::UploadProgress>,
    pub(super) result: std::sync::Arc<std::sync::Mutex<Option<Result<(), crate::discord::DiscordError>>>>,
    pub(super) file: PathBuf,
    pub(super) from_library: bool,
}

/// Trabajo en segundo plano del editor (exportar o subir a Discord): actualizar o salir en el medio lo
/// mataría, así que mientras haya algo de esto no se instala la actualización y el diálogo de salir avisa.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum BusyWork {
    None,
    Export,
    Discord,
    Both,
}

impl BusyWork {
    fn of(export: bool, discord: bool) -> Self {
        match (export, discord) {
            (true, true) => BusyWork::Both,
            (true, false) => BusyWork::Export,
            (false, true) => BusyWork::Discord,
            (false, false) => BusyWork::None,
        }
    }

    fn active(self) -> bool {
        self != BusyWork::None
    }

    /// Se puede instalar la actualización (y cerrar la ventana) sin cortar nada.
    fn allows_install(self) -> bool {
        !self.active()
    }
}

/// Pestañas de la ventana de la tuerca.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum HelpTab {
    Keys,
    Guide,
}

struct EditorApp {
    ctx: egui::Context,
    _mf: Mf,
    /// Solo se lee (carpeta de clips); la maneja la ventana de ajustes.
    cfg: Config,
    prefs: Prefs,
    loader: Loader,
    /// Los videos de la carpeta que se ve en la biblioteca.
    assets: Vec<Asset>,
    /// Catálogo completo (`scan_library`) para la vista Biblioteca.
    catalog: Vec<Asset>,
    /// Vista derivada del catálogo (filtro + orden + agrupación + contadores por carpeta), cacheada.
    catalog_view: Option<browser::CatalogView>,
    /// Versión del catálogo: sube en cada escaneo (invalida la vista cacheada).
    catalog_gen: u64,
    /// Versión de los favoritos (invalida la vista cacheada).
    favorites_gen: u64,
    /// Exportaciones en la carpeta de salida (vista Salida).
    outbox_assets: Vec<Asset>,
    scan_due: bool,
    last_scan: Option<Instant>,
    /// Pedidos de releer la biblioteca acumulados: si creció mientras un scan de fondo volaba, su resultado ya está viejo.
    scan_gen: u64,
    scan_job: Option<ScanJob>,
    imported: Vec<PathBuf>,
    favorites: std::collections::HashSet<PathBuf>,
    browser: Browser,
    /// Paleta de búsqueda global (Ctrl+K).
    palette: palette::Palette,
    /// Clip o juego pedido desde Ajustes: se aplica cuando el catálogo ya está escaneado.
    pending_nav_target: Option<crate::app::nav_request::Target>,
    /// Espacio en disco del volumen de clips (se actualiza al escanear).
    disk_space: Option<DiskSpace>,
    /// Límite Discord (20/50/100 MB) para «Copiar para Discord» en esta sesión del editor.
    discord_copy_limit_mb: u32,
    /// Avisa cuando cambia la carpeta de clips o la config (por ejemplo, un clip recién guardado).
    watcher: Watcher,

    tracks: Vec<Track>,
    /// Marcadores de la línea de tiempo, ordenados.
    markers: Vec<i64>,
    /// Proporción del lienzo (None = la del primer clip).
    ratio: Option<media::Ratio>,
    /// Cámara de la segunda pantalla (el `.cam.mp4` del clip principal), si hay y se muestra algo.
    cam: Option<Overlay>,
    /// Si alguna pieza de video tiene su `.cam.mp4` al lado (ver `has_cam`): se calcula una vez y se
    /// olvida cuando cambia la línea o se pide un escaneo (vigilante de la carpeta de clips incluido).
    has_cam_cache: Option<bool>,
    /// Reproductor del `.cam.mp4` (su archivo) y el gen del último cuadro publicado.
    cam_voice: Option<(PathBuf, player::Player)>,
    /// Última búsqueda de la cámara: la pieza activa y el instante de su archivo.
    cam_seeked: Option<(u64, i64)>,
    /// La cámara no se pudo abrir o decodificar (su archivo y el aviso), si pasó.
    cam_error: Option<(PathBuf, String)>,
    /// Aviso mientras se ve la cámara (por ahora, la sincronización aproximada sin corrimiento anotado).
    cam_warn: Option<String>,
    /// La pieza de cámara de la que ya se miró el aviso: no se vuelve a mirar (lee archivos) por cuadro.
    cam_warn_of: Option<u64>,
    /// Último cuadro de la cámara y el gen que lo produjo.
    cam_layer: Option<(egui::TextureHandle, u64)>,
    /// Cuánto se ve la cámara en el cursor (los fundidos de su pieza).
    cam_alpha: f32,
    next_id: u64,
    /// Las piezas elegidas (sus parejas unidas también lo están, aunque no figuren acá).
    selected: BTreeSet<u64>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,

    /// Dónde está el cursor de reproducción y si avanza.
    clock: Clock,
    playing: bool,
    voices: Vec<Voice>,
    idle: Vec<Voice>,
    /// Piezas que muestra la vista previa (de abajo hacia arriba) y cuánto se ve cada una.
    shown: Vec<(u64, f32)>,
    layers: Vec<Layer>,
    /// Recortando la imagen de una pieza en la vista previa.
    crop: Option<CropEdit>,
    /// Arrastrando un clip (moverlo o redimensionarlo) en el lienzo de la vista previa.
    frame_drag: Option<FrameDrag>,
    /// El clic del lienzo se lo llevó el clip (seleccionarlo o un arrastre): no reproduce ni pausa.
    frame_click_used: bool,
    /// La vista previa en pantalla completa.
    fullscreen: Option<Fullscreen>,

    zoom: f32,
    /// Zoom pedido (botones, deslizador, teclado o Ctrl + rueda); se aplica al dibujar la línea de tiempo,
    /// dejando quieta la x de pantalla que trae (o, si no trae, el cursor de reproducción).
    zoom_to: Option<(f32, Option<f32>)>,
    scroll_x: f32,
    set_scroll: Option<f32>,
    drag: Drag,
    drag_before: Option<Vec<Track>>,
    last_seek: Instant,
    /// Mientras se arrastra el cursor de reproducción: el tiempo bajo el mouse.
    scrub_t: Option<i64>,
    /// El último tiempo al que el scrub mandó buscar: mientras se reproduce el reloj avanza, así que comparar
    /// con él repetiría la misma búsqueda (al mantener el clic y al soltarlo).
    last_scrub_seek: Option<i64>,
    /// Mientras se arrastra un borde o una esquina con el imán: el punto donde quedó enganchado.
    snap: Option<i64>,
    /// Lo que se tocó con el clic derecho en la línea de tiempo.
    menu: Menu,
    /// Recién soltado un clip en otro lugar: cuándo y cuántos px le faltan a cada pieza para llegar.
    settle: Option<(f64, HashMap<u64, f32>)>,

    job: Option<ExportJob>,
    discord_job: Option<DiscordUploadJob>,
    /// Clip que superó el límite de Discord: (archivo, bytes, límite MB, desde biblioteca).
    discord_oversize: Option<(PathBuf, u64, Option<u32>, bool)>,
    message: Option<(bool, String, Option<PathBuf>)>,
    maximized: bool,
    /// Ventana de la tuerca abierta, y en qué pestaña.
    help: Option<HelpTab>,
    export_dlg: Option<ExportDialog>,
    /// Última estimación de «Copiar para Discord» del panel con la firma de lo que dependía
    /// (ver `discord_estimate_cached`): se recalcula sólo cuando algo de eso cambió.
    discord_est_cache: Option<(u64, Option<(ExportPlan, bool)>)>,
    /// Cuándo guardar la edición en session.json (hay un cambio sin guardar).
    save_at: Option<Instant>,
    confirm_close: bool,
    allow_close: bool,
    keys_editor: shortcuts::Editor,
    cfg_sig: Option<(std::time::SystemTime, u64)>,
    ui: UiPrefs,
    ui_sig: u64,
    system_theme_sig: Option<u32>,
    view: shell::View,
    main_running: bool,
    recorder: Status,
    banner_hidden: bool,
    /// Lluvia de logos de Xaste (easter egg): overlay de 30 FPS con su propio reloj.
    snow: crate::easter::logo_snow::LogoSnowSystem,
    snow_time: f64,
    /// Popup del selector rápido de tema/skin/acabado.
    style_popup: bool,
    /// Transición entre vistas del editor.
    view_anim: crate::ui::motion::SpringState,
    prev_view: shell::View,
    /// Versión nueva disponible para el botón "Actualizar" de la barra lateral.
    update: Option<(String, String)>,
    /// Confirmación de "Actualizar": versión y notas del release.
    confirm_update: Option<(String, Option<String>)>,
    updating: bool,
    /// Resultado del hilo de descarga: la ruta del .exe nuevo o el error. La instalación se lanza
    /// después, en el hilo de la interfaz, recién cuando no hay trabajo en curso (ver `finish_update`).
    update_status: std::sync::Arc<std::sync::Mutex<Option<Result<PathBuf, String>>>>,
    /// .exe nuevo ya descargado que espera a que termine una exportación o un envío a Discord.
    update_ready: Option<PathBuf>,
    /// Ya se avisó que la descarga quedó esperando a que termine el trabajo en curso.
    update_ready_noticed: bool,
    /// Se lanzó el instalador: no volver a lanzarlo mientras la ventana se cierra.
    update_installing: bool,
    /// Confirmación de "Salir" desde el menú de la barra lateral.
    confirm_quit: bool,
}

impl eframe::App for EditorApp {
    #[cfg(feature = "devtools")]
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        self.test_pointer(ctx, raw);
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        crate::ui::theme::tokens().bg_canvas.to_normalized_gamma_f32()
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.update_ui(ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_session();
    }
}

impl EditorApp {
    /// Un cuadro completo de la ventana del editor (sin el `Frame` de eframe, para poder correrlo sin ventana).
    pub(in crate::editor) fn update_ui(&mut self, ctx: &egui::Context) {
        maximize_once(ctx, &mut self.maximized, &Window::Editor.title());
        appearance::sync_system_theme(ctx, &self.ui, &mut self.system_theme_sig);
        self.poll_recorder();
        self.poll_scan();
        self.try_apply_pending_nav_target();
        self.poll_export();
        self.poll_discord();
        self.poll_copies();
        self.shortcuts(ctx);
        self.autosave();
        self.tick();
        self.update_texture();
        // También en pantalla completa: si se lanzó una actualización antes, tiene que terminar (y cerrar) igual.
        self.finish_update(ctx);
        if self.playing {
            // El hilo de video ya pide cuadro con cada imagen nueva; esto mueve el cursor entre una y otra.
            ctx.request_repaint_after(Duration::from_millis(16));
        }
        if self.fullscreen.is_some() {
            egui::CentralPanel::default().frame(egui::Frame::none()).show(ctx, |ui| self.fullscreen_view(ui));
            self.close_guard(ctx);
            self.drop_files(ctx);
            return;
        }
        let screen = ctx.screen_rect();
        let mut resized = false;
        crate::ui::theme::paint_ambient_backdrop(ctx, screen);
        if self.view != self.prev_view {
            self.prev_view = self.view;
            self.view_anim.snap(0.0);
        }
        self.view_anim.set_target(1.0);
        let vp = self.view_anim.update(crate::ui::motion::frame_dt(ctx)).clamp(0.0, 1.0);
        let v_op = 0.35 + 0.65 * vp;

        if self.view == shell::View::Edit {
            egui::TopBottomPanel::top("shell")
                .exact_height(shell::BAR_H)
                .show_separator_line(false)
                .frame(egui::Frame::none().inner_margin(Margin { left: PANEL_GAP, right: PANEL_GAP, top: 8.0, bottom: 6.0 }))
                .show(ctx, |ui| self.edit_bar(ui));
            if self.banner_visible() {
                egui::TopBottomPanel::top("banner")
                    .show_separator_line(false)
                    .frame(egui::Frame::none().fill(Color32::TRANSPARENT).inner_margin(Margin::symmetric(14.0, 0.0)))
                    .show(ctx, |ui| self.shell_banner(ui));
            }
            forget_panel_size(ctx, "timeline");
            let chrome = shell::BAR_H + if self.banner_visible() { 56.0 } else { 0.0 };
            // Hasta un 60 % del alto, dejando siempre lugar para la vista previa. Lo menos es lo que necesitan sus pistas
            // para que no se pisen sus nombres y botones (con muchas pistas crece; si la ventana es muy baja, gana la vista
            // previa).
            let timeline_max = (screen.height() * 0.6).min(screen.height() - chrome - PREVIEW_MIN_H).max(TIMELINE_MIN);
            let timeline_min = (self.tracks_min_h() + 2.0 * TIMELINE_PAD.y).clamp(TIMELINE_MIN, timeline_max);
            let shown = egui::TopBottomPanel::bottom("timeline")
                .resizable(true)
                .default_height(self.prefs.timeline_h)
                .height_range(timeline_min..=timeline_max)
                .show_separator_line(false)
                .frame(egui::Frame::none().inner_margin(Margin::same(PANEL_GAP)))
                .show(ctx, |ui| {
                    crate::ui::widgets::glass_card_padded(ui, Margin::symmetric(TIMELINE_PAD.x, TIMELINE_PAD.y), |ui| {
                        ui.multiply_opacity(v_op);
                        self.timeline_panel(ui);
                    });
                })
                .response
                .rect;
            resized |= follow_panel_size(ctx, "timeline", &mut self.prefs.timeline_h, shown.height());
            // El de la izquierda deja lugar para el de la derecha en su mínimo; el de la derecha, para lo que quedó.
            let side_max = |other: f32| (screen.width() * 0.45).min(screen.width() - other - PREVIEW_MIN_W).max(SIDE_MIN);
            forget_panel_size(ctx, "library");
            let shown = egui::SidePanel::left("library")
                .resizable(true)
                .default_width(self.prefs.library_w)
                .width_range(SIDE_MIN..=side_max(SIDE_MIN))
                .show_separator_line(false)
                .frame(egui::Frame::none().inner_margin(Margin::same(PANEL_GAP)))
                .show(ctx, |ui| {
                    crate::ui::widgets::glass_card(ui, |ui| {
                        ui.multiply_opacity(v_op);
                        self.library_panel(ui);
                    });
                })
                .response
                .rect;
            resized |= follow_panel_size(ctx, "library", &mut self.prefs.library_w, shown.width());
            forget_panel_size(ctx, "props");
            let shown = egui::SidePanel::right("props")
                .resizable(true)
                .default_width(self.prefs.props_w)
                .width_range(SIDE_MIN..=side_max(shown.width()))
                .show_separator_line(false)
                .frame(egui::Frame::none().inner_margin(Margin::same(PANEL_GAP)))
                // Con la ventana baja no entra todo: se desplaza.
                .show(ctx, |ui| {
                    crate::ui::widgets::glass_card(ui, |ui| {
                        ui.multiply_opacity(v_op);
                        egui::ScrollArea::vertical().id_salt("props").auto_shrink([false, false]).show(ui, |ui| self.props_panel(ui));
                    });
                })
                .response
                .rect;
            resized |= follow_panel_size(ctx, "props", &mut self.prefs.props_w, shown.width());
            if resized {
                self.prefs.save();
            }
            egui::CentralPanel::default()
                .frame(egui::Frame::none().inner_margin(Margin::same(PANEL_GAP)))
                .show(ctx, |ui| {
                    crate::ui::widgets::glass_card(ui, |ui| {
                        ui.multiply_opacity(v_op);
                        // `preview()` dibuja sobre el área disponible sin reservar layout:
                        // reservamos ese alto para que la tarjeta glass lo envuelva de verdad
                        // y no colapse en una píldora vacía arriba del video.
                        let full = ui.available_rect_before_wrap();
                        self.preview(ui);
                        ui.allocate_space(full.size());
                    });
                });
        } else {
            let section = match self.view {
                shell::View::Library => crate::ui::nav::Section::MisClips,
                shell::View::Outbox => crate::ui::nav::Section::Exported,
                shell::View::Edit => unreachable!(),
            };
            let nav_actions = {
                let update_error = self.update_status.lock().unwrap().as_ref().and_then(|r| r.as_ref().err().cloned());
                let state = crate::ui::nav::State {
                    active: section,
                    main_running: self.main_running,
                    recording_enabled: self.cfg.enabled,
                    cfg: &self.cfg,
                    recorder: &self.recorder,
                    update: self.update.clone(),
                    update_busy: self.editor_update_busy(),
                    update_error,
                    update_block_reason: self.update_block_reason(),
                };
                crate::ui::nav::side_panel(ctx, &state)
            };
            crate::ui::nav::central_panel(ctx, |ui| {
                self.editor_header(ui);
                if self.banner_visible() {
                    ui.add_space(4.0);
                    self.shell_banner(ui);
                }
                ui.add_space(8.0);
                crate::ui_kit::theme::content_panel(ui, |ui| {
                    ui.multiply_opacity(v_op);
                    match self.view {
                        shell::View::Library => self.library_view(ui),
                        shell::View::Outbox => {
                            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                                centered(ui, 1040.0, |ui| self.outbox_view(ui));
                                ui.add_space(SECTION_GAP + SHADOW_ALLOWANCE);
                            });
                        }
                        shell::View::Edit => {}
                    }
                });
            });
            self.handle_nav_actions(nav_actions);
        }

        self.draw_logo_snow(ctx);
        self.style_popup_panel(ctx);
        self.library_drag(ctx);
        self.palette_overlay(ctx);
        self.help_window(ctx);
        self.export_dialog(ctx);
        self.library_dialogs(ctx);
        self.update_confirm_modal(ctx);
        self.quit_confirm_modal(ctx);
        self.close_guard(ctx);
        self.drop_files(ctx);
    }

    fn editor_update_busy(&self) -> bool {
        (self.updating && self.update_status.lock().unwrap().is_none()) || self.update_installing
    }

    /// Qué trabajo está en curso ahora mismo (exportación y/o envío a Discord).
    fn busy_work(&self) -> BusyWork {
        BusyWork::of(self.job.is_some(), self.discord_job.is_some())
    }

    /// Por qué no se puede empezar a actualizar ahora (botón deshabilitado con este motivo).
    fn update_block_reason(&self) -> Option<String> {
        if self.update_ready.is_some() {
            return Some(
                tr!(
                    "La actualización ya está descargada. Se instala apenas termine lo que está en curso.",
                    "The update is already downloaded. It will install as soon as what's in progress finishes.",
                    "A atualização já foi baixada. Ela instala assim que o que está em andamento terminar."
                )
                .to_string(),
            );
        }
        match self.busy_work() {
            BusyWork::None => None,
            BusyWork::Export => Some(
                tr!(
                    "Hay una exportación en curso. Esperá a que termine para actualizar.",
                    "An export is in progress. Wait for it to finish before updating.",
                    "Há uma exportação em andamento. Espere ela terminar para atualizar."
                )
                .to_string(),
            ),
            BusyWork::Discord => Some(
                tr!(
                    "Hay un envío a Discord en curso. Esperá a que termine para actualizar.",
                    "A Discord upload is in progress. Wait for it to finish before updating.",
                    "Há um envio ao Discord em andamento. Espere ele terminar para atualizar."
                )
                .to_string(),
            ),
            BusyWork::Both => Some(
                tr!(
                    "Hay una exportación y un envío a Discord en curso. Esperá a que terminen para actualizar.",
                    "An export and a Discord upload are in progress. Wait for them to finish before updating.",
                    "Há uma exportação e um envio ao Discord em andamento. Espere eles terminarem para atualizar."
                )
                .to_string(),
            ),
        }
    }

    /// Aviso para el diálogo de "Salir" cuando hay una exportación o un envío a Discord en curso.
    fn quit_work_note(&self) -> Option<&'static str> {
        match self.busy_work() {
            BusyWork::None => None,
            BusyWork::Export => Some(tr!(
                "Hay una exportación en curso: si salís ahora, se cancela.",
                "An export is in progress: quitting now cancels it.",
                "Há uma exportação em andamento: se sair agora, ela é cancelada."
            )),
            BusyWork::Discord => Some(tr!(
                "Hay un envío a Discord en curso: si salís ahora, se cancela.",
                "A Discord upload is in progress: quitting now cancels it.",
                "Há um envio ao Discord em andamento: se sair agora, ele é cancelado."
            )),
            BusyWork::Both => Some(tr!(
                "Hay una exportación y un envío a Discord en curso: si salís ahora, se cancelan.",
                "An export and a Discord upload are in progress: quitting now cancels them.",
                "Há uma exportação e um envio ao Discord em andamento: se sair agora, eles são cancelados."
            )),
        }
    }

    fn update_error_message(e: &str) -> String {
        trf!("No se pudo actualizar: {e}", "Couldn't update: {e}", "Não foi possível atualizar: {e}")
    }

    fn start_update(&mut self) {
        let Some((_, url)) = self.update.clone() else { return };
        if self.editor_update_busy() {
            return;
        }
        if let Some(reason) = self.update_block_reason() {
            self.set_message(Some((false, reason, None)));
            return;
        }
        self.updating = true;
        self.update_ready = None;
        self.update_ready_noticed = false;
        let st = self.update_status.clone();
        *st.lock().unwrap() = None;
        // Solo se descarga: instalar (reemplazar el .exe y cerrar todo) se decide después en `finish_update`,
        // cuando se puede volver a mirar si hay una exportación o un envío en curso.
        std::thread::spawn(move || {
            let r = update::download(&url).map_err(|e| e.to_string());
            *st.lock().unwrap() = Some(r);
        });
    }

    fn finish_update(&mut self, ctx: &egui::Context) {
        if self.update_installing {
            return;
        }
        if self.updating {
            let status = self.update_status.lock().unwrap().clone();
            match status {
                Some(Ok(path)) => {
                    self.updating = false;
                    self.update_ready = Some(path);
                }
                Some(Err(e)) => {
                    self.updating = false;
                    self.confirm_update = None;
                    let msg = Self::update_error_message(&e);
                    self.set_message(Some((false, msg, None)));
                    return;
                }
                None => {
                    ctx.request_repaint_after(Duration::from_millis(200));
                    return;
                }
            }
        }
        let Some(path) = self.update_ready.clone() else { return };
        // Antes de instalar se vuelve a comprobar: si hay una exportación o un envío en curso, la descarga
        // queda lista y se instala recién cuando termine (nunca se corta el trabajo a la mitad).
        if !self.busy_work().allows_install() {
            if !self.update_ready_noticed {
                self.update_ready_noticed = true;
                self.confirm_update = None;
                let v = self.update.as_ref().map(|(v, _)| v.clone()).unwrap_or_default();
                let msg = trf!(
                    "La {v} ya está descargada. Se instala apenas termine lo que está en curso.",
                    "Version {v} is downloaded. It will install as soon as what's in progress finishes.",
                    "A {v} já foi baixada. Ela instala assim que o que está em andamento terminar."
                );
                self.set_message(Some((true, msg, None)));
            }
            ctx.request_repaint_after(Duration::from_millis(200));
            return;
        }
        match update::start_install(&path) {
            Ok(()) => {
                self.update_installing = true;
                self.update_ready = None;
                self.confirm_update = None;
                crate::app::mode::close_tray();
                Window::Settings.close();
                self.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Err(e) => {
                self.update_ready = None;
                self.confirm_update = None;
                let msg = Self::update_error_message(&e.to_string());
                self.set_message(Some((false, msg, None)));
            }
        }
    }

    fn update_confirm_modal(&mut self, ctx: &egui::Context) {
        let Some((v, notes)) = self.confirm_update.clone() else { return };
        let (mut install, mut later) = (false, false);
        let cur = update::current();
        let blocked = self.update_block_reason();
        let sub = trf!(
            "Tenés la {cur}. ClipEz se cierra y vuelve a abrir solo.",
            "You have {cur}. ClipEz closes and reopens by itself.",
            "Você tem a {cur}. O ClipEz fecha e abre de novo sozinho."
        );
        let title = trf!("Actualizar a la {v}", "Update to {v}", "Atualizar para a {v}");
        let x = modal(ctx, "editor_update", &title, &sub, 520.0, |ui| {
            if let Some(body) = notes.as_deref() {
                modal_body(ui, |ui| {
                    egui::ScrollArea::vertical().max_height(360.0).auto_shrink([false, true]).show(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(body.replace("**", "").replace('`', "")).color(muted())).wrap());
                    });
                });
            }
            if let Some(reason) = blocked.as_deref() {
                modal_body(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(reason).size(12.5).color(warn())).wrap());
                });
            }
            modal_footer(ui, |ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_enabled_ui(blocked.is_none(), |ui| {
                        if button_sized(ui, tr!("Actualizar", "Update", "Atualizar"), Kind::Primary, egui::vec2(120.0, 38.0)).clicked() {
                            install = true;
                        }
                    });
                    if button_sized(ui, tr!("Ahora no", "Not now", "Agora não"), Kind::Secondary, egui::vec2(120.0, 38.0)).clicked() {
                        later = true;
                    }
                });
            });
        });
        if install {
            self.start_update();
        }
        if x || install || later {
            self.confirm_update = None;
        }
    }

    fn quit_confirm_modal(&mut self, ctx: &egui::Context) {
        if !self.confirm_quit {
            return;
        }
        let mut quit = false;
        let work_note = self.quit_work_note();
        let title = tr!("¿Salir de ClipEz?", "Quit ClipEz?", "Sair do ClipEz?");
        let sub = tr!("Deja de grabar y se cierra todo.", "Recording stops and everything closes.", "A gravação para e tudo é fechado.");
        let x = modal(ctx, "editor_quit", title, sub, 480.0, |ui| {
            modal_body(ui, |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(tr!(
                            "Se cierran la grabadora, el editor y Ajustes.\n\nSi solo querés cerrar esta ventana, usá la X: ClipEz sigue grabando en segundo plano.",
                            "The recorder, the editor and Settings close.\n\nIf you only want to close this window, use the X: ClipEz keeps recording in the background.",
                            "O gravador, o editor e Ajustes são fechados.\n\nSe quiser só fechar esta janela, use o X: o ClipEz continua gravando em segundo plano."
                        ))
                        .color(muted()),
                    )
                    .wrap(),
                );
                if let Some(note) = work_note {
                    ui.add_space(8.0);
                    ui.add(egui::Label::new(RichText::new(note).color(warn())).wrap());
                }
            });
            modal_footer(ui, |ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if button_sized(ui, tr!("Salir", "Quit", "Sair"), Kind::Danger, egui::vec2(120.0, 38.0)).clicked() {
                        quit = true;
                    }
                    if button_sized(ui, tr!("Cancelar", "Cancel", "Cancelar"), Kind::Secondary, egui::vec2(120.0, 38.0)).clicked() {
                        self.confirm_quit = false;
                    }
                });
            });
        });
        if x {
            self.confirm_quit = false;
        }
        if quit {
            self.confirm_quit = false;
            if let Some(j) = &self.job {
                j.progress.cancel.store(true, Ordering::Relaxed);
            }
            if let Some(dj) = &self.discord_job {
                if !dj.progress.is_waiting_response() {
                    dj.progress.request_cancel();
                }
            }
            crate::app::mode::close_tray();
            Window::Settings.close();
            self.allow_close = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn handle_nav_actions(&mut self, actions: Vec<crate::ui::nav::Action>) {
        use crate::ui::nav::{Action, Section};
        for action in actions {
            match action {
                Action::Go(Section::MisClips) => self.set_view(shell::View::Library),
                Action::Go(Section::Editor) => self.set_view(shell::View::Edit),
                Action::Go(Section::Exported) => self.set_view(shell::View::Outbox),
                Action::Go(Section::Settings) => crate::app::nav_request::open_settings(),
                Action::StartRecorder => crate::app::mode::Mode::Tray { background: false }.launch(),
                Action::ToggleRecording => self.toggle_recording(),
                Action::Update => {
                    if let Some((v, _)) = self.update.clone() {
                        self.confirm_update = Some((v.clone(), update::notes(&v)));
                    }
                }
                Action::OpenClipsFolder => crate::ui_kit::window::open_folder(&self.cfg.output_dir),
                Action::Quit => self.confirm_quit = true,
            }
        }
    }

    /// Pausa o reanuda la grabación desde la barra lateral del editor: lo escribe en config.json y le avisa a la bandeja.
    fn toggle_recording(&mut self) {
        let mut c = self.cfg.clone();
        c.enabled = !c.enabled;
        if config::save(&c).is_ok() {
            self.cfg = c;
            self.cfg_sig = config::config_sig();
            crate::app::mode::post_tray(crate::app::mode::WM_RELOAD, 0);
        }
    }
}

impl EditorApp {
    fn draw_logo_snow(&mut self, ctx: &egui::Context) {
        if !self.snow.show_logo_snow || !crate::easter::enabled() {
            return;
        }
        let now = ctx.input(|i| i.time);
        let dt = if self.snow_time > 0.0 && now >= self.snow_time { (now - self.snow_time) as f32 } else { 0.0 };
        self.snow_time = now;
        let rect = ctx.screen_rect();
        self.snow.update(dt, rect);
        self.snow.paint(ctx, rect);
    }

    pub(super) fn library_view(&mut self, ui: &mut egui::Ui) {
        library_view::draw(self, ui);
    }

    pub(super) fn outbox_view(&mut self, ui: &mut egui::Ui) {
        outbox::draw(self, ui);
    }

    pub(super) fn discord_copy_cap_bytes(&self) -> u64 {
        let limit_mb = if crate::discord::DISCORD_LIMITS_MB.contains(&self.discord_copy_limit_mb) {
            self.discord_copy_limit_mb
        } else {
            crate::discord::DEFAULT_LIMIT_MB
        };
        crate::discord::limit_bytes(limit_mb)
    }

    pub(super) fn toggle_favorite(&mut self, path: &std::path::Path) {
        let key = path.to_path_buf();
        if self.favorites.contains(&key) {
            self.favorites.remove(&key);
        } else {
            self.favorites.insert(key);
        }
        library::save_favorites(&self.favorites);
        self.favorites_gen += 1;
    }

    pub(super) fn is_favorite(&self, path: &std::path::Path) -> bool {
        self.favorites.contains(path)
    }

    fn new(ctx: egui::Context, file: Option<PathBuf>) -> Self {
        let ui = appearance::load();
        let ui_sig = appearance::ui_sig();
        appearance::apply_appearance(&ctx, &ui);
        // Una sola vez por ventana: separa relleno y borde de los rects glass al cerrar cada cuadro.
        crate::ui_kit::theme::install_edge_split_hook(&ctx);
        let cfg = config::load();
        let discord_copy_limit_mb = cfg.discord_limit_mb;
        let imported = library::load_imported();
        let favorites = library::load_favorites();
        let prefs = Prefs::load();
        let mut browser = Browser::default();
        browser.lib_sort = prefs.lib_sort;
        browser.lib_view = prefs.lib_view;
        let watcher = Watcher::new(ctx.clone(), cfg.output_dir.clone(), true);
        browser::drag_cursor_hook(&ctx);
        let mut app = Self {
            loader: Loader::new(ctx.clone()),
            ctx,
            _mf: Mf::init(),
            cfg,
            prefs,
            assets: Vec::new(),
            catalog: Vec::new(),
            catalog_view: None,
            catalog_gen: 0,
            favorites_gen: 0,
            outbox_assets: Vec::new(),
            scan_due: false,
            last_scan: None,
            scan_gen: 0,
            scan_job: None,
            imported,
            favorites,
            browser,
            palette: palette::Palette::default(),
            pending_nav_target: None,
            disk_space: None,
            discord_copy_limit_mb,
            watcher,
            tracks: vec![Track::new(1, TrackKind::Video), Track::new(2, TrackKind::Audio)],
            markers: Vec::new(),
            ratio: None,
            next_id: 2,
            selected: BTreeSet::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            clock: Clock::new(),
            playing: false,
            voices: Vec::new(),
            idle: Vec::new(),
            shown: Vec::new(),
            layers: Vec::new(),
            cam: None,
            has_cam_cache: None,
            cam_voice: None,
            cam_seeked: None,
            cam_error: None,
            cam_warn: None,
            cam_warn_of: None,
            cam_layer: None,
            cam_alpha: 1.0,
            crop: None,
            frame_drag: None,
            frame_click_used: false,
            fullscreen: None,
            zoom: 1.0,
            zoom_to: None,
            scroll_x: 0.0,
            set_scroll: None,
            drag: Drag::None,
            drag_before: None,
            last_seek: Instant::now(),
            scrub_t: None,
            last_scrub_seek: None,
            snap: None,
            menu: Menu::None,
            settle: None,
            job: None,
            discord_job: None,
            discord_oversize: None,
            message: None,
            maximized: false,
            help: None,
            export_dlg: None,
            discord_est_cache: None,
            save_at: None,
            confirm_close: false,
            allow_close: false,
            keys_editor: shortcuts::Editor::default(),
            cfg_sig: config::config_sig(),
            ui,
            ui_sig,
            system_theme_sig: None,
            view: shell::View::Library,
            main_running: find_tray().is_some(),
            recorder: status::load(),
            banner_hidden: false,
            snow: crate::easter::logo_snow::LogoSnowSystem::new(),
            snow_time: 0.0,
            style_popup: false,
            view_anim: crate::ui::motion::SpringState::with_preset(1.0, crate::ui::motion::SpringPreset::View),
            prev_view: shell::View::Library,
            update: update::available(),
            confirm_update: None,
            updating: false,
            update_status: Default::default(),
            update_ready: None,
            update_ready_noticed: false,
            update_installing: false,
            confirm_quit: false,
        };
        app.start_async_scan();
        // El watcher nace con el aviso inicial de "cambió algo" (su primera mirada); se lo come: el scan de
        // fondo ya deja la biblioteca como está, y el primer cuadro no tiene que releer nada. Un cambio real
        // de acá en más llega como otro aviso (y hace que el resultado en vuelo se descarte y re-lea).
        app.watcher.take_event();
        let notice = app.restore_session();
        #[cfg(feature = "devtools")]
        app.load_test_timeline();
        #[cfg(feature = "devtools")]
        crate::devtools::crash_at("editor");
        // Un video abierto con el editor (desde el Explorador) se suma a la edición, como si se arrastrara.
        let had_file = file.is_some();
        if let Some(f) = file {
            app.import(vec![f], true);
        }
        if let Some(n) = notice {
            app.set_message(Some((false, n, None)));
        }
        app.view = shell::initial_view(had_file, !app.is_blank());
        #[cfg(feature = "devtools")]
        if let Some(v) = shell::View::from_env() {
            app.view = v;
        }
        if let Some(req) = crate::app::nav_request::take(Window::Editor) {
            app.apply_nav_request(req);
        }
        app
    }

    fn apply_nav_dest(&mut self, dest: crate::app::nav_request::Dest) {
        use crate::app::nav_request::Dest;
        match dest {
            Dest::MisClips => self.set_view(shell::View::Library),
            Dest::Editor => self.set_view(shell::View::Edit),
            Dest::Exported => self.set_view(shell::View::Outbox),
            Dest::Settings => {}
        }
    }

    fn apply_nav_request(&mut self, req: crate::app::nav_request::PendingRequest) {
        self.apply_nav_dest(req.dest);
        if let Some(target) = req.target {
            self.pending_nav_target = Some(target);
            self.try_apply_pending_nav_target();
        }
    }

    /// Aplica el clip o juego pedido desde la paleta cuando el catálogo ya tiene datos.
    /// Si la ruta (o el juego) no está en el catálogo, el pedido se ignora.
    fn try_apply_pending_nav_target(&mut self) {
        let Some(target) = self.pending_nav_target.clone() else { return };
        if self.catalog_gen == 0 {
            return;
        }
        self.pending_nav_target = None;
        use crate::app::nav_request::Target;
        match target {
            Target::Clip(path) => {
                if let Some(a) = self.catalog.iter().find(|a| a.path == path) {
                    self.apply_clip_choice(path, a.export_only);
                }
            }
            Target::Game(key) => {
                let key = key.to_lowercase();
                if self.catalog.iter().any(|a| a.game.as_deref().is_some_and(|g| g.to_lowercase() == key)) {
                    self.apply_game_choice(key);
                }
            }
        }
    }

    fn apply_clip_choice(&mut self, path: PathBuf, export_only: bool) {
        self.set_view(shell::View::Library);
        self.browser.clear_library_filters();
        if export_only {
            self.browser.lib_filter = library::LibFilter::Exported;
        }
        self.browser.focus = true;
        self.browser.sel = std::collections::HashSet::from([path.clone()]);
        self.browser.anchor = Some(path.clone());
        self.browser.reveal = Some(path);
    }

    fn apply_game_choice(&mut self, key: String) {
        self.set_view(shell::View::Library);
        self.browser.clear_library_filters();
        self.browser.facets.game = library::GameSel::Game(key);
        self.browser.focus = true;
        self.browser.sel.clear();
        self.browser.anchor = None;
        self.browser.set_scroll = Some(0.0);
    }

    /// Agrega archivos a la biblioteca (y opcionalmente a la línea de tiempo).
    fn import(&mut self, files: Vec<PathBuf>, to_timeline: bool) {
        let mut bad = Vec::new();
        let mut added = false;
        for f in files {
            if !library::is_video(&f) || self.loader.probe(&f).is_none() {
                bad.push(f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default());
                continue;
            }
            // Lo que ya está en la carpeta de clips (o en una de sus carpetas) no se importa: ya se ve.
            if !f.starts_with(&self.cfg.output_dir) && !self.imported.contains(&f) {
                self.imported.push(f.clone());
                added = true;
            }
            if to_timeline {
                self.add_to_timeline(&f);
            }
        }
        library::save_imported(&self.imported);
        // Los importados se ven en la biblioteca, no dentro de una carpeta.
        if added && self.browser.dir.is_some() {
            self.open_dir(None);
        } else {
            self.request_scan();
        }
        if !bad.is_empty() {
            let files = bad.join(", ");
            self.set_message(Some((false, trf!("No se pudo abrir: {files}", "Couldn't open: {files}", "Não foi possível abrir: {files}"), None)));
            self.on_notice_changed();
        }
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        let modal = self.export_dlg.is_some()
            || self.crop.is_some()
            || self.confirm_close
            || self.confirm_update.is_some()
            || self.confirm_quit
            || self.library_dialog_open();
        let capturing = self.keys_editor.capturing.is_some();
        // La paleta se atiende antes del corte por foco en un campo de texto si su atajo lleva Ctrl/Alt:
        // así se abre con el buscador de la biblioteca enfocado y se cierra mientras la paleta tiene el foco.
        // Si el usuario la reasignó a una tecla suelta, mientras se escribe es texto y no se dispara.
        // Con un modal (incluida la ayuda), en pantalla completa o mientras se elige una tecla, no se abre.
        let palette_combo = shortcuts::binding(&self.prefs.keys, Act::Palette);
        let palette_before_focus = palette_combo.ctrl || palette_combo.alt || !ctx.wants_keyboard_input();
        if !capturing
            && !modal
            && self.help.is_none()
            && self.fullscreen.is_none()
            && palette_before_focus
            && shortcuts::pressed(ctx, &self.prefs.keys).contains(&Act::Palette)
        {
            if self.palette.active {
                self.palette.close(ctx);
            } else {
                self.open_palette();
            }
            return;
        }
        if self.palette.active {
            // Mientras la paleta está abierta, las teclas son suyas (flechas, Enter y Esc): los atajos
            // del editor (Supr, espacio, etc.) no tienen que actuar sobre lo que hay detrás.
            if self.fullscreen.is_some() {
                self.palette.close(ctx);
            }
            return;
        }
        if ctx.wants_keyboard_input() || capturing || modal {
            return;
        }
        if self.fullscreen.is_some() && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.exit_fullscreen();
        }
        for act in shortcuts::pressed(ctx, &self.prefs.keys) {
            if self.view != shell::View::Edit
                && (act.edits_timeline() || matches!(act, Act::Undo | Act::Redo | Act::NewEdit | Act::Export))
            {
                // En Biblioteca, Supr y Ctrl+A siguen valiendo para la selección de clips.
                let library_pick = self.view == shell::View::Library && matches!(act, Act::Delete | Act::SelectAll);
                if !library_pick {
                    continue;
                }
            }
            // En pantalla completa no se ve la línea de tiempo: solo se mueve por el video.
            if self.fullscreen.is_some() && !act.in_fullscreen() {
                continue;
            }
            if self.help.is_some() && act != Act::Shortcuts {
                continue;
            }
            // Mientras el mouse arrastra un clip o un borde, el arrastre apunta a una pieza:
            // editar con el teclado en ese momento la movería o borraría debajo del mouse.
            if act.edits_timeline() && (!matches!(self.drag, Drag::None) || self.frame_drag.is_some()) {
                continue;
            }
            // Supr con lo último tocado en la biblioteca borra lo elegido ahí (con confirmación).
            if act == Act::Delete && self.delete_library_selection() {
                continue;
            }
            // Elegir todo con lo último tocado en la biblioteca: todos sus videos.
            if act == Act::SelectAll && self.browser.focus {
                self.select_all_library();
                continue;
            }
            // Fuera de Editar, Supr/Ctrl+A no tienen que borrar ni elegir piezas de la línea de tiempo.
            if self.view != shell::View::Edit && matches!(act, Act::Delete | Act::SelectAll) {
                continue;
            }
            self.run_action(act);
        }
    }

    fn run_action(&mut self, act: Act) {
        match act {
            Act::PlayPause => self.toggle_play(),
            Act::PrevFrame => self.step(-self.frame_at_cursor()),
            Act::NextFrame => self.step(self.frame_at_cursor()),
            Act::Back => self.step(-10_000_000),
            Act::Forward => self.step(10_000_000),
            Act::ToStart => self.seek(0),
            Act::ToEnd => {
                let t = self.total();
                self.seek(t);
            }
            Act::Split => self.split(),
            Act::Duplicate => self.duplicate_selected(),
            Act::Delete => self.delete_selected(),
            Act::Freeze => self.freeze(),
            Act::CrossfadeNext => self.crossfade_next(),
            Act::Marker => self.toggle_marker(),
            Act::MuteClip => self.toggle_mute_selected(),
            Act::Link => self.toggle_link(),
            Act::SelectAll => self.select_all(),
            Act::Magnet => {
                self.prefs.magnet = !self.prefs.magnet;
                self.prefs.save();
            }
            Act::Undo => self.undo(),
            Act::Redo => self.redo(),
            Act::ZoomIn => self.zoom_by(1.5),
            Act::ZoomOut => self.zoom_by(1.0 / 1.5),
            Act::ZoomFit => {
                self.zoom = 1.0;
                self.zoom_to = None;
                self.set_scroll = Some(0.0);
            }
            Act::Fullscreen => self.toggle_fullscreen(),
            Act::NewEdit => self.new_edit(),
            Act::Import => self.import_dialog(),
            Act::Export => self.export(),
            Act::Shortcuts => {
                if self.help.is_some() {
                    self.help = None;
                } else {
                    self.open_help(HelpTab::Keys);
                }
                self.keys_editor.capturing = None;
            }
            Act::Find => {
                if self.view == shell::View::Library {
                    self.browser.find_focus = true;
                    self.browser.focus = true;
                }
            }
            Act::Palette => self.open_palette(),
        }
    }

    fn open_palette(&mut self) {
        self.palette.open();
        self.style_popup = false;
        self.browser.calendar_open = false;
    }

    fn palette_overlay(&mut self, ctx: &egui::Context) {
        if !self.palette.active {
            return;
        }
        if self.fullscreen.is_some() || self.modal_open() {
            self.palette.close(ctx);
            return;
        }
        let hint = shortcuts::short(&self.prefs.keys, Act::Palette);
        let save_clip = !matches!(self.recorder_live(), crate::app::status::LiveState::Closed | crate::app::status::LiveState::Paused);
        let chosen = palette::show(
            ctx,
            &mut self.palette,
            &self.catalog,
            self.catalog_gen,
            palette::Place::Editor,
            Some(&self.loader),
            &hint,
            save_clip,
        );
        if let Some(c) = chosen {
            self.apply_palette_choice(c);
        }
    }

    fn apply_palette_choice(&mut self, chosen: palette::Chosen) {
        use palette::{Action, Chosen};
        match chosen {
            Chosen::Clip { path, export_only } => self.apply_clip_choice(path, export_only),
            Chosen::Game { key } => self.apply_game_choice(key),
            Chosen::Action(a) => match a {
                Action::GoLibrary => self.set_view(shell::View::Library),
                Action::GoEdit => self.set_view(shell::View::Edit),
                Action::GoOutbox => self.set_view(shell::View::Outbox),
                Action::OpenSettings => crate::app::nav_request::open_settings(),
                Action::OpenFolder => crate::ui_kit::window::open_folder(&self.cfg.output_dir),
                Action::Import => self.import_dialog(),
                Action::SaveClip => {
                    if !matches!(self.recorder_live(), crate::app::status::LiveState::Closed | crate::app::status::LiveState::Paused) {
                        crate::app::mode::post_tray(crate::app::mode::WM_ACTION, crate::config::GlobalAction::SaveClip.id() as usize);
                    }
                }
                Action::Help => self.open_help(HelpTab::Keys),
            },
        }
    }

    fn import_dialog(&mut self) {
        if let Some(files) = rfd::FileDialog::new()
            .set_title(tr!("Importar videos", "Import videos", "Importar vídeos"))
            .add_filter(tr!("Videos", "Videos", "Vídeos"), &library::VIDEO_EXTS).pick_files() {
            self.import(files, false);
        }
    }

    pub(super) fn save_ui(&mut self) {
        appearance::save(&self.ui);
        self.ui_sig = appearance::ui_sig();
        appearance::apply_appearance(&self.ctx, &self.ui);
    }

    fn reload_ui(&mut self) {
        appearance::sync_system_theme(&self.ctx, &self.ui, &mut self.system_theme_sig);
        let sig = appearance::ui_sig();
        if sig == self.ui_sig {
            return;
        }
        self.ui_sig = sig;
        self.ui = appearance::load();
        appearance::apply_appearance(&self.ctx, &self.ui);
    }

    /// Relee la config si cambió (carpeta de clips, idioma, Discord, etc.) sin reiniciar el editor.
    fn reload_config(&mut self) {
        let sig = config::config_sig();
        if sig != self.cfg_sig {
            self.cfg_sig = sig;
            let dir = self.cfg.output_dir.clone();
            self.cfg = config::load();
            if self.cfg.output_dir != dir {
                self.browser.dir = None;
            }
            self.watcher.set_clips(&self.cfg.output_dir);
        }
    }

    /// Inicia un envío manual de un clip a Discord en un hilo aparte (nunca se llama solo).
    pub(super) fn start_discord_upload(&mut self, path: PathBuf, from_library: bool) {
        self.reload_config();
        if self.discord_job.is_some() {
            return;
        }
        self.discord_oversize = None;
        if !self.cfg.discord_enabled {
            self.set_message(Some((
                false,
                tr!(
                    "Activá Discord en Ajustes.",
                    "Enable Discord in Settings.",
                    "Ative o Discord em Ajustes."
                )
                .into(),
                None,
            )));
            return;
        }
        let url = match self.cfg.discord_webhook() {
            Ok(Some(u)) => u,
            Ok(None) => {
                self.set_message(Some((
                    false,
                    tr!(
                        "Configurá el webhook en Ajustes.",
                        "Set up the webhook in Settings.",
                        "Configure o webhook em Ajustes."
                    )
                    .into(),
                    None,
                )));
                return;
            }
            Err(_) => {
                self.set_message(Some((
                    false,
                    tr!(
                        "No se pudo leer el webhook guardado. Volvé a pegarlo en Ajustes.",
                        "Couldn't read the saved webhook. Paste it again in Settings.",
                        "Não foi possível ler o webhook salvo. Cole-o novamente em Ajustes."
                    )
                    .into(),
                    None,
                )));
                return;
            }
        };
        let limit_mb = self.cfg.discord_limit_mb;
        let file_len = match std::fs::metadata(&path) {
            Ok(m) => m.len(),
            Err(e) => {
                self.set_message(Some((false, crate::discord::DiscordError::Io(e.to_string()).user_message(), None)));
                return;
            }
        };
        if file_len > crate::discord::limit_bytes(limit_mb) {
            self.discord_oversize = Some((path, file_len, Some(limit_mb), from_library));
            self.set_message(Some((
                false,
                crate::discord::DiscordError::TooLarge { file_bytes: file_len, limit_mb }.user_message(),
                None,
            )));
            return;
        }
        let progress = std::sync::Arc::new(crate::discord::UploadProgress::new(file_len));
        let result = std::sync::Arc::new(std::sync::Mutex::new(None));
        let p_thread = progress.clone();
        let r_thread = result.clone();
        let file_thread = path.clone();
        std::thread::spawn(move || {
            let r = crate::discord::upload_file(&url, &file_thread, limit_mb, &p_thread);
            *r_thread.lock().unwrap() = Some(r);
        });
        self.discord_job = Some(DiscordUploadJob { progress, result, file: path, from_library });
        self.on_notice_changed();
        self.ctx.request_repaint_after(Duration::from_millis(100));
    }

    fn poll_discord(&mut self) {
        let Some(job) = &self.discord_job else { return };
        let done = job.result.lock().unwrap().take();
        let Some(res) = done else {
            self.ctx.request_repaint_after(Duration::from_millis(100));
            return;
        };
        let job = self.discord_job.take().unwrap();
        match res {
            Ok(()) => {
                self.discord_oversize = None;
                self.set_message(Some((
                    true,
                    tr!("Enviado a Discord.", "Sent to Discord.", "Enviado ao Discord.").into(),
                    Some(job.file),
                )));
            }
            Err(crate::discord::DiscordError::TooLarge { file_bytes, limit_mb }) => {
                let msg = crate::discord::DiscordError::TooLarge { file_bytes, limit_mb }.user_message();
                self.discord_oversize = Some((job.file, file_bytes, Some(limit_mb), job.from_library));
                self.set_message(Some((false, msg, None)));
            }
            Err(crate::discord::DiscordError::RejectedTooLarge { file_bytes }) => {
                let msg =
                    crate::discord::DiscordError::RejectedTooLarge { file_bytes }.user_message();
                self.discord_oversize = crate::discord::export_size_cap_mb(file_bytes)
                    .map(|cap| (job.file, file_bytes, Some(cap), job.from_library));
                self.set_message(Some((false, msg, None)));
            }
            Err(e) => {
                self.discord_oversize = None;
                self.set_message(Some((false, e.user_message(), None)));
            }
        }
    }

    pub(super) fn open_help(&mut self, tab: HelpTab) {
        self.help = Some(tab);
        self.keys_editor.capturing = None;
    }

    /// La ventana de la tuerca: los atajos (se cambian tocándolos) y cómo se usa el editor.
    fn help_window(&mut self, ctx: &egui::Context) {
        let Some(mut tab) = self.help else { return };
        if self.keys_editor.poll(ctx, &mut self.prefs.keys) {
            self.prefs.save();
        }
        let capturing = self.keys_editor.capturing.is_some();
        let max_h = (ctx.screen_rect().height() - 340.0).clamp(220.0, 560.0);
        let mut done = false;
        let subtitle = match tab {
            HelpTab::Keys => tr!(
                "Tocá un atajo para cambiarlo. Los que funcionan mientras jugás están en la ventana de ClipEz.",
                "Click a shortcut to change it. The ones that work while you play are in the ClipEz window.",
                "Clique em um atalho para mudá-lo. Os que funcionam enquanto você joga estão na janela do ClipEz."
            ),
            HelpTab::Guide => tr!("Lo que conviene saber para editar rápido.", "What's worth knowing to edit fast.", "O que vale saber para editar rápido."),
        };
        let title = tr!("Ajustes del editor", "Editor settings", "Configurações do editor");
        let x = modal(ctx, "keys", title, subtitle, 820.0, |ui| {
            modal_body(ui, |ui| {
                ui.allocate_ui(egui::vec2(320.0, 32.0), |ui| {
                    let tabs = [(HelpTab::Keys, tr!("Atajos", "Shortcuts", "Atalhos")), (HelpTab::Guide, tr!("Cómo se usa", "How to use it", "Como usar"))];
                    if seg(ui, &mut tab, &tabs) {
                        self.keys_editor.capturing = None;
                    }
                });
                ui.add_space(6.0);
                egui::ScrollArea::vertical().max_height(max_h).auto_shrink([false, true]).show(ui, |ui| match tab {
                    HelpTab::Keys => self.keys_editor.ui(ui, &self.prefs.keys),
                    HelpTab::Guide => self.guide(ui),
                });
            });
            modal_footer(ui, |ui| {
                if tab == HelpTab::Keys && button_sized(ui, tr!("Restablecer atajos", "Reset shortcuts", "Restaurar atalhos"), Kind::Secondary, egui::vec2(0.0, 38.0)).clicked() {
                    self.keys_editor.reset(&mut self.prefs.keys);
                    self.prefs.save();
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if button_sized(ui, tr!("Listo", "Done", "Pronto"), Kind::Primary, egui::vec2(120.0, 38.0)).clicked() {
                        done = true;
                    }
                });
            });
        });
        self.help = Some(tab);
        // Esc mientras se elige una tecla cancela esa elección, no cierra la ventana.
        if done || (x && !capturing) {
            self.help = None;
            self.keys_editor.capturing = None;
        }
    }

    /// "Cómo se usa": lo que no se descubre solo (arrastres, Alt, clic derecho), con los atajos de ahora.
    fn guide(&self, ui: &mut egui::Ui) {
        let k = |a: Act| shortcuts::short(&self.prefs.keys, a);
        let (magnet, freeze, marker, new, all, crossfade) = (k(Act::Magnet), k(Act::Freeze), k(Act::Marker), k(Act::NewEdit), k(Act::SelectAll), k(Act::CrossfadeNext));
        let topics = [
            (
                tr!("Biblioteca", "Library", "Biblioteca"),
                trf!(
                    "Un clic elige un video. Para elegir varios, arrastrá desde el nombre de un video o desde un hueco: se dibuja un recuadro y elige todo lo que toca. También con Ctrl + clic, Shift + clic para un tramo o {all} para todos. Arrastrá la miniatura de lo elegido a una carpeta para guardarlo ahí, a «Volver» para sacarlo, o a la línea de tiempo para ponerlo justo donde cae. Doble clic o el + lo suma al final; también podés arrastrar videos del Explorador a la ventana. Con el clic derecho los movés a una carpeta o los mandás a la Papelera de reciclaje.",
                    "A click selects a video. To select several, drag from a video’s name or from a gap: a box is drawn and selects everything it touches. Ctrl + click, Shift + click for a range or {all} for all of them also work. Drag the thumbnail of the selection onto a folder to put it there, onto “Back” to take it out, or onto the timeline to place it right where it lands. Double-click or the + adds it at the end; you can also drag videos from File Explorer into the window. Right-click to move them to a folder or send them to the Recycle Bin.",
                    "Um clique escolhe um vídeo. Para escolher vários, arraste a partir do nome de um vídeo ou de um espaço vazio: aparece um retângulo que escolhe tudo o que toca. Também com Ctrl + clique, Shift + clique para um intervalo ou {all} para todos. Arraste a miniatura do que escolheu para uma pasta para guardá-lo lá, para “Voltar” para tirá-lo, ou para a linha do tempo para colocá-lo bem onde cair. Clique duplo ou o + o adiciona no fim; você também pode arrastar vídeos do Explorador para a janela. Com o botão direito você os move para uma pasta ou os manda para a Lixeira."
                ),
            ),
            (
                tr!("Recortar y mover", "Trim and move", "Cortar e mover"),
                tr!(
                    "Arrastrá los bordes de un clip para recortarlo y del medio para cambiarlo de lugar o de pista. Con Alt apretado, el borde o la esquina cambia solo la imagen o solo el sonido.",
                    "Drag a clip's edges to trim it and its middle to move it in time or to another track. Holding Alt, the edge or corner changes only the picture or only the sound.",
                    "Arraste as bordas de um clipe para cortá-lo e o meio para mudá-lo de lugar ou de faixa. Com Alt apertado, a borda ou o canto muda só a imagem ou só o som."
                )
                .to_string(),
            ),
            (
                tr!("Elegir varios clips", "Select several clips", "Escolher vários clipes"),
                trf!(
                    "Con Ctrl o Shift, un clic suma o saca un clip. Arrastrando desde un lugar vacío de las pistas elegís con un recuadro, y {all} elige todos. Lo que hagas vale para todos: moverlos, dividirlos, duplicarlos, silenciarlos o eliminarlos. Para llevar el cursor arrastrando, usá la regla.",
                    "With Ctrl or Shift, a click adds or removes a clip. Dragging from an empty spot on the tracks selects with a box, and {all} selects them all. Whatever you do applies to all of them: move, split, duplicate, mute or delete them. To drag the playhead, use the ruler.",
                    "Com Ctrl ou Shift, um clique soma ou tira um clipe. Arrastando a partir de um lugar vazio das faixas você escolhe com um retângulo, e {all} escolhe todos. O que você fizer vale para todos: movê-los, dividi-los, duplicá-los, silenciá-los ou excluí-los. Para levar o cursor arrastando, use a régua."
                ),
            ),
            (
                tr!("Fundidos", "Fades", "Transições"),
                trf!(
                    "Arrastrá una esquina de arriba de un clip hacia adentro para que aparezca desde negro o se vaya a negro. Para fundir dos clips, arrastrá la esquina hacia el de al lado (si no sobra video, el de después se corre para pisar el final del otro) o usá «Fundir con el siguiente» en el clic derecho ({crossfade}). Con el clic derecho sobre el fundido elegís su curva.",
                    "Drag a clip's top corner inward to fade it in from black or out to black. To crossfade two clips, drag the corner toward the one next to it (if there's no extra footage, the later one slides back over the end of the other) or use “Crossfade into next” in the right-click menu ({crossfade}). Right-click the fade to pick its curve.",
                    "Arraste um canto de cima de um clipe para dentro para ele surgir do preto ou sumir no preto. Para fundir dois clipes, arraste o canto em direção ao do lado (se não sobrar vídeo, o de depois se desloca para cobrir o final do outro) ou use “Fundir com o próximo” no botão direito ({crossfade}). Com o botão direito sobre a transição você escolhe a curva."
                ),
            ),
            (
                tr!("Imán", "Magnet", "Ímã"),
                trf!(
                    "Prendido ({magnet}), los clips de cada pista quedan pegados uno detrás del otro y soltar uno encima de otro los cambia de orden. Apagado, quedan donde los soltás y, si se superponen, se funden. En la vista previa, con el imán prendido, el clip y la cámara se pegan a los bordes y al centro del lienzo; con Alt apretado al arrastrar no se pegan.",
                    "On ({magnet}), the clips on each track stay stuck one after another and dropping one on another reorders them. Off, they stay where you drop them and, if they overlap, they crossfade. In the preview, with the magnet on, the clip and the camera snap to the canvas edges and center; holding Alt while dragging keeps them from snapping.",
                    "Ligado ({magnet}), os clipes de cada faixa ficam grudados um atrás do outro e soltar um em cima de outro muda a ordem. Desligado, ficam onde você os solta e, se se sobrepõem, se fundem. Na prévia, com o ímã ligado, o clipe e a câmera grudam nas bordas e no centro da tela; com Alt apertado ao arrastar, eles não grudam."
                ),
            ),
            (
                tr!("Clic derecho en un clip", "Right-click a clip", "Botão direito em um clipe"),
                tr!(
                    "Dividir, duplicar, fundir con el siguiente, congelar el cuadro, cambiar la velocidad, girar, espejar o recortar la imagen, silenciar, separar el audio y eliminar.",
                    "Split, duplicate, crossfade into the next, freeze the frame, change the speed, rotate, mirror or crop the picture, mute, unlink the audio and delete.",
                    "Dividir, duplicar, fundir com o próximo, congelar o quadro, mudar a velocidade, girar, espelhar ou recortar a imagem, silenciar, separar o áudio e excluir."
                )
                .to_string(),
            ),
            (
                tr!("Velocidad, imagen y proporción", "Speed, picture and aspect ratio", "Velocidade, imagem e proporção"),
                tr!(
                    "En el panel de la derecha cambiás la velocidad del clip y su imagen. En la vista previa arrastrá el clip para moverlo, sus bordes para cambiar el ancho o el alto y sus esquinas para los dos; un clic en el vacío del lienzo reproduce o pausa. En el panel también podés centrarlo, volverlo a 1× o restablecer la imagen. La cámara de la segunda pantalla se arrastra, se redimensiona y se recorta igual en la vista previa, y en el panel se centra o vuelve a 1×. Debajo de la vista previa elegís la proporción del video: horizontal, vertical para el celular o cuadrado. Si un clip no tiene esa forma, elegís si entra entero o llena el cuadro.",
                    "In the right panel you change the clip's speed and picture. In the preview, drag the clip to move it, its edges to change the width or height and its corners for both; a click on the empty canvas plays or pauses. In the panel you can also center it, set it back to 1× or reset the picture. The second screen's camera is dragged, resized and cropped the same way in the preview, and centered or set back to 1× in the panel. Below the preview you pick the video's aspect ratio: landscape, portrait for phones or square. If a clip doesn't have that shape, you choose whether it fits whole or fills the frame.",
                    "No painel da direita você muda a velocidade do clipe e sua imagem. Na prévia, arraste o clipe para movê-lo, as bordas para mudar a largura ou a altura e os cantos para as duas; um clique no vazio da tela reproduz ou pausa. No painel também pode centralizá-lo, voltá-lo para 1× ou restaurar a imagem. A câmera da segunda tela é arrastada, redimensionada e cortada do mesmo jeito na prévia, e centralizada ou voltada para 1× no painel. Abaixo da prévia você escolhe a proporção do vídeo: horizontal, vertical para o celular ou quadrado. Se um clipe não tiver esse formato, você escolhe se ele cabe inteiro ou preenche o quadro."
                )
                .to_string(),
            ),
            (
                tr!("Congelar y marcadores", "Freeze and markers", "Congelar e marcadores"),
                trf!(
                    "{freeze} deja quieto el cuadro del cursor 3 segundos (arrastrá su borde para que dure más o menos). {marker} pone un marcador: tocalo para ir ahí, arrastralo para moverlo o sacalo con el clic derecho. Con el imán, los bordes se enganchan en los marcadores.",
                    "{freeze} holds the frame at the playhead for 3 seconds (drag its edge to make it longer or shorter). {marker} adds a marker: click it to jump there, drag it to move it or remove it with a right-click. With the magnet on, edges snap to markers.",
                    "{freeze} congela o quadro do cursor por 3 segundos (arraste a borda para durar mais ou menos). {marker} põe um marcador: clique para ir até ele, arraste para movê-lo ou tire-o com o botão direito. Com o ímã, as bordas grudam nos marcadores."
                ),
            ),
            (
                tr!("Tu edición se guarda sola", "Your edit saves itself", "Sua edição se salva sozinha"),
                trf!(
                    "No hace falta guardar: si cerrás el editor, se cuelga o se corta la luz, al abrirlo sigue igual. Un video que abrís con el editor desde el Explorador se suma al final. Nueva edición ({new}) vacía la línea de tiempo para empezar otra, y se puede deshacer.",
                    "No need to save: if you close the editor, it crashes or the power goes out, it's all still there when you open it. A video you open with the editor from File Explorer is added at the end. New edit ({new}) clears the timeline to start another one, and can be undone.",
                    "Não precisa salvar: se você fechar o editor, ele travar ou faltar luz, ao abri-lo tudo continua igual. Um vídeo que você abre com o editor pelo Explorador entra no final. Nova edição ({new}) esvazia a linha do tempo para começar outra, e dá para desfazer."
                ),
            ),
        ];
        ui.columns(2, |cols| {
            for (n, (title, body)) in topics.iter().enumerate() {
                let ui = &mut cols[n % 2];
                ui.label(RichText::new(*title).family(bold()).size(13.5).color(text()));
                ui.add(egui::Label::new(RichText::new(body).size(13.0).color(muted())).wrap());
                ui.add_space(12.0);
            }
        });
    }

    /// Mientras se exporta o se envía a Discord, preguntar antes de cerrar. La edición no hace falta, se guarda sola.
    fn close_guard(&mut self, ctx: &egui::Context) {
        let exporting = self.job.is_some();
        let discord = self.discord_job.as_ref();
        if !exporting && discord.is_none() {
            self.confirm_close = false;
            return;
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.confirm_close = true;
        }
        if !self.confirm_close {
            return;
        }
        let (title, body) = if exporting {
            (
                tr!(
                    "Se está exportando el video",
                    "The video is being exported",
                    "O vídeo está sendo exportado"
                ),
                tr!(
                    "Si cerrás ahora, se cancela la exportación.",
                    "If you close now, the export is canceled.",
                    "Se você fechar agora, a exportação é cancelada."
                ),
            )
        } else if discord.is_some_and(|j| j.progress.is_waiting_response()) {
            (
                tr!(
                    "Esperando respuesta de Discord",
                    "Waiting for a response from Discord",
                    "Aguardando resposta do Discord"
                ),
                tr!(
                    "Si cerrás ahora, el envío sigue en segundo plano. Puede que el clip ya haya llegado al canal.",
                    "If you close now, sending continues in the background. The clip may already be in the channel.",
                    "Se você fechar agora, o envio continua em segundo plano. O clipe pode já estar no canal."
                ),
            )
        } else {
            (
                tr!(
                    "Se está enviando a Discord",
                    "Sending to Discord",
                    "Enviando ao Discord"
                ),
                tr!(
                    "Si cerrás ahora, se cancela el envío.",
                    "If you close now, sending is canceled.",
                    "Se você fechar agora, o envio é cancelado."
                ),
            )
        };
        let mut close = None;
        let x = modal(ctx, "close", title, "", 480.0, |ui| {
            modal_body(ui, |ui| {
                ui.add(egui::Label::new(RichText::new(body).color(muted())).wrap());
            });
            modal_footer(ui, |ui| {
                if button_sized(ui, tr!("Seguir editando", "Keep editing", "Continuar editando"), Kind::Secondary, egui::vec2(0.0, 38.0)).clicked() {
                    close = Some(false);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if button_sized(ui, tr!("Cancelar y cerrar", "Cancel and close", "Cancelar e fechar"), Kind::Danger, egui::vec2(0.0, 38.0)).clicked() {
                        close = Some(true);
                    }
                });
            });
        });
        match close.or(x.then_some(false)) {
            Some(true) => {
                if let Some(j) = &self.job {
                    j.progress.cancel.store(true, Ordering::Relaxed);
                }
                if let Some(dj) = &self.discord_job {
                    if !dj.progress.is_waiting_response() {
                        dj.progress.request_cancel();
                    }
                }
                self.allow_close = true;
                self.confirm_close = false;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Some(false) => self.confirm_close = false,
            None => {}
        }
    }

    fn drop_files(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect());
        if !dropped.is_empty() {
            self.import(dropped, true);
        }
        let hovering = ctx.input(|i| !i.raw.hovered_files.is_empty());
        // Aparece con un fundido corto y se va un tercio más rápido.
        let time = if hovering { T_FADE } else { T_FADE * 2.0 / 3.0 };
        let a = ctx.animate_bool_with_time_and_easing(egui::Id::new("drop"), hovering, time, ease_out);
        if a > 0.0 {
            let screen = ctx.screen_rect();
            let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("drop")));
            p.rect_filled(screen, 0.0, SCRIM.gamma_multiply(a));
            p.rect_stroke(screen.shrink(24.0), 16.0, Stroke::new(2.0_f32, WHITE.gamma_multiply(a)));
            p.text(screen.center(), Align2::CENTER_CENTER, tr!("Soltá los videos para agregarlos", "Drop the videos to add them", "Solte os vídeos para adicioná-los"), FontId::proportional(24.0), WHITE.gamma_multiply(a));
        }
    }
}

/// egui recuerda solo el tamaño de cada panel; acá se olvida en cada cuadro para que mande el de las
/// preferencias (recortado a la ventana de ahora, así una pantalla más chica no rompe nada).
fn forget_panel_size(ctx: &egui::Context, id: &str) {
    ctx.data_mut(|d| d.remove::<egui::containers::panel::PanelState>(egui::Id::new(id)));
}

/// Mientras se arrastra el borde del panel `id`, su tamaño en pantalla (`shown`) pasa a `size`.
/// Devuelve true al soltarlo (hay que guardar).
fn follow_panel_size(ctx: &egui::Context, id: &str, size: &mut f32, shown: f32) -> bool {
    // "__resize" es el id que egui le da a la agarradera del borde.
    let Some(r) = ctx.read_response(egui::Id::new(id).with("__resize")) else { return false };
    if r.dragged() || r.drag_stopped() {
        *size = shown;
    }
    r.drag_stopped()
}

#[cfg(test)]
mod busy_work_tests {
    use super::*;

    fn export_job() -> ExportJob {
        ExportJob {
            progress: std::sync::Arc::new(media::Progress::new()),
            out: PathBuf::from("clip.mp4"),
            size_cap: None,
            copy_limit: None,
            sources: Vec::new(),
        }
    }

    fn discord_job() -> DiscordUploadJob {
        DiscordUploadJob {
            progress: std::sync::Arc::new(crate::discord::UploadProgress::new(10)),
            result: std::sync::Arc::new(std::sync::Mutex::new(None)),
            file: PathBuf::from("clip.mp4"),
            from_library: false,
        }
    }

    #[test]
    fn busy_work_covers_every_combination() {
        assert_eq!(BusyWork::of(false, false), BusyWork::None);
        assert_eq!(BusyWork::of(true, false), BusyWork::Export);
        assert_eq!(BusyWork::of(false, true), BusyWork::Discord);
        assert_eq!(BusyWork::of(true, true), BusyWork::Both);
        assert!(BusyWork::None.allows_install());
        for w in [BusyWork::Export, BusyWork::Discord, BusyWork::Both] {
            assert!(w.active(), "{w:?} tiene que bloquear la actualización");
            assert!(!w.allows_install(), "{w:?} no se puede instalar mientras corre");
        }
    }

    #[test]
    fn active_jobs_block_update_and_warn_on_quit() {
        let mut app = EditorApp::new(egui::Context::default(), None);
        assert_eq!(app.busy_work(), BusyWork::None);
        assert!(app.update_block_reason().is_none());
        assert!(app.quit_work_note().is_none());

        app.job = Some(export_job());
        assert_eq!(app.busy_work(), BusyWork::Export);
        assert!(!app.busy_work().allows_install());
        assert!(app.update_block_reason().is_some());
        assert!(app.quit_work_note().is_some());
        app.job = None;

        app.discord_job = Some(discord_job());
        assert_eq!(app.busy_work(), BusyWork::Discord);
        assert!(!app.busy_work().allows_install());
        assert!(app.update_block_reason().is_some());
        assert!(app.quit_work_note().is_some());

        app.job = Some(export_job());
        assert_eq!(app.busy_work(), BusyWork::Both);
        assert!(!app.busy_work().allows_install());
        assert!(app.update_block_reason().is_some());
        assert!(app.quit_work_note().is_some());
    }

    #[test]
    fn nav_target_selects_clip_or_game_after_scan_and_ignores_missing() {
        use crate::app::nav_request::{Dest, PendingRequest, Target};
        let path = PathBuf::from("C:/clips/valorant.mp4");
        let asset = library::Asset {
            path: path.clone(),
            title: "Valorant".into(),
            size: 10,
            modified: std::time::UNIX_EPOCH,
            imported: false,
            game: Some("VALORANT".into()),
            kind: library::ClipKind::Clip,
            export_only: false,
        };
        let mut app = EditorApp::new(egui::Context::default(), None);
        app.catalog = vec![asset];
        app.catalog_gen = 1;

        // Clip del catálogo: queda elegido y marcado para revelar en Mis clips.
        app.browser.sel.clear();
        app.browser.reveal = None;
        app.apply_nav_request(PendingRequest { dest: Dest::MisClips, target: Some(Target::Clip(path.clone())) });
        assert_eq!(app.view, shell::View::Library);
        assert!(app.browser.sel.contains(&path));
        assert_eq!(app.browser.reveal.as_deref(), Some(path.as_path()));

        // Ruta que no está en el catálogo: se ignora y no pisa la selección.
        let before = app.browser.sel.clone();
        app.browser.reveal = None;
        app.apply_nav_request(PendingRequest { dest: Dest::MisClips, target: Some(Target::Clip(PathBuf::from("C:/clips/no-existe.mp4"))) });
        assert_eq!(app.browser.sel, before);
        assert!(app.browser.reveal.is_none());

        // Juego del catálogo: filtra por ese juego (clave en minúsculas).
        app.apply_nav_request(PendingRequest { dest: Dest::MisClips, target: Some(Target::Game("VALORANT".into())) });
        assert!(matches!(app.browser.facets.game, library::GameSel::Game(ref k) if k == "valorant"));
        assert!(app.browser.sel.is_empty());

        // Juego inexistente: se ignora el filtro pedido.
        app.browser.facets = library::Facets::default();
        app.apply_nav_request(PendingRequest { dest: Dest::MisClips, target: Some(Target::Game("juego-raro".into())) });
        assert!(matches!(app.browser.facets.game, library::GameSel::Any));

        // Antes del primer escaneo el objetivo queda pendiente y no se pierde.
        app.catalog_gen = 0;
        app.browser.sel.clear();
        app.apply_nav_request(PendingRequest { dest: Dest::MisClips, target: Some(Target::Clip(path.clone())) });
        assert!(app.pending_nav_target.is_some());
        app.catalog_gen = 1;
        app.try_apply_pending_nav_target();
        assert!(app.pending_nav_target.is_none());
        assert!(app.browser.sel.contains(&path));
    }
}
