#![windows_subsystem = "windows"]

//! Camel: a macOS-style notch for Windows.

mod app;
mod features;
mod gui;
mod services;

// these names keep `crate::media`, `crate::ui` and so on short
use app::{icons as ui, layout, prelude, widgets};
use features::{
    actions, apps, channels, clipboard, color, currency, dock, focus, ics, notes, qr, reminders, secrets, settings, shell_icon, spotlight, start, worldtime,
};
use services::{
    activity, agents, brand, downloads, genie, holidays, loopback, lyrics, media, mixer, monitor, ocr, paste, platform, plugins, radios, rates, router, system,
    taskbar, tokens, tray, update, weather, wifi, winkey, youtube,
};

use app::Notch;
use gui::vec2;
use layout::{PILL_H, PILL_W};
use settings::Settings;

fn main() {
    platform::load_dlls_from_system32_only();
    // before the elevation prompt: `--restore-taskbar` is the user's way out if the taskbar ever stays hidden
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("--restore-taskbar") => return taskbar::restore(),
        Some("--watch-taskbar") => return args.next().and_then(|p| p.parse().ok()).map_or_else(taskbar::restore, taskbar::watch),
        _ => {}
    }
    // release builds abort on panic with no console
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(dir) = settings::data_dir() {
            let _ = std::fs::create_dir_all(&dir);
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("crash.log")) {
                let _ = std::io::Write::write_all(&mut f, format!("{} v{}: {info}\n", chrono::Local::now().to_rfc3339(), update::VERSION).as_bytes());
            }
        }
        // the last chance to give the taskbar back
        taskbar::restore_if_hidden();
        default_hook(info);
    }));
    #[cfg(not(debug_assertions))]
    platform::ensure_admin();
    if !platform::only_instance(r"Local\Camel") {
        return;
    }
    update::pin_exe();
    update::cleanup();
    let settings = Settings::load();
    if !settings.dock && taskbar::saved() {
        // the last run ended without giving the taskbar back
        taskbar::restore();
    }
    gui::window::run("Camel", vec2(PILL_W, PILL_H), settings.always_on_top, |_| Box::new(Notch::new()), app::dock_view::open);
    taskbar::restore_if_hidden();
}
