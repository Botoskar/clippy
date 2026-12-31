//! Modos de prueba sin ventana (solo con `--features devtools`; no van en el exe publicado).
//!
//! - `--test <segundos> <carpeta> [game|desktop|mic|juegos|cursor|resolución]`: graba, guarda un clip y sale. Con
//!   `CLIPPY_TEST_ALIGN16=1`, el encoder falla con tamaños que no son múltiplo de 16 (`--test 8 <carpeta> 766`).
//!   Con `CLIPPY_TEST_LOST=<segundos>`, a esos segundos se pierde la placa una vez, como en un reinicio del driver.
//!   Con `CLIPPY_TEST_STALL=<segundos>`, pasado ese tiempo la captura se traba (la duplicación se pierde apenas se abre).
//! - `--test-mic`: cuánto audio entrega cada micrófono en 3 s.
//! - `--test-download`: descarga la versión publicada como el botón "Actualizar".
//! - `--test-soak <minutos> <carpeta> [escenario] [segundos entre clips]`: graba un rato largo midiéndose a sí mismo y
//!   escribe un informe de rendimiento y fugas (ver `perf`).
//! - `--test-restart [vueltas] <carpeta>`: arranca y cierra la grabadora varias veces en el mismo proceso y cuenta los
//!   hilos y handles que quedan después de cada vuelta (ver `perf::restart`).
//! - `--test-export`, `--test-frame`, `--test-strip`, `--test-covers`, `--test-session`, `--test-layout`, `--test-canvas`, `--test-ui`, `--test-copy`, `--test-drop`: ver `editor::devtools`.
//! - `--test-fullscreen <ancho>x<alto> <segundos> [alttab] [carga[=<pasadas>]]`: un juego de mentira en pantalla
//!   completa exclusiva (D3D11, cambia el modo de video como una resolución estirada) que cambia de color en cada
//!   cuadro; con `alttab`, cada 6 s sale 2 s y vuelve; con `carga`, lleva la placa al 100 % como un juego sin límite de
//!   FPS (más pasadas, más carga y menos FPS; 8 si no se dice: en una RTX 2060 a 1440x1080, unos 130 FPS). Para que
//!   cuente como juego, corré una copia del exe con otro nombre ("clippy" no es juego).
//! - `--test-hotkeys`: los atajos globales, con y sin un juego que toma el teclado; ver `app::devtools`.
//! - `--editor`, `--settings` o la bandeja con `CLIPPY_INSTANCE=<nombre>`: no chocan con los de otra instancia; ver
//!   `app::mode`.
//! - `--test` o `--editor` con `CLIPPY_TEST_CRASH`: el proceso se cierra por un error; ver `crash_at`.

use std::sync::Arc;
use std::time::Duration;

use crate::record::{audio, clock};

/// Devuelve el código de salida si `args` pide un modo de prueba.
pub fn run(args: &[String]) -> Option<i32> {
    let at = |flag: &str| args.iter().position(|a| a == flag);
    if at("--test-download").is_some() {
        return Some(test_download());
    }
    if let Some(i) = at("--test-fullscreen") {
        return Some(test_fullscreen(&args[i + 1..]));
    }
    if let Some(i) = at(crate::app::devtools::TEST_HOTKEYS) {
        return Some(crate::app::devtools::test_hotkeys(&args[i + 1..]));
    }
    if let Some(i) = at("--test-soak") {
        return Some(crate::perf::soak(&args[i + 1..]));
    }
    if let Some(i) = at("--test-restart") {
        return Some(crate::perf::restart(&args[i + 1..]));
    }
    if at("--test-mic").is_some() {
        return Some(test_mic());
    }
    if let Some(i) = args.iter().position(|a| a == "--test-export" || a == "--test-frame" || a == "--test-strip" || a == "--test-covers" || a == "--test-session" || a == "--test-layout" || a == "--test-canvas" || a == "--test-ui" || a == "--test-copy" || a == "--test-drop" || a == "--test-seek" || a == "--test-editor-bench") {
        return Some(crate::editor::devtools::test_cli(&args[i..]));
    }
    at("--test").map(|i| test_mode(&args[i + 1..]))
}

