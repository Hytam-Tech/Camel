#![windows_subsystem = "windows"]

//! Camel: a macOS-style notch for Windows. Entry point: opens one borderless, transparent, always-on-top GPUI
//! window. `app` draws it, `gui` is the immediate-mode drawing layer over GPUI, `features` holds pure logic
//! (testable without Windows), `services` talks to the OS and network.

mod app;
mod features;
mod gui;
mod services;

// The modules live in folders; these names keep `crate::media`, `crate::ui` and so on short for every file.
use app::{icons as ui, layout, prelude, widgets};
use features::{
    actions, apps, channels, clipboard, color, currency, dock, focus, ics, notes, qr, reminders, secrets, settings, shell_icon, spotlight, worldtime,
};
use services::{
    agents, downloads, loopback, lyrics, media, mixer, monitor, ocr, paste, platform, plugins, radios, rates, router, system, taskbar, tokens, tray, update,
    weather, wifi,
};

use app::Notch;
use gui::vec2;
use layout::{PILL_H, PILL_W};
use settings::Settings;

fn main() {
    platform::load_dlls_from_system32_only();
    // Taskbar recovery runs before anything else, and before the elevation prompt: `--restore-taskbar` is the user's
    // way out if the taskbar ever stays hidden, and `--watch-taskbar <pid>` is the process the dock leaves behind to give
    // it back however Camel ends.
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("--restore-taskbar") => return taskbar::restore(),
        Some("--watch-taskbar") => return args.next().and_then(|p| p.parse().ok()).map_or_else(taskbar::restore, taskbar::watch),
        _ => {}
    }
    // release builds abort on panic with no console, so keep the reason in %APPDATA%\Camel\crash.log
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(dir) = settings::data_dir() {
            let _ = std::fs::create_dir_all(&dir);
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("crash.log")) {
                let _ = std::io::Write::write_all(&mut f, format!("{} v{}: {info}\n", chrono::Local::now().to_rfc3339(), update::VERSION).as_bytes());
            }
        }
        // release builds abort right after this hook, so it is the last chance to give the taskbar back
        taskbar::restore_if_hidden();
        default_hook(info);
    }));
    #[cfg(not(debug_assertions))]
    platform::ensure_admin();
    update::cleanup();
    let settings = Settings::load();
    if !settings.dock && taskbar::saved() {
        // the last run hid the taskbar and ended without giving it back (a crash, or killed with its watchdog)
        taskbar::restore();
    }
    gui::window::run("Camel", vec2(PILL_W, PILL_H), settings.always_on_top, |_| Box::new(Notch::new()), app::dock_view::open);
    taskbar::restore_if_hidden();
}
