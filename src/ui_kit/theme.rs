//! Estilo compartido (blanco y negro) y widgets propios para ajustes y editor.
//! Los botones se dibujan a mano para que el texto quede siempre centrado.

use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::text::{LayoutJob, TextWrapping};
use eframe::egui::{self, Align, Color32, CursorIcon, FontFamily, FontId, Galley, Layout, Margin, Pos2, Rect, RichText, Sense, Shape, Stroke, TextStyle, Vec2};
use eframe::egui::emath::TSTransform;

use crate::i18n::tr;
use crate::ui::theme::{COLUMN_GAP, CONTROL_HEIGHT, ROW_GAP};

/// Colores semánticos del tema oscuro (Clippy solo usa este tema hasta la fase de tema claro).
pub mod colors {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::RwLock;

    use eframe::egui::Color32;

    use crate::ui::theme as design;

    pub mod dark {
        pub const MUTED: (u8, u8, u8) = (172, 177, 198);
        pub const LINE: (u8, u8, u8) = (44, 46, 56);
        pub const BORDER: (u8, u8, u8) = (72, 76, 92);
    }

    fn solid(c: Color32) -> Color32 {
        let [r, g, b, _] = c.to_srgba_unmultiplied();
        Color32::from_rgb(r, g, b)
    }

    fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
        let (a, b) = (solid(a), solid(b));
        let t = t.clamp(0.0, 1.0);
        let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round().clamp(0.0, 255.0) as u8;
        Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
    }

    fn alpha(c: Color32, a: f32) -> Color32 {
        let [r, g, b, _] = c.to_srgba_unmultiplied();
        Color32::from_rgba_unmultiplied(r, g, b, (a.clamp(0.0, 1.0) * 255.0).round() as u8)
    }

    /// Multiplica el alfa que ya trae `c`, sin cambiarle el color ni volverlo opaco.
    fn scale_alpha(c: Color32, factor: f32) -> Color32 {
        let [r, g, b, a] = c.to_srgba_unmultiplied();
        Color32::from_rgba_unmultiplied(r, g, b, (a as f32 * factor.clamp(0.0, 1.0)).round() as u8)
    }

    #[derive(Clone, Copy)]
    struct UiPalette {
        card: Color32,
        keycap_body: Color32,
        keycap_face_lo: Color32,
        keycap_face_hi: Color32,
        keycap_edge_lo: Color32,
        keycap_edge_hi: Color32,
        line: Color32,
        control: Color32,
        control_hover: Color32,
        text: Color32,
        muted: Color32,
        faint: Color32,
        strong: Color32,
        on_strong: Color32,
        accent: Color32,
        live: Color32,
        warn: Color32,
        danger: Color32,
        danger_border: Color32,
        danger_hover_bg: Color32,
        danger_pressed_bg: Color32,
        danger_fg: Color32,
        selection: Color32,
        border: Color32,
        icon: Color32,
        primary_hover: Color32,
        btn_disabled_strong_bg: Color32,
        btn_disabled_strong_fg: Color32,
        btn_disabled_bg: Color32,
        btn_disabled_fg: Color32,
        secondary_pressed: Color32,
    }

    impl UiPalette {
        fn from_tokens(t: design::ThemeTokens) -> Self {
            let dark = t.dark;
            let canvas = t.bg_canvas;
            let on_strong = if dark { Color32::from_rgb(12, 12, 16) } else { Color32::from_rgb(250, 250, 252) };
            Self {
                card: t.card_fill,
                keycap_body: t.keycap_body,
                keycap_face_lo: t.keycap_face_lo,
                keycap_face_hi: t.keycap_face_hi,
                keycap_edge_lo: t.keycap_edge_lo,
                keycap_edge_hi: t.keycap_edge_hi,
                line: t.panel_stroke_bottom,
                control: t.control_fill,
                control_hover: t.control_hover,
                text: t.text_primary,
                muted: t.text_muted,
                faint: t.text_faint,
                strong: t.text_primary,
                on_strong,
                accent: t.accent,
                live: t.live,
                warn: t.warning,
                danger: t.danger,
                danger_border: alpha(t.danger, if dark { 0.55 } else { 0.40 }),
                danger_hover_bg: mix(t.danger, canvas, if dark { 0.72 } else { 0.86 }),
                danger_pressed_bg: mix(t.danger, canvas, if dark { 0.58 } else { 0.78 }),
                danger_fg: if dark { mix(t.danger, Color32::WHITE, 0.18) } else { t.danger },
                selection: t.selection,
                border: t.panel_stroke_top,
                icon: t.icon,
                primary_hover: t.accent_hover,
                btn_disabled_strong_bg: mix(t.accent, canvas, if dark { 0.72 } else { 0.82 }),
                btn_disabled_strong_fg: mix(t.text_muted, t.text_primary, 0.12),
                btn_disabled_bg: scale_alpha(t.control_fill, 0.70),
                btn_disabled_fg: mix(t.text_muted, t.text_primary, 0.12),
                secondary_pressed: match t.finish {
                    design::SurfaceFinish::Classic | design::SurfaceFinish::Brutalist => mix(t.control_hover, t.accent, 0.12),
                    _ => {
                        // En glass, control_hover es blanco/negro translúcido: mezclar sin cuidado
                        // lo volvía opaco y blanco sólido. Mantenemos un tinte translúcido sutil.
                        let rgb = mix(t.control_hover, t.accent, 0.18);
                        let [r, g, b, _] = rgb.to_srgba_unmultiplied();
                        let base_a = t.control_hover.to_srgba_unmultiplied()[3] as f32 / 255.0;
                        let a = (base_a * 1.45).clamp(0.06, 0.24);
                        Color32::from_rgba_unmultiplied(r, g, b, (a * 255.0).round() as u8)
                    }
                },
            }
        }
    }

    static PALETTE: RwLock<Option<UiPalette>> = RwLock::new(None);
    static UI_LIGHT: AtomicBool = AtomicBool::new(false);

    pub(crate) fn set_ui_palette(light: bool) {
        UI_LIGHT.store(light, Ordering::Relaxed);
        if let Ok(mut p) = PALETTE.write() {
            *p = Some(UiPalette::from_tokens(design::tokens()));
        }
    }

    pub(crate) fn ui_is_light() -> bool {
        UI_LIGHT.load(Ordering::Relaxed)
    }

    fn with<R>(f: impl FnOnce(&UiPalette) -> R) -> R {
        if let Ok(p) = PALETTE.read() {
            if let Some(p) = *p {
                return f(&p);
            }
        }
        let fallback = UiPalette::from_tokens(design::tokens());
        f(&fallback)
    }

    #[cfg_attr(not(feature = "devtools"), allow(dead_code))]
    pub fn bg() -> Color32 {
        design::tokens().bg_surface
    }
    pub fn card() -> Color32 {
        with(|p| p.card)
    }
    pub fn line() -> Color32 {
        with(|p| p.line)
    }
    pub fn control() -> Color32 {
        with(|p| p.control)
    }
    pub fn control_hover() -> Color32 {
        with(|p| p.control_hover)
    }
    pub fn text() -> Color32 {
        with(|p| p.text)
    }
    pub fn muted() -> Color32 {
        with(|p| p.muted)
    }
    pub fn faint() -> Color32 {
        with(|p| p.faint)
    }
    pub fn strong() -> Color32 {
        with(|p| p.strong)
    }
    pub fn on_strong() -> Color32 {
        with(|p| p.on_strong)
    }
    pub fn accent() -> Color32 {
        with(|p| p.accent)
    }
    pub fn live() -> Color32 {
        with(|p| p.live)
    }
    pub fn warn() -> Color32 {
        with(|p| p.warn)
    }
    pub fn danger() -> Color32 {
        with(|p| p.danger)
    }
    pub fn selection() -> Color32 {
        with(|p| p.selection)
    }
    pub fn border() -> Color32 {
        with(|p| p.border)
    }
    pub fn icon() -> Color32 {
        with(|p| p.icon)
    }
    pub fn primary_hover() -> Color32 {
        with(|p| p.primary_hover)
    }

    pub fn on_video() -> Color32 {
        Color32::WHITE
    }

    /// Siempre oscuro: miniaturas y ondas de la línea de tiempo.
    pub fn track_video() -> Color32 {
        Color32::from_rgb(22, 22, 28)
    }
    pub fn track_audio() -> Color32 {
        Color32::from_rgb(18, 18, 22)
    }
    pub fn track_lane() -> Color32 {
        Color32::from_rgb(10, 10, 14)
    }
    /// Borde de la pieza elegida. En claro, blanco se confundía con el panel de alrededor.
    pub fn piece_selected() -> Color32 {
        if ui_is_light() { accent() } else { Color32::WHITE }
    }
    pub fn wave() -> Color32 {
        Color32::from_gray(200)
    }

    pub(crate) fn danger_border_color() -> Color32 {
        with(|p| p.danger_border)
    }
    pub(crate) fn danger_hover_bg() -> Color32 {
        with(|p| p.danger_hover_bg)
    }
    pub(crate) fn danger_pressed_bg() -> Color32 {
        with(|p| p.danger_pressed_bg)
    }
    pub(crate) fn danger_fg() -> Color32 {
        with(|p| p.danger_fg)
    }
    pub(crate) fn keycap_body() -> Color32 {
        with(|p| p.keycap_body)
    }
    pub(crate) fn keycap_face(hover: f32) -> Color32 {
        with(|p| mix(p.keycap_face_lo, p.keycap_face_hi, hover))
    }
    pub(crate) fn keycap_edge(hover: f32) -> Color32 {
        with(|p| mix(p.keycap_edge_lo, p.keycap_edge_hi, hover))
    }
    pub(crate) fn btn_disabled_strong_bg() -> Color32 {
        with(|p| p.btn_disabled_strong_bg)
    }
    pub(crate) fn btn_disabled_strong_fg() -> Color32 {
        with(|p| p.btn_disabled_strong_fg)
    }
    pub(crate) fn btn_disabled_bg() -> Color32 {
        with(|p| p.btn_disabled_bg)
    }
    pub(crate) fn btn_disabled_fg() -> Color32 {
        with(|p| p.btn_disabled_fg)
    }
    pub(crate) fn secondary_pressed_fill() -> Color32 {
        with(|p| p.secondary_pressed)
    }
}
#[allow(unused_imports)] // `live` y `warn` quedan listos para S2+ sin rediseño en S1.
pub use colors::{accent, bg, border, card, control, control_hover, danger, faint, icon, line, live, muted, on_strong, on_video, piece_selected, primary_hover, selection,
    strong, text, track_audio, track_lane, track_video, warn, wave,
};

/// Sobre video / lienzo: blanco de alto contraste (no usar para paneles generales; en UI preferir `strong()`).
pub const WHITE: Color32 = Color32::from_rgb(250, 250, 250);
pub const BLACK: Color32 = Color32::from_rgb(10, 10, 10);
/// Capa oscura sobre toda la ventana (soltar archivos, detrás de un diálogo).
pub const SCRIM: Color32 = Color32::from_black_alpha(200);
/// Fondo de una etiqueta encima de una imagen (nombre del clip, duración).
pub const BADGE: Color32 = Color32::from_black_alpha(180);
/// Oscurece una miniatura con el mouse encima.
pub const HOVER_DIM: Color32 = Color32::from_black_alpha(90);
/// Borde fino de cada pieza de la línea de tiempo (blanco al 25 %): se lee sobre miniaturas oscuras, y sobre las
/// claras marca el corte el hueco oscuro entre una pieza y la siguiente.
pub const TRACK_EDGE: Color32 = Color32::from_rgba_premultiplied(64, 64, 64, 64);

// --- Movimiento -------------------------------------------------------------------------
// Todo lo que se mueve usa estas duraciones (segundos) y curvas, así no se separan con el tiempo.
// Nada que se dispare con el teclado se anima: se usa decenas de veces y tiene que sentirse inmediato.

/// Respuesta al apretar con el mouse.
pub const T_PRESS: f32 = 0.12;
/// Diálogo que aparece.
pub const T_MODAL: f32 = 0.2;
/// Algo que aparece o se va encima de la pantalla (aviso, capa al soltar archivos).
pub const T_FADE: f32 = 0.15;
/// Piezas que se acomodan en su lugar después de soltarlas.
pub const T_SETTLE: f32 = 0.2;
/// Cuánto se queda lo que se arrastra sobre «Volver» antes de abrir la biblioteca (como las carpetas del
/// Explorador y del Finder): no es una animación, es una espera.
pub const T_DWELL: f32 = 0.7;
/// Cuánto se achica un botón apretado a fondo (0.97) y uno chico de solo ícono (0.95).
pub const PRESS_DEPTH: f32 = 0.03;
pub const PRESS_DEPTH_ICON: f32 = 0.05;

/// Salida fuerte (parecida a cubic-bezier(0.23, 1, 0.32, 1)): para lo que aparece o responde.
pub fn ease_out(t: f32) -> f32 {
    egui::emath::easing::exponential_out(t)
}

/// Preferencia de ClipEz en `ui.json` (se suma a Windows, no la reemplaza).
pub fn set_user_reduce_animations(on: bool) {
    crate::ui::theme::apply_reduced_motion(on);
}

/// Windows con "Efectos de animación" apagado, más «Reducir animaciones» en Ajustes.
pub fn reduced_motion() -> bool {
    crate::ui::motion::reduced()
}

/// Cuánto está apretado (0 a 1) algo que se toca con el mouse: responde apenas baja el botón.
pub fn press(ui: &egui::Ui, resp: &egui::Response) -> f32 {
    let down = ui.is_enabled() && resp.is_pointer_button_down_on() && !reduced_motion();
    ui.ctx().animate_bool_with_time_and_easing(resp.id.with("press"), down, T_PRESS, ease_out)
}

/// Dibuja las formas achicadas hacia `center` según `pressed` (de `press`) y la profundidad.
pub fn paint_pressed(ui: &egui::Ui, center: Pos2, pressed: f32, depth: f32, mut shapes: Vec<Shape>) {
    let s = 1.0 - depth * pressed;
    if s < 1.0 {
        let t = scale_about(center, s);
        for sh in &mut shapes {
            sh.transform(t);
        }
    }
    ui.painter().extend(shapes);
}

/// Escala `s` alrededor del punto `c`.
pub fn scale_about(c: Pos2, s: f32) -> TSTransform {
    TSTransform::from_translation(c.to_vec2()) * TSTransform::from_scaling(s) * TSTransform::from_translation(-c.to_vec2())
}

pub fn bold() -> FontFamily {
    FontFamily::Name("bold".into())
}

