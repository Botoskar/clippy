//! Estilo compartido (blanco y negro) y widgets propios para ajustes y editor.
//! Los botones se dibujan a mano para que el texto quede siempre centrado.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use std::sync::Arc;

use eframe::egui::text::{LayoutJob, TextWrapping};
use eframe::egui::{self, Align, Color32, CursorIcon, FontFamily, FontId, Galley, Layout, Margin, Pos2, Rect, RichText, Sense, Shape, Stroke, TextStyle, Vec2};
use eframe::egui::emath::TSTransform;

use crate::i18n::tr;

/// Colores semánticos del tema oscuro (Clippy solo usa este tema hasta la fase de tema claro).
pub mod colors {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::RwLock;

    use eframe::egui::Color32;

    pub(crate) mod dark {
    pub const BG: (u8, u8, u8) = (10, 10, 10);
    pub const CARD: (u8, u8, u8) = (18, 18, 18);
    pub const HERO: (u8, u8, u8) = (22, 22, 22);
    pub const MODAL_FOOTER: (u8, u8, u8) = (14, 14, 14);
    pub const KEYCAP_BODY: (u8, u8, u8) = (20, 20, 20);
    pub const KEYCAP_FACE_LO: (u8, u8, u8) = (34, 34, 34);
    pub const KEYCAP_FACE_HI: (u8, u8, u8) = (42, 42, 42);
    pub const KEYCAP_EDGE_LO: (u8, u8, u8) = (58, 58, 58);
    pub const KEYCAP_EDGE_HI: (u8, u8, u8) = (90, 90, 90);
    pub const APP_MARK: (u8, u8, u8) = (28, 28, 28);
    pub const LINE: (u8, u8, u8) = (38, 38, 38);
    pub const CONTROL: (u8, u8, u8) = (32, 32, 32);
    pub const CONTROL_HOVER: (u8, u8, u8) = (48, 48, 48);
    pub const TEXT: (u8, u8, u8) = (245, 245, 245);
    pub const MUTED: (u8, u8, u8) = (140, 140, 140);
    pub const STRONG: (u8, u8, u8) = (250, 250, 250);
    pub const ON_STRONG: (u8, u8, u8) = (10, 10, 10);
    pub const ACCENT: (u8, u8, u8) = (96, 165, 255);
    #[allow(dead_code)] // S2+: indicador grabando / avisos.
    pub const LIVE: (u8, u8, u8) = (235, 85, 85);
    #[allow(dead_code)]
    pub const WARN: (u8, u8, u8) = (230, 180, 70);
    pub const DANGER: (u8, u8, u8) = (235, 110, 110);
    pub const DANGER_BORDER: (u8, u8, u8) = (110, 40, 40);
    pub const DANGER_HOVER_BG: (u8, u8, u8) = (70, 24, 24);
    pub const DANGER_PRESSED_BG: (u8, u8, u8) = (120, 30, 30);
    pub const DANGER_FG: (u8, u8, u8) = (255, 120, 120);
    pub const SELECTION: (u8, u8, u8) = (70, 70, 70);
    pub const BORDER: (u8, u8, u8) = (60, 60, 60);
    pub const MODAL_STROKE: (u8, u8, u8) = (50, 50, 50);
    pub const ICON: (u8, u8, u8) = (210, 210, 210);
    pub const PRIMARY_HOVER: (u8, u8, u8) = (225, 225, 225);
    pub const PRIMARY_PRESSED: (u8, u8, u8) = (200, 200, 200);
    pub const BTN_DISABLED_STRONG_BG: (u8, u8, u8) = (58, 58, 58);
    pub const BTN_DISABLED_STRONG_FG: (u8, u8, u8) = (120, 120, 120);
    pub const BTN_DISABLED_BG: (u8, u8, u8) = (24, 24, 24);
    pub const BTN_DISABLED_FG: (u8, u8, u8) = (90, 90, 90);
    pub const SECONDARY_PRESSED: (u8, u8, u8) = (40, 40, 40);
    pub const SEG_PRESSED: (u8, u8, u8) = (44, 44, 44);
    pub const SEG_DIVIDER: (u8, u8, u8) = (56, 56, 56);
    pub const TRACK_VIDEO: (u8, u8, u8) = (28, 28, 28);
    pub const TRACK_AUDIO: (u8, u8, u8) = (22, 22, 22);
    pub const TRACK_LANE: (u8, u8, u8) = (13, 13, 13);
    }

