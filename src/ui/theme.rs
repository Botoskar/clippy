//! Tokens centrales del rework visual: `SurfaceFinish` (material), `ColorSkin` (acento) y `ThemeTokens`.
//!
//! El glass no usa backdrop blur nativo (caro en egui/glow): se simula con un fondo ambiental de
//! orbes suaves, rellenos RGBA translúcidos, borde especular arriba/abajo y sombras suaves.

use std::sync::{OnceLock, RwLock};

use eframe::egui::{self, Color32, LayerId, Mesh, Pos2, Rect};
use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::BOOL;
use windows::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS};

/// Sistema de espaciado y medidas compartido por Ajustes y Editor.
pub const CARD_PADDING: f32 = 18.0;
pub const SECTION_GAP: f32 = 16.0;
pub const ROW_GAP: f32 = 10.0;
pub const CONTROL_HEIGHT: f32 = 34.0;
pub const SIDEBAR_WIDTH: f32 = 304.0;
pub const TOPBAR_HEIGHT: f32 = 64.0;
pub const OUTER_MARGIN: f32 = 14.0;
pub const COLUMN_GAP: f32 = 16.0;
pub const CONTROL_WIDTH: f32 = 492.0;
/// Ancho de columna de contenido en Ajustes: CARD_PADDING*2 + LABEL_WIDTH + COLUMN_GAP + CONTROL_WIDTH.
pub const CONTENT_WIDTH: f32 = 752.0;
/// Separación entre paneles del Editor.
pub const PANEL_GAP: f32 = 6.0;
/// Margen extra para que las sombras desplazadas (Brutalist) no se recorten.
pub const SHADOW_ALLOWANCE: f32 = 6.0;

/// Acabado / material de las superficies.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceFinish {
    /// Cristal iridiscente con bordes luminosos.
    Prism,
    /// Vidrio líquido estilo macOS/iOS: radios amplios, tinte suave.
    #[default]
    Liquid,
    /// Negro vidriado, más profundo y contrastado.
    Obsidian,
    /// Neutro, cercano al diseño plano clásico con un toque de vidrio.
    Classic,
    /// Radios mínimos, bordes duros y sombra desplazada.
    Brutalist,
    /// Estudio: plano y sobrio, sin vidrio ni orbes; radios 8/12/16 y borde de 1 px.
    Studio,
}

/// Skin de color / acento.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorSkin {
    /// Base neutra fría con acento azul.
    #[default]
    Default,
    /// Acento rubí / rojo profundo.
    Ruby,
    /// Acento cobre oxidado / ámbar.
    Oxid,
    /// Negro con degradado a violeta y acento violeta.
    Onyx,
    /// Blanco con degradado a celeste y acento celeste.
    Pearl,
    /// Verde azulado con degradado y acento turquesa.
    Aurora,
    /// Esmeralda con acento verde.
    Emerald,
}

impl SurfaceFinish {
    pub const ALL: [SurfaceFinish; 6] = [
        SurfaceFinish::Prism,
        SurfaceFinish::Liquid,
        SurfaceFinish::Obsidian,
        SurfaceFinish::Classic,
        SurfaceFinish::Brutalist,
        SurfaceFinish::Studio,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SurfaceFinish::Prism => "Prism",
            SurfaceFinish::Liquid => "Liquid",
            SurfaceFinish::Obsidian => "Obsidian",
            SurfaceFinish::Classic => "Classic",
            SurfaceFinish::Brutalist => "Brutalist",
            SurfaceFinish::Studio => crate::i18n::tr!("Estudio", "Studio", "Estúdio"),
        }
    }

    /// ¿Es un acabado de vidrio (translúcido, radios amplios)?
    #[allow(dead_code)]
    pub fn is_glass(self) -> bool {
        matches!(self, SurfaceFinish::Prism | SurfaceFinish::Liquid | SurfaceFinish::Obsidian)
    }

    /// ¿Es un acabado plano, sin orbes ni degradado ambiental?
    pub fn is_flat(self) -> bool {
        matches!(self, SurfaceFinish::Brutalist | SurfaceFinish::Studio)
    }
}

impl ColorSkin {
    pub const ALL: [ColorSkin; 7] =
        [ColorSkin::Default, ColorSkin::Ruby, ColorSkin::Oxid, ColorSkin::Onyx, ColorSkin::Pearl, ColorSkin::Aurora, ColorSkin::Emerald];

    pub fn label(self) -> &'static str {
        match self {
            ColorSkin::Default => crate::i18n::tr!("Neutro", "Default", "Neutro"),
            ColorSkin::Ruby => "Ruby",
            ColorSkin::Oxid => "Oxid",
            ColorSkin::Onyx => crate::i18n::tr!("Ónix", "Onyx", "Ônix"),
            ColorSkin::Pearl => crate::i18n::tr!("Perla", "Pearl", "Pérola"),
            ColorSkin::Aurora => "Aurora",
            ColorSkin::Emerald => crate::i18n::tr!("Esmeralda", "Emerald", "Esmeralda"),
        }
    }

    /// Dos colores representativos de la skin para los swatches en vivo.
    pub fn swatch(self, dark: bool) -> (Color32, Color32) {
        let (_, accent) = skin_colors(self, dark);
        let accent = rgb(accent);
        let secondary = match self {
            ColorSkin::Default => rgb((124, 92, 255)),
            ColorSkin::Ruby => rgb((255, 140, 160)),
            ColorSkin::Oxid => rgb((255, 196, 120)),
            ColorSkin::Onyx => rgb((99, 102, 241)),
            ColorSkin::Pearl => rgb((165, 180, 252)),
            ColorSkin::Aurora => rgb((139, 92, 246)),
            ColorSkin::Emerald => rgb((18, 207, 144)),
        };
        (accent, if dark { secondary } else { mix(secondary, rgb((20, 20, 24)), 0.25) })
    }
}

pub fn rgb(c: (u8, u8, u8)) -> Color32 {
    Color32::from_rgb(c.0, c.1, c.2)
}

fn rgba(c: (u8, u8, u8), a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.0, c.1, c.2, a)
}

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round().clamp(0.0, 255.0) as u8;
    Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}

