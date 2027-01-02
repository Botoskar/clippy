//! Ventana principal / ajustes (proceso aparte: `clippy.exe --settings`).
//! Al cerrarla el proceso termina, así que mientras jugás no ocupa nada.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use eframe::egui::{self, Align, Layout, RichText};

use crate::app::appearance::{self, UiPrefs};
use crate::app::autostart;
use crate::app::keys::{self, hotkey_name};
use crate::app::mode::{close_tray, find_tray, post_tray, Window, WM_HOTKEY_SUSPEND, WM_RELOAD};
use crate::app::status::{self, Status};
use crate::app::update;
use crate::config::{self, Codec, Config, GlobalAction};
use crate::editor::library::{self, Asset};
use crate::editor::palette::{self, Palette};
use crate::i18n::{self, tr, trf};
use crate::record::audio;
use crate::ui_kit::theme::*;
use crate::ui_kit::watch::Watcher;
use crate::ui_kit::window::{maximize_once, single_instance, window_options};
mod news;
mod pages;
use pages::{SUBNAV_GAP, SUBNAV_SIDE_MIN, SUBNAV_W};

use crate::ui::theme::{CONTENT_WIDTH, OUTER_MARGIN, SECTION_GAP};

/// Tamaño mínimo de la ventana: entra en lo que deja maximizada una pantalla de 1366×768 al 125 % (1093×543).
const MIN_SIZE: [f32; 2] = [760.0, 520.0];
/// Ayuda mientras se espera una tecla nueva (Inicio y Atajos).
fn capture_hint() -> &'static str {
    tr!(
        "Esc cancela. Podés combinarla con Ctrl, Shift o Alt.",
        "Esc cancels. You can combine it with Ctrl, Shift or Alt.",
        "Esc cancela. Você pode combiná-la com Ctrl, Shift ou Alt."
    )
}

pub fn run() {
    let win = Window::Settings;
    let Some(_mutex) = single_instance(&win.mutex(), || win.find()) else { return };
    let title = win.title();
    let _ = eframe::run_native(
        &title,
        window_options(&title, MIN_SIZE),
        Box::new(|cc| Ok(Box::new(SettingsApp::new(cc.egui_ctx.clone())))),
    );
}

/// Resultado de un trabajo en segundo plano (None = todavía no terminó).
type Shared<T> = std::sync::Arc<std::sync::Mutex<Option<T>>>;

struct SettingsApp {
    cfg: Config,
    saved: Config,
    prev: Config,
    ui: UiPrefs,
    ui_saved: UiPrefs,
    ui_sig: u64,
    system_theme_sig: Option<u32>,
    clips_bytes: u64,
    last_edit: Option<Instant>,
    /// Atajo global que se está eligiendo.
    capturing: Option<GlobalAction>,
    global_note: Option<String>,
    ignore_clicks_until: Instant,
    autostart: bool,
    main_running: bool,
    /// Con qué graba la grabadora y por qué no puede.
    recorder: Status,
    /// Monitores conectados (nombre de Windows, cómo se muestra), para elegir cuál grabar.
    monitors: Vec<(String, String)>,
    /// Avisa cuando cambia algo afuera (config, clips, la grabadora): no se sondea.
    watcher: Watcher,
    mtime: Option<SystemTime>,
    clips: (usize, Option<SystemTime>),
    /// Carpeta de los clips y las de cada juego, con sus fechas, la última vez que se contaron.
    clips_seen: Vec<(PathBuf, Option<SystemTime>)>,
    /// Carpeta de salida con la que se calcularon los clips (para recalcular si el usuario eligió otra).
    clips_for_dir: PathBuf,
    mics: Vec<(String, String)>,
    /// Versión nueva disponible y estado de la descarga.
    update: Option<(String, String)>,
    update_status: Shared<Result<(), String>>,
    updating: bool,
    /// "Buscar actualizaciones": la consulta en curso y su resultado (versión nueva, si hay).
    check: Shared<Result<Option<String>, String>>,
    checking: bool,
    /// Lo que dijo la última búsqueda ("Tenés la última versión.", un error). Queda a la vista mientras
    /// se busca de nuevo, así la fila no se achica y vuelve a crecer.
    check_note: Option<String>,
    /// Novedades de la versión recién instalada (versión, texto), hasta que se cierran.
    news: Option<(String, String)>,
    /// Confirmación de "Actualizar": la versión nueva y lo que trae, si el release tiene texto.
    confirm_update: Option<(String, Option<String>)>,
    maximized: bool,
    page: Page,
    confirm_quit: bool,
    confirm_clear_cache: bool,
    /// Se eligió "Personalizada" en la calidad (aunque el valor coincida con uno de los fijos).
    custom_quality: bool,
    /// Entrada enmascarada para pegar/cambiar el webhook de Discord.
    discord_input: String,
    /// Versión enmascarada del webhook guardado (ej. https://discord.com/api/webhooks/<id>/••••).
    discord_masked: Option<String>,
    /// Error de validación al pegar el webhook (sin incluir el token).
    discord_error: Option<String>,
    /// Resultado de "Probar webhook" en segundo plano.
    discord_test: Shared<Result<(), String>>,
    discord_testing: bool,
    discord_test_note: Option<(bool, String)>,
    /// Códecs por hardware (se actualiza con «Volver a detectar»; si sale vacío, se conserva la lista anterior).
    detected_codecs: Vec<Codec>,
    /// Lluvia de logos de Xaste (easter egg): overlay de 30 FPS con su propio reloj.
    snow: crate::easter::logo_snow::LogoSnowSystem,
    snow_time: f64,
    /// Transición suave entre páginas (fade + slide vertical).
    page_anim: crate::ui::motion::SpringState,
    prev_page: Page,
    /// Paleta de búsqueda global (Ctrl+K), con el catálogo leído en segundo plano al abrirla.
    palette: Palette,
    palette_assets: Vec<Asset>,
    palette_gen: u64,
    palette_combo: crate::editor::Combo,
    palette_hint: String,
    palette_scan: Option<Shared<Vec<Asset>>>,
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Capture,
    Audio,
    TimingKeys,
    Storage,
    DiscordShare,
    Appearance,
}