    pub mod light {
        pub const BG: (u8, u8, u8) = (244, 244, 247);
        pub const CARD: (u8, u8, u8) = (255, 255, 255);
        pub const HERO: (u8, u8, u8) = (250, 250, 252);
        pub const MODAL_FOOTER: (u8, u8, u8) = (248, 248, 251);
        pub const KEYCAP_BODY: (u8, u8, u8) = (238, 238, 242);
        pub const KEYCAP_FACE_LO: (u8, u8, u8) = (252, 252, 254);
        pub const KEYCAP_FACE_HI: (u8, u8, u8) = (255, 255, 255);
        pub const KEYCAP_EDGE_LO: (u8, u8, u8) = (200, 200, 208);
        pub const KEYCAP_EDGE_HI: (u8, u8, u8) = (170, 170, 180);
        pub const APP_MARK: (u8, u8, u8) = (232, 232, 238);
        pub const LINE: (u8, u8, u8) = (218, 218, 224);
        pub const CONTROL: (u8, u8, u8) = (235, 235, 240);
        pub const CONTROL_HOVER: (u8, u8, u8) = (222, 222, 230);
        pub const TEXT: (u8, u8, u8) = (26, 26, 30);
        pub const MUTED: (u8, u8, u8) = (98, 98, 108);
        pub const STRONG: (u8, u8, u8) = (16, 16, 20);
        pub const ON_STRONG: (u8, u8, u8) = (255, 255, 255);
        pub const ACCENT: (u8, u8, u8) = (37, 99, 235);
        pub const LIVE: (u8, u8, u8) = (220, 70, 70);
        pub const WARN: (u8, u8, u8) = (180, 120, 20);
        pub const DANGER: (u8, u8, u8) = (200, 60, 60);
        pub const DANGER_BORDER: (u8, u8, u8) = (230, 160, 160);
        pub const DANGER_HOVER_BG: (u8, u8, u8) = (255, 235, 235);
        pub const DANGER_PRESSED_BG: (u8, u8, u8) = (255, 210, 210);
        pub const DANGER_FG: (u8, u8, u8) = (160, 35, 35);
        pub const SELECTION: (u8, u8, u8) = (190, 215, 255);
        pub const BORDER: (u8, u8, u8) = (198, 198, 206);
        pub const MODAL_STROKE: (u8, u8, u8) = (205, 205, 212);
        pub const ICON: (u8, u8, u8) = (52, 52, 58);
        pub const PRIMARY_HOVER: (u8, u8, u8) = (42, 42, 48);
        pub const PRIMARY_PRESSED: (u8, u8, u8) = (68, 68, 74);
        pub const BTN_DISABLED_STRONG_BG: (u8, u8, u8) = (210, 210, 216);
        pub const BTN_DISABLED_STRONG_FG: (u8, u8, u8) = (150, 150, 158);
        pub const BTN_DISABLED_BG: (u8, u8, u8) = (228, 228, 234);
        pub const BTN_DISABLED_FG: (u8, u8, u8) = (160, 160, 168);
        pub const SECONDARY_PRESSED: (u8, u8, u8) = (210, 210, 218);
        pub const SEG_PRESSED: (u8, u8, u8) = (210, 210, 218);
        pub const SEG_DIVIDER: (u8, u8, u8) = (192, 192, 200);
    }

    #[derive(Clone, Copy)]
    struct UiPalette {
        bg: (u8, u8, u8),
        card: (u8, u8, u8),
        hero: (u8, u8, u8),
        modal_footer: (u8, u8, u8),
        keycap_body: (u8, u8, u8),
        keycap_face_lo: (u8, u8, u8),
        keycap_face_hi: (u8, u8, u8),
        keycap_edge_lo: (u8, u8, u8),
        keycap_edge_hi: (u8, u8, u8),
        app_mark: (u8, u8, u8),
        line: (u8, u8, u8),
        control: (u8, u8, u8),
        control_hover: (u8, u8, u8),
        text: (u8, u8, u8),
        muted: (u8, u8, u8),
        strong: (u8, u8, u8),
        on_strong: (u8, u8, u8),
        accent: (u8, u8, u8),
        live: (u8, u8, u8),
        warn: (u8, u8, u8),
        danger: (u8, u8, u8),
        danger_border: (u8, u8, u8),
        danger_hover_bg: (u8, u8, u8),
        danger_pressed_bg: (u8, u8, u8),
        danger_fg: (u8, u8, u8),
        selection: (u8, u8, u8),
        border: (u8, u8, u8),
        modal_stroke: (u8, u8, u8),
        icon: (u8, u8, u8),
        primary_hover: (u8, u8, u8),
        primary_pressed: (u8, u8, u8),
        btn_disabled_strong_bg: (u8, u8, u8),
        btn_disabled_strong_fg: (u8, u8, u8),
        btn_disabled_bg: (u8, u8, u8),
        btn_disabled_fg: (u8, u8, u8),
        secondary_pressed: (u8, u8, u8),
        seg_pressed: (u8, u8, u8),
        seg_divider: (u8, u8, u8),
    }

    impl UiPalette {
        const DARK: Self = Self {
            bg: dark::BG,
            card: dark::CARD,
            hero: dark::HERO,
            modal_footer: dark::MODAL_FOOTER,
            keycap_body: dark::KEYCAP_BODY,
            keycap_face_lo: dark::KEYCAP_FACE_LO,
            keycap_face_hi: dark::KEYCAP_FACE_HI,
            keycap_edge_lo: dark::KEYCAP_EDGE_LO,
            keycap_edge_hi: dark::KEYCAP_EDGE_HI,
            app_mark: dark::APP_MARK,
            line: dark::LINE,
            control: dark::CONTROL,
            control_hover: dark::CONTROL_HOVER,
            text: dark::TEXT,
            muted: dark::MUTED,
            strong: dark::STRONG,
            on_strong: dark::ON_STRONG,
            accent: dark::ACCENT,
            live: dark::LIVE,
            warn: dark::WARN,
            danger: dark::DANGER,
            danger_border: dark::DANGER_BORDER,
            danger_hover_bg: dark::DANGER_HOVER_BG,
            danger_pressed_bg: dark::DANGER_PRESSED_BG,
            danger_fg: dark::DANGER_FG,
            selection: dark::SELECTION,
            border: dark::BORDER,
            modal_stroke: dark::MODAL_STROKE,
            icon: dark::ICON,
            primary_hover: dark::PRIMARY_HOVER,
            primary_pressed: dark::PRIMARY_PRESSED,
            btn_disabled_strong_bg: dark::BTN_DISABLED_STRONG_BG,
            btn_disabled_strong_fg: dark::BTN_DISABLED_STRONG_FG,
            btn_disabled_bg: dark::BTN_DISABLED_BG,
            btn_disabled_fg: dark::BTN_DISABLED_FG,
            secondary_pressed: dark::SECONDARY_PRESSED,
            seg_pressed: dark::SEG_PRESSED,
            seg_divider: dark::SEG_DIVIDER,
        };

