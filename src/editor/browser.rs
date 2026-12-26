//! Panel de la biblioteca: los videos de la carpeta de clips (y de sus carpetas) y los importados.
//! Un clic elige (con Ctrl se suma, con Shift se elige un tramo) y arrastrar desde un lugar sin tarjetas elige con
//! un recuadro; doble clic o el "+" de una tarjeta la suma a la línea de tiempo. Lo elegido se arrastra a una
//! carpeta, a «Volver» (vuelve a la de los clips) o a la línea de tiempo, se mueve a una carpeta con el clic
//! derecho o se manda a la Papelera de reciclaje (los importados solo salen de la lista: el archivo no se toca;
//! llevados a una carpeta, se copian ahí).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{mpsc, Arc};

use eframe::egui::{self, Align, Align2, Color32, CursorIcon, FontId, Layout, Pos2, Rect, RichText, Sense, Shape, Stroke, Vec2};

use crate::i18n::{tr, trf};
use crate::ui_kit::theme::*;
use crate::ui_kit::window::open_folder;
use super::library::{self, Asset, Folder};
use super::shortcuts::{self, Act};
use super::EditorApp;

/// Alto del título y los datos debajo de la miniatura de una tarjeta.
const CARD_TEXT_H: f32 = 42.0;
const GAP: f32 = 16.0;
const ROW_GAP: f32 = 10.0;
/// Radio del "+" de una tarjeta.
const ADD_R: f32 = 13.0;
/// Con el recuadro de selección a menos de esto del borde de arriba o de abajo, la lista se desplaza sola.
const EDGE: f32 = 40.0;
const AUTO_SCROLL: f32 = 700.0;
/// Ancho de la miniatura que sigue al mouse y dónde va: abajo a la derecha del mouse (como en el Explorador), así no
/// tapa el lugar donde se suelta.
const GHOST_W: f32 = 96.0;
const GHOST_AT: Vec2 = Vec2::new(14.0, 18.0);

/// Videos que se arrastran desde la biblioteca (viajan con el arrastre de egui hasta donde se sueltan).
pub(super) struct Dragged {
    /// En el orden de la lista.
    pub(super) paths: Vec<PathBuf>,
    /// La carpeta donde están (None = la de los clips).
    from: Option<PathBuf>,
    /// La miniatura que sigue al mouse: la portada de la tarjeta que se agarró y su tamaño.
    cover: Option<egui::TextureHandle>,
    size: Vec2,
}

impl Dragged {
    /// Lo que se está arrastrando desde la biblioteca, si hay (Esc lo cancela).
    pub(super) fn get(ctx: &egui::Context) -> Option<Arc<Dragged>> {
        egui::DragAndDrop::payload::<Dragged>(ctx)
    }
}

/// Dónde caería lo arrastrado: lo anota, mientras se dibuja, el lugar que está bajo el mouse y lo recibe.
#[derive(Clone, PartialEq)]
pub(super) enum Target {
    /// Una carpeta (None = la de los clips).
    Dir(Option<PathBuf>),
    NewFolder,
    Timeline,
}

/// Un importado que se está copiando a una carpeta: cuánto va (0 a 1, en los bits de un f32) y cómo terminó.
struct Copying {
    from: PathBuf,
    progress: Arc<AtomicU32>,
    done: mpsc::Receiver<std::io::Result<PathBuf>>,
}

/// Cómo se ve una tarjeta de video.
struct Look {
    selected: bool,
    /// Está en la línea de tiempo.
    used: bool,
    /// Se está arrastrando: queda atenuada.
    dragged: bool,
    /// Se está copiando a una carpeta: cuánto va.
    copying: Option<f32>,
}

#[derive(Default)]
pub(super) struct Browser {
    /// Carpeta que se ve (None = la de los clips, con sus carpetas y los importados).
    pub(super) dir: Option<PathBuf>,
    /// Las carpetas de adentro de la de los clips.
    pub(super) folders: Vec<Folder>,
    /// Lo elegido.
    pub(super) sel: HashSet<PathBuf>,
    /// Desde dónde elige Shift + clic (lugar en la lista de videos).
    anchor: Option<usize>,
    /// Recuadro de selección: dónde empezó (en el contenido de la lista) y lo que estaba elegido antes (con Ctrl).
    marquee: Option<(Pos2, HashSet<PathBuf>)>,
    scroll: f32,
    set_scroll: Option<f32>,
    /// Lo último que se tocó es la biblioteca: Supr borra lo elegido acá y no en la línea de tiempo.
    pub(super) focus: bool,
    dialog: Option<Dialog>,
    /// Dónde caería lo que se arrastra, en este cuadro.
    pub(super) target: Option<Target>,
    /// Desde cuándo está lo arrastrado sobre «Volver» (pasado T_DWELL se abre la biblioteca).
    dwell: Option<f64>,
    copies: Vec<Copying>,
}

enum Dialog {
    /// Eliminar videos: los de la carpeta de clips van a la Papelera; los importados solo salen de la lista.
    Delete(Vec<PathBuf>),
    /// Eliminar una carpeta con lo que tiene.
    DeleteFolder(PathBuf),
    /// Carpeta nueva (y mover ahí `files`) o cambiarle el nombre a `rename`.
    Name { name: String, files: Vec<PathBuf>, rename: Option<PathBuf>, error: Option<String> },
}

/// "1 video", "3 videos".
fn videos(n: usize) -> String {
    let c = fmt_count(n);
    match n {
        1 => tr!("1 video", "1 video", "1 vídeo").into(),
        _ => trf!("{c} videos", "{c} videos", "{c} vídeos"),
    }
}