impl SettingsApp {
    fn new(ctx: egui::Context) -> Self {
        let ui = appearance::load();
        let ui_sig = appearance::ui_sig();
        appearance::apply_appearance(&ctx, &ui);
        // Una sola vez por ventana: separa relleno y borde de los rects glass al cerrar cada cuadro.
        crate::ui_kit::theme::install_edge_split_hook(&ctx);
        let cfg = config::load();
        let out_dir = cfg.output_dir.clone();
        let watcher = Watcher::new(ctx.clone(), out_dir.clone(), true);
        let mut s = Self {
            saved: cfg.clone(),
            prev: cfg.clone(),
            cfg,
            ui: ui.clone(),
            ui_saved: ui,
            ui_sig,
            system_theme_sig: None,
            clips_bytes: 0,
            last_edit: None,
            capturing: None,
            global_note: None,
            ignore_clicks_until: Instant::now(),
            autostart: autostart::enabled(),
            main_running: false,
            recorder: Status::default(),
            monitors: crate::record::screen::monitors().into_iter().map(|m| (m.name, m.label)).collect(),
            watcher,
            mtime: config::config_mtime(),
            clips: (0, None),
            clips_seen: Vec::new(),
            clips_for_dir: out_dir,
            mics: audio::capture_devices(),
            update: None,
            update_status: Default::default(),
            updating: false,
            check: Default::default(),
            checking: false,
            check_note: None,
            news: None,
            confirm_update: None,
            maximized: false,
            page: Page::Capture,
            confirm_quit: false,
            confirm_clear_cache: false,
            custom_quality: false,
            discord_input: String::new(),
            discord_masked: None,
            discord_error: None,
            discord_test: Default::default(),
            discord_testing: false,
            discord_test_note: None,
            detected_codecs: {
                let mut v = crate::record::supported_codecs();
                if v.is_empty() {
                    v.push(Codec::H264);
                }
                v
            },
            snow: crate::easter::logo_snow::LogoSnowSystem::new(),
            snow_time: 0.0,
            page_anim: crate::ui::motion::SpringState::with_preset(1.0, crate::ui::motion::SpringPreset::View),
            prev_page: Page::Capture,
            palette: Palette::default(),
            palette_assets: Vec::new(),
            palette_gen: 0,
            palette_combo: crate::editor::palette_binding(),
            palette_hint: crate::editor::palette_label(),
            palette_scan: None,
        };
        s.refresh_discord_masked();
        // Prueba (CLIPPY_TEST_PAGE=atajos o general): abre en esa página, para sacar capturas sin tocar el mouse
        // (el guion va en CLIPPY_TEST_POINTER_AJUSTES, ver `ui_kit::test_script`).
        #[cfg(feature = "devtools")]
        match std::env::var("CLIPPY_TEST_PAGE").as_deref() {
            Ok("captura" | "capture") => s.page = Page::Capture,
            Ok("audio") => s.page = Page::Audio,
            Ok("atajos") => s.page = Page::TimingKeys,
            Ok("almacenamiento" | "storage") => s.page = Page::Storage,
            Ok("discord") => s.page = Page::DiscordShare,
            Ok("general" | "apariencia" | "appearance") => s.page = Page::Appearance,
            _ => {}
        }
        s.poll_outside(&ctx);
        s
    }

