//! The `Notch` app state and the frame loop. `ui()` picks the mode (closed pill, open page, toast, Spotlight), springs
//! the body size, resizes the OS window to fit (`fit_window`) and calls the page drawer for the current `Tab`.

pub(crate) mod dock_view;
mod draw;
pub(crate) mod icons;
pub(crate) mod layout;
mod pages;
pub(crate) mod prelude;
mod spotlight_view;
pub(crate) mod widgets;

use crate::platform::{self, CLIP_HOTKEY_PRESSED, HOTKEY_PRESSED, Hotkeys, Tray};
use crate::prelude::*;
use crate::settings::{self, Settings};
use crate::{
    actions, agents, apps, channels, clipboard, downloads, focus, media, mixer, monitor, notes, ocr, paste, plugins, radios, reminders, router, spotlight,
    system, update, weather,
};
use chrono::Local;
use pages::clock::month_rows;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use tray_icon::menu::MenuEvent;

fn tab_icon(t: Tab) -> fn(&egui::Painter, egui::Pos2, Color32) {
    match t {
        Tab::Media => ui::icon_music,
        Tab::Controls => ui::icon_sliders,
        Tab::Stats => ui::icon_pulse,
        Tab::Tasks => ui::icon_tasks,
        Tab::Mixer => ui::icon_speaker,
        Tab::Clock => ui::icon_clock,
        Tab::Timer => ui::icon_timer,
        Tab::Shelf => ui::icon_tray,
        Tab::Clipboard => ui::icon_clipboard,
        Tab::Apps => ui::icon_grid,
        Tab::Agents => ui::icon_agent,
        Tab::Plugins => ui::icon_plugin,
        Tab::Settings => ui::icon_gear,
    }
}

/// The short name shown beside the icon of the chosen tab.
fn tab_name(t: Tab) -> &'static str {
    match t {
        Tab::Media => "Media",
        Tab::Controls => "Controls",
        Tab::Stats => "Stats",
        Tab::Tasks => "Tasks",
        Tab::Mixer => "Mixer",
        Tab::Clock => "Clock",
        Tab::Timer => "Timer",
        Tab::Shelf => "Shelf",
        Tab::Clipboard => "Clipboard",
        Tab::Apps => "Apps",
        Tab::Agents => "Agents",
        Tab::Plugins => "Plugins",
        Tab::Settings => "Settings",
    }
}

