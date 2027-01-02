//! Proceso principal: ícono en la bandeja, tecla rápida y control de la grabadora.
//! No carga nada de interfaz gráfica: los ajustes se abren en otro proceso (`--settings`).

use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use super::autostart;
use super::hotkeys::{HotkeyEvent, Hotkeys};
use super::keys::hotkey_name;
use super::status::{self, Status};
use super::mode::{tray_class, tray_mutex, tray_running, Mode, Window, WM_ACTION, WM_HOTKEY_SUSPEND, WM_REC_EVENT, WM_RELOAD, WM_TRAY, WM_UPDATE, WM_VERSION};
use super::update;
use crate::config::{self, Config, GlobalAction};
use crate::easter::{self, Event as EasterEvent};
use crate::i18n::{tr, trf};
use crate::log::log;
use crate::record::recorder::{Event, Notify, Recorder};
use crate::ui_kit::{icon, sound, theme::fmt_secs, window::open_folder};


const ID_TOGGLE: usize = 10;
const ID_SAVE: usize = 11;
const ID_SETTINGS: usize = 12;
const ID_FOLDER: usize = 13;
const ID_EXIT: usize = 14;
const ID_EDITOR: usize = 15;
const ID_MIC: usize = 16;
const NIN_BALLOONUSERCLICK: u32 = WM_USER + 5;

static EVENTS: Mutex<VecDeque<Event>> = Mutex::new(VecDeque::new());

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static TASKBAR_CREATED: RefCell<u32> = const { RefCell::new(0) };
}

struct App {
    hwnd: HWND,
    cfg: Config,
    rec: Option<Recorder>,
    icon_on: HICON,
    icon_off: HICON,
    hotkeys: Hotkeys,
    /// Con qué graba, qué juego y por qué no puede (lo muestra también la ventana principal).
    status: Status,
    /// Clip de la última notificación: un clic en ella lo abre en el editor (None: las otras abren Clippy).
    balloon_clip: Option<std::path::PathBuf>,
}

/// `background`: arrancar sin abrir la ventana (inicio automático con Windows).
pub fn run(background: bool) {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        // Una sola instancia: si ya está corriendo una versión anterior desde otro .exe, este la reemplaza; si no,
        // se abren sus ajustes. Se mira antes de tomar el candado: tenerlo abierto haría creer que la vieja sigue.
        if tray_running() {
            if !update::replace_running() {
                open_settings();
            }
            return;
        }
        let _mutex = CreateMutexW(None, true, &tray_mutex());
        if GetLastError() == ERROR_ALREADY_EXISTS {
            open_settings();
            return;
        }

        update::cleanup();
        autostart::repair();
        let first_run = !config::exists();
        let cfg = config::load();
        if first_run {
            let _ = config::save(&cfg);
        }

        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let class = tray_class();
        let wc = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: hinst, lpszClassName: PCWSTR(class.as_ptr()), ..Default::default() };
        RegisterClassW(&wc);
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            &class,
            w!("ClipEz"),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            hinst,
            None,
        ) else {
            log("no se pudo crear la ventana principal");
            return;
        };
        TASKBAR_CREATED.with(|t| *t.borrow_mut() = RegisterWindowMessageW(w!("TaskbarCreated")));

        let size = GetSystemMetrics(SM_CXSMICON).max(16) as u32;
        let app = App {
            hwnd,
            cfg: Config { enabled: false, ..cfg.clone() },
            rec: None,
            icon_on: icon::hicon(size, true),
            icon_off: icon::hicon(size, false),
            hotkeys: Hotkeys::new(hwnd),
            status: Status::default(),
            balloon_clip: None,
        };
        app.tray(NIM_ADD);
        status::save(&app.status);
        APP.with(|a| *a.borrow_mut() = Some(app));
        with_app(|a| a.apply(cfg.clone(), true));
        log("ClipEz iniciado");
        if first_run {
            let key = hotkey_name(cfg.hotkey_vk, cfg.hotkey_mods);
            with_app(|a| {
                let secs = fmt_secs(cfg.seconds);
                a.balloon(
                    tr!("ClipEz está grabando", "ClipEz is recording", "O ClipEz está gravando"),
                    &trf!(
                        "Apretá {key} para guardar los últimos {secs}. ClipEz queda acá, en la bandeja.",
                        "Press {key} to save the last {secs}. ClipEz stays here, in the tray.",
                        "Aperte {key} para salvar os últimos {secs}. O ClipEz fica aqui, na bandeja."
                    ),
                    false,
                )
            });
        }
        // Easter egg de Xaste: si venía pendiente, mostrar la animación una vez (después del reinicio).
        if easter::enabled_raw() && easter::take_splash() {
            Mode::Splash.launch();
            log("easter egg de Xaste: animación");
        }
        if first_run || !background {
            open_settings();
        }
        // Versiones nuevas: una consulta como mucho por día, en segundo plano.
        {
            let h = hwnd.0 as isize;
            update::watch(move || {
                let _ = PostMessageW(HWND(h as *mut _), WM_UPDATE, WPARAM(0), LPARAM(0));
            });
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| a.try_borrow_mut().ok().and_then(|mut b| b.as_mut().map(f)))
}