/// Lo que entra en el renglón de abajo de una tarjeta: tamaño y de dónde viene.
fn asset_card(ui: &mut egui::Ui, rect: Rect, a: &Asset, info: Option<&library::Info>, look: Look) -> (egui::Response, bool) {
    let Look { selected, used, dragged, copying } = look;
    let (resp, pressed) = card_response(ui, rect, ui.id().with(("asset", &a.path)));
    let thumb = card_thumb(rect);
    let opacity = ui.opacity();
    if dragged {
        ui.multiply_opacity(0.4);
    }
    let p = ui.painter();
    let mut shapes = vec![Shape::rect_filled(thumb, 6.0, CONTROL)];
    match info.and_then(|i| i.cover.as_ref()) {
        Some(t) => shapes.push(Shape::image(t.id(), thumb, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE)),
        // Copiándose, encima va cuánto falta.
        None if copying.is_some() => {}
        None => {
            let msg = if info.and_then(|i| i.error.as_ref()).is_some() {
                tr!("No se puede leer", "Can't be read", "Não dá para ler")
            } else {
                tr!("Cargando…", "Loading…", "Carregando…")
            };
            shapes.push(ui.fonts(|f| Shape::text(f, thumb.center(), Align2::CENTER_CENTER, msg, FontId::proportional(12.0), MUTED)));
        }
    }
    if let Some(pr) = info.and_then(|i| i.probe.as_ref()) {
        let g = p.layout_no_wrap(super::panels::fmt_len(pr.duration), FontId::proportional(11.5), WHITE);
        let r = Rect::from_min_size(thumb.right_bottom() - g.size() - egui::vec2(14.0, 10.0), g.size() + egui::vec2(8.0, 4.0));
        shapes.push(Shape::rect_filled(r, 4.0, BADGE));
        shapes.push(Shape::galley(r.min + egui::vec2(4.0, 2.0), g, WHITE));
    }
    if used {
        let c = thumb.min + egui::vec2(15.0, 15.0);
        shapes.push(Shape::circle_filled(c, 9.0, WHITE));
        shapes.push(Shape::line(vec![c + egui::vec2(-4.0, 0.0), c + egui::vec2(-1.0, 3.5), c + egui::vec2(4.5, -3.5)], Stroke::new(2.0_f32, BLACK)));
    }
    // Mientras se arrastra algo, el mouse no está "encima" de las tarjetas: no se marcan.
    let hovered = ui.rect_contains_pointer(rect) && ui.ctx().dragged_id().is_none();
    if selected {
        shapes.push(Shape::rect_filled(thumb, 6.0, HOVER_DIM));
        shapes.push(Shape::rect_stroke(thumb, 6.0, Stroke::new(2.0_f32, WHITE)));
    } else if hovered {
        shapes.push(Shape::rect_stroke(thumb, 6.0, Stroke::new(1.0_f32, BORDER)));
    }
    // Copiándose a una carpeta: cuánto va, encima de la miniatura.
    if let Some(f) = copying {
        shapes.push(Shape::rect_filled(thumb, 6.0, SCRIM));
        let pct = (f * 100.0).floor();
        shapes.push(ui.fonts(|fo| Shape::text(fo, thumb.center() - egui::vec2(0.0, 8.0), Align2::CENTER_CENTER, trf!("Copiando… {pct}%", "Copying… {pct}%", "Copiando… {pct}%"), FontId::proportional(12.5), WHITE)));
        let bar = Rect::from_center_size(thumb.center() + egui::vec2(0.0, 12.0), egui::vec2(thumb.width() * 0.6, 4.0));
        shapes.push(Shape::rect_filled(bar, 2.0, CONTROL_HOVER));
        shapes.push(Shape::rect_filled(Rect::from_min_size(bar.min, egui::vec2(bar.width() * f.clamp(0.0, 1.0), bar.height())), 2.0, WHITE));
    }
    let title = one_line(p, a.title.clone(), FontId::proportional(13.0), rect.width() - 4.0);
    shapes.push(Shape::galley(Pos2::new(rect.left() + 2.0, thumb.bottom() + 6.0), title, TEXT));
    let sub = format!("{}{}", fmt_bytes(a.size as f64), if a.imported { tr!(" · importado", " · imported", " · importado") } else { "" });
    let sub = one_line(p, sub, FontId::proportional(11.5), rect.width() - 4.0);
    shapes.push(Shape::galley(Pos2::new(rect.left() + 2.0, thumb.bottom() + 25.0), sub, MUTED));
    paint_pressed(ui, rect.center(), pressed, PRESS_DEPTH, shapes);
    // "+": sumarla a la línea de tiempo, con el mouse encima o elegida.
    let mut add = false;
    if hovered || selected {
        let c = Pos2::new(thumb.right() - ADD_R - 6.0, thumb.top() + ADD_R + 6.0);
        let r = ui.interact(Rect::from_center_size(c, Vec2::splat(ADD_R * 2.0)), resp.id.with("add"), Sense::click());
        let fill = if r.hovered() { WHITE } else { WHITE.gamma_multiply(0.85) };
        let mut plus = vec![Shape::circle_filled(c, ADD_R, fill)];
        plus.extend(glyph(Glyph::Plus, c, 12.0, BLACK));
        paint_pressed(ui, c, press(ui, &r), PRESS_DEPTH_ICON, plus);
        add = r.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(add_label()).clicked();
    }
    ui.set_opacity(opacity);
    let title = &a.title;
    let resp = resp.on_hover_text(trf!(
        "{title}\nArrastralo a una carpeta o a la línea de tiempo; con doble clic va al final de la línea",
        "{title}\nDrag it to a folder or to the timeline; double-click to add it at the end of the timeline",
        "{title}\nArraste-o para uma pasta ou para a linha do tempo; com clique duplo vai para o fim da linha"
    ));
    (resp, add)
}

/// La miniatura de una tarjeta (arriba de su nombre y sus datos).
fn card_thumb(rect: Rect) -> Rect {
    Rect::from_min_size(rect.min, egui::vec2(rect.width(), rect.height() - CARD_TEXT_H))
}

/// Una tarjeta responde a clics en toda su superficie, pero se arrastra solo desde la miniatura: arrastrar desde su
/// nombre y sus datos (o desde un hueco) dibuja el recuadro de selección, como en los editores de video. También
/// devuelve cuánto está apretada: si desde el nombre se empieza a arrastrar, el recuadro no la deja apretada.
fn card_response(ui: &mut egui::Ui, rect: Rect, id: egui::Id) -> (egui::Response, f32) {
    let thumb = card_thumb(rect);
    let image = ui.interact(thumb, id, Sense::click_and_drag());
    let text = ui.interact(Rect::from_min_max(Pos2::new(rect.left(), thumb.bottom()), rect.max), id.with("text"), Sense::click());
    let boxing = text.is_pointer_button_down_on() && ui.input(|i| i.pointer.is_decidedly_dragging());
    let resp = image.union(text);
    // Las dos con el id de la miniatura: la misma animación.
    let pressed = if boxing { press(ui, &image) } else { press(ui, &resp) };
    (resp, pressed)
}

/// `drop`: lo que se arrastra caería en esta carpeta (se resalta, sin fundido).
fn folder_card(ui: &mut egui::Ui, rect: Rect, f: &Folder, drop: bool) -> egui::Response {
    // Arrastrar desde su ícono no hace nada (ni dibuja el recuadro); desde su nombre, el recuadro.
    let (resp, pressed) = card_response(ui, rect, ui.id().with(("folder", &f.path)));
    let thumb = card_thumb(rect);
    let p = ui.painter();
    let mut shapes = vec![Shape::rect_filled(thumb, 6.0, if drop { CONTROL_HOVER } else { CONTROL })];
    if drop {
        shapes.push(Shape::rect_stroke(thumb, 6.0, Stroke::new(2.0_f32, WHITE)));
    } else if ui.rect_contains_pointer(rect) && ui.ctx().dragged_id().is_none() {
        shapes.push(Shape::rect_stroke(thumb, 6.0, Stroke::new(1.0_f32, BORDER)));
    }
    shapes.extend(glyph(Glyph::Folder, thumb.center(), (thumb.height() * 0.32).clamp(18.0, 40.0), ICON));
    let title = one_line(p, f.name.clone(), FontId::proportional(13.0), rect.width() - 4.0);
    shapes.push(Shape::galley(Pos2::new(rect.left() + 2.0, thumb.bottom() + 6.0), title, TEXT));
    let sub = one_line(p, videos(f.count), FontId::proportional(11.5), rect.width() - 4.0);
    shapes.push(Shape::galley(Pos2::new(rect.left() + 2.0, thumb.bottom() + 25.0), sub, MUTED));
    paint_pressed(ui, rect.center(), pressed, PRESS_DEPTH, shapes);
    resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text({
        let name = &f.name;
        trf!("{name}\nClic para abrirla", "{name}\nClick to open it", "{name}\nClique para abri-la")
    })
}

/// Lo que se pidió desde la lista (se hace después de dibujarla).
enum Do {
    Add(Vec<PathBuf>),
    Open(Option<PathBuf>),
    Reveal(PathBuf),
    Copy(Vec<PathBuf>),
    Move(Vec<PathBuf>, PathBuf),
    Dialog(Dialog),
}

