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
use features::{actions, apps, channels, clipboard, color, currency, focus, ics, notes, qr, reminders, settings, shell_icon, spotlight, worldtime};
use services::{agents, downloads, loopback, lyrics, media, mixer, monitor, ocr, platform, plugins, radios, rates, router, system, tokens, update, weather};

use app::Notch;
use gui::vec2;
use layout::{PILL_H, PILL_W};
use settings::Settings;

fn main() {
    // release builds abort on panic with no console, so keep the reason in %APPDATA%\Camel\crash.log
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(dir) = settings::data_dir() {
            let _ = std::fs::create_dir_all(&dir);
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("crash.log")) {
                let _ = std::io::Write::write_all(&mut f, format!("{} v{}: {info}\n", chrono::Local::now().to_rfc3339(), update::VERSION).as_bytes());
            }
        }
        default_hook(info);
    }));
    #[cfg(not(debug_assertions))]
    platform::ensure_admin();
    update::cleanup();
    let settings = Settings::load();
    gui::window::run("Camel", vec2(PILL_W, PILL_H), settings.always_on_top, |ctx| Box::new(Notch::new(ctx)));
}
