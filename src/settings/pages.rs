//! Páginas de la ventana principal: Captura, Audio, Tiempos y atajos, Almacenamiento, Discord y Apariencia.

use std::time::SystemTime;

use eframe::egui::{self, Align, Layout, Margin, RichText, Sense, Stroke};

use crate::app::appearance::ThemeMode;
use crate::app::autostart;
use crate::app::keys::hotkey_name;
use crate::app::mode::Mode;
use crate::app::update;
use crate::config::{CaptureMode, Codec, GlobalAction, MAX_MBPS, MAX_SECONDS, MIN_MBPS, MIN_SECONDS, RESOLUTIONS};
use crate::i18n::{tr, trf, Lang, Language};

/// Calidades de video de un toque (Mbps): baja, media y alta.
const QUALITY: [u32; 3] = [15, 30, 60];
use crate::log::app_dir;
use crate::app::status::{self, LiveState};
use crate::record::{audio, screen, supported_codecs, Device, CPU_MAX_FPS, CPU_MAX_SHORT};
use crate::ui_kit::sound;
use crate::ui_kit::theme::*;
use crate::ui_kit::window::{disk_space, open_folder};

use crate::ui::theme::{COLUMN_GAP, CONTROL_HEIGHT, ROW_GAP, SECTION_GAP};

use super::{capture_hint, Page, SettingsApp, LABEL_W};

pub(super) fn page_title(ui: &mut egui::Ui, title: &str, sub: &str) {
    ui.label(RichText::new(title).family(bold()).size(26.0).color(text()));
    ui.add(egui::Label::new(RichText::new(sub).color(muted())).wrap());
    ui.add_space(SECTION_GAP);
}

/// Sección de Apariencia: mismo estilo que `section`, con unos píxeles menos de aire entre tarjetas.
fn compact_section(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui)) {
    caption(ui, title);
    card_panel(ui, add);
    ui.add_space(SECTION_GAP - 4.0);
}