impl EditorApp {
    /// Vuelve a leer la carpeta que se ve (si ya no existe, la de los clips).
    pub(super) fn scan(&mut self) {
        self.imported.retain(|p| p.exists());
        if self.browser.dir.as_ref().is_some_and(|d| !d.is_dir()) {
            self.open_dir(None);
            return;
        }
        let (folders, assets) = library::scan(&self.cfg.output_dir, self.browser.dir.as_deref(), &self.imported);
        self.browser.folders = folders;
        self.assets = assets;
        let shown: HashSet<&Path> = self.assets.iter().map(|a| a.path.as_path()).collect();
        self.browser.sel.retain(|p| shown.contains(p.as_path()));
    }

    /// Muestra otra carpeta (None = la de los clips).
    pub(super) fn open_dir(&mut self, dir: Option<PathBuf>) {
        self.browser.dir = dir;
        self.browser.sel.clear();
        self.browser.anchor = None;
        self.browser.set_scroll = Some(0.0);
        self.scan();
    }

    /// Lo elegido, en el orden de la lista.
    fn selected_assets(&self) -> Vec<PathBuf> {
        self.assets.iter().filter(|a| self.browser.sel.contains(&a.path)).map(|a| a.path.clone()).collect()
    }

    fn is_used(&self, p: &Path) -> bool {
        self.tracks.iter().any(|t| t.clips.iter().any(|c| c.path == p))
    }