/// Itálica real de Plus Jakarta Sans (cara Italic 400), para pedirla con `.family(italic())`.
pub fn italic() -> FontFamily {
    FontFamily::Name("italic".into())
}

/// Los pesos que trae Plus Jakarta Sans (instancias estáticas oficiales de 200 a 800).
const JAKARTA_WEIGHTS: [u16; 7] = [200, 300, 400, 500, 600, 700, 800];

/// Nombre registrado de la familia de Plus Jakarta Sans para ese peso, en redonda o itálica.
fn jakarta_key(weight: u16, italic: bool) -> &'static str {
    match (weight, italic) {
        (200, false) => "jakarta-200",
        (200, true) => "jakarta-200i",
        (300, false) => "jakarta-300",
        (300, true) => "jakarta-300i",
        (400, false) => "jakarta-400",
        (400, true) => "jakarta-400i",
        (500, false) => "jakarta-500",
        (500, true) => "jakarta-500i",
        (600, false) => "jakarta-600",
        (600, true) => "jakarta-600i",
        (700, false) => "jakarta-700",
        (700, true) => "jakarta-700i",
        (800, false) => "jakarta-800",
        (800, true) => "jakarta-800i",
        _ => unreachable!("peso de Plus Jakarta Sans no soportado: {weight} ({italic})"),
    }
}

/// Familia nombrada de Plus Jakarta Sans para un peso de 200 a 800 (redonda o itálica).
/// Si el peso pedido no existe, devuelve el más cercano (en empate, el más liviano).
pub fn jakarta_weight(weight: u16, italic: bool) -> FontFamily {
    let nearest = JAKARTA_WEIGHTS.iter().copied().min_by_key(|w| w.abs_diff(weight)).unwrap_or(400);
    FontFamily::Name(jakarta_key(nearest, italic).into())
}

/// Una cara estática de Plus Jakarta Sans incrustada en el exe.
struct JakartaFace {
    weight: u16,
    italic: bool,
    bytes: &'static [u8],
}

/// Las 14 instancias estáticas oficiales de Plus Jakarta Sans 2.7.1 (Tokotype, SIL OFL 1.1):
/// pesos 200 a 800, redondas e itálicas. egui/epaint 0.29 no aplica los ejes de una fuente variable.
const JAKARTA_FACES: &[JakartaFace] = &[
    JakartaFace { weight: 200, italic: false, bytes: include_bytes!("../../assets/fonts/PlusJakartaSans-ExtraLight.ttf") },
    JakartaFace { weight: 200, italic: true, bytes: include_bytes!("../../assets/fonts/PlusJakartaSans-ExtraLightItalic.ttf") },
    JakartaFace { weight: 300, italic: false, bytes: include_bytes!("../../assets/fonts/PlusJakartaSans-Light.ttf") },
    JakartaFace { weight: 300, italic: true, bytes: include_bytes!("../../assets/fonts/PlusJakartaSans-LightItalic.ttf") },
    JakartaFace { weight: 400, italic: false, bytes: include_bytes!("../../assets/fonts/PlusJakartaSans-Regular.ttf") },
    JakartaFace { weight: 400, italic: true, bytes: include_bytes!("../../assets/fonts/PlusJakartaSans-Italic.ttf") },
    JakartaFace { weight: 500, italic: false, bytes: include_bytes!("../../assets/fonts/PlusJakartaSans-Medium.ttf") },
    JakartaFace { weight: 500, italic: true, bytes: include_bytes!("../../assets/fonts/PlusJakartaSans-MediumItalic.ttf") },
    JakartaFace { weight: 600, italic: false, bytes: include_bytes!("../../assets/fonts/PlusJakartaSans-SemiBold.ttf") },
    JakartaFace { weight: 600, italic: true, bytes: include_bytes!("../../assets/fonts/PlusJakartaSans-SemiBoldItalic.ttf") },
    JakartaFace { weight: 700, italic: false, bytes: include_bytes!("../../assets/fonts/PlusJakartaSans-Bold.ttf") },
    JakartaFace { weight: 700, italic: true, bytes: include_bytes!("../../assets/fonts/PlusJakartaSans-BoldItalic.ttf") },
    JakartaFace { weight: 800, italic: false, bytes: include_bytes!("../../assets/fonts/PlusJakartaSans-ExtraBold.ttf") },
    JakartaFace { weight: 800, italic: true, bytes: include_bytes!("../../assets/fonts/PlusJakartaSans-ExtraBoldItalic.ttf") },
];

#[cfg_attr(not(feature = "devtools"), allow(dead_code))]
pub fn setup_style(ctx: &egui::Context) {
    apply_style(ctx, true);
}

/// Separa un `Shape::Rect` que tenga relleno y un borde fino o translúcido en dos formas:
/// primero el relleno (sin borde) y después el borde (sin relleno).
///
/// epaint desvanece el relleno de un rect hacia el color del borde, no hacia transparente: con un
/// borde fino translúcido (0.75 px) la malla terminaba en un filo duro con dientes de sierra en
/// pills, tarjetas glass, popups y campos de egui. Separarlos deja que cada uno se suavice solo.
/// Los bordes opacos de 1 px físico o más (por ejemplo Brutalist) se dejan como están.
fn split_rect_edge(shape: &mut Shape, feather: f32) {
    match shape {
        Shape::Vec(shapes) => shapes.iter_mut().for_each(|s| split_rect_edge(s, feather)),
        Shape::Rect(r) if r.fill.a() > 0 && !r.stroke.is_empty() && !(r.stroke.color.a() == 255 && r.stroke.width >= feather) => {
            let mut border = *r;
            border.fill = Color32::TRANSPARENT;
            r.stroke = Stroke::NONE;
            *shape = Shape::Vec(vec![Shape::Rect(*r), Shape::Rect(border)]);
        }
        _ => {}
    }
}

/// Registra el pase de fin de cuadro que separa relleno y borde de cada `Shape::Rect` en todas las
/// capas. Se llama una sola vez por ventana (Editor y Ajustes), nunca desde `apply_style`.
/// Recorre las capas que egui conoce (`layer_ids`) más la de fondo. `Areas::set_state` suma un
/// área nueva al orden en el mismo cuadro; su primer cuadro es una pasada invisible para medir
/// tamaño y posición, así que ahí no hay nada que separar.
pub fn install_edge_split_hook(ctx: &egui::Context) {
    ctx.on_end_pass("split_glass_edges", Arc::new(|ctx: &egui::Context| {
        // 1 px físico expresado en puntos: el umbral de los bordes duros que no hay que tocar.
        let feather = 1.0 / ctx.pixels_per_point();
        let mut ids: Vec<egui::LayerId> = ctx.memory(|m| m.layer_ids().collect());
        let background = egui::LayerId::background();
        if !ids.contains(&background) {
            ids.push(background);
        }
        ctx.graphics_mut(|g| {
            for id in ids {
                if let Some(layer) = g.get_mut(id) {
                    for i in 0..layer.next_idx().0 {
                        layer.mutate_shape(egui::layers::ShapeIdx(i), |c| split_rect_edge(&mut c.shape, feather));
                    }
                }
            }
        });
    }));
}

/// Aplica fuentes y colores de la interfaz (`light` = tema claro; la línea de tiempo sigue oscura).
pub fn apply_style(ctx: &egui::Context, dark: bool) {
    let design = crate::ui::theme::tokens();
    if design.dark != dark {
        crate::ui::theme::set_active(dark, design.skin, design.finish);
    }
    colors::set_ui_palette(!dark);
    let tokens = crate::ui::theme::tokens();
    ctx.set_fonts(font_definitions());

    let mut style = (*ctx.style()).clone();
    let v = &mut style.visuals;
    if dark {
        *v = egui::Visuals::dark();
        v.dark_mode = true;
    } else {
        *v = egui::Visuals::light();
        v.dark_mode = false;
    }
    v.panel_fill = tokens.bg_canvas;
    v.window_fill = tokens.overlay_fill;
    v.window_stroke = Stroke::new(tokens.border_width, tokens.panel_stroke_top);
    v.extreme_bg_color = tokens.input_fill;
    v.faint_bg_color = tokens.panel_fill;
    // Texto seleccionado: fondo con acento de la skin y letra legible.
    v.selection.bg_fill = tokens.selection;
    v.selection.stroke = Stroke::new(1.0_f32, tokens.text_primary);
    v.slider_trailing_fill = true;
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, tokens.text_primary);
    v.widgets.noninteractive.bg_stroke = Stroke::new(tokens.border_width, tokens.panel_stroke_bottom);
    for (w, fill) in [
        (&mut v.widgets.inactive, tokens.control_fill),
        (&mut v.widgets.hovered, tokens.control_hover),
        (&mut v.widgets.active, tokens.control_hover),
        (&mut v.widgets.open, tokens.control_hover),
    ] {
        w.rounding = tokens.corner_radius_sm.into();
        w.bg_stroke = Stroke::new(tokens.border_width.min(1.0), tokens.panel_stroke_top);
        w.weak_bg_fill = fill;
        w.bg_fill = fill;
        w.fg_stroke = Stroke::new(1.5_f32, tokens.text_primary);
        w.expansion = 0.0;
    }
    style.spacing.slider_width = 160.0;
    style.spacing.button_padding = egui::vec2(12.0, 6.0);
    style.spacing.interact_size.y = CONTROL_HEIGHT;
    style.spacing.item_spacing = egui::vec2(8.0, ROW_GAP);
    style.spacing.scroll.floating = true;
    style.text_styles.insert(TextStyle::Body, FontId::proportional(14.5));
    style.text_styles.insert(TextStyle::Button, button_font());
    style.text_styles.insert(TextStyle::Small, FontId::proportional(12.0));
    ctx.set_style(style);
    ctx.tessellation_options_mut(|o| {
        // Feathering explícito para suavizar bordes redondeados de pills y tarjetas.
        o.feathering = true;
        o.feathering_size_in_pixels = 1.0;
        o.round_text_to_pixels = true;
    });
    ctx.options_mut(|o| {
        o.zoom_with_keyboard = false;
    });
    ctx.request_repaint();
}

/// Fuentes de la app: Plus Jakarta Sans incrustada (14 caras) y los respaldos de Windows para símbolos, emoji y CJK.
fn font_definitions() -> egui::FontDefinitions {
    let mut fonts = egui::FontDefinitions::empty();
    let mut add = |file: &str, tweak: egui::FontTweak| {
        let data = windows_font(file)?;
        fonts.font_data.insert(file.into(), egui::FontData::from_static(data).tweak(tweak));
        Some(file.to_string())
    };
    // Arial, solo si no se puede leer Segoe UI: sin ninguna fuente, egui no dibuja texto.
    let main = add("segoeui.ttf", egui::FontTweak::default()).or_else(|| add("arial.ttf", egui::FontTweak::default()));
    // Para nombres de clips, carpetas, juegos y micrófonos con lo que Plus Jakarta Sans no tiene: emojis y símbolos,
    // chino y japonés, coreano, tailandés y alfabetos de la India. Van sin el tweak de Segoe: comparten la línea base
    // de Jakarta, y el corrimiento vertical que se le aplicaba a Segoe cuando era la fuente principal los desalinearía.
    let rest = ["seguisym.ttf", "msyh.ttc", "malgun.ttf", "LeelawUI.ttf", "Nirmala.ttc"].map(|f| add(f, egui::FontTweak::default()));
    let fallbacks: Vec<String> = main.into_iter().chain(rest.into_iter().flatten()).collect();
    add_jakarta_fonts(&mut fonts, &fallbacks);
    fonts
}

/// Registra las 14 caras de Plus Jakarta Sans y las familias que usa la app (las nombradas por peso y las de egui),
/// cada una seguida de `fallbacks`. Los tests que verifican los glifos de Jakarta lo llaman con `fallbacks` vacío.
fn add_jakarta_fonts(fonts: &mut egui::FontDefinitions, fallbacks: &[String]) {
    for face in JAKARTA_FACES {
        let key = jakarta_key(face.weight, face.italic);
        fonts.font_data.insert(key.into(), egui::FontData::from_static(face.bytes).tweak(jakarta_tweak()));
    }
    let chain = |face: &str| std::iter::once(face.to_owned()).chain(fallbacks.iter().cloned()).collect::<Vec<_>>();
    // Cada peso tiene su propia familia nombrada (`jakarta-200` ... `jakarta-800` y `...i`), siempre con los
    // respaldos de Windows detrás si los hay.
    for face in JAKARTA_FACES {
        fonts.families.insert(jakarta_weight(face.weight, face.italic), chain(jakarta_key(face.weight, face.italic)));
    }
    // egui pide la proporcional y la monoespaciada aunque Clippy no use la mono; `bold()` es el semibold de siempre.
    let regular = chain(jakarta_key(400, false));
    fonts.families.insert(FontFamily::Proportional, regular.clone());
    fonts.families.insert(FontFamily::Monospace, regular);
    fonts.families.insert(self::bold(), chain(jakarta_key(600, false)));
    fonts.families.insert(italic(), chain(jakarta_key(400, true)));
}

/// Plus Jakarta Sans no necesita el corrimiento vertical que se le aplicaba a Segoe UI: arranca con los valores
/// por defecto y solo se ajusta si las capturas muestran el texto desalineado.
fn jakarta_tweak() -> egui::FontTweak {
    egui::FontTweak::default()
}

/// Una fuente de `%WINDIR%\Fonts` mapeada en memoria mientras corre Clippy: Windows lee solo lo que se usa y lo
/// comparte con los demás programas, así que los respaldos grandes (chino y coreano pesan 20 MB) casi no gastan RAM.
fn windows_font(file: &str) -> Option<&'static [u8]> {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Storage::FileSystem::{CreateFileW, GetFileSizeEx, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_READ, FILE_SHARE_READ, OPEN_EXISTING};
    use windows::Win32::System::Memory::{CreateFileMappingW, MapViewOfFile, FILE_MAP_READ, PAGE_READONLY};
    let dir = PathBuf::from(std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into()));
    let path = HSTRING::from(dir.join("Fonts").join(file).as_os_str());
    unsafe {
        let f = CreateFileW(&path, FILE_GENERIC_READ.0, FILE_SHARE_READ, None, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, HANDLE::default()).ok()?;
        let mut size = 0i64;
        let map = GetFileSizeEx(f, &mut size).ok().filter(|_| size > 0).and_then(|_| CreateFileMappingW(f, None, PAGE_READONLY, 0, 0, PCWSTR::null()).ok());
        let _ = CloseHandle(f);
        // La vista sigue abierta aunque se cierre el mapeo.
        let view = MapViewOfFile(map?, FILE_MAP_READ, 0, 0, 0);
        let _ = CloseHandle(map?);
        (!view.Value.is_null()).then(|| std::slice::from_raw_parts(view.Value as *const u8, size as usize))
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    /// Acción principal: blanco con texto negro.
    Primary,
    /// Acción secundaria: gris oscuro.
    Secondary,
    /// Resaltado como el principal, sin serlo: el atajo que espera una tecla nueva.
    Selected,
    /// Sin fondo hasta pasar el mouse.
    Ghost,
    /// Acción destructiva (salir, borrar): rojo.
    Danger,
    /// Resaltado de acento (paleta `accent()`; no usado en pantallas en Fase 0).
    #[allow(dead_code)]
    Accent,
}