        const LIGHT: Self = Self {
            bg: light::BG,
            card: light::CARD,
            hero: light::HERO,
            modal_footer: light::MODAL_FOOTER,
            keycap_body: light::KEYCAP_BODY,
            keycap_face_lo: light::KEYCAP_FACE_LO,
            keycap_face_hi: light::KEYCAP_FACE_HI,
            keycap_edge_lo: light::KEYCAP_EDGE_LO,
            keycap_edge_hi: light::KEYCAP_EDGE_HI,
            app_mark: light::APP_MARK,
            line: light::LINE,
            control: light::CONTROL,
            control_hover: light::CONTROL_HOVER,
            text: light::TEXT,
            muted: light::MUTED,
            strong: light::STRONG,
            on_strong: light::ON_STRONG,
            accent: light::ACCENT,
            live: light::LIVE,
            warn: light::WARN,
            danger: light::DANGER,
            danger_border: light::DANGER_BORDER,
            danger_hover_bg: light::DANGER_HOVER_BG,
            danger_pressed_bg: light::DANGER_PRESSED_BG,
            danger_fg: light::DANGER_FG,
            selection: light::SELECTION,
            border: light::BORDER,
            modal_stroke: light::MODAL_STROKE,
            icon: light::ICON,
            primary_hover: light::PRIMARY_HOVER,
            primary_pressed: light::PRIMARY_PRESSED,
            btn_disabled_strong_bg: light::BTN_DISABLED_STRONG_BG,
            btn_disabled_strong_fg: light::BTN_DISABLED_STRONG_FG,
            btn_disabled_bg: light::BTN_DISABLED_BG,
            btn_disabled_fg: light::BTN_DISABLED_FG,
            secondary_pressed: light::SECONDARY_PRESSED,
            seg_pressed: light::SEG_PRESSED,
            seg_divider: light::SEG_DIVIDER,
        };
    }

    static PALETTE: RwLock<UiPalette> = RwLock::new(UiPalette::DARK);
    static UI_LIGHT: AtomicBool = AtomicBool::new(false);

    pub(crate) fn set_ui_palette(light: bool) {
        UI_LIGHT.store(light, Ordering::Relaxed);
        if let Ok(mut p) = PALETTE.write() {
            *p = if light { UiPalette::LIGHT } else { UiPalette::DARK };
        }
    }

    pub(crate) fn ui_is_light() -> bool {
        UI_LIGHT.load(Ordering::Relaxed)
    }

    fn pal() -> std::sync::RwLockReadGuard<'static, UiPalette> {
        PALETTE.read().unwrap_or_else(|e| e.into_inner())
    }

    #[inline]
    pub(crate) const fn rgb(tuple: (u8, u8, u8)) -> Color32 {
        Color32::from_rgb(tuple.0, tuple.1, tuple.2)
    }

    #[inline]
    pub fn bg() -> Color32 {
        rgb(pal().bg)
    }
    #[inline]
    pub fn card() -> Color32 {
        rgb(pal().card)
    }
    #[inline]
    pub fn line() -> Color32 {
        rgb(pal().line)
    }
    #[inline]
    pub fn control() -> Color32 {
        rgb(pal().control)
    }
    #[inline]
    pub fn control_hover() -> Color32 {
        rgb(pal().control_hover)
    }
    #[inline]
    pub fn text() -> Color32 {
        rgb(pal().text)
    }
    #[inline]
    pub fn muted() -> Color32 {
        rgb(pal().muted)
    }
    #[inline]
    pub fn strong() -> Color32 {
        rgb(pal().strong)
    }
    #[inline]
    pub fn on_strong() -> Color32 {
        rgb(pal().on_strong)
    }
    #[inline]
    pub fn accent() -> Color32 {
        rgb(pal().accent)
    }
    #[inline]
    #[allow(dead_code)] // API S1; pantallas en S2+.
    pub fn live() -> Color32 {
        rgb(pal().live)
    }
    #[inline]
    #[allow(dead_code)]
    pub fn warn() -> Color32 {
        rgb(pal().warn)
    }
    #[inline]
    pub fn danger() -> Color32 {
        rgb(pal().danger)
    }
    #[inline]
    pub fn selection() -> Color32 {
        rgb(pal().selection)
    }
    #[inline]
    pub fn border() -> Color32 {
        rgb(pal().border)
    }
    #[inline]
    pub fn icon() -> Color32 {
        rgb(pal().icon)
    }
    #[inline]
    pub fn primary_hover() -> Color32 {
        rgb(pal().primary_hover)
    }
    #[inline]
    pub fn primary_pressed() -> Color32 {
        rgb(pal().primary_pressed)
    }
    /// Siempre oscuro: miniaturas y ondas de la línea de tiempo.
    #[inline]
    pub fn track_video() -> Color32 {
        rgb(dark::TRACK_VIDEO)
    }
    #[inline]
    pub fn track_audio() -> Color32 {
        rgb(dark::TRACK_AUDIO)
    }
    #[inline]
    pub fn track_lane() -> Color32 {
        rgb(dark::TRACK_LANE)
    }
    #[inline]
    pub fn wave() -> Color32 {
        Color32::from_gray(200)
    }

    pub(crate) fn hero_fill() -> Color32 {
        rgb(pal().hero)
    }
    pub(crate) fn modal_footer_fill() -> Color32 {
        rgb(pal().modal_footer)
    }
    pub(crate) fn modal_stroke_color() -> Color32 {
        rgb(pal().modal_stroke)
    }
    pub(crate) fn danger_border_color() -> Color32 {
        rgb(pal().danger_border)
    }
    pub(crate) fn danger_hover_bg() -> Color32 {
        rgb(pal().danger_hover_bg)
    }
    pub(crate) fn danger_pressed_bg() -> Color32 {
        rgb(pal().danger_pressed_bg)
    }
    pub(crate) fn danger_fg() -> Color32 {
        rgb(pal().danger_fg)
    }
    pub(crate) fn seg_pressed_color() -> Color32 {
        rgb(pal().seg_pressed)
    }
    pub(crate) fn seg_divider_color() -> Color32 {
        rgb(pal().seg_divider)
    }
    pub(crate) fn keycap_body() -> Color32 {
        rgb(pal().keycap_body)
    }
    fn lerp_tuple(a: (u8, u8, u8), b: (u8, u8, u8), t: f32) -> Color32 {
        let t = t.clamp(0.0, 1.0);
        let lerp = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
        rgb((lerp(a.0, b.0), lerp(a.1, b.1), lerp(a.2, b.2)))
    }
    pub(crate) fn keycap_face(hover: f32) -> Color32 {
        lerp_tuple(pal().keycap_face_lo, pal().keycap_face_hi, hover)
    }
    pub(crate) fn keycap_edge(hover: f32) -> Color32 {
        lerp_tuple(pal().keycap_edge_lo, pal().keycap_edge_hi, hover)
    }
    pub(crate) fn app_mark_fill() -> Color32 {
        rgb(pal().app_mark)
    }
  pub(super) fn seg_thumb_color() -> Color32 {
    if ui_is_light() {
      strong()
    } else {
      Color32::from_rgb(250, 250, 250)
    }
  }
  pub(super) fn seg_thumb_text_color() -> Color32 {
    if ui_is_light() {
      on_strong()
    } else {
      Color32::from_rgb(10, 10, 10)
    }
  }

  /// Texto e íconos fijos sobre imagen de video (tema claro u oscuro de la UI).
  pub fn on_video() -> Color32 {
    Color32::WHITE
  }

  pub(crate) fn btn_disabled_strong_bg() -> Color32 {
    rgb(pal().btn_disabled_strong_bg)
  }
  pub(crate) fn btn_disabled_strong_fg() -> Color32 {
    rgb(pal().btn_disabled_strong_fg)
  }
  pub(crate) fn btn_disabled_bg() -> Color32 {
    rgb(pal().btn_disabled_bg)
  }
  pub(crate) fn btn_disabled_fg() -> Color32 {
    rgb(pal().btn_disabled_fg)
  }
  pub(crate) fn secondary_pressed_fill() -> Color32 {
    rgb(pal().secondary_pressed)
  }
}