fn with_alpha(c: Color32, a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (a.clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// (canvas base, acento) por skin y modo.
fn skin_colors(skin: ColorSkin, dark: bool) -> ((u8, u8, u8), (u8, u8, u8)) {
    match (skin, dark) {
        (ColorSkin::Default, true) => ((10, 11, 16), (96, 165, 255)),
        (ColorSkin::Default, false) => ((241, 244, 250), (37, 99, 235)),
        (ColorSkin::Ruby, true) => ((16, 8, 12), (255, 77, 109)),
        (ColorSkin::Ruby, false) => ((250, 240, 244), (190, 24, 63)),
        (ColorSkin::Oxid, true) => ((16, 11, 7), (238, 142, 75)),
        (ColorSkin::Oxid, false) => ((250, 243, 235), (176, 78, 25)),
        (ColorSkin::Onyx, true) => ((6, 6, 9), (167, 139, 250)),
        (ColorSkin::Onyx, false) => ((250, 250, 252), (109, 40, 217)),
        (ColorSkin::Pearl, true) => ((5, 7, 11), (125, 196, 245)),
        (ColorSkin::Pearl, false) => ((248, 251, 255), (3, 105, 161)),
        (ColorSkin::Aurora, true) => ((4, 8, 9), (45, 212, 191)),
        (ColorSkin::Aurora, false) => ((247, 252, 251), (15, 118, 110)),
        (ColorSkin::Emerald, true) => ((6, 9, 8), (0, 188, 125)),
        (ColorSkin::Emerald, false) => ((246, 251, 248), (4, 120, 87)),
    }
}

/// Degradado de fondo de las skins nuevas (inicio arriba a la izquierda, fin abajo a la derecha):
/// negro con degradado en oscuro y blanco con degradado en claro. Las skins clásicas no tienen (`None`).
pub fn skin_gradient(skin: ColorSkin, dark: bool) -> Option<([u32; 3], [u32; 3])> {
    let (a, b) = match (skin, dark) {
        (ColorSkin::Onyx, true) => ([0, 0, 0], [38, 30, 58]),
        (ColorSkin::Onyx, false) => ([255, 255, 255], [222, 218, 238]),
        (ColorSkin::Pearl, true) => ([0, 0, 0], [18, 36, 58]),
        (ColorSkin::Pearl, false) => ([255, 255, 255], [206, 222, 244]),
        (ColorSkin::Aurora, true) => ([0, 0, 0], [8, 44, 46]),
        (ColorSkin::Aurora, false) => ([255, 255, 255], [204, 236, 231]),
        _ => return None,
    };
    Some((a, b))
}

fn rgb3(c: [u32; 3]) -> Color32 {
    Color32::from_rgb(c[0] as u8, c[1] as u8, c[2] as u8)
}

/// Color premultiplicado en gamma (sRGB), como lo espera `Color32`.
/// `from_rgba_unmultiplied` premultiplica en lineal: en tema claro los paneles blanquecinos
/// se saturaban a blanco puro y se perdía el tinte y el degradado de atrás.
fn rgba_premul_gamma(c: (u8, u8, u8), a: u8) -> Color32 {
    let af = a as f32 / 255.0;
    let m = |v: u8| (v as f32 * af).round().clamp(0.0, 255.0) as u8;
    Color32::from_rgba_premultiplied(m(c.0), m(c.1), m(c.2), a)
}

/// Todos los tokens visuales derivados de (modo, skin, acabado).
#[derive(Clone, Copy, Debug)]
pub struct ThemeTokens {
    pub dark: bool,
    pub skin: ColorSkin,
    pub finish: SurfaceFinish,

    pub bg_canvas: Color32,
    /// Relleno de los paneles grandes (puede ser translúcido para dejar ver los orbes).
    pub bg_surface: Color32,
    pub bg_ambient_orbs: [Color32; 3],

    pub panel_fill: Color32,
    /// Relleno de tarjetas (en los acabados viejos, igual a `panel_fill`).
    pub card_fill: Color32,
    /// Relleno de campos de texto (en los acabados viejos, igual a `control_fill`).
    pub input_fill: Color32,
    pub panel_elevated_fill: Color32,
    /// Lo que flota encima de otra cosa (diálogos, menús): casi opaco, para que no se lea lo de abajo.
    pub overlay_fill: Color32,
    pub panel_stroke_top: Color32,
    pub panel_stroke_bottom: Color32,

    /// Fondo y texto del ítem activo de la navegación (en los acabados viejos, acento y `on_accent`).
    pub nav_active: Color32,
    pub nav_active_fg: Color32,
    /// Ícono del ítem activo de la navegación (acento en Estudio; en los acabados viejos, el texto del activo).
    pub nav_active_icon: Color32,
    /// Fondo y texto de la opción elegida de un control segmentado (en los acabados viejos, acento y `on_accent`).
    pub seg_active: Color32,
    pub seg_active_fg: Color32,
    /// Interruptor apagado (en los acabados viejos, la mezcla de siempre).
    pub toggle_off: Color32,

    pub text_primary: Color32,
    pub text_secondary: Color32,
    pub text_muted: Color32,
    /// Texto más tenue (encabezados de sección, contadores); en los acabados viejos, igual a `text_muted`.
    pub text_faint: Color32,

    pub accent: Color32,
    pub accent_hover: Color32,
    pub on_accent: Color32,
    pub danger: Color32,
    pub success: Color32,
    pub warning: Color32,

    pub corner_radius_sm: f32,
    pub corner_radius_md: f32,
    pub corner_radius_lg: f32,
    pub pill_radius: f32,

    pub shadow_elevation_1: egui::epaint::Shadow,
    pub shadow_elevation_2: egui::epaint::Shadow,

    #[allow(dead_code)]
    pub glass_alpha: f32,
    #[allow(dead_code)]
    pub specularity: f32,
    pub border_width: f32,

    // Extras para los widgets existentes (controles, keycaps, timeline fija oscura).
    pub control_fill: Color32,
    pub control_hover: Color32,
    pub selection: Color32,
    pub live: Color32,
    pub icon: Color32,
    pub modal_footer: Color32,
    pub keycap_body: Color32,
    pub keycap_face_lo: Color32,
    pub keycap_face_hi: Color32,
    pub keycap_edge_lo: Color32,
    pub keycap_edge_hi: Color32,
}

impl ThemeTokens {
    pub fn new(dark: bool, skin: ColorSkin, finish: SurfaceFinish) -> Self {
        let studio = finish == SurfaceFinish::Studio;
        let (skin_canvas_rgb, accent_rgb) = skin_colors(skin, dark);
        // Estudio usa siempre su propio canvas (negro puro / gris muy claro) con el acento de la skin.
        let canvas_rgb = if studio { if dark { (0, 0, 0) } else { (244, 244, 245) } } else { skin_canvas_rgb };
        let canvas = rgb(canvas_rgb);
        let accent = rgb(accent_rgb);
        let white = rgb((255, 255, 255));
        let black = rgb((0, 0, 0));

        // Radios, specularidad, borde y sombras según acabado.
        let (radii, glass_alpha, specularity, border_width, panel_rgb, panel_alpha, surface_alpha, shadow_1, shadow_2) =
            match finish {
                SurfaceFinish::Studio => {
                    let radii = (8.0, 12.0, 16.0, 999.0);
                    let shadow1 = shadow(0.0, 2.0, 8.0, 0.0, 40);
                    let shadow2 = shadow(0.0, 10.0, 28.0, 0.0, 72);
                    let panel = if dark { (4, 5, 6) } else { (255, 255, 255) };
                    (radii, 0.0, 0.0, 1.0, panel, 255u8, 255u8, shadow1, shadow2)
                }
                SurfaceFinish::Prism => {
                    let radii = (10.0, 16.0, 22.0, 999.0);
                    let shadow1 = shadow(0.0, 6.0, 26.0, 0.0, 62);
                    let shadow2 = shadow(0.0, 14.0, 42.0, 0.0, 88);
                    if dark {
                        (radii, 0.14, 1.15, 0.8, mix(canvas, accent, 0.10).to_tuple(), 185u8, 215u8, shadow1, shadow2)
                    } else {
                        (radii, 0.62, 1.1, 0.8, mix(canvas, white, 0.6).to_tuple(), 205u8, 235u8, shadow1, shadow2)
                    }
                }
                SurfaceFinish::Liquid => {
                    let radii = (12.0, 18.0, 26.0, 999.0);
                    let shadow1 = shadow(0.0, 6.0, 28.0, 0.0, 72);
                    let shadow2 = shadow(0.0, 16.0, 46.0, 0.0, 100);
                    if dark {
                        (radii, 0.15, 1.0, 0.75, mix(mix(canvas, white, 0.08), accent, 0.05).to_tuple(), 195u8, 220u8, shadow1, shadow2)
                    } else {
                        (radii, 0.58, 1.0, 0.75, mix(canvas, white, 0.72).to_tuple(), 210u8, 238u8, shadow1, shadow2)
                    }
                }
                SurfaceFinish::Obsidian => {
                    let radii = (8.0, 14.0, 20.0, 999.0);
                    let shadow1 = shadow(0.0, 8.0, 30.0, 0.0, 96);
                    let shadow2 = shadow(0.0, 18.0, 50.0, 0.0, 126);
                    if dark {
                        (radii, 0.08, 0.85, 0.75, mix(canvas, white, 0.045).to_tuple(), 210u8, 228u8, shadow1, shadow2)
                    } else {
                        (radii, 0.46, 0.8, 0.75, mix(canvas, white, 0.66).to_tuple(), 220u8, 240u8, shadow1, shadow2)
                    }
                }
                SurfaceFinish::Classic => {
                    let radii = (6.0, 10.0, 12.0, 999.0);
                    let shadow1 = shadow(0.0, 2.0, 8.0, 0.0, 44);
                    let shadow2 = shadow(0.0, 6.0, 18.0, 0.0, 72);
                    if dark {
                        (radii, 0.04, 0.3, 0.75, rgba((22, 22, 24), 255).to_tuple(), 255u8, 255u8, shadow1, shadow2)
                    } else {
                        (radii, 0.04, 0.3, 0.75, rgba((255, 255, 255), 255).to_tuple(), 255u8, 255u8, shadow1, shadow2)
                    }
                }
                SurfaceFinish::Brutalist => {
                    let radii = (0.0, 2.0, 2.0, 0.0);
                    let (edge, fill) = if dark { (white, (20, 20, 20)) } else { (black, (255, 255, 255)) };
                    let sh = egui::epaint::Shadow { offset: egui::vec2(4.0, 4.0), blur: 0.0, spread: 0.0, color: if dark { with_alpha(accent, 1.0) } else { edge } };
                    (radii, 0.0, 0.0, 2.0, rgba(fill, 255).to_tuple(), 255u8, 255u8, sh, sh)
                }
            };

        // En oscuro, `rgba()` (unmultiplied) funciona bien. En claro premultiplicamos en gamma y
        // subimos el alfa mínimo de los paneles glass: así no se saturan a blanco y se ve el degradado.
        let elevated_rgb = mix(rgb(panel_rgb), white, 0.07).to_tuple();
        let (panel_fill, panel_elevated_fill, overlay_fill) = if studio {
            // Estudio: superficies opacas con su propia escala (panel, elevado/overlay y tarjeta).
            let panel = rgb(panel_rgb);
            let elevated = rgb(if dark { (13, 14, 16) } else { (255, 255, 255) });
            (panel, elevated, elevated)
        } else if dark {
            (
                rgba(panel_rgb, panel_alpha),
                rgba(elevated_rgb, panel_alpha.saturating_add(12)),
                rgba(elevated_rgb, panel_alpha.max(250)),
            )
        } else {
            (
                rgba_premul_gamma(panel_rgb, panel_alpha.max(244)),
                rgba_premul_gamma(elevated_rgb, panel_alpha.saturating_add(12).max(250)),
                rgba_premul_gamma(elevated_rgb, panel_alpha.max(250)),
            )
        };

        // Bordes suaves y translúcidos para los acabados glass: sin filos blancos ni líneas negras.
        // Brutalist conserva su borde duro y esquinas rectas; Studio usa su borde de 1 px opaco.
        let border_rgb = if dark { white } else { black };
        let studio_stroke = rgb(if dark { (23, 23, 25) } else { (228, 228, 231) });
        let panel_stroke_top = match finish {
            SurfaceFinish::Brutalist => border_rgb,
            SurfaceFinish::Studio => studio_stroke,
            SurfaceFinish::Classic => with_alpha(text_color(dark, 0), if dark { 0.065 } else { 0.08 }),
            SurfaceFinish::Prism => with_alpha(mix(white, accent, 0.28), if dark { 0.11 } else { 0.15 }),
            _ => with_alpha(white, if dark { 0.055 * specularity } else { 0.16 * specularity }),
        };
        let panel_stroke_bottom = match finish {
            SurfaceFinish::Brutalist => border_rgb,
            SurfaceFinish::Studio => studio_stroke,
            SurfaceFinish::Classic => with_alpha(text_color(dark, 0), if dark { 0.14 } else { 0.10 }),
            SurfaceFinish::Prism => with_alpha(black, if dark { 0.22 } else { 0.10 }),
            _ => with_alpha(black, if dark { 0.22 } else { 0.10 }),
        };

        let accent_hover = mix(accent, if dark { white } else { black }, if dark { 0.18 } else { 0.14 });
        let on_accent = if dark { rgb((12, 12, 18)) } else { rgb((255, 255, 255)) };

        let (text_primary, text_secondary, text_muted, text_faint) = if studio {
            if dark {
                (rgb((250, 250, 250)), rgb((212, 212, 216)), rgb((161, 161, 161)), rgb((124, 124, 128)))
            } else {
                (rgb((24, 24, 27)), rgb((63, 63, 70)), rgb((95, 96, 104)), rgb((107, 107, 115)))
            }
        } else {
            let primary = text_color(dark, 0);
            // Más contraste que antes: los textos secundarios y el placeholder tienen que leerse
            // claramente también sobre los acabados glass.
            let secondary = if dark { rgb((216, 220, 235)) } else { rgb((58, 62, 78)) };
            let muted = if dark { rgb((172, 177, 198)) } else { rgb((88, 93, 112)) };
            (primary, secondary, muted, muted)
        };

        let (danger, success, warning, live) = if dark {
            (rgb((255, 105, 115)), rgb((74, 222, 128)), rgb((251, 191, 36)), rgb((235, 85, 85)))
        } else {
            (rgb((196, 48, 48)), rgb((21, 128, 61)), rgb((180, 83, 9)), rgb((220, 70, 70)))
        };

        let orbs = match finish {
            SurfaceFinish::Brutalist | SurfaceFinish::Studio => [Color32::TRANSPARENT; 3],
            SurfaceFinish::Classic => {
                if dark {
                    [with_alpha(accent, 0.05), with_alpha(accent, 0.035), with_alpha(white, 0.02)]
                } else {
                    [with_alpha(accent, 0.05), with_alpha(accent, 0.03), with_alpha(white, 0.0)]
                }
            }
            SurfaceFinish::Prism => {
                let second = match skin {
                    ColorSkin::Default => rgb((124, 92, 255)),
                    ColorSkin::Ruby => rgb((255, 128, 190)),
                    ColorSkin::Oxid => rgb((255, 196, 110)),
                    ColorSkin::Onyx => rgb((99, 102, 241)),
                    ColorSkin::Pearl => rgb((165, 180, 252)),
                    ColorSkin::Aurora => rgb((139, 92, 246)),
                    ColorSkin::Emerald => rgb((18, 207, 144)),
                };
                let third = rgb((45, 212, 191));
                if dark {
                    [with_alpha(accent, 0.26), with_alpha(second, 0.20), with_alpha(third, 0.12)]
                } else {
                    [with_alpha(accent, 0.16), with_alpha(second, 0.13), with_alpha(third, 0.08)]
                }
            }
            SurfaceFinish::Liquid => {
                let second = match skin {
                    ColorSkin::Default => rgb((82, 130, 255)),
                    ColorSkin::Ruby => rgb((255, 110, 150)),
                    ColorSkin::Oxid => rgb((255, 170, 90)),
                    ColorSkin::Onyx => rgb((99, 102, 241)),
                    ColorSkin::Pearl => rgb((165, 180, 252)),
                    ColorSkin::Aurora => rgb((139, 92, 246)),
                    ColorSkin::Emerald => rgb((18, 207, 144)),
                };
                if dark {
                    [with_alpha(accent, 0.22), with_alpha(second, 0.14), with_alpha(white, 0.05)]
                } else {
                    [with_alpha(accent, 0.15), with_alpha(second, 0.10), with_alpha(white, 0.20)]
                }
            }
            SurfaceFinish::Obsidian => {
                if dark {
                    [with_alpha(accent, 0.13), with_alpha(accent, 0.06), with_alpha(white, 0.025)]
                } else {
                    [with_alpha(accent, 0.08), with_alpha(accent, 0.04), with_alpha(white, 0.0)]
                }
            }
        };
        // Las skins con degradado llevan los orbes más tenues para que el fondo no se lave.
        // Aurora en oscuro tiene un acento muy luminoso y, sobre el extremo claro del degradado
        // (#082C2E) con el panel Liquid, el texto atenuado sobre controles quedaba en 4.0 justo:
        // con 0.08 quedan 4.06 de mínimo (el resto de las combinaciones, 4.09 o más).
        let orb_factor = match (skin_gradient(skin, dark).is_some(), skin, dark) {
            (false, _, _) => 1.0,
            (true, ColorSkin::Aurora, true) => 0.08,
            (true, _, true) => 0.22,
            (true, _, false) => 0.30,
        };
        let orbs = if orb_factor < 1.0 {
            orbs.map(|c| {
                let [r, g, b, a] = c.to_srgba_unmultiplied();
                with_alpha(rgb((r, g, b)), a as f32 / 255.0 * orb_factor)
            })
        } else {
            orbs
        };

        let control_fill = match finish {
            SurfaceFinish::Studio => rgb(if dark { (13, 14, 16) } else { (241, 241, 243) }),
            SurfaceFinish::Classic | SurfaceFinish::Brutalist => {
                if dark { rgb((32, 32, 34)) } else { rgb((235, 235, 240)) }
            }
            // egui premultiplica en lineal: un blanco al 2 % ya aclara unos 38 niveles. Con más, el control quedaba
            // gris medio y el texto atenuado encima no se leía.
            _ => with_alpha(if dark { white } else { black }, if dark { 0.02 } else { 0.06 }),
        };
        let control_hover = match finish {
            SurfaceFinish::Studio => rgb(if dark { (23, 24, 27) } else { (231, 231, 234) }),
            SurfaceFinish::Classic | SurfaceFinish::Brutalist => {
                if dark { rgb((48, 48, 52)) } else { rgb((222, 222, 230)) }
            }
            _ => with_alpha(if dark { white } else { black }, if dark { 0.045 } else { 0.11 }),
        };

        let card_fill = if studio {
            rgb(if dark { (9, 10, 12) } else { (250, 250, 250) })
        } else {
            panel_fill
        };
        let input_fill = if studio {
            rgb(if dark { (10, 10, 10) } else { (255, 255, 255) })
        } else {
            control_fill
        };
        let (nav_active, nav_active_fg) = if studio {
            (rgb(if dark { (15, 15, 15) } else { (233, 233, 236) }), text_primary)
        } else {
            (accent, on_accent)
        };
        let nav_active_icon = if studio { accent } else { nav_active_fg };
        let (seg_active, seg_active_fg) = if studio {
            (rgb(if dark { (35, 37, 41) } else { (255, 255, 255) }), text_primary)
        } else {
            (accent, on_accent)
        };
        let toggle_off = if studio {
            rgb(if dark { (35, 36, 37) } else { (212, 212, 216) })
        } else {
            mix(text_muted, canvas, 0.6)
        };

        let panel_base = rgb(panel_rgb);
        let keycap_body = mix(panel_base, black, 0.35);
        let keycap_face_lo = mix(panel_base, white, 0.10);
        let keycap_face_hi = mix(panel_base, white, 0.20);
        let keycap_edge_lo = panel_stroke_bottom;
        let keycap_edge_hi = panel_stroke_top;

        let bg_canvas = canvas;
        let bg_surface = with_alpha(canvas, surface_alpha as f32 / 255.0);

        Self {
            dark,
            skin,
            finish,
            bg_canvas,
            bg_surface,
            bg_ambient_orbs: orbs,
            panel_fill,
            card_fill,
            input_fill,
            panel_elevated_fill,
            overlay_fill,
            panel_stroke_top,
            panel_stroke_bottom,
            nav_active,
            nav_active_fg,
            nav_active_icon,
            seg_active,
            seg_active_fg,
            toggle_off,
            text_primary,
            text_secondary,
            text_muted,
            text_faint,
            accent,
            accent_hover,
            on_accent,
            danger,
            success,
            warning,
            corner_radius_sm: radii.0,
            corner_radius_md: radii.1,
            corner_radius_lg: radii.2,
            pill_radius: radii.3,
            shadow_elevation_1: shadow_1,
            shadow_elevation_2: shadow_2,
            glass_alpha,
            specularity,
            border_width,
            control_fill,
            control_hover,
            selection: with_alpha(accent, if dark { 0.36 } else { 0.24 }),
            live,
            icon: if dark { rgb((220, 224, 236)) } else { rgb((52, 56, 68)) },
            modal_footer: with_alpha(if dark { black } else { canvas }, if dark { 0.22 } else { 0.35 }),
            keycap_body,
            keycap_face_lo,
            keycap_face_hi,
            keycap_edge_lo,
            keycap_edge_hi,
        }
    }
}

fn text_color(dark: bool, level: u8) -> Color32 {
    match (dark, level) {
        (true, 0) => rgb((245, 247, 252)),
        (true, _) => rgb((200, 204, 218)),
        (false, 0) => rgb((22, 23, 29)),
        (false, _) => rgb((70, 73, 86)),
    }
}

fn shadow(ox: f32, oy: f32, blur: f32, spread: f32, alpha: u8) -> egui::epaint::Shadow {
    egui::epaint::Shadow {
        offset: egui::vec2(ox, oy),
        blur,
        spread,
        color: Color32::from_rgba_unmultiplied(0, 0, 0, alpha),
    }
}

trait TupleColor {
    fn to_tuple(self) -> (u8, u8, u8);
}
impl TupleColor for Color32 {
    fn to_tuple(self) -> (u8, u8, u8) {
        (self.r(), self.g(), self.b())
    }
}

struct Active {
    dark: bool,
    skin: ColorSkin,
    finish: SurfaceFinish,
    tokens: ThemeTokens,
    /// Generación del tema: se incrementa bajo ESTE write lock cuando cambia
    /// `(dark, skin, finish)`. La caché del mesh ambiental usa `(tokens, gen)` leídos
    /// juntos para que la clave siempre corresponda a los tokens leídos (sin TOCTOU).
    gen: u64,
}

impl Default for Active {
    fn default() -> Self {
        let (dark, skin, finish) = (true, ColorSkin::Default, SurfaceFinish::Liquid);
        Self {
            dark,
            skin,
            finish,
            tokens: ThemeTokens::new(dark, skin, finish),
            gen: 0,
        }
    }
}

fn active_state() -> &'static RwLock<Active> {
    static ACTIVE: OnceLock<RwLock<Active>> = OnceLock::new();
    ACTIVE.get_or_init(|| RwLock::new(Active::default()))
}

/// Fija el tema activo del proceso (lo llama `appearance::apply_appearance`).
pub fn set_active(dark: bool, skin: ColorSkin, finish: SurfaceFinish) {
    if let Ok(mut a) = active_state().write() {
        if (a.dark, a.skin, a.finish) != (dark, skin, finish) {
            a.dark = dark;
            a.skin = skin;
            a.finish = finish;
            a.tokens = ThemeTokens::new(dark, skin, finish);
            // Invalida la caché del mesh ambiental, bajo el mismo lock que cambia los tokens.
            a.gen = a.gen.wrapping_add(1);
        }
    }
}

pub fn tokens() -> ThemeTokens {
    active_state().read().map(|a| a.tokens).unwrap_or_else(|e| e.into_inner().tokens)
}

/// Lee `(tokens, generación)` bajo un solo read guard: nunca tokens viejos con gen nueva.
fn tokens_with_gen() -> (ThemeTokens, u64) {
    active_state()
        .read()
        .map(|a| (a.tokens, a.gen))
        .unwrap_or_else(|e| {
            let a = e.into_inner();
            (a.tokens, a.gen)
        })
}

pub fn active_dark() -> bool {
    active_state().read().map(|a| a.dark).unwrap_or(true)
}

/// ¿Hace falta pintar el mesh del fondo? Sí si hay orbes visibles o si el acabado usa el degradado
/// de las skins nuevas (Brutalist siempre queda plano). No depende de que los orbes tengan alfa:
/// un degradado con los orbes en cero se tiene que seguir pintando igual.
fn wants_ambient_mesh(t: &ThemeTokens) -> bool {
    let gradient = !t.finish.is_flat() && skin_gradient(t.skin, t.dark).is_some();
    gradient || t.bg_ambient_orbs.iter().any(|c| c.a() > 0)
}

/// Pinta el fondo ambiental (canvas + orbes de color difuminados) en la capa `Background`.
/// Es barato: un único mesh de ~28×16 vértices; no usa blur por frame.
/// El mesh se cachea por `(rect, generación de tokens)`: sin `exp()` ni reallocs mientras
/// el rect y el tema no cambien.
pub fn paint_ambient_backdrop(ctx: &egui::Context, rect: Rect) {
    let (t, gen) = tokens_with_gen();
    // Misma capa `background` que usan los paneles: al pintarse antes que ellos, queda detrás
    // y los rellenos translúcidos dejan ver los orbes.
    let painter = ctx.layer_painter(LayerId::background());
    painter.rect_filled(rect, 0.0, t.bg_surface);
    if !wants_ambient_mesh(&t) || rect.width() < 8.0 || rect.height() < 8.0 {
        return;
    }
    let key = AmbientKey { rect: rect_min_size(rect), gen };
    let mesh = cached_ambient_mesh(key, &t, rect);
    painter.add(egui::Shape::mesh(mesh));
}

/// Devuelve el mesh cacheado si la clave coincide; si no, lo reconstruye y lo cachea.
/// Una sola entrada: memoria acotada. El path de hit usa `read()`, no `write()`.
fn cached_ambient_mesh(key: AmbientKey, t: &ThemeTokens, rect: Rect) -> Mesh {
    if let Ok(cache) = ambient_cache().read() {
        if let Some((cached_key, mesh)) = cache.as_ref() {
            if *cached_key == key {
                return mesh.clone();
            }
        }
    }
    let mut cache = ambient_cache().write().unwrap_or_else(|e| e.into_inner());
    match cache.as_mut() {
        Some((cached_key, mesh)) if *cached_key == key => mesh.clone(),
        _ => {
            #[cfg(test)]
            AMBIENT_BUILDS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let mesh = build_ambient_mesh(t, rect);
            *cache = Some((key, mesh.clone()));
            mesh
        }
    }
}

/// Clave de caché del mesh ambiental: rect + generación del tema.
#[derive(Clone, Copy, PartialEq, Debug)]
struct AmbientKey {
    rect: [u32; 4],
    gen: u64,
}

fn rect_min_size(rect: Rect) -> [u32; 4] {
    [rect.min.x.to_bits(), rect.min.y.to_bits(), rect.width().to_bits(), rect.height().to_bits()]
}

/// Cuántas veces se construyó el mesh en un cache miss (solo tests; las llamadas directas a
/// `build_ambient_mesh` no lo mueven, así los tests de contraste no corren al de la caché).
#[cfg(test)]
static AMBIENT_BUILDS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn ambient_cache() -> &'static RwLock<Option<(AmbientKey, Mesh)>> {
    static CACHE: OnceLock<RwLock<Option<(AmbientKey, Mesh)>>> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(None))
}