    pub(super) fn library_panel(&mut self, ui: &mut egui::Ui) {
        let panel = ui.max_rect();
        if ui.input(|i| i.pointer.any_pressed()) {
            self.browser.focus = ui.rect_contains_pointer(panel);
        }
        let mut todo: Vec<Do> = Vec::new();
        let dragged = Dragged::get(ui.ctx());
        ui.horizontal(|ui| {
            ui.set_height(32.0);
            // Lo de la derecha va primero, así el título (o el nombre de la carpeta) usa lo que queda y se corta con "…"
            // en vez de quedar debajo de los botones. Si el panel es angosto, «Importar» queda solo con el +.
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let key = shortcuts::short(&self.prefs.keys, Act::Import);
                let tip = trf!("Agregar videos de cualquier carpeta ({key})", "Add videos from any folder ({key})", "Adicionar vídeos de qualquer pasta ({key})");
                let import = tr!("Importar", "Import", "Importar");
                let title = tr!("Biblioteca", "Library", "Biblioteca");
                let title_w = ui.painter().layout_no_wrap(title.to_owned(), FontId::new(17.0, bold()), TEXT).size().x;
                let gaps = 2.0 * ui.spacing().item_spacing.x;
                let compact = ui.available_width() < button_width(ui, Some(Glyph::Plus), import) + ICON_BUTTON + gaps + title_w;
                let r = if compact {
                    icon_only_button(ui, Glyph::Plus, Kind::Secondary, &format!("{import}: {tip}"))
                } else {
                    icon_button(ui, Glyph::Plus, import, Kind::Secondary, Vec2::ZERO).on_hover_text(tip)
                };
                if r.clicked() {
                    self.import_dialog();
                }
                if self.browser.dir.is_none() {
                    let r = icon_only_button(ui, Glyph::NewFolder, Kind::Ghost, new_folder());
                    if r.clicked() {
                        todo.push(Do::Dialog(Dialog::Name { name: new_folder().into(), files: Vec::new(), rename: None, error: None }));
                    }
                    // Soltar ahí crea una carpeta con lo arrastrado (pide el nombre, como «Mover a» → «Carpeta nueva…»).
                    if dragged.is_some() && r.contains_pointer() {
                        ui.painter().rect_stroke(r.rect.expand(2.0), 8.0, Stroke::new(2.0_f32, WHITE));
                        self.browser.target = Some(Target::NewFolder);
                        if let Some(d) = r.dnd_release_payload::<Dragged>() {
                            todo.push(Do::Dialog(Dialog::Name { name: new_folder().into(), files: d.paths.clone(), rename: None, error: None }));
                        }
                    }
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| match self.browser.dir.clone() {
                    Some(dir) => {
                        let back = icon_only_button(ui, Glyph::Back, Kind::Ghost, tr!("Volver a la biblioteca", "Back to the library", "Voltar à biblioteca"));
                        if back.clicked() {
                            todo.push(Do::Open(None));
                        }
                        let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        let name = ui.add(egui::Label::new(RichText::new(name).family(bold()).size(17.0).color(TEXT)).truncate());
                        // «Volver» y el nombre reciben lo que se arrastra: vuelve a la carpeta de clips. Si se queda un
                        // momento, se abre la biblioteca para soltarlo en otra carpeta.
                        let zone = back.rect.union(name.rect).expand(4.0);
                        let r = ui.interact(zone, ui.id().with("lib_back_drop"), Sense::hover());
                        if dragged.is_some() && r.contains_pointer() {
                            ui.painter().rect_stroke(zone, 8.0, Stroke::new(2.0_f32, WHITE));
                            self.browser.target = Some(Target::Dir(None));
                            let now = ui.input(|i| i.time);
                            let left = T_DWELL as f64 - (now - *self.browser.dwell.get_or_insert(now));
                            if let Some(d) = r.dnd_release_payload::<Dragged>() {
                                todo.push(Do::Move(d.paths.clone(), self.cfg.output_dir.clone()));
                            } else if left <= 0.0 {
                                todo.push(Do::Open(None));
                            } else {
                                ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(left));
                            }
                        } else {
                            self.browser.dwell = None;
                        }
                    }
                    None => {
                        self.browser.dwell = None;
                        ui.add(egui::Label::new(RichText::new(title).family(bold()).size(17.0).color(TEXT)).truncate());
                    }
                });
            });
        });
        ui.add_space(10.0);

        // Abajo, lo elegido y qué hacer con eso.
        if !self.browser.sel.is_empty() {
            egui::TopBottomPanel::bottom("lib_sel")
                .frame(egui::Frame::none().inner_margin(egui::Margin { top: 8.0, ..Default::default() }))
                .show_separator_line(false)
                .show_inside(ui, |ui| {
                    ui.horizontal(|ui| {
                        let n = self.browser.sel.len();
                        let c = fmt_count(n);
                        let picked = match n {
                            1 => tr!("1 elegido", "1 selected", "1 escolhido").to_string(),
                            _ => trf!("{c} elegidos", "{c} selected", "{c} escolhidos"),
                        };
                        ui.label(RichText::new(picked).size(13.0).color(MUTED));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if icon_only_button(ui, Glyph::Trash, Kind::Ghost, tr!("Eliminar (Supr)", "Delete (Del)", "Excluir (Del)")).clicked() {
                                todo.push(Do::Dialog(Dialog::Delete(self.selected_assets())));
                            }
                            if icon_button(ui, Glyph::Plus, tr!("Agregar", "Add", "Adicionar"), Kind::Secondary, Vec2::ZERO).on_hover_text(add_label()).clicked() {
                                todo.push(Do::Add(self.selected_assets()));
                            }
                        });
                    });
                });
        }

        let nf = if self.browser.dir.is_none() { self.browser.folders.len() } else { 0 };
        if nf + self.assets.len() == 0 {
            ui.add_space(24.0);
            if self.browser.dir.is_some() {
                ui.label(RichText::new(tr!("Esta carpeta está vacía.", "This folder is empty.", "Esta pasta está vazia.")).color(TEXT));
                let hint = tr!(
                    "Para traer clips, arrastralos desde la biblioteca hasta esta carpeta o usá «Mover a» con el clic derecho.",
                    "To bring clips here, drag them from the library onto this folder or use “Move to” with a right-click.",
                    "Para trazer clipes, arraste-os da biblioteca até esta pasta ou use “Mover para” com o botão direito."
                );
                ui.label(RichText::new(hint).color(MUTED));
            } else {
                ui.label(RichText::new(tr!("No hay videos todavía.", "No videos yet.", "Ainda não há vídeos.")).color(TEXT));
                let hint = tr!(
                    "Guardá un clip mientras jugás, tocá Importar o arrastrá videos a la ventana.",
                    "Save a clip while you play, click Import or drag videos into the window.",
                    "Salve um clipe enquanto joga, clique em Importar ou arraste vídeos para a janela."
                );
                ui.label(RichText::new(hint).color(MUTED));
            }
        } else {
            self.library_grid(ui, &mut todo);
        }
        for d in todo {
            match d {
                Do::Add(paths) => {
                    for p in paths {
                        self.add_to_timeline(&p);
                    }
                }
                Do::Open(dir) => self.open_dir(dir),
                Do::Reveal(p) => {
                    let _ = std::process::Command::new("explorer").arg(format!("/select,{}", p.display())).spawn();
                }
                Do::Copy(paths) => {
                    let shown = paths.first().cloned().unwrap_or_default();
                    self.message = Some(super::export::copy_feedback(crate::clipboard::copy_files(&paths), shown));
                }
                Do::Move(paths, dir) => self.move_assets(paths, &dir),
                Do::Dialog(d) => self.browser.dialog = Some(d),
            }
        }
    }

    fn library_grid(&mut self, ui: &mut egui::Ui, todo: &mut Vec<Do>) {
        let nf = if self.browser.dir.is_none() { self.browser.folders.len() } else { 0 };
        let w = ((ui.available_width() - GAP) / 2.0).floor();
        let card = egui::vec2(w, (w * 9.0 / 16.0).round() + CARD_TEXT_H);
        let row_h = card.y + ROW_GAP;
        let n = nf + self.assets.len();
        let used: HashSet<&Path> = self.tracks.iter().flat_map(|t| t.clips.iter().map(|p| p.path.as_path())).collect();
        let mut sa = egui::ScrollArea::vertical().id_salt(("lib", &self.browser.dir)).auto_shrink([false, false]).drag_to_scroll(false);
        if let Some(y) = self.browser.set_scroll.take() {
            sa = sa.vertical_scroll_offset(y);
        }
        let dragged = Dragged::get(ui.ctx());
        let copying: Vec<(PathBuf, f32)> = self.browser.copies.iter().map(|c| (c.from.clone(), f32::from_bits(c.progress.load(Ordering::Relaxed)))).collect();
        // Fondo: arrastrar desde cualquier lugar sin tarjetas, también los márgenes del panel, elige con un recuadro; un
        // clic ahí no elige nada. Va antes que la lista, así las tarjetas quedan encima.
        let area = ui.available_rect_before_wrap();
        let bg = ui.interact(Rect::from_x_y_ranges(ui.clip_rect().x_range(), area.y_range()), ui.id().with("lib_bg"), Sense::click_and_drag());
        let b = &mut self.browser;
        let out = sa.show_viewport(ui, |ui, view| {
            ui.set_height(n.div_ceil(2) as f32 * row_h);
            let origin = ui.max_rect().min;
            let at = |k: usize| Rect::from_min_size(Pos2::new((k % 2) as f32 * (w + GAP), (k / 2) as f32 * row_h), card);
            let screen = view.translate(origin.to_vec2());
            // El mouse sobre la lista (no sobre lo que quedó tapado arriba o abajo).
            let pointer = ui.input(|i| i.pointer.interact_pos()).filter(|h| screen.contains(*h));
            let mut over_card = false;
            let first = (view.top() / row_h).floor().max(0.0) as usize * 2;
            let last = ((view.bottom() / row_h).ceil() as usize * 2).min(n);
            let visible: HashSet<&Path> = (first.max(nf)..last).map(|k| self.assets[k - nf].path.as_path()).collect();
            self.loader.prune_covers(&visible);
            for k in first.max(nf)..last {
                let a = &self.assets[k - nf];
                self.loader.want_cover(&a.path, (a.size, a.modified));
            }
            let info = self.loader.info.lock().unwrap();
            for k in first..last {
                let rect = at(k).translate(origin.to_vec2());
                over_card |= pointer.is_some_and(|h| rect.contains(h));
                if k < nf {
                    let f = &b.folders[k];
                    // Lo arrastrado cae en la carpeta (si no viene de ella).
                    let drop = dragged.as_ref().is_some_and(|d| d.from.as_ref() != Some(&f.path)) && pointer.is_some_and(|h| rect.contains(h));
                    let r = folder_card(ui, rect, f, drop);
                    if drop {
                        b.target = Some(Target::Dir(Some(f.path.clone())));
                        if let Some(d) = r.dnd_release_payload::<Dragged>() {
                            todo.push(Do::Move(d.paths.clone(), f.path.clone()));
                        }
                    }
                    if r.clicked() {
                        todo.push(Do::Open(Some(f.path.clone())));
                    }
                    r.context_menu(|ui| {
                        if ui.button(tr!("Abrir", "Open", "Abrir")).clicked() {
                            todo.push(Do::Open(Some(f.path.clone())));
                            ui.close_menu();
                        }
                        if ui.button(tr!("Cambiar el nombre…", "Rename…", "Renomear…")).clicked() {
                            todo.push(Do::Dialog(Dialog::Name { name: f.name.clone(), files: Vec::new(), rename: Some(f.path.clone()), error: None }));
                            ui.close_menu();
                        }
                        if ui.button(tr!("Abrir en el Explorador", "Open in File Explorer", "Abrir no Explorador")).clicked() {
                            open_folder(&f.path);
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui.button(RichText::new(tr!("Eliminar carpeta…", "Delete folder…", "Excluir pasta…")).color(DANGER)).clicked() {
                            todo.push(Do::Dialog(Dialog::DeleteFolder(f.path.clone())));
                            ui.close_menu();
                        }
                    });
                    continue;
                }
                let ai = k - nf;
                let a = &self.assets[ai];
                let look = Look {
                    selected: b.sel.contains(&a.path),
                    used: used.contains(a.path.as_path()),
                    dragged: dragged.as_ref().is_some_and(|d| d.paths.contains(&a.path)),
                    copying: copying.iter().find(|c| c.0 == a.path).map(|c| c.1),
                };
                let (r, add) = asset_card(ui, rect, a, info.get(&a.path), look);
                // Arrastrar una tarjeta lleva lo elegido; si no estaba elegida, pasa a ser lo único elegido.
                if r.drag_started() {
                    if !b.sel.contains(&a.path) {
                        b.sel = HashSet::from([a.path.clone()]);
                        b.anchor = Some(ai);
                    }
                    let thumb = card_thumb(rect).size();
                    r.dnd_set_drag_payload(Dragged {
                        paths: self.assets.iter().filter(|x| b.sel.contains(&x.path)).map(|x| x.path.clone()).collect(),
                        from: b.dir.clone(),
                        cover: info.get(&a.path).and_then(|i| i.cover.clone()),
                        size: thumb * (GHOST_W / thumb.x),
                    });
                }
                if add {
                    todo.push(Do::Add(if b.sel.contains(&a.path) { self.assets.iter().filter(|x| b.sel.contains(&x.path)).map(|x| x.path.clone()).collect() } else { vec![a.path.clone()] }));
                } else if r.double_clicked() {
                    todo.push(Do::Add(vec![a.path.clone()]));
                } else if r.clicked() {
                    let m = ui.input(|i| i.modifiers);
                    match b.anchor.filter(|_| m.shift) {
                        Some(from) => {
                            let (lo, hi) = (from.min(ai), from.max(ai));
                            if !m.command {
                                b.sel.clear();
                            }
                            b.sel.extend(self.assets[lo..=hi].iter().map(|x| x.path.clone()));
                        }
                        None if m.command => {
                            if !b.sel.remove(&a.path) {
                                b.sel.insert(a.path.clone());
                            }
                            b.anchor = Some(ai);
                        }
                        None => {
                            b.sel = HashSet::from([a.path.clone()]);
                            b.anchor = Some(ai);
                        }
                    }
                }
                if r.secondary_clicked() && !b.sel.contains(&a.path) {
                    b.sel = HashSet::from([a.path.clone()]);
                    b.anchor = Some(ai);
                }
                r.context_menu(|ui| {
                    let paths: Vec<PathBuf> = self.assets.iter().filter(|x| b.sel.contains(&x.path)).map(|x| x.path.clone()).collect();
                    let n = paths.len();
                    let imported = self.assets.iter().filter(|x| b.sel.contains(&x.path) && x.imported).count();
                    let label = if n == 1 {
                        add_label().to_string()
                    } else {
                        let v = videos(n);
                        trf!("Agregar {v} a la línea de tiempo", "Add {v} to the timeline", "Adicionar {v} à linha do tempo")
                    };
                    if ui.button(label).clicked() {
                        todo.push(Do::Add(paths.clone()));
                        ui.close_menu();
                    }
                    if n == 1 && ui.button(tr!("Mostrar en el Explorador", "Show in File Explorer", "Mostrar no Explorador")).clicked() {
                        todo.push(Do::Reveal(paths[0].clone()));
                        ui.close_menu();
                    }
                    let copy_label = if n == 1 {
                        tr!("Copiar archivo", "Copy file", "Copiar arquivo")
                    } else {
                        tr!("Copiar archivos", "Copy files", "Copiar arquivos")
                    };
                    if ui.button(copy_label).clicked() {
                        todo.push(Do::Copy(paths.clone()));
                        ui.close_menu();
                    }
                    if imported == 0 {
                        ui.menu_button(tr!("Mover a", "Move to", "Mover para"), |ui| {
                            if b.dir.is_some() && ui.button(tr!("Biblioteca", "Library", "Biblioteca")).clicked() {
                                todo.push(Do::Move(paths.clone(), self.cfg.output_dir.clone()));
                                ui.close_menu();
                            }
                            for f in b.folders.iter().filter(|f| Some(&f.path) != b.dir.as_ref()) {
                                if ui.button(&f.name).clicked() {
                                    todo.push(Do::Move(paths.clone(), f.path.clone()));
                                    ui.close_menu();
                                }
                            }
                            ui.separator();
                            if ui.button(format!("{}…", new_folder())).clicked() {
                                todo.push(Do::Dialog(Dialog::Name { name: new_folder().into(), files: paths.clone(), rename: None, error: None }));
                                ui.close_menu();
                            }
                        });
                    }
                    ui.separator();
                    let del = if imported == n {
                        tr!("Quitar de la biblioteca", "Remove from library", "Remover da biblioteca")
                    } else {
                        tr!("Eliminar…", "Delete…", "Excluir…")
                    };
                    if ui.button(RichText::new(del).color(DANGER)).clicked() {
                        todo.push(Do::Dialog(Dialog::Delete(paths.clone())));
                        ui.close_menu();
                    }
                });
            }
            drop(info);

            // Cerca del borde de arriba o de abajo, la lista se desplaza sola: más rápido cuanto más cerca.
            let edge = |y: f32| ((y - (screen.bottom() - EDGE)).max(0.0) - (screen.top() + EDGE - y).max(0.0)) / EDGE;
            let mut push = 0.0;
            // Videos de una carpeta llevados a la biblioteca (que se abrió al dejarlos sobre «Volver»): soltarlos entre
            // las tarjetas también los trae acá.
            if let (Some(d), Some(h)) = (&dragged, pointer) {
                push = edge(h.y);
                if !over_card && d.from != b.dir {
                    b.target = Some(Target::Dir(b.dir.clone()));
                    if let Some(d) = bg.dnd_release_payload::<Dragged>() {
                        todo.push(Do::Move(d.paths.clone(), b.dir.clone().unwrap_or_else(|| self.cfg.output_dir.clone())));
                    }
                }
            }
            // Recuadro de selección.
            if bg.drag_started() {
                let start = ui.input(|i| i.pointer.press_origin()).unwrap_or_default() - origin.to_vec2();
                let keep = if ui.input(|i| i.modifiers.command) { b.sel.clone() } else { HashSet::new() };
                b.marquee = Some((start, keep));
            }
            if let (Some((start, keep)), Some(h), true) = (&b.marquee, ui.input(|i| i.pointer.interact_pos()), bg.dragged()) {
                let r = Rect::from_two_pos(*start, h - origin.to_vec2());
                b.sel = keep.clone();
                b.sel.extend((nf..n).filter(|&k| at(k).intersects(r)).map(|k| self.assets[k - nf].path.clone()));
                marquee(ui.painter(), r.translate(origin.to_vec2()));
                // Con el recuadro, también con el mouse afuera.
                push = edge(h.y);
            }
            if push != 0.0 {
                let dt = ui.input(|i| i.stable_dt).min(0.05);
                b.set_scroll = Some((b.scroll + push.clamp(-1.0, 1.0) * AUTO_SCROLL * dt).max(0.0));
                ui.ctx().request_repaint();
            }
            if bg.drag_stopped() {
                b.marquee = None;
            }
            if bg.clicked() {
                b.sel.clear();
                b.anchor = None;
            }
        });
        self.browser.scroll = out.state.offset.y;
    }

    /// Después de dibujar todo: la miniatura de lo que se arrastra desde la biblioteca sigue al mouse 1 a 1 (sobre la
    /// línea de tiempo la reemplazan las piezas, que dibuja ella), con la cantidad si son varios y adónde iría. Donde
    /// no se puede soltar, el cursor lo dice.
    pub(super) fn library_drag(&mut self, ctx: &egui::Context) {
        let target = self.browser.target.take();
        let (Some(d), Some(h)) = (Dragged::get(ctx), ctx.input(|i| i.pointer.interact_pos())) else { return };
        ctx.data_mut(|m| m.insert_temp(egui::Id::new(DRAG_CURSOR), if target.is_some() { CursorIcon::Grabbing } else { CursorIcon::NoDrop }));
        if target == Some(Target::Timeline) {
            return;
        }
        let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("lib_drag")));
        let r = Rect::from_min_size(h + GHOST_AT, d.size);
        let n = d.paths.len();
        // Varios: otras tarjetas asoman detrás.
        for k in (1..n.min(3)).rev() {
            let behind = r.translate(egui::vec2(4.0, -4.0) * k as f32);
            p.rect_filled(behind, 6.0, CONTROL_HOVER);
            p.rect_stroke(behind, 6.0, Stroke::new(1.0_f32, BORDER));
        }
        p.rect_filled(r, 6.0, CONTROL);
        if let Some(t) = &d.cover {
            p.image(t.id(), r, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE.gamma_multiply(0.85));
        }
        p.rect_stroke(r, 6.0, Stroke::new(1.0_f32, WHITE.gamma_multiply(0.6)));
        if n > 1 {
            let g = p.layout_no_wrap(fmt_count(n), FontId::new(12.0, bold()), BLACK);
            let c = r.right_top() + egui::vec2(-2.0, 2.0);
            p.circle_filled(c, (g.size().x / 2.0 + 6.0).max(11.0), WHITE);
            p.galley(c - g.size() / 2.0, g, BLACK);
        }
        // Adónde va: «Mover a «Clips»»; los importados se copian.
        let copy = d.paths.iter().all(|x| self.imported.contains(x));
        let label = match &target {
            Some(Target::Dir(Some(dir))) => {
                let name = dir.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                if copy {
                    trf!("Copiar a «{name}»", "Copy to “{name}”", "Copiar para “{name}”")
                } else {
                    trf!("Mover a «{name}»", "Move to “{name}”", "Mover para “{name}”")
                }
            }
            Some(Target::Dir(None)) => tr!("Mover a la biblioteca", "Move to the library", "Mover para a biblioteca").into(),
            Some(Target::NewFolder) if copy => tr!("Copiar a una carpeta nueva", "Copy to a new folder", "Copiar para uma pasta nova").into(),
            Some(Target::NewFolder) => tr!("Mover a una carpeta nueva", "Move to a new folder", "Mover para uma pasta nova").into(),
            _ => return,
        };
        let g = one_line(&p, label, FontId::proportional(12.5), 260.0);
        let badge = Rect::from_min_size(Pos2::new(r.left(), r.bottom() + 6.0), g.size() + egui::vec2(12.0, 6.0));
        p.rect_filled(badge, 4.0, BADGE);
        p.galley(badge.min + egui::vec2(6.0, 3.0), g, WHITE);
    }

    /// Hay un diálogo de la biblioteca abierto (los atajos esperan).
    pub(super) fn library_dialog_open(&self) -> bool {
        self.browser.dialog.is_some()
    }

    /// Elegir todo con lo último tocado en la biblioteca: todos los videos de la carpeta que se ve.
    pub(super) fn select_all_library(&mut self) {
        self.browser.sel = self.assets.iter().map(|a| a.path.clone()).collect();
        self.browser.anchor = None;
    }

    /// Supr con la biblioteca elegida: pedir confirmación para borrar lo elegido.
    pub(super) fn delete_library_selection(&mut self) -> bool {
        if !self.browser.focus || self.browser.sel.is_empty() {
            return false;
        }
        self.browser.dialog = Some(Dialog::Delete(self.selected_assets()));
        true
    }

    /// No se mueve ni se borra lo que está en la línea de tiempo mientras se exporta (se está leyendo).
    fn busy_with(&mut self, paths: &[PathBuf]) -> bool {
        let busy = self.job.is_some() && paths.iter().any(|p| self.is_used(p));
        if busy {
            let msg = tr!(
                "Esperá a que termine la exportación: ese clip se está usando.",
                "Wait for the export to finish: that clip is in use.",
                "Espere a exportação terminar: esse clipe está em uso."
            );
            self.message = Some((false, msg.into(), None));
        }
        busy
    }

    /// `paths` y, además, las cámaras `.cam` que los acompañan: se mueven o sueltan junto con ellos (la
    /// exportación también las lee).
    fn with_cams(&self, paths: &[PathBuf]) -> Vec<PathBuf> {
        let mut all = paths.to_vec();
        for p in paths {
            let cam = library::cam_pair(p);
            if !library::is_cam(p) && cam.exists() && !all.contains(&cam) {
                all.push(cam);
            }
        }
        all
    }

    /// Mueve los videos a la carpeta `dir`. Los importados se copian (en segundo plano): el original no se toca.
    fn move_assets(&mut self, paths: Vec<PathBuf>, dir: &Path) {
        let (imported, own): (Vec<PathBuf>, Vec<PathBuf>) = paths.into_iter().partition(|p| self.imported.contains(p));
        let all = self.with_cams(&own);
        if self.busy_with(&all) {
            return;
        }
        for p in imported {
            self.copy_imported(p, dir);
        }
        self.release_files(&all);
        let mut failed = Vec::new();
        for p in &own {
            match library::move_into(p, dir) {
                Ok((to, cam_to)) => {
                    self.moved_file(p, &to);
                    // Si la cámara no quedó con el nombre que le corresponde (raro: estaba ocupado y el
                    // principal ya no pudo evitarlo), avisarle a la línea de tiempo dónde quedó.
                    if let Some(cam_at) = cam_to {
                        let cp = library::cam_pair(&to);
                        if cp != cam_at {
                            self.moved_file(&cp, &cam_at);
                        }
                    }
                }
                Err(e) => {
                    crate::log::log(&format!("biblioteca: no se pudo mover {}: {e}", p.display()));
                    failed.push(library::pretty_name(p));
                }
            }
        }
        self.browser.sel.clear();
        self.scan();
        not_moved(&mut self.message, &failed);
    }

    /// Copia un importado a la carpeta `dir` en un hilo; su tarjeta muestra cuánto va. Al terminar sale de la lista de
    /// importados (`poll_copies`).
    fn copy_imported(&mut self, p: PathBuf, dir: &Path) {
        if self.browser.copies.iter().any(|c| c.from == p) {
            return;
        }
        let (tx, done) = mpsc::channel();
        let progress = Arc::new(AtomicU32::new(0));
        let (from, dir, pr, ctx) = (p.clone(), dir.to_path_buf(), progress.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let mut shown = 0.0;
            let r = library::copy_into(&from, &dir, |f| {
                pr.store(f.to_bits(), Ordering::Relaxed);
                // Se redibuja cuando el número que se ve cambia, no con cada bloque copiado.
                if f - shown >= 0.01 {
                    shown = f;
                    ctx.request_repaint();
                }
            });
            let _ = tx.send(r);
            ctx.request_repaint();
        });
        self.browser.copies.push(Copying { from: p, progress, done });
    }

    /// Las copias de importados que terminaron: salen de la lista de importados (o se avisa que no se pudo).
    pub(super) fn poll_copies(&mut self) {
        let mut copied = Vec::new();
        let mut failed = Vec::new();
        self.browser.copies.retain(|c| match c.done.try_recv() {
            Err(mpsc::TryRecvError::Empty) => true,
            Ok(Ok(_)) => {
                copied.push(c.from.clone());
                false
            }
            Ok(Err(e)) => {
                crate::log::log(&format!("biblioteca: no se pudo copiar {}: {e}", c.from.display()));
                failed.push(library::pretty_name(&c.from));
                false
            }
            Err(mpsc::TryRecvError::Disconnected) => false,
        });
        if copied.is_empty() && failed.is_empty() {
            return;
        }
        self.imported.retain(|p| !copied.contains(p));
        library::save_imported(&self.imported);
        self.scan();
        not_moved(&mut self.message, &failed);
    }

    fn delete_assets(&mut self, paths: Vec<PathBuf>) {
        let (imported, own): (Vec<PathBuf>, Vec<PathBuf>) = paths.into_iter().partition(|p| self.imported.contains(p));
        if self.busy_with(&own) {
            return;
        }
        self.imported.retain(|p| !imported.contains(p));
        library::save_imported(&self.imported);
        self.release_files(&own);
        let mut gone = Vec::new();
        let mut failed = Vec::new();
        // La cámara acompaña al principal: si va a la Papelera, va con él.
        let own: Vec<PathBuf> = {
            let cams: Vec<PathBuf> = own.iter().filter(|p| library::is_cam(p)).map(|p| library::cam_pair(p)).collect();
            own.into_iter().flat_map(|p| {
                let cam = library::cam_pair(&p);
                if p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("mp4")) && cam.exists() && !cams.contains(&cam) {
                    vec![p, cam]
                } else {
                    vec![p]
                }
            }).collect()
        };
        for p in own {
            match library::recycle(&p) {
                Ok(()) => gone.push(p),
                Err(e) => {
                    crate::log::log(&format!("biblioteca: no se pudo eliminar {}: {e}", p.display()));
                    failed.push(library::pretty_name(&p));
                }
            }
        }
        self.forget_files(&gone);
        self.browser.sel.clear();
        self.scan();
        if !failed.is_empty() {
            let files = failed.join(", ");
            self.message = Some((false, trf!("No se pudo eliminar: {files}", "Couldn't delete: {files}", "Não foi possível excluir: {files}"), None));
        }
    }

    fn delete_folder(&mut self, dir: &Path) {
        let inside: Vec<PathBuf> = library::scan(dir, None, &[]).1.into_iter().map(|a| a.path).collect();
        // Las cámaras .cam.mp4 de adentro también se van con la carpeta (no salen en el listado): sus
        // piezas de la línea de tiempo se sacan con ellas.
        let inside = self.with_cams(&inside);
        if self.busy_with(&inside) {
            return;
        }
        self.release_files(&inside);
        match library::recycle(dir) {
            Ok(()) => {
                self.forget_files(&inside);
                if self.browser.dir.as_deref() == Some(dir) {
                    self.open_dir(None);
                }
                self.scan();
            }
            Err(e) => {
                crate::log::log(&format!("biblioteca: no se pudo eliminar {}: {e}", dir.display()));
                let msg = tr!(
                    "No se pudo eliminar la carpeta: algo de adentro está abierto en otro programa.",
                    "Couldn't delete the folder: something inside is open in another program.",
                    "Não foi possível excluir a pasta: algo dentro dela está aberto em outro programa."
                );
                self.message = Some((false, msg.into(), None));
            }
        }
    }

    /// Crea la carpeta (y mueve ahí `files`) o le cambia el nombre a `rename`. Devuelve el error para mostrar.
    fn name_folder(&mut self, name: &str, files: Vec<PathBuf>, rename: Option<PathBuf>) -> Result<(), String> {
        let name = name.trim();
        if !library::folder_name_ok(name) {
            return Err(tr!(
                "Ese nombre no sirve: no puede llevar < > : \" / \\ | ? * ni terminar en punto.",
                "That name won't work: it can't contain < > : \" / \\ | ? * or end with a period.",
                "Esse nome não serve: não pode ter < > : \" / \\ | ? * nem terminar com ponto."
            )
            .into());
        }
        let to = self.cfg.output_dir.join(name);
        if rename.as_deref() == Some(to.as_path()) {
            return Ok(());
        }
        if to.exists() {
            return Err(tr!("Ya hay una carpeta con ese nombre.", "There's already a folder with that name.", "Já existe uma pasta com esse nome.").into());
        }
        match rename {
            Some(from) => {
                let inside: Vec<PathBuf> = library::scan(&from, None, &[]).1.into_iter().map(|a| a.path).collect();
                let all = self.with_cams(&inside);
                if self.busy_with(&all) {
                    return Ok(());
                }
                self.release_files(&all);
                let moved = library::rename_folder(&from, &to).map_err(|_| {
                    tr!(
                        "No se pudo cambiar el nombre: algo de adentro está abierto en otro programa.",
                        "Couldn't rename: something inside is open in another program.",
                        "Não foi possível renomear: algo dentro está aberto em outro programa."
                    )
                    .to_string()
                })?;
                for (a, b) in moved {
                    self.moved_file(&a, &b);
                }
                if self.browser.dir.as_deref() == Some(from.as_path()) {
                    self.open_dir(Some(to));
                }
            }
            None => {
                std::fs::create_dir(&to).map_err(|e| trf!("No se pudo crear la carpeta: {e}", "Couldn't create the folder: {e}", "Não foi possível criar a pasta: {e}"))?;
                if !files.is_empty() {
                    self.move_assets(files, &to);
                }
            }
        }
        self.scan();
        Ok(())
    }

    /// Los diálogos de la biblioteca: confirmar antes de borrar y elegir el nombre de una carpeta.
    pub(super) fn library_dialogs(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.browser.dialog.take() else { return };
        // 0 = sigue abierto, 1 = cancelar, 2 = hacerlo.
        let mut action = 0;
        let closed = match &mut d {
            Dialog::Delete(paths) => {
                let n = paths.len();
                let imported = paths.iter().filter(|p| self.imported.contains(p)).count();
                let own = n - imported;
                let used = paths.iter().filter(|p| self.is_used(p)).count();
                let v = videos(n);
                let title = match (own, n) {
                    (0, 1) => tr!("¿Quitar este video de la biblioteca?", "Remove this video from the library?", "Remover este vídeo da biblioteca?").to_string(),
                    (0, _) => trf!("¿Quitar {v} de la biblioteca?", "Remove {v} from the library?", "Remover {v} da biblioteca?"),
                    (_, 1) => tr!("¿Eliminar este clip?", "Delete this clip?", "Excluir este clipe?").to_string(),
                    _ => trf!("¿Eliminar {v}?", "Delete {v}?", "Excluir {v}?"),
                };
                let mut lines = Vec::new();
                let c = fmt_count(own);
                match (own, own == n) {
                    (0, _) => {}
                    (1, true) => lines.push(tr!(
                        "Se manda a la Papelera de reciclaje: si te arrepentís, lo recuperás desde ahí.",
                        "It goes to the Recycle Bin: if you change your mind, you can restore it from there.",
                        "Vai para a Lixeira: se você se arrepender, pode recuperá-lo de lá."
                    )
                    .to_string()),
                    (1, false) => lines.push(tr!(
                        "1 se manda a la Papelera de reciclaje: si te arrepentís, lo recuperás desde ahí.",
                        "1 goes to the Recycle Bin: if you change your mind, you can restore it from there.",
                        "1 vai para a Lixeira: se você se arrepender, pode recuperá-lo de lá."
                    )
                    .to_string()),
                    (_, true) => lines.push(tr!(
                        "Se mandan a la Papelera de reciclaje: si te arrepentís, los recuperás desde ahí.",
                        "They go to the Recycle Bin: if you change your mind, you can restore them from there.",
                        "Vão para a Lixeira: se você se arrepender, pode recuperá-los de lá."
                    )
                    .to_string()),
                    (_, false) => lines.push(trf!(
                        "{c} se mandan a la Papelera de reciclaje: si te arrepentís, los recuperás desde ahí.",
                        "{c} go to the Recycle Bin: if you change your mind, you can restore them from there.",
                        "{c} vão para a Lixeira: se você se arrepender, pode recuperá-los de lá."
                    )),
                }
                if imported > 0 {
                    let c = fmt_count(imported);
                    lines.push(match imported {
                        1 => tr!(
                            "El importado solo sale de la lista: el archivo queda donde está.",
                            "The imported one only leaves the list: the file stays where it is.",
                            "O importado só sai da lista: o arquivo fica onde está."
                        )
                        .to_string(),
                        _ => trf!(
                            "Los {c} importados solo salen de la lista: los archivos quedan donde están.",
                            "The {c} imported ones only leave the list: the files stay where they are.",
                            "Os {c} importados só saem da lista: os arquivos ficam onde estão."
                        ),
                    });
                }
                if used > 0 && own > 0 {
                    lines.push(in_timeline(used, true));
                }
                let ok = if own == 0 { tr!("Quitar", "Remove", "Remover") } else { tr!("Eliminar", "Delete", "Excluir") };
                confirm(ctx, &title, &lines, ok, &mut action)
            }
            Dialog::DeleteFolder(dir) => {
                let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let inside = library::scan(dir, None, &[]).1;
                let used = inside.iter().filter(|a| self.is_used(&a.path)).count();
                let mut lines = vec![if inside.is_empty() {
                    tr!("Se manda a la Papelera de reciclaje.", "It goes to the Recycle Bin.", "Vai para a Lixeira.").to_string()
                } else {
                    let v = videos(inside.len());
                    trf!(
                        "Se manda a la Papelera de reciclaje con {v} adentro: si te arrepentís, la recuperás desde ahí.",
                        "It goes to the Recycle Bin with {v} inside: if you change your mind, you can restore it from there.",
                        "Vai para a Lixeira com {v} dentro: se você se arrepender, pode recuperá-la de lá."
                    )
                }];
                if used > 0 {
                    lines.push(in_timeline(used, false));
                }
                let title = trf!("¿Eliminar la carpeta «{name}»?", "Delete the folder “{name}”?", "Excluir a pasta “{name}”?");
                confirm(ctx, &title, &lines, tr!("Eliminar", "Delete", "Excluir"), &mut action)
            }
            Dialog::Name { name, rename, error, .. } => {
                let title = if rename.is_some() { tr!("Cambiar el nombre", "Rename", "Renomear") } else { new_folder() };
                let ok = if rename.is_some() { tr!("Guardar", "Save", "Salvar") } else { tr!("Crear", "Create", "Criar") };
                let sub = tr!("Se crea dentro de la carpeta de clips.", "It's created inside the clips folder.", "É criada dentro da pasta de clipes.");
                modal(ctx, "lib_name", title, sub, 460.0, |ui| {
                    modal_body(ui, |ui| {
                        let r = ui.add(egui::TextEdit::singleline(name).desired_width(f32::INFINITY).margin(egui::vec2(10.0, 7.0)).font(FontId::proportional(14.0)));
                        if !r.has_focus() && !r.lost_focus() {
                            r.request_focus();
                        }
                        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            action = 2;
                        }
                        if let Some(e) = error {
                            ui.label(RichText::new(e.as_str()).size(12.5).color(DANGER));
                        }
                    });
                    modal_footer(ui, |ui| {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if button_sized(ui, ok, Kind::Primary, egui::vec2(120.0, 38.0)).clicked() {
                                action = 2;
                            }
                            if button_sized(ui, tr!("Cancelar", "Cancel", "Cancelar"), Kind::Secondary, egui::vec2(120.0, 38.0)).clicked() {
                                action = 1;
                            }
                        });
                    });
                })
            }
        };
        if closed && action == 0 {
            action = 1;
        }
        match (action, d) {
            (2, Dialog::Delete(paths)) => self.delete_assets(paths),
            (2, Dialog::DeleteFolder(dir)) => self.delete_folder(&dir),
            (2, Dialog::Name { name, files, rename, .. }) => {
                if let Err(e) = self.name_folder(&name, files.clone(), rename.clone()) {
                    self.browser.dialog = Some(Dialog::Name { name, files, rename, error: Some(e) });
                } else {
                    // Renombrar un video arrastra a su cámara (y sus cachés) si están al lado.
                    if let Some(from) = rename {
                        let to = self.cfg.output_dir.join(name.trim());
                        library::rename_cam_pair(&from, &to);
                    }
                }
            }
            (0, d) => self.browser.dialog = Some(d),
            _ => {}
        }
    }
}