#[allow(unused_imports)] // `live` y `warn` quedan listos para S2+ sin rediseño en S1.
pub use colors::{accent, bg, border, card, control, control_hover, danger, icon, line, live, muted, on_strong, on_video, primary_hover, primary_pressed, selection,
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
/// Interruptor que cambia de lado.
pub const T_TOGGLE: f32 = 0.15;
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

/// Para lo que se mueve en pantalla. Es simétrica: si se invierte a mitad de camino no salta.
pub fn ease_in_out(t: f32) -> f32 {
    egui::emath::easing::cubic_in_out(t)
}

static USER_REDUCE_ANIMATIONS: AtomicBool = AtomicBool::new(false);

/// Preferencia de Clippy en `ui.json` (se suma a Windows, no la reemplaza).
pub fn set_user_reduce_animations(on: bool) {
    USER_REDUCE_ANIMATIONS.store(on, Ordering::Relaxed);
}

/// Windows con "Efectos de animación" apagado, más «Reducir animaciones» en Ajustes.
pub fn reduced_motion() -> bool {
    if USER_REDUCE_ANIMATIONS.load(Ordering::Relaxed) {
        return true;
    }
    use windows::Win32::Foundation::BOOL;
    use windows::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS};
    static R: OnceLock<bool> = OnceLock::new();
    *R.get_or_init(|| {
        let mut on = BOOL(1);
        let ok = unsafe {
            SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(&mut on as *mut BOOL as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)).is_ok()
        };
        ok && !on.as_bool()
    })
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

#[cfg_attr(not(feature = "devtools"), allow(dead_code))]
pub fn setup_style(ctx: &egui::Context) {
    apply_style(ctx, true);
}