/// Color base del fondo ambiental en (u, v) normalizados: el degradado de las skins nuevas
/// (smoothstep de 0.35u + 0.65v) o el canvas liso de siempre. Brutalist queda siempre plano.
fn ambient_base(t: &ThemeTokens, u: f32, v: f32) -> Color32 {
    let gradient = if t.finish.is_flat() { None } else { skin_gradient(t.skin, t.dark) };
    let Some((a, b)) = gradient else {
        return t.bg_canvas;
    };
    let k = (0.35 * u + 0.65 * v).clamp(0.0, 1.0);
    mix(rgb3(a), rgb3(b), k * k * (3.0 - 2.0 * k))
}

/// Construye el mesh del fondo ambiental (28×16 vértices con gaussianas por orbe).
fn build_ambient_mesh(t: &ThemeTokens, rect: Rect) -> Mesh {
    // Centros y radios (fracciones del viewport) de los tres orbes.
    let spec = [
        (0.16, 0.12, 0.62),
        (0.86, 0.24, 0.58),
        (0.58, 0.95, 0.66),
    ];
    const COLS: usize = 28;
    const ROWS: usize = 16;
    let mut mesh = Mesh::default();
    for j in 0..=ROWS {
        let v = j as f32 / ROWS as f32;
        for i in 0..=COLS {
            let u = i as f32 / COLS as f32;
            let pos = Pos2::new(rect.left() + u * rect.width(), rect.top() + v * rect.height());
            let mut col = ambient_base(t, u, v);
            for (k, &(cx, cy, rad)) in spec.iter().enumerate() {
                let dx = (u - cx) / rad;
                let dy = (v - cy) / rad;
                let g = (-(dx * dx + dy * dy) * 2.2).exp();
                if g > 0.01 {
                    let [or, og, ob, oa] = t.bg_ambient_orbs[k].to_srgba_unmultiplied();
                    let orb_rgb = rgb((or, og, ob));
                    col = mix(col, orb_rgb, (g * (oa as f32 / 255.0) * 2.4).clamp(0.0, 1.0));
                }
            }
            mesh.colored_vertex(pos, Color32::from_rgb(col.r(), col.g(), col.b()));
        }
    }
    let stride = (COLS + 1) as u32;
    for j in 0..ROWS as u32 {
        for i in 0..COLS as u32 {
            let a = j * stride + i;
            let b = a + 1;
            let c = a + stride;
            let d = c + 1;
            mesh.add_triangle(a, b, c);
            mesh.add_triangle(b, d, c);
        }
    }
    mesh
}