fn notifier(hwnd: HWND) -> Notify {
    let h = hwnd.0 as isize;
    Arc::new(move |ev| {
        if let Ok(mut q) = EVENTS.lock() {
            q.push_back(ev);
        }
        unsafe {
            let _ = PostMessageW(HWND(h as *mut _), WM_REC_EVENT, WPARAM(0), LPARAM(0));
        }
    })
}

impl App {
    fn apply(&mut self, new: Config, startup: bool) {
        let restart = new.video_params() != self.cfg.video_params() || new.secondary_params() != self.cfg.secondary_params();
        let keys = |c: &Config| (GlobalAction::ALL.map(|a| c.hotkey(a)), c.enabled);
        let hotkey_changed = keys(&new) != keys(&self.cfg);
        self.cfg = new;
        if restart || (self.cfg.enabled && self.rec.is_none()) {
            self.rec = None; // detiene la grabadora anterior
            // La nueva casi siempre graba con la misma placa: dejarla escrita evita que Ajustes esconda «Codifica con»
            // y la vuelva a mostrar (si arranca con otra, `Started` lo corrige). En pausa no graba con nada.
            let device = self.status.device.clone().filter(|_| self.cfg.enabled);
            self.set_status(Status { device, error: None, ..self.status.clone() });
            if self.cfg.enabled {
                self.rec = Some(Recorder::start(self.cfg.clone(), notifier(self.hwnd)));
            }
        } else if let Some(r) = &self.rec {
            // Duración, audio, carpeta: se aplican sin perder lo ya grabado.
            r.update(self.cfg.clone());
        }
        if hotkey_changed || startup {
            let failed = self.register_hotkeys();
            if !failed.is_empty() {
                let k = failed.join(", ");
                self.balloon(
                    tr!("Tecla ocupada", "Key in use", "Tecla em uso"),
                    &trf!(
                        "Otro programa está usando {k}. Elegí otra en Ajustes.",
                        "Another program is using {k}. Pick another one in Settings.",
                        "Outro programa está usando {k}. Escolha outra nas Configurações."
                    ),
                    true,
                );
            }
        }
        self.tray(NIM_MODIFY);
    }

    /// Registra los atajos globales. Devuelve los nombres de los que no se pudieron usar.
    fn register_hotkeys(&mut self) -> Vec<String> {
        let cfg = &self.cfg;
        let keys = GlobalAction::ALL.map(|a| {
            let (vk, mods) = cfg.hotkey(a);
            (a, vk, mods)
        });
        // Guardar clip solo mientras graba; los demás, siempre.
        let keys = keys.into_iter().filter(|&(a, vk, _)| vk != 0 && (a != GlobalAction::SaveClip || cfg.enabled));
        self.hotkeys.register(keys)
    }