fn mix_col(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round().clamp(0.0, 255.0) as u8;
    Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}

fn kind_colors(kind: Kind, enabled: bool, hovered: bool, pressed: bool) -> (Color32, Color32) {
    let t = crate::ui::theme::tokens();
    if !enabled {
        return match kind {
            Kind::Primary | Kind::Selected | Kind::Accent => (colors::btn_disabled_strong_bg(), colors::btn_disabled_strong_fg()),
            _ => (
                if kind == Kind::Ghost {
                    Color32::TRANSPARENT
                } else {
                    colors::btn_disabled_bg()
                },
                colors::btn_disabled_fg(),
            ),
        };
    }
    match kind {
        Kind::Primary | Kind::Selected | Kind::Accent => (
            if pressed {
                mix_col(t.accent, Color32::BLACK, 0.14)
            } else if hovered {
                t.accent_hover
            } else {
                t.accent
            },
            t.on_accent,
        ),
        Kind::Secondary => (
            if pressed {
                colors::secondary_pressed_fill()
            } else if hovered {
                t.control_hover
            } else {
                t.control_fill
            },
            t.text_primary,
        ),
        Kind::Ghost => (
            if pressed {
                t.control_fill
            } else if hovered {
                t.control_hover
            } else {
                Color32::TRANSPARENT
            },
            t.text_primary,
        ),
        Kind::Danger => (
            if pressed {
                colors::danger_pressed_bg()
            } else if hovered {
                colors::danger_hover_bg()
            } else {
                Color32::TRANSPARENT
            },
            colors::danger_fg(),
        ),
    }
}

/// Íconos de línea para poner delante del texto de un botón.
#[derive(Clone, Copy)]
pub enum Glyph {
    /// Flecha hacia abajo sobre una bandeja (bajar una versión nueva).
    Download,
    /// Flecha hacia arriba desde una bandeja (exportar el video).
    Export,
    /// Flechas curvas de deshacer y rehacer.
    Undo,
    Redo,
    /// Tijera (dividir el clip).
    Scissors,
    /// Tacho (eliminar el clip).
    Trash,
    /// Parlante (sonido del clip).
    Speaker,
    /// Carpeta (abrir una carpeta en el Explorador).
    Folder,
    /// Cuadro de video con el triángulo de reproducir (el editor).
    Film,
    /// Más y menos (agregar videos, zoom).
    Plus,
    Minus,
    /// Ojo (ver u ocultar una pista).
    Eye,
    /// Imán (los clips se pegan solos).
    Magnet,
    /// Cuadro de video sobre una onda (separar o unir el audio y el video).
    Detach,
    /// Flecha en círculo (girar la imagen).
    Rotate,
    /// Dos triángulos enfrentados (espejar la imagen).
    Flip,
    /// Dos escuadras cruzadas (recortar la imagen).
    Crop,
    /// Copo de nieve (congelar un cuadro).
    Freeze,
    /// Marcador (una cinta con punta).
    Marker,
    /// Carpeta con un más (carpeta nueva).
    NewFolder,
    /// Flecha hacia la izquierda (volver).
    Back,
    /// Cuatro esquinas hacia afuera (pantalla completa) y hacia adentro (salir de pantalla completa).
    Fullscreen,
    ExitFullscreen,
    /// Monitor (Captura: qué pantalla se graba).
    Monitor,
    /// Teclado (Tiempos y atajos).
    Keyboard,
    /// Paleta de pintor (Apariencia).
    Palette,
    /// Avión de papel (Discord: enviar clips).
    Send,
    /// Tuerca (Ajustes).
    Gear,
    /// Disquete (guardar el clip ahora).
    Save,
    /// Tres puntos (menú).
    More,
    /// Pausa y reproducir (la grabadora).
    Pause,
    Play,
    /// Estrella de favorito (contorno y rellena).
    Star,
    StarFilled,
    /// Vista de Mis clips: cuadrícula, lista y Bento.
    Grid,
    List,
    Bento,
    /// Lupa (buscador y paleta).
    Search,
    /// Calendario (filtro por fecha).
    Calendar,
    /// Cruz de cerrar (quitar un filtro, cerrar la paleta).
    Close,
    /// Flechas chicas para navegar meses o páginas.
    ChevronLeft,
    ChevronRight,
}

/// Ancho del ícono y espacio hasta el texto.
const GLYPH_W: f32 = 14.0;
const GLYPH_GAP: f32 = 8.0;

fn glyph_shapes(g: Glyph, c: Pos2, col: Color32) -> Vec<Shape> {
    let s = GLYPH_W / 2.0;
    let st = Stroke::new(1.6_f32, col);
    let p = |x: f32, y: f32| c + egui::vec2(x * s, y * s);
    let tray = || Shape::line(vec![p(-1.0, 0.45), p(-1.0, 1.0), p(1.0, 1.0), p(1.0, 0.45)], st);
    // Flecha con gancho; `d` = 1 apunta a la izquierda (deshacer), -1 a la derecha (rehacer).
    let hook = |d: f32| {
        vec![
            Shape::line(vec![p(-0.35 * d, -0.95), p(-0.95 * d, -0.35), p(-0.35 * d, 0.25)], st),
            Shape::line(
                vec![p(-0.95 * d, -0.35), p(0.3 * d, -0.35), p(0.72 * d, -0.17), p(0.9 * d, 0.25), p(0.72 * d, 0.67), p(0.3 * d, 0.85), p(-0.4 * d, 0.85)],
                st,
            ),
        ]
    };
    match g {
        Glyph::Download => vec![
            Shape::line_segment([p(0.0, -1.0), p(0.0, 0.35)], st),
            Shape::line(vec![p(-0.55, -0.2), p(0.0, 0.35), p(0.55, -0.2)], st),
            tray(),
        ],
        Glyph::Export => vec![
            Shape::line_segment([p(0.0, 0.35), p(0.0, -1.0)], st),
            Shape::line(vec![p(-0.55, -0.45), p(0.0, -1.0), p(0.55, -0.45)], st),
            tray(),
        ],
        Glyph::Undo => hook(1.0),
        Glyph::Redo => hook(-1.0),
        Glyph::Scissors => vec![
            Shape::circle_stroke(p(-0.62, -0.62), 0.3 * s, st),
            Shape::circle_stroke(p(-0.62, 0.62), 0.3 * s, st),
            Shape::line_segment([p(-0.38, -0.44), p(1.0, 0.7)], st),
            Shape::line_segment([p(-0.38, 0.44), p(1.0, -0.7)], st),
        ],
        Glyph::Trash => vec![
            Shape::line_segment([p(-0.95, -0.6), p(0.95, -0.6)], st),
            Shape::line(vec![p(-0.32, -0.6), p(-0.32, -1.0), p(0.32, -1.0), p(0.32, -0.6)], st),
            Shape::line(vec![p(-0.68, -0.6), p(-0.58, 1.0), p(0.58, 1.0), p(0.68, -0.6)], st),
            Shape::line_segment([p(-0.2, -0.2), p(-0.2, 0.6)], st),
            Shape::line_segment([p(0.2, -0.2), p(0.2, 0.6)], st),
        ],
        Glyph::Speaker => vec![
            Shape::closed_line(vec![p(-1.0, -0.32), p(-0.55, -0.32), p(0.0, -0.82), p(0.0, 0.82), p(-0.55, 0.32), p(-1.0, 0.32)], st),
            Shape::line(vec![p(0.42, -0.42), p(0.62, 0.0), p(0.42, 0.42)], st),
            Shape::line(vec![p(0.75, -0.78), p(1.05, 0.0), p(0.75, 0.78)], st),
        ],
        Glyph::Folder => vec![Shape::closed_line(vec![p(-1.0, -0.75), p(-0.3, -0.75), p(-0.02, -0.42), p(1.0, -0.42), p(1.0, 0.8), p(-1.0, 0.8)], st)],
        Glyph::Film => vec![
            Shape::rect_stroke(Rect::from_min_max(p(-1.0, -0.78), p(1.0, 0.78)), 2.0, st),
            Shape::closed_line(vec![p(-0.28, -0.38), p(0.4, 0.0), p(-0.28, 0.38)], st),
        ],
        Glyph::Plus => vec![Shape::line_segment([p(-0.75, 0.0), p(0.75, 0.0)], st), Shape::line_segment([p(0.0, -0.75), p(0.0, 0.75)], st)],
        Glyph::Minus => vec![Shape::line_segment([p(-0.75, 0.0), p(0.75, 0.0)], st)],
        Glyph::Eye => vec![
            Shape::closed_line(vec![p(-1.0, 0.0), p(-0.55, -0.5), p(0.0, -0.68), p(0.55, -0.5), p(1.0, 0.0), p(0.55, 0.5), p(0.0, 0.68), p(-0.55, 0.5)], st),
            Shape::circle_stroke(p(0.0, 0.0), 0.28 * s, st),
        ],
        Glyph::Magnet => vec![
            Shape::line(vec![p(-0.75, -0.95), p(-0.75, 0.15), p(-0.6, 0.6), p(-0.25, 0.88), p(0.25, 0.88), p(0.6, 0.6), p(0.75, 0.15), p(0.75, -0.95)], st),
            Shape::line_segment([p(-1.0, -0.45), p(-0.5, -0.45)], st),
            Shape::line_segment([p(0.5, -0.45), p(1.0, -0.45)], st),
        ],
        Glyph::Detach => vec![
            Shape::rect_stroke(Rect::from_min_max(p(-1.0, -0.95), p(1.0, -0.15)), 1.5, st),
            Shape::line(vec![p(-1.0, 0.6), p(-0.6, 0.3), p(-0.2, 0.9), p(0.2, 0.3), p(0.6, 0.9), p(1.0, 0.6)], st),
        ],
        Glyph::Rotate => {
            // Arco en el sentido del reloj que termina en punta.
            let at = |a: f32| p(0.85 * a.cos(), 0.85 * a.sin());
            let (a0, a1) = (150f32.to_radians(), 400f32.to_radians());
            let arc: Vec<Pos2> = (0..=12).map(|k| at(a0 + (a1 - a0) * k as f32 / 12.0)).collect();
            let (end, dir, out) = (at(a1), egui::vec2(-a1.sin(), a1.cos()), egui::vec2(a1.cos(), a1.sin()));
            vec![Shape::line(arc, st), Shape::line(vec![end - (dir * 0.5 - out * 0.35) * s, end, end - (dir * 0.5 + out * 0.35) * s], st)]
        }
        Glyph::Flip => vec![
            Shape::closed_line(vec![p(-0.25, -0.7), p(-1.0, 0.7), p(-0.25, 0.7)], st),
            Shape::closed_line(vec![p(0.25, -0.7), p(1.0, 0.7), p(0.25, 0.7)], st),
            Shape::line_segment([p(0.0, -1.0), p(0.0, -0.6)], st),
            Shape::line_segment([p(0.0, -0.2), p(0.0, 0.2)], st),
            Shape::line_segment([p(0.0, 0.6), p(0.0, 1.0)], st),
        ],
        Glyph::Crop => vec![
            Shape::line(vec![p(-0.55, -1.0), p(-0.55, 0.55), p(1.0, 0.55)], st),
            Shape::line(vec![p(-1.0, -0.55), p(0.55, -0.55), p(0.55, 1.0)], st),
        ],
        Glyph::Freeze => (0..3)
            .flat_map(|k| {
                let a = k as f32 * std::f32::consts::PI / 3.0 + std::f32::consts::FRAC_PI_2;
                let d = egui::vec2(a.cos(), a.sin());
                let n = egui::vec2(-d.y, d.x);
                let tip = |e: f32| [c + d * e * 0.6 * s - n * 0.25 * s, c + d * e * 0.85 * s, c + d * e * 0.6 * s + n * 0.25 * s];
                [Shape::line_segment([c - d * s, c + d * s], st), Shape::line(tip(1.0).to_vec(), st), Shape::line(tip(-1.0).to_vec(), st)]
            })
            .collect(),
        Glyph::Marker => vec![Shape::closed_line(vec![p(-0.65, -0.95), p(0.65, -0.95), p(0.65, 0.35), p(0.0, 0.95), p(-0.65, 0.35)], st)],
        Glyph::NewFolder => vec![
            Shape::closed_line(vec![p(-1.0, -0.75), p(-0.3, -0.75), p(-0.02, -0.42), p(1.0, -0.42), p(1.0, 0.8), p(-1.0, 0.8)], st),
            Shape::line_segment([p(-0.35, 0.2), p(0.35, 0.2)], st),
            Shape::line_segment([p(0.0, -0.15), p(0.0, 0.55)], st),
        ],
        Glyph::Back => vec![Shape::line_segment([p(0.85, 0.0), p(-0.85, 0.0)], st), Shape::line(vec![p(-0.2, -0.65), p(-0.85, 0.0), p(-0.2, 0.65)], st)],
        Glyph::Fullscreen | Glyph::ExitFullscreen => {
            // La punta de cada esquina: en el borde (afuera) o cerca del centro (adentro).
            let k = if matches!(g, Glyph::Fullscreen) { 1.0 } else { 0.35 };
            [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
                .into_iter()
                .map(|(x, y)| Shape::line(vec![p(x, y * 0.35), p(x * k, y * k), p(x * 0.35, y)], st))
                .collect()
        }
        Glyph::Monitor => vec![
            Shape::rect_stroke(Rect::from_min_max(p(-1.0, -0.85), p(1.0, 0.45)), 2.0, st),
            Shape::line(vec![p(0.0, 0.45), p(0.0, 0.85)], st),
            Shape::line_segment([p(-0.5, 0.85), p(0.5, 0.85)], st),
        ],
        Glyph::Keyboard => {
            let mut v = vec![Shape::rect_stroke(Rect::from_min_max(p(-1.0, -0.62), p(1.0, 0.62)), 2.0, st)];
            for x in [-0.55, 0.0, 0.55] {
                v.push(Shape::line_segment([p(x - 0.14, -0.2), p(x + 0.14, -0.2)], st));
            }
            v.push(Shape::line_segment([p(-0.4, 0.28), p(0.4, 0.28)], st));
            v
        }
        Glyph::Palette => {
            let mut v = vec![
                // Contorno de paleta con la muesca del pulgar abajo a la derecha.
                Shape::closed_line(
                    vec![
                        p(0.95, 0.0),
                        p(0.86, -0.56),
                        p(0.45, -0.92),
                        p(-0.2, -0.98),
                        p(-0.72, -0.62),
                        p(-0.98, 0.0),
                        p(-0.82, 0.62),
                        p(-0.32, 0.95),
                        p(0.2, 0.82),
                        p(0.12, 0.42),
                        p(0.45, 0.42),
                        p(0.72, 0.22),
                    ],
                    st,
                ),
            ];
            for (x, y) in [(-0.42, -0.34), (-0.02, -0.55), (-0.5, 0.16)] {
                v.push(Shape::circle_filled(p(x, y), 0.13 * s, col));
            }
            v
        }
        Glyph::Send => vec![
            Shape::closed_line(vec![p(1.0, -0.9), p(0.34, 0.95), p(0.0, 0.25), p(-0.95, -0.1)], st),
            Shape::line_segment([p(1.0, -0.9), p(0.0, 0.25)], st),
        ],
        Glyph::Gear => {
            let mut v = vec![Shape::circle_stroke(c, 0.42 * s, st), Shape::circle_stroke(c, 0.16 * s, st)];
            for k in 0..8 {
                let a = k as f32 * std::f32::consts::TAU / 8.0;
                let d = egui::vec2(a.cos(), a.sin());
                v.push(Shape::line_segment([c + d * 0.58 * s, c + d * 0.95 * s], Stroke::new(1.6_f32, col)));
            }
            v
        }
        Glyph::Save => vec![
            Shape::closed_line(vec![p(-0.85, -0.9), p(0.45, -0.9), p(0.9, -0.45), p(0.9, 0.9), p(-0.85, 0.9)], st),
            Shape::line(vec![p(-0.45, -0.9), p(-0.45, -0.35), p(0.3, -0.35), p(0.3, -0.9)], st),
            Shape::closed_line(vec![p(-0.45, 0.55), p(-0.45, 0.15), p(0.5, 0.15), p(0.5, 0.9), p(-0.45, 0.9)], st),
        ],
        Glyph::More => ([-0.62, 0.0, 0.62] as [f32; 3]).into_iter().map(|x| Shape::circle_filled(p(x, 0.0), 0.17 * s, col)).collect(),
        Glyph::Pause => vec![
            Shape::rect_filled(Rect::from_center_size(p(-0.38, 0.0), egui::vec2(0.36 * s, 1.15 * s)), 1.0, col),
            Shape::rect_filled(Rect::from_center_size(p(0.38, 0.0), egui::vec2(0.36 * s, 1.15 * s)), 1.0, col),
        ],
        Glyph::Play => vec![Shape::convex_polygon(vec![p(-0.55, -0.85), p(-0.55, 0.85), p(0.75, 0.0)], col, Stroke::NONE)],
        Glyph::Star | Glyph::StarFilled => {
            let pts: Vec<Pos2> = (0..10)
                .map(|k| {
                    let a = -std::f32::consts::FRAC_PI_2 + k as f32 * std::f32::consts::PI / 5.0;
                    let r = if k % 2 == 0 { 1.0 } else { 0.44 };
                    p(r * a.cos(), r * a.sin())
                })
                .collect();
            if matches!(g, Glyph::Star) {
                vec![Shape::closed_line(pts, st)]
            } else {
                // Triángulos desde el centro: epaint rellena solo polígonos convexos.
                (0..pts.len())
                    .map(|i| Shape::convex_polygon(vec![c, pts[i], pts[(i + 1) % pts.len()]], col, Stroke::NONE))
                    .collect()
            }
        }
        Glyph::Grid => [(-0.55, -0.55), (0.55, -0.55), (-0.55, 0.55), (0.55, 0.55)]
            .into_iter()
            .map(|(x, y)| Shape::rect_stroke(Rect::from_center_size(p(x, y), Vec2::splat(0.78 * s)), 0.12 * s, st))
            .collect(),
        Glyph::List => [-0.62, 0.0, 0.62]
            .into_iter()
            .flat_map(|y| {
                [
                    Shape::circle_filled(p(-0.72, y), 0.14 * s, col),
                    Shape::line_segment([p(-0.35, y), p(0.9, y)], st),
                ]
            })
            .collect(),
        Glyph::Bento => vec![
            Shape::rect_stroke(Rect::from_min_max(p(-0.9, -0.9), p(0.1, 0.9)), 0.14 * s, st),
            Shape::rect_stroke(Rect::from_min_max(p(0.32, -0.9), p(0.9, -0.14)), 0.14 * s, st),
            Shape::rect_stroke(Rect::from_min_max(p(0.32, 0.14), p(0.9, 0.9)), 0.14 * s, st),
        ],
        Glyph::Search => vec![
            Shape::circle_stroke(p(-0.18, -0.18), 0.58 * s, st),
            Shape::line_segment([p(0.25, 0.25), p(0.92, 0.92)], st),
        ],
        Glyph::Calendar => vec![
            Shape::rect_stroke(Rect::from_min_max(p(-0.95, -0.72), p(0.95, 0.92)), 0.18 * s, st),
            Shape::line_segment([p(-0.95, -0.24), p(0.95, -0.24)], st),
            Shape::line_segment([p(-0.45, -1.0), p(-0.45, -0.55)], st),
            Shape::line_segment([p(0.45, -1.0), p(0.45, -0.55)], st),
        ],
        Glyph::Close => vec![
            Shape::line_segment([p(-0.72, -0.72), p(0.72, 0.72)], st),
            Shape::line_segment([p(-0.72, 0.72), p(0.72, -0.72)], st),
        ],
        Glyph::ChevronLeft => vec![Shape::line(vec![p(0.32, -0.8), p(-0.42, 0.0), p(0.32, 0.8)], st)],
        Glyph::ChevronRight => vec![Shape::line(vec![p(-0.32, -0.8), p(0.42, 0.0), p(-0.32, 0.8)], st)],
    }
}

/// Un ícono suelto de `size` px centrado en `center` (por ejemplo, en una tarjeta).
pub fn glyph(g: Glyph, center: Pos2, size: f32, col: Color32) -> Vec<Shape> {
    let mut v = glyph_shapes(g, center, col);
    let t = scale_about(center, size / GLYPH_W);
    for s in &mut v {
        s.transform(t);
    }
    v
}

/// Una imagen con las esquinas redondeadas, como la tarjeta que la contiene.
pub fn cover_shape(tex: egui::TextureId, rect: Rect, rounding: f32) -> Shape {
    let mut r = egui::epaint::RectShape::filled(rect, rounding, Color32::WHITE);
    r.fill_texture_id = tex;
    r.uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
    r.into()
}

/// Pantalla o lista vacía: ícono, qué pasa y qué hacer, centrados en el lugar que queda.
pub fn empty_state(ui: &mut egui::Ui, icon_glyph: Glyph, title: &str, hint: &str) {
    const DISC: f32 = 64.0;
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() * 0.28).max(24.0));
        let (r, _) = ui.allocate_exact_size(Vec2::splat(DISC), Sense::hover());
        let rounding = crate::ui::theme::tokens().pill_radius.min(DISC / 2.0);
        ui.painter().rect_filled(r, rounding, control());
        ui.painter().extend(glyph(icon_glyph, r.center(), 24.0, icon()));
        ui.add_space(6.0);
        ui.label(RichText::new(title).family(bold()).size(16.0).color(text()));
        if !hint.is_empty() {
            ui.set_max_width(ui.available_width().min(420.0));
            ui.label(RichText::new(hint).size(13.0).color(muted()));
        }
    });
}