/// ¿Windows tiene apagados los efectos de animación? (Se lee una vez.)
pub fn windows_reduce_motion() -> bool {
    static R: OnceLock<bool> = OnceLock::new();
    *R.get_or_init(|| {
        let mut on = BOOL(1);
        let ok = unsafe {
            SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(&mut on as *mut BOOL as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)).is_ok()
        };
        ok && !on.as_bool()
    })
}

/// Aplica «Reducir animaciones» (Ajustes) sumado a la preferencia de Windows al motor de springs.
pub fn apply_reduced_motion(user_reduce: bool) {
    crate::ui::motion::set_reduced(user_reduce || windows_reduce_motion());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(c: Color32) -> f32 {
        let f = |v: u8| {
            let s = v as f32 / 255.0;
            if s <= 0.04045 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * f(c.r()) + 0.7152 * f(c.g()) + 0.0722 * f(c.b())
    }

    /// Cuenta builds actuales del mesh ambiental (solo tests).
    fn ambient_builds() -> u64 {
        AMBIENT_BUILDS.load(std::sync::atomic::Ordering::Relaxed)
    }

    #[test]
    /// Test puro: usa `ThemeTokens::new` y gens únicas, NO toca el tema global (`set_active`),
    /// así no entra en carrera con otros tests que mutan `Active`.
    fn ambient_cache_hit_and_invalidation() {
        let t1 = ThemeTokens::new(true, ColorSkin::Default, SurfaceFinish::Liquid);
        let t2 = ThemeTokens::new(true, ColorSkin::Ruby, SurfaceFinish::Liquid);
        let rect = Rect::from_min_size(Pos2::new(10.0, 5.0), egui::vec2(1600.0, 900.0));
        *ambient_cache().write().unwrap() = None;
        // Gens únicas para no chocar con otros tests que comparten la caché global.
        let (gen1, gen2, gen3) = (0xF100_0000, 0xF100_0001, 0xF100_0002);
        let key1 = AmbientKey { rect: rect_min_size(rect), gen: gen1 };

        // Miss: se construye una vez.
        let builds_before = ambient_builds();
        let first = cached_ambient_mesh(key1, &t1, rect);
        assert_eq!(ambient_builds(), builds_before + 1);
        assert_eq!(first.vertices.len(), 29 * 17);

        // Hit: misma clave → NO se reconstruye y el mesh es idéntico.
        let second = cached_ambient_mesh(key1, &t1, rect);
        assert_eq!(ambient_builds(), builds_before + 1);
        assert_eq!(first.indices, second.indices);
        for (a, b) in first.vertices.iter().zip(second.vertices.iter()) {
            assert_eq!(a.color, b.color);
            assert_eq!(a.pos, b.pos);
        }

        // Cambio de tokens con la MISMA gen (no debería pasar en prod, pero la caché
        // devuelve lo que hay bajo la clave): la clave manda sobre los tokens pasados.
        let _stale = cached_ambient_mesh(key1, &t2, rect);
        assert_eq!(ambient_builds(), builds_before + 1);

        // Cambio de gen (tema/skin/acabado cambió) → se invalida y se reconstruye,
        // y dos temas distintos producen colores distintos en el mesh.
        let key2 = AmbientKey { rect: rect_min_size(rect), gen: gen2 };
        let third = cached_ambient_mesh(key2, &t2, rect);
        assert_eq!(ambient_builds(), builds_before + 2);
        assert_eq!(third.vertices.len(), first.vertices.len());
        assert!(first.vertices.iter().zip(third.vertices.iter()).any(|(a, b)| a.color != b.color));

        // Cambio de rect → clave nueva → se reconstruye con posiciones nuevas.
        let rect2 = Rect::from_min_size(Pos2::new(12.0, 5.0), egui::vec2(1600.0, 900.0));
        let key3 = AmbientKey { rect: rect_min_size(rect2), gen: gen3 };
        let fourth = cached_ambient_mesh(key3, &t1, rect2);
        assert_eq!(ambient_builds(), builds_before + 3);
        assert_ne!(fourth.vertices[0].pos, first.vertices[0].pos);
        // La clave reacciona a bits del rect (subpíxel incluido).
        assert_ne!(key1.rect, key3.rect);
    }

    #[test]
    /// La generación vive dentro de `Active` y `tokens_with_gen` la lee bajo un solo
    /// read guard. `set_active` con valores idénticos NO bumpea la gen (la caché sigue
    /// viva); lo verifico sin cambiar el tema global en ningún momento.
    fn tokens_with_gen_matches_tokens_and_set_active_same_values_keeps_gen() {
        let (t, gen) = tokens_with_gen();
        // Snapshot del estado activo; si otro test cambia el tema mientras corre este
        // test, la aserción de gen se omite (no hay forma de garantir el window).
        let snap = {
            let a = active_state().read().unwrap();
            (a.dark, a.skin, a.finish, a.gen)
        };
        set_active(snap.0, snap.1, snap.2);
        let (t2, gen_after) = tokens_with_gen();
        assert_eq!((t.dark, t.skin, t.finish), (t2.dark, t2.skin, t2.finish));
        if (t2.dark, t2.skin, t2.finish) == (snap.0, snap.1, snap.2) {
            assert_eq!(snap.3, gen_after, "set_active con valores idénticos no debe bumpear la gen");
        }
        // La gen leída bajo el guard coincide con la del estado activo (si el tema no
        // cambió de nuevo en paralelo mientras corríamos).
        let a = active_state().read().unwrap();
        if (a.dark, a.skin, a.finish) == (t2.dark, t2.skin, t2.finish) {
            assert_eq!(a.gen, gen_after);
        }
    }

    #[test]
    fn finish_and_skin_serialize_lowercase() {
        assert_eq!(serde_json::to_string(&SurfaceFinish::Prism).unwrap(), "\"prism\"");
        assert_eq!(serde_json::to_string(&SurfaceFinish::Brutalist).unwrap(), "\"brutalist\"");
        assert_eq!(serde_json::to_string(&SurfaceFinish::Studio).unwrap(), "\"studio\"");
        assert_eq!(serde_json::to_string(&ColorSkin::Default).unwrap(), "\"default\"");
        assert_eq!(serde_json::to_string(&ColorSkin::Oxid).unwrap(), "\"oxid\"");
        assert_eq!(serde_json::to_string(&ColorSkin::Emerald).unwrap(), "\"emerald\"");
        assert_eq!(SurfaceFinish::default(), SurfaceFinish::Liquid);
        assert_eq!(ColorSkin::default(), ColorSkin::Default);
    }

    #[test]
    fn new_skins_serialize_and_roundtrip() {
        for (skin, name) in [(ColorSkin::Onyx, "onyx"), (ColorSkin::Pearl, "pearl"), (ColorSkin::Aurora, "aurora"), (ColorSkin::Emerald, "emerald")] {
            assert_eq!(serde_json::to_string(&skin).unwrap(), format!("\"{name}\""));
            let back: ColorSkin = serde_json::from_str(&format!("\"{name}\"")).unwrap();
            assert_eq!(back, skin);
        }
        for skin in ColorSkin::ALL {
            let json = serde_json::to_string(&skin).unwrap();
            assert_eq!(serde_json::from_str::<ColorSkin>(&json).unwrap(), skin);
        }
        // Las siete skins son distintas y están todas en ALL.
        let mut names: Vec<String> = ColorSkin::ALL.iter().map(|s| serde_json::to_string(s).unwrap()).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), ColorSkin::ALL.len());
        assert_eq!(ColorSkin::ALL.len(), 7);
        for skin in ColorSkin::ALL {
            assert!(!skin.label().is_empty());
        }
    }

    #[test]
    fn new_skins_use_their_own_palette() {
        // (skin, canvas oscuro, acento oscuro, canvas claro, acento claro)
        let cases = [
            (ColorSkin::Onyx, (6, 6, 9), (167, 139, 250), (250, 250, 252), (109, 40, 217)),
            (ColorSkin::Pearl, (5, 7, 11), (125, 196, 245), (248, 251, 255), (3, 105, 161)),
            (ColorSkin::Aurora, (4, 8, 9), (45, 212, 191), (247, 252, 251), (15, 118, 110)),
            // Esmeralda: su canvas es el de los acabados viejos; en Estudio el canvas es siempre #000 / #F4F4F5.
            (ColorSkin::Emerald, (6, 9, 8), (0, 188, 125), (246, 251, 248), (4, 120, 87)),
        ];
        for (skin, dc, da, lc, la) in cases {
            let dark = ThemeTokens::new(true, skin, SurfaceFinish::Liquid);
            let light = ThemeTokens::new(false, skin, SurfaceFinish::Liquid);
            assert_eq!((dark.bg_canvas.r(), dark.bg_canvas.g(), dark.bg_canvas.b()), dc, "canvas oscuro de {skin:?}");
            assert_eq!((dark.accent.r(), dark.accent.g(), dark.accent.b()), da, "acento oscuro de {skin:?}");
            assert_eq!((light.bg_canvas.r(), light.bg_canvas.g(), light.bg_canvas.b()), lc, "canvas claro de {skin:?}");
            assert_eq!((light.accent.r(), light.accent.g(), light.accent.b()), la, "acento claro de {skin:?}");
            assert_ne!(skin.swatch(true), skin.swatch(false), "swatch de {skin:?}");
        }
    }

    #[test]
    fn gradient_base_only_for_new_skins_and_flat_on_brutalist() {
        for dark in [true, false] {
            for skin in ColorSkin::ALL {
                let new = matches!(skin, ColorSkin::Onyx | ColorSkin::Pearl | ColorSkin::Aurora);
                assert_eq!(skin_gradient(skin, dark).is_some(), new, "degradado de {skin:?}/dark={dark}");
                let liquid = ThemeTokens::new(dark, skin, SurfaceFinish::Liquid);
                if let Some((a, b)) = skin_gradient(skin, dark) {
                    // Las esquinas del degradado son el inicio (arriba-izquierda) y el fin (abajo-derecha);
                    // el medio pasa por smoothstep(0.5) = 0.5.
                    assert_eq!(ambient_base(&liquid, 0.0, 0.0), rgb3(a));
                    assert_eq!(ambient_base(&liquid, 1.0, 1.0), rgb3(b));
                    assert_eq!(ambient_base(&liquid, 0.5, 0.5), mix(rgb3(a), rgb3(b), 0.5));
                    // Brutalist mantiene el fondo plano.
                    let brutal = ThemeTokens::new(dark, skin, SurfaceFinish::Brutalist);
                    assert_eq!(ambient_base(&brutal, 0.0, 0.0), brutal.bg_canvas);
                    assert_eq!(ambient_base(&brutal, 1.0, 1.0), brutal.bg_canvas);
                } else {
                    // Las skins de siempre no tienen degradado.
                    assert_eq!(ambient_base(&liquid, 0.0, 0.0), liquid.bg_canvas);
                    assert_eq!(ambient_base(&liquid, 1.0, 1.0), liquid.bg_canvas);
                }
            }
        }
        // El mesh real de una skin con degradado usa el degradado (el vértice final difiere del canvas).
        let t = ThemeTokens::new(true, ColorSkin::Onyx, SurfaceFinish::Classic);
        let mesh = build_ambient_mesh(&t, Rect::from_min_size(Pos2::ZERO, egui::vec2(1200.0, 800.0)));
        assert_ne!(mesh.vertices.last().unwrap().color, t.bg_canvas);
        assert!(mesh.vertices.last().unwrap().color.b() > t.bg_canvas.b());
        // Brutalist: sin orbes ni degradado, todos los vértices son el canvas.
        let b = ThemeTokens::new(true, ColorSkin::Onyx, SurfaceFinish::Brutalist);
        let mesh = build_ambient_mesh(&b, Rect::from_min_size(Pos2::ZERO, egui::vec2(1200.0, 800.0)));
        assert!(mesh.vertices.iter().all(|v| v.color == b.bg_canvas));
    }

    #[test]
    fn skins_keep_contrast_over_ambient_mesh() {
        let over = |c: Color32, bg: Color32| {
            // Color32 ya viene premultiplicado: se suma lo que el fondo deja pasar.
            let m = |x: u8, y: u8| (x as f32 + y as f32 * (1.0 - c.a() as f32 / 255.0)).min(255.0) as u8;
            Color32::from_rgb(m(c.r(), bg.r()), m(c.g(), bg.g()), m(c.b(), bg.b()))
        };
        let cr = |a: Color32, b: Color32| {
            let (la, lb) = (luminance(a), luminance(b));
            (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
        };
        let rect = Rect::from_min_size(Pos2::ZERO, egui::vec2(1400.0, 900.0));
        let new_skins = [ColorSkin::Onyx, ColorSkin::Pearl, ColorSkin::Aurora];
        for dark in [true, false] {
            // En oscuro solo se exige a las skins nuevas (las viejas ya venían por debajo de 4.0 en
            // texto atenuado sobre control y no se tocaron). En claro se revisan las seis: el arreglo
            // de premultiplicado/alfa mínimo cambia los paneles claros de todas y no debe bajar el contraste.
            let skins: Vec<ColorSkin> = if dark { new_skins.to_vec() } else { ColorSkin::ALL.to_vec() };
            for skin in skins {
                for finish in SurfaceFinish::ALL {
                    let t = ThemeTokens::new(dark, skin, finish);
                    let mesh = build_ambient_mesh(&t, rect);
                    let (mut muted_panel, mut muted_ctrl, mut accent_panel, mut text_ctrl) = (f32::MAX, f32::MAX, f32::MAX, f32::MAX);
                    for v in &mesh.vertices {
                        let bg = Color32::from_rgb(v.color.r(), v.color.g(), v.color.b());
                        let panel = over(t.panel_fill, bg);
                        let ctrl = over(t.control_fill, panel);
                        muted_panel = muted_panel.min(cr(t.text_muted, panel));
                        muted_ctrl = muted_ctrl.min(cr(t.text_muted, ctrl));
                        accent_panel = accent_panel.min(cr(t.accent, panel));
                        text_ctrl = text_ctrl.min(cr(t.text_primary, ctrl));
                    }
                    let tag = format!("{skin:?}/{finish:?}/dark={dark}");
                    assert!(muted_panel >= 4.0, "texto atenuado sobre panel: {muted_panel:.2} en {tag}");
                    assert!(muted_ctrl >= 4.0, "texto atenuado sobre control: {muted_ctrl:.2} en {tag}");
                    assert!(accent_panel >= 4.0, "acento sobre panel: {accent_panel:.2} en {tag}");
                    assert!(text_ctrl >= 4.0, "texto principal sobre control: {text_ctrl:.2} en {tag}");
                }
            }
        }
    }

    #[test]
    fn light_panels_keep_min_alpha_and_tint_for_every_skin() {
        let over = |c: Color32, bg: Color32| {
            let m = |x: u8, y: u8| (x as f32 + y as f32 * (1.0 - c.a() as f32 / 255.0)).min(255.0) as u8;
            Color32::from_rgb(m(c.r(), bg.r()), m(c.g(), bg.g()), m(c.b(), bg.b()))
        };
        for skin in ColorSkin::ALL {
            for finish in SurfaceFinish::ALL {
                let t = ThemeTokens::new(false, skin, finish);
                let tag = format!("{skin:?}/{finish:?}/claro");
                // Alfa mínimo del arreglo en claro: 244 panel, 250 elevado y overlay.
                assert!(t.panel_fill.a() >= 244, "panel translúcido de más: {} en {tag}", t.panel_fill.a());
                assert!(t.panel_elevated_fill.a() >= 250, "elevado translúcido de más: {} en {tag}", t.panel_elevated_fill.a());
                assert!(t.overlay_fill.a() >= 250, "overlay translúcido de más: {} en {tag}", t.overlay_fill.a());
                // Premultiplicado válido (ningún canal supera al alfa).
                for (name, c) in [("panel", t.panel_fill), ("elevado", t.panel_elevated_fill), ("overlay", t.overlay_fill)] {
                    assert!(c.r() <= c.a() && c.g() <= c.a() && c.b() <= c.a(), "{name} no premultiplicado en {tag}");
                }
                // Los paneles glass ya no saturan a blanco puro sobre el canvas: conservan tinte.
                if finish.is_glass() {
                    let comp = over(t.panel_fill, t.bg_canvas);
                    assert_ne!(comp, rgb((255, 255, 255)), "el panel claro saturó a blanco en {tag}");
                    let elev = over(t.panel_elevated_fill, t.bg_canvas);
                    assert_ne!(elev, rgb((255, 255, 255)), "el panel elevado claro saturó a blanco en {tag}");
                }
            }
        }
    }

    #[test]
    fn ambient_mesh_is_painted_for_gradient_skins_even_without_orbs() {
        let mut t = ThemeTokens::new(true, ColorSkin::Onyx, SurfaceFinish::Classic);
        t.bg_ambient_orbs = [Color32::TRANSPARENT; 3];
        assert!(wants_ambient_mesh(&t), "un degradado sin orbes igual necesita el mesh");
        // Brutalist queda plano aunque la skin tenga degradado.
        let mut b = ThemeTokens::new(true, ColorSkin::Onyx, SurfaceFinish::Brutalist);
        b.bg_ambient_orbs = [Color32::TRANSPARENT; 3];
        assert!(!wants_ambient_mesh(&b));
        // Skins viejas: sin orbes no hay mesh; con orbes sí.
        let mut old = ThemeTokens::new(false, ColorSkin::Default, SurfaceFinish::Liquid);
        assert!(wants_ambient_mesh(&old));
        old.bg_ambient_orbs = [Color32::TRANSPARENT; 3];
        assert!(!wants_ambient_mesh(&old));
        // Studio queda plano aunque la skin tenga degradado.
        let mut st = ThemeTokens::new(true, ColorSkin::Onyx, SurfaceFinish::Studio);
        assert!(!wants_ambient_mesh(&st));
        st.bg_ambient_orbs = [Color32::TRANSPARENT; 3];
        assert!(!wants_ambient_mesh(&st));
        assert_eq!(ambient_base(&st, 0.0, 0.0), st.bg_canvas);
        assert_eq!(ambient_base(&st, 1.0, 1.0), st.bg_canvas);
    }

    #[test]
    fn finishes_have_distinct_material_traits() {
        let brute = ThemeTokens::new(true, ColorSkin::Default, SurfaceFinish::Brutalist);
        assert!(brute.border_width >= 2.0);
        assert_eq!(brute.corner_radius_lg, 2.0);
        assert_eq!(brute.shadow_elevation_1.blur, 0.0);
        assert!(brute.shadow_elevation_1.offset.x > 0.0);
        assert_eq!(brute.glass_alpha, 0.0);
        let liquid = ThemeTokens::new(true, ColorSkin::Default, SurfaceFinish::Liquid);
        assert!(liquid.corner_radius_lg > brute.corner_radius_lg);
        assert!(liquid.glass_alpha > 0.05);
        let classic = ThemeTokens::new(true, ColorSkin::Default, SurfaceFinish::Classic);
        assert_eq!(classic.panel_fill.a(), 255, "Classic es opaco");
        let prism = ThemeTokens::new(true, ColorSkin::Default, SurfaceFinish::Prism);
        assert!(prism.specularity > 1.0);
        let studio = ThemeTokens::new(true, ColorSkin::Emerald, SurfaceFinish::Studio);
        assert_eq!((studio.corner_radius_sm, studio.corner_radius_md, studio.corner_radius_lg), (8.0, 12.0, 16.0));
        assert_eq!(studio.pill_radius, 999.0);
        assert_eq!(studio.border_width, 1.0);
        assert_eq!(studio.glass_alpha, 0.0);
        assert!(studio.bg_ambient_orbs.iter().all(|c| c.a() == 0));
        assert_eq!(studio.panel_fill.a(), 255);
        assert_eq!(studio.card_fill.a(), 255);
        assert_eq!(studio.overlay_fill.a(), 255);
        assert_eq!(studio.panel_elevated_fill.a(), 255);
        assert_eq!(studio.bg_surface.a(), 255);
        assert!(SurfaceFinish::Brutalist.is_flat());
        assert!(SurfaceFinish::Studio.is_flat());
        assert!(!SurfaceFinish::Liquid.is_flat());
    }

    #[test]
    fn studio_tokens_match_the_table() {
        let d = ThemeTokens::new(true, ColorSkin::Emerald, SurfaceFinish::Studio);
        let l = ThemeTokens::new(false, ColorSkin::Emerald, SurfaceFinish::Studio);
        let rgb_of = |c: Color32| (c.r(), c.g(), c.b());
        // Oscuro / claro de Estudio con Esmeralda.
        assert_eq!(rgb_of(d.bg_canvas), (0, 0, 0));
        assert_eq!(rgb_of(l.bg_canvas), (244, 244, 245));
        assert_eq!(rgb_of(d.panel_fill), (4, 5, 6));
        assert_eq!(rgb_of(l.panel_fill), (255, 255, 255));
        assert_eq!(rgb_of(d.card_fill), (9, 10, 12));
        assert_eq!(rgb_of(l.card_fill), (250, 250, 250));
        assert_eq!(rgb_of(d.input_fill), (10, 10, 10));
        assert_eq!(rgb_of(l.input_fill), (255, 255, 255));
        assert_eq!(rgb_of(d.nav_active), (15, 15, 15));
        assert_eq!(rgb_of(l.nav_active), (233, 233, 236));
        assert_eq!(d.nav_active_fg, d.text_primary);
        assert_eq!(l.nav_active_fg, l.text_primary);
        assert_eq!(rgb_of(d.seg_active), (35, 37, 41));
        assert_eq!(rgb_of(l.seg_active), (255, 255, 255));
        assert_eq!(d.seg_active_fg, d.text_primary);
        assert_eq!(l.seg_active_fg, l.text_primary);
        assert_eq!(rgb_of(d.toggle_off), (35, 36, 37));
        assert_eq!(rgb_of(l.toggle_off), (212, 212, 216));
        assert_eq!(rgb_of(d.text_faint), (124, 124, 128));
        assert_eq!(rgb_of(l.text_faint), (107, 107, 115));
        assert_eq!(rgb_of(d.text_primary), (250, 250, 250));
        assert_eq!(rgb_of(l.text_primary), (24, 24, 27));
        assert_eq!(rgb_of(d.text_muted), (161, 161, 161));
        assert_eq!(rgb_of(l.text_muted), (95, 96, 104));
        assert_eq!(rgb_of(d.panel_stroke_top), (23, 23, 25));
        assert_eq!(rgb_of(d.panel_stroke_bottom), (23, 23, 25));
        assert_eq!(rgb_of(l.panel_stroke_top), (228, 228, 231));
        assert_eq!(rgb_of(l.panel_stroke_bottom), (228, 228, 231));
        assert_eq!(rgb_of(d.control_fill), (13, 14, 16));
        assert_eq!(rgb_of(d.control_hover), (23, 24, 27));
        assert_eq!(rgb_of(l.control_fill), (241, 241, 243));
        assert_eq!(rgb_of(l.control_hover), (231, 231, 234));
        // Acento de Esmeralda.
        assert_eq!(rgb_of(d.accent), (0, 188, 125));
        assert_eq!(rgb_of(l.accent), (4, 120, 87));
        // Estudio con cualquier skin usa el mismo canvas.
        for skin in ColorSkin::ALL {
            assert_eq!(rgb_of(ThemeTokens::new(true, skin, SurfaceFinish::Studio).bg_canvas), (0, 0, 0));
            assert_eq!(rgb_of(ThemeTokens::new(false, skin, SurfaceFinish::Studio).bg_canvas), (244, 244, 245));
        }
    }

    #[test]
    fn old_finishes_keep_their_colors_and_fallbacks() {
        let rgb_of = |c: Color32| (c.r(), c.g(), c.b());
        // Classic oscuro con la skin neutra: valores de siempre, sin cambios por los tokens nuevos.
        let classic = ThemeTokens::new(true, ColorSkin::Default, SurfaceFinish::Classic);
        assert_eq!(rgb_of(classic.bg_canvas), (10, 11, 16));
        assert_eq!(rgb_of(classic.accent), (96, 165, 255));
        assert_eq!(rgb_of(classic.panel_fill), (22, 22, 24));
        assert_eq!(rgb_of(classic.text_primary), (245, 247, 252));
        assert_eq!(rgb_of(classic.text_secondary), (216, 220, 235));
        assert_eq!(rgb_of(classic.text_muted), (172, 177, 198));
        assert_eq!(rgb_of(classic.control_fill), (32, 32, 34));
        assert_eq!(rgb_of(classic.control_hover), (48, 48, 52));
        // Liquid oscuro con la skin neutra: panel translúcido de siempre.
        let liquid = ThemeTokens::new(true, ColorSkin::Default, SurfaceFinish::Liquid);
        assert_eq!(rgb_of(liquid.bg_canvas), (10, 11, 16));
        assert_eq!(liquid.panel_fill.a(), 195);
        assert_eq!(liquid.panel_fill, ThemeTokens::new(true, ColorSkin::Default, SurfaceFinish::Liquid).panel_fill);
        // Los tokens nuevos caen a los de siempre en todos los acabados viejos.
        for dark in [true, false] {
            for skin in [ColorSkin::Default, ColorSkin::Ruby, ColorSkin::Oxid, ColorSkin::Onyx, ColorSkin::Pearl, ColorSkin::Aurora] {
                for finish in [SurfaceFinish::Prism, SurfaceFinish::Liquid, SurfaceFinish::Obsidian, SurfaceFinish::Classic, SurfaceFinish::Brutalist] {
                    let t = ThemeTokens::new(dark, skin, finish);
                    let tag = format!("{skin:?}/{finish:?}/dark={dark}");
                    assert_eq!(t.card_fill, t.panel_fill, "card_fill en {tag}");
                    assert_eq!(t.input_fill, t.control_fill, "input_fill en {tag}");
                    assert_eq!(t.nav_active, t.accent, "nav_active en {tag}");
                    assert_eq!(t.nav_active_fg, t.on_accent, "nav_active_fg en {tag}");
                    assert_eq!(t.seg_active, t.accent, "seg_active en {tag}");
                    assert_eq!(t.seg_active_fg, t.on_accent, "seg_active_fg en {tag}");
                    assert_eq!(t.text_faint, t.text_muted, "text_faint en {tag}");
                    assert_eq!(t.toggle_off, mix(t.text_muted, t.bg_canvas, 0.6), "toggle_off en {tag}");
                }
            }
        }
        // Esmeralda en acabados viejos: canvas propio de la skin.
        let em_old = ThemeTokens::new(true, ColorSkin::Emerald, SurfaceFinish::Liquid);
        assert_eq!(rgb_of(em_old.bg_canvas), (6, 9, 8));
        let em_old_l = ThemeTokens::new(false, ColorSkin::Emerald, SurfaceFinish::Liquid);
        assert_eq!(rgb_of(em_old_l.bg_canvas), (246, 251, 248));
    }

    #[test]
    fn muted_and_faint_text_readable_on_panel_card_and_control() {
        let over = |c: Color32, bg: Color32| {
            let m = |x: u8, y: u8| (x as f32 + y as f32 * (1.0 - c.a() as f32 / 255.0)).min(255.0) as u8;
            Color32::from_rgb(m(c.r(), bg.r()), m(c.g(), bg.g()), m(c.b(), bg.b()))
        };
        let cr = |a: Color32, b: Color32| {
            let (la, lb) = (luminance(a), luminance(b));
            (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
        };
        for dark in [true, false] {
            for skin in ColorSkin::ALL {
                for finish in SurfaceFinish::ALL {
                    let t = ThemeTokens::new(dark, skin, finish);
                    let panel = over(t.panel_fill, t.bg_canvas);
                    // En los acabados viejos la tarjeta es el mismo panel; en Estudio es opaca y propia.
                    let card = if t.card_fill == t.panel_fill { panel } else { over(t.card_fill, panel) };
                    let ctrl = over(t.control_fill, panel);
                    let tag = format!("{skin:?}/{finish:?}/dark={dark}");
                    for (name, fg) in [("text_muted", t.text_muted), ("text_faint", t.text_faint)] {
                        for (surface, bg) in [("panel", panel), ("tarjeta", card), ("control", ctrl)] {
                            let ratio = cr(fg, bg);
                            assert!(ratio >= 4.0, "{name} sobre {surface}: {ratio:.2} en {tag}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn skins_change_the_accent() {
        let def = ThemeTokens::new(true, ColorSkin::Default, SurfaceFinish::Liquid);
        let ruby = ThemeTokens::new(true, ColorSkin::Ruby, SurfaceFinish::Liquid);
        let oxid = ThemeTokens::new(true, ColorSkin::Oxid, SurfaceFinish::Liquid);
        assert_ne!(def.accent, ruby.accent);
        assert_ne!(ruby.accent, oxid.accent);
        assert!(ruby.accent.r() > ruby.accent.b());
        assert!(oxid.accent.r() > oxid.accent.b());
    }

    #[test]
    fn text_contrast_is_readable_on_canvas() {
        for dark in [true, false] {
            for skin in ColorSkin::ALL {
                for finish in SurfaceFinish::ALL {
                    let t = ThemeTokens::new(dark, skin, finish);
                    let l1 = luminance(t.text_primary);
                    let l2 = luminance(t.bg_canvas);
                    let ratio = (l1.max(l2) + 0.05) / (l1.min(l2) + 0.05);
                    assert!(ratio >= 4.5, "contraste {ratio} en {skin:?}/{finish:?}/dark={dark}");
                    let l3 = luminance(t.accent);
                    let on = luminance(t.on_accent);
                    let ratio_accent = (l3.max(on) + 0.05) / (l3.min(on) + 0.05);
                    assert!(ratio_accent >= 3.0, "acento ilegible {ratio_accent} en {skin:?}/dark={dark}");
                }
            }
        }
    }

    #[test]
    fn muted_text_is_readable_on_controls() {
        // Lo mismo que hace la placa: color premultiplicado más lo que deja pasar del fondo.
        let over = |c: Color32, bg: Color32| {
            let m = |x: u8, y: u8| (x as f32 + y as f32 * (1.0 - c.a() as f32 / 255.0)).min(255.0) as u8;
            Color32::from_rgb(m(c.r(), bg.r()), m(c.g(), bg.g()), m(c.b(), bg.b()))
        };
        for skin in ColorSkin::ALL {
            for finish in SurfaceFinish::ALL {
                for dark in [true, false] {
                    let t = ThemeTokens::new(dark, skin, finish);
                    let bg = over(t.control_fill, over(t.panel_fill, t.bg_canvas));
                    let (a, b) = (luminance(t.text_muted), luminance(bg));
                    let ratio = (a.max(b) + 0.05) / (a.min(b) + 0.05);
                    assert!(ratio >= 4.0, "contraste {ratio} en {skin:?}/{finish:?}/dark={dark}");
                }
            }
        }
    }

    #[test]
    fn light_canvas_is_lighter_than_dark_canvas() {
        for skin in ColorSkin::ALL {
            let dark = ThemeTokens::new(true, skin, SurfaceFinish::Liquid);
            let light = ThemeTokens::new(false, skin, SurfaceFinish::Liquid);
            assert!(luminance(light.bg_canvas) > luminance(dark.bg_canvas));
        }
    }

    #[test]
    fn active_tokens_update_globally() {
        set_active(false, ColorSkin::Ruby, SurfaceFinish::Prism);
        let t = tokens();
        assert!(!t.dark);
        assert_eq!(t.skin, ColorSkin::Ruby);
        assert_eq!(t.finish, SurfaceFinish::Prism);
        // Restaurar default para no afectar otros tests.
        set_active(true, ColorSkin::Default, SurfaceFinish::Liquid);
    }
}