    fn tip(&self) -> String {
        if let Some(e) = &self.status.error {
            return trf!("ClipEz · error: {e}", "ClipEz · error: {e}", "ClipEz · erro: {e}");
        }
        if self.cfg.enabled {
            let (key, secs) = (hotkey_name(self.cfg.hotkey_vk, self.cfg.hotkey_mods), fmt_secs(self.cfg.seconds));
            let mut t = trf!("ClipEz · grabando · {key} guarda {secs}", "ClipEz · recording · {key} saves {secs}", "ClipEz · gravando · {key} salva {secs}");
            if let Some(g) = &self.status.game {
                t.push_str(&trf!(" · juego: {g}", " · game: {g}", " · jogo: {g}"));
            }
            if self.status.hidden.is_some() {
                t.push_str(tr!(" · no se ve el juego", " · can't see the game", " · não se vê o jogo"));
            }
            t
        } else {
            tr!("ClipEz · pausado", "ClipEz · paused", "ClipEz · pausado").into()
        }
    }

    fn nid(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: 1,
            ..Default::default()
        }
    }

    fn tray(&self, op: NOTIFY_ICON_MESSAGE) {
        let mut n = self.nid();
        n.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        n.uCallbackMessage = WM_TRAY;
        n.hIcon = if self.cfg.enabled && self.status.error.is_none() { self.icon_on } else { self.icon_off };
        set_wstr(&mut n.szTip, &self.tip());
        unsafe {
            let _ = Shell_NotifyIconW(op, &n);
        }
    }

    fn balloon(&mut self, title: &str, text: &str, warn: bool) {
        self.balloon_clip = None;
        self.notify(title, text, if warn { NIIF_WARNING } else { NIIF_INFO });
    }

    fn notify(&self, title: &str, text: &str, flags: NOTIFY_ICON_INFOTIP_FLAGS) {
        let mut n = self.nid();
        n.uFlags = NIF_INFO;
        set_wstr(&mut n.szInfoTitle, title);
        set_wstr(&mut n.szInfo, text);
        n.dwInfoFlags = flags;
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &n);
        }
    }

    /// Avisa que se guardó `clip`. Sin el sonido de Windows: el de Clippy ya sonó (si está prendido).
    fn saved(&mut self, clip: std::path::PathBuf) {
        if !self.cfg.notify_on_save {
            return;
        }
        let secs = fmt_secs(self.cfg.seconds);
        let open = tr!("Tocá acá para abrirlo en el editor.", "Click here to open it in the editor.", "Clique aqui para abri-lo no editor.");
        match &self.status.hidden {
            Some(why) => {
                let title = tr!("Clip guardado sin el juego", "Clip saved without the game", "Clipe salvo sem o jogo");
                self.notify(title, &format!("{why} {open}"), NIIF_WARNING | NIIF_NOSOUND);
            }
            None => {
                let title = tr!("Clip guardado", "Clip saved", "Clipe salvo");
                let what = match &self.status.game {
                    Some(g) => trf!("{g} · últimos {secs}", "{g} · last {secs}", "{g} · últimos {secs}"),
                    None => trf!("Últimos {secs}", "Last {secs}", "Últimos {secs}"),
                };
                self.notify(title, &format!("{what}. {open}"), NIIF_INFO | NIIF_NOSOUND);
            }
        }
        self.balloon_clip = Some(clip);
    }

    fn extended(&mut self, clip: std::path::PathBuf, replaced: bool) {
        if !self.cfg.notify_on_save {
            return;
        }
        let open = tr!("Tocá acá para abrirlo en el editor.", "Click here to open it in the editor.", "Clique aqui para abri-lo no editor.");
        if replaced {
            let title = tr!("Clip extendido", "Clip extended", "Clipe estendido");
            let body = tr!(
                "Se sumaron 10 s anteriores hasta la segunda pulsación.",
                "Added 10 s earlier up to the second press.",
                "Foram adicionados 10 s anteriores até o segundo toque."
            );
            self.notify(title, &format!("{body} {open}"), NIIF_INFO | NIIF_NOSOUND);
        } else {
            let name = clip.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let title = tr!("Clip extendido guardado aparte", "Extended clip saved separately", "Clipe estendido salvo à parte");
            let body = trf!(
                "El clip anterior estaba abierto; se guardó como {name}.",
                "The previous clip was open; saved as {name}.",
                "O clipe anterior estava aberto; salvo como {name}."
            );
            self.notify(title, &format!("{body} {open}"), NIIF_INFO | NIIF_NOSOUND);
        }
        self.balloon_clip = Some(clip);
    }

    fn save_clip(&self) {
        if let Some(r) = &self.rec {
            r.save();
        }
    }

    fn toggle(&mut self) {
        let mut c = self.cfg.clone();
        c.enabled = !c.enabled;
        let _ = config::save(&c);
        self.apply(c, false);
    }

    /// Cambia el estado y, si es otro, lo deja escrito para la ventana principal.
    fn set_status(&mut self, s: Status) {
        if s != self.status {
            self.status = s;
            status::save(&self.status);
        }
    }

    fn handle_event(&mut self, ev: Event) {
        match ev {
            Event::Started(d) => {
                self.set_status(Status { device: Some(d), error: None, ..self.status.clone() });
                self.tray(NIM_MODIFY);
            }
            Event::Game(game) => {
                self.set_status(Status { game, ..self.status.clone() });
                self.tray(NIM_MODIFY);
            }
            // El sonido lo reproduce la grabadora al instante; acá, la notificación.
            Event::Saved(p) => self.saved(p),
            Event::Extended { path, replaced } => self.extended(path, replaced),
            Event::GameHidden(hidden) => {
                // El globo sale al dejar de verse el juego, no si cambia el motivo ni en cada reintento.
                let new = self.status.hidden.is_none() && hidden.is_some();
                self.set_status(Status { hidden: hidden.clone(), ..self.status.clone() });
                self.tray(NIM_MODIFY);
                if let Some(why) = hidden.filter(|_| new) {
                    self.balloon(tr!("ClipEz no ve el juego", "ClipEz can't see the game", "O ClipEz não vê o jogo"), &why, true);
                }
            }
            Event::SaveFailed(e) => self.balloon(tr!("No se pudo guardar el clip", "Couldn't save the clip", "Não foi possível salvar o clipe"), &e, true),
            Event::Error(e) => {
                // El globo sale al pasar de grabar a error, no si cambia el motivo mientras se reintenta.
                let new = self.status.error.is_none();
                self.set_status(Status { device: None, error: Some(e.clone()), ..self.status.clone() });
                self.tray(NIM_MODIFY);
                if new {
                    self.balloon(
                        tr!("ClipEz no puede grabar", "ClipEz can't record", "O ClipEz não consegue gravar"),
                        &trf!("{e}\nSe reintenta solo.", "{e}\nIt retries by itself.", "{e}\nEle tenta de novo sozinho."),
                        true,
                    );
                }
            }
        }
    }

    /// Activa el easter egg de Xaste: logo en toda la app, animación y un reinicio del cliente.
    fn activate_xaste(&mut self) {
        if easter::enabled_raw() {
            return;
        }
        easter::set_enabled(true);
        easter::request_splash();
        log("easter egg de Xaste activado");
        self.restart(false);
    }

    /// Desactiva el easter egg de Xaste: sonido descendente, reinicio y todo vuelve al logo normal.
    fn disable_xaste(&mut self) {
        if !easter::enabled_raw() {
            return;
        }
        easter::set_enabled(false);
        log("easter egg de Xaste desactivado");
        self.restart(true);
    }

    /// Lanza el proceso de reinicio y cierra este cliente. Si no se pudo lanzar, sigue abierto.
    fn restart(&mut self, with_sound: bool) {
        let spawned = std::env::current_exe()
            .ok()
            .is_some_and(|exe| Mode::Restart { with_sound }.spawn(&exe).is_ok());
        if spawned {
            self.quit();
        } else {
            log("no se pudo lanzar el reinicio del easter egg");
        }
    }

    /// Cierra todo: grabadora, editor y ventana principal.
    fn quit(&mut self) {
        Window::Editor.close();
        Window::Settings.close();
        self.rec = None;
        self.hotkeys.unregister();
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &self.nid());
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

