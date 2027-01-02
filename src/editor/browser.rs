//! Panel de la biblioteca: los videos de la carpeta de clips (y de sus carpetas) y los importados.
//! Un clic elige (con Ctrl se suma, con Shift se elige un tramo) y arrastrar desde un lugar sin tarjetas elige con
//! un recuadro; doble clic o el "+" de una tarjeta la suma a la línea de tiempo. Lo elegido se arrastra a una
//! carpeta, a «Volver» (vuelve a la de los clips) o a la línea de tiempo, se mueve a una carpeta con el clic
//! derecho o se manda a la Papelera de reciclaje (los importados solo salen de la lista: el archivo no se toca;
//! llevados a una carpeta, se copian ahí).

use std::collections::HashSet;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Align2, Color32, CursorIcon, FontId, Layout, Pos2, Rect, RichText, Sense, Shape, Stroke, Vec2};

use crate::i18n::{tr, trf};
use crate::ui_kit::theme::*;
use crate::ui_kit::window::open_folder;
use super::library::{self, Asset, Folder, GridCell, LibView};
use super::shortcuts::{self, Act};
use super::shell::View;
use super::{EditorApp, Track};

/// Aire vertical extra entre filas de tarjetas en el panel angosto de Editar.
const PANEL_ROW_GAP: f32 = 26.0;
/// Margen derecho limpio de la grilla central de Biblioteca.
const GRID_RIGHT_INSET: f32 = 8.0;
/// Aire a la izquierda de la miniatura en las filas de la lista.
const LIST_PAD: f32 = 8.0;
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
    pub(super) from: Option<PathBuf>,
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
    favorite: bool,
}

#[derive(Default)]
pub(super) struct Browser {
    /// Carpeta que se ve (None = la de los clips, con sus carpetas y los importados).
    pub(super) dir: Option<PathBuf>,
    /// Las carpetas de adentro de la de los clips.
    pub(super) folders: Vec<Folder>,
    /// Lo elegido.
    pub(super) sel: HashSet<PathBuf>,
    /// Desde qué archivo arranca Shift + clic (se resetea al cambiar filtro, orden o vista).
    pub(super) anchor: Option<PathBuf>,
    pub(super) set_scroll: Option<f32>,
    /// Recuadro de selección: dónde empezó (en el contenido de la lista) y lo que estaba elegido antes (con Ctrl).
    marquee: Option<(Pos2, HashSet<PathBuf>)>,
    scroll: f32,
    /// Lo último que se tocó es la biblioteca: Supr borra lo elegido acá y no en la línea de tiempo.
    pub(super) focus: bool,
    dialog: Option<Dialog>,
    /// Dónde caería lo que se arrastra, en este cuadro.
    pub(super) target: Option<Target>,
    /// Desde cuándo está lo arrastrado sobre «Volver» (pasado T_DWELL se abre la biblioteca).
    dwell: Option<f64>,
    copies: Vec<Copying>,
    /// Filtro de la vista Biblioteca (`scan_library`).
    pub(super) query: String,
    /// Pedir foco en el campo de búsqueda (Ctrl+F).
    pub(super) find_focus: bool,
    pub(super) lib_filter: library::LibFilter,
    /// Filtros combinables (carpeta, juego, favoritos, día); no se persisten.
    pub(super) facets: library::Facets,
    pub(super) lib_sort: library::LibSort,
    /// Vista de Mis clips (cuadrícula, lista o Bento).
    pub(super) lib_view: LibView,
    /// Calendario del filtro por fecha abierto y el mes que muestra (año, mes 1..=12).
    pub(super) calendar_open: bool,
    pub(super) calendar_month: (i32, u32),
    /// Clip al que hay que llevar la vista (lo pide la paleta de búsqueda): se desplaza hasta él.
    pub(super) reveal: Option<PathBuf>,
}

impl Browser {
    pub(super) fn has_active_filters(&self) -> bool {
        !self.query.trim().is_empty() || self.lib_filter != library::LibFilter::All || !self.facets.is_empty()
    }

    pub(super) fn clear_library_filters(&mut self) {
        self.query.clear();
        self.lib_filter = library::LibFilter::All;
        self.facets = library::Facets::default();
    }
}

/// Clave de invalidez de la vista derivada del catálogo.
#[derive(Clone, PartialEq, Eq, Debug)]
struct CatalogKey {
    /// Búsqueda (ya recortada; vacía = todas).
    query: String,
    filter: library::LibFilter,
    facets: library::Facets,
    sort: library::LibSort,
    /// Versión del catálogo: sube en cada escaneo (altas, bajas, cambios de carpeta o de importados).
    catalog_gen: u64,
    /// Versión de los favoritos.
    favorites_gen: u64,
    /// Resumen de la línea de tiempo (solo el conjunto de rutas), para el filtro «Editados».
    timeline_hash: u64,
    /// Día local actual (año/mes/día empaquetado): los encabezados «Hoy»/«Ayer» cambian al cruzar medianoche.
    local_day: i64,
}

/// Día local de ahora, empaquetado como `año*10000 + mes*100 + día` (una llamada por cuadro: si cambia el día
/// local, la vista cacheada se recalcula y los encabezados «Hoy»/«Ayer» vuelven a quedar bien).
fn local_day_key() -> i64 {
    pack_local_day(library::local_day(std::time::SystemTime::now(), library::local_offset_secs()))
}

fn pack_local_day((y, m, d): (i32, u32, u32)) -> i64 {
    i64::from(y) * 10_000 + i64::from(m) * 100 + i64::from(d)
}

/// Mezcla un u64 (splitmix64) para que el XOR acumulador no cancele patrones triviales de hashes parecidos.
fn mix64(x: u64) -> u64 {
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_8ce4_e579);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// Hash del CONJUNTO de rutas de la línea de tiempo (para el filtro «Editados» y la clave de la vista): el
/// orden no importa (suma envolvente de un hash mezclado por ruta: la suma conmuta), y duplicar una ruta
/// cambia el hash para que la clave no confunda una línea de tiempo vacía con una que repite el mismo clip.
/// Se corre por cuadro para la clave, así que NO arma ni ordena un `Vec`: O(rutas) sin alocas, nada de
/// `sort_unstable` (antes: `Vec` + sort O(T log T) por cuadro).
fn timeline_hash_of_iter<'a>(paths: impl Iterator<Item = &'a std::path::Path>) -> u64 {
    let mut acc = 0u64;
    for p in paths {
        let mut h = DefaultHasher::new();
        p.hash(&mut h);
        acc = acc.wrapping_add(mix64(h.finish()));
    }
    acc
}

#[cfg(test)]
fn timeline_hash_of(paths: &[&std::path::Path]) -> u64 {
    timeline_hash_of_iter(paths.iter().copied())
}

/// Contadores de la fila de tipos y de Favoritos (cada grupo aplica los demás filtros menos el propio).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct FilterCounts {
    pub(super) all: usize,
    pub(super) clips: usize,
    pub(super) imported: usize,
    pub(super) exported: usize,
    pub(super) edited: usize,
    pub(super) favorites: usize,
}