impl SettingsApp {
    /// Barra lateral: logo, estado de la grabación, secciones y acceso al editor.
    pub(super) fn nav(&mut self, ui: &mut egui::Ui) {
        // El pie (actualizar, abrir el editor, la carpeta, salir) queda siempre abajo y entero; lo de arriba se desplaza
        // si la ventana es baja, así nunca quedan uno encima del otro.
        egui::TopBottomPanel::bottom("nav_foot")
            .frame(egui::Frame::none().inner_margin(Margin { top: ROW_GAP, bottom: 1.0, ..Default::default() }))
            .show_separator_line(false)
            .show_inside(ui, |ui| self.nav_footer(ui));
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| self.nav_top(ui));
    }

    /// Ventana baja: la barra lateral se compacta para que se vean todas las secciones.
    fn nav_low(ui: &egui::Ui) -> bool {
        ui.ctx().screen_rect().height() < 680.0
    }

    /// Lo de arriba de la barra lateral: logo, estado de la grabación y secciones.
    fn nav_top(&mut self, ui: &mut egui::Ui) {
        let low = Self::nav_low(ui);
        // Fila fija de 40 px para que el logo de 26×26 quede centrado verticalmente contra el
        // bloque de dos líneas (ClipEz + Studio), sin corrimiento óptico.
        ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 40.0), Layout::left_to_right(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            app_mark(ui, 26.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.label(RichText::new("ClipEz").family(bold()).size(20.0).color(text()));
                ui.label(RichText::new("Studio").size(11.0).color(muted()));
            });
        });
        let section_gap = if low { SECTION_GAP / 2.0 } else { SECTION_GAP };
        ui.add_space(section_gap);

        crate::ui::widgets::glass_card(ui, |ui| {
            ui.set_width(ui.available_width());
            let state = status::live(self.main_running, self.cfg.enabled, &self.recorder);
            if state == LiveState::Closed {
                ui.label(RichText::new(status::live_title(state)).color(text()));
                if !low {
                    ui.add_space(4.0);
                    ui.add(egui::Label::new(RichText::new(status::live_detail(state, &self.cfg, &self.recorder, || hotkey_name(self.cfg.hotkey_vk, self.cfg.hotkey_mods))).size(12.5).color(muted())).wrap());
                    ui.add_space(ROW_GAP);
                }
                if wide_button(ui, tr!("Iniciar grabadora", "Start recorder", "Iniciar gravador"), Kind::Primary, CONTROL_HEIGHT + 2.0).clicked() {
                    Mode::Tray { background: false }.launch();
                }
            } else {
                let col = match state {
                    LiveState::Recording => live(),
                    LiveState::Starting => accent(),
                    LiveState::GameHidden => warn(),
                    LiveState::Error => danger(),
                    LiveState::Paused => muted(),
                    LiveState::Closed => muted(),
                };
                ui.horizontal(|ui| {
                    status_dot(ui, col);
                    ui.label(RichText::new(status::live_title(state)).family(bold()).color(col));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        toggle(ui, &mut self.cfg.enabled).on_hover_text(if self.cfg.enabled { tr!("Pausar", "Pause", "Pausar") } else { tr!("Reanudar", "Resume", "Retomar") });
                    });
                });
                let sub = status::live_detail(state, &self.cfg, &self.recorder, || hotkey_name(self.cfg.hotkey_vk, self.cfg.hotkey_mods));
                ui.add(egui::Label::new(RichText::new(sub).size(12.5).color(muted())).wrap());
            }
        });
        ui.add_space(section_gap);

        // Lista de secciones con indicador activo deslizante por spring.
        let entries = [
            (Page::Capture, tr!("Captura", "Capture", "Captura")),
            (Page::Audio, tr!("Audio", "Audio", "Áudio")),
            (Page::TimingKeys, tr!("Tiempos y atajos", "Times & shortcuts", "Tempos e atalhos")),
            (Page::Storage, tr!("Almacenamiento", "Storage", "Armazenamento")),
            (Page::DiscordShare, tr!("Compartir (Discord)", "Share (Discord)", "Compartilhar (Discord)")),
            (Page::Appearance, tr!("Apariencia y salud", "Appearance & health", "Aparência e saúde")),
        ];
        let (row_h, gap) = if low { (CONTROL_HEIGHT - 4.0, 1.0) } else { (CONTROL_HEIGHT + 6.0, 3.0_f32) };
        let total_h = entries.len() as f32 * row_h + (entries.len().saturating_sub(1)) as f32 * gap;
        let (list_rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), total_h), Sense::hover());
        let t = crate::ui::theme::tokens();
        let active_idx = entries.iter().position(|(p, _)| *p == self.page).unwrap_or(0) as f32;
        let dt = crate::ui::motion::frame_dt(ui.ctx());
        let y = crate::ui::motion::animate_spring(ui.ctx(), egui::Id::new("settings_nav_pill_y"), active_idx, dt, crate::ui::motion::SpringPreset::Pill);
        let pill = egui::Rect::from_min_size(
            egui::pos2(list_rect.left(), list_rect.top() + y * (row_h + gap)),
            egui::vec2(list_rect.width(), row_h),
        );
        let radius = if t.finish == crate::ui::theme::SurfaceFinish::Brutalist { t.corner_radius_sm.min(2.0) } else { t.corner_radius_md };
        {
            let p = ui.painter().with_clip_rect(list_rect.expand(4.0));
            // Píldora activa: el color de ítem activo del tema (acento en los acabados viejos).
            p.rect_filled(pill, radius, t.nav_active);
            if t.finish == crate::ui::theme::SurfaceFinish::Brutalist {
                p.rect_stroke(pill.shrink(1.0), radius, Stroke::new(t.border_width, t.panel_stroke_bottom));
            }
        }
        for (i, (page, label)) in entries.iter().enumerate() {
            let row = egui::Rect::from_min_size(egui::pos2(list_rect.left(), list_rect.top() + i as f32 * (row_h + gap)), egui::vec2(list_rect.width(), row_h));
            let resp = ui.interact(row, ui.id().with(("nav_item", i)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            let active = *page == self.page;
            let (col, weight_font) = if active {
                (t.nav_active_fg, bold())
            } else if resp.hovered() {
                (t.text_primary, egui::FontFamily::Proportional)
            } else {
                (t.text_secondary, egui::FontFamily::Proportional)
            };
            ui.painter().text(
                egui::pos2(row.left() + 16.0, row.center().y),
                egui::Align2::LEFT_CENTER,
                label,
                egui::FontId::new(14.5, weight_font),
                col,
            );
            if resp.clicked() {
                self.page = *page;
                self.end_capture();
            }
        }
    }

    /// Pie de la barra lateral, de arriba hacia abajo: actualizar (si hay versión nueva), abrir el editor, la carpeta
    /// de clips y salir.
    fn nav_footer(&mut self, ui: &mut egui::Ui) {
        // Margen lateral de seguridad para que el hover/press de las píldoras no se recorte
        // contra el clip_rect de la tarjeta de la sidebar.
        egui::Frame::none()
            .inner_margin(Margin { left: 6.0, right: 6.0, top: 0.0, bottom: 0.0 })
            .show(ui, |ui| {
                ui.scope(|ui| {
                    ui.spacing_mut().item_spacing.y = ROW_GAP;
                    // Altura dinámica (min_size + padding del botón): crece junto al texto/ícono.
                    let w = ui.available_width();
                    self.update_button(ui);
                    // Un solo botón principal: con la grabadora cerrada, lo principal es abrirla.
                    let editor = if self.main_running { Kind::Primary } else { Kind::Secondary };
                    let (open, folder) = (tr!("Abrir editor", "Open editor", "Abrir editor"), tr!("Carpeta de clips", "Clips folder", "Pasta de clipes"));
                    let (open, folder) = if Self::nav_low(ui) {
                        ui.horizontal(|ui| {
                            let open = icon_button(ui, Glyph::Film, open, editor, egui::vec2(w - ICON_BUTTON - ui.spacing().item_spacing.x, 0.0));
                            (open, icon_only_button(ui, Glyph::Folder, Kind::Secondary, folder))
                        })
                        .inner
                    } else {
                        (icon_button(ui, Glyph::Film, open, editor, egui::vec2(w, 0.0)), icon_button(ui, Glyph::Folder, folder, Kind::Secondary, egui::vec2(w, 0.0)))
                    };
                    if open.clicked() {
                        Mode::Editor(None).launch();
                    }
                    if folder.clicked() {
                        open_folder(&self.cfg.output_dir);
                    }
                });
                if !Self::nav_low(ui) {
                    ui.add_space(ROW_GAP);
                    divider(ui);
                    ui.add_space(ROW_GAP);
                }
                let w = ui.available_width();
                if button_sized(ui, tr!("Salir de ClipEz", "Quit ClipEz", "Sair do ClipEz"), Kind::Danger, egui::vec2(w, 0.0))
                    .on_hover_text(tr!("Deja de grabar y cierra todo", "Stops recording and closes everything", "Para de gravar e fecha tudo"))
                    .clicked()
                {
                    self.confirm_quit = true;
                }
            });
    }

    pub(super) fn capture_page(&mut self, ui: &mut egui::Ui) {
        page_title(
            ui,
            tr!("Captura", "Capture", "Captura"),
            tr!(
                "Pausá o reanudá desde la barra lateral. Acá configurás qué y cómo se graba.",
                "Pause or resume from the sidebar. Here you set what gets recorded and how.",
                "Pause ou retome pela barra lateral. Aqui você configura o que e como gravar."
            ),
        );
        self.capture_preferences_section(ui);
        self.capture_video_section(ui);
    }

    pub(super) fn audio_page(&mut self, ui: &mut egui::Ui) {
        page_title(
            ui,
            tr!("Audio", "Audio", "Áudio"),
            tr!("Juego, escritorio y micrófono en tus clips.", "Game, desktop and microphone in your clips.", "Jogo, área de trabalho e microfone nos seus clipes."),
        );
        self.audio_section(ui);
    }

    pub(super) fn timing_keys_page(&mut self, ui: &mut egui::Ui) {
        page_title(
            ui,
            tr!("Tiempos y atajos", "Times & shortcuts", "Tempos e atalhos"),
            tr!(
                "Tecla principal, duración del clip, reach-back, RAM y atajos globales.",
                "Main key, clip length, reach-back, RAM and global shortcuts.",
                "Tecla principal, duração do clipe, reach-back, RAM e atalhos globais."
            ),
        );
        self.clip_key_hero(ui);
        ui.add_space(SECTION_GAP);
        self.timing_section(ui);
        self.notifications_section(ui);
        self.global_keys_section(ui);
    }

    pub(super) fn storage_page(&mut self, ui: &mut egui::Ui) {
        page_title(
            ui,
            tr!("Almacenamiento", "Storage", "Armazenamento"),
            tr!("Dónde se guardan los clips y cuánto espacio ocupan.", "Where clips are stored and how much space they use.", "Onde os clipes são salvos e quanto espaço ocupam."),
        );
        self.storage_section(ui);
    }

    pub(super) fn discord_share_page(&mut self, ui: &mut egui::Ui) {
        page_title(
            ui,
            tr!("Compartir (Discord)", "Share (Discord)", "Compartilhar (Discord)"),
            tr!(
                "Webhook y límite por archivo. Nunca sube solo: solo desde el editor.",
                "Webhook and file size limit. Never uploads on its own: only from the editor.",
                "Webhook e limite por arquivo. Nunca envia sozinho: só pelo editor."
            ),
        );
        self.discord_section(ui);
    }

    pub(super) fn appearance_page(&mut self, ui: &mut egui::Ui) {
        ui.scope(|ui| {
            // Unos píxeles menos de aire vertical entre tarjetas para que «Acerca de» entre mejor a 1080p.
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.label(RichText::new(tr!("Apariencia y salud", "Appearance & health", "Aparência e saúde")).family(bold()).size(26.0).color(text()));
            ui.add(egui::Label::new(RichText::new(tr!(
                "Tema, idioma, animaciones, encoders y datos de la app.",
                "Theme, language, animations, encoders and app info.",
                "Tema, idioma, animações, encoders e dados do app."
            )).color(muted())).wrap());
            ui.add_space(SECTION_GAP - 4.0);
            self.theme_section(ui);
            self.language_section(ui);
            self.encoders_detected_section(ui);
            self.about_section(ui);
        });
    }

    fn refresh_detected_codecs(&mut self) {
        let found = supported_codecs();
        if !found.is_empty() {
            self.detected_codecs = found;
        }
    }

    /// Versión nueva: un botón más al pie de la barra lateral, del tamaño de los otros (como en
    /// Discord o Medal), no un cartel. La bandeja ya avisa con una notificación.
    fn update_button(&mut self, ui: &mut egui::Ui) {
        let Some((v, _)) = self.update.clone() else { return };
        let busy = self.update_busy();
        let label = if busy {
            trf!("Bajando la {v}…", "Downloading {v}…", "Baixando a {v}…")
        } else {
            trf!("Actualizar a {v}", "Update to {v}", "Atualizar para {v}")
        };
        let cur = update::current();
        let tip = trf!("Tenés la {cur}.", "You have {cur}.", "Você tem a {cur}.");
        let size = egui::vec2(ui.available_width(), 36.0);
        let r = ui.add_enabled_ui(!busy, |ui| icon_button(ui, Glyph::Download, &label, Kind::Secondary, size)).inner;
        if r.on_hover_text(&tip).on_disabled_hover_text(&tip).clicked() {
            self.ask_update(&v);
        }
        if let Some(Err(e)) = self.update_status.lock().unwrap().clone() {
            let msg = trf!("No se pudo actualizar: {e}", "Couldn't update: {e}", "Não foi possível atualizar: {e}");
            ui.add(egui::Label::new(RichText::new(msg).size(12.0).color(danger())).wrap());
        }
    }

    /// Tarjeta principal: la tecla para guardar clips, dibujada como una tecla que se toca para cambiar.
    /// El juego que se está grabando ahora (solo con la grabadora andando y sin pausa).
    fn recording_game(&self) -> Option<&str> {
        self.recorder.game.as_deref().filter(|_| self.main_running && self.cfg.enabled && self.recorder.error.is_none())
    }

    fn clip_key_hero(&mut self, ui: &mut egui::Ui) {
        let a = GlobalAction::SaveClip;
        let (vk, mods) = self.cfg.hotkey(a);
        let waiting = self.capturing == Some(a);
        hero_card(ui, |ui| {
                ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 76.0), Layout::left_to_right(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 22.0;
                    let key_label = if waiting { tr!("Apretá…", "Press…", "Aperte…").to_string() } else { hotkey_name(vk, mods) };
                    let tip = tr!("Tocá para cambiar la tecla", "Click to change the key", "Clique para mudar a tecla");
                    if crate::ui::widgets::keybind_cap(ui, &key_label, waiting).on_hover_text(tip).clicked() {
                        self.start_capture(a);
                    }
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        ui.add_space(4.0);
                        let title = tr!("Tu tecla para guardar clips", "Your key to save clips", "Sua tecla para salvar clipes");
                        ui.label(RichText::new(title).family(bold()).size(20.0).color(text()));
                        let sub = if waiting {
                            let hint = capture_hint();
                            trf!("Apretá la tecla nueva. {hint}", "Press the new key. {hint}", "Aperte a tecla nova. {hint}")
                        } else {
                            let (key, secs) = (hotkey_name(vk, mods), fmt_secs(self.cfg.seconds));
                            match self.recording_game() {
                                Some(g) => trf!(
                                    "Grabando {g}: apretá {key} en cualquier momento y se guardan los últimos {secs}.",
                                    "Recording {g}: press {key} at any time and the last {secs} are saved.",
                                    "Gravando {g}: aperte {key} a qualquer momento e os últimos {secs} são salvos."
                                ),
                                None => trf!(
                                    "Apretá {key} en cualquier momento, incluso en el juego, y se guardan los últimos {secs}.",
                                    "Press {key} at any time, even in game, and the last {secs} are saved.",
                                    "Aperte {key} a qualquer momento, até no jogo, e os últimos {secs} são salvos."
                                ),
                            }
                        };
                        ui.add(egui::Label::new(RichText::new(sub).color(muted())).wrap());
                        let note = match &self.global_note {
                            Some(n) if !waiting => n.clone(),
                            _ => tr!("Tocá la tecla para cambiarla.", "Click the key to change it.", "Clique na tecla para mudá-la.").to_string(),
                        };
                        ui.label(RichText::new(note).size(12.5).color(muted()));
                    });
                });
            });
    }

    pub(super) fn about_section(&mut self, ui: &mut egui::Ui) {
        compact_section(ui, tr!("Acerca de", "About", "Sobre"), |ui| {
            row(ui, tr!("Versión", "Version", "Versão"), LABEL_W, |ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    match self.update.clone() {
                    Some((v, _)) => {
                        let busy = self.update_busy();
                        let label = if busy {
                            tr!("Actualizando…", "Updating…", "Atualizando…").to_string()
                        } else {
                            trf!("Actualizar a {v}", "Update to {v}", "Atualizar para {v}")
                        };
                        if ui.add_enabled_ui(!busy, |ui| button(ui, &label, Kind::Secondary)).inner.clicked() {
                            self.ask_update(&v);
                        }
                    }
                    None => {
                        let check = tr!("Buscar actualizaciones", "Check for updates", "Buscar atualizações");
                        let busy = tr!("Buscando…", "Checking…", "Verificando…");
                        let label = if self.checking { busy } else { check };
                        // Del ancho del más largo de los dos textos: al pasar a "Buscando…" no se achica ni se corre.
                        let size = egui::vec2(button_width(ui, None, check).max(button_width(ui, None, busy)), 0.0);
                        if ui.add_enabled_ui(!self.checking, |ui| button_sized(ui, label, Kind::Secondary, size)).inner.clicked() {
                            self.start_check();
                        }
                    }
                    }
                    // La versión, en lo que deja el botón.
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(format!("ClipEz {}", env!("CARGO_PKG_VERSION"))).color(text())).truncate());
                    });
                });
            });
            hint(
                ui,
                LABEL_W + COLUMN_GAP,
                tr!(
                    "Tipografía: Plus Jakarta Sans (SIL OFL 1.1)",
                    "Typeface: Plus Jakarta Sans (SIL OFL 1.1)",
                    "Tipografia: Plus Jakarta Sans (SIL OFL 1.1)"
                ),
            );
            self.finish_check(ui.ctx());
            if let Some(note) = self.check_note.clone() {
                hint(ui, LABEL_W + COLUMN_GAP, note);
            }
            divider(ui);
            row(ui, tr!("Datos y registro", "Data and log", "Dados e registro"), LABEL_W, |ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icon_button(ui, Glyph::Folder, tr!("Abrir carpeta", "Open folder", "Abrir pasta"), Kind::Secondary, egui::Vec2::ZERO).clicked() {
                        open_folder(&app_dir());
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(app_dir().display().to_string()).color(muted())).truncate());
                    });
                });
            });
        });
    }

    /// Con qué se codifica, mientras graba. Si es el procesador, por qué y qué cambia.
    fn encoder_row(&self, ui: &mut egui::Ui) {
        let Some(d) = self.recorder.device.as_ref().filter(|_| self.main_running && self.cfg.enabled) else { return };
        row(ui, tr!("Codifica con", "Encoding with", "Codifica com"), LABEL_W, |ui| {
            let label = match d {
                Device::Gpu(Some(v)) => trf!("Placa de video ({v})", "Graphics card ({v})", "Placa de vídeo ({v})"),
                Device::Gpu(None) => tr!("Placa de video", "Graphics card", "Placa de vídeo").into(),
                Device::Cpu => tr!("Procesador", "Processor", "Processador").into(),
            };
            ui.add(egui::Label::new(RichText::new(label).color(text())).truncate());
        });
        if *d == Device::Cpu {
            let (p, fps) = (CPU_MAX_SHORT, CPU_MAX_FPS);
            hint(
                ui,
                LABEL_W + COLUMN_GAP,
                trf!(
                    "Tu placa de video no tiene codificador de video o no se pudo usar, así que ClipEz usa el procesador y graba hasta {p}p a {fps} cuadros por segundo para no frenar el juego.",
                    "Your graphics card has no video encoder or it couldn't be used, so ClipEz uses the processor and records up to {p}p at {fps} frames per second so it doesn't slow down your game.",
                    "Sua placa de vídeo não tem codificador de vídeo ou ele não pôde ser usado, então o ClipEz usa o processador e grava até {p}p a {fps} quadros por segundo para não deixar o jogo lento."
                ),
            );
        }
    }

    fn capture_preferences_section(&mut self, ui: &mut egui::Ui) {
        section(ui, tr!("Sistema", "System", "Sistema"), |ui| {
            row(ui, tr!("Iniciar con Windows", "Start with Windows", "Iniciar com o Windows"), LABEL_W, |ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let mut a = self.autostart;
                    if toggle(ui, &mut a).changed() {
                        autostart::set(a);
                        self.autostart = autostart::enabled();
                    }
                });
            });
        });
    }

    fn timing_section(&mut self, ui: &mut egui::Ui) {
        section(ui, tr!("Tiempos", "Timing", "Tempos"), |ui| {
            let max = self.cfg.max_seconds();
            row(ui, tr!("Duración del clip", "Clip length", "Duração do clipe"), LABEL_W, |ui| {
                crate::ui::widgets::glass_slider(ui, &mut self.cfg.seconds, MIN_SECONDS..=max, " s");
            });
            let secs = fmt_secs(self.cfg.seconds);
            let mut why = trf!(
                "Guarda los últimos {secs} antes de apretar la tecla.",
                "Saves the last {secs} before you press the key.",
                "Salva os últimos {secs} antes de você apertar a tecla."
            );
            if max < MAX_SECONDS {
                let max = fmt_secs(max);
                why += &trf!(
                    " Con esta calidad y la RAM de tu PC, llega hasta {max}.",
                    " With this quality and your PC's RAM, it goes up to {max}.",
                    " Com esta qualidade e a RAM do seu PC, vai até {max}."
                );
            }
            hint(ui, LABEL_W + COLUMN_GAP, why);
            divider(ui);
            row(
                ui,
                tr!("Extender clip (doble tecla)", "Extend clip (double press)", "Estender clipe (toque duplo)"),
                LABEL_W,
                |ui| {
                    toggle(ui, &mut self.cfg.reach_back_enabled);
                },
            );
            hint(
                ui,
                LABEL_W + COLUMN_GAP,
                tr!(
                    "Si apretás guardar otra vez dentro de 10 s, extiende el clip 10 s hacia atrás y hasta la segunda pulsación.",
                    "Pressing save again within 10 s extends the clip 10 s earlier and up to the second press.",
                    "Apertar salvar de novo em até 10 s estende o clipe 10 s para trás e até o segundo toque."
                ),
            );
            divider(ui);
            row(ui, tr!("Memoria", "Memory", "Memória"), LABEL_W, |ui| {
                let ram = fmt_bytes(self.cfg.typical_ram_mb() as f64 * 1e6);
                let txt = trf!("Unos {ram} de RAM mientras graba", "About {ram} of RAM while recording", "Cerca de {ram} de RAM enquanto grava");
                ui.add(egui::Label::new(RichText::new(txt).family(bold()).color(text())).wrap());
            });
            hint(
                ui,
                LABEL_W + COLUMN_GAP,
                tr!(
                    "Aproximado, como lo muestra el Administrador de tareas. Sube un poco con más segundos, más calidad o mucho movimiento en pantalla.",
                    "Approximate, as Task Manager shows it. It goes up a bit with more seconds, higher quality or lots of motion on screen.",
                    "Aproximado, como o Gerenciador de Tarefas mostra. Sobe um pouco com mais segundos, mais qualidade ou muito movimento na tela."
                ),
            );
        });
    }

    fn notifications_section(&mut self, ui: &mut egui::Ui) {
        section(ui, tr!("Sonido y aviso", "Sound and notification", "Som e aviso"), |ui| {
            row(ui, tr!("Sonido al guardar", "Sound on save", "Som ao salvar"), LABEL_W, |ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    toggle(ui, &mut self.cfg.sound_on_save);
                    if crate::ui::widgets::glass_button(ui, None, tr!("Probar sonido", "Test sound", "Testar som"), Kind::Secondary, egui::Vec2::ZERO).clicked() {
                        sound::play_saved();
                    }
                });
            });
            divider(ui);
            row(ui, tr!("Aviso al guardar", "Notification on save", "Aviso ao salvar"), LABEL_W, |ui| {
                toggle(ui, &mut self.cfg.notify_on_save);
            });
            hint(
                ui,
                LABEL_W + COLUMN_GAP,
                tr!(
                    "Muestra una notificación de Windows con cada clip guardado: la tocás y se abre en el editor. Jugando en pantalla completa, Windows puede dejarla en el centro de notificaciones.",
                    "Shows a Windows notification with each saved clip: click it to open the editor. While you play in full screen, Windows may keep it in the notification center.",
                    "Mostra uma notificação do Windows com cada clipe salvo: clique nela para abrir no editor. Jogando em tela cheia, o Windows pode deixá-la na central de notificações."
                ),
            );
        });
    }

    fn storage_section(&mut self, ui: &mut egui::Ui) {
        section(ui, tr!("Clips", "Clips", "Clipes"), |ui| {
            row(ui, tr!("Carpeta", "Folder", "Pasta"), LABEL_W, |ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if button(ui, tr!("Cambiar", "Change", "Alterar"), Kind::Secondary).clicked() {
                        if let Some(p) = rfd::FileDialog::new()
                            .set_title(tr!("Carpeta para los clips", "Folder for clips", "Pasta para os clipes"))
                            .set_directory(&self.cfg.output_dir)
                            .pick_folder()
                        {
                            self.cfg.output_dir = p;
                        }
                    }
                    let path = self.cfg.output_dir.display().to_string();
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(&path).color(muted())).truncate()).on_hover_text(path);
                    });
                });
            });
            divider(ui);
            let (n, last) = self.clips;
            let count = fmt_count(n);
            let count_txt = match n {
                0 => tr!("Ningún clip guardado", "No saved clips", "Nenhum clipe salvo").to_string(),
                1 => trf!("{count} clip guardado", "{count} saved clip", "{count} clipe salvo"),
                _ => trf!("{count} clips guardados", "{count} saved clips", "{count} clipes salvos"),
            };
            row(ui, tr!("Cantidad", "Count", "Quantidade"), LABEL_W, |ui| {
                let mut line = count_txt;
                if let Some(t) = last {
                    line.push_str(" · ");
                    line.push_str(&trf!("último {}", "last {}", "último {}", ago(t)));
                }
                ui.add(egui::Label::new(RichText::new(line).color(text())).wrap());
            });
            divider(ui);
            let used = self.clips_bytes;
            row(ui, tr!("Espacio usado", "Space used", "Espaço usado"), LABEL_W, |ui| {
                ui.label(RichText::new(fmt_bytes(used as f64)).color(text()));
            });
            if let Some(d) = disk_space(&self.cfg.output_dir) {
                row(ui, tr!("Espacio libre", "Free space", "Espaço livre"), LABEL_W, |ui| {
                    let free = fmt_bytes(d.free as f64);
                    let total = fmt_bytes(d.total as f64);
                    ui.label(RichText::new(trf!("{free} de {total}", "{free} of {total}", "{free} de {total}")).color(text()));
                });
            }
            divider(ui);
            row(ui, tr!("Caché del editor", "Editor cache", "Cache do editor"), LABEL_W, |ui| {
                ui.label(
                    RichText::new(tr!(
                        "Miniaturas y formas de onda (se vuelven a calcular solas).",
                        "Thumbnails and waveforms (they rebuild on their own).",
                        "Miniaturas e formas de onda (recalculam sozinhas)."
                    ))
                    .color(muted())
                    .size(12.5),
                );
            });
            row(ui, tr!("Limpiar caché", "Clear cache", "Limpar cache"), LABEL_W, |ui| {
                if button(ui, tr!("Limpiar ahora…", "Clear now…", "Limpar agora…"), Kind::Secondary).clicked() {
                    self.confirm_clear_cache = true;
                }
            });
            if let Some(n) = &self.global_note {
                ui.add_space(4.0);
                hint(ui, LABEL_W + COLUMN_GAP, n.clone());
            }
        });
    }

    fn theme_section(&mut self, ui: &mut egui::Ui) {
        compact_section(ui, tr!("Tema e interfaz", "Theme & interface", "Tema e interface"), |ui| {
            row(ui, tr!("Tema", "Theme", "Tema"), LABEL_W, |ui| {
                let opts = [
                    (ThemeMode::Dark, ThemeMode::Dark.label()),
                    (ThemeMode::Light, ThemeMode::Light.label()),
                    (ThemeMode::System, ThemeMode::System.label()),
                ];
                let mut t = self.ui.theme;
                if seg(ui, &mut t, &opts) {
                    self.ui.theme = t;
                    self.save_ui(ui.ctx());
                }
            });
            hint(
                ui,
                LABEL_W + COLUMN_GAP,
                tr!(
                    "El editor y esta ventana usan el mismo tema. La vista previa y la línea de tiempo siguen oscuras.",
                    "The editor and this window share the same theme. Preview and timeline stay dark.",
                    "O editor e esta janela usam o mesmo tema. A prévia e a linha do tempo continuam escuras."
                ),
            );
            divider(ui);
            row(ui, tr!("Acabado", "Finish", "Acabamento"), LABEL_W, |ui| {
                let opts: Vec<(crate::ui::theme::SurfaceFinish, &str)> =
                    crate::ui::theme::SurfaceFinish::ALL.iter().map(|&f| (f, f.label())).collect();
                let mut f = self.ui.surface_finish;
                if seg(ui, &mut f, &opts) {
                    self.ui.surface_finish = f;
                    self.save_ui(ui.ctx());
                }
            });
            hint(
                ui,
                LABEL_W + COLUMN_GAP,
                tr!(
                    "Prism, Liquid y Obsidian son vidrio translúcido; Classic es más sobrio, Brutalist usa bordes duros y Estudio es plano, sin vidrio ni orbes.",
                    "Prism, Liquid and Obsidian are translucent glass; Classic is calmer, Brutalist uses hard edges and Studio is flat, with no glass or orbs.",
                    "Prism, Liquid e Obsidian são vidro translúcido; Classic é mais sóbrio, Brutalist usa bordas duras e Estúdio é plano, sem vidro nem orbes."
                ),
            );
            row(ui, tr!("Color", "Color", "Cor"), LABEL_W, |ui| {
                let mut skin = self.ui.color_skin;
                let opts = crate::ui::theme::ColorSkin::ALL.map(|s| (s, s.label()));
                if seg(ui, &mut skin, &opts) {
                    self.ui.color_skin = skin;
                    self.save_ui(ui.ctx());
                }
            });
            // Fila de swatches en vivo, igual que la del popup Estilo del editor.
            // Si la ventana queda angosta, el margen izquierdo se achica para que entren todos.
            let n = crate::ui::theme::ColorSkin::ALL.len() as f32;
            let swatches_w = n * crate::ui::widgets::SKIN_SWATCH + (n - 1.0) * 8.0;
            let indent = (LABEL_W + COLUMN_GAP).min((ui.available_width() - swatches_w).max(0.0));
            ui.horizontal(|ui| {
                ui.add_space(indent);
                ui.spacing_mut().item_spacing.x = 8.0;
                let dark = crate::ui::theme::active_dark();
                for s in crate::ui::theme::ColorSkin::ALL {
                    if crate::ui::widgets::skin_swatch(ui, s, dark, s == self.ui.color_skin).on_hover_text(s.label()).clicked() && self.ui.color_skin != s {
                        self.ui.color_skin = s;
                        self.save_ui(ui.ctx());
                    }
                }
            });
            hint(
                ui,
                LABEL_W + COLUMN_GAP,
                tr!(
                    "Ónix, Perla y Aurora usan negro con degradado en Oscuro y blanco con degradado en Claro (salvo Brutalist y Estudio).",
                    "Onyx, Pearl and Aurora use black with a gradient in Dark and white with a gradient in Light (except Brutalist and Studio).",
                    "Ônix, Pérola e Aurora usam preto com degradê no Escuro e branco com degradê no Claro (exceto Brutalist e Estúdio)."
                ),
            );
            hint(
                ui,
                LABEL_W + COLUMN_GAP,
                tr!(
                    "Los cambios se aplican en vivo en el editor y esta ventana.",
                    "Changes apply live to the editor and this window.",
                    "As mudanças são aplicadas ao vivo no editor e nesta janela."
                ),
            );
            divider(ui);
            row(ui, tr!("Reducir animaciones", "Reduce animations", "Reduzir animações"), LABEL_W, |ui| {
                if toggle(ui, &mut self.ui.reduce_animations).changed() {
                    self.save_ui(ui.ctx());
                }
            });
            hint(
                ui,
                LABEL_W + COLUMN_GAP,
                tr!(
                    "Se suma a la opción de Windows «Mostrar animaciones en Windows»: si Windows las tiene apagadas, también se reducen aquí.",
                    "Adds to Windows’ “Show animations in Windows”: if Windows has them off, animations are reduced here too.",
                    "Soma-se à opção do Windows «Mostrar animações no Windows»: se o Windows as desativou, também se reduzem aqui."
                ),
            );
        });
    }

    fn language_section(&mut self, ui: &mut egui::Ui) {
        compact_section(ui, tr!("Idioma", "Language", "Idioma"), |ui| {
            row(ui, tr!("Idioma", "Language", "Idioma"), LABEL_W, |ui| {
                let mut opts = vec![(Language::Auto, tr!("Automático", "Automatic", "Automático"))];
                opts.extend(Lang::ALL.map(|l| (Language::from(l), l.name())));
                dropdown(ui, &mut self.cfg.language, &opts);
            });
            let system = Language::Auto.resolve().name();
            hint(
                ui,
                LABEL_W + COLUMN_GAP,
                trf!(
                    "Automático usa el idioma de Windows ({system}).",
                    "Automatic follows the Windows language ({system}).",
                    "Automático segue o idioma do Windows ({system})."
                ),
            );
        });
    }

    fn encoders_detected_section(&mut self, ui: &mut egui::Ui) {
        compact_section(ui, tr!("Encoders detectados", "Detected encoders", "Encoders detectados"), |ui| {
            row(ui, tr!("Hardware", "Hardware", "Hardware"), LABEL_W, |ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if button(ui, tr!("Volver a detectar", "Detect again", "Detectar de novo"), Kind::Secondary).clicked() {
                        self.refresh_detected_codecs();
                        let supported = self.detected_codecs.clone();
                        if !supported.contains(&self.cfg.codec) {
                            self.cfg.codec = Codec::H264;
                        }
                    }
                    if self.detected_codecs.is_empty() {
                        ui.label(RichText::new(tr!("Ninguno detectado todavía", "None detected yet", "Nenhum detectado ainda")).color(muted()));
                    } else {
                        let list = self.detected_codecs.iter().map(|c| c.label()).collect::<Vec<_>>().join(", ");
                        ui.add(egui::Label::new(RichText::new(list).color(text())).wrap());
                    }
                });
            });
            hint(
                ui,
                LABEL_W + COLUMN_GAP,
                tr!(
                    "Códecs que alguna placa de tu PC puede codificar por hardware. En Captura elegís cuál usar al grabar.",
                    "Codecs your PC's graphics can encode in hardware. On Capture you pick which one to record with.",
                    "Codecs que alguma placa do seu PC pode codificar por hardware. Em Captura você escolhe qual usar ao gravar."
                ),
            );
        });
    }

    fn capture_video_section(&mut self, ui: &mut egui::Ui) {
        section(ui, tr!("Video", "Video", "Vídeo"), |ui| {
            row(ui, tr!("Calidad", "Quality", "Qualidade"), LABEL_W, |ui| {
                // 0 = "Personalizada": se elige el bitrate a mano.
                let mut q = if self.custom_quality || !QUALITY.contains(&self.cfg.bitrate_mbps) { 0 } else { self.cfg.bitrate_mbps };
                let opts = [
                    (QUALITY[0], tr!("Baja", "Low", "Baixa")),
                    (QUALITY[1], tr!("Media", "Medium", "Média")),
                    (QUALITY[2], tr!("Alta", "High", "Alta")),
                    (0, tr!("Personalizada", "Custom", "Personalizada")),
                ];
                if seg(ui, &mut q, &opts) {
                    self.custom_quality = q == 0;
                    if q != 0 {
                        self.cfg.bitrate_mbps = q;
                    }
                }
            });
            if self.custom_quality || !QUALITY.contains(&self.cfg.bitrate_mbps) {
                row(ui, "", LABEL_W, |ui| {
                    crate::ui::widgets::glass_slider(ui, &mut self.cfg.bitrate_mbps, MIN_MBPS..=MAX_MBPS, " Mbps");
                });
                hint(
                    ui,
                    LABEL_W + COLUMN_GAP,
                    tr!(
                        "Más Mbps, mejor imagen y clips más pesados. A 1080p y 60 fps, 40 a 60 ya se ve muy bien; a 1440p o 4K, conviene 80 o más.",
                        "More Mbps, better image and bigger clips. At 1080p and 60 fps, 40 to 60 already looks great; at 1440p or 4K, go for 80 or more.",
                        "Mais Mbps, imagem melhor e clipes mais pesados. Em 1080p e 60 fps, 40 a 60 já fica ótimo; em 1440p ou 4K, use 80 ou mais."
                    ),
                );
            }
            // Más calidad, menos segundos entran en la RAM: se recorta en el mismo cuadro.
            self.cfg.seconds = self.cfg.seconds.min(self.cfg.max_seconds());
            row(ui, tr!("Resolución", "Resolution", "Resolução"), LABEL_W, |ui| {
                let native = tr!("Como el monitor", "Same as monitor", "Igual ao monitor");
                let labels = RESOLUTIONS.map(|r| if r == 0 { native.to_string() } else { format!("{r}p") });
                let opts: Vec<(u32, &str)> = RESOLUTIONS.iter().zip(&labels).map(|(&r, l)| (r, l.as_str())).collect();
                seg(ui, &mut self.cfg.resolution, &opts);
            });
            hint(
                ui,
                LABEL_W + COLUMN_GAP,
                tr!(
                    "Con la forma de tu monitor: si jugás con resolución estirada, el clip sale estirado como lo ves. Menos resolución, clips más livianos.",
                    "With your monitor's shape: if you play stretched, the clip comes out stretched just as you see it. Lower resolution, lighter clips.",
                    "Com o formato do seu monitor: se você joga com resolução esticada, o clipe sai esticado como você vê. Menos resolução, clipes mais leves."
                ),
            );
            row(ui, tr!("Cuadros por segundo", "Frames per second", "Quadros por segundo"), LABEL_W, |ui| {
                seg(ui, &mut self.cfg.fps, &[(30, "30"), (60, "60"), (120, "120"), (200, "200"), (240, "240")]);
            });
            let codec = if self.cfg.codec == Codec::Av1 { "AV1" } else if self.cfg.codec == Codec::Hevc { "HEVC" } else { "H.264" };
            hint(
                ui,
                LABEL_W + COLUMN_GAP,
                trf!(
                    "Video MP4 ({codec}): se reproduce en cualquier PC, celular, Discord o WhatsApp. A más cuadros, conviene más Mbps.",
                    "MP4 video ({codec}): plays on any PC, phone, Discord or WhatsApp. More frames, more Mbps recommended.",
                    "Vídeo MP4 ({codec}): roda em qualquer PC, celular, Discord ou WhatsApp. Mais quadros, mais Mbps recomendados."
                ),
            );
            // Solo se ofrecen los códecs que alguna placa de la PC codifica por hardware.
            let supported = self.detected_codecs.clone();
            if !supported.contains(&self.cfg.codec) {
                self.cfg.codec = Codec::H264;
            }
            let opts: Vec<(Codec, &str)> = supported.iter().map(|&c| (c, c.label())).collect();
            row(ui, tr!("Códec", "Codec", "Codec"), LABEL_W, |ui| {
                if opts.len() > 1 {
                    seg(ui, &mut self.cfg.codec, &opts);
                } else {
                    ui.add(egui::Label::new(RichText::new("H.264").color(text())).truncate());
                }
            });
            hint(
                ui,
                LABEL_W + COLUMN_GAP,
                match self.cfg.codec {
                    Codec::Av1 => tr!(
                        "AV1 pesa bastante menos para la misma imagen, pero necesita una placa con AV1 por hardware (RTX 40 o superior, RX 7000 o superior, Arc) y aparatos nuevos para reproducirlo.",
                        "AV1 is a lot lighter for the same picture, but needs a card with hardware AV1 (RTX 40 or newer, RX 7000 or newer, Arc) and newer devices to play it back.",
                        "AV1 pesa bem menos para a mesma imagem, mas precisa de uma placa com AV1 por hardware (RTX 40 ou superior, RX 7000 ou superior, Arc) e aparelhos novos para reproduzir."
                    ),
                    Codec::Hevc => tr!(
                        "HEVC pesa bastante menos que H.264 y casi toda placa moderna lo codifica. Para reproducirlo, Windows o el celular pueden pedir su extensión o app.",
                        "HEVC is a lot lighter than H.264 and almost every modern card encodes it. To play it back, Windows or the phone may need its extension or app.",
                        "HEVC pesa bem menos que H.264 e quase toda placa moderna o codifica. Para reproduzir, o Windows ou o celular podem pedir a extensão ou app."
                    ),
                    Codec::H264 => tr!(
                        "El códec de siempre: se reproduce en cualquier lado y la placa lo codifica sin esfuerzo.",
                        "The long-standing codec: plays everywhere and the card encodes it effortlessly.",
                        "O codec de sempre: reproduz em qualquer lugar e a placa o codifica sem esforço."
                    ),
                },
            );
            self.encoder_row(ui);
            divider(ui);
            row(ui, tr!("Qué se graba", "What's recorded", "O que é gravado"), LABEL_W, |ui| {
                let opts = [
                    (CaptureMode::Screen, tr!("Toda la pantalla", "Whole screen", "Tela inteira")),
                    (CaptureMode::GamesOnly, tr!("Solo juegos", "Games only", "Só jogos")),
                ];
                seg(ui, &mut self.cfg.capture_mode, &opts);
            });
            hint(
                ui,
                LABEL_W + COLUMN_GAP,
                if self.cfg.capture_mode == CaptureMode::GamesOnly {
                    tr!(
                        "Graba solo el juego en pantalla completa, en el monitor donde esté. Si lo minimizás o lo tapás con otra ventana, esa parte del clip queda en negro y no se ve tu escritorio.",
                        "Records only the fullscreen game, on whichever monitor it's on. If you minimize it or cover it with another window, that part of the clip goes black and your desktop isn't shown.",
                        "Grava só o jogo em tela cheia, no monitor onde ele estiver. Se você minimizá-lo ou cobri-lo com outra janela, essa parte do clipe fica preta e sua área de trabalho não aparece."
                    )
                } else {
                    tr!(
                        "Graba todo lo que se ve en el monitor del juego (sin juego, el de la ventana activa): juegos, escritorio y otras ventanas.",
                        "Records everything on the game's monitor (with no game, the active window's): games, desktop and other windows.",
                        "Grava tudo o que aparece no monitor do jogo (sem jogo, o da janela ativa): jogos, área de trabalho e outras janelas."
                    )
                },
            );
            divider(ui);
            row(ui, tr!("Monitor", "Monitor", "Monitor"), LABEL_W, |ui| self.monitor_picker(ui));
            hint(
                ui,
                LABEL_W + COLUMN_GAP,
                if self.cfg.monitor.is_empty() {
                    tr!(
                        "Automático graba el monitor donde esté el juego y, sin juego, el de la ventana que uses. Elegí uno para grabar siempre ese.",
                        "Automatic records the monitor your game is on, and with no game, the one with the window you're using. Pick one to always record that monitor.",
                        "O automático grava o monitor onde estiver o jogo e, sem jogo, o da janela em uso. Escolha um para gravar sempre esse."
                    )
                } else {
                    tr!(
                        "Graba siempre este monitor, aunque el juego esté en otro. Cambiarlo reinicia la grabación.",
                        "Always records this monitor, even if the game is on another one. Changing it restarts the recording.",
                        "Grava sempre este monitor, mesmo que o jogo esteja em outro. Mudá-lo reinicia a gravação."
                    )
                },
            );
            // Segunda pantalla: la "cámara" en otro monitor para editar encima (la principal sigue siendo la que
            // se publica). Apagada no consume nada; encendida graba a pocos cuadros para no competir con el juego.
            divider(ui);
            row(ui, tr!("Segunda pantalla", "Second screen", "Segunda tela"), LABEL_W, |ui| {
                toggle(ui, &mut self.cfg.secondary_enabled);
                ui.add_space(10.0);
                hint_label(
                    ui,
                    tr!(
                        "Apagada no consume recursos. Encendida graba otro monitor a pocos cuadros por segundo, para tener la escena y editarla después.",
                        "Off, it uses no extra resources. On, it records another monitor at a low frame rate, so you have the scene to edit later.",
                        "Desligada não consome recursos. Ligada grava outro monitor com poucos quadros por segundo, para ter a cena e editar depois."
                    ),
                );
            });
            if self.cfg.secondary_enabled {
                if self.monitors.len() >= 2 {
                    row(ui, tr!("Monitor de la segunda", "Second monitor", "Monitor da segunda"), LABEL_W, |ui| {
                        self.secondary_picker(ui);
                    });
                    row(ui, tr!("Cuadros por segunda", "Frames per second", "Quadros por segundo"), LABEL_W, |ui| {
                        seg(ui, &mut self.cfg.secondary_fps, &[(30, "30"), (60, "60")]);
                    });
                    hint(
                        ui,
                        LABEL_W + COLUMN_GAP,
                        tr!(
                            "Graba otro monitor distinto al de arriba (uno que no uses para jugar), a 30 o 60 cuadros. Cambiar esto reinicia la grabación.",
                            "Records a monitor other than the one above (one you don't play on), at 30 or 60 fps. Changing this restarts the recording.",
                            "Grava um monitor diferente do de cima (um em que você não joga), a 30 ou 60 quadros. Mudar isso reinicia a gravação."
                        ),
                    );
                } else {
                    hint(
                        ui,
                        LABEL_W + COLUMN_GAP,
                        tr!(
                            "Necesitás otro monitor conectado: con uno solo no hay segunda pantalla que grabar.",
                            "You need another monitor connected: with just one, there's no second screen to record.",
                            "Você precisa de outro monitor conectado: com apenas um, não há segunda tela para gravar."
                        ),
                    );
                }
            }
            // "Solo juegos" graba el juego, y en un juego el cursor no va: ahí no aplica.
            if self.cfg.capture_mode == CaptureMode::Screen {
                // Al principio de la columna de controles, como los interruptores de audio de esta página, con la
                // aclaración al lado.
                row(ui, tr!("Grabar el cursor", "Record the cursor", "Gravar o cursor"), LABEL_W, |ui| {
                    toggle(ui, &mut self.cfg.cursor);
                    ui.add_space(10.0);
                    hint_label(
                        ui,
                        tr!("Solo cuando no hay un juego en pantalla.", "Only when there's no game on screen.", "Só quando não há um jogo na tela."),
                    );
                });
            }
        });
    }

    /// Elegir qué monitor se graba: automático (el del juego) o uno fijo de la lista.
    fn monitor_picker(&mut self, ui: &mut egui::Ui) {
        let auto: String = tr!("Automático (monitor del juego)", "Automatic (game's monitor)", "Automático (monitor do jogo)").into();
        let off: String = tr!("Monitor desconectado (graba automáticamente)", "Disconnected monitor (records automatically)", "Monitor desconectado (grava automaticamente)").into();
        let current = if self.cfg.monitor.is_empty() {
            auto.clone()
        } else {
            self.monitors
                .iter()
                .find(|(n, _)| *n == self.cfg.monitor)
                .map(|(_, l)| l.clone())
                .unwrap_or_else(|| off.clone())
        };
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if button(ui, tr!("Actualizar", "Refresh", "Atualizar"), Kind::Secondary)
                .on_hover_text(tr!("Buscar monitores conectados", "Look for connected monitors", "Procurar monitores conectados"))
                .clicked()
            {
                self.monitors = screen::monitors().into_iter().map(|m| (m.name, m.label)).collect();
            }
            egui::ComboBox::from_id_salt("monitor")
                .width(220.0)
                .truncate()
                .selected_text(current.clone())
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.cfg.monitor, String::new(), auto);
                    for (name, label) in self.monitors.clone() {
                        ui.selectable_value(&mut self.cfg.monitor, name, label);
                    }
                })
                .response
                .on_hover_text(current);
        });
    }

    /// Elegir qué monitor graba la segunda pantalla: automático (otro distinto al principal) o uno fijo.
    /// La lista excluye el monitor principal: la segunda tiene que ser otro.
    fn secondary_picker(&mut self, ui: &mut egui::Ui) {
        let auto: String = tr!("Automático (otro monitor)", "Automatic (another monitor)", "Automático (outro monitor)").into();
        let off: String = tr!("Monitor desconectado (graba otro)", "Disconnected monitor (records another)", "Monitor desconectado (grava outro)").into();
        let current = if self.cfg.secondary_monitor.is_empty() {
            auto.clone()
        } else {
            self.monitors
                .iter()
                .find(|(n, _)| *n == self.cfg.secondary_monitor)
                .map(|(_, l)| l.clone())
                .unwrap_or_else(|| off.clone())
        };
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            egui::ComboBox::from_id_salt("monitor_secundaria")
                .width(220.0)
                .truncate()
                .selected_text(current.clone())
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.cfg.secondary_monitor, String::new(), auto);
                    for (name, label) in self.monitors.clone() {
                        if name != self.cfg.monitor {
                            ui.selectable_value(&mut self.cfg.secondary_monitor, name, label);
                        }
                    }
                })
                .response
                .on_hover_text(current);
        });
    }

    pub(super) fn global_keys_section(&mut self, ui: &mut egui::Ui) {
        card_panel(ui, |ui| {
            for a in GlobalAction::ALL {
                // Guardar clip siempre tiene tecla; los demás se pueden quitar.
                let optional = a != GlobalAction::SaveClip;
                if optional {
                    divider(ui);
                }
                row(ui, a.label(), LABEL_W, |ui| {
                    let (vk, mods) = self.cfg.hotkey(a);
                    let capturing = self.capturing == Some(a);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if optional && vk != 0 && !capturing && button(ui, tr!("Quitar", "Remove", "Remover"), Kind::Ghost).clicked() {
                            let (v, m) = self.cfg.hotkey_mut(a);
                            *v = 0;
                            *m = 0;
                        }
                        let text = if capturing {
                            tr!("Apretá una tecla…", "Press a key…", "Aperte uma tecla…").to_string()
                        } else if vk == 0 {
                            tr!("Sin asignar", "Not set", "Não definido").to_string()
                        } else {
                            hotkey_name(vk, mods)
                        };
                        let kind = if capturing { Kind::Selected } else { Kind::Secondary };
                        let w = ui.available_width();
                        if button_sized(ui, &text, kind, egui::vec2(w, 34.0)).clicked() {
                            self.start_capture(a);
                        }
                    });
                });
            }
            let note = if self.capturing.is_some() {
                capture_hint().to_string()
            } else if let Some(n) = &self.global_note {
                n.clone()
            } else {
                tr!(
                    "Los atajos del editor se cambian desde el editor, en «Ajustes del editor» (la tuerca).",
                    "Editor shortcuts are changed from the editor, in “Editor settings” (the gear).",
                    "Os atalhos do editor são alterados no próprio editor, em “Configurações do editor” (a engrenagem)."
                )
                .to_string()
            };
            ui.label(RichText::new(note).size(12.5).color(muted()));
        });
    }

    fn audio_section(&mut self, ui: &mut egui::Ui) {
        section(ui, tr!("Audio", "Audio", "Áudio"), |ui| {
            volume_row(ui, tr!("Juego", "Game", "Jogo"), &mut self.cfg.game_audio, &mut self.cfg.game_volume);
            hint(
                ui,
                LABEL_W + COLUMN_GAP,
                if self.cfg.game_audio {
                    tr!(
                        "Se detecta solo: el juego que tengas en pantalla completa. Mientras no haya uno, todo va a Escritorio.",
                        "Detected automatically: whatever game you have in fullscreen. While there isn't one, everything goes to Desktop.",
                        "Detectado sozinho: o jogo que estiver em tela cheia. Enquanto não houver um, tudo vai para Área de trabalho."
                    )
                } else {
                    tr!(
                        "Silenciado: el juego no se va a escuchar en los clips.",
                        "Muted: the game won't be heard in clips.",
                        "Silenciado: o jogo não vai ser ouvido nos clipes."
                    )
                },
            );
            divider(ui);
            volume_row(ui, tr!("Escritorio", "Desktop", "Área de trabalho"), &mut self.cfg.desktop_audio, &mut self.cfg.desktop_volume);
            hint(ui, LABEL_W + COLUMN_GAP, tr!("Todo lo demás: Discord, música, navegador.", "Everything else: Discord, music, browser.", "Todo o resto: Discord, música, navegador."));
            divider(ui);
            row(ui, tr!("Micrófono", "Microphone", "Microfone"), LABEL_W, |ui| {
                let tip = if self.cfg.mic_audio {
                    tr!("Apagar micrófono", "Turn off microphone", "Desligar microfone")
                } else {
                    tr!("Grabar tu voz", "Record your voice", "Gravar sua voz")
                };
                toggle(ui, &mut self.cfg.mic_audio).on_hover_text(tip);
                ui.add_space(8.0);
                ui.add_enabled_ui(self.cfg.mic_audio, |ui| {
                    crate::ui::widgets::glass_slider(ui, &mut self.cfg.mic_volume, 0..=200, " %");
                });
            });
            if self.cfg.mic_audio {
                row(ui, "", LABEL_W, |ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if button(ui, tr!("Actualizar", "Refresh", "Atualizar"), Kind::Secondary)
                            .on_hover_text(tr!("Buscar micrófonos conectados", "Look for connected microphones", "Procurar microfones conectados"))
                            .clicked()
                        {
                            self.mics = audio::capture_devices();
                        }
                        let default = tr!("Predeterminado de Windows", "Windows default", "Padrão do Windows");
                        let current = if self.cfg.mic_device.is_empty() {
                            default.to_string()
                        } else {
                            self.mics
                                .iter()
                                .find(|(id, _)| *id == self.cfg.mic_device)
                                .map(|(_, n)| n.clone())
                                .unwrap_or_else(|| tr!("Micrófono desconectado", "Microphone disconnected", "Microfone desconectado").into())
                        };
                        let w = ui.available_width();
                        // Más padding interno a la derecha (espacio hasta la flecha) para nombres largos.
                        ui.scope(|ui| {
                            ui.spacing_mut().icon_spacing = 16.0;
                            egui::ComboBox::from_id_salt("mic")
                                .width(w - 8.0)
                                .truncate()
                                .selected_text(current.clone())
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(&mut self.cfg.mic_device, String::new(), default);
                                    for (id, name) in self.mics.clone() {
                                        ui.selectable_value(&mut self.cfg.mic_device, id, name);
                                    }
                                })
                                .response
                                .on_hover_text(current);
                        });
                    });
                });
            }
            hint(
                ui,
                LABEL_W + COLUMN_GAP,
                if self.cfg.mic_audio {
                    tr!(
                        "Tu voz se mezcla en el clip. También lo podés prender o apagar desde el ícono de la bandeja.",
                        "Your voice is mixed into the clip. You can also turn it on or off from the tray icon.",
                        "Sua voz é mixada no clipe. Você também pode ligá-lo ou desligá-lo pelo ícone da bandeja."
                    )
                } else {
                    tr!("Apagado: tu voz no queda en los clips.", "Off: your voice isn't in clips.", "Desligado: sua voz não fica nos clipes.")
                },
            );

        });
    }

    pub(super) fn discord_section(&mut self, ui: &mut egui::Ui) {
        section(ui, "Discord", |ui| {
            row(
                ui,
                tr!("Enviar clips a Discord", "Send clips to Discord", "Enviar clipes ao Discord"),
                LABEL_W,
                |ui| {
                    toggle(ui, &mut self.cfg.discord_enabled);
                },
            );
            hint(
                ui,
                LABEL_W + COLUMN_GAP,
                tr!(
                    "Apagado por defecto. Nunca sube nada solo: solo cuando tocás «Enviar a Discord» en el editor.",
                    "Off by default. Never uploads on its own: only when you click “Send to Discord” in the editor.",
                    "Desligado por padrão. Nunca envia sozinho: apenas quando você clica em “Enviar ao Discord” no editor."
                ),
            );
            divider(ui);
            row(ui, "Webhook", LABEL_W, |ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if self.cfg.has_discord_webhook()
                        && button(ui, tr!("Quitar", "Remove", "Remover"), Kind::Ghost).clicked()
                    {
                        self.clear_discord_webhook();
                    }
                    let can_save = !self.discord_input.trim().is_empty();
                    let save_clicked = ui
                        .add_enabled_ui(can_save, |ui| {
                            button(ui, tr!("Guardar", "Save", "Salvar"), Kind::Secondary)
                        })
                        .inner
                        .clicked();
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.discord_input)
                            .password(true)
                            .desired_width(ui.available_width())
                            .margin(egui::vec2(10.0, 7.0))
                            .hint_text(if self.cfg.has_discord_webhook() {
                                tr!(
                                    "Pegá otro webhook para reemplazarlo…",
                                    "Paste another webhook to replace it…",
                                    "Cole outro webhook para substituí-lo…"
                                )
                            } else {
                                "https://discord.com/api/webhooks/..."
                            }),
                    );
                    if save_clicked || (can_save && resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) {
                        self.save_discord_input();
                    }
                });
            });
            if let Some(err) = &self.discord_error {
                ui.horizontal(|ui| {
                    ui.add_space(LABEL_W + COLUMN_GAP);
                    ui.add(egui::Label::new(RichText::new(err).size(12.5).color(danger())).wrap());
                });
            } else if let Some(masked) = &self.discord_masked {
                hint(
                    ui,
                    LABEL_W + COLUMN_GAP,
                    trf!(
                        "Guardado (cifrado con Windows DPAPI): {masked}",
                        "Saved (encrypted with Windows DPAPI): {masked}",
                        "Salvo (criptografado com Windows DPAPI): {masked}"
                    ),
                );
            } else {
                hint(
                    ui,
                    LABEL_W + COLUMN_GAP,
                    tr!(
                        "Pegá un webhook HTTPS oficial de Discord. Se guarda cifrado para tu usuario de Windows.",
                        "Paste an official Discord HTTPS webhook. It is stored encrypted for your Windows user.",
                        "Cole um webhook HTTPS oficial do Discord. Fica salvo criptografado para o seu usuário do Windows."
                    ),
                );
            }
            divider(ui);
            row(
                ui,
                tr!("Límite por archivo", "File size limit", "Limite por arquivo"),
                LABEL_W,
                |ui| {
                    let opts = [(20u32, "20 MB"), (50u32, "50 MB"), (100u32, "100 MB")];
                    dropdown(ui, &mut self.cfg.discord_limit_mb, &opts);
                },
            );
            hint(
                ui,
                LABEL_W + COLUMN_GAP,
                tr!(
                    "20 MB es el límite base de Discord (50 MB o 100 MB en servidores con Boost nivel 2 o 3).",
                    "20 MB is Discord's base limit (50 MB or 100 MB on Boost level 2 or 3 servers).",
                    "20 MB é o limite padrão do Discord (50 MB ou 100 MB em servidores com Boost nível 2 ou 3)."
                ),
            );
            divider(ui);
            row(
                ui,
                tr!("Prueba", "Test", "Teste"),
                LABEL_W,
                |ui| {
                    let can_test = self.cfg.has_discord_webhook() && !self.discord_testing;
                    let label = if self.discord_testing {
                        tr!("Probando…", "Testing…", "Testando…")
                    } else {
                        tr!("Probar webhook", "Test webhook", "Testar webhook")
                    };
                    let clicked = ui
                        .add_enabled_ui(can_test, |ui| button(ui, label, Kind::Secondary))
                        .inner
                        .clicked();
                    if clicked {
                        self.start_discord_test();
                    }
                    if let Some((ok, note)) = &self.discord_test_note {
                        ui.add_space(8.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(note)
                                    .size(12.5)
                                    .color(if *ok { text() } else { danger() }),
                            )
                            .wrap(),
                        );
                    }
                },
            );
        });
    }
}

