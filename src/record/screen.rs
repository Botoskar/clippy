//! Cómo ve el jugador cada monitor: la forma del panel y si Windows estira la imagen para llenarlo.
//! Con "resolución estirada" el juego pone el monitor a 1280x960 (4:3), pero en un panel 16:9 se ve
//! estirado: el clip tiene que salir con la forma del panel, no con la del modo de video.

use windows::core::PCWSTR;
use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::{BOOL, ERROR_SUCCESS, LPARAM, RECT};
use windows::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, EnumDisplaySettingsW, GetMonitorInfoW, DEVMODEW, ENUM_CURRENT_SETTINGS, ENUM_DISPLAY_SETTINGS_MODE,
    ENUM_REGISTRY_SETTINGS, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW,
};

pub struct Screen {
    /// "\\.\DISPLAY1", el mismo nombre que da DXGI.
    pub name: String,
    /// Resolución nativa del panel, ya girada como el escritorio.
    pub panel: (u32, u32),
    /// Nombre del monitor que informa él mismo ("DELL S2721DGF"); vacío si no lo dice.
    // Se muestra en la Fase 3 (`settings/`), en la lista de monitores.
    #[allow(dead_code)]
    pub model: String,
    /// La GPU encaja con bandas negras una imagen de otra forma en vez de estirarla.
    pub keeps_shape: bool,
}

/// Los monitores encendidos. Vacío si Windows no lo informa (se graba como antes, con la forma del modo de video).
pub fn all() -> Vec<Screen> {
    paths()
        .into_iter()
        .filter_map(|(name, p)| {
            let t = &p.targetInfo;
            let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
            target.header = header(DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, size_of_val(&target), t.adapterId, t.id);
            let model = if unsafe { DisplayConfigGetDeviceInfo(&mut target.header) } == 0 {
                wide(&target.monitorFriendlyDeviceName)
            } else {
                String::new()
            };
            let mut pref = DISPLAYCONFIG_TARGET_PREFERRED_MODE::default();
            pref.header = header(DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_PREFERRED_MODE, size_of_val(&pref), t.adapterId, t.id);
            if unsafe { DisplayConfigGetDeviceInfo(&mut pref.header) } != 0 || pref.width == 0 || pref.height == 0 {
                return None;
            }
            let turned = matches!(t.rotation, DISPLAYCONFIG_ROTATION_ROTATE90 | DISPLAYCONFIG_ROTATION_ROTATE270);
            Some(Screen {
                name,
                panel: if turned { (pref.height, pref.width) } else { (pref.width, pref.height) },
                // Sin escalado de la GPU (IDENTITY) escala el monitor, que casi siempre estira.
                keeps_shape: matches!(t.scaling, DISPLAYCONFIG_SCALING_ASPECTRATIOCENTEREDMAX | DISPLAYCONFIG_SCALING_CENTERED),
                model,
            })
        })
        .collect()
}

/// Si Windows muestra el monitor `name` en HDR, a qué altura pone lo SDR ("Brillo del contenido SDR"), en unidades de
/// scRGB (1.0 = 80 nits). None si no está en HDR o no se puede leer.
pub fn hdr_white(name: &str) -> Option<f32> {
    let (_, p) = paths().into_iter().find(|(n, _)| n == name)?;
    let t = &p.targetInfo;
    let mut color = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO::default();
    color.header = header(DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO, size_of_val(&color), t.adapterId, t.id);
    let mut white = DISPLAYCONFIG_SDR_WHITE_LEVEL::default();
    white.header = header(DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL, size_of_val(&white), t.adapterId, t.id);
    unsafe {
        if DisplayConfigGetDeviceInfo(&mut color.header) != 0 || DisplayConfigGetDeviceInfo(&mut white.header) != 0 {
            return None;
        }
        // Encendido (bit 1) y no forzado a color amplio sin HDR (bit 2, algunas notebooks).
        let bits = color.Anonymous.value;
        (bits & 0b110 == 0b010 && white.SDRWhiteLevel > 0).then_some(white.SDRWhiteLevel as f32 / 1000.0)
    }
}

/// Los caminos activos (fuente -> monitor), con el nombre de la fuente ("\\.\DISPLAY1", el mismo que da DXGI).
fn paths() -> Vec<(String, DISPLAYCONFIG_PATH_INFO)> {
    unsafe {
        let (mut np, mut nm) = (0u32, 0u32);
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm) != ERROR_SUCCESS {
            return Vec::new();
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
        if QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut np, paths.as_mut_ptr(), &mut nm, modes.as_mut_ptr(), None) != ERROR_SUCCESS {
            return Vec::new();
        }
        paths.truncate(np as usize);
        paths
            .into_iter()
            .filter_map(|p| {
                let s = &p.sourceInfo;
                let mut name = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
                name.header = header(DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, size_of_val(&name), s.adapterId, s.id);
                (DisplayConfigGetDeviceInfo(&mut name.header) == 0).then(|| (wide(&name.viewGdiDeviceName), p))
            })
            .collect()
    }
}

/// Si el monitor `name` está girado 90° o 270°: la captura de Windows manda la imagen girada, así que ahí
/// se usa la duplicación de DXGI, que la endereza. Si no se puede leer, se asume que no.
pub fn rotated(name: &str) -> bool {
    paths().into_iter().find(|(n, _)| n == name).is_some_and(|(_, p)| {
        matches!(p.targetInfo.rotation, DISPLAYCONFIG_ROTATION_ROTATE90 | DISPLAYCONFIG_ROTATION_ROTATE270)
    })
}