fn set_wstr(dst: &mut [u16], s: &str) {
    let v: Vec<u16> = s.encode_utf16().take(dst.len() - 1).collect();
    dst[..v.len()].copy_from_slice(&v);
    dst[v.len()] = 0;
}

fn open_settings() {
    super::nav_request::open_settings();
}

fn open_editor() {
    Mode::Editor(None).launch();
}

/// La bandeja solo acepta `SaveClip` por `WM_ACTION`; cualquier otro id se ignora.
fn accepted_action(wp: usize) -> Option<GlobalAction> {
    match GlobalAction::from_id(wp as i32) {
        Some(GlobalAction::SaveClip) => Some(GlobalAction::SaveClip),
        _ => None,
    }
}

fn show_menu(hwnd: HWND) {
    let Some((enabled, key)) = with_app(|a| (a.cfg.enabled, hotkey_name(a.cfg.hotkey_vk, a.cfg.hotkey_mods))) else {
        return;
    };
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        // El editor va primero y en negrita: es lo que más se usa después de grabar.
        let item = |s: &str| HSTRING::from(s);
        let _ = AppendMenuW(menu, MF_STRING, ID_EDITOR, &item(tr!("Abrir editor de clips", "Open clip editor", "Abrir editor de clipes")));
        let _ = SetMenuDefaultItem(menu, ID_EDITOR as u32, 0);
        let save_label = HSTRING::from(trf!("Guardar clip ahora\t{key}", "Save clip now\t{key}", "Salvar clipe agora\t{key}"));
        let save_flags = if enabled { MF_STRING } else { MF_STRING | MF_GRAYED };
        let _ = AppendMenuW(menu, save_flags, ID_SAVE, &save_label);
        let _ = AppendMenuW(menu, MF_STRING, ID_FOLDER, &item(tr!("Abrir carpeta de clips", "Open clips folder", "Abrir pasta de clipes")));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let check = if enabled { MF_CHECKED } else { MF_UNCHECKED };
        let _ = AppendMenuW(menu, MF_STRING | check, ID_TOGGLE, &item(tr!("Grabando", "Recording", "Gravando")));
        let mic = with_app(|a| a.cfg.mic_audio).unwrap_or(false);
        let _ = AppendMenuW(menu, MF_STRING | if mic { MF_CHECKED } else { MF_UNCHECKED }, ID_MIC, &item(tr!("Micrófono", "Microphone", "Microfone")));
        let _ = AppendMenuW(menu, MF_STRING, ID_SETTINGS, &item(tr!("Abrir ClipEz", "Open ClipEz", "Abrir ClipEz")));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, ID_EXIT, &item(tr!("Salir", "Quit", "Sair")));

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, pt.x, pt.y, 0, hwnd, None);
        let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        run_command(cmd.0 as usize);
    }
}