    /// La paleta de búsqueda global abre en Ajustes; lo que se elige abre el editor.
    fn palette_keys(&mut self, ctx: &egui::Context) {
        let modal = self.capturing.is_some() || self.confirm_quit || self.confirm_clear_cache || self.confirm_update.is_some() || self.news.is_some();
        if modal {
            if self.palette.active {
                self.palette.close(ctx);
            }
            return;
        }
        let combo = self.palette_combo.clone();
        // Si la tecla de la paleta no tiene Ctrl/Alt, mientras se escribe en un campo es texto, no atajo.
        let allowed = combo.ctrl || combo.alt || !ctx.wants_keyboard_input();
        if !allowed || !crate::editor::combo_pressed(ctx, &combo) {
            return;
        }
        if self.palette.active {
            self.palette.close(ctx);
            return;
        }
        // El catálogo se lee en un hilo para no congelar la ventana al abrir la paleta.
        self.palette_assets.clear();
        self.palette_gen = self.palette_gen.wrapping_add(1);
        let root = self.cfg.output_dir.clone();
        let shared: Shared<Vec<Asset>> = std::sync::Arc::new(std::sync::Mutex::new(None));
        let out = shared.clone();
        let ctx_bg = ctx.clone();
        std::thread::spawn(move || {
            let (_, _, catalog) = library::scan_library(&root, None, &library::load_imported());
            *out.lock().unwrap() = Some(catalog);
            ctx_bg.request_repaint();
        });
        self.palette_scan = Some(shared);
        self.palette.open();
    }

    fn finish_palette_scan(&mut self, ctx: &egui::Context) {
        let Some(shared) = &self.palette_scan else { return };
        let done = shared.lock().unwrap().take();
        match done {
            Some(catalog) => {
                self.palette_assets = catalog;
                self.palette_gen = self.palette_gen.wrapping_add(1);
                self.palette_scan = None;
            }
            None => ctx.request_repaint_after(Duration::from_millis(100)),
        }
    }

    fn palette_overlay(&mut self, ctx: &egui::Context) {
        if !self.palette.active {
            return;
        }
        let hint = self.palette_hint.clone();
        let chosen = palette::show(ctx, &mut self.palette, &self.palette_assets, self.palette_gen, palette::Place::Settings, None, &hint, false);
        if let Some(c) = chosen {
            self.apply_palette_choice(c);
        }
    }

    fn apply_palette_choice(&mut self, chosen: palette::Chosen) {
        use crate::app::nav_request::{self, Dest, Target};
        use crate::editor::palette::{Action, Chosen};
        match chosen {
            Chosen::Clip { path, .. } => nav_request::open_editor_target(Dest::MisClips, Some(Target::Clip(path))),
            Chosen::Game { key } => nav_request::open_editor_target(Dest::MisClips, Some(Target::Game(key))),
            Chosen::Action(a) => match a {
                Action::GoLibrary => nav_request::open_editor(Dest::MisClips),
                Action::GoEdit => nav_request::open_editor(Dest::Editor),
                Action::GoOutbox => nav_request::open_editor(Dest::Exported),
                Action::OpenFolder => crate::ui_kit::window::open_folder(&self.cfg.output_dir),
                _ => {}
            },
        }
    }

    /// Dibuja la página elegida en medio de la subnavegación.
    fn current_page(&mut self, ui: &mut egui::Ui) {
        match self.page {
            Page::Capture => self.capture_page(ui),
            Page::Audio => self.audio_page(ui),
            Page::TimingKeys => self.timing_keys_page(ui),
            Page::Storage => self.storage_page(ui),
            Page::DiscordShare => self.discord_share_page(ui),
            Page::Appearance => self.appearance_page(ui),
        }
    }

    fn apply(&mut self) {
        self.cfg.sanitize();
        if config::save(&self.cfg).is_ok() {
            self.saved = self.cfg.clone();
            self.prev = self.cfg.clone();
            self.mtime = config::config_mtime();
            post_tray(WM_RELOAD, 0);
        }
    }