/// Resolución y Hz del modo `init` (guardado del escritorio o el actual) del monitor `name`.
fn mode(name: &str, init: ENUM_DISPLAY_SETTINGS_MODE) -> Option<(u32, u32, u32)> {
    let wname: Vec<u16> = name.encode_utf16().chain([0]).collect();
    let mut dm = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
    unsafe { EnumDisplaySettingsW(PCWSTR(wname.as_ptr()), init, &mut dm) }
        .as_bool()
        .then_some((dm.dmPelsWidth, dm.dmPelsHeight, dm.dmDisplayFrequency))
        .filter(|&(w, h, _)| w > 0 && h > 0)
}

/// Resolución del escritorio que eligió el usuario en Windows (la guardada, no la que puso un juego
/// en pantalla completa). None si no se puede leer.
pub fn desktop(name: &str) -> Option<(u32, u32)> {
    mode(name, ENUM_REGISTRY_SETTINGS).map(|(w, h, _)| (w, h))
}

/// Resolución y Hz del escritorio guardado (lo que eligió el usuario en Windows).
pub fn desktop_mode(name: &str) -> Option<(u32, u32, u32)> {
    mode(name, ENUM_REGISTRY_SETTINGS)
}

/// Resolución y Hz del modo de video que tiene puesto el monitor ahora (un juego en pantalla completa
/// exclusiva lo cambia sin tocar el escritorio guardado).
pub fn current_mode(name: &str) -> Option<(u32, u32, u32)> {
    mode(name, ENUM_CURRENT_SETTINGS)
}

fn header(kind: DISPLAYCONFIG_DEVICE_INFO_TYPE, size: usize, adapter: windows::Win32::Foundation::LUID, id: u32) -> DISPLAYCONFIG_DEVICE_INFO_HEADER {
    DISPLAYCONFIG_DEVICE_INFO_HEADER { r#type: kind, size: size as u32, adapterId: adapter, id }
}

pub fn wide(s: &[u16]) -> String {
    let n = s.iter().position(|&c| c == 0).unwrap_or(s.len());
    String::from_utf16_lossy(&s[..n])
}

/// Un monitor del escritorio, para elegir cuál grabar.
// Se consume en la Fase 3 (`settings/`).
#[allow(dead_code)]
pub struct Monitor {
    /// "\\.\DISPLAY1": lo que se guarda en config.json.
    pub name: String,
    /// "Monitor 1 · DELL S2721DGF · 2560×1440 (principal)", para mostrar.
    pub label: String,
}

/// Los monitores del escritorio, del 1 en adelante (el número de "Pantalla" en la Configuración de Windows).
// Se consume en la Fase 3 (`settings/`).
#[allow(dead_code)]
pub fn monitors() -> Vec<Monitor> {
    let screens = all();
    let mut v: Vec<(u32, Monitor)> = desktop_monitors()
        .into_iter()
        .map(|(_, mi)| {
            let name = wide(&mi.szDevice);
            let r = mi.monitorInfo.rcMonitor;
            let (w, h) = desktop(&name).unwrap_or(((r.right - r.left) as u32, (r.bottom - r.top) as u32));
            let number = display_number(&name);
            let mut label = format!("Monitor {number}");
            if let Some(m) = screens.iter().find(|s| s.name == name).map(|s| &s.model).filter(|m| !m.is_empty()) {
                label += &format!(" · {m}");
            }
            label += &format!(" · {w}×{h}");
            if mi.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0 {
                label += " (principal)";
            }
            (number, Monitor { name, label })
        })
        .collect();
    v.sort_by_key(|(n, _)| *n);
    v.into_iter().map(|(_, m)| m).collect()
}

/// El monitor que se llama así ahora mismo (None si no está conectado o `name` está vacío). Liviano: lo
/// consulta la grabadora cada vez que revisa qué monitor grabar.
pub fn find(name: &str) -> Option<HMONITOR> {
    if name.is_empty() {
        return None;
    }
    desktop_monitors().into_iter().find(|(_, mi)| wide(&mi.szDevice) == name).map(|(h, _)| h)
}

/// "\.\DISPLAY2" → 2.
#[allow(dead_code)]
fn display_number(name: &str) -> u32 {
    name.trim_start_matches(|c: char| !c.is_ascii_digit()).parse().unwrap_or(u32::MAX)
}

fn desktop_monitors() -> Vec<(HMONITOR, MONITORINFOEXW)> {
    unsafe extern "system" fn add(m: HMONITOR, _: HDC, _: *mut RECT, lp: LPARAM) -> BOOL {
        (*(lp.0 as *mut Vec<HMONITOR>)).push(m);
        true.into()
    }
    let mut handles: Vec<HMONITOR> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(HDC::default(), None, Some(add), LPARAM(&mut handles as *mut _ as isize));
    }
    handles
        .into_iter()
        .filter_map(|h| {
            let mut mi = MONITORINFOEXW::default();
            mi.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
            unsafe { GetMonitorInfoW(h, &mut mi as *mut _ as *mut MONITORINFO) }.as_bool().then_some((h, mi))
        })
        .collect()
}