fn tab_label(t: Tab) -> &'static str {
    match t {
        Tab::Media => "Now playing",
        Tab::Controls => "Controls",
        Tab::Stats => "Performance",
        Tab::Tasks => "Tasks",
        Tab::Mixer => "Volume mixer",
        Tab::Clock => "Clock",
        Tab::Timer => "Focus timer",
        Tab::Shelf => "File shelf",
        Tab::Clipboard => "Clipboard",
        Tab::Apps => "Apps",
        Tab::Agents => "Claude Code",
        Tab::Plugins => "Plugins",
        Tab::Settings => "Settings",
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Tab {
    Media,
    Shelf,
    Clipboard,
    Tasks,
    Controls,
    Stats,
    Clock,
    Timer,
    Mixer,
    Apps,
    Agents,
    Plugins,
    Settings,
}

pub(crate) const MAIN_TABS: [Tab; 12] =
    [Tab::Media, Tab::Mixer, Tab::Plugins, Tab::Clock, Tab::Timer, Tab::Tasks, Tab::Shelf, Tab::Clipboard, Tab::Agents, Tab::Controls, Tab::Stats, Tab::Apps];

/// The pages in four groups. In the tab bar a group is one unit: closed it is one icon, chosen it opens to show its
/// pages, and the page you are on shows its name.
pub(crate) const GROUPS: [(&str, &[Tab]); 4] = [
    ("Media", &[Tab::Media, Tab::Mixer, Tab::Plugins]),
    ("Time", &[Tab::Clock, Tab::Timer, Tab::Tasks]),
    ("Work", &[Tab::Shelf, Tab::Clipboard, Tab::Agents]),
    ("System", &[Tab::Controls, Tab::Stats, Tab::Apps]),
];

pub(crate) fn group_of(t: Tab) -> Option<usize> {
    GROUPS.iter().position(|(_, pages)| pages.contains(&t))
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Compact,
    Toast,
    Open,
    Spot,
}

#[derive(Clone, Copy)]
enum ToastIcon {
    Clipboard,
    Awake,
    Volume,
    Timer,
    Apps,
    Battery,
    BatteryLow,
    Keyboard,
    Online,
    Offline,
    Agent,
    Download,
}

struct Toast {
    icon: ToastIcon,
    title: String,
    body: String,
    until: Instant,
    /// A 0..1 bar under the title: the volume HUD.
    level: Option<f32>,
}

/// Critically damped spring (response 0.42 s).
struct Spring {
    x: f32,
    v: f32,
}

impl Spring {
    fn step(&mut self, target: f32, dt: f32) {
        const K: f32 = 224.0;
        const C: f32 = 30.0;
        let mut left = dt.min(0.05);
        while left > 0.0 {
            let h = left.min(1.0 / 240.0);
            self.v += (K * (target - self.x) - C * self.v) * h;
            self.x += self.v * h;
            left -= h;
        }
        if (self.x - target).abs() < 0.3 && self.v.abs() < 2.0 {
            self.x = target;
            self.v = 0.0;
        }
    }

    fn snap(&mut self, target: f32) {
        (self.x, self.v) = (target, 0.0);
    }

    fn settled(&self, target: f32) -> bool {
        self.x == target && self.v == 0.0
    }
}

#[derive(Default)]
struct Spot {
    open: bool,
    opened_at: Option<Instant>,
    query: String,
    sel: usize,
    hits: Vec<spotlight::Hit>,
    /// Row that asked for a second Enter (restart, shut down, sign out, quit a program).
    armed: Option<usize>,
    /// The exchange-rate version the rows were made with; when new rates arrive the search runs again.
    rates_version: u32,
}

/// A shell icon from the worker: the file it is for, and its size and RGBA pixels (None when Windows has no icon).
type IconReply = (PathBuf, Option<([usize; 2], Vec<u8>)>);

pub(crate) struct Notch {
    media: media::Handle,
    monitor: monitor::Monitor,
    settings: Settings,
    tab: Tab,
    prev_tab: Tab,
    tab_at: Instant,
    /// Which group of switches the Settings page shows.
    settings_page: usize,
    /// The page last open in each group, which a closed group returns to when it is clicked.
    group_last: [Tab; 4],
    w: Spring,
    h: Spring,
    /// OS window size; only changes when a transition starts or ends, never per frame.
    win: Vec2,
    last_top: f32,
    /// Animated body rect from the last paint, in window coordinates.
    shape: Rect,
    trim_at: Instant,
    mode: Mode,
    /// The mode before the last change, and the size the open panel had: the open panel fades out over the shrinking shape.
    prev_mode: Mode,
    open_size: Vec2,
    mode_at: Instant,
    last_hover: Instant,
    pinned: bool,
    hidden: bool,
    topmost_at: Instant,
    art_tex: Option<(Arc<media::Art>, egui::TextureHandle, Color32)>,
    logo_tex: Option<(Arc<media::Art>, egui::TextureHandle)>,
    mixer: Option<mixer::Mixer>,
    mixer_at: Instant,
    /// An app name being dragged to another mixer channel: its key and the name to show.
    mixer_drag: Option<(String, String)>,
    shelf: Vec<PathBuf>,
    shelf_scroll: usize,
    history: clipboard::History,
    /// Thumbnail textures of the pictures in the history, by picture id.
    clip_thumbs: std::collections::HashMap<u64, egui::TextureHandle>,
    clip_scroll: usize,
    clip_query: String,
    /// The row Enter pastes, counted in the filtered list.
    clip_sel: usize,
    /// When the hotkey opened the clipboard page. It stays open without the pointer until it is closed or loses focus.
    clip_opened: Option<Instant>,
    /// The last window in front that is not Camel's: where a picked item is pasted.
    last_app: Option<paste::Target>,
    paste: Option<paste::Paste>,
    focus: focus::Focus,
    /// Text being typed into the timer, and whether the field was just opened (it takes focus once).
    timer_edit: Option<(String, bool)>,
    /// Apps tab data, loaded when the tab opens and dropped when it closes.
    apps: Option<Vec<apps::App>>,
    startups: Option<Vec<apps::Startup>>,
    apps_startup: bool,
    can_admin: bool,
    apps_query: String,
    apps_scroll: usize,
    apps_n: usize,
    /// An uninstaller we started, watched until its registry entry disappears.
    pending: Option<(apps::App, Instant)>,
    leftovers: Option<Vec<PathBuf>>,
    leftover_name: String,
    /// Set after a Clean up left locked files behind: the next click deletes them for good at restart.
    leftovers_locked: bool,
    toast: Option<Toast>,
    clip_seq: u32,
    prev_charging: Option<bool>,
    low_warned: bool,
    spot: Spot,
    /// Real shell-icon textures for Spotlight rows, by file path. `None` = extraction failed (don't retry).
    spot_icons: std::collections::HashMap<PathBuf, Option<egui::TextureHandle>>,
    /// Paths already sent to the icon worker, and the channel its answers come back on.
    spot_icons_asked: std::collections::HashSet<PathBuf>,
    spot_icon_tx: std::sync::mpsc::Sender<IconReply>,
    spot_icon_rx: std::sync::mpsc::Receiver<IconReply>,
    index: spotlight::Index,
    hotkey: Option<Hotkeys>,
    tray: Tray,
    /// 24-hour clock and the Windows animation setting, read from Windows every few seconds.
    h24: bool,
    reduce_motion: bool,
    sys_at: Instant,
    caps: Option<bool>,
    lang: Option<String>,
    net: Option<system::Network>,
    online: Option<bool>,
    output: Option<String>,
    /// Keep awake: no screen timeout, no sleep.
    awake: bool,
    master: Option<mixer::Master>,
    master_at: Instant,
    last_vol: Option<(f32, bool)>,
    force_open_until: Instant,
    last_frame: Instant,
    swipe: f32,
    tab_scroll: f32,
    /// Media page shows the scrolling lyrics instead of the player controls.
    lyrics_view: bool,
    /// Fractional index of the lyric line the view is scrolled to.
    lyric_pos: f32,
    /// Width the closed notch wants for the lyric line it shows, 0 when it shows none. Set while drawing.
    lyric_w: std::cell::Cell<f32>,
    /// Height the closed notch wants below the pill for that line, which grows when the line wraps.
    lyric_h: std::cell::Cell<f32>,
    /// The size the closed notch keeps for lyrics (width, height, when it last had to grow), and the line last shown with when it appeared.
    lyric_hold: std::cell::Cell<(f32, f32, Instant)>,
    lyric_last: std::cell::RefCell<(String, String, Instant)>,
    /// Seconds the lyrics are ahead of the player for the current track, and which track that is.
    lyric_offset: f64,
    lyric_track: String,
    updater: update::Updater,
    /// Plays the apps' sound through another output while `settings.route_to` names one.
    pub(crate) router: Option<router::Router>,
    /// The outputs to choose from for `router`, read every few seconds.
    pub(crate) route_devices: Vec<(String, String)>,
    weather: weather::Service,
    /// Claude Code sessions, and the state each had last time so a change can be announced once.
    agents: agents::Service,
    downloads: downloads::Service,
    plugins: plugins::Service,
    /// The text of a clipboard picture being read, while Windows works on it.
    ocr: Option<std::sync::mpsc::Receiver<Result<String, String>>>,
    agents_seen: std::collections::HashMap<String, agents::Status>,
    /// Wi-Fi and Bluetooth, and the mute state of the microphone and speakers as the controls page last read them.
    radios: radios::Radios,
    controls_at: Instant,
    mic_muted: Option<bool>,
    speakers_muted: Option<bool>,
    /// What is being typed into the Tasks page, and how far its list is scrolled.
    task_input: String,
    tasks_scroll: usize,
    reminders: reminders::Reminders,
    /// The reminder that fired last, for Snooze.
    last_fired: Option<reminders::Reminder>,
    /// The player shown last, to say so when it changes.
    source: String,
    launched: Instant,
    update_at: Option<Instant>,
    /// A check the user asked for, so its outcome is reported even when nothing is new.
    update_asked: bool,
    update_announced: Option<String>,
}

impl Notch {
    pub(crate) fn new() -> Self {
        let settings = Settings::load();
        ui::set_accent(settings.accent);
        let weather = weather::Service::spawn(settings.weather, settings.city.clone());
        let agents = agents::Service::spawn(settings.agents);
        let downloads = downloads::Service::spawn(settings.downloads);
        let plugins = plugins::Service::spawn(settings.plugins);
        let record = apps::load_record();
        let tray = platform::make_tray(settings.minimal);
        let hotkey = Hotkeys::new();
        if settings.spotlight
            && let Some(h) = &hotkey
        {
            h.set_spotlight(true);
        }
        let (icon_tx, icon_rx) = std::sync::mpsc::channel();
        let mut notch = Self {
            media: media::spawn(settings.lyrics),
            monitor: monitor::Monitor::new(),
            settings,
            tab: Tab::Media,
            prev_tab: Tab::Media,
            tab_at: Instant::now() - Duration::from_secs(1),
            settings_page: 0,
            group_last: [Tab::Media, Tab::Clock, Tab::Shelf, Tab::Controls],
            w: Spring { x: PILL_W, v: 0.0 },
            h: Spring { x: PILL_H, v: 0.0 },
            win: Vec2::ZERO,
            last_top: 0.0,
            shape: Rect::NOTHING,
            // first trim ~2 s after launch, then every 30 s of idle
            trim_at: Instant::now() - Duration::from_secs(28),
            mode: Mode::Compact,
            prev_mode: Mode::Compact,
            open_size: vec2(OPEN_W, OPEN_H),
            mode_at: Instant::now(),
            last_hover: Instant::now() - Duration::from_secs(10),
            pinned: false,
            hidden: false,
            topmost_at: Instant::now(),
            art_tex: None,
            logo_tex: None,
            mixer: None,
            mixer_at: Instant::now(),
            mixer_drag: None,
            shelf: Vec::new(),
            shelf_scroll: 0,
            history: clipboard::History::default(),
            clip_thumbs: Default::default(),
            clip_scroll: 0,
            clip_query: String::new(),
            clip_sel: 0,
            clip_opened: None,
            last_app: None,
            paste: None,
            focus: focus::Focus::new(25),
            timer_edit: None,
            apps: None,
            startups: None,
            apps_startup: false,
            can_admin: false,
            apps_query: String::new(),
            apps_scroll: 0,
            apps_n: 0,
            pending: record.pending.map(|a| (a, Instant::now())),
            leftovers: Some(record.leftovers).filter(|l| !l.is_empty()),
            leftover_name: record.leftover_name,
            leftovers_locked: false,
            toast: None,
            clip_seq: monitor::clipboard_seq(),
            prev_charging: None,
            low_warned: false,
            spot: Spot::default(),
            spot_icons: std::collections::HashMap::new(),
            spot_icons_asked: std::collections::HashSet::new(),
            spot_icon_tx: icon_tx,
            spot_icon_rx: icon_rx,
            index: spotlight::build_index(),
            hotkey,
            tray,
            h24: system::use_24h(),
            reduce_motion: system::reduced_motion(),
            sys_at: Instant::now(),
            caps: None,
            lang: None,
            net: None,
            online: None,
            output: None,
            awake: false,
            master: None,
            master_at: Instant::now(),
            last_vol: None,
            force_open_until: Instant::now(),
            last_frame: Instant::now(),
            swipe: 0.0,
            tab_scroll: 0.0,
            lyrics_view: false,
            lyric_pos: 0.0,
            lyric_w: std::cell::Cell::new(0.0),
            lyric_h: std::cell::Cell::new(0.0),
            lyric_hold: std::cell::Cell::new((0.0, 0.0, Instant::now())),
            lyric_last: std::cell::RefCell::new((String::new(), String::new(), Instant::now())),
            lyric_offset: 0.0,
            lyric_track: String::new(),
            updater: update::Updater::new(),
            router: None,
            route_devices: Vec::new(),
            weather,
            agents,
            downloads,
            plugins,
            ocr: None,
            agents_seen: Default::default(),
            radios: radios::Radios::spawn(),
            controls_at: Instant::now() - Duration::from_secs(5),
            mic_muted: None,
            speakers_muted: None,
            task_input: String::new(),
            tasks_scroll: 0,
            reminders: reminders::Reminders::load(),
            last_fired: None,
            source: String::new(),
            launched: Instant::now(),
            update_at: None,
            update_asked: false,
            update_announced: None,
        };
        if notch.settings.clipboard_toast {
            notch.set_clip_hotkey(true);
        }
        notch
    }

    /// The clipboard hotkey exists only while the history is on.
    fn set_clip_hotkey(&mut self, on: bool) {
        let done = self.hotkey.as_ref().is_some_and(|h| h.set_clipboard(on));
        if on && !done {
            self.show_toast(ToastIcon::Clipboard, "Alt+Shift+V is not available", "Another program uses it".to_owned());
        }
    }

    fn save_record(&self) {
        apps::save_record(&apps::Record {
            pending: self.pending.as_ref().map(|(a, _)| a.clone()),
            leftover_name: self.leftover_name.clone(),
            leftovers: self.leftovers.clone().unwrap_or_default(),
        });
    }

    fn show_toast(&mut self, icon: ToastIcon, title: &str, body: String) {
        dock_view::record(icon, title, &body);
        self.toast = Some(Toast { icon, title: title.to_owned(), body, until: Instant::now() + Duration::from_millis(2800), level: None });
    }

    /// The volume HUD: a short toast with a bar.
    fn show_volume(&mut self, (level, muted): (f32, bool)) {
        let title = if muted { "Muted" } else { "Volume" };
        self.toast = Some(Toast {
            icon: ToastIcon::Volume,
            title: title.to_owned(),
            body: format!("{:.0}%", level * 100.0),
            until: Instant::now() + Duration::from_millis(1600),
            level: Some(if muted { 0.0 } else { level }),
        });
    }

    fn set_weather(&mut self, on: bool) {
        self.settings.weather = on;
        self.settings.save();
        self.weather.set_enabled(on);
        self.show_toast(
            ToastIcon::Online,
            if on { "Weather on" } else { "Weather off" },
            if on { "Shown on the Clock page".to_owned() } else { "No requests are made".to_owned() },
        );
    }

    fn set_minimal(&mut self, on: bool) {
        self.settings.minimal = on;
        self.settings.save();
        if let Some(item) = &self.tray.minimal {
            item.set_checked(on);
        }
    }

    fn set_awake(&mut self, on: bool) {
        self.awake = on;
        monitor::set_awake(on);
        if let Some(item) = &self.tray.awake {
            item.set_checked(on);
        }
        self.show_toast(ToastIcon::Awake, if on { "Keeping this PC awake" } else { "Sleep is allowed again" }, "Screen and sleep timers".to_owned());
    }

    /// Runs the row picked in Spotlight.
    fn run_hit(&mut self, h: &spotlight::Hit) {
        match &h.action {
            Some(a) => self.run_action(a.clone()),
            None if h.kind == spotlight::Kind::Calc => {
                if let Ok(mut c) = arboard::Clipboard::new() {
                    let _ = c.set_text(h.title.clone());
                }
            }
            None => spotlight::launch(&h.path),
        }
    }

    fn run_action(&mut self, a: actions::Action) {
        use actions::Action::*;
        match a {
            Lock => actions::lock(),
            Sleep => actions::sleep(),
            Restart => actions::power("/r"),
            Shutdown => actions::power("/s"),
            SignOut => actions::power("/l"),
            KeepAwake => self.set_awake(!self.awake),
            // the speakers' mute shows up in the volume HUD by itself
            Mute(false) => {
                mixer::toggle_mute(false);
            }
            Mute(true) => match mixer::toggle_mute(true) {
                Some(muted) => self.show_toast(ToastIcon::Volume, if muted { "Microphone muted" } else { "Microphone on" }, "Default input device".to_owned()),
                None => self.show_toast(ToastIcon::Volume, "No microphone found", "Nothing to mute".to_owned()),
            },
            Note(text) => {
                if notes::add(&text) {
                    self.show_toast(ToastIcon::Clipboard, "Note saved", shorten(&text, 40));
                } else {
                    self.show_toast(ToastIcon::Clipboard, "Could not save the note", notes::path().display().to_string());
                }
            }
            Update => self.update_action(),
            Diagnostics => {
                let text = self.diagnostics();
                if let Ok(mut c) = arboard::Clipboard::new() {
                    let _ = c.set_text(text);
                }
                self.show_toast(ToastIcon::Clipboard, "Diagnostics copied", "Paste it into a bug report".to_owned());
            }
            CopyText(text) => {
                let short = shorten(&clipboard::preview(&text, 60), 40);
                if let Ok(mut c) = arboard::Clipboard::new() {
                    let _ = c.set_text(text);
                }
                self.show_toast(ToastIcon::Clipboard, "Copied", short);
            }
            Qr(text) => match crate::qr::render(&text) {
                Some((width, height, rgba)) => {
                    if let Ok(mut c) = arboard::Clipboard::new() {
                        let _ = c.set_image(arboard::ImageData { width, height, bytes: std::borrow::Cow::Owned(rgba) });
                    }
                    self.show_toast(ToastIcon::Clipboard, "QR code copied", "Paste it into a chat or a document".to_owned());
                }
                None => self.show_toast(ToastIcon::Clipboard, "Too long for a QR code", "Try a shorter text".to_owned()),
            },
            Ocr => match arboard::Clipboard::new().and_then(|mut c| c.get_image()) {
                Ok(img) => self.read_picture(img.width as u32, img.height as u32, img.bytes.into_owned()),
                Err(_) => self.show_toast(ToastIcon::Clipboard, "No picture on the clipboard", "Press Win+Shift+S to grab a screenshot".to_owned()),
            },
            Weather => self.set_weather(!self.settings.weather),
            City(name) => {
                self.settings.city.clone_from(&name);
                self.settings.save();
                self.weather.set_city(&name);
                if !self.settings.weather {
                    self.set_weather(true);
                }
                self.show_toast(ToastIcon::Online, "Weather city", shorten(&name, 36));
            }
            Remind(spec) => {
                let when = reminders::describe(spec.due, spec.every, Local::now());
                let text = spec.text.clone();
                self.reminders.add(spec);
                self.show_toast(ToastIcon::Timer, &format!("Reminder set, {when}"), shorten(&text, 40));
            }
            Done(id) => {
                self.reminders.remove(id);
                self.show_toast(ToastIcon::Timer, "Ticked off", "Reminder removed".to_owned());
            }
            Snooze => match self.last_fired.clone() {
                Some(r) => {
                    let spec = reminders::Spec { text: r.text.clone(), due: Some(Local::now().timestamp() + 600), every: None };
                    self.reminders.add(spec);
                    self.show_toast(ToastIcon::Timer, "Snoozed for 10 minutes", shorten(&r.text, 40));
                }
                None => self.show_toast(ToastIcon::Timer, "Nothing to snooze", "No reminder has fired yet".to_owned()),
            },
            OpenNotes => {
                let file = notes::path();
                if !file.exists() {
                    let _ = std::fs::create_dir_all(file.parent().unwrap_or(&file));
                    let _ = std::fs::write(&file, "");
                }
                spotlight::launch(&file);
            }
            Timer(d) => {
                self.focus.start(d, Instant::now());
                self.show_toast(ToastIcon::Timer, "Timer started", actions::format_duration(d));
            }
            Kill(name) => {
                let n = actions::kill(&name);
                self.show_toast(
                    ToastIcon::Apps,
                    &format!("Quit {}", shorten(&name, 18)),
                    format!("{n} {} closed", if n == 1 { "program" } else { "programs" }),
                );
            }
        }
    }

    /// Enter or a click on row `i`. Risky actions arm the row first and only run on the second one.
    fn activate(&mut self, i: usize) {
        let Some(h) = self.spot.hits.get(i).cloned() else { return };
        if h.action.as_ref().is_some_and(|a| a.needs_confirm()) && self.spot.armed != Some(i) {
            (self.spot.armed, self.spot.sel) = (Some(i), i);
            return;
        }
        self.run_hit(&h);
        self.spot.open = false;
    }

    fn sync_art(&mut self, ctx: &egui::Context, art: &Option<Arc<media::Art>>) {
        match (art, &self.art_tex) {
            (Some(a), Some((cur, ..))) if Arc::ptr_eq(a, cur) => {}
            (Some(a), _) => {
                let img = egui::ColorImage::from_rgba_unmultiplied(a.size, &a.rgba);
                let tex = ctx.load_texture("art", img, egui::TextureOptions::LINEAR);
                self.art_tex = Some((a.clone(), tex, accent(a)));
            }
            (None, _) => self.art_tex = None,
        }
    }

    fn sync_logo(&mut self, ctx: &egui::Context, logo: &Option<Arc<media::Art>>) {
        match (logo, &self.logo_tex) {
            (Some(a), Some((cur, _))) if Arc::ptr_eq(a, cur) => {}
            (Some(a), _) => {
                let img = egui::ColorImage::from_rgba_unmultiplied(a.size, &a.rgba);
                self.logo_tex = Some((a.clone(), ctx.load_texture("logo", img, egui::TextureOptions::LINEAR)));
            }
            (None, _) => self.logo_tex = None,
        }
    }

    fn apply_settings(&mut self, ctx: &egui::Context, before: &Settings) {
        ui::set_accent(self.settings.accent);
        if self.settings.autostart != before.autostart && !settings::set_autostart(self.settings.autostart) {
            self.settings.autostart = before.autostart;
            self.show_toast(ToastIcon::Apps, "Could not change autostart", "Run Camel as administrator".to_owned());
        }
        if self.settings.route_to != before.route_to {
            self.router = None; // stops the old one before the new one opens its output
            self.poll_router();
        }
        let s = &self.settings;
        if s.always_on_top != before.always_on_top {
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(if s.always_on_top { egui::WindowLevel::AlwaysOnTop } else { egui::WindowLevel::Normal }));
        }
        if s.agents != before.agents {
            self.agents.set_enabled(s.agents);
        }
        if s.downloads != before.downloads {
            self.downloads.set_enabled(s.downloads);
        }
        if s.plugins != before.plugins {
            self.plugins.set_enabled(s.plugins);
        }
        if s.weather != before.weather {
            self.weather.set_enabled(s.weather);
        }
        if s.lyrics != before.lyrics {
            self.media.lyrics.enabled.store(s.lyrics, Ordering::Relaxed);
        }
        if s.spotlight != before.spotlight
            && let Some(h) = &self.hotkey
        {
            h.set_spotlight(s.spotlight);
        }
        s.save();
        if self.settings.clipboard_toast != before.clipboard_toast {
            self.set_clip_hotkey(self.settings.clipboard_toast);
        }
    }

    fn reset_clipboard_page(&mut self) {
        (self.clip_scroll, self.clip_sel) = (0, 0);
        self.clip_query.clear();
        self.history.hide_secrets();
    }

    fn open_clipboard(&mut self, ctx: &egui::Context) {
        (self.spot.open, self.paste) = (false, None);
        self.tab = Tab::Clipboard;
        self.reset_clipboard_page();
        self.clip_opened = Some(Instant::now());
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    /// Closes the list without pasting and gives the keyboard back to the app that had it.
    pub(crate) fn close_clipboard(&mut self) {
        self.clip_opened = None;
        if let Some(app) = self.last_app {
            app.bring_front();
        }
    }

    /// Finishes a paste once the other app has the keyboard again.
    fn poll_paste(&mut self) {
        let Some(end) = self.paste.as_mut().and_then(paste::Paste::poll) else { return };
        self.paste = None;
        let why = match end {
            paste::Outcome::Pasted => return,
            paste::Outcome::Blocked => "That app runs as administrator. Press Ctrl+V",
            paste::Outcome::Lost => "Press Ctrl+V where you want it",
        };
        self.show_toast(ToastIcon::Clipboard, "Copied, not pasted", why.to_owned());
    }

    fn open_spotlight(&mut self, ctx: &egui::Context) {
        self.clip_opened = None;
        self.spot = Spot { open: true, opened_at: Some(Instant::now()), ..Spot::default() };
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    fn poll_window(&mut self, ctx: &egui::Context) {
        self.feed_dock();
        let fullscreen = self.settings.hide_fullscreen && monitor::fullscreen_app() && !self.spot.open && self.clip_opened.is_none();
        if self.settings.always_on_top && !fullscreen && self.topmost_at.elapsed() > Duration::from_secs(1) {
            self.topmost_at = Instant::now();
            monitor::keep_on_top();
        }
        if fullscreen != self.hidden {
            self.hidden = fullscreen;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(!fullscreen));
        }
    }

    /// The dock runs in its own window and shows what the notch already watches: it follows the settings from here,
    /// whichever path changed them, and its media buttons come back through here to the one media service.
    fn feed_dock(&mut self) {
        if dock_view::wants_info() {
            self.monitor.refresh_detail(false);
        }
        let s = &self.settings;
        let m = if s.dock && s.dock_media { Some(self.media.state()) } else { None };
        let stats = &self.monitor.stats;
        let weather = match self.weather.status() {
            weather::Status::Ready(w) if s.weather => Some(w),
            _ => None,
        };
        let battery = stats.battery.map(|b| (b, stats.charging));
        let detail = &self.monitor.detail;
        // always there, so the panel has something to show the moment it opens
        let info = s.dock.then(|| dock_view::Info {
            battery,
            cpu: stats.cpu,
            ram: stats.ram,
            ram_gb: stats.ram_gb,
            rates: (detail.current && dock_view::wants_info()).then_some((detail.net_down, detail.net_up, detail.disk)),
            drives: detail.drives.clone(),
            weather: weather.clone(),
        });
        dock_view::publish(dock_view::Feed {
            on: s.dock,
            hide_fullscreen: s.hide_fullscreen,
            size: s.dock_size,
            autohide: s.dock_autohide,
            volume: s.dock_volume,
            network: s.dock_network,
            battery: battery.filter(|_| s.dock_battery),
            media: m.filter(|m| !m.title.is_empty()).map(|m| (m.title, m.artist, m.playing, m.logo)),
            weather: weather.filter(|_| s.dock_weather).map(|w| (w.temp, w.code)),
            readings: s.dock_readings.then_some((stats.cpu, stats.ram)),
            tray: s.dock_tray,
            info,
        });
        if let Some(tab) = dock_view::take_page() {
            self.tab = tab;
            self.force_open_until = Instant::now() + Duration::from_secs(6);
        }
        for cmd in dock_view::take_media_commands() {
            self.media.send(cmd);
        }
    }

    fn poll_hotkey(&mut self, ctx: &egui::Context) {
        if CLIP_HOTKEY_PRESSED.swap(false, Ordering::Relaxed) {
            if self.clip_opened.is_some() {
                self.close_clipboard();
            } else {
                self.open_clipboard(ctx);
            }
        }
        if !HOTKEY_PRESSED.swap(false, Ordering::Relaxed) {
            return;
        }
        if self.spot.open {
            self.spot.open = false;
        } else {
            self.open_spotlight(ctx);
        }
    }

    fn poll_tray(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = MenuEvent::receiver().try_recv() {
            if Some(&ev.id) == self.tray.quit.as_ref() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            } else if self.tray.awake.as_ref().is_some_and(|i| i.id() == &ev.id) {
                let on = self.tray.awake.as_ref().is_some_and(|i| i.is_checked());
                self.set_awake(on);
            } else if let Some(item) = self.tray.minimal.as_ref().filter(|i| i.id() == &ev.id) {
                let on = item.is_checked();
                self.set_minimal(on);
            } else if Some(&ev.id) == self.tray.settings.as_ref() {
                self.tab = Tab::Settings;
                self.force_open_until = Instant::now() + Duration::from_secs(6);
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            }
        }
    }

    /// Volume HUD: watches master volume and mute. The Mixer tab has its own sliders, so it stays quiet there.
    fn poll_volume(&mut self) {
        if !self.settings.volume_hud {
            self.last_vol = None;
            return;
        }
        if self.master.is_none() || self.master_at.elapsed() > Duration::from_secs(5) {
            self.master = mixer::Master::new();
            self.master_at = Instant::now();
        }
        let Some(v) = self.master.as_ref().and_then(|m| m.read()) else {
            (self.master, self.last_vol) = (None, None);
            return;
        };
        let quiet = self.tab == Tab::Mixer && self.mode == Mode::Open;
        if let Some(prev) = self.last_vol
            && ((v.0 - prev.0).abs() > 0.004 || v.1 != prev.1)
            && !quiet
        {
            self.show_volume(v);
        }
        self.last_vol = Some(v);
    }

    fn poll_clipboard(&mut self) {
        let seq = monitor::clipboard_seq();
        if seq == self.clip_seq {
            return;
        }
        self.clip_seq = seq;
        if !self.settings.clipboard_toast {
            return;
        }
        let body = match monitor::read_clipboard() {
            monitor::Clip::Text(t) => {
                self.history.push_text(&t);
                clipboard::preview(&t, 200)
            }
            monitor::Clip::Image { w, h, rgba } => match clipboard::make_pic(w, h, rgba) {
                Some(pic) => {
                    self.history.push_image(pic);
                    format!("Image {w} × {h}")
                }
                None => "Image too large to keep".to_owned(),
            },
            monitor::Clip::Hidden => "Hidden".to_owned(),
            monitor::Clip::Other => "Files or other data".to_owned(),
        };
        self.show_toast(ToastIcon::Clipboard, "Copied", body);
    }

    /// Watches an uninstaller we started until its registry entry is gone, then looks for leftovers.
    fn poll_uninstall(&mut self) {
        let Some((app, started)) = &self.pending else { return };
        if apps::installed(app) {
            if started.elapsed() > Duration::from_secs(900) {
                self.pending = None;
                self.save_record();
            }
            return;
        }
        let Some((app, _)) = self.pending.take() else { return };
        let found = apps::leftovers(&app);
        let body = if found.is_empty() { "No leftovers found".to_owned() } else { format!("{} leftover folder(s) found", found.len()) };
        self.leftovers = Some(found).filter(|f| !f.is_empty());
        self.leftover_name = app.name.clone();
        self.save_record();
        self.apps = None;
        self.show_toast(ToastIcon::Apps, &format!("{} removed", shorten(&app.name, 22)), body);
    }

    /// Windows settings every few seconds; the keyboard every tick, because a Caps Lock toast has to feel immediate.
    fn poll_system(&mut self) {
        if self.sys_at.elapsed() > Duration::from_secs(5) {
            self.sys_at = Instant::now();
            self.h24 = system::use_24h();
            self.reduce_motion = system::reduced_motion();
            self.poll_router();
            if self.settings.device_toasts {
                self.poll_devices();
            }
        }
        if self.settings.key_toasts {
            self.poll_keys();
        }
    }

    /// Keeps the router running while an output is chosen: starts it, and starts it again when it failed because the
    /// output was gone (headphones unplugged) and is back.
    fn poll_router(&mut self) {
        self.route_devices = system::render_devices();
        let id = self.settings.route_to.clone();
        if id.is_empty() {
            self.router = None;
        } else if self.router.as_ref().is_none_or(|r| matches!(r.status(), router::Status::Failed(_))) && self.route_devices.iter().any(|(d, _)| *d == id) {
            self.router = None;
            self.router = Some(router::Router::start(&id));
        }
    }

    fn poll_keys(&mut self) {
        let caps = system::caps_lock();
        if self.caps.is_some_and(|c| c != caps) {
            self.show_toast(ToastIcon::Keyboard, if caps { "Caps Lock on" } else { "Caps Lock off" }, "Keyboard".to_owned());
        }
        self.caps = Some(caps);
        if let Some(lang) = system::keyboard_language() {
            if self.lang.as_ref().is_some_and(|prev| *prev != lang) {
                self.show_toast(ToastIcon::Keyboard, "Keyboard language", lang.clone());
            }
            self.lang = Some(lang);
        }
    }

    fn poll_devices(&mut self) {
        if self.net.is_none() {
            self.net = system::Network::new();
        }
        if let Some(online) = self.net.as_ref().and_then(|n| n.online()) {
            if self.online.is_some_and(|prev| prev != online) {
                let (icon, title) = if online { (ToastIcon::Online, "Back online") } else { (ToastIcon::Offline, "Connection lost") };
                self.show_toast(icon, title, "Internet".to_owned());
            }
            self.online = Some(online);
        }
        if let Some((id, name)) = system::audio_output() {
            if self.output.as_ref().is_some_and(|prev| *prev != id) {
                self.show_toast(ToastIcon::Volume, "Audio output", shorten(&name, 36));
            }
            self.output = Some(id);
        }
    }

    fn poll_reminders(&mut self) {
        for r in self.reminders.take_due(Local::now().timestamp()) {
            self.show_toast(ToastIcon::Timer, &r.text.chars().take(40).collect::<String>(), "Reminder. Type snooze for 10 more minutes".to_owned());
            if let Some(t) = &mut self.toast {
                t.until = Instant::now() + Duration::from_secs(10);
            }
            monitor::beep();
            self.last_fired = Some(r);
        }
    }

    fn poll_focus(&mut self) {
        let Some(ended) = self.focus.tick(Instant::now()) else { return };
        let (title, body) = match (ended, self.focus.rounds()) {
            (focus::Phase::Focus, true) => ("Focus complete", format!("Break time, {} min", self.focus.total().as_secs() / 60)),
            (focus::Phase::Focus, false) => ("Focus complete", "Time for a short break".to_owned()),
            _ => ("Break over", "Back to focus".to_owned()),
        };
        self.show_toast(ToastIcon::Timer, title, body);
        if let Some(t) = &mut self.toast {
            t.until = Instant::now() + Duration::from_secs(8);
        }
        monitor::beep();
    }

    /// Starts reading the text in a picture. The result is picked up by `poll_ocr`.
    pub(crate) fn read_picture(&mut self, w: u32, h: u32, rgba: Vec<u8>) {
        if self.ocr.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.ocr = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(ocr::recognize(w, h, rgba));
        });
        self.show_toast(ToastIcon::Clipboard, "Reading the picture", "One moment".to_owned());
    }

    /// Puts the text Windows read from a picture on the clipboard and says so.
    fn poll_ocr(&mut self) {
        let Some(rx) = &self.ocr else { return };
        let Ok(result) = rx.try_recv() else { return };
        self.ocr = None;
        match result {
            Ok(text) if !text.trim().is_empty() => {
                if let Ok(mut c) = arboard::Clipboard::new() {
                    let _ = c.set_text(text.clone());
                }
                self.show_toast(ToastIcon::Clipboard, "Text copied", shorten(&clipboard::preview(&text, 60), 40));
            }
            Ok(_) => self.show_toast(ToastIcon::Clipboard, "No text found", "Nothing readable in that picture".to_owned()),
            Err(e) => self.show_toast(ToastIcon::Clipboard, "Could not read the picture", shorten(&e, 44)),
        }
    }

    /// Shows the toasts the plugins asked for. Of several at once the last one stays on screen; the dock keeps them all.
    fn poll_plugins(&mut self) {
        for (title, body) in self.plugins.take_toasts() {
            self.show_toast(ToastIcon::Apps, &title, body);
        }
    }

    /// Tells when a browser download is done.
    fn poll_downloads(&mut self) {
        for name in self.downloads.take_finished() {
            self.show_toast(ToastIcon::Download, "Download finished", shorten(&name, 40));
        }
    }

    /// Tells once when a Claude Code session that was working is done or waits for you.
    fn poll_agents(&mut self) {
        use agents::Status;
        let now = self.agents.sessions();
        let mut news = Vec::new();
        for s in &now {
            match (self.agents_seen.insert(s.id.clone(), s.status), s.status) {
                (Some(Status::Working), Status::Done) => news.push(("Claude is done", s)),
                (Some(Status::Working), Status::Waiting) => news.push(("Claude needs you", s)),
                _ => {}
            }
        }
        self.agents_seen.retain(|id, _| now.iter().any(|s| &s.id == id));
        for (title, s) in news {
            self.show_toast(ToastIcon::Agent, title, shorten(&s.project, 36));
        }
    }

    fn poll_battery(&mut self) {
        if !self.monitor.refresh(self.settings.privacy_dots) {
            return;
        }
        let (battery, charging) = (self.monitor.stats.battery, self.monitor.stats.charging);
        let Some(b) = battery else { return };
        if self.prev_charging.is_some_and(|p| p != charging) {
            self.show_toast(ToastIcon::Battery, if charging { "Charging" } else { "On battery" }, format!("{b}%"));
        }
        if b <= 15 && !charging && !self.low_warned {
            self.low_warned = true;
            self.show_toast(ToastIcon::BatteryLow, "Battery low", format!("{b}% remaining"));
        } else if b > 20 || charging {
            self.low_warned = false;
        }
        self.prev_charging = Some(charging);
    }

    /// Scroll and middle-click while the notch is open.
    fn gestures(&mut self, hover: Option<egui::Pos2>, scroll: Vec2, middle: bool) {
        if middle && self.tab == Tab::Media {
            self.media.send(media::Cmd::Toggle);
        }
        // scroll over the tab row switches pages; elsewhere it scrolls the page content
        let in_top = hover.is_some_and(|p| p.y < 34.0);
        if in_top {
            self.tab_scroll += scroll.y;
            if self.tab_scroll.abs() > 40.0 {
                let i = MAIN_TABS.iter().position(|t| *t == self.tab).unwrap_or(0) as i32;
                let ni = (i + if self.tab_scroll < 0.0 { 1 } else { -1 }).clamp(0, MAIN_TABS.len() as i32 - 1);
                self.tab = MAIN_TABS[ni as usize];
                self.tab_scroll = 0.0;
            }
        } else if self.tab == Tab::Media {
            self.swipe += scroll.x;
            if self.swipe.abs() > 90.0 {
                self.media.send(if self.swipe < 0.0 { media::Cmd::Next } else { media::Cmd::Prev });
                self.swipe = 0.0;
            }
        } else {
            let step = if scroll.y.abs() > 8.0 { scroll.y.signum() as i32 } else { 0 };
            let bump = |v: &mut usize, max: usize| *v = (*v as i32 - step).clamp(0, max as i32) as usize;
            if step != 0 && self.tab == Tab::Shelf {
                bump(&mut self.shelf_scroll, self.shelf.len().saturating_sub(5));
            }
            if step != 0 && self.tab == Tab::Apps {
                bump(&mut self.apps_scroll, self.apps_n.saturating_sub(3));
            }
            if step != 0 && self.tab == Tab::Timer {
                self.focus.adjust(step as i64 * 60);
            }
            if step != 0 && self.tab == Tab::Tasks {
                bump(&mut self.tasks_scroll, self.reminders.list().len().saturating_sub(3));
            }
            if step != 0 && self.tab == Tab::Clipboard {
                // three rows a notch: this list is long
                let n = self.history.items().len();
                (0..3).for_each(|_| bump(&mut self.clip_scroll, n.saturating_sub(clip_rows(n))));
            }
        }
    }

    /// Springs the body towards its size for `mode` and keeps the OS window just big enough around it.
    /// Resizing the window every frame tears, so it only changes when a transition starts (grow to the destination
    /// at once) or ends (shrink after the shape settled). Returns the target size and whether the shape still moves.
    fn fit_window(&mut self, ctx: &egui::Context, mode: Mode, dt: f32) -> (Vec2, bool) {
        let target = match mode {
            Mode::Spot => vec2(SPOT_W, 52.0 + if self.spot.hits.is_empty() { 0.0 } else { 8.0 + 40.0 * self.spot.hits.len() as f32 }),
            Mode::Open => vec2(
                OPEN_W,
                if self.tab == Tab::Controls {
                    CONTROLS_H
                } else if self.tab == Tab::Mixer {
                    MIXER_H
                } else if self.tab == Tab::Stats {
                    STATS_H
                } else if self.tab == Tab::Clipboard {
                    clip_h(self.history.items().len())
                } else if self.tab == Tab::Settings && self.settings_page == 0 {
                    SETTINGS_GENERAL_H
                } else if self.tab == Tab::Settings && self.settings_page == 3 {
                    SETTINGS_DOCK_H
                } else if self.tab == Tab::Clock && month_rows(Local::now().date_naive()) > 5 {
                    OPEN_H + 14.0
                } else {
                    OPEN_H
                },
            ),
            Mode::Toast => TOAST,
            Mode::Compact if self.settings.minimal => MINIMAL,
            Mode::Compact => {
                let base = PILL_W + if self.dots_active() { 30.0 } else { 0.0 } + if self.settings.readings { READINGS_W } else { 0.0 };
                let lyric = self.lyric_w.get();
                if lyric > 0.0 { vec2(lyric.max(base), PILL_H + self.lyric_h.get().max(LYRIC_EXTRA_H)) } else { vec2(base, PILL_H) }
            }
        };
        self.w.step(target.x, dt);
        self.h.step(target.y, dt);
        if self.reduce_motion {
            self.w.snap(target.x);
            self.h.snap(target.y);
        }
        let shape_moving = !self.w.settled(target.x) || !self.h.settled(target.y);
        let win_h = if mode == Mode::Compact && self.settings.minimal { MINIMAL_WIN_H } else { target.y };
        // whole physical pixels, or fractional display scaling clips the body by a pixel
        let ppp = ctx.pixels_per_point();
        let snap = |v: f32| (v * ppp).ceil() / ppp;
        let want = vec2(snap(target.x + 2.0 * EAR), snap(win_h));
        let win = if shape_moving { self.win.max(want) } else { want };
        // Spotlight floats at 22% of the screen height like macOS; everything else hangs from the top edge.
        let monitor = ctx.input(|i| i.viewport().monitor_size);
        let top = if mode == Mode::Spot { monitor.map_or(0.0, |m| (m.y * 0.22).round()) } else { 0.0 };
        if win != self.win || top != self.last_top {
            self.win = win;
            self.last_top = top;
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(win));
            if let Some(mon) = monitor {
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos2(((mon.x - win.x) / 2.0).round(), top)));
            }
        }
        (target, shape_moving)
    }

    /// Checks shortly after launch and then daily, if allowed; tells the user once about a new version.
    fn poll_update(&mut self, ctx: &egui::Context) {
        if self.updater.restart_due() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        let due = match self.update_at {
            None => self.launched.elapsed() > Duration::from_secs(20),
            // a failed check (offline, GitHub down) is tried again after an hour instead of a day
            Some(t) => t.elapsed() > Duration::from_secs(if matches!(self.updater.status(), update::Status::Failed(_)) { 3600 } else { 24 * 3600 }),
        };
        if self.settings.auto_update && due {
            self.update_at = Some(Instant::now());
            self.updater.check();
        }
        match self.updater.status() {
            update::Status::Available(r) if self.update_announced.as_deref() != Some(&r.version) => {
                self.show_toast(ToastIcon::Apps, &format!("Camel {} is available", r.version), "Settings or the update command installs it".to_owned());
                self.update_announced = Some(r.version);
                self.update_asked = false;
            }
            update::Status::UpToDate if self.update_asked => {
                self.update_asked = false;
                self.show_toast(ToastIcon::Apps, "Camel is up to date", format!("Version {}", update::VERSION));
            }
            update::Status::Failed(e) if self.update_asked => {
                self.update_asked = false;
                self.show_toast(ToastIcon::Apps, "Update failed", e);
            }
            _ => {}
        }
    }

    /// The Update button and the `update` command: install what was found, otherwise look again.
    pub(crate) fn update_action(&mut self) {
        match self.updater.status() {
            update::Status::Available(r) => {
                self.show_toast(ToastIcon::Apps, &format!("Installing Camel {}", r.version), "Camel restarts when it is done".to_owned());
                self.updater.install();
            }
            update::Status::Checking | update::Status::Installing => {}
            _ => {
                self.update_asked = true;
                self.updater.check();
                self.show_toast(ToastIcon::Apps, "Checking for updates", format!("Version {}", update::VERSION));
            }
        }
    }

    /// Says which app the media page now follows when it changes, for example after a click on the album art.
    fn note_player(&mut self, source: &str) {
        if source != self.source {
            if !self.source.is_empty() && !source.is_empty() {
                self.show_toast(ToastIcon::Volume, "Now playing from", source.to_owned());
            }
            self.source = source.to_owned();
        }
    }

    /// Does what a change of page needs once: restarts the fade, and drops what the old page loaded. It runs again just
    /// before a page is drawn, so a click in the tab bar starts the fade in that same frame; without that the new page
    /// shows at full strength for one frame, then dips to nothing and fades in.
    pub(crate) fn sync_tab(&mut self) {
        if self.tab == self.prev_tab {
            return;
        }
        self.prev_tab = self.tab;
        if let Some(g) = group_of(self.tab) {
            self.group_last[g] = self.tab;
        }
        self.tab_at = Instant::now();
        self.reset_clipboard_page();
        if self.tab != Tab::Clipboard {
            self.clip_opened = None;
        }
        (self.apps, self.startups, self.apps_scroll, self.timer_edit) = (None, None, 0, None);
        if self.tab == Tab::Settings {
            self.settings.autostart = settings::autostart_enabled();
        }
        if self.tab != Tab::Controls {
            self.radios.unwatch();
        }
    }

    /// The text `diagnostics` copies. It names devices and apps, so it is shown to nobody until the user pastes it.
    fn diagnostics(&self) -> String {
        let output = system::audio_output().map_or_else(|| "none".to_owned(), |(_, name)| name);
        let sessions: Vec<(String, usize, f32, bool)> = mixer::Mixer::new()
            .map(|m| m.apps.iter().map(|a| (a.name.clone(), channels::channel_of(&a.name, &self.settings.channel_overrides), a.level, a.muted)).collect())
            .unwrap_or_default();
        let refs: Vec<(&str, usize, f32, bool)> = sessions.iter().map(|(n, c, l, m)| (n.as_str(), *c, *l, *m)).collect();
        let os = sysinfo::System::long_os_version().unwrap_or_default();
        channels::report(update::VERSION, &os, &output, &refs, self.settings.channel_overrides.len())
    }

    fn mode_alpha(&self) -> f32 {
        ((self.mode_at.elapsed().as_secs_f32() - 0.06) / 0.15).clamp(0.0, 1.0)
    }
}