/// Aplica fuentes y colores de la interfaz (`light` = tema claro; la línea de tiempo sigue oscura).
pub fn apply_style(ctx: &egui::Context, dark: bool) {
    colors::set_ui_palette(!dark);
    // Solo fuentes de Windows: las que trae egui pesaban 1,4 MB en el exe.
    let mut fonts = egui::FontDefinitions::empty();
    let mut add = |file: &str, tweak: egui::FontTweak| {
        let data = windows_font(file)?;
        fonts.font_data.insert(file.into(), egui::FontData::from_static(data).tweak(tweak));
        Some(file.to_string())
    };
    // Arial, solo si no se puede leer Segoe UI: sin ninguna fuente, egui no dibuja texto.
    let main = add("segoeui.ttf", segoe_tweak()).or_else(|| add("arial.ttf", egui::FontTweak::default()));
    let bold = add("seguisb.ttf", segoe_tweak());
    // Para nombres de clips, carpetas, juegos y micrófonos con lo que Segoe UI no tiene: emojis y símbolos, chino y
    // japonés, coreano, tailandés y alfabetos de la India.
    let rest = ["seguisym.ttf", "msyh.ttc", "malgun.ttf", "LeelawUI.ttf", "Nirmala.ttc"].map(|f| add(f, egui::FontTweak::default()));
    let regular: Vec<String> = main.into_iter().chain(rest.into_iter().flatten()).collect();
    fonts.families.insert(FontFamily::Proportional, regular.clone());
    // egui pide la monoespaciada aunque Clippy no la use.
    fonts.families.insert(FontFamily::Monospace, regular.clone());
    fonts.families.insert(self::bold(), bold.into_iter().chain(regular).collect());
    ctx.set_fonts(fonts);

    let mut style = (*ctx.style()).clone();
    let v = &mut style.visuals;
    if dark {
        *v = egui::Visuals::dark();
        v.dark_mode = true;
    } else {
        *v = egui::Visuals::light();
        v.dark_mode = false;
    }
    v.panel_fill = bg();
    v.window_fill = card();
    v.window_stroke = Stroke::new(1.0_f32, line());
    v.extreme_bg_color = control();
    v.faint_bg_color = card();
    // Texto seleccionado: fondo gris y la letra sigue clara (egui no cambia el color de la letra,
    // así que un fondo blanco la volvía invisible).
    v.selection.bg_fill = selection();
    v.selection.stroke = Stroke::new(1.0_f32, text());
    v.slider_trailing_fill = true;
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, text());
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, line());
    for (w, fill) in [
        (&mut v.widgets.inactive, control()),
        (&mut v.widgets.hovered, control_hover()),
        (&mut v.widgets.active, control_hover()),
        (&mut v.widgets.open, control_hover()),
    ] {
        w.rounding = 6.0.into();
        w.bg_stroke = Stroke::NONE;
        w.weak_bg_fill = fill;
        w.bg_fill = fill;
        w.fg_stroke = Stroke::new(1.5_f32, text());
        w.expansion = 0.0;
    }
    style.spacing.slider_width = 160.0;
    style.spacing.button_padding = egui::vec2(12.0, 6.0);
    style.spacing.interact_size.y = 30.0;
    style.spacing.scroll.floating = true;
    style.text_styles.insert(TextStyle::Body, FontId::proportional(14.5));
    style.text_styles.insert(TextStyle::Button, button_font());
    style.text_styles.insert(TextStyle::Small, FontId::proportional(12.0));
    ctx.set_style(style);
    ctx.options_mut(|o| {
        o.zoom_with_keyboard = false;
    });
}

/// Segoe UI dibuja las letras un poco bajas dentro de su línea: subirlas un poco para que el texto
/// quede centrado en botones, selectores y campos.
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