    /// Atiende lo que pidió la barra lateral compartida.
    fn handle_nav(&mut self, action: crate::ui::nav::Action) {
        use crate::app::nav_request::{self, Dest};
        use crate::ui::nav::Action;
        match action {
            Action::Go(section) => match section {
                crate::ui::nav::Section::MisClips => nav_request::open_editor(Dest::MisClips),
                crate::ui::nav::Section::Editor => nav_request::open_editor(Dest::Editor),
                crate::ui::nav::Section::Exported => nav_request::open_editor(Dest::Exported),
                crate::ui::nav::Section::Settings => {}
            },
            Action::StartRecorder => crate::app::mode::Mode::Tray { background: false }.launch(),
            Action::ToggleRecording => {
                self.cfg.enabled = !self.cfg.enabled;
            }
            Action::Update => {
                if let Some((v, _)) = self.update.clone() {
                    self.ask_update(&v);
                }
            }
            Action::OpenClipsFolder => crate::ui_kit::window::open_folder(&self.cfg.output_dir),
            Action::Quit => self.confirm_quit = true,
        }
    }

    pub(super) fn save_ui(&mut self, ctx: &egui::Context) {
        appearance::save(&self.ui);
        self.ui_saved = self.ui.clone();
        self.ui_sig = appearance::ui_sig();
        appearance::apply_appearance(ctx, &self.ui);
    }

    fn reload_ui(&mut self, ctx: &egui::Context) {
        appearance::sync_system_theme(ctx, &self.ui, &mut self.system_theme_sig);
        let sig = appearance::ui_sig();
        if sig == self.ui_sig {
            return;
        }
        self.ui_sig = sig;
        if self.ui == self.ui_saved {
            self.ui = appearance::load();
            self.ui_saved = self.ui.clone();
            appearance::apply_appearance(ctx, &self.ui);
        }
    }

    /// Lo que hacen los botones "Actualizar a X": primero se confirma, viendo qué trae la versión nueva
    /// (`news_modals`); recién "Actualizar" ahí llama a `start_update`.
    fn ask_update(&mut self, v: &str) {
        self.confirm_update = Some((v.to_string(), update::notes(v)));
    }

    /// Descarga la versión nueva en segundo plano y la instala (cierra todo y vuelve a abrir Clippy).
    fn start_update(&mut self) {
        let Some((_, url)) = self.update.clone() else { return };
        if self.update_busy() {
            return;
        }
        self.updating = true;
        let st = self.update_status.clone();
        *st.lock().unwrap() = None;
        std::thread::spawn(move || {
            let r = update::download(&url).and_then(|p| update::start_install(&p)).map_err(|e| e.to_string());
            *st.lock().unwrap() = Some(r);
        });
    }

    /// "Buscar actualizaciones": una consulta en segundo plano.
    fn start_check(&mut self) {
        self.checking = true;
        let st = self.check.clone();
        *st.lock().unwrap() = None;
        std::thread::spawn(move || {
            let r = update::check_now().map_err(|e| e.to_string());
            *st.lock().unwrap() = Some(r);
        });
    }

    /// Mientras se busca, mirar si terminó; si hay versión nueva aparece el botón para actualizar.
    fn finish_check(&mut self, ctx: &egui::Context) {
        if !self.checking {
            return;
        }
        let note = match &*self.check.lock().unwrap() {
            Some(Ok(None)) => Some(tr!("Tenés la última versión.", "You have the latest version.", "Você tem a versão mais recente.").to_string()),
            Some(Ok(Some(_))) => None,
            Some(Err(e)) => Some(trf!("No se pudo buscar: {e}", "Couldn't check: {e}", "Não foi possível verificar: {e}")),
            None => {
                ctx.request_repaint_after(Duration::from_millis(200));
                return;
            }
        };
        self.checking = false;
        self.check_note = note;
        self.update = update::available();
    }

    /// Hay una descarga en curso (todavía sin resultado).
    fn update_busy(&self) -> bool {
        self.updating && self.update_status.lock().unwrap().is_none()
    }

    /// Empieza a esperar la tecla nueva para ese atajo (la bandeja suelta sus atajos mientras tanto).
    fn start_capture(&mut self, a: GlobalAction) {
        if self.capturing.is_some() || Instant::now() <= self.ignore_clicks_until {
            return;
        }
        self.capturing = Some(a);
        self.global_note = None;
        post_tray(WM_HOTKEY_SUSPEND, 1);
    }