fn run_command(id: usize) {
    match id {
        ID_TOGGLE => {
            with_app(|a| a.toggle());
        }
        ID_SAVE => {
            with_app(|a| a.save_clip());
        }
        ID_SETTINGS => open_settings(),
        ID_EDITOR => open_editor(),
        ID_MIC => {
            with_app(|a| {
                let mut c = a.cfg.clone();
                c.mic_audio = !c.mic_audio;
                let _ = config::save(&c);
                a.apply(c, false);
            });
        }
        ID_FOLDER => open_clips_folder(),
        ID_EXIT => {
            with_app(|a| a.quit());
        }
        _ => {}
    }
}

fn run_action(action: GlobalAction) {
    match action {
        GlobalAction::SaveClip => {
            // Cuánto esperó el atajo en la cola: si es mucho, el bucle de la bandeja estuvo trabado.
            unsafe {
                let queued = GetTickCount().wrapping_sub(GetMessageTime() as u32);
                log(&format!("guardar: llegó el atajo (esperó {queued} ms en la cola de la bandeja)"));
            }
            with_app(|a| a.save_clip());
        }
        GlobalAction::ToggleRecording => {
            // Desde el juego no se ve la bandeja: avisar con un sonido.
            with_app(|a| {
                a.toggle();
                if a.cfg.enabled {
                    sound::play_resumed();
                } else {
                    sound::play_paused();
                }
            });
        }
        GlobalAction::OpenEditor => open_editor(),
        GlobalAction::OpenFolder => open_clips_folder(),
    }
}