fn segoe_tweak() -> egui::FontTweak {
    egui::FontTweak { y_offset_factor: -0.11, ..Default::default() }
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

fn kind_colors(kind: Kind, enabled: bool, hovered: bool, pressed: bool) -> (Color32, Color32) {
    if !enabled {
        return match kind {
            Kind::Primary | Kind::Selected => (colors::btn_disabled_strong_bg(), colors::btn_disabled_strong_fg()),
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
        Kind::Primary | Kind::Selected => (
            if pressed {
                primary_pressed()
            } else if hovered {
                primary_hover()
            } else {
                strong()
            },
            on_strong(),
        ),
        Kind::Secondary => (
            if pressed {
                colors::secondary_pressed_fill()
            } else if hovered {
                control_hover()
            } else {
                control()
            },
            text(),
        ),
        Kind::Ghost => (
            if pressed {
                control()
            } else if hovered {
                control_hover()
            } else {
                Color32::TRANSPARENT
            },
            text(),
        ),
        Kind::Accent => (
            if pressed {
                accent().gamma_multiply(0.75)
            } else if hovered {
                accent().gamma_multiply(1.08)
            } else {
                accent()
            },
            on_strong(),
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
pub const ICON_BUTTON: f32 = 32.0;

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

fn button_impl(ui: &mut egui::Ui, glyph: Option<Glyph>, text: &str, kind: Kind, size: Vec2) -> egui::Response {
    let enabled = ui.is_enabled();
    let galley = ui.painter().layout_no_wrap(text.to_owned(), button_font(), Color32::PLACEHOLDER);
    let icon_w = glyph_room(glyph, text);
    let w = if size.x > 0.0 { size.x } else { galley.size().x + icon_w + BUTTON_PAD };
    let h = if size.y > 0.0 { size.y } else { 32.0 };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, h), if enabled { Sense::click() } else { Sense::hover() });
    if ui.is_rect_visible(rect) {
        let (fill, fg) = kind_colors(kind, enabled, resp.hovered(), resp.is_pointer_button_down_on());
        let mut shapes = vec![Shape::rect_filled(rect, 6.0, fill)];
        if kind == Kind::Danger && enabled {
            shapes.push(Shape::rect_stroke(rect.shrink(0.5), 6.0, Stroke::new(1.0_f32, colors::danger_border_color())));
        }
        if kind == Kind::Ghost {
            // Borde fino: que se vea como un botón aunque no tenga fondo.
            let c = if enabled { border() } else { line() };
            shapes.push(Shape::rect_stroke(rect.shrink(0.5), 6.0, Stroke::new(1.0_f32, c)));
        }
        // Ícono y texto se centran como un solo bloque.
        let left = rect.center().x - (icon_w + galley.size().x) / 2.0;
        if let Some(g) = glyph {
            shapes.extend(glyph_shapes(g, Pos2::new(left + GLYPH_W / 2.0, rect.center().y), fg));
        }
        let pos = Pos2::new(left + icon_w, rect.center().y - galley.size().y / 2.0);
        shapes.push(Shape::galley(ui.painter().round_pos_to_pixels(pos), galley, fg));
        paint_pressed(ui, rect.center(), press(ui, &resp), PRESS_DEPTH, shapes);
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
/// Alto, aire entre la pista y la pastilla, y redondeo de la pista (el de la pastilla le resta el aire: curvas paralelas).
const SEG_H: f32 = 32.0;
const SEG_INSET: f32 = 3.0;
const SEG_ROUND: f32 = 8.0;
/// Aire mínimo a los costados del texto de cada opción (sumando los dos lados).
const SEG_PAD: f32 = 16.0;
/// Pastilla de la opción elegida (blanca con el texto negro, como siempre se marcó lo elegido), fondo de una opción
/// mientras se aprieta y raya entre dos que no están elegidas.
/// Alto de la raya entre opciones.
const SEG_DIVIDER_H: f32 = 14.0;

/// Pocas opciones cortas (una sola elegida) como un control segmentado: una pista con la elegida resaltada encima, que
/// se desliza hasta la que se toca con el mouse. Llena el ancho: del mismo ancho cada opción si así entran los textos;
/// si no, cada una mide su texto y lo que sobra se reparte. Si ni así entran en una línea es un desplegable, así no
/// corta los textos ni sigue en otra línea.
pub fn seg<T: PartialEq + Copy>(ui: &mut egui::Ui, v: &mut T, opts: &[(T, &str)]) -> bool {
    let width = ui.available_width();
    let need: Vec<f32> = opts.iter().map(|(_, l)| text_width(ui, l) + SEG_PAD).collect();
    if need.iter().sum::<f32>() + 2.0 * SEG_INSET > width {
        return dropdown(ui, v, opts);
    }
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, SEG_H), Sense::hover());
    let inner = rect.shrink(SEG_INSET);
    let n = opts.len() as f32;
    let equal = inner.width() / n;
    let spare = ((inner.width() - need.iter().sum::<f32>()) / n).max(0.0);
    let fits = need.iter().all(|&w| w <= equal);
    // Bordes de cada opción, en píxeles enteros para que la pastilla y las rayas queden nítidas.
    let mut edges = vec![inner.left()];
    for w in &need {
        let x = edges.last().unwrap() + if fits { equal } else { w + spare };
        edges.push(ui.painter().round_to_pixel(x));
    }
    *edges.last_mut().unwrap() = inner.right();
    let cells: Vec<Rect> = edges.windows(2).map(|e| Rect::from_x_y_ranges(e[0]..=e[1], inner.y_range())).collect();

    let mut changed = false;
    let mut by_mouse = false;
    let resps: Vec<egui::Response> = cells
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let r = ui.interact(c.expand(SEG_INSET), resp.id.with(i), Sense::click());
            if r.clicked() && *v != opts[i].0 {
                *v = opts[i].0;
                changed = true;
                by_mouse = r.clicked_by(egui::PointerButton::Primary);
            }
            if ui.is_enabled() {
                r.on_hover_cursor(CursorIcon::PointingHand)
            } else {
                r
            }
        })
        .collect();
    let sel = opts.iter().position(|(o, _)| o == v);
    let thumb = seg_thumb(ui, resp.id, rect, sel.map(|i| cells[i]), changed && by_mouse);
    if !ui.is_rect_visible(rect) {
        return changed;
    }

    let p = ui.painter();
    p.rect_filled(rect, SEG_ROUND, control());
    // Rayas entre dos opciones que no están elegidas: debajo y al lado de la pastilla no van.
    for &x in &edges[1..edges.len() - 1] {
        if thumb.is_some_and(|t| x > t.left() - 1.0 && x < t.right() + 1.0) {
            continue;
        }
        let y = egui::Rangef::new(rect.center().y - SEG_DIVIDER_H / 2.0, rect.center().y + SEG_DIVIDER_H / 2.0);
        p.vline(x - 0.5, y, Stroke::new(1.0_f32, colors::seg_divider_color()));
    }
    let pressed: Vec<f32> = resps.iter().map(|r| press(ui, r)).collect();
    let thumb_round = SEG_ROUND - SEG_INSET;
    if let Some(t) = thumb {
        let depth = sel.map_or(0.0, |i| pressed[i]);
        paint_pressed(
            ui,
            t.center(),
            depth,
            PRESS_DEPTH,
            vec![Shape::rect_filled(t, thumb_round, colors::seg_thumb_color())],
        );
    }
    for (i, ((_, label), cell)) in opts.iter().zip(&cells).enumerate() {
        let galley = ui.painter().layout_no_wrap(label.to_string(), button_font(), Color32::PLACEHOLDER);
        let pos = ui.painter().round_pos_to_pixels(cell.center() - galley.size() / 2.0);
        let s = scale_about(cell.center(), 1.0 - PRESS_DEPTH * pressed[i]);
        let mut shapes = Vec::new();
        if pressed[i] > 0.0 && sel != Some(i) {
            shapes.push(Shape::rect_filled(*cell, thumb_round, colors::seg_pressed_color()));
        }
        let rest = if resps[i].hovered() && ui.is_enabled() { text() } else { muted() };
        shapes.push(Shape::galley(pos, galley.clone(), rest));
        for sh in &mut shapes {
            sh.transform(s);
        }
        p.extend(shapes);
        // El texto cambia de color donde está la pastilla (también mientras se desliza), no de golpe.
        if let Some(t) = thumb {
            let mut lit = Shape::galley(pos, galley, colors::seg_thumb_text_color());
            lit.transform(s);
            p.with_clip_rect(t).add(lit);
        }
    }
    changed
}

/// Dónde va la pastilla de `seg` (`to` es la opción elegida). Se desliza desde donde se ve hasta ahí solo si se eligió
/// con el mouse (`slide`); si cambió de otra forma (teclado, otro clip, la ventana más ancha) salta. Repinta solo
/// mientras se mueve. Guarda las posiciones respecto de la pista, por si esta se desplaza.
fn seg_thumb(ui: &egui::Ui, id: egui::Id, track: Rect, to: Option<Rect>, slide: bool) -> Option<Rect> {
    let key = id.with("thumb");
    let Some(to) = to else {
        ui.data_mut(|d| d.remove::<([f32; 2], [f32; 2], f64)>(key));
        return None;
    };
    let now = ui.input(|i| i.time);
    let target = [to.left() - track.left(), to.right() - track.left()];
    let progress = |t0: f64| ease_out((((now - t0) as f32) / T_TOGGLE).clamp(0.0, 1.0));
    let lerp = |a: [f32; 2], b: [f32; 2], t: f32| [egui::lerp(a[0]..=b[0], t), egui::lerp(a[1]..=b[1], t)];
    let (mut from, mut dest, mut t0) = ui.data(|d| d.get_temp::<([f32; 2], [f32; 2], f64)>(key)).unwrap_or((target, target, 0.0));
    if dest != target {
        from = if slide && !reduced_motion() { lerp(from, dest, progress(t0)) } else { target };
        dest = target;
        t0 = now;
    }
    ui.data_mut(|d| d.insert_temp(key, (from, dest, t0)));
    let t = progress(t0);
    if t < 1.0 && from != dest {
        ui.ctx().request_repaint();
    }
    let [l, r] = lerp(from, dest, t);
    Some(Rect::from_x_y_ranges((track.left() + l)..=(track.left() + r), to.y_range()))
}

/// Desplegable que llena el ancho, como el del micrófono: para listas largas, que cambian según la PC o que se eligen
/// una vez. Si el texto elegido no entra se corta con "…" y se ve entero al pasar el mouse.
pub fn dropdown<T: PartialEq + Copy>(ui: &mut egui::Ui, v: &mut T, opts: &[(T, &str)]) -> bool {
    let current = opts.iter().find(|(o, _)| o == v).map_or("", |(_, l)| *l);
    let mut changed = false;
    egui::ComboBox::from_id_salt(ui.next_auto_id())
        .width(ui.available_width())
        .truncate()
        .selected_text(current)
        .show_ui(ui, |ui| {
            for (o, l) in opts {
                changed |= ui.selectable_value(v, *o, *l).changed();
            }
        })
        .response
        .on_hover_text(current);
    changed
}

pub fn section(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui)) {
    caption(ui, title);
    card_panel(ui, add);
    ui.add_space(14.0);
}