    /// Deja de esperar una tecla (la elegiste, apretaste Esc, cambiaste de página o cerraste la
    /// ventana) y la bandeja vuelve a escuchar sus atajos. Si no se estaba esperando, no hace nada.
    fn end_capture(&mut self) {
        if self.capturing.take().is_some() {
            self.ignore_clicks_until = Instant::now() + Duration::from_millis(400);
            post_tray(WM_HOTKEY_SUSPEND, 0);
        }
    }

    /// Mientras se descarga, seguir mirando el estado; si el instalador ya arrancó, cerrar todo
    /// para que pueda reemplazar el programa (en cualquier página, no solo en Inicio).
    fn finish_update(&mut self, ctx: &egui::Context) {
        if !self.updating {
            return;
        }
        let status = self.update_status.lock().unwrap().clone();
        match status {
            Some(Ok(())) => {
                close_tray();
                Window::Editor.close();
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            // Falló: el error queda a la vista y se deja de mirar (nada de repintar en reposo).
            Some(Err(_)) => self.updating = false,
            None => ctx.request_repaint_after(Duration::from_millis(200)),
        }
    }

    /// Relee lo que cambia desde afuera (la grabadora, la bandeja, clips nuevos), solo si hubo un aviso.
    /// Los avisos `app` (logs, config, bandeja) no recontar clips: esos se recalculan solo cuando
    /// cambió la carpeta de salida (ej. el botón "Cambiar") o hubo un aviso de clips.
    fn poll_outside(&mut self, ctx: &egui::Context) {
        self.reload_ui(ctx);
        self.watcher.set_clips(&self.cfg.output_dir);
        let ev = self.watcher.take_event();
        if !ev.app && !ev.clips {
            return;
        }
        if ev.app {
            let _ = crate::app::nav_request::take(Window::Settings);
            self.palette_combo = crate::editor::palette_binding();
            self.palette_hint = crate::editor::palette_label();
            self.main_running = find_tray().is_some();
            self.recorder = status::load();
            // La grabadora escribe update.json cuando encuentra una versión nueva: el botón aparece al toque,
            // aunque esta ventana se haya abierto antes de que terminara la consulta.
            if !self.updating {
                self.update = update::available();
            }
            // Las novedades quedan listas cuando arranca la grabadora recién actualizada (a veces después
            // de abrir esta ventana, si hubo que bajar el texto).
            self.news = update::news();
            // Si se cambió algo desde la bandeja (ej. pausar), reflejarlo acá.
            let m = config::config_mtime();
            if m != self.mtime {
                self.mtime = m;
                if self.cfg == self.saved {
                    let c = config::load();
                    self.cfg = c.clone();
                    self.saved = c.clone();
                    self.prev = c;
                    self.refresh_discord_masked();
                }
            }
        }
        // El aviso inicial (y los de clips) sí calculan los tamaños al abrir Ajustes; las escrituras
        // de logs no pasan por acá.
        if ev.clips || self.cfg.output_dir != self.clips_for_dir {
            let seen = clip_dirs(&self.cfg.output_dir);
            self.clips_for_dir = self.cfg.output_dir.clone();
            if self.clips_seen != seen {
                self.clips = count_clips(&seen);
                self.clips_seen = seen;
                self.clips_bytes = clips_folder_bytes(&self.clips_seen);
            }
        }
        self.reload_ui(ctx);
    }

    fn refresh_discord_masked(&mut self) {
        match self.cfg.discord_webhook() {
            Ok(Some(u)) => {
                self.discord_masked = Some(u.masked());
                self.discord_error = None;
            }
            Ok(None) => {
                self.discord_masked = None;
            }
            Err(_) => {
                self.discord_masked = None;
                self.discord_error = Some(
                    tr!(
                        "No se pudo leer el webhook guardado. Volvé a pegarlo.",
                        "Couldn't read the saved webhook. Paste it again.",
                        "Não foi possível ler o webhook salvo. Cole-o novamente."
                    )
                    .into(),
                );
            }
        }
    }

    pub(super) fn save_discord_input(&mut self) {
        let raw = self.discord_input.trim().to_string();
        match crate::discord::WebhookUrl::parse(&raw) {
            Ok(parsed) => match crate::discord::protect(&raw) {
                Ok(blob) => {
                    self.cfg.discord_webhook_dpapi = crate::config::SecretBlob(blob);
                    self.discord_masked = Some(parsed.masked());
                    self.discord_error = None;
                    self.discord_test_note = None;
                    self.discord_input.clear();
                    self.apply();
                }
                Err(_) => {
                    self.discord_error = Some(
                        tr!(
                            "No se pudo cifrar el webhook con Windows (DPAPI).",
                            "Couldn't encrypt the webhook with Windows (DPAPI).",
                            "Não foi possível criptografar o webhook com o Windows (DPAPI)."
                        )
                        .into(),
                    );
                }
            },
            Err(e) => {
                self.discord_error = Some(e.user_message().into());
            }
        }
    }

    pub(super) fn clear_discord_webhook(&mut self) {
        self.cfg.discord_webhook_dpapi = crate::config::SecretBlob::default();
        self.discord_input.clear();
        self.discord_masked = None;
        self.discord_error = None;
        self.discord_test_note = None;
        self.apply();
    }

    pub(super) fn start_discord_test(&mut self) {
        if self.discord_testing {
            return;
        }
        let url = match self.cfg.discord_webhook() {
            Ok(Some(u)) => u,
            Ok(None) => {
                self.discord_test_note = Some((
                    false,
                    tr!(
                        "Configurá el webhook primero.",
                        "Set up the webhook first.",
                        "Configure o webhook primeiro."
                    )
                    .into(),
                ));
                return;
            }
            Err(_) => {
                self.discord_test_note = Some((
                    false,
                    tr!(
                        "No se pudo leer el webhook guardado. Volvé a pegarlo.",
                        "Couldn't read the saved webhook. Paste it again.",
                        "Não foi possível ler o webhook salvo. Cole-o novamente."
                    )
                    .into(),
                ));
                return;
            }
        };
        self.discord_testing = true;
        self.discord_test_note = None;
        let st = self.discord_test.clone();
        *st.lock().unwrap() = None;
        std::thread::spawn(move || {
            let r = crate::discord::test_webhook(&url).map_err(|e| e.user_message());
            *st.lock().unwrap() = Some(r);
        });
    }

    fn finish_discord_test(&mut self, ctx: &egui::Context) {
        if !self.discord_testing {
            return;
        }
        let res = self.discord_test.lock().unwrap().clone();
        match res {
            Some(Ok(())) => {
                self.discord_testing = false;
                self.discord_test_note = Some((
                    true,
                    tr!(
                        "Mensaje de prueba enviado a Discord.",
                        "Test message sent to Discord.",
                        "Mensagem de teste enviada ao Discord."
                    )
                    .into(),
                ));
            }
            Some(Err(e)) => {
                self.discord_testing = false;
                self.discord_test_note = Some((false, e));
            }
            None => ctx.request_repaint_after(Duration::from_millis(100)),
        }
    }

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

    fn capture_key(&mut self, ctx: &egui::Context) {
        let Some(slot) = self.capturing else { return };
        if let Some((vk, mods)) = keys::pressed_key() {
            if vk != 0x1B {
                // Si otro atajo global usaba la misma tecla, queda libre.
                self.global_note = None;
                for other in GlobalAction::ALL {
                    if other != slot && self.cfg.hotkey(other) == (vk, mods) {
                        let (v, m) = self.cfg.hotkey_mut(other);
                        *v = 0;
                        *m = 0;
                        let (label, key) = (other.label(), hotkey_name(vk, mods));
                        self.global_note = Some(trf!(
                            "«{label}» quedó sin tecla porque usaba {key}.",
                            "“{label}” no longer has a key because it used {key}.",
                            "“{label}” ficou sem tecla porque usava {key}."
                        ));
                    }
                }
                let (v, m) = self.cfg.hotkey_mut(slot);
                *v = vk;
                *m = mods;
            }
            self.end_capture();
        }
        ctx.request_repaint_after(Duration::from_millis(15));
    }
}

impl Drop for SettingsApp {
    fn drop(&mut self) {
        self.end_capture();
        if self.cfg != self.saved {
            self.apply();
        }
        if self.ui != self.ui_saved {
            appearance::save(&self.ui);
        }
    }
}

impl eframe::App for SettingsApp {
    /// Con `CLIPPY_TEST_POINTER_AJUSTES`, el mouse y el teclado de verdad no cuentan y la ventana hace lo que dice
    /// el guion (mismo formato que `CLIPPY_TEST_POINTER` del editor, sin `dump`).
    #[cfg(feature = "devtools")]
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        crate::ui_kit::test_script::run("CLIPPY_TEST_POINTER_AJUSTES", ctx, raw, None);
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        maximize_once(ctx, &mut self.maximized, &Window::Settings.title());
        // El idioma se aplica al toque al elegirlo (y si cambia desde afuera, al recargar config.json).
        i18n::set(self.cfg.language);
        self.poll_outside(ctx);
        self.palette_keys(ctx);
        self.finish_palette_scan(ctx);
        self.capture_key(ctx);
        self.finish_update(ctx);
        self.finish_discord_test(ctx);
        self.draw_logo_snow(ctx);
        crate::ui::theme::paint_ambient_backdrop(ctx, ctx.screen_rect());