impl FilterCounts {
    pub(super) fn for_filter(&self, f: &library::LibFilter) -> usize {
        match f {
            library::LibFilter::All => self.all,
            library::LibFilter::Clips => self.clips,
            library::LibFilter::Imported => self.imported,
            library::LibFilter::Exported => self.exported,
            library::LibFilter::Edited => self.edited,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct GameCount {
    pub(super) key: String,
    pub(super) name: String,
    pub(super) count: usize,
}

/// Contadores de la fila de juegos: cualquiera (sin filtrar por juego), sin juego y por juego.
#[derive(Clone, Debug, Default)]
pub(super) struct GameCounts {
    pub(super) any: usize,
    pub(super) no_game: usize,
    pub(super) games: Vec<GameCount>,
}

/// Lo que la vista Biblioteca usa del catálogo, precalculado y cacheado hasta que cambie su clave.
#[derive(Clone)]
pub(super) struct CatalogView {
    key: CatalogKey,
    /// Celdas de la grilla (con encabezados de día si el orden agrupa por día).
    pub(super) cells: std::sync::Arc<Vec<GridCell>>,
    /// Rutas en el orden visible (elegir lo seleccionado, recortar la selección).
    pub(super) pick_order: std::sync::Arc<Vec<PathBuf>>,
    /// Clips por carpeta (contadores de las carpetas, sin releer el catálogo por carpeta).
    pub(super) folder_counts: std::sync::Arc<std::collections::HashMap<PathBuf, usize>>,
    /// De la ruta al índice del catálogo: el inspector la consulta por cuadro sin recorrer todo.
    pub(super) by_path: std::sync::Arc<std::collections::HashMap<PathBuf, usize>>,
    /// Contadores de tipos y favoritos sobre el catálogo, cacheados con la misma clave.
    pub(super) filter_counts: FilterCounts,
    /// Contadores de juegos, cacheados con la misma clave.
    pub(super) game_counts: GameCounts,
    /// Días (año, mes, día locales) que tienen algún clip con los filtros actuales salvo el de fecha:
    /// el calendario marca esos días y deja elegir solo los que tienen algo.
    pub(super) clip_days: HashSet<(i32, u32, u32)>,
}

impl CatalogView {
    /// Construye la vista desde el catálogo y su clave (lo que hacía `EditorApp` en cada cuadro).
    fn build(
        catalog: &[Asset],
        key: &CatalogKey,
        on_timeline: &HashSet<PathBuf>,
        favorites: &HashSet<PathBuf>,
    ) -> Self {
        let offset = library::local_offset_secs();
        let mut qhits = vec![false; catalog.len()];
        for i in library::filter_indices(catalog, &key.query) {
            qhits[i] = true;
        }
        let mut selected: Vec<usize> = Vec::new();
        let mut counts = FilterCounts::default();
        let mut folder_counts: std::collections::HashMap<PathBuf, usize> = std::collections::HashMap::new();
        let mut game_map: std::collections::HashMap<String, GameCount> = std::collections::HashMap::new();
        for a in catalog {
            if let Some(g) = &a.game {
                let k = g.to_lowercase();
                game_map.entry(k.clone()).or_insert_with(|| GameCount { key: k, name: g.clone(), count: 0 });
            }
        }
        let mut game_counts = GameCounts::default();
        let mut day_base: Vec<usize> = Vec::new();
        for (i, a) in catalog.iter().enumerate() {
            let qm = qhits[i];
            let kind_ok = key.filter.matches(a, on_timeline);
            let folder_ok = library::folder_matches(a, key.facets.folder.as_deref());
            let game_ok = key.facets.game.matches(a.game.as_deref());
            let fav_ok = !key.facets.favorites || favorites.contains(&a.path);
            let day_ok = library::day_matches(a, key.facets.day, offset);
            if qm && kind_ok && folder_ok && game_ok && fav_ok {
                day_base.push(i);
            }
            if qm && kind_ok && folder_ok && game_ok && fav_ok && day_ok {
                selected.push(i);
            }
            // Tipos y «En edición»: los demás filtros, sin el tipo elegido. Lo que viene de la carpeta de
            // exportación solo cuenta como Exportado, no como «Todos» ni en el resto.
            if qm && folder_ok && game_ok && fav_ok && day_ok {
                if a.export_only {
                    counts.exported += 1;
                } else {
                    counts.all += 1;
                    match a.kind {
                        library::ClipKind::Clip => counts.clips += 1,
                        library::ClipKind::Imported => counts.imported += 1,
                        library::ClipKind::Exported => counts.exported += 1,
                    }
                    if on_timeline.contains(&a.path) {
                        counts.edited += 1;
                    }
                }
            }
            // Favoritos: los favoritos con los demás filtros, sin el de favoritos.
            if qm && kind_ok && folder_ok && game_ok && day_ok && favorites.contains(&a.path) {
                counts.favorites += 1;
            }
            // Carpetas: por carpeta, con los demás filtros, sin el de carpeta.
            if qm && kind_ok && game_ok && fav_ok && day_ok {
                if let Some(p) = a.path.parent() {
                    *folder_counts.entry(p.to_path_buf()).or_insert(0) += 1;
                }
            }
            // Juegos: por juego, con los demás filtros, sin el de juego.
            if qm && kind_ok && folder_ok && fav_ok && day_ok {
                game_counts.any += 1;
                match &a.game {
                    Some(g) => {
                        if let Some(e) = game_map.get_mut(&g.to_lowercase()) {
                            e.count += 1;
                        }
                    }
                    None => game_counts.no_game += 1,
                }
            }
        }
        game_counts.games = game_map.into_values().collect();
        game_counts.games.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        let clip_days = library::days_with_clips(catalog, &day_base, offset);
        library::sort_indices(catalog, &mut selected, key.sort);
        let cells = std::sync::Arc::new(library::build_catalog_cells(catalog, &selected, key.sort));
        let pick_order = std::sync::Arc::new(selected.iter().map(|&i| catalog[i].path.clone()).collect::<Vec<_>>());
        let by_path = std::sync::Arc::new(selected.iter().map(|&i| (catalog[i].path.clone(), i)).collect());
        let folder_counts = std::sync::Arc::new(folder_counts);
        CatalogView { key: key.clone(), cells, pick_order, folder_counts, by_path, filter_counts: counts, game_counts, clip_days }
    }

    /// La vista guardada si su clave sigue siendo `key`; si no, la rehace. (En producción la vigencia
    /// campo por campo la chequea `catalog_view_vigente`; esto queda para los tests de la clave.)
    #[cfg(test)]
    fn cached(cache: &mut Option<Self>, key: CatalogKey, build: impl FnOnce(&CatalogKey) -> Self) -> &Self {
        if cache.as_ref().is_none_or(|v| v.key != key) {
            *cache = Some(build(&key));
        }
        cache.as_ref().unwrap()
    }
}

/// Cambia el catálogo y sube su versión: sin eso, la vista guardada seguiría siendo la de antes del escaneo (la
/// biblioteca abría vacía).
fn replace_catalog(catalog: &mut Vec<Asset>, gen: &mut u64, scanned: Vec<Asset>) {
    *catalog = scanned;
    *gen += 1;
}

fn timeline_paths_of(tracks: &[Track]) -> HashSet<PathBuf> {
    tracks.iter().flat_map(|t| t.clips.iter().map(|c| c.path.clone())).collect()
}

#[derive(Clone, Copy)]
enum LibGridSource {
    Panel,
    Catalog,
}

pub(super) enum Dialog {
    /// Eliminar videos: los de la carpeta de clips van a la Papelera; los importados solo salen de la lista.
    Delete(Vec<PathBuf>),
    /// Eliminar una carpeta con lo que tiene.
    DeleteFolder(PathBuf),
    /// Carpeta nueva (y mover ahí `files`) o cambiarle el nombre a `rename`.
    Name { name: String, files: Vec<PathBuf>, rename: Option<PathBuf>, error: Option<String> },
}

fn no_videos() -> &'static str {
    tr!("No hay videos todavía.", "No videos yet.", "Ainda não há vídeos.")
}

fn no_videos_hint() -> &'static str {
    tr!(
        "Guardá un clip mientras jugás, tocá Importar o arrastrá videos a la ventana.",
        "Save a clip while you play, click Import or drag videos into the window.",
        "Salve um clipe enquanto joga, clique em Importar ou arraste vídeos para a janela."
    )
}

/// "1 video", "3 videos".
fn videos(n: usize) -> String {
    let c = fmt_count(n);
    match n {
        1 => tr!("1 video", "1 video", "1 vídeo").into(),
        _ => trf!("{c} videos", "{c} videos", "{c} vídeos"),
    }
}

/// Datos de un clip en una línea: juego (o importado / sin juego) · hora · peso.
fn asset_meta(a: &Asset) -> String {
    let off = library::local_offset_secs();
    let hm = library::fmt_local_hm(a.modified, off);
    let who = match &a.game {
        Some(g) => g.clone(),
        None if a.imported => tr!("Importado", "Imported", "Importado").to_string(),
        None => tr!("Sin juego", "No game", "Sem jogo").to_string(),
    };
    let mut out = format!("{who} · {hm} · {}", fmt_bytes(a.size as f64));
    if a.imported && a.game.is_some() {
        out.push_str(" · ");
        out.push_str(tr!("importado", "imported", "importado"));
    }
    out
}

/// Subtítulo de la tarjeta angosta del panel de Editar: peso y, si es importado, su marca; con la tarjeta
/// angosta y el clip de hoy, también la hora.
fn panel_card_sub(a: &Asset, width: f32) -> String {
    let mut sub = format!("{}{}", fmt_bytes(a.size as f64), if a.imported { tr!(" · importado", " · imported", " · importado") } else { "" });
    if width < 150.0 {
        let off = library::local_offset_secs();
        if library::local_day(a.modified, off) == library::local_day(std::time::SystemTime::now(), off) {
            sub.push_str(" · ");
            sub.push_str(&library::fmt_local_hm(a.modified, off));
        }
    }
    sub
}

/// Texto completo al pasar el mouse por una tarjeta (grilla, lista o Bento).
fn asset_tooltip(a: &Asset) -> String {
    let title = &a.title;
    trf!(
        "{title}\nArrastralo a una carpeta o a la línea de tiempo; con doble clic va al final de la línea",
        "{title}\nDrag it to a folder or to the timeline; double-click to add it at the end of the timeline",
        "{title}\nArraste-o para uma pasta ou para a linha do tempo; com clique duplo vai para o fim da linha"
    )
}

/// Lo que entra en el renglón de abajo de una tarjeta: tamaño y de dónde viene.
fn draw_card_wave(painter: &egui::Painter, samples: &crate::clipcache::Wave, thumb: Rect, right: f32, duration_ns: i64) {
    if duration_ns <= 0 || thumb.width() < 8.0 {
        return;
    }
    let wave_rect = Rect::from_min_max(
        Pos2::new(thumb.left() + 6.0, thumb.bottom() - 22.0),
        Pos2::new(right, thumb.bottom() - 6.0),
    );
    painter.rect_filled(wave_rect, 3.0, BADGE.gamma_multiply(0.85));
    let mid = wave_rect.center().y;
    let half = wave_rect.height() / 2.0 - 1.0;
    let stroke = Stroke::new(1.0_f32, crate::ui_kit::theme::wave());
    let w = wave_rect.width();
    let mut x = wave_rect.left();
    while x < wave_rect.right() {
        let t0 = ((x - wave_rect.left()) / w * duration_ns as f32) as i64;
        let t1 = ((x - wave_rect.left() + 1.0) / w * duration_ns as f32) as i64;
        let (peak, _) = samples.range(t0, t1.max(t0 + 1));
        let h = (peak * half).max(0.5);
        painter.line_segment([Pos2::new(x, mid - h), Pos2::new(x, mid + h)], stroke);
        x += 1.0;
    }
}

fn asset_card(ui: &mut egui::Ui, rect: Rect, a: &Asset, info: Option<&library::Info>, look: Look, panel: bool) -> (egui::Response, bool, bool) {
    let Look { selected, used, dragged, copying, favorite } = look;
    let (resp, pressed) = card_response(ui, rect, ui.id().with(("asset", &a.path)));
    let thumb = card_thumb(rect);
    let opacity = ui.opacity();
    if dragged {
        ui.multiply_opacity(0.4);
    }
    let tok = crate::ui::theme::tokens();
    // Mientras se arrastra algo, el mouse no está "encima" de las tarjetas: no se marcan.
    let hovered = ui.rect_contains_pointer(rect) && ui.ctx().dragged_id().is_none();
    let dt = crate::ui::motion::frame_dt(ui.ctx());
    let hover = crate::ui::motion::animate_spring(ui.ctx(), resp.id.with("card_hover"), if hovered { 1.0 } else { 0.0 }, dt, crate::ui::motion::SpringPreset::Card);
    let card_rad = tok.corner_radius_md.min(14.0);
    let p = ui.painter();
    let lift = 2.0 + 5.0 * hover;
    let mut shapes = vec![
        Shape::rect_filled(thumb.translate(egui::vec2(0.0, lift)), card_rad, Color32::from_rgba_unmultiplied(0, 0, 0, (28.0 + 44.0 * hover) as u8)),
        Shape::rect_filled(thumb, card_rad, if hover > 0.2 { control_hover() } else { control() }),
    ];
    match info.and_then(|i| i.cover.as_ref()) {
        Some(t) => shapes.push(cover_shape(t.id(), thumb, card_rad)),
        // Copiándose, encima va cuánto falta.
        None if copying.is_some() => {}
        None => {
            let msg = if info.and_then(|i| i.error.as_ref()).is_some() {
                tr!("No se puede leer", "Can't be read", "Não dá para ler")
            } else {
                tr!("Cargando…", "Loading…", "Carregando…")
            };
            shapes.push(ui.fonts(|f| Shape::text(f, thumb.center(), Align2::CENTER_CENTER, msg, FontId::proportional(12.0), muted())));
        }
    }
    let dur_badge = info.and_then(|i| i.probe.as_ref()).map(|pr| {
        let g = p.layout_no_wrap(super::panels::fmt_len(pr.duration), FontId::proportional(11.5), WHITE);
        Rect::from_min_size(thumb.right_bottom() - g.size() - egui::vec2(14.0, 10.0), g.size() + egui::vec2(8.0, 4.0))
    });
    let wave_draw = info.and_then(|i| i.probe.as_ref()).zip(
        info.and_then(|i| i.wave.as_ref()).filter(|w| !w.is_empty()),
    );
    if used {
        // Al lado de la estrella de favorito.
        let c = thumb.min + egui::vec2(41.0, 16.0);
        shapes.push(Shape::circle_filled(c, 9.0, WHITE));
        shapes.push(Shape::line(vec![c + egui::vec2(-4.0, 0.0), c + egui::vec2(-1.0, 3.5), c + egui::vec2(4.5, -3.5)], Stroke::new(2.0_f32, BLACK)));
    }
    // Mientras se arrastra algo, el mouse no está "encima" de las tarjetas: no se marcan.
    if selected {
        shapes.push(Shape::rect_filled(thumb, card_rad, HOVER_DIM));
        shapes.push(Shape::rect_stroke(thumb, card_rad, Stroke::new(2.0_f32, accent())));
    } else if hovered {
        shapes.push(Shape::rect_stroke(thumb, card_rad, Stroke::new(tok.border_width.max(1.0), Color32::from_rgba_unmultiplied(tok.accent.r(), tok.accent.g(), tok.accent.b(), (120.0 * hover) as u8))));
    }
    // Copiándose a una carpeta: cuánto va, encima de la miniatura.
    if let Some(f) = copying {
        shapes.push(Shape::rect_filled(thumb, 6.0, SCRIM));
        let pct = (f * 100.0).floor();
        shapes.push(ui.fonts(|fo| Shape::text(fo, thumb.center() - egui::vec2(0.0, 8.0), Align2::CENTER_CENTER, trf!("Copiando… {pct}%", "Copying… {pct}%", "Copiando… {pct}%"), FontId::proportional(12.5), WHITE)));
        let bar = Rect::from_center_size(thumb.center() + egui::vec2(0.0, 12.0), egui::vec2(thumb.width() * 0.6, 4.0));
        shapes.push(Shape::rect_filled(bar, 2.0, control_hover()));
        shapes.push(Shape::rect_filled(Rect::from_min_size(bar.min, egui::vec2(bar.width() * f.clamp(0.0, 1.0), bar.height())), 2.0, WHITE));
    }
    let title = one_line(p, a.title.clone(), FontId::proportional(13.0), rect.width() - 4.0);
    shapes.push(Shape::galley(Pos2::new(rect.left() + 2.0, thumb.bottom() + 6.0), title, text()));
    let sub_text = if panel { panel_card_sub(a, rect.width()) } else { asset_meta(a) };
    let sub = one_line(p, sub_text, FontId::proportional(11.5), rect.width() - 4.0);
    shapes.push(Shape::galley(Pos2::new(rect.left() + 2.0, thumb.bottom() + 25.0), sub, muted()));
    // Hover con elevación/escala sutil por spring.
    let scale = 1.0 + 0.022 * hover;
    if (scale - 1.0).abs() > 0.0005 {
        let tr = scale_about(rect.center(), scale);
        for sh in &mut shapes {
            sh.transform(tr);
        }
    }
    paint_pressed(ui, rect.center(), pressed, PRESS_DEPTH, shapes);
    if let Some((pr, wave)) = wave_draw {
        // Hasta la duración, sin quedar debajo de ella.
        let right = dur_badge.map_or(thumb.right(), |r| r.left()) - 6.0;
        draw_card_wave(p, wave, thumb, right, pr.duration);
    }
    if let (Some(r), Some(pr)) = (dur_badge, info.and_then(|i| i.probe.as_ref())) {
        let g = p.layout_no_wrap(super::panels::fmt_len(pr.duration), FontId::proportional(11.5), WHITE);
        p.rect_filled(r, tok.pill_radius.min(10.0), Color32::from_rgba_unmultiplied(0, 0, 0, 165));
        p.galley(r.min + egui::vec2(4.0, 2.0), g, WHITE);
    }
    let star_c = thumb.min + egui::vec2(16.0, 16.0);
    let star_r = ui.interact(Rect::from_center_size(star_c, Vec2::splat(22.0)), resp.id.with("fav"), Sense::click());
    p.circle_filled(star_c, 10.0, BADGE);
    let star_col = if favorite { accent() } else { WHITE };
    p.extend(glyph(if favorite { Glyph::StarFilled } else { Glyph::Star }, star_c, 12.0, star_col));
    let fav_click = star_r.clicked();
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
    let resp = resp.on_hover_text(asset_tooltip(a));
    (resp, add, fav_click)
}

/// La miniatura de una tarjeta según la vista: arriba del texto en la grilla, 168×94 a la izquierda en
/// la lista y toda la casilla en Bento.
fn asset_thumb(rect: Rect, view: LibView) -> Rect {
    match view {
        LibView::Grid => card_thumb(rect),
        LibView::List => Rect::from_min_size(
            Pos2::new(rect.left() + LIST_PAD, rect.center().y - library::LIST_THUMB_H / 2.0),
            Vec2::new(library::LIST_THUMB_W, library::LIST_THUMB_H),
        ),
        LibView::Bento => rect,
    }
}

/// La miniatura de una tarjeta de la grilla (arriba de su nombre y sus datos).
fn card_thumb(rect: Rect) -> Rect {
    Rect::from_min_size(rect.min, egui::vec2(rect.width(), rect.height() - library::CARD_TEXT_H))
}

/// Respuesta de una tarjeta partida en dos zonas: el área de la miniatura se arrastra y la del texto solo
/// se toca (arrastrar desde el texto dibuja el recuadro de selección, como en los editores de video).
/// Devuelve también cuánto está apretada: si desde el nombre se empieza a arrastrar, el recuadro no la deja apretada.
fn card_response_parts(ui: &mut egui::Ui, drag_rect: Rect, click_rect: Rect, id: egui::Id) -> (egui::Response, f32) {
    let image = ui.interact(drag_rect, id, Sense::click_and_drag());
    let text = ui.interact(click_rect, id.with("text"), Sense::click());
    let boxing = text.is_pointer_button_down_on() && ui.input(|i| i.pointer.is_decidedly_dragging());
    let resp = image.union(text);
    let pressed = if boxing { press(ui, &image) } else { press(ui, &resp) };
    (resp, pressed)
}

fn card_response(ui: &mut egui::Ui, rect: Rect, id: egui::Id) -> (egui::Response, f32) {
    let thumb = card_thumb(rect);
    card_response_parts(
        ui,
        thumb,
        Rect::from_min_max(Pos2::new(rect.left(), thumb.bottom()), rect.max),
        id,
    )
}

/// Fila de la vista Lista: miniatura 168×94, título, "juego · hora · peso", estrella y "+".
fn asset_list_row(ui: &mut egui::Ui, rect: Rect, a: &Asset, info: Option<&library::Info>, look: Look) -> (egui::Response, bool, bool) {
    let Look { selected, used, dragged, copying, favorite } = look;
    let thumb = asset_thumb(rect, LibView::List);
    let id = ui.id().with(("asset", &a.path));
    let drag_rect = Rect::from_min_max(rect.min, Pos2::new(thumb.right(), rect.max.y));
    let click_rect = Rect::from_min_max(Pos2::new(thumb.right(), rect.top()), rect.max);
    let (resp, pressed) = card_response_parts(ui, drag_rect, click_rect, id);
    let opacity = ui.opacity();
    if dragged {
        ui.multiply_opacity(0.4);
    }
    let tok = crate::ui::theme::tokens();
    let hovered = ui.rect_contains_pointer(rect) && ui.ctx().dragged_id().is_none();
    let rad = tok.corner_radius_md.min(12.0);
    let thumb_rad = tok.corner_radius_sm.min(8.0);
    let p = ui.painter();
    let mut shapes = Vec::new();
    let bg = if selected { tok.nav_active } else if hovered { tok.control_hover } else { tok.card_fill };
    shapes.push(Shape::rect_filled(rect, rad, bg));
    let stroke = if selected {
        Stroke::new(2.0_f32, accent())
    } else if hovered {
        Stroke::new(tok.border_width.max(1.0), Color32::from_rgba_unmultiplied(tok.accent.r(), tok.accent.g(), tok.accent.b(), 120))
    } else {
        Stroke::new(tok.border_width.min(1.0), tok.panel_stroke_top)
    };
    shapes.push(Shape::rect_stroke(rect.shrink(0.5), rad, stroke));
    shapes.push(Shape::rect_filled(thumb, thumb_rad, control()));
    match info.and_then(|i| i.cover.as_ref()) {
        Some(t) => shapes.push(cover_shape(t.id(), thumb, thumb_rad)),
        None if copying.is_some() => {}
        None => {
            let msg = if info.and_then(|i| i.error.as_ref()).is_some() {
                tr!("No se puede leer", "Can't be read", "Não dá para ler")
            } else {
                tr!("Cargando…", "Loading…", "Carregando…")
            };
            shapes.push(ui.fonts(|f| Shape::text(f, thumb.center(), Align2::CENTER_CENTER, msg, FontId::proportional(11.5), muted())));
        }
    }
    if selected {
        shapes.push(Shape::rect_filled(thumb, thumb_rad, HOVER_DIM));
    }
    let dur_badge = info.and_then(|i| i.probe.as_ref()).map(|pr| {
        let g = p.layout_no_wrap(super::panels::fmt_len(pr.duration), FontId::proportional(11.5), WHITE);
        Rect::from_min_size(thumb.right_bottom() - g.size() - egui::vec2(12.0, 8.0), g.size() + egui::vec2(8.0, 4.0))
    });
    if used {
        let c = thumb.min + egui::vec2(15.0, 15.0);
        shapes.push(Shape::circle_filled(c, 9.0, WHITE));
        shapes.push(Shape::line(vec![c + egui::vec2(-4.0, 0.0), c + egui::vec2(-1.0, 3.5), c + egui::vec2(4.5, -3.5)], Stroke::new(2.0_f32, BLACK)));
    }
    if let Some(f) = copying {
        shapes.push(Shape::rect_filled(thumb, 6.0, SCRIM));
        let pct = (f * 100.0).floor();
        shapes.push(ui.fonts(|fo| Shape::text(fo, thumb.center() - egui::vec2(0.0, 8.0), Align2::CENTER_CENTER, trf!("Copiando… {pct}%", "Copying… {pct}%", "Copiando… {pct}%"), FontId::proportional(12.0), WHITE)));
        let bar = Rect::from_center_size(thumb.center() + egui::vec2(0.0, 12.0), egui::vec2(thumb.width() * 0.6, 4.0));
        shapes.push(Shape::rect_filled(bar, 2.0, control_hover()));
        shapes.push(Shape::rect_filled(Rect::from_min_size(bar.min, egui::vec2(bar.width() * f.clamp(0.0, 1.0), bar.height())), 2.0, WHITE));
    }
    // Textos a la derecha de la miniatura, con lugar para la estrella y el "+".
    let text_x = thumb.right() + 16.0;
    let actions_left = rect.right() - 96.0;
    let text_w = (actions_left - text_x).max(24.0);
    let title = one_line(p, a.title.clone(), FontId::new(14.5, bold()), text_w);
    let meta = one_line(p, asset_meta(a), FontId::proportional(12.0), text_w);
    let block_h = title.size().y + 3.0 + meta.size().y;
    let top = rect.center().y - block_h / 2.0;
    let title_h = title.size().y;
    shapes.push(Shape::galley(Pos2::new(text_x, top), title, text()));
    shapes.push(Shape::galley(Pos2::new(text_x, top + title_h + 3.0), meta, muted()));
    paint_pressed(ui, rect.center(), pressed, PRESS_DEPTH, shapes);
    let wave_draw = info.and_then(|i| i.probe.as_ref()).zip(info.and_then(|i| i.wave.as_ref()).filter(|w| !w.is_empty()));
    if let Some((pr, wave)) = wave_draw {
        let right = dur_badge.map_or(thumb.right(), |r| r.left()) - 6.0;
        draw_card_wave(p, wave, thumb, right, pr.duration);
    }
    if let (Some(r), Some(pr)) = (dur_badge, info.and_then(|i| i.probe.as_ref())) {
        let g = p.layout_no_wrap(super::panels::fmt_len(pr.duration), FontId::proportional(11.5), WHITE);
        p.rect_filled(r, tok.pill_radius.min(10.0), Color32::from_rgba_unmultiplied(0, 0, 0, 165));
        p.galley(r.min + egui::vec2(4.0, 2.0), g, WHITE);
    }
    // Estrella y "+" a la derecha de la fila.
    let star_c = Pos2::new(rect.right() - 72.0, rect.center().y);
    let star_r = ui.interact(Rect::from_center_size(star_c, Vec2::splat(26.0)), resp.id.with("fav"), Sense::click());
    let star_fav = if favorite { accent() } else if star_r.hovered() { text() } else { muted() };
    p.extend(glyph(if favorite { Glyph::StarFilled } else { Glyph::Star }, star_c, 15.0, star_fav));
    let fav_tip = if favorite {
        tr!("Quitar de favoritos", "Remove from favorites", "Remover dos favoritos")
    } else {
        tr!("Marcar favorito", "Mark favorite", "Marcar favorito")
    };
    let fav_click = star_r.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(fav_tip).clicked();
    let plus_c = Pos2::new(rect.right() - 30.0, rect.center().y);
    let plus_r = ui.interact(Rect::from_center_size(plus_c, Vec2::splat(30.0)), resp.id.with("add"), Sense::click());
    let fill = if plus_r.hovered() { WHITE } else { WHITE.gamma_multiply(0.82) };
    let mut plus = vec![Shape::circle_filled(plus_c, 14.0, fill)];
    plus.extend(glyph(Glyph::Plus, plus_c, 13.0, BLACK));
    paint_pressed(ui, plus_c, press(ui, &plus_r), PRESS_DEPTH_ICON, plus);
    let add = plus_r.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(add_label()).clicked();
    ui.set_opacity(opacity);
    let resp = resp.on_hover_text(asset_tooltip(a));
    (resp, add, fav_click)
}

/// Casilla de la vista Bento: portada a todo el rect, degradado abajo y encima título, "juego · hora · peso"
/// y duración; estrella arriba a la izquierda y "+" arriba a la derecha.
fn asset_bento_tile(ui: &mut egui::Ui, rect: Rect, a: &Asset, info: Option<&library::Info>, look: Look) -> (egui::Response, bool, bool) {
    let Look { selected, used, dragged, copying, favorite } = look;
    let id = ui.id().with(("asset", &a.path));
    let resp = ui.interact(rect, id, Sense::click_and_drag());
    let pressed = press(ui, &resp);
    let opacity = ui.opacity();
    if dragged {
        ui.multiply_opacity(0.4);
    }
    let tok = crate::ui::theme::tokens();
    let hovered = ui.rect_contains_pointer(rect) && ui.ctx().dragged_id().is_none();
    let rad = tok.corner_radius_md.min(14.0);
    let p = ui.painter();
    let mut shapes = vec![Shape::rect_filled(rect, rad, if hovered { control_hover() } else { control() })];
    match info.and_then(|i| i.cover_big.as_ref().or(i.cover.as_ref())) {
        Some(t) => shapes.push(cover_shape(t.id(), rect, rad)),
        None if copying.is_some() => {}
        None => {
            let msg = if info.and_then(|i| i.error.as_ref()).is_some() {
                tr!("No se puede leer", "Can't be read", "Não dá para ler")
            } else {
                tr!("Cargando…", "Loading…", "Carregando…")
            };
            shapes.push(ui.fonts(|f| Shape::text(f, rect.center(), Align2::CENTER_CENTER, msg, FontId::proportional(12.0), muted())));
        }
    }
    if selected {
        shapes.push(Shape::rect_filled(rect, rad, HOVER_DIM));
    }
    // Degradado del texto (Mesh con color por vértice): transparente arriba, negro abajo. Termina en una
    // franja con las esquinas de abajo redondeadas, así no se sale de la casilla redondeada.
    let rad_b = rad.min(rect.height() * 0.5);
    let grad_bottom = (rect.bottom() - rad_b).max(rect.top());
    let band = (rect.height() * 0.55).clamp(80.0, 170.0).min((grad_bottom - rect.top()).max(1.0));
    let grad_top = grad_bottom - band;
    let alpha_top = Color32::from_rgba_unmultiplied(0, 0, 0, 0);
    let alpha_bot = Color32::from_rgba_unmultiplied(0, 0, 0, 215);
    let mut mesh = egui::epaint::Mesh::default();
    let vert = |mesh: &mut egui::epaint::Mesh, pos: Pos2, col: Color32| -> u32 {
        let idx = mesh.vertices.len() as u32;
        mesh.colored_vertex(pos, col);
        idx
    };
    let tl = vert(&mut mesh, Pos2::new(rect.left(), grad_top), alpha_top);
    let tr = vert(&mut mesh, Pos2::new(rect.right(), grad_top), alpha_top);
    let bl = vert(&mut mesh, Pos2::new(rect.left(), grad_bottom), alpha_bot);
    let br = vert(&mut mesh, Pos2::new(rect.right(), grad_bottom), alpha_bot);
    mesh.add_triangle(tl, tr, bl);
    mesh.add_triangle(bl, tr, br);
    if rad_b > 0.5 {
        let mid = vert(&mut mesh, Pos2::new(rect.center().x, grad_bottom), alpha_bot);
        let seg = 6;
        let lc = Pos2::new(rect.left() + rad_b, rect.bottom() - rad_b);
        let rc = Pos2::new(rect.right() - rad_b, rect.bottom() - rad_b);
        let mut prev = bl;
        for k in 0..=seg {
            let a = std::f32::consts::PI - (std::f32::consts::FRAC_PI_2 * k as f32 / seg as f32);
            let pt = Pos2::new(lc.x + rad_b * a.cos(), lc.y + rad_b * a.sin());
            let idx = vert(&mut mesh, pt, alpha_bot);
            mesh.add_triangle(mid, prev, idx);
            prev = idx;
        }
        for k in 0..=seg {
            let a = std::f32::consts::FRAC_PI_2 - (std::f32::consts::FRAC_PI_2 * k as f32 / seg as f32);
            let pt = Pos2::new(rc.x + rad_b * a.cos(), rc.y + rad_b * a.sin());
            let idx = vert(&mut mesh, pt, alpha_bot);
            mesh.add_triangle(mid, prev, idx);
            prev = idx;
        }
        mesh.add_triangle(mid, prev, br);
    }
    shapes.push(Shape::mesh(mesh));
    if used {
        let c = rect.min + egui::vec2(41.0, 16.0);
        shapes.push(Shape::circle_filled(c, 9.0, WHITE));
        shapes.push(Shape::line(vec![c + egui::vec2(-4.0, 0.0), c + egui::vec2(-1.0, 3.5), c + egui::vec2(4.5, -3.5)], Stroke::new(2.0_f32, BLACK)));
    }
    let big = rect.width() >= 400.0;
    let pad = if big { 16.0 } else { 12.0 };
    let title_px = if rect.width() >= 520.0 { 17.0 } else if rect.width() >= 380.0 { 15.5 } else { 13.5 };
    let meta_px = if big { 12.0 } else { 11.0 };
    let dur_g = info.and_then(|i| i.probe.as_ref()).map(|pr| p.layout_no_wrap(super::panels::fmt_len(pr.duration), FontId::proportional(11.0), WHITE));
    let dur_space = dur_g.as_ref().map_or(40.0, |g| g.size().x + 24.0);
    let text_w = (rect.width() - 2.0 * pad).max(40.0);
    let meta = one_line(p, asset_meta(a), FontId::proportional(meta_px), (text_w - dur_space).max(24.0));
    let title = one_line(p, a.title.clone(), FontId::new(title_px, bold()), text_w);
    let meta_pos = Pos2::new(rect.left() + pad, rect.bottom() - pad - meta.size().y);
    let meta_h = meta.size().y;
    let title_pos = Pos2::new(rect.left() + pad, meta_pos.y - 4.0 - title.size().y);
    shapes.push(Shape::galley(title_pos, title, WHITE));
    shapes.push(Shape::galley(meta_pos, meta, Color32::from_rgba_unmultiplied(255, 255, 255, 205)));
    if let Some(g) = dur_g {
        let badge = Rect::from_min_size(
            Pos2::new(rect.right() - pad - g.size().x - 8.0, meta_pos.y + (meta_h - g.size().y) / 2.0 - 2.0),
            Vec2::new(g.size().x + 8.0, g.size().y + 4.0),
        );
        shapes.push(Shape::rect_filled(badge, tok.pill_radius.min(10.0), BADGE));
        shapes.push(Shape::galley(badge.min + egui::vec2(4.0, 2.0), g, WHITE));
    }
    if let Some(f) = copying {
        shapes.push(Shape::rect_filled(rect, rad, SCRIM));
        let pct = (f * 100.0).floor();
        shapes.push(ui.fonts(|fo| Shape::text(fo, rect.center() - egui::vec2(0.0, 8.0), Align2::CENTER_CENTER, trf!("Copiando… {pct}%", "Copying… {pct}%", "Copiando… {pct}%"), FontId::proportional(12.5), WHITE)));
        let bar = Rect::from_center_size(rect.center() + egui::vec2(0.0, 12.0), egui::vec2(rect.width() * 0.3, 4.0));
        shapes.push(Shape::rect_filled(bar, 2.0, control_hover()));
        shapes.push(Shape::rect_filled(Rect::from_min_size(bar.min, egui::vec2(bar.width() * f.clamp(0.0, 1.0), bar.height())), 2.0, WHITE));
    }
    let stroke = if selected {
        Some(Stroke::new(2.0_f32, accent()))
    } else if hovered {
        Some(Stroke::new(tok.border_width.max(1.0), Color32::from_rgba_unmultiplied(tok.accent.r(), tok.accent.g(), tok.accent.b(), 120)))
    } else {
        None
    };
    if let Some(st) = stroke {
        shapes.push(Shape::rect_stroke(rect.shrink(0.5), rad, st));
    }
    paint_pressed(ui, rect.center(), pressed, PRESS_DEPTH, shapes);
    // Estrella arriba a la izquierda.
    let star_c = rect.min + egui::vec2(16.0, 16.0);
    let star_r = ui.interact(Rect::from_center_size(star_c, Vec2::splat(22.0)), resp.id.with("fav"), Sense::click());
    p.circle_filled(star_c, 10.0, BADGE);
    let star_col = if favorite { accent() } else { WHITE };
    p.extend(glyph(if favorite { Glyph::StarFilled } else { Glyph::Star }, star_c, 12.0, star_col));
    let fav_click = star_r.clicked();
    // "+" arriba a la derecha, con el mouse encima o elegida.
    let mut add = false;
    if hovered || selected {
        let c = Pos2::new(rect.right() - ADD_R - 6.0, rect.top() + ADD_R + 6.0);
        let r = ui.interact(Rect::from_center_size(c, Vec2::splat(ADD_R * 2.0)), resp.id.with("add"), Sense::click());
        let fill = if r.hovered() { WHITE } else { WHITE.gamma_multiply(0.85) };
        let mut plus = vec![Shape::circle_filled(c, ADD_R, fill)];
        plus.extend(glyph(Glyph::Plus, c, 12.0, BLACK));
        paint_pressed(ui, c, press(ui, &r), PRESS_DEPTH_ICON, plus);
        add = r.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(add_label()).clicked();
    }
    ui.set_opacity(opacity);
    let resp = resp.on_hover_text(asset_tooltip(a));
    (resp, add, fav_click)
}

/// `drop`: lo que se arrastra caería en esta carpeta (se resalta, sin fundido).
fn folder_card(ui: &mut egui::Ui, rect: Rect, f: &Folder, drop: bool) -> egui::Response {
    // Arrastrar desde su ícono no hace nada (ni dibuja el recuadro); desde su nombre, el recuadro.
    let (resp, pressed) = card_response(ui, rect, ui.id().with(("folder", &f.path)));
    let thumb = card_thumb(rect);
    let p = ui.painter();
    let mut shapes = vec![Shape::rect_filled(thumb, 6.0, if drop { control_hover() } else { control() })];
    if drop {
        shapes.push(Shape::rect_stroke(thumb, 6.0, Stroke::new(2.0_f32, accent())));
    } else if ui.rect_contains_pointer(rect) && ui.ctx().dragged_id().is_none() {
        shapes.push(Shape::rect_stroke(thumb, 6.0, Stroke::new(1.0_f32, border())));
    }
    shapes.extend(glyph(Glyph::Folder, thumb.center(), (thumb.height() * 0.32).clamp(18.0, 40.0), icon()));
    let title = one_line(p, f.name.clone(), FontId::proportional(13.0), rect.width() - 4.0);
    shapes.push(Shape::galley(Pos2::new(rect.left() + 2.0, thumb.bottom() + 6.0), title, text()));
    let sub = one_line(p, videos(f.count), FontId::proportional(11.5), rect.width() - 4.0);
    shapes.push(Shape::galley(Pos2::new(rect.left() + 2.0, thumb.bottom() + 25.0), sub, muted()));
    paint_pressed(ui, rect.center(), pressed, PRESS_DEPTH, shapes);
    resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text({
        let name = &f.name;
        trf!("{name}\nClic para abrirla", "{name}\nClick to open it", "{name}\nClique para abri-la")
    })
}

/// Si el filtro de carpeta apuntaba a `from`, lo pasa a la ruta nueva `to` (renombrar la carpeta filtrada).
fn remap_folder_facet(facets: &mut library::Facets, from: &Path, to: &Path) {
    if facets.folder.as_deref() == Some(from) {
        facets.folder = Some(to.to_path_buf());
    }
}

/// Si el filtro de carpeta apuntaba a `dir`, lo limpia (borrar la carpeta filtrada).
fn clear_folder_facet(facets: &mut library::Facets, dir: &Path) {
    if facets.folder.as_deref() == Some(dir) {
        facets.folder = None;
    }
}

/// Lo que se pidió desde la lista (se hace después de dibujarla).
pub(super) fn library_delete_dialog(paths: Vec<PathBuf>) -> LibraryDo {
    LibraryDo::Dialog(Dialog::Delete(paths))
}

pub(super) enum LibraryDo {
    Add(Vec<PathBuf>),
    AddEdit(Vec<PathBuf>),
    Open(Option<PathBuf>),
    Reveal(PathBuf),
    Copy(Vec<PathBuf>),
    SendDiscord(PathBuf),
    CopyForDiscord(PathBuf),
    Move(Vec<PathBuf>, PathBuf),
    Dialog(Dialog),
}

enum Do {
    Add(Vec<PathBuf>),
    AddEdit(Vec<PathBuf>),
    Open(Option<PathBuf>),
    Reveal(PathBuf),
    Copy(Vec<PathBuf>),
    SendDiscord(PathBuf),
    CopyForDiscord(PathBuf),
    Move(Vec<PathBuf>, PathBuf),
    Dialog(Dialog),
}

/// Resultado de un escaneo corrido en un hilo de fondo (solo el del arranque).
pub(super) struct ScanResult {
    folders: Vec<Folder>,
    assets: Vec<Asset>,
    catalog: Vec<Asset>,
    outbox: Vec<Asset>,
    disk: Option<crate::ui_kit::window::DiskSpace>,
}

/// El escaneo del arranque, en vuelo: con qué se pidió y de dónde llega el resultado.
pub(super) struct ScanJob {
    dir: Option<PathBuf>,
    root: PathBuf,
    export_dir: PathBuf,
    imported: Vec<PathBuf>,
    /// Generación de pedidos al nacer: si `request_scan` corrió mientras volaba, el resultado ya está viejo.
    gen: u64,
    rx: mpsc::Receiver<ScanResult>,
}

impl EditorApp {
    /// Pide releer la biblioteca (como mucho una vez cada 500 ms; ver `poll_scan`).
    pub(super) fn request_scan(&mut self) {
        // La carpeta pudo cambiar (un `.cam.mp4` que aparece o se va, un archivo movido): lo que se
        // recordaba de la cámara en la línea se vuelve a mirar cuando haga falta.
        self.has_cam_cache = None;
        self.scan_due = true;
        self.scan_gen += 1;
    }