/// Contenedor con borde (tarjeta de ajustes). El color de fondo es `card()`.
pub fn card_panel(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::none()
        .fill(colors::card())
        .stroke(Stroke::new(1.0_f32, line()))
        .rounding(10.0)
        .inner_margin(Margin::symmetric(18.0, 14.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 10.0;
            add(ui);
        });
}

/// Tarjeta destacada (lo principal de una página): un poco más clara y con más aire que `card`.
pub fn hero_card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::none()
        .fill(colors::hero_fill())
        .stroke(Stroke::new(1.0_f32, border()))
        .rounding(12.0)
        .inner_margin(Margin::symmetric(24.0, 20.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

pub fn caption(ui: &mut egui::Ui, title: &str) {
    ui.label(RichText::new(title.to_uppercase()).size(11.5).color(muted()).extra_letter_spacing(1.2));
    ui.add_space(2.0);
}

pub fn divider(ui: &mut egui::Ui) {
    let w = ui.available_width();
    let (r, _) = ui.allocate_exact_size(egui::vec2(w, 1.0), Sense::hover());
    ui.painter().hline(r.x_range(), r.center().y, Stroke::new(1.0_f32, line()));
}

/// Fila "etiqueta | control" con la etiqueta en una columna fija (si no entra, se corta con "…").
pub fn row(ui: &mut egui::Ui, label: &str, label_w: f32, add: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.set_min_height(34.0);
        ui.allocate_ui_with_layout(egui::vec2(label_w, 34.0), Layout::left_to_right(Align::Center), |ui| {
            ui.set_min_width(label_w);
            ui.add(egui::Label::new(RichText::new(label).color(text())).truncate());
        });
        add(ui);
    });
}

/// Texto secundario debajo de una fila, alineado con la columna de controles.
pub fn hint(ui: &mut egui::Ui, indent: f32, text: impl Into<String>) {
    ui.horizontal(|ui| {
        ui.add_space(indent);
        hint_label(ui, text);
    });
}

/// Texto secundario donde va (por ejemplo, al lado de un interruptor).
pub fn hint_label(ui: &mut egui::Ui, text: impl Into<String>) {
    ui.add(egui::Label::new(RichText::new(text.into()).size(12.5).color(muted())).wrap());
}

/// Ancho desde el que una fila de ajuste pone la explicación y el control lado a lado (si no, uno arriba del otro).
const SETTING_SIDE_BY_SIDE: f32 = 600.0;

/// Fila de ajuste: el nombre y qué hace a la izquierda, el control a la derecha. Si no hay ancho, el control va abajo.
/// El control ocupa una columna fija: los selectores y deslizadores la llenan, los interruptores van a su derecha.
// La usa la sección «Right now» y el nuevo layout de ajustes (Fase 5, con `pages.rs` de 0.4.11).
#[allow(dead_code)]
pub fn setting(ui: &mut egui::Ui, title: &str, about: impl Into<String>, add: impl FnOnce(&mut egui::Ui)) {
    let about = about.into();
    let title_block = |ui: &mut egui::Ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        ui.label(RichText::new(title).family(bold()).size(14.5).color(text()));
        if !about.is_empty() {
            ui.add(egui::Label::new(RichText::new(&about).size(12.5).color(muted())).wrap());
        }
    };
    let total = ui.available_width();
    if total < SETTING_SIDE_BY_SIDE {
        ui.vertical(|ui| {
            ui.set_width(total);
            title_block(ui);
            ui.add_space(4.0);
            add(ui);
        });
        return;
    }
    let control_w = (total * 0.48).min(440.0);
    let gap = 28.0;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.allocate_ui_with_layout(egui::vec2(total - control_w - gap, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.set_width(total - control_w - gap);
            ui.add_space(2.0);
            title_block(ui);
        });
        ui.add_space(gap);
        ui.allocate_ui_with_layout(egui::vec2(control_w, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.set_width(control_w);
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
            add(ui);
        });
    });
}