impl crate::gui::window::App for Notch {
    /// Runs while the window is hidden too, unlike `ui`.
    fn logic(&mut self, ctx: &egui::Context) {
        ctx.request_repaint_after(Duration::from_millis(250));
        // before anything can bring Camel to the front
        self.last_app = paste::Target::in_front().or(self.last_app);
        self.poll_window(ctx);
        self.poll_hotkey(ctx);
        self.poll_tray(ctx);
        self.poll_volume();
        self.poll_clipboard();
        self.poll_uninstall();
        self.poll_focus();
        self.poll_battery();
        self.poll_system();
        self.poll_reminders();
        self.poll_update(ctx);
        self.poll_agents();
        self.poll_downloads();
        self.poll_plugins();
        self.poll_ocr();
        // after the clipboard, so its "Copied" does not replace the reason a paste did not happen
        self.poll_paste();
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let now = Instant::now();
        let dt = now.duration_since(self.last_frame).as_secs_f32();
        self.last_frame = now;
        let m = self.media.state();
        self.sync_art(&ctx, &m.art);
        self.sync_logo(&ctx, &m.logo);
        self.note_player(&m.source);
        if self.toast.as_ref().is_some_and(|t| t.until < now) {
            self.toast = None;
        }

        let (hover, hovered_files, dropped, scroll, middle, focused) = ctx.input(|i| {
            (
                i.pointer.hover_pos(),
                i.raw.hovered_files.len(),
                i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect::<Vec<_>>(),
                i.smooth_scroll_delta,
                i.pointer.button_clicked(egui::PointerButton::Middle),
                i.viewport().focused,
            )
        });
        // the window can be larger than the shape mid-transition; transparent margins do not count as hover
        let slack = if self.settings.minimal && self.mode == Mode::Compact { MINIMAL_WIN_H } else { 2.0 };
        let hover = hover.filter(|p| self.shape.expand2(vec2(EAR, slack)).contains(*p));
        if hover.is_some() {
            self.last_hover = now;
        }
        let near = now.duration_since(self.last_hover) < Duration::from_millis(250);
        if hover.is_none() && !near {
            self.pinned = false;
        }
        if !self.settings.hover_expand && self.mode == Mode::Compact && ctx.input(|i| i.pointer.primary_clicked()) {
            self.pinned = true;
        }
        if hovered_files > 0 {
            self.tab = Tab::Shelf;
            self.last_hover = now;
        }
        if !dropped.is_empty() {
            self.tab = Tab::Shelf;
            self.last_hover = now;
            for p in dropped {
                if !self.shelf.contains(&p) {
                    self.shelf.push(p);
                }
            }
        }

        let want_open = (near && (self.settings.hover_expand || self.pinned)) || hovered_files > 0 || now < self.force_open_until || self.clip_opened.is_some();
        let mode = if self.spot.open {
            Mode::Spot
        } else if want_open {
            Mode::Open
        } else if self.toast.is_some() {
            Mode::Toast
        } else {
            Mode::Compact
        };
        if mode != self.mode {
            self.prev_mode = self.mode;
            self.mode = mode;
            if self.prev_mode == Mode::Open {
                self.reset_clipboard_page();
            }
            self.mode_at = now;
        }

        if mode == Mode::Open {
            self.gestures(hover, scroll, middle);
        }
        if mode == Mode::Spot && focused == Some(false) && self.spot.opened_at.is_some_and(|t| t.elapsed() > Duration::from_millis(400)) {
            self.spot.open = false;
        }
        if focused == Some(false) && self.clip_opened.is_some_and(|t| t.elapsed() > Duration::from_millis(400)) {
            self.clip_opened = None;
        }

        let (target, shape_moving) = self.fit_window(&ctx, mode, dt);
        if mode == Mode::Open {
            self.open_size = target;
        }

        self.sync_tab();
        let fading = self.tab_at.elapsed() < Duration::from_millis(200);
        let moving = shape_moving || fading;
        // 30 fps is plenty for the equalizer and progress bar; full rate only while something springs
        let wake = if moving {
            0 // next vsync: paced by the display, not by a timer
        } else if m.playing {
            33
        } else if self.focus.running() || (mode == Mode::Open && matches!(self.tab, Tab::Clock | Tab::Timer)) {
            250
        } else {
            1000
        };
        if wake == 0 {
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after(Duration::from_millis(wake));
        }

        if mode == Mode::Compact && !moving && self.trim_at.elapsed() > Duration::from_secs(30) {
            self.trim_at = now;
            monitor::trim_memory();
        }

        'panel: {
            // the shape springs around the window centre; content keeps its final layout and is clipped to the shape
            let win_rect = ui.max_rect();
            let (w, h) = (self.w.x.max(40.0), self.h.x.max(20.0));
            let body = Rect::from_min_size(pos2(win_rect.center().x - w / 2.0, win_rect.top()), vec2(w, h));
            self.shape = body;
            let rect = Rect::from_min_size(pos2((win_rect.center().x - target.x / 2.0).round(), win_rect.top()), target);
            if mode == Mode::Spot {
                let r = body.shrink(0.5);
                ui.painter().rect_filled(r, 20.0, Color32::from_rgb(28, 28, 30));
                ui.painter().rect_stroke(r, 20.0, Stroke::new(1.0, fill(30)), StrokeKind::Inside);
            } else {
                let k = ((h - PILL_H) / 120.0).clamp(0.0, 1.0);
                ui::notch_shape(ui.painter(), body, (6.0 + 13.0 * k).min(h * 0.5), (14.0 + 10.0 * k).min(h));
            }
            ui.set_clip_rect(body.intersect(ui.clip_rect()));

            // Leaving the open panel: its content fades out while the shape is still shrinking. Cutting it at once left a
            // big empty black box for a moment.
            if self.prev_mode == Mode::Open && !matches!(mode, Mode::Open | Mode::Spot) {
                let out = 1.0 - (self.mode_at.elapsed().as_secs_f32() / 0.12).clamp(0.0, 1.0);
                if out > 0.0 {
                    let open = Rect::from_min_size(pos2((win_rect.center().x - self.open_size.x / 2.0).round(), win_rect.top()), self.open_size);
                    self.draw_open(ui, open, &m, out);
                }
            }
            let a = self.mode_alpha();
            if a == 0.0 {
                break 'panel;
            }
            match mode {
                Mode::Compact => self.draw_compact(ui, rect, &m, a),
                Mode::Toast => self.draw_toast(ui, rect, a),
                Mode::Open => self.draw_open(ui, rect, &m, a),
                Mode::Spot => self.draw_spotlight(ui, rect, a),
            }
        }
    }
}