    /// Corre el primer escaneo en un hilo de fondo, para que no frene el primer cuadro. Si no hay hilo, como siempre.
    pub(super) fn start_async_scan(&mut self) {
        self.imported.retain(|p| p.exists());
        let dir = self.browser.dir.clone();
        let root = self.cfg.output_dir.clone();
        let export_dir = self.export_output_dir();
        let imported = self.imported.clone();
        let jimported = imported.clone();
        let gen = self.scan_gen;
        let ctx = self.ctx.clone();
        let (tx, rx) = mpsc::channel();
        let (jdir, jroot, jexport) = (dir.clone(), root.clone(), export_dir.clone());
        match std::thread::Builder::new().name("clippy-scan".into()).spawn(move || {
            let (folders, assets, mut catalog) = library::scan_library(&jroot, jdir.as_deref(), &jimported);
            library::add_exports_to_catalog(&mut catalog, &jexport, &jroot);
            let outbox = library::scan_exports(&jexport, &jroot);
            let disk = crate::ui_kit::window::disk_space(&jroot);
            let _ = tx.send(ScanResult { folders, assets, catalog, outbox, disk });
            // Despierta la UI para que aplique el resultado en el cuadro siguiente (si dormía sin eventos).
            ctx.request_repaint();
        }) {
            Ok(_worker) => self.scan_job = Some(ScanJob { dir, root, export_dir, imported, gen, rx }),
            Err(_) => self.scan(),
        }
    }

