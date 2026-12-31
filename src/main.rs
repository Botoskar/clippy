#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod clipcache;
mod clipboard;
mod config;
#[cfg(feature = "devtools")]
mod devtools;
mod discord;
mod easter;
mod editor;
mod i18n;
mod log;
mod mf;
#[cfg(feature = "devtools")]
mod perf;
mod record;
mod settings;
mod ui;
mod ui_kit;

use app::mode::Mode;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    // El banco del editor usa su propio APPDATA temporal: hay que fijarlo antes de keep_crashes, que en
    // release abre el log en app_dir() y si no tocaría la carpeta real del usuario.
    #[cfg(feature = "devtools")]
    if args.iter().any(|a| a == "--test-editor-bench") {
        crate::editor::devtools::isolate_editor_bench_appdata();
    }
    let mode = Mode::parse(&args);
    log::keep_crashes(mode.name());
    #[cfg(feature = "devtools")]
    if let Some(code) = devtools::run(&args) {
        std::process::exit(code);
    }
    // Aplica el idioma elegido antes de abrir cualquier ventana (sus títulos ya van traducidos).
    config::load();
    match mode {
        Mode::ApplyUpdate(target) => std::process::exit(app::update::apply(&target)),
        Mode::Restart { with_sound } => std::process::exit(app::restart::run(with_sound)),
        Mode::Splash => easter::splash::run(),
        Mode::Settings => settings::run(),
        Mode::Editor(file) => editor::run(file),
        Mode::Tray { background } => app::tray::run(background),
    }
}