        // Transición entre páginas: fade + slide vertical de 8 px con spring suave.
        if self.page != self.prev_page {
            self.prev_page = self.page;
            self.page_anim.snap(0.0);
        }
        self.page_anim.set_target(1.0);
        let page_p = crate::ui::motion::smoothstep(self.page_anim.update(crate::ui::motion::frame_dt(ctx)).clamp(0.0, 1.0));

        let nav_actions = {
            let update_error = self.update_status.lock().unwrap().as_ref().and_then(|r| r.as_ref().err().cloned());
            let state = crate::ui::nav::State {
                active: crate::ui::nav::Section::Settings,
                main_running: self.main_running,
                recording_enabled: self.cfg.enabled,
                cfg: &self.cfg,
                recorder: &self.recorder,
                update: self.update.clone(),
                update_busy: self.update_busy(),
                update_error,
                update_block_reason: None,
            };
            crate::ui::nav::side_panel(ctx, &state)
        };
        crate::ui::nav::central_panel(ctx, |ui| {
            crate::ui_kit::theme::content_panel(ui, |ui| {
                let side_nav = ui.available_width() >= SUBNAV_SIDE_MIN;
                if side_nav {
                    // El bloque subnavegación + página se centra entero cuando sobra ancho (1920).
                    let avail = ui.available_width();
                    let content_w = CONTENT_WIDTH.min(avail - SUBNAV_W - SUBNAV_GAP).max(200.0);
                    let pad = ((avail - (SUBNAV_W + SUBNAV_GAP + content_w)) / 2.0).max(0.0);
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                        let h = ui.available_height();
                        ui.add_space(pad);
                        ui.allocate_ui_with_layout(egui::vec2(SUBNAV_W, h), Layout::top_down(Align::Min), |ui| {
                            ui.set_width(SUBNAV_W);
                            self.subnav_side(ui);
                        });
                        ui.add_space(SUBNAV_GAP);
                        ui.allocate_ui_with_layout(egui::vec2(content_w, h), Layout::top_down(Align::Min), |ui| {
                            ui.set_width(content_w);
                            egui::ScrollArea::vertical()
                                .id_salt(("ajustes", self.page as u8))
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    ui.multiply_opacity(0.35 + 0.65 * page_p);
                                    ui.set_width(content_w);
                                    ui.spacing_mut().item_spacing = egui::vec2(8.0, 0.0);
                                    self.current_page(ui);
                                    ui.add_space(SECTION_GAP + OUTER_MARGIN + 10.0);
                                });
                        });
                    });
                } else {
                    egui::ScrollArea::vertical()
                        .id_salt(("ajustes", self.page as u8))
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.multiply_opacity(0.35 + 0.65 * page_p);
                            self.subnav_tabs(ui);
                            ui.add_space(14.0);
                            centered(ui, CONTENT_WIDTH, |ui| {
                                ui.spacing_mut().item_spacing = egui::vec2(8.0, 0.0);
                                self.current_page(ui);
                            });
                            ui.add_space(SECTION_GAP + OUTER_MARGIN + 10.0);
                        });
                }
            });
        });
        for action in nav_actions {
            self.handle_nav(action);
        }

        if self.cfg != self.prev {
            self.prev = self.cfg.clone();
            self.last_edit = Some(Instant::now());
        }
        if let Some(t) = self.last_edit {
            if t.elapsed() >= Duration::from_millis(400) {
                self.last_edit = None;
                self.apply();
            } else {
                ctx.request_repaint_after(Duration::from_millis(420));
            }
        }
        self.news_modals(ctx);
        self.palette_overlay(ctx);
        if self.confirm_quit {
            let mut quit = false;
            let title = tr!("¿Salir de ClipEz?", "Quit ClipEz?", "Sair do ClipEz?");
            let sub = tr!("Deja de grabar y se cierra todo.", "Recording stops and everything closes.", "A gravação para e tudo é fechado.");
            let x = modal(ctx, "quit", title, sub, 480.0, |ui| {
                modal_body(ui, |ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(tr!(
                                "Se cierran el editor y esta ventana. Lo que todavía no guardaste como clip se pierde.\n\n\
                                 Si solo querés cerrar la ventana, usá la X: ClipEz sigue grabando en segundo plano.",
                                "The editor and this window close. Anything you haven't saved as a clip is lost.\n\n\
                                 If you only want to close the window, use the X: ClipEz keeps recording in the background.",
                                "O editor e esta janela são fechados. O que você ainda não salvou como clipe se perde.\n\n\
                                 Se quiser só fechar a janela, use o X: o ClipEz continua gravando em segundo plano.",
                            ))
                            .color(muted()),
                        )
                        .wrap(),
                    );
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
                if self.cfg != self.saved {
                    self.apply();
                }
                close_tray();
                Window::Editor.close();
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        if self.confirm_clear_cache {
            let mut doit = false;
            let title = tr!("¿Limpiar la caché del editor?", "Clear the editor cache?", "Limpar o cache do editor?");
            let sub = tr!(
                "Se borran miniaturas y formas de onda guardadas. Los videos no se tocan.",
                "Saved thumbnails and waveforms are removed. Your videos are not touched.",
                "Miniaturas e formas de onda salvas são removidas. Os vídeos não são alterados."
            );
            let x = modal(ctx, "clear_cache", title, sub, 480.0, |ui| {
                modal_body(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(sub).color(muted())).wrap());
                });
                modal_footer(ui, |ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if button_sized(ui, tr!("Limpiar", "Clear", "Limpar"), Kind::Danger, egui::vec2(120.0, 38.0)).clicked() {
                            doit = true;
                        }
                        if button_sized(ui, tr!("Cancelar", "Cancel", "Cancelar"), Kind::Secondary, egui::vec2(120.0, 38.0)).clicked() {
                            self.confirm_clear_cache = false;
                        }
                    });
                });
            });
            if x {
                self.confirm_clear_cache = false;
            }
            if doit {
                self.confirm_clear_cache = false;
                match crate::clipcache::clear_all() {
                    Ok(n) => {
                        let c = fmt_count(n);
                        self.global_note = Some(trf!(
                            "Se borraron {c} archivos de caché.",
                            "Removed {c} cache files.",
                            "Foram removidos {c} arquivos de cache."
                        ));
                    }
                    Err(e) => {
                        let err = e.to_string();
                        self.global_note = Some(trf!(
                            "No se pudo limpiar la caché: {err}",
                            "Couldn't clear the cache: {err}",
                            "Não foi possível limpar o cache: {err}"
                        ));
                    }
                }
            }
        }
    }
}