/// Prueba (CLIPPY_TEST_CRASH=<lugar>[:memoria]): el proceso se cierra en ese lugar por un pánico o, con `:memoria`,
/// por pedir más memoria de la que hay, para ver qué queda en clippy.log. Lugares: `grabadora` (el hilo que graba),
/// `audio` (un hilo de captura de audio) y `editor` (al abrirse). El pánico se anota con el archivo y la línea de quien
/// llama.
#[track_caller]
pub fn crash_at(place: &str) {
    let Ok(v) = std::env::var("CLIPPY_TEST_CRASH") else { return };
    let (at, how) = v.split_once(':').unwrap_or((&v, ""));
    if at != place {
        return;
    }
    if how == "memoria" {
        // 64 TiB: Windows no los da y Rust corta ahí mismo.
        std::hint::black_box(Vec::<u8>::with_capacity(1 << 46));
    }
    panic!("prueba CLIPPY_TEST_CRASH en {place}");
}

fn test_download() -> i32 {
    // Prueba: descargar la versión publicada como lo hace el botón "Actualizar".
    let url = crate::app::update::load().url.unwrap_or_default();
    match crate::app::update::download(&url) {
        Ok(p) => println!("OK {} ({} bytes)", p.display(), std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0)),
        Err(e) => println!("ERROR {e}"),
    }
    0
}

fn test_mic() -> i32 {
    // Prueba: cuánto audio entrega cada micrófono en 3 s.
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
    }
    let mut devs = vec![(String::new(), "Predeterminado".to_string())];
    devs.extend(audio::capture_devices());
    for (id, name) in devs {
        match audio::Audio::open(audio::Source::Mic(id)) {
            Ok(mut a) => {
                let mut buf = audio::AudioBuf::default();
                let t0 = clock::now_100ns();
                for _ in 0..60 {
                    std::thread::sleep(Duration::from_millis(50));
                    let _ = a.poll(&mut buf, t0);
                }
                let (frames, peak) = buf.stats();
                println!("{name}: {} muestras, pico {}", frames, peak as i16 as i32);
            }
            Err(e) => println!("{name}: error {e}"),
        }
    }
    0
}

/// `clippy --test <segundos_a_esperar> <carpeta> [game|desktop|mic|juegos|cursor|720|1080|1440]`: graba, guarda un clip y sale (para pruebas).
/// Cambia el modo de video del monitor principal solo mientras dura la prueba (None = el de siempre).
fn set_mode(size: Option<(u32, u32)>) -> windows::Win32::Graphics::Gdi::DISP_CHANGE {
    use windows::Win32::Graphics::Gdi::*;
    let dm = size.map(|(w, h)| DEVMODEW {
        dmSize: size_of::<DEVMODEW>() as u16,
        dmFields: DM_PELSWIDTH | DM_PELSHEIGHT,
        dmPelsWidth: w,
        dmPelsHeight: h,
        ..Default::default()
    });
    unsafe { ChangeDisplaySettingsW(dm.as_ref().map(|d| d as *const _), CDS_FULLSCREEN) }
}

/// La configuración de una prueba de grabación: la de `config.json`, guardando en `dir`, sin el sonido de guardado
/// y con lo que cambie `scenario` (game|desktop|mic|juegos|cursor|hevc|av1 o una resolución).
pub fn test_config(dir: std::path::PathBuf, scenario: Option<&str>) -> crate::config::Config {
    let mut cfg = crate::config::load();
    cfg.output_dir = dir;
    cfg.sound_on_save = false;
    match scenario {
        Some("game") => (cfg.game_audio, cfg.desktop_audio) = (true, false),
        Some("desktop") => (cfg.game_audio, cfg.desktop_audio) = (false, true),
        Some("mic") => (cfg.game_audio, cfg.desktop_audio, cfg.mic_audio) = (false, false, true),
        Some("juegos") => cfg.capture_mode = crate::config::CaptureMode::GamesOnly,
        Some("cursor") => cfg.cursor = true,
        Some("hevc") => cfg.codec = crate::config::Codec::Hevc,
        Some("h264") => cfg.codec = crate::config::Codec::H264,
        Some("av1") => cfg.codec = crate::config::Codec::Av1,
        // Un número: la resolución del clip (lado corto en px).
        Some(r) if r.parse::<u32>().is_ok() => cfg.resolution = r.parse().unwrap(),
        _ => {}
    }
    cfg
}