/// Lado de `icon_toggle`.
pub const ICON_TOGGLE: f32 = 24.0;

/// Botón chico de solo ícono para algo que se prende y se apaga (ver una pista, su sonido).
/// Apagado, el ícono se ve tachado y más tenue. `tip` dice qué hace.
pub fn icon_toggle(ui: &mut egui::Ui, glyph: Glyph, on: bool, tip: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(ICON_TOGGLE), Sense::click());
    if ui.is_rect_visible(rect) {
        let fg = if !on { muted() } else if resp.hovered() { text() } else { icon() };
        let mut shapes = Vec::new();
        if resp.hovered() {
            shapes.push(Shape::rect_filled(rect, 5.0, control_hover()));
        }
        shapes.extend(glyph_shapes(glyph, rect.center(), fg));
        if !on {
            let d = egui::vec2(GLYPH_W / 2.0 + 1.0, GLYPH_W / 2.0 + 1.0);
            shapes.push(Shape::line_segment([rect.center() - d, rect.center() + d], Stroke::new(1.6_f32, fg)));
        }
        paint_pressed(ui, rect.center(), press(ui, &resp), PRESS_DEPTH_ICON, shapes);
    }
    resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tip)
}

/// Botón con un ícono delante del texto; los dos quedan centrados juntos.
pub fn icon_button(ui: &mut egui::Ui, glyph: Glyph, text: &str, kind: Kind, size: Vec2) -> egui::Response {
    button_impl(ui, Some(glyph), text, kind, size)
}

/// Lado de un botón de solo ícono.
pub const ICON_BUTTON: f32 = CONTROL_HEIGHT;

/// Botón cuadrado de solo ícono, para acciones que se reconocen sin texto (deshacer, zoom).
/// `tip` dice qué hace (y su atajo): se ve al pasar el mouse, también con el botón apagado.
pub fn icon_only_button(ui: &mut egui::Ui, glyph: Glyph, kind: Kind, tip: &str) -> egui::Response {
    button_impl(ui, Some(glyph), "", kind, Vec2::splat(ICON_BUTTON)).on_hover_text(tip).on_disabled_hover_text(tip)
}

/// Botón con el texto siempre centrado. `size.x == 0` ajusta el ancho al texto.
pub fn button_sized(ui: &mut egui::Ui, text: &str, kind: Kind, size: Vec2) -> egui::Response {
    button_impl(ui, None, text, kind, size)
}

/// Letra de los botones.
fn button_font() -> FontId {
    FontId::proportional(14.0)
}

/// Ancho del texto de un botón.
fn text_width(ui: &egui::Ui, text: &str) -> f32 {
    ui.painter().layout_no_wrap(text.to_owned(), button_font(), Color32::PLACEHOLDER).size().x
}

/// Lo que ocupa el ícono de un botón, con el espacio hasta el texto si lo hay.
fn glyph_room(glyph: Option<Glyph>, text: &str) -> f32 {
    match glyph {
        Some(_) if text.is_empty() => GLYPH_W,
        Some(_) => GLYPH_W + GLYPH_GAP,
        None => 0.0,
    }
}

/// Ancho de un botón que se ajusta a su texto (`size.x == 0`): para reservarle lugar antes de dibujar lo que va al lado.
pub fn button_width(ui: &egui::Ui, glyph: Option<Glyph>, text: &str) -> f32 {
    text_width(ui, text) + glyph_room(glyph, text) + BUTTON_PAD
}

/// Aire a los costados del texto de un botón que se ajusta a él (sumando los dos lados).
const BUTTON_PAD: f32 = 28.0;

/// Variante pública de `button_impl` para `ui::widgets::glass_button`.
pub fn button_full(ui: &mut egui::Ui, glyph: Option<Glyph>, text: &str, kind: Kind, size: Vec2) -> egui::Response {
    button_impl(ui, glyph, text, kind, size)
}

fn button_impl(ui: &mut egui::Ui, glyph: Option<Glyph>, text: &str, kind: Kind, size: Vec2) -> egui::Response {
    let enabled = ui.is_enabled();
    let t = crate::ui::theme::tokens();
    let galley = ui.painter().layout_no_wrap(text.to_owned(), button_font(), Color32::PLACEHOLDER);
    let icon_w = glyph_room(glyph, text);
    let w = if size.x > 0.0 { size.x } else { galley.size().x + icon_w + BUTTON_PAD };
    // Altura dinámica: parte de una altura mínima y crece con el texto/ícono + padding
    // (así los botones no recortan contenido al cambiar DPI, zoom o tamaño de fuente).
    let min_h = CONTROL_HEIGHT.max(ui.spacing().interact_size.y);
    let content_h = galley.size().y.max(GLYPH_W);
    let auto_h = (content_h + 2.0 * ui.spacing().button_padding.y).max(min_h);
    let h = if size.y > 0.0 { size.y.max(auto_h) } else { auto_h };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, h), if enabled { Sense::click() } else { Sense::hover() });
    if ui.is_rect_visible(rect) {
        let (fill, fg) = kind_colors(kind, enabled, resp.hovered(), resp.is_pointer_button_down_on());
        let radius = if t.finish == crate::ui::theme::SurfaceFinish::Brutalist {
            t.corner_radius_sm.min(2.0)
        } else {
            t.corner_radius_md.min(h * 0.5)
        };
        let mut shapes = Vec::new();
        let primary = matches!(kind, Kind::Primary | Kind::Selected | Kind::Accent);
        // Resplandor/acento y sombra suave de botón glass.
        if primary && enabled && t.finish != crate::ui::theme::SurfaceFinish::Brutalist {
            // Halo con blur real (antes eran dos rects duros que dejaban un escalón visible).
            let glow = egui::epaint::Shadow {
                offset: egui::vec2(0.0, 2.0),
                blur: 10.0,
                spread: 0.0,
                color: Color32::from_rgba_unmultiplied(t.accent.r(), t.accent.g(), t.accent.b(), if resp.hovered() { 56 } else { 34 }),
            };
            shapes.push(Shape::from(glow.as_shape(rect, radius)));
        }
        if fill != Color32::TRANSPARENT {
            shapes.push(Shape::rect_filled(rect, radius, fill));
        }
        if kind == Kind::Danger && enabled {
            shapes.push(Shape::rect_stroke(rect.shrink(0.5), radius, Stroke::new(1.0_f32, colors::danger_border_color())));
        }
        if kind == Kind::Secondary || kind == Kind::Ghost || t.finish == crate::ui::theme::SurfaceFinish::Brutalist {
            let c = if enabled { t.panel_stroke_top } else { line() };
            let bw = if t.finish == crate::ui::theme::SurfaceFinish::Brutalist && enabled { t.border_width } else { t.border_width.min(1.0) };
            shapes.push(Shape::rect_stroke(rect.shrink(bw * 0.5), radius, Stroke::new(bw, c)));
        }
        // Ícono y texto se centran como un solo bloque.
        let left = rect.center().x - (icon_w + galley.size().x) / 2.0;
        if let Some(g) = glyph {
            shapes.extend(glyph_shapes(g, Pos2::new(left + GLYPH_W / 2.0, rect.center().y), fg));
        }
        let pos = Pos2::new(left + icon_w, rect.center().y - galley.size().y / 2.0);
        shapes.push(Shape::galley(ui.painter().round_pos_to_pixels(pos), galley, fg));
        // Micro-escala con resorte al pasar el mouse.
        let dt = crate::ui::motion::frame_dt(ui.ctx());
        let hover_t = if enabled && resp.hovered() { 1.0 } else { 0.0 };
        let hover = crate::ui::motion::animate_spring(ui.ctx(), resp.id.with("glass_hover"), hover_t, dt, crate::ui::motion::SpringPreset::Hover);
        let scale = 1.0 + 0.015 * hover;
        if (scale - 1.0).abs() > 0.0001 {
            let tr = scale_about(rect.center(), scale);
            for sh in &mut shapes {
                sh.transform(tr);
            }
        }
        // El botón dibuja sus propios colores de deshabilitado; no dejamos que el painter de ui
        // los vuelva a apagar con el fade gris de egui, que los dejaba casi ilegibles.
        let mut painter = ui.painter().clone().with_layer_id(ui.layer_id());
        painter.set_opacity(ui.painter().opacity());
        let pressed = press(ui, &resp);
        let s = 1.0 - PRESS_DEPTH * pressed;
        if s < 1.0 {
            let tr = scale_about(rect.center(), s);
            for sh in &mut shapes {
                sh.transform(tr);
            }
        }
        painter.extend(shapes);
    }
    if enabled {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    }
}