/// Fila de audio: interruptor + volumen + porcentaje.
fn volume_row(ui: &mut egui::Ui, label: &str, on: &mut bool, vol: &mut u32) {
    row(ui, label, LABEL_W, |ui| {
        toggle(ui, on).on_hover_text(if *on { tr!("Silenciar", "Mute", "Silenciar") } else { tr!("Activar", "Unmute", "Ativar") });
        ui.add_space(8.0);
        ui.add_enabled_ui(*on, |ui| {
            crate::ui::widgets::glass_slider(ui, vol, 0..=100, " %");
        });
    });
}

fn ago(t: SystemTime) -> String {
    let s = SystemTime::now().duration_since(t).map(|d| d.as_secs()).unwrap_or(0);
    // La unidad en singular y plural.
    let hace = |n: u64, [one, many]: [&str; 2]| {
        let unit = if n == 1 { one } else { many };
        trf!("hace {n} {unit}", "{n} {unit} ago", "há {n} {unit}")
    };
    match s {
        0..=59 => tr!("hace un momento", "a moment ago", "agora há pouco").into(),
        60..=3599 => hace(s / 60, ["min", "min"]),
        3600..=86_399 => hace(s / 3600, ["h", "h"]),
        86_400..=172_799 => tr!("ayer", "yesterday", "ontem").into(),
        172_800..=604_799 => hace(s / 86_400, tr!(["día", "días"], ["day", "days"], ["dia", "dias"])),
        604_800..=2_591_999 => hace(s / 604_800, tr!(["semana", "semanas"], ["week", "weeks"], ["semana", "semanas"])),
        2_592_000..=31_535_999 => hace(s / 2_592_000, tr!(["mes", "meses"], ["month", "months"], ["mês", "meses"])),
        _ => hace(s / 31_536_000, tr!(["año", "años"], ["year", "years"], ["ano", "anos"])),
    }
}