/// La carpeta de los clips y las de adentro (un nivel, como la biblioteca), con la fecha en que cambiaron.
/// La fecha se pide a cada carpeta: la que trae la lista de la de arriba Windows la actualiza tarde.
fn clip_dirs(root: &Path) -> Vec<(PathBuf, Option<SystemTime>)> {
    let subdirs = std::fs::read_dir(root).into_iter().flatten().flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir()));
    std::iter::once(root.to_path_buf())
        .chain(subdirs.map(|e| e.path()))
        .map(|d| {
            let m = std::fs::metadata(&d).and_then(|m| m.modified()).ok();
            (d, m)
        })
        .collect()
}

pub(super) fn clips_folder_bytes(dirs: &[(PathBuf, Option<SystemTime>)]) -> u64 {
    let mut sum = 0u64;
    for (dir, _) in dirs {
        if let Ok(rd) = std::fs::read_dir(dir) {
            for e in rd.flatten() {
                let p = e.path();
                if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("mp4")) {
                    sum += e.metadata().map(|m| m.len()).unwrap_or(0);
                }
            }
        }
    }
    sum
}

fn count_clips(dirs: &[(PathBuf, Option<SystemTime>)]) -> (usize, Option<SystemTime>) {
    let mut n = 0;
    let mut last = None;
    for (dir, _) in dirs {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("mp4")) {
                n += 1;
                if let Ok(m) = e.metadata().and_then(|m| m.modified()) {
                    if last.is_none_or(|l| m > l) {
                        last = Some(m);
                    }
                }
            }
        }
    }
    (n, last)
}