fn test_mode(args: &[String]) -> i32 {
    // Como la bandeja: la captura en 16 bits de un monitor en HDR lo pide.
    unsafe {
        let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let wait: u64 = args.first().and_then(|s| s.parse().ok()).unwrap_or(8);
    let dir = args.get(1).map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let cfg = test_config(dir, args.get(2).map(|s| s.as_str()));
    let (tx, rx) = std::sync::mpsc::channel();
    let notify: crate::record::recorder::Notify = Arc::new(move |e| {
        let _ = tx.send(e);
    });
    let rec = crate::record::recorder::Recorder::start(cfg, notify);
    // Con CLIPPY_TEST_MODE="1280x960", a los 2 s el monitor principal pasa a ese modo como lo haría un juego en
    // pantalla completa (resolución estirada); Windows lo devuelve al guardar el clip o al salir.
    let mode = std::env::var("CLIPPY_TEST_MODE").ok().and_then(|m| m.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?))));
    if let Some(m) = mode {
        std::thread::sleep(Duration::from_secs(2));
        println!("modo {}x{}: {:?}", m.0, m.1, set_mode(Some(m)));
    }
    std::thread::sleep(Duration::from_secs(wait));
    rec.save();
    if mode.is_some() {
        set_mode(None);
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while std::time::Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(crate::record::recorder::Event::Started(d)) => println!("encoder: {d:?}"),
            Ok(crate::record::recorder::Event::Game(g)) => println!("juego: {}", g.as_deref().unwrap_or("ninguno")),
            // En las pruebas no importa: si el juego quedó tapado para la captura, el clip sale vacío y avisa.
            Ok(crate::record::recorder::Event::GameHidden(_)) => {}
            Ok(crate::record::recorder::Event::Saved(p)) | Ok(crate::record::recorder::Event::Extended { path: p, .. }) => {
                println!("OK {}", p.display());
                return 0;
            }
            Ok(crate::record::recorder::Event::SaveFailed(e)) | Ok(crate::record::recorder::Event::Error(e)) => {
                println!("ERROR {e}");
                return 1;
            }
            Err(_) => {}
        }
    }
    println!("ERROR timeout");
    2
}

/// La carga del juego de mentira: un triángulo que tapa la pantalla con un shader que hace cuentas por cada píxel.
const LOAD: &str = r"
float4 vs(uint id : SV_VertexID) : SV_Position {
    float2 uv = float2((id << 1) & 2, id & 2);
    return float4(uv * float2(2, -2) + float2(-1, 1), 0, 1);
}
float4 ps(float4 p : SV_Position) : SV_Target {
    float2 v = p.xy * 0.001;
    [loop] for (int i = 0; i < 256; i++) v = float2(sin(v.x + v.y), cos(v.y - v.x));
    return float4(v, 0, 1);
}
";