    /// Aplica el resultado de un escaneo a la vista.
    fn apply_scan_result(&mut self, res: ScanResult) {
        self.browser.folders = res.folders;
        self.assets = res.assets;
        replace_catalog(&mut self.catalog, &mut self.catalog_gen, res.catalog);
        self.outbox_assets = res.outbox;
        self.disk_space = res.disk;
        self.last_scan = Some(Instant::now());
        self.prune_scan_selection();
    }

    /// Aplica el escaneo de fondo si ya terminó y sigue vigente; si quedó desactualizado o el hilo murió
    /// sin avisar, lo reemplaza por un escaneo sincrónico (en el arranque: como siempre).
    fn finish_async_scan(&mut self) {
        let Some(job) = self.scan_job.as_ref() else { return };
        match job.rx.try_recv() {
            Ok(res) => {
                let job = self.scan_job.take().unwrap();
                let vigente = self.browser.dir == job.dir
                    && self.cfg.output_dir == job.root
                    && self.export_output_dir() == job.export_dir
                    && self.imported == job.imported
                    && self.scan_gen == job.gen;
                if vigente {
                    self.apply_scan_result(res);
                    self.scan_due = false; // no hubo pedidos durante el vuelo: no hace falta releer
                } else {
                    self.scan_due = true; // cambió algo mientras volaba: el poll normal re-lee
                }
            }
            Err(mpsc::TryRecvError::Empty) => {
                // En vuelo: que la UI no se duerma mientras esperamos (por si acaso; el hilo repinta al terminar).
                self.ctx.request_repaint_after(Duration::from_millis(16));
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                // El hilo murió sin enviar: sin el escaneo, la biblioteca nunca cargaría.
                self.scan_job = None;
                self.scan_gen += 1;
                self.scan();
            }
        }
    }

    /// Espera el escaneo del arranque (harness de tests: la biblioteca queda como con el scan sincrónico).
    /// Si el resultado quedó desactualizado se descarta y queda pedido el re-escaneo (corre sincrónico acá).
    #[cfg(feature = "devtools")]
    pub(crate) fn wait_scan(&mut self) {
        while let Some(job) = self.scan_job.take() {
            if let Ok(res) = job.rx.recv() {
                let vigente = self.browser.dir == job.dir
                    && self.cfg.output_dir == job.root
                    && self.export_output_dir() == job.export_dir
                    && self.imported == job.imported
                    && self.scan_gen == job.gen;
                if vigente {
                    self.apply_scan_result(res);
                    self.scan_due = false;
                } else {
                    self.scan_due = true;
                }
            }
        }
        if self.scan_due {
            self.scan();
        }
    }

    /// Corre un escaneo pendiente si ya pasó el intervalo mínimo.
    pub(super) fn poll_scan(&mut self) {
        self.finish_async_scan();
        if self.scan_job.is_some() {
            return; // ya hay un escaneo en vuelo: cuando aterrice se aplica (o se vuelve a pedir)
        }
        if !self.scan_due {
            return;
        }
        const MIN: Duration = Duration::from_millis(500);
        if let Some(t) = self.last_scan {
            let elapsed = t.elapsed();
            if elapsed < MIN {
                self.ctx.request_repaint_after(MIN - elapsed);
                return;
            }
        }
        self.scan_due = false;
        self.last_scan = Some(Instant::now());
        self.refresh_library_scan();
        if self.scan_due {
            self.ctx.request_repaint_after(MIN);
        }
    }

    /// Vuelve a leer la carpeta que se ve y el catálogo completo (`scan_library`).
    pub(super) fn scan(&mut self) {
        self.last_scan = Some(Instant::now());
        self.scan_due = false;
        self.refresh_library_scan();
    }

    fn refresh_library_scan(&mut self) {
        self.imported.retain(|p| p.exists());
        if self.browser.dir.as_ref().is_some_and(|d| !d.is_dir()) {
            self.open_dir(None);
            return;
        }
        let (folders, assets, mut catalog) = library::scan_library(&self.cfg.output_dir, self.browser.dir.as_deref(), &self.imported);
        let export_dir = self.export_output_dir();
        library::add_exports_to_catalog(&mut catalog, &export_dir, &self.cfg.output_dir);
        self.browser.folders = folders;
        self.assets = assets;
        replace_catalog(&mut self.catalog, &mut self.catalog_gen, catalog);
        self.outbox_assets = library::scan_exports(&export_dir, &self.cfg.output_dir);
        self.disk_space = crate::ui_kit::window::disk_space(&self.cfg.output_dir);
        self.prune_scan_selection();
    }

    /// Saca de la selección lo que ya no se ve en el panel o la biblioteca.
    fn prune_scan_selection(&mut self) {
        let shown_panel: HashSet<PathBuf> = self.assets.iter().map(|a| a.path.clone()).collect();
        let shown_catalog: HashSet<PathBuf> = self.catalog_view().pick_order.iter().cloned().collect();
        if self.view == View::Library {
            self.browser.sel.retain(|p| shown_catalog.contains(p));
        } else {
            self.browser.sel.retain(|p| shown_panel.contains(p));
        }
    }