fn run_easter(ev: EasterEvent) {
    match ev {
        // Ctrl + Alt + . (o Ctrl + Alt + X): fanfarria de activación del easter egg.
        EasterEvent::Start => sound::play_unlock(),
        // Cada tecla correcta de "xaste8", con el tono subiendo.
        EasterEvent::Key(step) => sound::play_key(step),
        EasterEvent::Complete(step) => {
            sound::play_key(step);
            with_app(|a| a.activate_xaste());
        }
        EasterEvent::Disable => {
            with_app(|a| a.disable_xaste());
        }
    }
}

fn open_clips_folder() {
    if let Some(d) = with_app(|a| a.cfg.output_dir.clone()) {
        open_folder(&d);
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_TRAY => {
            match (lp.0 & 0xFFFF) as u32 {
                WM_LBUTTONUP => open_settings(),
                // Un clic en la notificación abre el clip que avisó en el editor; las otras, los ajustes.
                NIN_BALLOONUSERCLICK => match with_app(|a| a.balloon_clip.take()).flatten() {
                    Some(clip) => Mode::Editor(Some(clip)).launch(),
                    None => open_settings(),
                },
                WM_RBUTTONUP => show_menu(hwnd),
                _ => {}
            }
            LRESULT(0)
        }
        WM_HOTKEY | WM_INPUT => {
            if let Some(ev) = with_app(|a| a.hotkeys.on_message(msg, wp, lp)).flatten() {
                match ev {
                    HotkeyEvent::Action(action) => run_action(action),
                    HotkeyEvent::Xaste(e) => run_easter(e),
                }
            }
            // Con WM_INPUT, Windows libera la tecla leída en DefWindowProc.
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_UPDATE => {
            if let Some((v, _)) = update::available() {
                with_app(|a| {
                    a.balloon(
                        tr!("Hay una versión nueva de ClipEz", "A new version of ClipEz is out", "Há uma nova versão do ClipEz"),
                        &trf!(
                            "La versión {v} está lista. Tocá acá para actualizar.",
                            "Version {v} is ready. Click here to update.",
                            "A versão {v} está pronta. Clique aqui para atualizar."
                        ),
                        false,
                    )
                });
            }
            LRESULT(0)
        }
        // La versión de esta grabadora (la pregunta un .exe más nuevo antes de reemplazarla; ver `replace_running`).
        WM_VERSION => LRESULT(update::version_code(update::current()) as isize),
        WM_RELOAD => {
            let cfg = config::load();
            with_app(|a| a.apply(cfg, false));
            LRESULT(0)
        }
        WM_HOTKEY_SUSPEND => {
            with_app(|a| {
                if wp.0 == 1 {
                    a.hotkeys.unregister();
                } else {
                    a.register_hotkeys();
                }
            });
            LRESULT(0)
        }
        WM_REC_EVENT => {
            let evs: Vec<Event> = EVENTS.lock().map(|mut q| q.drain(..).collect()).unwrap_or_default();
            for ev in evs {
                with_app(|a| a.handle_event(ev));
            }
            LRESULT(0)
        }
        WM_ACTION => {
            if let Some(action) = accepted_action(wp.0) {
                run_action(action);
            }
            LRESULT(0)
        }
        // wparam 0: se canceló el apagado de Windows, así que se sigue grabando.
        WM_ENDSESSION if wp.0 == 0 => LRESULT(0),
        WM_CLOSE | WM_ENDSESSION => {
            // `taskkill /IM Clippy.exe` o apagado de Windows: salir prolijo.
            with_app(|a| a.quit());
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => {
            let tc = TASKBAR_CREATED.with(|t| *t.borrow());
            if tc != 0 && msg == tc {
                // Explorer se reinició: volver a poner el ícono.
                with_app(|a| a.tray(NIM_ADD));
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wm_action_only_accepts_save_clip() {
        assert_eq!(accepted_action(GlobalAction::SaveClip.id() as usize), Some(GlobalAction::SaveClip));
        assert_eq!(accepted_action(GlobalAction::ToggleRecording.id() as usize), None);
        assert_eq!(accepted_action(GlobalAction::OpenEditor.id() as usize), None);
        assert_eq!(accepted_action(GlobalAction::OpenFolder.id() as usize), None);
        assert_eq!(accepted_action(0), None);
        assert_eq!(accepted_action(99), None);
        assert_eq!(accepted_action(usize::MAX), None);
    }
}