/// Etiqueta chica con borde (la versión, "Recommended").
// Para la sección de versión nueva (Fase 5).
#[allow(dead_code)]
pub fn badge(ui: &mut egui::Ui, text: &str, color: Color32) -> egui::Response {
    egui::Frame::none()
        .stroke(Stroke::new(1.0_f32, border()))
        .rounding(20.0)
        .inner_margin(Margin::symmetric(8.0, 2.0))
        .show(ui, |ui| ui.label(RichText::new(text).size(11.5).color(color)))
        .response
}

/// Punto de estado (grabando, en pausa, error), con un halo del mismo color: se ve de lejos sin moverse.
pub fn status_dot(ui: &mut egui::Ui, color: Color32) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), Sense::hover());
    ui.painter().circle_filled(r.center(), 6.5, color.gamma_multiply(0.22));
    ui.painter().circle_filled(r.center(), 4.0, color);
}

pub fn toggle(ui: &mut egui::Ui, on: &mut bool) -> egui::Response {
    let (rect, mut resp) = ui.allocate_exact_size(egui::vec2(42.0, 24.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let last_key = resp.id.with("last");
    let last = ui.data(|d| d.get_temp::<bool>(last_key));
    ui.data_mut(|d| d.insert_temp(last_key, *on));
    // Solo el clic del mouse anima: Espacio/Enter sobre el interruptor también cuentan como clic en egui.
    let external = last.is_some_and(|l| l != *on) && !resp.clicked_by(egui::PointerButton::Primary);
    let time = if external || reduced_motion() { 0.0 } else { T_TOGGLE };
    let t = ui.ctx().animate_bool_with_time_and_easing(resp.id, *on, time, ease_in_out);
    let r = rect.height() / 2.0;
    ui.painter().rect_filled(rect, r, mix(control_hover(), strong(), t));
    let x = egui::lerp((rect.left() + r)..=(rect.right() - r), t);
    let thumb_off = if colors::ui_is_light() { muted() } else { BLACK };
    let thumb_on = on_strong();
    ui.painter().circle_filled(egui::pos2(x, rect.center().y), r - 4.0, mix(thumb_off, thumb_on, t));
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t) as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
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

/// Bytes -> "850 MB" o "2.05 GB"
pub fn fmt_bytes(b: f64) -> String {
    if b >= 1e9 {
        format!("{:.2} GB", b / 1e9)
    } else {
        format!("{:.0} MB", (b / 1e6).max(1.0))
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
            egui::Frame::none()
                .fill(colors::card())
                .stroke(Stroke::new(1.0_f32, colors::modal_stroke_color()))
                .rounding(14.0)
                .shadow(egui::epaint::Shadow { offset: egui::vec2(0.0, 12.0), blur: 40.0, spread: 0.0, color: Color32::from_black_alpha(160) })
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
    egui::Frame::none()
        .fill(colors::modal_footer_fill())
        .rounding(egui::Rounding { nw: 0.0, ne: 0.0, sw: 14.0, se: 14.0 })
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
    egui::Frame::none()
        .fill(bg())
        .stroke(Stroke::new(1.0_f32, line()))
        .rounding(10.0)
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

/// Ítem de navegación lateral (texto a la izquierda, resaltado si está activo).
pub fn nav_item(ui: &mut egui::Ui, label: &str, active: bool) -> egui::Response {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 38.0), Sense::click());
    let fill = if active {
        control_hover()
    } else if resp.hovered() {
        control()
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, 7.0, fill);
    if active {
        let bar = egui::Rect::from_min_size(rect.min + egui::vec2(0.0, 9.0), egui::vec2(3.0, rect.height() - 18.0));
        ui.painter().rect_filled(bar, 1.5, strong());
    }
    let color = if active { text() } else { muted() };
    let galley = ui.painter().layout_no_wrap(label.to_owned(), FontId::proportional(14.5), color);
    let pos = egui::pos2(rect.left() + 16.0, rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(ui.painter().round_pos_to_pixels(pos), galley, color);
    resp.on_hover_cursor(CursorIcon::PointingHand)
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

/// Mini logo (azulejo negro con el símbolo de grabación). Con el easter egg de Xaste activo, el logo de Xaste.
pub fn app_mark(ui: &mut egui::Ui, size: f32) {
    let (r, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    if crate::easter::enabled() {
        let tex = xaste_texture(ui.ctx());
        ui.painter().image(
            tex.id(),
            r,
            Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
        return;
    }
    let p = ui.painter();
    p.rect_filled(r, size * 0.22, colors::app_mark_fill());
    let mark = if colors::ui_is_light() { strong() } else { WHITE };
    p.circle_stroke(r.center(), size * 0.28, Stroke::new(size * 0.07, mark));
    p.circle_filled(r.center(), size * 0.13, mark);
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
pub fn one_line(painter: &egui::Painter, text: String, font: FontId, max_w: f32) -> Arc<Galley> {
    let mut job = LayoutJob::simple_singleline(text, font, Color32::PLACEHOLDER);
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

/// Botón con una tuerca dibujada (ajustes del editor).
pub fn gear_button(ui: &mut egui::Ui) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(36.0), Sense::click());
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