pub fn button(ui: &mut egui::Ui, text: &str, kind: Kind) -> egui::Response {
    button_sized(ui, text, kind, Vec2::ZERO)
}

/// Botón que ocupa todo el ancho disponible.
pub fn wide_button(ui: &mut egui::Ui, text: &str, kind: Kind, h: f32) -> egui::Response {
    let w = ui.available_width();
    button_sized(ui, text, kind, egui::vec2(w, h))
}

// --- Selector de opciones (`seg`) -------------------------------------------------------

/// Control segmentado con pill deslizante por spring (`ui::widgets::animated_segmented_control`).
pub fn seg<T: PartialEq + Copy>(ui: &mut egui::Ui, v: &mut T, opts: &[(T, &str)]) -> bool {
    crate::ui::widgets::animated_segmented_control(ui, v, opts)
}

/// Segmentado del ancho de su contenido. Si las opciones no entran en el ancho disponible,
/// cae a un desplegable angosto (`DROPDOWN_W`).
pub fn seg_hug<T: PartialEq + Copy>(ui: &mut egui::Ui, v: &mut T, opts: &[(T, &str)]) -> bool {
    crate::ui::widgets::segmented_hug(ui, v, opts)
}

/// Ancho de un desplegable de ajustes (la columna de control puede ser más ancha).
pub const DROPDOWN_W: f32 = 250.0;

/// Desplegable que llena el ancho, como el del micrófono: para listas largas, que cambian según la PC o que se eligen
/// una vez. Si el texto elegido no entra se corta con "…" y se ve entero al pasar el mouse.
pub fn dropdown<T: PartialEq + Copy>(ui: &mut egui::Ui, v: &mut T, opts: &[(T, &str)]) -> bool {
    dropdown_width(ui, v, opts, f32::INFINITY)
}

/// Como `dropdown`, con un ancho máximo: el botón queda en `min(ancho libre, max_w)` y alineado a la derecha.
pub fn dropdown_width<T: PartialEq + Copy>(ui: &mut egui::Ui, v: &mut T, opts: &[(T, &str)], max_w: f32) -> bool {
    let current = opts.iter().find(|(o, _)| o == v).map_or("", |(_, l)| *l);
    let mut changed = false;
    let id = ui.next_auto_id();
    let width = ui.available_width().min(max_w);
    ui.scope(|ui| {
        // Limita el ancho disponible para que el texto largo no estire el botón más allá de `width`.
        ui.set_max_width(width);
        // Más aire entre el texto y la flecha para que los nombres largos no queden pegados.
        ui.spacing_mut().icon_spacing = 14.0;
        egui::ComboBox::from_id_salt(id)
            .width(width)
            .truncate()
            .selected_text(current)
            .show_ui(ui, |ui| {
                for (o, l) in opts {
                    changed |= ui.selectable_value(v, *o, *l).changed();
                }
            })
            .response
            .on_hover_text(current);
    });
    changed
}

/// Tarjeta de ajustes con estilo glass (delega en `ui::widgets::glass_card`).
pub fn card_panel(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    crate::ui::widgets::glass_card(ui, add);
}

/// Tarjeta destacada (lo principal de una página): glass elevado con más aire que `card`.
pub fn hero_card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    crate::ui::widgets::glass_card_elevated(ui, add);
}

/// Panel de contenido del estilo Estudio: superficie opaca con borde de 1 px y radio grande.
/// Ocupa todo el alto que le queda a la ventana para que el borde cierre contra el fondo.
pub fn content_panel(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) -> egui::Response {
    const PAD: f32 = 22.0;
    let t = crate::ui::theme::tokens();
    let avail = ui.available_size();
    let inner = (avail - Vec2::splat(2.0 * PAD)).max(Vec2::new(120.0, 80.0));
    let frame = egui::Frame::none()
        .fill(t.panel_fill)
        .stroke(Stroke::new(t.border_width, t.panel_stroke_top))
        .rounding(t.corner_radius_lg)
        .inner_margin(Margin::same(PAD));
    frame
        .show(ui, |ui| {
            ui.set_min_size(inner);
            add(ui);
        })
        .response
}

pub fn caption(ui: &mut egui::Ui, title: &str) {
    ui.label(RichText::new(title.to_uppercase()).size(11.5).color(colors::faint()).extra_letter_spacing(1.2));
    ui.add_space(4.0);
}

pub fn divider(ui: &mut egui::Ui) {
    let w = ui.available_width();
    let (r, _) = ui.allocate_exact_size(egui::vec2(w, 1.0), Sense::hover());
    ui.painter().hline(r.x_range(), r.center().y, Stroke::new(1.0_f32, line()));
}

/// Fila "etiqueta | control": etiqueta a la izquierda y control en una columna de ancho fijo,
/// ambos centrados verticalmente en `CONTROL_HEIGHT`. El control siempre ocupa el mismo ancho
/// (`CONTROL_WIDTH`) para que todas las filas queden alineadas en columna.
pub fn row(ui: &mut egui::Ui, label: &str, label_w: f32, add: impl FnOnce(&mut egui::Ui)) {
    let width = ui.available_width().max(CONTROL_HEIGHT);
    let label_w = label_w.max(0.0);
    let control_w = crate::ui::theme::CONTROL_WIDTH.min((width - label_w - COLUMN_GAP).max(80.0));
    let row_h = CONTROL_HEIGHT.max(40.0);
    ui.allocate_ui_with_layout(
        egui::vec2(width, row_h),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.allocate_ui_with_layout(egui::vec2(label_w, row_h), Layout::left_to_right(Align::Center), |ui| {
                ui.set_width(label_w);
                ui.add(egui::Label::new(RichText::new(label).color(text())).truncate());
            });
            ui.add_space(COLUMN_GAP);
            ui.allocate_ui_with_layout(egui::vec2(control_w, row_h), Layout::left_to_right(Align::Center), |ui| {
                ui.set_min_height(row_h);
                ui.set_max_width(control_w);
                ui.spacing_mut().item_spacing.x = 8.0;
                add(ui);
            });
        },
    );
}

/// Encabezado de página de Ajustes: ícono en un cuadrado redondeado de 40 px, título y subtítulo.
pub fn page_header(ui: &mut egui::Ui, icon: Glyph, title: &str, subtitle: &str) {
    const ICON_BOX: f32 = 40.0;
    const GAP: f32 = 14.0;
    const TITLE_GAP: f32 = 4.0;
    const TITLE_SIZE: f32 = 22.0;
    const SUB_SIZE: f32 = 13.5;
    let total = ui.available_width();
    let top = ui.available_rect_before_wrap().min;
    let text_w = (total - ICON_BOX - GAP).max(80.0);
    let title_font = FontId::new(TITLE_SIZE, bold());
    let sub_font = FontId::proportional(SUB_SIZE);
    let title_g = ui.painter().layout_job(LayoutJob::simple(title.to_owned(), title_font, Color32::PLACEHOLDER, text_w));
    let sub_g = (!subtitle.is_empty()).then(|| ui.painter().layout_job(LayoutJob::simple(subtitle.to_owned(), sub_font, Color32::PLACEHOLDER, text_w)));
    let text_h = title_g.size().y + sub_g.as_ref().map_or(0.0, |g| TITLE_GAP + g.size().y);
    let h = ICON_BOX.max(text_h);
    let t = crate::ui::theme::tokens();
    let icon_rect = Rect::from_min_size(egui::pos2(top.x, top.y + (h - ICON_BOX) / 2.0), Vec2::splat(ICON_BOX));
    let p = ui.painter();
    p.rect_filled(icon_rect, t.corner_radius_md, t.card_fill);
    p.rect_stroke(icon_rect.shrink(0.5), t.corner_radius_md, Stroke::new(t.border_width.min(1.0), t.panel_stroke_top));
    p.extend(glyph(icon, icon_rect.center(), 18.0, accent()));
    let text_x = top.x + ICON_BOX + GAP;
    let text_y = top.y + (h - text_h) / 2.0;
    let title_h = title_g.size().y;
    p.galley(egui::pos2(text_x, text_y), title_g, text());
    if let Some(g) = sub_g {
        p.galley(egui::pos2(text_x, text_y + title_h + TITLE_GAP), g, muted());
    }
    ui.allocate_space(egui::vec2(total, h));
}

/// Fila de ajuste: título y descripción de una línea (qué cambia al tocarlo) a la izquierda, control a la derecha.
/// Mínimo 44 px de alto; dibuja la línea fina que la separa de la fila anterior de la misma tarjeta.
/// Si no hay ancho para los dos, el control pasa abajo. El control se agrega de derecha a izquierda
/// (el primer widget queda pegado al borde derecho).
pub fn setting_row(ui: &mut egui::Ui, title: &str, desc: &str, add: impl FnOnce(&mut egui::Ui)) {
    const PAD_Y: f32 = 12.0;
    const MIN_H: f32 = 44.0;
    const GAP_X: f32 = 24.0;
    const GAP_Y: f32 = 10.0;
    const MIN_TEXT: f32 = 190.0;
    const MAX_CTRL: f32 = 400.0;
    const SIDE_BY_SIDE: f32 = 540.0;
    const CTRL_BAND: f32 = 36.0;
    const TITLE_SIZE: f32 = 14.5;
    const DESC_SIZE: f32 = 12.5;
    const TITLE_GAP: f32 = 3.0;

    let total = ui.available_width();
    let origin = ui.available_rect_before_wrap().min;
    // La primera fila de la tarjeta no lleva línea arriba; las demás sí.
    let first = origin.y <= ui.max_rect().top() + 0.5;
    let sep = if first { 0.0 } else { 1.0 };
    if !first {
        ui.painter().hline(origin.x..=(origin.x + total), origin.y + 0.5, Stroke::new(1.0_f32, line()));
    }
    let top = origin.y + sep;
    let wide = total >= SIDE_BY_SIDE;
    let (text_w, ctrl_w) = if wide {
        let ctrl_w = (total - MIN_TEXT - GAP_X).clamp(120.0, MAX_CTRL);
        (total - ctrl_w - GAP_X, ctrl_w)
    } else {
        (total, total)
    };
    let title_g = ui.painter().layout_job(LayoutJob::simple(title.to_owned(), FontId::new(TITLE_SIZE, bold()), Color32::PLACEHOLDER, text_w));
    let desc_g = (!desc.is_empty()).then(|| ui.painter().layout_job(LayoutJob::simple(desc.to_owned(), FontId::proportional(DESC_SIZE), Color32::PLACEHOLDER, text_w)));
    let title_h = title_g.size().y;
    let text_h = title_h + desc_g.as_ref().map_or(0.0, |g| TITLE_GAP + g.size().y);

    let height = if wide {
        let row_h = (text_h + 2.0 * PAD_Y).max(MIN_H);
        let text_y = top + (row_h - text_h) / 2.0;
        let p = ui.painter();
        p.galley(egui::pos2(origin.x, text_y), title_g, text());
        if let Some(g) = desc_g {
            p.galley(egui::pos2(origin.x, text_y + title_h + TITLE_GAP), g, muted());
        }
        let ctrl_rect = Rect::from_min_size(egui::pos2(origin.x + total - ctrl_w, top), egui::vec2(ctrl_w, row_h));
        let mut ctrl_ui = ui.new_child(egui::UiBuilder::new().max_rect(ctrl_rect).layout(Layout::right_to_left(Align::Center)));
        ctrl_ui.spacing_mut().item_spacing.x = 8.0;
        add(&mut ctrl_ui);
        row_h
    } else {
        let text_y = top + PAD_Y;
        let p = ui.painter();
        p.galley(egui::pos2(origin.x, text_y), title_g, text());
        if let Some(g) = desc_g {
            p.galley(egui::pos2(origin.x, text_y + title_h + TITLE_GAP), g, muted());
        }
        let ctrl_top = text_y + text_h + GAP_Y;
        let ctrl_rect = Rect::from_min_size(egui::pos2(origin.x, ctrl_top), egui::vec2(total, CTRL_BAND));
        let mut ctrl_ui = ui.new_child(egui::UiBuilder::new().max_rect(ctrl_rect).layout(Layout::right_to_left(Align::Center)));
        ctrl_ui.spacing_mut().item_spacing.x = 8.0;
        add(&mut ctrl_ui);
        PAD_Y + text_h + GAP_Y + CTRL_BAND + PAD_Y
    };
    ui.allocate_space(egui::vec2(total, sep + height));
}