fn test_fullscreen(args: &[String]) -> i32 {
    use windows::core::w;
    use windows::Win32::Foundation::{HMODULE, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
    use windows::Win32::Graphics::Direct3D11::*;
    use windows::Win32::Graphics::Dxgi::Common::*;
    use windows::Win32::Graphics::Dxgi::*;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::*;

    extern "system" fn proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        unsafe { DefWindowProcW(h, m, wp, lp) }
    }
    let size = args.first().and_then(|s| s.split_once('x')).and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)));
    let (w, h): (u32, u32) = size.unwrap_or((1920, 1080));
    let secs: u64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(10);
    unsafe {
        let inst = GetModuleHandleW(None).unwrap();
        let class = w!("ClippyPruebaPantallaCompleta");
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst.into(), lpszClassName: class, ..Default::default() });
        let hwnd = CreateWindowExW(WINDOW_EX_STYLE(0), class, class, WS_POPUP | WS_VISIBLE, 0, 0, w as i32, h as i32, None, None, inst, None).unwrap();
        let _ = SetForegroundWindow(hwnd);
        let mode = DXGI_MODE_DESC {
            Width: w,
            Height: h,
            RefreshRate: DXGI_RATIONAL { Numerator: 60, Denominator: 1 },
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            ..Default::default()
        };
        let desc = DXGI_SWAP_CHAIN_DESC {
            BufferDesc: mode,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            OutputWindow: hwnd,
            Windowed: true.into(),
            SwapEffect: DXGI_SWAP_EFFECT_DISCARD,
            Flags: DXGI_SWAP_CHAIN_FLAG_ALLOW_MODE_SWITCH.0 as u32,
        };
        let (mut sc, mut dev, mut ctx) = (None, None, None);
        D3D11CreateDeviceAndSwapChain(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_FLAG(0),
            None,
            D3D11_SDK_VERSION,
            Some(&desc),
            Some(&mut sc),
            Some(&mut dev),
            None,
            Some(&mut ctx),
        )
        .unwrap();
        let (sc, dev, ctx): (IDXGISwapChain, ID3D11Device, ID3D11DeviceContext) = (sc.unwrap(), dev.unwrap(), ctx.unwrap());
        println!("pantalla completa: {:?}", sc.SetFullscreenState(true, None));
        println!("modo {w}x{h}: {:?}", sc.ResizeTarget(&mode));
        // Con "alttab", cada 6 s sale 2 s de la pantalla completa (minimizado), como un Alt+Tab, y vuelve.
        let alttab = args.iter().skip(2).any(|a| a == "alttab");
        // Con "carga", cada cuadro dibuja la carga tantas veces en una textura aparte (la pantalla sigue de un solo
        // color) y se muestra sin esperar al monitor.
        let passes = args.iter().skip(2).find_map(|a| a.strip_prefix("carga")).map(|n| n.trim_start_matches('=').parse().unwrap_or(8));
        let load = passes.map(|n: u32| {
            let (mut vs, mut ps, mut tex, mut rtv) = (None, None, None, None);
            let code = crate::record::compile_shaders(LOAD).unwrap();
            dev.CreateVertexShader(&code.vs, None, Some(&mut vs)).unwrap();
            dev.CreatePixelShader(&code.ps, None, Some(&mut ps)).unwrap();
            let td = D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                ..Default::default()
            };
            dev.CreateTexture2D(&td, None, Some(&mut tex)).unwrap();
            dev.CreateRenderTargetView(&tex.unwrap(), None, Some(&mut rtv)).unwrap();
            println!("carga: {n} pasadas por cuadro");
            (n, vs.unwrap(), ps.unwrap(), rtv)
        });
        let mut out = false;
        let start = std::time::Instant::now();
        let mut frame = 0u64;
        while start.elapsed() < Duration::from_secs(secs) {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let secs_in = start.elapsed().as_secs_f32();
            let want_out = alttab && secs_in > 3.0 && secs_in % 6.0 >= 4.0;
            if want_out != out {
                out = want_out;
                if out {
                    let _ = sc.SetFullscreenState(false, None);
                    let _ = ShowWindow(hwnd, SW_MINIMIZE);
                } else {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                    let _ = SetForegroundWindow(hwnd);
                    let _ = sc.SetFullscreenState(true, None);
                    let _ = sc.ResizeTarget(&mode);
                }
                println!("{:.1} s: {}", secs_in, if out { "Alt+Tab afuera" } else { "vuelve al juego" });
            }
            let d = sc.GetDesc().unwrap_or_default();
            if (d.BufferDesc.Width, d.BufferDesc.Height) != (w, h) {
                let _ = sc.ResizeBuffers(0, w, h, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG_ALLOW_MODE_SWITCH);
            }
            let back: ID3D11Texture2D = sc.GetBuffer(0).unwrap();
            let mut rtv = None;
            dev.CreateRenderTargetView(&back, None, Some(&mut rtv)).unwrap();
            if let Some((n, vs, ps, target)) = &load {
                ctx.OMSetRenderTargets(Some(std::slice::from_ref(target)), None);
                ctx.RSSetViewports(Some(&[D3D11_VIEWPORT { Width: w as f32, Height: h as f32, MaxDepth: 1.0, ..Default::default() }]));
                ctx.IASetPrimitiveTopology(windows::Win32::Graphics::Direct3D::D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
                ctx.VSSetShader(vs, None);
                ctx.PSSetShader(ps, None);
                for _ in 0..*n {
                    ctx.Draw(3, 0);
                }
            }
            let t = start.elapsed().as_secs_f32();
            ctx.ClearRenderTargetView(&rtv.unwrap(), &[(t * 0.7).fract(), 0.2, (t * 0.3).fract(), 1.0]);
            let _ = sc.Present(if load.is_some() { 0 } else { 1 }, DXGI_PRESENT(0));
            frame += 1;
        }
        let _ = sc.SetFullscreenState(false, None);
        println!("{frame} cuadros en {secs} s ({:.1} por segundo)", frame as f64 / start.elapsed().as_secs_f64());
    }
    0
}