/// Dónde `library_drag` deja el cursor de este cuadro.
const DRAG_CURSOR: &str = "lib_drag_cursor";

/// egui muestra la mano cerrada mientras se arrastra algo, al final de cada cuadro y encima de lo que se haya
/// pedido: esto va después y pone el cursor de `library_drag` (el de "no se puede soltar" donde no sirve).
pub(super) fn drag_cursor_hook(ctx: &egui::Context) {
    ctx.on_end_pass(
        DRAG_CURSOR,
        Arc::new(|ctx| {
            let id = egui::Id::new(DRAG_CURSOR);
            if let Some(c) = ctx.data_mut(|m| m.remove_temp::<CursorIcon>(id)) {
                ctx.set_cursor_icon(c);
            }
        }),
    );
}

fn add_label() -> &'static str {
    tr!("Agregar a la línea de tiempo", "Add to the timeline", "Adicionar à linha do tempo")
}

fn new_folder() -> &'static str {
    tr!("Carpeta nueva", "New folder", "Nova pasta")
}

/// "No se pudo mover: …" con los videos que fallaron, si alguno falló.
fn not_moved(message: &mut Option<(bool, String, Option<PathBuf>)>, failed: &[String]) {
    if !failed.is_empty() {
        let files = failed.join(", ");
        *message = Some((false, trf!("No se pudo mover: {files}", "Couldn't move: {files}", "Não foi possível mover: {files}"), None));
    }
}