/// Etiqueta chica tipo pill con tinte y borde nítido del color semántico.
pub fn badge(ui: &mut egui::Ui, text: &str, color: Color32) -> egui::Response {
    let t = crate::ui::theme::tokens();
    let [r, g, b, _] = color.to_srgba_unmultiplied();
    // En oscuro, el mismo tinte tapaba el texto con su propio color.
    let fill = Color32::from_rgba_unmultiplied(r, g, b, if t.dark { 10 } else { 46 });
    let stroke = Color32::from_rgba_unmultiplied(r, g, b, 210);
    let rounding = if t.finish == crate::ui::theme::SurfaceFinish::Brutalist { t.corner_radius_sm.min(2.0) } else { t.pill_radius.min(999.0) };
    egui::Frame::none()
        .fill(fill)
        .stroke(Stroke::new(t.border_width.max(1.0), stroke))
        .rounding(rounding)
        .inner_margin(Margin::symmetric(10.0, 4.0))
        .show(ui, |ui| ui.label(RichText::new(text).family(bold()).size(11.5).color(color)))
        .response
}

/// Punto de estado (grabando, en pausa, error), con un halo del mismo color: se ve de lejos sin moverse.
pub fn status_dot(ui: &mut egui::Ui, color: Color32) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), Sense::hover());
    ui.painter().circle_filled(r.center(), 6.5, color.gamma_multiply(0.22));
    ui.painter().circle_filled(r.center(), 4.0, color);
}

pub fn toggle(ui: &mut egui::Ui, on: &mut bool) -> egui::Response {
    crate::ui::widgets::animated_toggle(ui, on)
}

/// 100 ns -> "1:05.25" (o "1:02:05.25" desde una hora)
pub fn fmt_time(t: i64) -> String {
    let cs = (t.max(0) / 100_000) as u64; // centésimas
    format!("{}.{:02}", fmt_clock(cs / 100), cs % 100)
}

/// Segundos -> "1:05" (o "1:02:05" desde una hora)
pub fn fmt_clock(s: u64) -> String {
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// Reemplaza cada dígito ASCII por '0' (el más ancho en Plus Jakarta Sans) y conserva separadores y el resto:
/// sirve para medir una plantilla de ancho estable mientras cambian los números de un tiempo.
pub fn digit_template(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_digit() { '0' } else { c }).collect()
}

/// Bytes -> "850 MB" o "2.05 GB" (en español y portugués, con coma decimal: "2,05 GB")
pub fn fmt_bytes(b: f64) -> String {
    let s = if b >= 1e9 {
        format!("{:.2} GB", b / 1e9)
    } else {
        format!("{:.0} MB", (b / 1e6).max(1.0))
    };
    if crate::i18n::lang() == crate::i18n::Lang::En {
        s
    } else {
        s.replacen('.', ",", 1)
    }
}

/// 1284 -> "1.284" (en inglés, "1,284")
pub fn fmt_count(n: usize) -> String {
    let d = n.to_string();
    let sep = tr!('.', ',', '.');
    let mut out = String::new();
    for (i, c) in d.chars().enumerate() {
        if i > 0 && (d.len() - i).is_multiple_of(3) {
            out.push(sep);
        }
        out.push(c);
    }
    out
}

/// Segundos -> "45 s", "2 min", "2 min 30 s"
pub fn fmt_secs(s: u32) -> String {
    match (s / 60, s % 60) {
        (0, s) => format!("{s} s"),
        (m, 0) => format!("{m} min"),
        (m, s) => format!("{m} min {s} s"),
    }
}

/// Contenedor centrado de ancho máximo (para ventanas maximizadas).
pub fn centered(ui: &mut egui::Ui, max_w: f32, add: impl FnOnce(&mut egui::Ui)) {
    let avail = ui.available_width();
    let w = avail.min(max_w);
    let pad = ((avail - w) / 2.0).max(0.0);
    ui.horizontal_top(|ui| {
        ui.add_space(pad);
        ui.vertical(|ui| {
            ui.set_width(w);
            add(ui);
        });
    });
}

/// Aire mínimo entre un diálogo y los bordes de la ventana, cuando esta es más angosta que el diálogo.
const MODAL_MARGIN: f32 = 24.0;

/// Diálogo modal: encabezado (título, descripción y X), cuerpo y pie con botones.
/// Dentro de `add` usar `modal_body` y `modal_footer`. Devuelve true si se tocó la X o Esc.
pub fn modal(ctx: &egui::Context, id: &str, title: &str, subtitle: &str, width: f32, add: impl FnOnce(&mut egui::Ui)) -> bool {
    let screen = ctx.screen_rect();
    let win_id = egui::Id::new((id, "win"));
    let e = modal_entrance(ctx, win_id);
    egui::Area::new(egui::Id::new((id, "dim")))
        .order(egui::Order::Middle)
        .fixed_pos(screen.min)
        .fade_in(false)
        .show(ctx, |ui| {
            ui.painter().rect_filled(screen, 0.0, SCRIM.gamma_multiply(e));
            ui.allocate_response(screen.size(), Sense::click());
        });
    let mut close = ctx.input(|i| i.key_pressed(egui::Key::Escape));
    let scale = if reduced_motion() { 1.0 } else { 0.97 + 0.03 * e };
    ctx.set_transform_layer(egui::LayerId::new(egui::Order::Foreground, win_id), if scale < 1.0 { scale_about(screen.center(), scale) } else { TSTransform::IDENTITY });
    egui::Area::new(win_id)
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .fade_in(false)
        .show(ctx, |ui| {
            ui.multiply_opacity(e);
            let t = crate::ui::theme::tokens();
            egui::Frame::none()
                .fill(t.overlay_fill)
                .stroke(Stroke::new(t.border_width, t.panel_stroke_top))
                .rounding(t.corner_radius_lg)
                .shadow(t.shadow_elevation_2)
                .show(ui, |ui| {
                    // En una ventana angosta, el diálogo se achica para dejar aire a los costados.
                    ui.set_width(width.min(screen.width() - 2.0 * MODAL_MARGIN));
                    ui.spacing_mut().item_spacing = egui::vec2(8.0, 0.0);
                    // Encabezado: el título y la descripción en lo que deja la X.
                    egui::Frame::none().inner_margin(Margin { left: 26.0, right: 18.0, top: 20.0, bottom: 18.0 }).show(ui, |ui| {
                        ui.horizontal_top(|ui| {
                            let text_w = ui.available_width() - CLOSE_SIZE - ui.spacing().item_spacing.x;
                            ui.vertical(|ui| {
                                ui.set_width(text_w);
                                ui.spacing_mut().item_spacing.y = 4.0;
                                ui.label(RichText::new(title).family(bold()).size(19.0).color(text()));
                                if !subtitle.is_empty() {
                                    ui.label(RichText::new(subtitle).color(muted()));
                                }
                            });
                            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                                if close_button(ui).clicked() {
                                    close = true;
                                }
                            });
                        });
                    });
                    full_line(ui);
                    add(ui);
                });
        });
    close
}

/// Progreso (0 a 1, ya con curva) de la entrada del diálogo. Empieza de nuevo cada vez que se abre
/// (un cuadro sin dibujarlo cuenta como cerrado). Si se abrió con una tecla (F1, Ctrl+E, Alt+F4)
/// aparece de una: lo que se dispara con el teclado no se anima.
fn modal_entrance(ctx: &egui::Context, win_id: egui::Id) -> f32 {
    let key = win_id.with("entrance");
    // Leer la entrada antes de `data_mut`: dentro de esa clausura el contexto ya está bloqueado.
    let (now, by_key) = ctx.input(|i| (i.time, i.events.iter().any(|e| matches!(e, egui::Event::Key { pressed: true, .. }))));
    let pass = ctx.cumulative_pass_nr();
    let (t0, instant) = ctx.data_mut(|d| {
        let prev = d.get_temp::<(f64, bool, u64)>(key);
        let (t0, instant) = match prev {
            Some((t0, instant, last)) if last + 1 >= pass => (t0, instant),
            _ => (now, by_key),
        };
        d.insert_temp(key, (t0, instant, pass));
        (t0, instant)
    });
    if instant {
        return 1.0;
    }
    let p = (((now - t0) as f32) / T_MODAL).clamp(0.0, 1.0);
    if p < 1.0 {
        ctx.request_repaint();
    }
    ease_out(p)
}

/// Cuerpo del modal (con márgenes y separación entre filas).
pub fn modal_body(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::none().inner_margin(Margin::symmetric(26.0, 20.0)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing = egui::vec2(8.0, 10.0);
        add(ui);
    });
}

/// Pie del modal: fondo apenas distinto y botones.
pub fn modal_footer(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    full_line(ui);
    let t = crate::ui::theme::tokens();
    egui::Frame::none()
        .fill(t.modal_footer)
        .rounding(egui::Rounding { nw: 0.0, ne: 0.0, sw: t.corner_radius_lg, se: t.corner_radius_lg })
        .inner_margin(Margin::symmetric(26.0, 16.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                add(ui);
            });
        });
}

/// Caja destacada dentro de un modal (resúmenes, avisos).
pub fn note_box(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    let t = crate::ui::theme::tokens();
    egui::Frame::none()
        .fill(t.control_fill)
        .stroke(Stroke::new(t.border_width.min(1.0), t.panel_stroke_top))
        .rounding(t.corner_radius_md)
        .inner_margin(Margin::symmetric(16.0, 14.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            add(ui);
        });
}

fn full_line(ui: &mut egui::Ui) {
    let r = ui.max_rect();
    let (strip, _) = ui.allocate_exact_size(egui::vec2(r.width(), 1.0), Sense::hover());
    ui.painter().hline(r.x_range(), strip.center().y, Stroke::new(1.0_f32, line()));
}

/// Lado de la X de un diálogo.
const CLOSE_SIZE: f32 = 32.0;

fn close_button(ui: &mut egui::Ui) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(CLOSE_SIZE), Sense::click());
    let mut shapes = Vec::new();
    if resp.hovered() {
        shapes.push(Shape::rect_filled(rect, 6.0, control_hover()));
    }
    let c = rect.center();
    let s = 5.5;
    let stroke = Stroke::new(1.6_f32, if resp.hovered() { text() } else { muted() });
    shapes.push(Shape::line_segment([c + egui::vec2(-s, -s), c + egui::vec2(s, s)], stroke));
    shapes.push(Shape::line_segment([c + egui::vec2(-s, s), c + egui::vec2(s, -s)], stroke));
    paint_pressed(ui, c, press(ui, &resp), PRESS_DEPTH_ICON, shapes);
    resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tr!("Cerrar (Esc)", "Close (Esc)", "Fechar (Esc)"))
}

/// Tecla física dibujada (como en la web): muestra el atajo y se toca para cambiarlo.
/// Al apretarla la cara baja hasta el borde, como una tecla de verdad.
/// `waiting` = esperando que el usuario apriete la tecla nueva.
pub fn keycap(ui: &mut egui::Ui, label: &str, waiting: bool) -> egui::Response {
    const H: f32 = 76.0;
    const LIP: f32 = 5.0;
    // El nombre puede ser largo ("Ctrl + Shift + F12"): achicar la letra para que entre. En una ventana angosta la
    // tecla no pasa de la mitad del lugar, así queda espacio para el texto de al lado.
    let max_w = 280.0_f32.min(ui.available_width() / 2.0).max(96.0);
    let mut size = 26.0;
    let mut galley = ui.painter().layout_no_wrap(label.to_owned(), FontId::new(size, bold()), text());
    while galley.size().x > max_w - 36.0 && size > 13.0 {
        size -= 1.0;
        galley = ui.painter().layout_no_wrap(label.to_owned(), FontId::new(size, bold()), text());
    }
    let w = (galley.size().x + 44.0).clamp(96.0, max_w);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, H), Sense::click());
    if ui.is_rect_visible(rect) {
        let t = press(ui, &resp);
        let hover = if resp.hovered() || waiting { 1.0 } else { 0.0 };
        let p = ui.painter();
        let body = egui::Rect::from_min_max(rect.min + egui::vec2(0.0, LIP), rect.max);
        p.rect_filled(body, 12.0, colors::keycap_body());
        let face = egui::Rect::from_min_size(rect.min + egui::vec2(0.0, LIP * t), egui::vec2(w, H - LIP));
        p.rect_filled(face, 12.0, colors::keycap_face(hover));
        let edge = if waiting { strong() } else { colors::keycap_edge(hover) };
        p.rect_stroke(face.shrink(0.5), 12.0, Stroke::new(if waiting { 1.5_f32 } else { 1.0 }, edge));
        let col = if waiting { muted() } else { text() };
        // Etiqueta abajo a la izquierda, como en un teclado.
        let pos = egui::pos2(face.left() + 18.0, face.bottom() - 14.0 - galley.size().y);
        p.galley(p.round_pos_to_pixels(pos), galley, col);
    }
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Logo cuadrado de la marca (Botox). Con el easter egg de Xaste activo, el logo de Xaste.
/// Se dibuja en una caja fija `size × size` respetando la proporción del cuadrado original.
pub fn app_mark(ui: &mut egui::Ui, size: f32) {
    let (r, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    if !ui.is_rect_visible(r) {
        return;
    }
    // Snap a píxeles físicos para que el logo no caiga entre medios píxeles y se vea nítido.
    let ppp = ui.ctx().pixels_per_point();
    let snap = |v: f32| (v * ppp).round() / ppp;
    let r = Rect::from_min_max(
        Pos2::new(snap(r.min.x), snap(r.min.y)),
        Pos2::new(snap(r.max.x), snap(r.max.y)),
    );
    let tex = if crate::easter::enabled() { xaste_texture(ui.ctx()) } else { botox_texture(ui.ctx()) };
    ui.painter().image(
        tex.id(),
        r,
        Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, 1.0)),
        Color32::WHITE,
    );
}

fn botox_texture(ctx: &egui::Context) -> egui::TextureHandle {
    let id = egui::Id::new("botox_app_mark");
    if let Some(t) = ctx.data(|d| d.get_temp::<egui::TextureHandle>(id)) {
        return t;
    }
    let img = egui::ColorImage::from_rgba_unmultiplied([64, 64], crate::ui_kit::icon::botox_rgba_source());
    let tex = ctx.load_texture("botox_app_mark", img, egui::TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, tex.clone()));
    tex
}

fn xaste_texture(ctx: &egui::Context) -> egui::TextureHandle {
    let id = egui::Id::new("xaste_app_mark");
    if let Some(t) = ctx.data(|d| d.get_temp::<egui::TextureHandle>(id)) {
        return t;
    }
    let img = egui::ColorImage::from_rgba_unmultiplied([256, 256], crate::ui_kit::icon::xaste_rgba_source());
    let tex = ctx.load_texture("xaste_app_mark", img, egui::TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, tex.clone()));
    tex
}