    fn timeline_hash(&self) -> u64 {
        timeline_hash_of_iter(self.tracks.iter().flat_map(|t| t.clips.iter().map(|c| c.path.as_path())))
    }

    /// ¿La vista cacheada sigue vigente? Chequea campo por campo en orden de costo creciente y SIN aloca:
    /// el query se compara como `&str` recortado contra el ya guardado (antes se hacía `trim().to_owned()`
    /// por cuadro) y el hash de la línea de tiempo va al final porque es O(rutas) (antes era
    /// `Vec` + `sort_unstable` O(T log T) por cuadro).
    fn catalog_view_vigente(&self) -> bool {
        let Some(v) = self.catalog_view.as_ref() else { return false };
        let k = &v.key;
        k.catalog_gen == self.catalog_gen
            && k.favorites_gen == self.favorites_gen
            && k.sort == self.browser.lib_sort
            && k.filter == self.browser.lib_filter
            && k.facets == self.browser.facets
            && k.local_day == local_day_key()
            && k.query == self.browser.query.trim()
            && k.timeline_hash == self.timeline_hash()
    }

    fn catalog_view_actual(&self) -> CatalogKey {
        CatalogKey {
            query: self.browser.query.trim().to_owned(),
            filter: self.browser.lib_filter.clone(),
            facets: self.browser.facets.clone(),
            sort: self.browser.lib_sort,
            catalog_gen: self.catalog_gen,
            favorites_gen: self.favorites_gen,
            timeline_hash: self.timeline_hash(),
            local_day: local_day_key(),
        }
    }

    /// La vista derivada del catálogo (filter → filtro de sección → orden → agrupación), cacheada: se recalcula
    /// solo si cambió la búsqueda, el filtro, el orden, el catálogo (escaneo/altas/bajas), los favoritos, la
    /// línea de tiempo o el día local (los encabezados «Hoy»/«Ayer»). Sin cambios, cada cuadro reusa lo ya
    /// calculado sin recorrer el catálogo ni la línea de tiempo más allá del chequeo de vigencia, y el
    /// `HashSet` de rutas de la línea de tiempo solo se arma cuando hay que reconstruir.
    pub(super) fn catalog_view(&mut self) -> &CatalogView {
        if !self.catalog_view_vigente() {
            let key = self.catalog_view_actual();
            let on_timeline = timeline_paths_of(&self.tracks);
            self.catalog_view = Some(CatalogView::build(&self.catalog, &key, &on_timeline, &self.favorites));
        }
        self.catalog_view.as_ref().unwrap()
    }

    pub(super) fn prune_catalog_selection(&mut self) {
        let visible: HashSet<_> = self.catalog_view().pick_order.iter().cloned().collect();
        self.browser.sel.retain(|p| visible.contains(p));
        if self.browser.anchor.as_ref().is_some_and(|a| !visible.contains(a)) {
            self.browser.anchor = None;
        }
    }

    pub(super) fn clear_shift_anchor(&mut self) {
        self.browser.anchor = None;
    }

    pub(super) fn finish_library_actions(&mut self, actions: Vec<LibraryDo>) {
        let todo: Vec<Do> = actions
            .into_iter()
            .map(|a| match a {
                LibraryDo::Add(p) => Do::Add(p),
                LibraryDo::AddEdit(p) => Do::AddEdit(p),
                LibraryDo::Open(d) => Do::Open(d),
                LibraryDo::Reveal(p) => Do::Reveal(p),
                LibraryDo::Copy(p) => Do::Copy(p),
                LibraryDo::SendDiscord(p) => Do::SendDiscord(p),
                LibraryDo::CopyForDiscord(p) => Do::CopyForDiscord(p),
                LibraryDo::Move(p, d) => Do::Move(p, d),
                LibraryDo::Dialog(d) => Do::Dialog(d),
            })
            .collect();
        self.finish_library_todo(todo);
    }

    pub(super) fn draw_catalog_grid(&mut self, ui: &mut egui::Ui, todo: &mut Vec<LibraryDo>) {
        let cells = self.catalog_view().cells.clone();
        let mut local: Vec<Do> = Vec::new();
        if cells.is_empty() {
            if self.scan_job.is_some() {
                // El primer escaneo sigue en marcha: todavía no se sabe si está vacía.
            } else if !self.browser.has_active_filters() {
                empty_state(ui, Glyph::Film, no_videos(), no_videos_hint());
            } else if filtered_empty_state(ui) {
                self.browser.clear_library_filters();
                self.browser.set_scroll = Some(0.0);
            }
        } else {
            let mut h = DefaultHasher::new();
            self.browser.query.hash(&mut h);
            self.browser.lib_sort.hash(&mut h);
            self.browser.lib_filter.hash(&mut h);
            self.browser.facets.hash(&mut h);
            self.browser.lib_view.hash(&mut h);
            self.library_grid(ui, &mut local, LibGridSource::Catalog, &cells[..], ("lib_catalog", h.finish()));
        }
        for d in local {
            todo.push(match d {
                Do::Add(p) => LibraryDo::Add(p),
                Do::AddEdit(p) => LibraryDo::AddEdit(p),
                Do::Open(p) => LibraryDo::Open(p),
                Do::Reveal(p) => LibraryDo::Reveal(p),
                Do::Copy(p) => LibraryDo::Copy(p),
                Do::SendDiscord(p) => LibraryDo::SendDiscord(p),
                Do::CopyForDiscord(p) => LibraryDo::CopyForDiscord(p),
                Do::Move(p, dir) => LibraryDo::Move(p, dir),
                Do::Dialog(d) => LibraryDo::Dialog(d),
            });
        }
    }

    /// Muestra otra carpeta (None = la de los clips).
    pub(super) fn open_dir(&mut self, dir: Option<PathBuf>) {
        self.browser.dir = dir;
        self.browser.sel.clear();
        self.browser.anchor = None;
        self.browser.set_scroll = Some(0.0);
        self.request_scan();
    }

    /// Lo elegido, en el orden visible de la lista.
    pub(super) fn selected_assets(&mut self) -> Vec<PathBuf> {
        if self.browser.sel.is_empty() {
            return Vec::new();
        }
        if self.view != View::Library {
            let sel = &self.browser.sel;
            return self.assets.iter().map(|a| a.path.clone()).filter(|p| sel.contains(p)).collect();
        }
        // Una sola elegida (el caso común, el del inspector) es O(1): está o no está en lo visible.
        if self.browser.sel.len() == 1 {
            let only = self.browser.sel.iter().next().unwrap().clone();
            return self.catalog_view().by_path.contains_key(&only).then_some(vec![only]).unwrap_or_default();
        }
        let order = self.catalog_view().pick_order.clone();
        let sel = &self.browser.sel;
        order.iter().filter(|p| sel.contains(*p)).cloned().collect()
    }

    /// Suma clips al final de la línea de tiempo y pasa a Editar (no vacía lo que ya había).
    pub(super) fn add_clips_and_edit(&mut self, paths: Vec<PathBuf>) {
        for p in &paths {
            self.add_to_timeline(p);
        }
        self.set_view(super::shell::View::Edit);
    }

    fn finish_library_todo(&mut self, todo: Vec<Do>) {
        for d in todo {
            match d {
                Do::Add(paths) => {
                    for p in paths {
                        self.add_to_timeline(&p);
                    }
                }
                Do::AddEdit(paths) => self.add_clips_and_edit(paths),
                Do::Open(dir) => self.open_dir(dir),
                Do::Reveal(p) => {
                    let _ = std::process::Command::new("explorer").arg(format!("/select,{}", p.display())).spawn();
                }
                Do::Copy(paths) => {
                    let shown = paths.first().cloned().unwrap_or_default();
                    self.set_message(Some(super::export::copy_feedback(crate::clipboard::copy_files(&paths), shown)));
                }
                Do::SendDiscord(path) => self.start_discord_upload(path, true),
                Do::CopyForDiscord(path) => self.copy_for_discord(path),
                Do::Move(paths, dir) => self.move_assets(paths, &dir),
                Do::Dialog(d) => self.browser.dialog = Some(d),
            }
        }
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
                let title_w = ui.painter().layout_no_wrap(title.to_owned(), FontId::new(17.0, bold()), text()).size().x;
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
                        ui.painter().rect_stroke(r.rect.expand(2.0), 8.0, Stroke::new(2.0_f32, accent()));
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
                        let name = ui.add(egui::Label::new(RichText::new(name).family(bold()).size(17.0).color(text())).truncate());
                        // «Volver» y el nombre reciben lo que se arrastra: vuelve a la carpeta de clips. Si se queda un
                        // momento, se abre la biblioteca para soltarlo en otra carpeta.
                        let zone = back.rect.union(name.rect).expand(4.0);
                        let r = ui.interact(zone, ui.id().with("lib_back_drop"), Sense::hover());
                        if dragged.is_some() && r.contains_pointer() {
                            ui.painter().rect_stroke(zone, 8.0, Stroke::new(2.0_f32, accent()));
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
                        ui.add(egui::Label::new(RichText::new(title).family(bold()).size(17.0).color(text())).truncate());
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
                        ui.label(RichText::new(picked).size(13.0).color(muted()));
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
                ui.label(RichText::new(tr!("Esta carpeta está vacía.", "This folder is empty.", "Esta pasta está vazia.")).color(text()));
                let hint = tr!(
                    "Para traer clips, arrastralos desde la biblioteca hasta esta carpeta o usá «Mover a» con el clic derecho.",
                    "To bring clips here, drag them from the library onto this folder or use “Move to” with a right-click.",
                    "Para trazer clipes, arraste-os da biblioteca até esta pasta ou use “Mover para” com o botão direito."
                );
                ui.label(RichText::new(hint).color(muted()));
            } else {
                ui.label(RichText::new(no_videos()).color(text()));
                ui.label(RichText::new(no_videos_hint()).color(muted()));
            }
        } else {
            let nf = if self.browser.dir.is_none() { self.browser.folders.len() } else { 0 };
            let cells = library::panel_grid_cells(nf, self.assets.len());
            self.library_grid(ui, &mut todo, LibGridSource::Panel, &cells, ("lib_panel", 0));
        }
        self.finish_library_todo(todo);
    }