/// "Está en la línea de tiempo…" para `used` videos que se van a quitar de ahí (`these`: de los elegidos;
/// si no, de los de una carpeta).
fn in_timeline(used: usize, these: bool) -> String {
    let c = fmt_count(used);
    match (used, these) {
        (1, true) => tr!(
            "Está en la línea de tiempo: se va a quitar de ahí.",
            "It's on the timeline: it'll be removed from there.",
            "Está na linha do tempo: vai ser removido de lá."
        )
        .to_string(),
        (1, false) => tr!(
            "Uno está en la línea de tiempo: se va a quitar de ahí.",
            "One is on the timeline: it'll be removed from there.",
            "Um está na linha do tempo: vai ser removido de lá."
        )
        .to_string(),
        _ => trf!(
            "{c} están en la línea de tiempo: se van a quitar de ahí.",
            "{c} are on the timeline: they'll be removed from there.",
            "{c} estão na linha do tempo: vão ser removidos de lá."
        ),
    }
}

/// Diálogo para confirmar algo que borra: texto, Cancelar y el botón rojo. Devuelve si se cerró con la X o Esc.
fn confirm(ctx: &egui::Context, title: &str, lines: &[String], ok: &str, action: &mut i32) -> bool {
    modal(ctx, "lib_confirm", title, "", 500.0, |ui| {
        modal_body(ui, |ui| {
            for l in lines {
                ui.add(egui::Label::new(RichText::new(l).color(MUTED)).wrap());
            }
        });
        modal_footer(ui, |ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if button_sized(ui, ok, Kind::Danger, egui::vec2(120.0, 38.0)).clicked() {
                    *action = 2;
                }
                if button_sized(ui, tr!("Cancelar", "Cancel", "Cancelar"), Kind::Secondary, egui::vec2(120.0, 38.0)).clicked() {
                    *action = 1;
                }
            });
        });
    })
}