/// Una línea de texto (toma el color al dibujarla), cortada con "…" si pasa de `max_w`.
pub fn one_line(painter: &egui::Painter, text: impl Into<String>, font: FontId, max_w: f32) -> Arc<Galley> {
    let mut job = LayoutJob::simple_singleline(text.into(), font, Color32::PLACEHOLDER);
    job.wrap = TextWrapping::truncate_at_width(max_w);
    painter.layout_job(job)
}

/// Recuadro de selección (en la biblioteca y en la línea de tiempo), sin animar.
pub fn marquee(painter: &egui::Painter, r: Rect) {
    if colors::ui_is_light() {
        painter.rect_filled(r, 2.0, selection().gamma_multiply(0.2));
        painter.rect_stroke(r, 2.0, Stroke::new(1.5_f32, accent()));
    } else {
        painter.rect_filled(r, 2.0, WHITE.gamma_multiply(0.08));
        painter.rect_stroke(r, 2.0, Stroke::new(1.0_f32, WHITE.gamma_multiply(0.6)));
    }
}

/// Botón de tamaño fijo: si el texto no entra se corta con "…" y el texto entero aparece al pasar el mouse.
pub fn button_fit(ui: &mut egui::Ui, glyph: Option<Glyph>, text: &str, kind: Kind, size: Vec2) -> egui::Response {
    let font = TextStyle::Button.resolve(ui.style());
    let icon_w = if glyph.is_some() { GLYPH_W + GLYPH_GAP } else { 0.0 };
    let g = one_line(ui.painter(), text.to_owned(), font, size.x - icon_w - 2.0 * ui.spacing().button_padding.x);
    if !g.elided {
        return button_impl(ui, glyph, text, kind, size);
    }
    let shown: String = g.rows.iter().flat_map(|r| r.glyphs.iter().map(|g| g.chr)).collect();
    button_impl(ui, glyph, &shown, kind, size).on_hover_text(text)
}

/// Color estable de un juego (el mismo nombre da siempre el mismo) para la inicial de su chip.
pub fn game_color(key: &str) -> Color32 {
    const PALETTE: [Color32; 8] = [
        Color32::from_rgb(5, 150, 105),
        Color32::from_rgb(37, 99, 235),
        Color32::from_rgb(124, 58, 237),
        Color32::from_rgb(217, 119, 6),
        Color32::from_rgb(225, 29, 72),
        Color32::from_rgb(8, 145, 178),
        Color32::from_rgb(194, 65, 12),
        Color32::from_rgb(101, 163, 13),
    ];
    let mut h: u32 = 2_166_136_261;
    for b in key.bytes() {
        h ^= u32::from(b);
        h = h.wrapping_mul(16_777_619);
    }
    PALETTE[(h as usize) % PALETTE.len()]
}

/// Píldora de filtro con texto y, si hay, un contador a la derecha. La activa se destaca.
pub fn chip(ui: &mut egui::Ui, label: &str, count: Option<usize>, active: bool) -> egui::Response {
    const H: f32 = 30.0;
    const PAD: f32 = 13.0;
    let t = crate::ui::theme::tokens();
    let font = if active { FontId::new(13.0, bold()) } else { FontId::proportional(13.0) };
    let text = ui.painter().layout_no_wrap(label.to_owned(), font, Color32::PLACEHOLDER);
    let text_w = text.size().x;
    let count_g = count.map(|n| ui.painter().layout_no_wrap(crate::ui_kit::theme::fmt_count(n), FontId::proportional(12.0), Color32::PLACEHOLDER));
    let count_w = count_g.as_ref().map_or(0.0, |g| 6.0 + g.size().x);
    let w = (2.0 * PAD + text_w + count_w).max(44.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, H), Sense::click());
    if ui.is_rect_visible(rect) {
        let radius = if t.finish == crate::ui::theme::SurfaceFinish::Brutalist { t.corner_radius_sm.min(2.0) } else { t.corner_radius_md.min(10.0) };
        let mut shapes = Vec::new();
        let fill = if active { t.nav_active } else if resp.hovered() { t.control_hover } else { t.card_fill };
        shapes.push(Shape::rect_filled(rect, radius, fill));
        shapes.push(Shape::rect_stroke(rect.shrink(0.5), radius, Stroke::new(t.border_width.min(1.0), t.panel_stroke_top)));
        let fg = if active { t.nav_active_fg } else if resp.hovered() { t.text_primary } else { t.text_secondary };
        shapes.push(Shape::galley(Pos2::new(rect.left() + PAD, rect.center().y - text.size().y / 2.0), text, fg));
        if let Some(g) = count_g {
            let col = if active { t.accent } else { t.text_faint };
            shapes.push(Shape::galley(Pos2::new(rect.left() + PAD + text_w + 6.0, rect.center().y - g.size().y / 2.0), g, col));
        }
        paint_pressed(ui, rect.center(), press(ui, &resp), PRESS_DEPTH, shapes);
    }
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

fn key_button_impl(ui: &mut egui::Ui, glyph: Option<Glyph>, label: &str, key: Option<&str>, kind: Kind, enabled: bool) -> egui::Response {
    let t = crate::ui::theme::tokens();
    let galley = ui.painter().layout_no_wrap(label.to_owned(), FontId::proportional(14.0), Color32::PLACEHOLDER);
    let key_g = key.map(|k| ui.painter().layout_no_wrap(k.to_owned(), FontId::new(11.5, bold()), Color32::PLACEHOLDER));
    let key_w = key_g.as_ref().map_or(0.0, |g| g.size().x + 14.0);
    let key_gap = if key_g.is_some() { 9.0 } else { 0.0 };
    let icon_w = glyph.map_or(0.0, |_| GLYPH_W + GLYPH_GAP);
    let h = CONTROL_HEIGHT;
    let w = (2.0 * 12.0 + icon_w + galley.size().x + key_gap + key_w).max(h);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), if enabled { Sense::click() } else { Sense::hover() });
    if ui.is_rect_visible(rect) {
        let (fill, fg) = kind_colors(kind, enabled, resp.hovered(), resp.is_pointer_button_down_on());
        let radius = if t.finish == crate::ui::theme::SurfaceFinish::Brutalist { t.corner_radius_sm.min(2.0) } else { t.corner_radius_md.min(h * 0.5) };
        let primary = matches!(kind, Kind::Primary | Kind::Selected | Kind::Accent);
        let mut shapes = Vec::new();
        if primary && enabled && t.finish != crate::ui::theme::SurfaceFinish::Brutalist {
            let glow = egui::epaint::Shadow {
                offset: egui::vec2(0.0, 2.0),
                blur: 10.0,
                spread: 0.0,
                color: Color32::from_rgba_unmultiplied(t.accent.r(), t.accent.g(), t.accent.b(), if resp.hovered() { 56 } else { 34 }),
            };
            shapes.push(Shape::from(glow.as_shape(rect, radius)));
        }
        if fill != Color32::TRANSPARENT {
            shapes.push(Shape::rect_filled(rect, radius, fill));
        }
        if kind == Kind::Secondary || kind == Kind::Ghost || kind == Kind::Danger || t.finish == crate::ui::theme::SurfaceFinish::Brutalist {
            let c = if enabled { t.panel_stroke_top } else { line() };
            let bw = if t.finish == crate::ui::theme::SurfaceFinish::Brutalist && enabled { t.border_width } else { t.border_width.min(1.0) };
            shapes.push(Shape::rect_stroke(rect.shrink(bw * 0.5), radius, Stroke::new(bw, c)));
        }
        let content_w = icon_w + galley.size().x + key_gap + key_w;
        let left = rect.center().x - content_w / 2.0;
        if let Some(g) = glyph {
            shapes.extend(glyph_shapes(g, Pos2::new(left + GLYPH_W / 2.0, rect.center().y), fg));
        }
        let text_x = left + icon_w;
        shapes.push(Shape::galley(Pos2::new(text_x, rect.center().y - galley.size().y / 2.0), galley.clone(), fg));
        if let Some(kg) = key_g {
            let kr = Rect::from_min_size(Pos2::new(text_x + galley.size().x + key_gap, rect.center().y - 10.0), Vec2::new(key_w, 20.0));
            let kfill = if enabled { Color32::from_rgba_unmultiplied(0, 0, 0, if t.dark { 58 } else { 30 }) } else { Color32::TRANSPARENT };
            shapes.push(Shape::rect_filled(kr, t.corner_radius_sm.min(6.0), kfill));
            if !enabled {
                shapes.push(Shape::rect_stroke(kr.shrink(0.5), t.corner_radius_sm.min(6.0), Stroke::new(1.0_f32, fg.gamma_multiply(0.35))));
            }
            shapes.push(Shape::galley(Pos2::new(kr.center().x - kg.size().x / 2.0, kr.center().y - kg.size().y / 2.0), kg, fg));
        }
        let dt = crate::ui::motion::frame_dt(ui.ctx());
        let hover_t = if enabled && resp.hovered() { 1.0 } else { 0.0 };
        let hover = crate::ui::motion::animate_spring(ui.ctx(), resp.id.with("key_hover"), hover_t, dt, crate::ui::motion::SpringPreset::Hover);
        let scale = 1.0 + 0.015 * hover;
        if (scale - 1.0).abs() > 0.0001 {
            let tr = scale_about(rect.center(), scale);
            for sh in &mut shapes {
                sh.transform(tr);
            }
        }
        let mut painter = ui.painter().clone().with_layer_id(ui.layer_id());
        painter.set_opacity(ui.painter().opacity());
        let pressed = press(ui, &resp);
        let s = 1.0 - PRESS_DEPTH * pressed;
        if s < 1.0 {
            let tr = scale_about(rect.center(), s);
            for sh in &mut shapes {
                sh.transform(tr);
            }
        }
        painter.extend(shapes);
    }
    if enabled {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    }
}

/// Botón principal con el atajo dibujado como una tecla al lado ("Guardar clip [F9]").
pub fn primary_key_button(ui: &mut egui::Ui, glyph: Option<Glyph>, label: &str, key: &str) -> egui::Response {
    key_button_impl(ui, glyph, label, Some(key), Kind::Primary, true)
}

/// Botón con tecla (o sin ella) en el estilo pedido; puede estar deshabilitado.
pub fn key_button(ui: &mut egui::Ui, glyph: Option<Glyph>, label: &str, key: Option<&str>, kind: Kind, enabled: bool) -> egui::Response {
    key_button_impl(ui, glyph, label, key, kind, enabled)
}