    fn library_grid(
        &mut self,
        ui: &mut egui::Ui,
        todo: &mut Vec<Do>,
        source: LibGridSource,
        cells: &[GridCell],
        scroll_salt: (&str, u64),
    ) {
        let (assets, drag_from) = match source {
            LibGridSource::Panel => (&self.assets, self.browser.dir.clone()),
            LibGridSource::Catalog => (&self.catalog, None),
        };
        let folders_owned = self.browser.folders.clone();
        let folders = &folders_owned;
        let view_kind = match source {
            LibGridSource::Panel => LibView::Grid,
            LibGridSource::Catalog => self.browser.lib_view,
        };
        let grid_w = match source {
            LibGridSource::Panel => ui.available_width(),
            LibGridSource::Catalog => (ui.available_width() - GRID_RIGHT_INSET).max(120.0),
        };
        let (layout, content_h) = match source {
            LibGridSource::Panel => {
                let columns = 2usize;
                let w = ((grid_w - library::GAP * (columns - 1) as f32) / columns as f32).floor();
                let card = egui::vec2(w, (w * 9.0 / 16.0).round() + library::CARD_TEXT_H);
                library::layout_grid(cells, columns, card.x, card.y, library::GAP, PANEL_ROW_GAP)
            }
            LibGridSource::Catalog => library::layout_cells(cells, view_kind, grid_w),
        };
        let asset_slots = library::visible_asset_slots(cells);
        let used: HashSet<&Path> = self.tracks.iter().flat_map(|t| t.clips.iter().map(|p| p.path.as_path())).collect();
        // Clip al que hay que ir (lo pidió la paleta): desplazar hasta su tarjeta.
        let reveal = self.browser.reveal.take();
        let reveal_y = reveal.and_then(|target| {
            cells
                .iter()
                .position(|c| matches!(c, GridCell::Asset(ai) if assets[*ai].path == target))
                .map(|ci| (layout[ci].top() - 12.0).max(0.0))
        });
        let mut sa = egui::ScrollArea::vertical().id_salt(scroll_salt).auto_shrink([false, false]).drag_to_scroll(false);
        if let Some(y) = self.browser.set_scroll.take() {
            sa = sa.vertical_scroll_offset(y);
        } else if let Some(y) = reveal_y {
            sa = sa.vertical_scroll_offset(y);
        }
        let now = std::time::SystemTime::now();
        let off = library::local_offset_secs();
        let today = library::local_day(now, off);
        let yesterday = library::local_day(now - Duration::from_secs(86_400), off);
        let dragged = Dragged::get(ui.ctx());
        let copying: Vec<(PathBuf, f32)> = self.browser.copies.iter().map(|c| (c.from.clone(), f32::from_bits(c.progress.load(Ordering::Relaxed)))).collect();
        let favorites = self.favorites.clone();
        let mut toggle_fav = Vec::new();
        let area = ui.available_rect_before_wrap();
        let bg = ui.interact(area, ui.id().with("lib_bg"), Sense::click_and_drag());
        let b = &mut self.browser;
        let cfg_output = self.cfg.output_dir.clone();
        let pick_selected = |b: &Browser, cells: &[GridCell], assets: &[Asset]| {
            asset_slots
                .iter()
                .filter_map(|&ci| match &cells[ci] {
                    GridCell::Asset(ai) if b.sel.contains(&assets[*ai].path) => Some(assets[*ai].path.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let out = sa.show_viewport(ui, |ui, view| {
            ui.set_height(content_h);
            let origin = ui.max_rect().min;
            let screen = view.translate(origin.to_vec2());
            let pointer = ui.input(|i| i.pointer.interact_pos()).filter(|h| screen.contains(*h));
            let mut over_card = false;
            let view_pad = 80.0;
            let vis_lo = (view.top() - view_pad).max(0.0);
            let vis_hi = view.bottom() + view_pad;
            let mut visible_paths = HashSet::new();
            let mut visible_big = HashSet::new();
            for (ci, rect) in layout.iter().enumerate() {
                if rect.max.y < vis_lo || rect.min.y > vis_hi {
                    continue;
                }
                if let GridCell::Asset(ai) = &cells[ci] {
                    let path = assets[*ai].path.as_path();
                    visible_paths.insert(path);
                    self.loader.want_cover(&assets[*ai].path, (assets[*ai].size, assets[*ai].modified));
                    if view_kind == LibView::Bento && rect.width() >= 400.0 {
                        visible_big.insert(path);
                        self.loader.want_cover_big(&assets[*ai].path, (assets[*ai].size, assets[*ai].modified));
                    }
                    // La tarjeta sólo muestra portada, forma de onda y duración: la tira de miniaturas
                    // queda para el inspector y la línea de tiempo.
                    self.loader.want_wave(&assets[*ai].path);
                }
            }
            self.loader.prune_covers(&visible_paths);
            self.loader.release_big_covers(&visible_big);
            let info = self.loader.info.lock().unwrap();
            for (ci, rect) in layout.iter().enumerate() {
                let rect = rect.translate(origin.to_vec2());
                if rect.max.y < origin.y + vis_lo || rect.min.y > origin.y + vis_hi {
                    continue;
                }
                over_card |= pointer.is_some_and(|h| rect.contains(h));
                match &cells[ci] {
                    GridCell::DayHeader(h) => {
                        let tok = crate::ui::theme::tokens();
                        let interactive = matches!(source, LibGridSource::Catalog);
                        let resp = interactive.then(|| ui.interact(rect, ui.id().with(("day_hdr", h.day)), Sense::click()));
                        let hovered = resp.as_ref().is_some_and(|r| r.hovered());
                        let down = resp.as_ref().is_some_and(|r| r.is_pointer_button_down_on());
                        let date = library::day_heading(h.day, today, yesterday);
                        let meta = format!("· {}", library::day_meta(h));
                        let date_g = one_line(ui.painter(), date, FontId::new(14.0, bold()), (rect.width() - 4.0).max(40.0));
                        let date_w = date_g.size().x;
                        let meta_g = one_line(ui.painter(), meta, FontId::proportional(12.5), (rect.width() - date_w - 14.0).max(0.0));
                        let meta_w = meta_g.size().x;
                        let cy = rect.center().y;
                        let mut shapes = Vec::new();
                        let bg = if down { tok.control_fill } else if hovered { tok.control_hover } else { Color32::TRANSPARENT };
                        if bg != Color32::TRANSPARENT {
                            shapes.push(Shape::rect_filled(rect.shrink2(egui::vec2(0.0, 2.0)), tok.corner_radius_sm.min(6.0), bg));
                        }
                        shapes.push(Shape::galley(Pos2::new(rect.left() + 2.0, cy - date_g.size().y / 2.0), date_g, tok.text_primary));
                        shapes.push(Shape::galley(Pos2::new(rect.left() + 2.0 + date_w + 10.0, cy - meta_g.size().y / 2.0), meta_g, tok.text_faint));
                        if let Some(r) = &resp {
                            let cx = rect.left() + 2.0 + (date_w + 10.0 + meta_w) / 2.0;
                            paint_pressed(ui, Pos2::new(cx, cy), press(ui, r), PRESS_DEPTH, shapes);
                            if r.clone().on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tr!("Ver solo este día", "Show only this day", "Ver só este dia")).clicked() && interactive {
                                b.facets.day = Some(h.day);
                                b.calendar_open = false;
                                b.set_scroll = Some(0.0);
                            }
                        } else {
                            ui.painter().extend(shapes);
                        }
                    }
                    GridCell::Folder(fi) => {
                        let f = &folders[*fi];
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
                            if ui.button(RichText::new(tr!("Eliminar carpeta…", "Delete folder…", "Excluir pasta…")).color(danger())).clicked() {
                                todo.push(Do::Dialog(Dialog::DeleteFolder(f.path.clone())));
                                ui.close_menu();
                            }
                        });
                    }
                    GridCell::Asset(ai) => {
                        let a = &assets[*ai];
                        let look = Look {
                            selected: b.sel.contains(&a.path),
                            used: used.contains(a.path.as_path()),
                            dragged: dragged.as_ref().is_some_and(|d| d.paths.contains(&a.path)),
                            copying: copying.iter().find(|c| c.0 == a.path).map(|c| c.1),
                            favorite: favorites.contains(&a.path),
                        };
                        let (r, add, fav) = match view_kind {
                            LibView::Grid => asset_card(ui, rect, a, info.get(&a.path), look, matches!(source, LibGridSource::Panel)),
                            LibView::List => asset_list_row(ui, rect, a, info.get(&a.path), look),
                            LibView::Bento => asset_bento_tile(ui, rect, a, info.get(&a.path), look),
                        };
                        if fav {
                            toggle_fav.push(a.path.clone());
                        }
                        let slot_pos = asset_slots.iter().position(|&s| s == ci);
                        if r.drag_started() {
                            if !b.sel.contains(&a.path) {
                                b.sel = HashSet::from([a.path.clone()]);
                                b.anchor = Some(a.path.clone());
                            }
                            let thumb = asset_thumb(rect, view_kind).size();
                            r.dnd_set_drag_payload(Dragged {
                                paths: pick_selected(b, cells, assets),
                                from: drag_from.clone(),
                                cover: info.get(&a.path).and_then(|i| i.cover.clone()),
                                size: thumb * (GHOST_W / thumb.x),
                            });
                        }
                        if add {
                            todo.push(Do::Add(if b.sel.contains(&a.path) { pick_selected(b, cells, assets) } else { vec![a.path.clone()] }));
                        } else if r.double_clicked() {
                            if matches!(source, LibGridSource::Catalog) {
                                todo.push(Do::AddEdit(vec![a.path.clone()]));
                            } else {
                                todo.push(Do::Add(vec![a.path.clone()]));
                            }
                        } else if r.clicked() {
                            let m = ui.input(|i| i.modifiers);
                            match (b.anchor.clone(), slot_pos, m.shift) {
                                (Some(anchor), Some(to), true) => {
                                    if let Some(paths) = library::shift_select_paths(&asset_slots, cells, assets, &anchor, to) {
                                        if !m.command {
                                            b.sel.clear();
                                        }
                                        for p in paths {
                                            b.sel.insert(p);
                                        }
                                    }
                                }
                                _ if m.command => {
                                    if !b.sel.remove(&a.path) {
                                        b.sel.insert(a.path.clone());
                                    }
                                    b.anchor = Some(a.path.clone());
                                }
                                _ => {
                                    b.sel = HashSet::from([a.path.clone()]);
                                    b.anchor = Some(a.path.clone());
                                }
                            }
                        }
                        if r.secondary_clicked() && !b.sel.contains(&a.path) {
                            b.sel = HashSet::from([a.path.clone()]);
                            b.anchor = Some(a.path.clone());
                        }
                        let paths = pick_selected(b, cells, assets);
                        let n = paths.len();
                        let imported = paths.iter().filter(|p| assets.iter().any(|a| &a.path == *p && a.imported)).count();
                        r.context_menu(|ui| {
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
                            if n == 1 && ui.button(tr!("Copiar para Discord", "Copy for Discord", "Copiar para o Discord")).clicked() {
                                todo.push(Do::CopyForDiscord(paths[0].clone()));
                                ui.close_menu();
                            }
                            if imported == 0 {
                                ui.menu_button(tr!("Mover a", "Move to", "Mover para"), |ui| {
                                    if drag_from.is_some() && ui.button(tr!("Biblioteca", "Library", "Biblioteca")).clicked() {
                                        todo.push(Do::Move(paths.clone(), cfg_output.clone()));
                                        ui.close_menu();
                                    }
                                    for f in folders.iter().filter(|f| drag_from.as_ref() != Some(&f.path)) {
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
                            if ui.button(RichText::new(del).color(danger())).clicked() {
                                todo.push(Do::Dialog(Dialog::Delete(paths.clone())));
                                ui.close_menu();
                            }
                        });
                    }
                }
            }
            drop(info);

            let edge = |y: f32| ((y - (screen.bottom() - EDGE)).max(0.0) - (screen.top() + EDGE - y).max(0.0)) / EDGE;
            let mut push = 0.0;
            if let (Some(d), Some(h)) = (&dragged, pointer) {
                push = edge(h.y);
                if !over_card && d.from.as_ref() != drag_from.as_ref() {
                    b.target = Some(Target::Dir(drag_from.clone()));
                    if let Some(d) = bg.dnd_release_payload::<Dragged>() {
                        todo.push(Do::Move(d.paths.clone(), drag_from.clone().unwrap_or_else(|| cfg_output.clone())));
                    }
                }
            }
            if bg.drag_started() {
                let start = ui.input(|i| i.pointer.press_origin()).unwrap_or_default() - origin.to_vec2();
                let keep = if ui.input(|i| i.modifiers.command) { b.sel.clone() } else { HashSet::new() };
                b.marquee = Some((start, keep));
            }
            if let (Some((start, keep)), Some(h), true) = (&b.marquee, ui.input(|i| i.pointer.interact_pos()), bg.dragged()) {
                let r = Rect::from_two_pos(*start, h - origin.to_vec2());
                b.sel = keep.clone();
                for (ci, rect) in layout.iter().enumerate() {
                    if rect.intersects(r) {
                        if let GridCell::Asset(ai) = &cells[ci] {
                            b.sel.insert(assets[*ai].path.clone());
                        }
                    }
                }
                marquee(ui.painter(), r.translate(origin.to_vec2()));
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
        for p in toggle_fav {
            self.toggle_favorite(&p);
        }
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
            p.rect_filled(behind, 6.0, control_hover());
            p.rect_stroke(behind, 6.0, Stroke::new(1.0_f32, border()));
        }
        p.rect_filled(r, 6.0, control());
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
        self.browser.sel = if self.view == View::Library {
            self.catalog_view().pick_order.iter().cloned().collect()
        } else {
            self.assets.iter().map(|a| a.path.clone()).collect()
        };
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
        let busy = self.job.as_ref().is_some_and(|j| paths.iter().any(|p| self.is_used(p) || j.sources.iter().any(|s| s == p)));
        if busy {
            let msg = tr!(
                "Esperá a que termine la exportación: ese clip se está usando.",
                "Wait for the export to finish: that clip is in use.",
                "Espere a exportação terminar: esse clipe está em uso."
            );
            self.set_message(Some((false, msg.into(), None)));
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
        let own: Vec<PathBuf> = own.into_iter().filter(|p| p.parent() != Some(dir)).collect();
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
        self.request_scan();
        not_moved(self, &failed);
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
            Ok(Ok(to)) => {
                copied.push((c.from.clone(), to));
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
        self.finish_copies(&copied);
        self.request_scan();
        not_moved(self, &failed);
    }

    /// Copias de importados terminadas (`from` -> `to`): salen de la lista y la estrella de favorito pasa a la
    /// ruta nueva (se guarda y sube `favorites_gen` para que la vista cacheada se entere).
    fn finish_copies(&mut self, copied: &[(PathBuf, PathBuf)]) {
        if !copied.is_empty() {
            let mut fav_changed = false;
            for (from, to) in copied {
                fav_changed |= library::rekey_favorites(&mut self.favorites, from, to);
            }
            if fav_changed {
                library::save_favorites(&self.favorites);
                self.favorites_gen += 1;
            }
            self.imported.retain(|p| !copied.iter().any(|(from, _)| from == p));
            library::save_imported(&self.imported);
        }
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
        self.request_scan();
        if !failed.is_empty() {
            let files = failed.join(", ");
            self.set_message(Some((false, trf!("No se pudo eliminar: {files}", "Couldn't delete: {files}", "Não foi possível excluir: {files}"), None)));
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
                clear_folder_facet(&mut self.browser.facets, dir);
                if self.browser.dir.as_deref() == Some(dir) {
                    self.open_dir(None);
                }
                self.request_scan();
            }
            Err(e) => {
                crate::log::log(&format!("biblioteca: no se pudo eliminar {}: {e}", dir.display()));
                let msg = tr!(
                    "No se pudo eliminar la carpeta: algo de adentro está abierto en otro programa.",
                    "Couldn't delete the folder: something inside is open in another program.",
                    "Não foi possível excluir a pasta: algo dentro dela está aberto em outro programa."
                );
                self.set_message(Some((false, msg.into(), None)));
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
                remap_folder_facet(&mut self.browser.facets, &from, &to);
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
        self.request_scan();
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
                            ui.label(RichText::new(e.as_str()).size(12.5).color(danger()));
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

/// Estado vacío con filtros activos: explica y ofrece «Limpiar filtros».
fn filtered_empty_state(ui: &mut egui::Ui) -> bool {
    const DISC: f32 = 64.0;
    let mut clear = false;
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() * 0.24).max(24.0));
        let (r, _) = ui.allocate_exact_size(Vec2::splat(DISC), Sense::hover());
        let rounding = crate::ui::theme::tokens().pill_radius.min(DISC / 2.0);
        ui.painter().rect_filled(r, rounding, control());
        ui.painter().extend(glyph(Glyph::Film, r.center(), 24.0, icon()));
        ui.add_space(6.0);
        ui.label(RichText::new(tr!("Ningún video coincide.", "No videos match.", "Nenhum vídeo corresponde.")).family(bold()).size(16.0).color(text()));
        ui.set_max_width(ui.available_width().min(420.0));
        ui.label(
            RichText::new(tr!(
                "Probá con otra búsqueda o quitando algún filtro.",
                "Try another search or clear a filter.",
                "Tente outra busca ou remova algum filtro."
            ))
            .size(13.0)
            .color(muted()),
        );
        ui.add_space(10.0);
        if button_sized(ui, tr!("Limpiar filtros", "Clear filters", "Limpar filtros"), Kind::Secondary, Vec2::ZERO).clicked() {
            clear = true;
        }
    });
    clear
}

fn add_label() -> &'static str {
    tr!("Agregar a la línea de tiempo", "Add to the timeline", "Adicionar à linha do tempo")
}

fn new_folder() -> &'static str {
    tr!("Carpeta nueva", "New folder", "Nova pasta")
}

/// "No se pudo mover: …" con los videos que fallaron, si alguno falló.
fn not_moved(app: &mut super::EditorApp, failed: &[String]) {
    if !failed.is_empty() {
        let files = failed.join(", ");
        app.set_message(Some((false, trf!("No se pudo mover: {files}", "Couldn't move: {files}", "Não foi possível mover: {files}"), None)));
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
                ui.add(egui::Label::new(RichText::new(l).color(muted())).wrap());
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

#[cfg(test)]
mod catalog_view_tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    fn asset(i: usize, dir: &str) -> Asset {
        Asset {
            path: PathBuf::from(format!("{dir}/clip_{i:03}.mp4")),
            title: format!("Clip {i:03} de prueba"),
            size: 1_000,
            modified: SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000 + i as u64 * 600),
            imported: false,
            game: None,
            kind: library::ClipKind::Clip,
            export_only: false,
        }
    }

    fn paths(v: &CatalogView) -> Vec<String> {
        v.pick_order.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect()
    }

    fn key(query: &str, filter: library::LibFilter, sort: library::LibSort, cat: u64, fav: u64, tl: u64) -> CatalogKey {
        key_facets(query, filter, library::Facets::default(), sort, cat, fav, tl)
    }

    fn key_facets(
        query: &str,
        filter: library::LibFilter,
        facets: library::Facets,
        sort: library::LibSort,
        cat: u64,
        fav: u64,
        tl: u64,
    ) -> CatalogKey {
        key_day(query, filter, facets, sort, cat, fav, tl, 20_261_230)
    }

    #[allow(clippy::too_many_arguments)]
    fn key_day(
        query: &str,
        filter: library::LibFilter,
        facets: library::Facets,
        sort: library::LibSort,
        cat: u64,
        fav: u64,
        tl: u64,
        day: i64,
    ) -> CatalogKey {
        CatalogKey {
            query: query.into(),
            filter,
            facets,
            sort,
            catalog_gen: cat,
            favorites_gen: fav,
            timeline_hash: tl,
            local_day: day,
        }
    }

    fn catalog() -> Vec<Asset> {
        vec![asset(0, "C:/c"), asset(1, "C:/c"), asset(2, "C:/c/dia2")]
    }

    #[test]
    fn filtra_ordena_y_cuenta_carpetas() {
        let cat = catalog();
        let tl = HashSet::new();
        let fav = HashSet::new();
        let k = key("", library::LibFilter::All, library::LibSort::TitleAsc, 1, 0, 0);
        let v = CatalogView::build(&cat, &k, &tl, &fav);
        // Orden por título: 000, 001, 002.
        assert_eq!(paths(&v), vec!["clip_000.mp4", "clip_001.mp4", "clip_002.mp4"]);
        // Contadores por carpeta, sin releer el catálogo por carpeta.
        assert_eq!(v.folder_counts[&PathBuf::from("C:/c")], 2);
        assert_eq!(v.folder_counts[&PathBuf::from("C:/c/dia2")], 1);
        // Título sin mayúsculas: la búsqueda no distingue; y el contador de carpeta aplica la búsqueda.
        let k = key("CLIP 001", library::LibFilter::All, library::LibSort::TitleAsc, 1, 0, 0);
        let v = CatalogView::build(&cat, &k, &tl, &fav);
        assert_eq!(paths(&v), vec!["clip_001.mp4"]);
        assert_eq!(v.folder_counts[&PathBuf::from("C:/c")], 1);
        assert!(!v.folder_counts.contains_key(&PathBuf::from("C:/c/dia2")));
        // Con espacios de más, la búsqueda es la misma recortada.
        let k1 = key("clip 001", library::LibFilter::All, library::LibSort::TitleAsc, 1, 0, 0);
        let k2 = key("  clip 001  ", library::LibFilter::All, library::LibSort::TitleAsc, 1, 0, 0);
        let con_espacios = CatalogView::build(&cat, &k2, &tl, &fav);
        assert_eq!(CatalogView::build(&cat, &k1, &tl, &fav).pick_order, con_espacios.pick_order);
    }

    /// La biblioteca se dibuja vacía mientras el escaneo del arranque vuela: al llegar, tiene que mostrar los clips.
    #[test]
    fn el_escaneo_reemplaza_la_vista_vacia() {
        fn view<'a>(cache: &'a mut Option<CatalogView>, catalog: &[Asset], gen: u64) -> &'a CatalogView {
            let k = key("", library::LibFilter::All, library::LibSort::ModifiedDesc, gen, 0, 0);
            CatalogView::cached(cache, k, |k| CatalogView::build(catalog, k, &HashSet::new(), &HashSet::new()))
        }
        let (mut assets, mut gen, mut cache) = (Vec::new(), 0, None);
        assert!(view(&mut cache, &assets, gen).cells.is_empty());
        replace_catalog(&mut assets, &mut gen, catalog());
        let v = view(&mut cache, &assets, gen);
        assert_eq!(library::visible_asset_slots(&v.cells).len(), 3);
        assert_eq!(v.pick_order.len(), 3);
        // Y al revés: si un escaneo posterior no encuentra nada, la vista queda vacía.
        replace_catalog(&mut assets, &mut gen, Vec::new());
        assert!(view(&mut cache, &assets, gen).cells.is_empty());
    }

    #[test]
    fn filtra_por_favoritos_editados_y_carpeta() {
        let cat = catalog();
        let tl = HashSet::from([PathBuf::from("C:/c/clip_001.mp4")]);
        let fav = HashSet::from([PathBuf::from("C:/c/dia2/clip_002.mp4")]);
        let k = key("", library::LibFilter::Edited, library::LibSort::TitleAsc, 1, 0, 0);
        assert_eq!(paths(&CatalogView::build(&cat, &k, &tl, &fav)), vec!["clip_001.mp4"]);
        let k = key_facets(
            "",
            library::LibFilter::All,
            library::Facets { favorites: true, ..Default::default() },
            library::LibSort::TitleAsc,
            1,
            0,
            0,
        );
        assert_eq!(paths(&CatalogView::build(&cat, &k, &tl, &fav)), vec!["clip_002.mp4"]);
        let k = key_facets(
            "",
            library::LibFilter::All,
            library::Facets { folder: Some(PathBuf::from("C:/c")), ..Default::default() },
            library::LibSort::TitleAsc,
            1,
            0,
            0,
        );
        assert_eq!(paths(&CatalogView::build(&cat, &k, &tl, &fav)), vec!["clip_000.mp4", "clip_001.mp4"]);
        // La línea de tiempo cambió (otro hash): la clave se invalida.
        let tl2 = HashSet::from([PathBuf::from("C:/c/clip_000.mp4")]);
        let k2 = key("", library::LibFilter::Edited, library::LibSort::TitleAsc, 1, 0, 7);
        let v = CatalogView::build(&cat, &k2, &tl2, &fav);
        assert_eq!(paths(&v), vec!["clip_000.mp4"]);
    }

    #[test]
    fn agrupa_por_dia_con_orden_de_fecha() {
        let cat = catalog();
        let tl = HashSet::new();
        let fav = HashSet::new();
        let k = key("", library::LibFilter::All, library::LibSort::ModifiedDesc, 1, 0, 0);
        let v = CatalogView::build(&cat, &k, &tl, &fav);
        // De más nuevo a más viejo, con encabezados de día.
        assert_eq!(paths(&v), vec!["clip_002.mp4", "clip_001.mp4", "clip_000.mp4"]);
        assert!(v.cells.iter().any(|c| matches!(c, GridCell::DayHeader(_))));
        // Encabezados aparte, la cantidad de slots es la del catálogo.
        assert_eq!(library::visible_asset_slots(&v.cells).len(), 3);
    }

    #[test]
    fn la_clave_invalida_por_cada_campo() {
        let f = library::Facets::default();
        let base = key_facets("", library::LibFilter::All, f.clone(), library::LibSort::TitleAsc, 1, 1, 1);
        assert_eq!(base, key_facets("", library::LibFilter::All, f.clone(), library::LibSort::TitleAsc, 1, 1, 1));
        assert_ne!(base, key_facets("x", library::LibFilter::All, f.clone(), library::LibSort::TitleAsc, 1, 1, 1));
        assert_ne!(base, key_facets("", library::LibFilter::Clips, f.clone(), library::LibSort::TitleAsc, 1, 1, 1));
        assert_ne!(base, key_facets("", library::LibFilter::Exported, f.clone(), library::LibSort::TitleAsc, 1, 1, 1));
        assert_ne!(base, key_facets("", library::LibFilter::All, f.clone(), library::LibSort::TitleDesc, 1, 1, 1));
        assert_ne!(base, key_facets("", library::LibFilter::All, f.clone(), library::LibSort::TitleAsc, 2, 1, 1));
        assert_ne!(base, key_facets("", library::LibFilter::All, f.clone(), library::LibSort::TitleAsc, 1, 2, 1));
        assert_ne!(base, key_facets("", library::LibFilter::All, f.clone(), library::LibSort::TitleAsc, 1, 1, 2));
        // Cada filtro combinable entra en la clave.
        let with = |facets: library::Facets| key_facets("", library::LibFilter::All, facets, library::LibSort::TitleAsc, 1, 1, 1);
        assert_ne!(base, with(library::Facets { folder: Some(PathBuf::from("C:/c")), ..Default::default() }));
        assert_ne!(base, with(library::Facets { game: library::GameSel::NoGame, ..Default::default() }));
        assert_ne!(base, with(library::Facets { game: library::GameSel::Game("valorant".into()), ..Default::default() }));
        assert_ne!(base, with(library::Facets { favorites: true, ..Default::default() }));
        assert_ne!(base, with(library::Facets { day: Some((2026, 12, 30)), ..Default::default() }));
        // Cambia el día local (cruzó medianoche o la zona): los encabezados «Hoy»/«Ayer» quedan viejos.
        assert_ne!(base, key_day("", library::LibFilter::All, f.clone(), library::LibSort::TitleAsc, 1, 1, 1, 20_261_231));
        // La vista cacheada no se recalcula si la clave no cambió.
        let cat = catalog();
        let tl = HashSet::new();
        let fav = HashSet::new();
        let mut cache = None;
        let mut builds = 0;
        for _ in 0..3 {
            let k = key_facets("", library::LibFilter::All, f.clone(), library::LibSort::TitleAsc, 1, 1, 1);
            CatalogView::cached(&mut cache, k, |k| {
                builds += 1;
                CatalogView::build(&cat, k, &tl, &fav)
            });
        }
        assert_eq!(builds, 1);
        let k = key_facets("", library::LibFilter::All, library::Facets { favorites: true, ..Default::default() }, library::LibSort::TitleAsc, 1, 1, 1);
        CatalogView::cached(&mut cache, k, |k| {
            builds += 1;
            CatalogView::build(&cat, k, &tl, &fav)
        });
        assert_eq!(builds, 2);
    }

    #[test]
    fn los_contadores_del_sidebar_se_cachean_con_la_clave() {
        // Tipos, editados y favoritos: salen de la vista cacheada, sin recorrer el catálogo por cuadro.
        let mut cat = catalog(); // 3 clips, 0 importados
        let tl = HashSet::from([PathBuf::from("C:/c/clip_001.mp4")]);
        let mut fav = HashSet::from([PathBuf::from("C:/c/dia2/clip_002.mp4")]);
        let k = key("", library::LibFilter::All, library::LibSort::TitleAsc, 1, 0, 5);
        let v = CatalogView::build(&cat, &k, &tl, &fav);
        assert_eq!(v.filter_counts, FilterCounts { all: 3, clips: 3, imported: 0, exported: 0, edited: 1, favorites: 1 });
        // Alta de un importado (catálogo cambió): suben «todos» e «importados».
        let mut nuevo = asset(3, "C:/c");
        nuevo.imported = true;
        nuevo.kind = library::ClipKind::Imported;
        cat.push(nuevo);
        let k = key("", library::LibFilter::All, library::LibSort::TitleAsc, 2, 0, 5);
        let c = CatalogView::build(&cat, &k, &tl, &fav).filter_counts;
        assert_eq!(c, FilterCounts { all: 4, clips: 3, imported: 1, exported: 0, edited: 1, favorites: 1 });
        // Favorito nuevo (favoritos cambió): sube «favoritos».
        fav.insert(PathBuf::from("C:/c/clip_000.mp4"));
        let k = key("", library::LibFilter::All, library::LibSort::TitleAsc, 2, 1, 5);
        let c = CatalogView::build(&cat, &k, &tl, &fav).filter_counts;
        assert_eq!(c, FilterCounts { all: 4, clips: 3, imported: 1, exported: 0, edited: 1, favorites: 2 });
        // La línea de tiempo cambió (otro hash): cambia «editados».
        let tl2 = HashSet::from([PathBuf::from("C:/c/clip_003.mp4")]);
        let k = key("", library::LibFilter::All, library::LibSort::TitleAsc, 2, 1, 7);
        assert_eq!(CatalogView::build(&cat, &k, &tl2, &fav).filter_counts.edited, 1);
        let tl3 = HashSet::from([PathBuf::from("C:/c/clip_000.mp4"), PathBuf::from("C:/c/clip_001.mp4")]);
        let c = CatalogView::build(&cat, &k, &tl3, &fav).filter_counts;
        assert_eq!(c, FilterCounts { all: 4, clips: 3, imported: 1, exported: 0, edited: 2, favorites: 2 });
    }

    fn facet_catalog() -> (Vec<Asset>, HashSet<PathBuf>, HashSet<PathBuf>) {
        let mut a0 = asset(0, "C:/c");
        a0.game = Some("VALORANT".into());
        let mut a1 = asset(1, "C:/c");
        a1.game = Some("VALORANT".into());
        let mut a2 = asset(2, "C:/c/dia2");
        a2.game = Some("Fortnite".into());
        let a3 = Asset {
            path: PathBuf::from("C:/ext/importado.mp4"),
            title: "Importado".into(),
            size: 1_000,
            modified: SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000),
            imported: true,
            game: None,
            kind: library::ClipKind::Imported,
            export_only: false,
        };
        let a4 = Asset {
            path: PathBuf::from("C:/c/ClipEz_edit_x.mp4"),
            title: "Exportado".into(),
            size: 1_000,
            modified: SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000),
            imported: false,
            game: None,
            kind: library::ClipKind::Exported,
            export_only: false,
        };
        let tl = HashSet::from([PathBuf::from("C:/c/clip_001.mp4")]);
        let fav = HashSet::from([PathBuf::from("C:/c/clip_000.mp4"), PathBuf::from("C:/c/dia2/clip_002.mp4")]);
        (vec![a0, a1, a2, a3, a4], tl, fav)
    }

    #[test]
    fn contadores_aplican_los_demas_filtros_menos_el_propio() {
        let (cat, tl, fav) = facet_catalog();
        let def = library::Facets::default();
        let v = |filter: library::LibFilter, facets: library::Facets, query: &str| {
            let k = key_facets(query, filter, facets, library::LibSort::TitleAsc, 1, 0, 0);
            CatalogView::build(&cat, &k, &tl, &fav)
        };
        // Todos los filtros apagados.
        let all = v(library::LibFilter::All, def.clone(), "");
        assert_eq!(paths(&all).len(), 5);
        assert_eq!(all.filter_counts, FilterCounts { all: 5, clips: 3, imported: 1, exported: 1, edited: 1, favorites: 2 });
        assert_eq!(all.game_counts.any, 5);
        assert_eq!(all.game_counts.no_game, 2);
        let games: Vec<(&str, usize)> = all.game_counts.games.iter().map(|g| (g.name.as_str(), g.count)).collect();
        assert_eq!(games, vec![("VALORANT", 2), ("Fortnite", 1)]);
        assert_eq!(all.folder_counts[&PathBuf::from("C:/c")], 3);
        assert_eq!(all.folder_counts[&PathBuf::from("C:/c/dia2")], 1);
        assert_eq!(all.folder_counts[&PathBuf::from("C:/ext")], 1);

        // Tipo Importado: el grupo de tipos no cambia; favoritos, juegos y carpetas aplican el tipo.
        let imp = v(library::LibFilter::Imported, def.clone(), "");
        assert_eq!(paths(&imp), vec!["importado.mp4"]);
        assert_eq!(imp.filter_counts, FilterCounts { all: 5, clips: 3, imported: 1, exported: 1, edited: 1, favorites: 0 });
        assert_eq!(imp.game_counts.any, 1);
        assert_eq!(imp.game_counts.no_game, 1);
        assert!(imp.game_counts.games.iter().all(|g| g.count == 0));
        assert_eq!(imp.folder_counts.len(), 1);
        assert_eq!(imp.folder_counts[&PathBuf::from("C:/ext")], 1);

        // Favoritos activo: tipos, juegos y carpetas aplican favoritos; el contador de favoritos no.
        let fav_on = v(library::LibFilter::All, library::Facets { favorites: true, ..Default::default() }, "");
        assert_eq!(paths(&fav_on), vec!["clip_000.mp4", "clip_002.mp4"]);
        assert_eq!(fav_on.filter_counts, FilterCounts { all: 2, clips: 2, imported: 0, exported: 0, edited: 0, favorites: 2 });
        assert_eq!(fav_on.game_counts.any, 2);
        assert_eq!(fav_on.game_counts.no_game, 0);
        assert!(fav_on.game_counts.games.iter().any(|g| g.name == "VALORANT" && g.count == 1));
        assert!(fav_on.game_counts.games.iter().any(|g| g.name == "Fortnite" && g.count == 1));
        assert_eq!(fav_on.folder_counts[&PathBuf::from("C:/c")], 1);
        assert_eq!(fav_on.folder_counts[&PathBuf::from("C:/c/dia2")], 1);

        // Juego VALORANT: tipos, favoritos y carpetas aplican el juego; los juegos no.
        let val = v(library::LibFilter::All, library::Facets { game: library::GameSel::Game("valorant".into()), ..Default::default() }, "");
        assert_eq!(paths(&val), vec!["clip_000.mp4", "clip_001.mp4"]);
        assert_eq!(val.filter_counts, FilterCounts { all: 2, clips: 2, imported: 0, exported: 0, edited: 1, favorites: 1 });
        assert_eq!(val.game_counts.any, 5);
        assert_eq!(val.game_counts.no_game, 2);
        assert!(val.game_counts.games.iter().any(|g| g.name == "VALORANT" && g.count == 2));
        assert!(val.game_counts.games.iter().any(|g| g.name == "Fortnite" && g.count == 1));
        assert_eq!(val.folder_counts[&PathBuf::from("C:/c")], 2);
        assert!(!val.folder_counts.contains_key(&PathBuf::from("C:/c/dia2")));

        // Carpeta C:/c: tipos, favoritos y juegos aplican la carpeta; las carpetas no.
        let fold = v(library::LibFilter::All, library::Facets { folder: Some(PathBuf::from("C:/c")), ..Default::default() }, "");
        assert_eq!(paths(&fold), vec!["clip_000.mp4", "clip_001.mp4", "ClipEz_edit_x.mp4"]);
        assert_eq!(fold.filter_counts, FilterCounts { all: 3, clips: 2, imported: 0, exported: 1, edited: 1, favorites: 1 });
        assert_eq!(fold.game_counts.any, 3);
        assert_eq!(fold.game_counts.no_game, 1);
        assert_eq!(fold.folder_counts[&PathBuf::from("C:/c")], 3);
        assert_eq!(fold.folder_counts[&PathBuf::from("C:/c/dia2")], 1);
        assert_eq!(fold.folder_counts[&PathBuf::from("C:/ext")], 1);

        // Juego + favoritos + texto + tipo se combinan.
        let combo = v(
            library::LibFilter::Clips,
            library::Facets { game: library::GameSel::Game("valorant".into()), favorites: true, ..Default::default() },
            "clip_000",
        );
        assert_eq!(paths(&combo), vec!["clip_000.mp4"]);
        assert_eq!(combo.filter_counts, FilterCounts { all: 1, clips: 1, imported: 0, exported: 0, edited: 0, favorites: 1 });
        assert_eq!(combo.game_counts.any, 1);
        assert_eq!(combo.folder_counts[&PathBuf::from("C:/c")], 1);
        let combo2 = v(
            library::LibFilter::All,
            library::Facets { game: library::GameSel::NoGame, favorites: true, ..Default::default() },
            "importado",
        );
        assert!(paths(&combo2).is_empty());
    }

    #[test]
    fn el_hash_de_la_linea_cambia_al_agregar_o_quitar_rutas() {
        let a = std::path::Path::new("C:/c/clip_000.mp4");
        let b = std::path::Path::new("C:/c/clip_001.mp4");
        let vacio = timeline_hash_of(&[]);
        let con_a = timeline_hash_of(&[a]);
        // Agregar una ruta cambia el hash; quitarla vuelve al anterior.
        assert_ne!(vacio, con_a);
        // Duplicar una ruta también cambia el hash (multiconjunto: la clave no confunde la línea vacía con
        // una que repite el mismo clip). Antes se colapsaban con dedup; era más caro y dejaba la clave
        // ciega a ese caso.
        assert_ne!(con_a, timeline_hash_of(&[a, a]));
        assert_ne!(con_a, timeline_hash_of(&[a, b]));
        // El orden no importa: el mismo conjunto da el mismo hash.
        assert_eq!(timeline_hash_of(&[a, b]), timeline_hash_of(&[b, a]));
        assert_eq!(timeline_hash_of(&[a, a, b]), timeline_hash_of(&[b, a, a]));
    }

    #[test]
    fn el_dia_local_empaqueta_distinto_ante_cambio_de_dia() {
        assert_eq!(pack_local_day((2026, 12, 30)), 20_261_230);
        // Medianoche: pasa de un día al siguiente (y de año, al 1 de enero).
        assert_ne!(pack_local_day((2026, 12, 30)), pack_local_day((2026, 12, 31)));
        assert_ne!(pack_local_day((2026, 12, 31)), pack_local_day((2027, 1, 1)));
        // El día de ahora es coherente con el empaquetado (después de 1970-01-01).
        assert!(local_day_key() > 19_700_101);
    }

    #[test]
    fn baja_del_catalogo_invalida_por_version() {
        let cat = catalog();
        let tl = HashSet::new();
        let fav = HashSet::new();
        let k1 = key("", library::LibFilter::All, library::LibSort::TitleAsc, 1, 0, 0);
        let v1 = CatalogView::build(&cat, &k1, &tl, &fav);
        assert_eq!(paths(&v1).len(), 3);
        // Se borra un clip y el escaneo sube la versión: la vista nueva lo deja afuera.
        let cat2: Vec<Asset> = cat.into_iter().filter(|a| !a.path.ends_with("clip_000.mp4")).collect();
        let k2 = key("", library::LibFilter::All, library::LibSort::TitleAsc, 2, 0, 0);
        let v2 = CatalogView::build(&cat2, &k2, &tl, &fav);
        assert_eq!(paths(&v2), vec!["clip_001.mp4", "clip_002.mp4"]);
        assert_ne!(v1.key, v2.key);
    }

    #[test]
    fn exportados_del_catalogo_solo_salen_en_su_filtro() {
        let mut cat = catalog();
        let mut exp = asset(9, "C:/c/Exportados");
        exp.kind = library::ClipKind::Exported;
        exp.export_only = true;
        cat.push(exp);
        let tl = HashSet::new();
        let fav = HashSet::new();
        let all = CatalogView::build(&cat, &key("", library::LibFilter::All, library::LibSort::TitleAsc, 1, 0, 0), &tl, &fav);
        assert_eq!(paths(&all), vec!["clip_000.mp4", "clip_001.mp4", "clip_002.mp4"]);
        assert_eq!(all.filter_counts, FilterCounts { all: 3, clips: 3, imported: 0, exported: 1, edited: 0, favorites: 0 });
        for f in [library::LibFilter::Clips, library::LibFilter::Imported, library::LibFilter::Edited] {
            let p = paths(&CatalogView::build(&cat, &key("", f.clone(), library::LibSort::TitleAsc, 1, 0, 0), &tl, &fav));
            assert!(!p.iter().any(|n| n == "clip_009.mp4"), "el exportado no debe salir en {f:?}");
        }
        assert_eq!(
            paths(&CatalogView::build(&cat, &key("", library::LibFilter::Clips, library::LibSort::TitleAsc, 1, 0, 0), &tl, &fav)),
            vec!["clip_000.mp4", "clip_001.mp4", "clip_002.mp4"]
        );
        assert!(paths(&CatalogView::build(&cat, &key("", library::LibFilter::Imported, library::LibSort::TitleAsc, 1, 0, 0), &tl, &fav)).is_empty());
        assert!(paths(&CatalogView::build(&cat, &key("", library::LibFilter::Edited, library::LibSort::TitleAsc, 1, 0, 0), &tl, &fav)).is_empty());
        let exported = CatalogView::build(&cat, &key("", library::LibFilter::Exported, library::LibSort::TitleAsc, 1, 0, 0), &tl, &fav);
        assert_eq!(paths(&exported), vec!["clip_009.mp4"]);
        assert_eq!(exported.filter_counts, FilterCounts { all: 3, clips: 3, imported: 0, exported: 1, edited: 0, favorites: 0 });
    }

    #[test]
    fn filtro_de_carpeta_se_remap_al_renombrar_y_se_limpia_al_borrar() {
        let mut facets = library::Facets { folder: Some(PathBuf::from("C:/c/Vieja")), ..Default::default() };
        remap_folder_facet(&mut facets, Path::new("C:/c/Vieja"), Path::new("C:/c/Nueva"));
        assert_eq!(facets.folder.as_deref(), Some(Path::new("C:/c/Nueva")));
        // Otra carpeta distinta no toca el filtro.
        remap_folder_facet(&mut facets, Path::new("C:/c/Otra"), Path::new("C:/c/X"));
        assert_eq!(facets.folder.as_deref(), Some(Path::new("C:/c/Nueva")));
        clear_folder_facet(&mut facets, Path::new("C:/c/Nueva"));
        assert_eq!(facets.folder, None);
    }

    #[test]
    fn mover_importado_favorito_conserva_estrella() {
        let root = std::env::temp_dir().join(format!("clippy-copy-fav-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dest = root.join("Destino");
        std::fs::create_dir_all(&dest).unwrap();
        let src = root.join("importado.mp4");
        std::fs::write(&src, b"x").unwrap();
        let mut app = EditorApp::new(egui::Context::default(), None);
        #[cfg(feature = "devtools")]
        app.wait_scan();
        app.favorites.clear();
        app.favorites.insert(src.clone());
        app.imported = vec![src.clone()];
        library::save_imported(&app.imported);
        library::save_favorites(&app.favorites);
        let gen = app.favorites_gen;
        app.copy_imported(src.clone(), &dest);
        let start = Instant::now();
        while !app.browser.copies.is_empty() && start.elapsed() < Duration::from_secs(10) {
            app.poll_copies();
            if !app.browser.copies.is_empty() {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        assert!(app.browser.copies.is_empty());
        let to = dest.join("importado.mp4");
        assert!(to.exists());
        assert!(!app.imported.contains(&src));
        assert!(!app.favorites.contains(&src));
        assert!(app.favorites.contains(&to));
        assert!(app.favorites_gen > gen);
        let _ = std::fs::remove_dir_all(&root);
    }
}