/// Botón con una tuerca dibujada (ajustes del editor).
pub fn gear_button(ui: &mut egui::Ui) -> egui::Response {
    // Ligeramente más chico que los controles (32 px) para que respire en la topbar.
    let side = CONTROL_HEIGHT - 2.0;
    let (w, h) = (side, side);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
    let c = rect.center();
    let col = if resp.hovered() { text() } else { icon() };
    let mut shapes = vec![
        Shape::rect_filled(rect, 6.0, if resp.hovered() { control_hover() } else { Color32::TRANSPARENT }),
        Shape::rect_stroke(rect.shrink(0.5), 6.0, Stroke::new(1.0_f32, border())),
    ];
    for i in 0..8 {
        let a = i as f32 * std::f32::consts::TAU / 8.0;
        let d = egui::vec2(a.cos(), a.sin());
        shapes.push(Shape::line_segment([c + d * 6.0, c + d * 9.5], Stroke::new(3.2_f32, col)));
    }
    shapes.push(Shape::circle_stroke(c, 6.0, Stroke::new(2.4_f32, col)));
    shapes.push(Shape::circle_filled(c, 2.2, col));
    paint_pressed(ui, c, press(ui, &resp), PRESS_DEPTH_ICON, shapes);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Botón redondo de reproducir / pausar.
pub fn play_button(ui: &mut egui::Ui, playing: bool, size: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), if ui.is_enabled() { Sense::click() } else { Sense::hover() });
    let fill = if !ui.is_enabled() {
        control_hover()
    } else if resp.hovered() {
        primary_hover()
    } else {
        strong()
    };
    let c = rect.center();
    let icon = on_strong();
    let mut shapes = vec![Shape::circle_filled(c, size / 2.0, fill)];
    let k = size / 40.0;
    if playing {
        shapes.push(Shape::rect_filled(Rect::from_center_size(c - egui::vec2(5.0 * k, 0.0), egui::vec2(4.5 * k, 15.0 * k)), 1.0, icon));
        shapes.push(Shape::rect_filled(Rect::from_center_size(c + egui::vec2(5.0 * k, 0.0), egui::vec2(4.5 * k, 15.0 * k)), 1.0, icon));
    } else {
        let pts = vec![c + egui::vec2(-5.0, -8.5) * k, c + egui::vec2(-5.0, 8.5) * k, c + egui::vec2(9.0, 0.0) * k];
        shapes.push(Shape::convex_polygon(pts, icon, Stroke::NONE));
    }
    paint_pressed(ui, c, press(ui, &resp), PRESS_DEPTH_ICON, shapes);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;


    /// Tildes, ñ, ç y ã/õ de los tres idiomas.
    const ACENTOS: &str = "ÁÉÍÓÚÜÑáéíóúüñÇçÃãÕõÂâÊêÔôÀà";

    #[test]
    fn registra_las_catorce_caras_de_jakarta() {
        let fonts = font_definitions();
        let mut caras = 0;
        for face in JAKARTA_FACES {
            let key = jakarta_key(face.weight, face.italic);
            let family = jakarta_weight(face.weight, face.italic);
            assert_eq!(family, FontFamily::Name(key.into()));
            assert!(fonts.font_data.contains_key(key), "falta la cara {key}");
            let chain = fonts.families.get(&family).unwrap_or_else(|| panic!("falta la familia {key}"));
            assert_eq!(chain.first().map(String::as_str), Some(key));
            caras += 1;
        }
        assert_eq!(caras, 14);
        assert_eq!(fonts.families.get(&FontFamily::Proportional).unwrap().first().map(String::as_str), Some("jakarta-400"));
        assert_eq!(fonts.families.get(&FontFamily::Monospace).unwrap().first().map(String::as_str), Some("jakarta-400"));
        assert_eq!(fonts.families.get(&bold()).unwrap().first().map(String::as_str), Some("jakarta-600"));
        assert_eq!(fonts.families.get(&italic()).unwrap().first().map(String::as_str), Some("jakarta-400i"));
        if windows_font("segoeui.ttf").is_some() {
            let chain = &fonts.families[&FontFamily::Proportional];
            assert!(chain.iter().any(|f| f == "segoeui.ttf"), "los respaldos de Windows tienen que seguir al final");
            assert_eq!(chain.last().map(String::as_str), Some("Nirmala.ttc"));
        }
    }

    #[test]
    fn peso_mas_cercano_de_jakarta() {
        let name = |w: u16, i: bool| match jakarta_weight(w, i) {
            FontFamily::Name(n) => n.to_string(),
            other => panic!("familia inesperada: {other:?}"),
        };
        assert_eq!(name(200, false), "jakarta-200");
        assert_eq!(name(250, false), "jakarta-200");
        assert_eq!(name(450, false), "jakarta-400");
        assert_eq!(name(451, false), "jakarta-500");
        assert_eq!(name(650, true), "jakarta-600i");
        assert_eq!(name(900, false), "jakarta-800");
        assert_eq!(name(0, true), "jakarta-200i");
    }

    #[test]
    fn jakarta_dibuja_los_acentos_en_todas_las_familias() {
        // Solo caras de Jakarta, sin respaldos de Windows: si faltara un glifo en Jakarta, este test lo detecta.
        let mut fonts = egui::FontDefinitions::empty();
        add_jakarta_fonts(&mut fonts, &[]);
        assert_eq!(fonts.families.len(), 18);
        for chain in fonts.families.values() {
            assert_eq!(chain.len(), 1, "este test no tiene que tener respaldos");
        }
        let ctx = egui::Context::default();
        ctx.set_fonts(fonts);
        let _ = ctx.run(egui::RawInput::default(), |_| {});
        let mut families: Vec<FontFamily> = JAKARTA_FACES.iter().map(|f| jakarta_weight(f.weight, f.italic)).collect();
        families.extend([FontFamily::Proportional, FontFamily::Monospace, bold(), italic()]);
        assert_eq!(families.len(), 18);
        ctx.fonts(|f| {
            for family in &families {
                let id = FontId::new(16.0, family.clone());
                assert!(f.has_glyphs(&id, ACENTOS), "faltan glifos en {family:?}");
                let galley = f.layout_no_wrap(ACENTOS.to_owned(), id, Color32::WHITE);
                assert!(galley.size().x > 0.0 && galley.size().y > 0.0);
            }
        });
    }

    #[test]
    fn respaldos_de_windows_siguen_para_simbolos_y_cjk() {
        let ctx = egui::Context::default();
        ctx.set_fonts(font_definitions());
        let _ = ctx.run(egui::RawInput::default(), |_| {});
        ctx.fonts(|f| {
            if windows_font("seguisym.ttf").is_some() {
                assert!(f.has_glyph(&FontId::new(16.0, FontFamily::Proportional), '→'));
            }
            if windows_font("msyh.ttc").is_some() {
                assert!(f.has_glyph(&FontId::new(16.0, bold()), '中'));
            }
        });
    }

    #[test]
    fn plantilla_de_digitos_y_cero_mas_ancho() {
        assert_eq!(digit_template("0:00.00"), "0:00.00");
        assert_eq!(digit_template("11:11.11  /  2:05.09"), "00:00.00  /  0:00.00");
        assert_eq!(digit_template("sin números 1:05"), "sin números 0:00");
        let mut fonts = egui::FontDefinitions::empty();
        add_jakarta_fonts(&mut fonts, &[]);
        let ctx = egui::Context::default();
        ctx.set_fonts(fonts);
        let _ = ctx.run(egui::RawInput::default(), |_| {});
        ctx.fonts(|f| {
            let id = FontId::new(15.0, FontFamily::Proportional);
            let width = |s: &str| f.layout_no_wrap(s.to_owned(), id.clone(), Color32::WHITE).size().x;
            let zero = width("0");
            for d in '0'..='9' {
                let w = width(&d.to_string());
                assert!(zero + 0.01 >= w, "el dígito {d} ({w}) es más ancho que 0 ({zero})");
            }
            let time = "11:11.11  /  2:05.09";
            assert!(width(&digit_template(time)) + 0.01 >= width(time));
        });
    }

    fn glass_rect(fill: Color32, stroke: Stroke) -> Shape {
        Shape::Rect(egui::epaint::RectShape::new(
            Rect::from_min_max(Pos2::new(10.0, 10.0), Pos2::new(120.0, 50.0)),
            12.0,
            fill,
            stroke,
        ))
    }

    /// ¿El rect conserva relleno y un borde fino o translúcido a la vez (lo que el hook tiene que separar)?
    fn pending(r: &egui::epaint::RectShape, feather: f32) -> bool {
        r.fill.a() > 0 && !r.stroke.is_empty() && !(r.stroke.color.a() == 255 && r.stroke.width >= feather)
    }

    fn count_rects(shape: &Shape, pred: &impl Fn(&egui::epaint::RectShape) -> bool) -> usize {
        match shape {
            Shape::Vec(v) => v.iter().map(|s| count_rects(s, pred)).sum(),
            Shape::Rect(r) if pred(r) => 1,
            _ => 0,
        }
    }

    #[test]
    fn split_rect_edge_separates_fill_and_translucent_border() {
        let fill = Color32::from_rgba_premultiplied(20, 20, 30, 200);
        let stroke = Stroke::new(0.75_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 28));
        let mut shape = glass_rect(fill, stroke);
        assert_eq!(count_rects(&shape, &|r| pending(r, 1.0)), 1);
        split_rect_edge(&mut shape, 1.0);
        let Shape::Vec(parts) = &shape else { panic!("el rect con borde fino debería quedar partido en Shape::Vec") };
        assert_eq!(parts.len(), 2, "primero el relleno y después el borde");
        let (Shape::Rect(fill_part), Shape::Rect(border_part)) = (&parts[0], &parts[1]) else { panic!("las dos partes deberían ser Shape::Rect") };
        assert_eq!(fill_part.fill, fill);
        assert!(fill_part.stroke.is_empty(), "el relleno va sin borde");
        assert_eq!(fill_part.rect, border_part.rect);
        assert_eq!(fill_part.rounding, border_part.rounding);
        assert_eq!(border_part.fill, Color32::TRANSPARENT);
        assert_eq!(border_part.stroke, stroke);
        assert_eq!(count_rects(&shape, &|r| pending(r, 1.0)), 0);
    }

    #[test]
    fn split_rect_edge_leaves_hard_borders_and_plain_fills_alone() {
        let fill = Color32::from_rgb(40, 40, 52);
        // Borde opaco de 2 px (Brutalist): no se toca.
        let mut hard = glass_rect(fill, Stroke::new(2.0_f32, Color32::WHITE));
        split_rect_edge(&mut hard, 1.0);
        assert!(matches!(&hard, Shape::Rect(r) if r.fill == fill && r.stroke.width == 2.0 && r.stroke.color == Color32::WHITE));
        // Borde opaco de exactamente 1 px físico: tampoco.
        let mut one = glass_rect(fill, Stroke::new(1.0_f32, Color32::BLACK));
        split_rect_edge(&mut one, 1.0);
        assert!(matches!(&one, Shape::Rect(r) if r.fill == fill && r.stroke.color == Color32::BLACK));
        // Sin borde o sin relleno: nada que separar.
        let mut fill_only = glass_rect(fill, Stroke::NONE);
        split_rect_edge(&mut fill_only, 1.0);
        assert!(matches!(&fill_only, Shape::Rect(_)));
        let mut border_only = glass_rect(Color32::TRANSPARENT, Stroke::new(0.75_f32, Color32::from_white_alpha(28)));
        split_rect_edge(&mut border_only, 1.0);
        assert!(matches!(&border_only, Shape::Rect(_)));
        // Un borde opaco de 0.75 px es >= 1 px físico en una pantalla 2x: no se toca ahí; en 1x sí.
        let mut scaled = glass_rect(fill, Stroke::new(0.75_f32, Color32::BLACK));
        split_rect_edge(&mut scaled, 0.5);
        assert!(matches!(&scaled, Shape::Rect(r) if r.fill == fill));
        split_rect_edge(&mut scaled, 1.0);
        assert!(matches!(&scaled, Shape::Vec(_)));
    }

    #[test]
    fn no_rect_keeps_fill_and_translucent_stroke_together_after_split() {
        let glass_fill = Color32::from_rgba_premultiplied(30, 32, 44, 180);
        let soft = |a: u8| Stroke::new(0.75_f32, Color32::from_white_alpha(a));
        let hard_fill = Color32::from_rgb(10, 10, 14);
        let mut shapes = vec![
            glass_rect(glass_fill, soft(28)),
            Shape::Vec(vec![
                glass_rect(glass_fill, soft(64)),
                glass_rect(hard_fill, Stroke::new(2.0_f32, Color32::WHITE)),
                Shape::Vec(vec![glass_rect(glass_fill, soft(10))]),
            ]),
            Shape::Rect(egui::epaint::RectShape::filled(Rect::from_min_size(Pos2::ZERO, egui::vec2(30.0, 30.0)), 6.0, glass_fill)),
        ];
        for shape in &mut shapes {
            split_rect_edge(shape, 1.0);
        }
        let leftover: usize = shapes.iter().map(|s| count_rects(s, &|r| pending(r, 1.0))).sum();
        assert_eq!(leftover, 0, "ningún rect debería conservar relleno y borde translúcido juntos");
        // Los tres rects glass quedaron como relleno + borde, y el duro de Brutalist sigue entero.
        let fills: usize = shapes.iter().map(|s| count_rects(s, &|r| r.fill.a() > 0 && r.stroke.is_empty())).sum();
        let borders: usize = shapes.iter().map(|s| count_rects(s, &|r| r.fill == Color32::TRANSPARENT && !r.stroke.is_empty())).sum();
        assert_eq!((fills, borders), (4, 3));
        let hard: usize = shapes.iter().map(|s| count_rects(s, &|r| r.fill == hard_fill && r.stroke.width == 2.0)).sum();
        assert_eq!(hard, 1);
    }

    #[test]
    fn edge_split_hook_runs_at_end_of_pass_on_every_layer() {
        let ctx = egui::Context::default();
        install_edge_split_hook(&ctx);
        // Conteos de la última pasada: el checker corre después del hook y ve las formas separadas.
        let seen = Arc::new(std::sync::Mutex::new((0usize, 0usize, 0usize, 0usize)));
        let s2 = seen.clone();
        ctx.on_end_pass("chequear_bordes", Arc::new(move |ctx: &egui::Context| {
            fn walk(shape: &Shape, feather: f32, hard: (Color32, f32), c: &mut (usize, usize, usize, usize)) {
                match shape {
                    Shape::Vec(v) => v.iter().for_each(|s| walk(s, feather, hard, c)),
                    Shape::Rect(r) => {
                        if r.fill.a() > 0 && r.stroke.is_empty() {
                            c.0 += 1; // relleno separado (sin borde)
                        }
                        if r.fill == Color32::TRANSPARENT && !r.stroke.is_empty() {
                            c.1 += 1; // borde separado (sin relleno)
                        }
                        if pending(r, feather) {
                            c.2 += 1; // quedó relleno y borde translúcido juntos
                        }
                        if r.fill == hard.0 && r.stroke.width == hard.1 && r.stroke.color == Color32::WHITE {
                            c.3 += 1; // borde duro intacto
                        }
                    }
                    _ => {}
                }
            }
            let feather = 1.0 / ctx.pixels_per_point();
            let mut c = (0, 0, 0, 0);
            let mut ids: Vec<egui::LayerId> = ctx.memory(|m| m.layer_ids().collect());
            let background = egui::LayerId::background();
            if !ids.contains(&background) {
                ids.push(background);
            }
            ctx.graphics(|g| {
                for id in ids {
                    let Some(layer) = g.get(id) else { continue };
                    for clipped in layer.all_entries() {
                        walk(&clipped.shape, feather, (hard_fill(), 2.0), &mut c);
                    }
                }
            });
            *s2.lock().unwrap() = c;
        }));
        let glass_fill = Color32::from_rgba_premultiplied(24, 26, 38, 190);
        let soft = Stroke::new(0.75_f32, Color32::from_white_alpha(30));
        // Un área nueva ya está en el orden de capas en el mismo cuadro (`Areas::set_state`); su
        // primer cuadro es una pasada invisible para medir, así que se calienta con una y se mide
        // la siguiente (sin fade para que no atenúe colores).
        let tarjeta = |ctx: &egui::Context| {
            egui::Area::new(egui::Id::new("tarjeta_prueba")).fade_in(false).show(ctx, |ui| {
                ui.painter().add(glass_rect(glass_fill, soft));
            });
        };
        let _ = ctx.run(egui::RawInput::default(), |ctx| tarjeta(ctx));
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            let p = ctx.layer_painter(egui::LayerId::background());
            p.add(glass_rect(glass_fill, soft));
            p.add(glass_rect(hard_fill(), Stroke::new(2.0_f32, Color32::WHITE)));
            tarjeta(ctx);
        });
        let (fills, borders, leftover, hard) = *seen.lock().unwrap();
        assert_eq!(leftover, 0, "ningún rect debería conservar relleno y borde translúcido juntos");
        // Dos glass (fondo y tarjeta) partidos en relleno + borde, y el rect duro de Brutalist intacto.
        assert_eq!(fills, 2, "rellenos separados: fondo y tarjeta");
        assert_eq!(borders, 2, "los dos bordes finos quedaron como formas aparte");
        assert_eq!(hard, 1, "el borde opaco de 2 px (Brutalist) no se toca");
    }

    #[test]
    fn setting_row_y_page_header_se_dibujan_en_ancho_y_angosto() {
        let ctx = egui::Context::default();
        apply_style(&ctx, true);
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                page_header(ui, Glyph::Monitor, "Captura", "Una descripción que puede ocupar dos líneas si hace falta.");
                for w in [320.0_f32, 700.0_f32] {
                    ui.scope(|ui| {
                        ui.set_max_width(w);
                        ui.spacing_mut().item_spacing.y = 0.0;
                        let y0 = ui.cursor().min.y;
                        let mut on = false;
                        setting_row(ui, "Iniciar con Windows", "Abre ClipEz al prender la PC y queda grabando.", |ui| {
                            let _ = toggle(ui, &mut on);
                        });
                        assert!(ui.cursor().min.y - y0 >= 44.0, "alto mínimo de 44 px con ancho {w}");
                        let y1 = ui.cursor().min.y;
                        let mut pick = 0u32;
                        setting_row(ui, "Calidad", "Más calidad se ve mejor y pesa más.", |ui| {
                            let _ = seg_hug(ui, &mut pick, &[(0, "Media"), (1, "Alta"), (2, "Personalizada")]);
                        });
                        assert!(ui.cursor().min.y - y1 >= 44.0, "alto mínimo de 44 px con ancho {w}");
                    });
                }
            });
        });
    }

    fn hard_fill() -> Color32 {
        Color32::from_rgb(20, 20, 20)
    }
}
