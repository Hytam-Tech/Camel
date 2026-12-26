//! The `Notch` app state and the frame loop.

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

pub(crate) const GROUPS: [(&str, &[Tab]); 4] = [
    ("Media", &[Tab::Media, Tab::Mixer, Tab::Plugins]),
    ("Time", &[Tab::Clock, Tab::Timer, Tab::Tasks]),
    ("Work", &[Tab::Shelf, Tab::Clipboard, Tab::Agents]),
    ("System", &[Tab::Controls, Tab::Stats, Tab::Apps]),
];

pub(crate) fn group_of(t: Tab) -> Option<usize> {
    GROUPS.iter().position(|(_, pages)| pages.contains(&t))
}

/// How long the content of the mode before stays while it fades.
const FADE_OUT: Duration = Duration::from_millis(120);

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
    /// A 0..1 bar under the title.
    level: Option<f32>,
}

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
    /// Row that asked for a second Enter.
    armed: Option<usize>,
    rates_version: u32,
}

/// The file, and its icon's size and RGBA pixels (None when Windows has none).
type IconReply = (PathBuf, Option<([usize; 2], Vec<u8>)>);

pub(crate) struct Notch {
    media: media::Handle,
    monitor: monitor::Monitor,
    settings: Settings,
    tab: Tab,
    prev_tab: Tab,
    tab_at: Instant,
    settings_page: usize,
    group_last: [Tab; 4],
    w: Spring,
    h: Spring,
    /// Only changes when a transition starts or ends, never per frame.
    win: Vec2,
    last_top: f32,
    shape: Rect,
    trim_at: Instant,
    mode: Mode,
    /// The mode before the last change and its size: its content fades out over the changing shape.
    prev_mode: Mode,
    prev_size: Vec2,
    /// The current mode's size.
    size: Vec2,
    /// The part of the window that is drawn.
    region: Vec2,
    mode_at: Instant,
    last_hover: Instant,
    pinned: bool,
    hidden: bool,
    topmost_at: Instant,
    art_tex: Option<(Arc<media::Art>, egui::TextureHandle, Color32)>,
    logo_tex: Option<(Arc<media::Art>, egui::TextureHandle)>,
    mixer: Option<mixer::Mixer>,
    mixer_at: Instant,
    /// An app being dragged to another mixer channel: its key and the name to show.
    mixer_drag: Option<(String, String)>,
    shelf: Vec<PathBuf>,
    shelf_scroll: usize,
    history: clipboard::History,
    /// By picture id.
    clip_thumbs: std::collections::HashMap<u64, egui::TextureHandle>,
    clip_scroll: usize,
    clip_query: String,
    /// Counted in the filtered list.
    clip_sel: usize,
    /// When the hotkey opened the clipboard page, which then stays open without the pointer.
    clip_opened: Option<Instant>,
    /// The last window in front that is not Camel's: where a picked item is pasted.
    last_app: Option<paste::Target>,
    paste: Option<paste::Paste>,
    focus: focus::Focus,
    /// The text typed, and whether the field was just opened (it takes focus once).
    timer_edit: Option<(String, bool)>,
    apps: Option<Vec<apps::App>>,
    startups: Option<Vec<apps::Startup>>,
    /// The two lists are read again; the old ones stay up until then.
    apps_stale: bool,
    apps_rx: Option<std::sync::mpsc::Receiver<(Vec<apps::App>, Vec<apps::Startup>)>>,
    /// Set while the task scheduler is asked or told: whether autostart is on, and whether a change failed.
    autostart_rx: Option<std::sync::mpsc::Receiver<(bool, bool)>>,
    apps_startup: bool,
    can_admin: bool,
    apps_query: String,
    apps_scroll: usize,
    apps_n: usize,
    pending: Option<(apps::App, Instant)>,
    leftovers: Option<Vec<PathBuf>>,
    leftover_name: String,
    /// The next Clean up deletes what was locked for good at restart.
    leftovers_locked: bool,
    toast: Option<Toast>,
    clip_seq: u32,
    prev_charging: Option<bool>,
    low_warned: bool,
    spot: Spot,
    /// `None` = extraction failed, not tried again.
    spot_icons: std::collections::HashMap<PathBuf, Option<egui::TextureHandle>>,
    spot_icons_asked: std::collections::HashSet<PathBuf>,
    spot_icon_tx: std::sync::mpsc::Sender<IconReply>,
    spot_icon_rx: std::sync::mpsc::Receiver<IconReply>,
    hotkey: Option<Hotkeys>,
    tray: Tray,
    h24: bool,
    reduce_motion: bool,
    sys_at: Instant,
    caps: Option<bool>,
    lang: Option<String>,
    net: Option<system::Network>,
    online: Option<bool>,
    output: Option<String>,
    awake: bool,
    master: Option<mixer::Master>,
    master_at: Instant,
    last_vol: Option<(f32, bool)>,
    force_open_until: Instant,
    last_frame: Instant,
    swipe: f32,
    tab_scroll: f32,
    lyrics_view: bool,
    lyric_pos: f32,
    /// Set while drawing, 0 without a lyric line.
    lyric_w: std::cell::Cell<f32>,
    lyric_h: std::cell::Cell<f32>,
    /// (width, height, when it last had to grow), and the line last shown with when it appeared.
    lyric_hold: std::cell::Cell<(f32, f32, Instant)>,
    lyric_last: std::cell::RefCell<(String, String, Instant)>,
    /// Seconds the lyrics are ahead of the player, and for which track.
    updater: update::Updater,
    pub(crate) router: Option<router::Router>,
    pub(crate) route_devices: Vec<(String, String)>,
    weather: weather::Service,
    /// The state each session had last time, so a change is announced once.
    agents: agents::Service,
    downloads: downloads::Service,
    plugins: plugins::Service,
    ocr: Option<std::sync::mpsc::Receiver<Result<String, String>>>,
    agents_seen: std::collections::HashMap<String, agents::Status>,
    radios: radios::Radios,
    controls_at: Instant,
    mic_muted: Option<bool>,
    speakers_muted: Option<bool>,
    task_input: String,
    tasks_scroll: usize,
    reminders: reminders::Reminders,
    /// For Snooze.
    last_fired: Option<reminders::Reminder>,
    source: String,
    launched: Instant,
    update_at: Option<Instant>,
    /// Its outcome is reported even when nothing is new.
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
        // read now, so the first search has it
        spotlight::index();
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
            // first trim ~2 s after launch
            trim_at: Instant::now() - Duration::from_secs(28),
            mode: Mode::Compact,
            prev_mode: Mode::Compact,
            prev_size: vec2(PILL_W, PILL_H),
            size: vec2(PILL_W, PILL_H),
            region: Vec2::ZERO,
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
            apps_stale: true,
            apps_rx: None,
            autostart_rx: None,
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

    fn run_hit(&mut self, h: &spotlight::Hit) {
        match &h.action {
            Some(a) => self.run_action(a.clone()),
            None if h.kind == spotlight::Kind::Calc => {
                if let Ok(mut c) = arboard::Clipboard::new() {
                    let _ = c.set_text(h.title.clone());
                }
            }
            None => spotlight::open(h),
        }
    }

    fn search_extras(&self) -> spotlight::Extras {
        let text = |s: &clipboard::Slot| if let clipboard::Item::Text(t) = &s.item { Some(t.clone()) } else { None };
        spotlight::Extras { awake: self.awake, reminders: self.reminders.list(), clips: self.history.items().iter().filter_map(text).collect() }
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
            // the volume HUD shows it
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

    /// Risky actions arm the row first and only run on the second Enter or click.
    fn activate(&mut self, i: usize) {
        let Some(h) = self.spot.hits.get(i).cloned() else { return };
        if h.action.as_ref().is_some_and(|a| a.needs_confirm()) && self.spot.armed != Some(i) {
            (self.spot.armed, self.spot.sel) = (Some(i), i);
            return;
        }
        self.run_hit(&h);
        self.spot.open = false;
    }

    fn sync_art(&mut self, ctx: &egui::Context, art: &Option<Arc<media::Art>>, since: Option<Instant>) {
        match (art, &self.art_tex) {
            (Some(a), Some((cur, ..))) if Arc::ptr_eq(a, cur) => {}
            (Some(a), _) => {
                let img = egui::ColorImage::from_rgba_unmultiplied(a.size, &a.rgba);
                let tex = ctx.load_texture("art", img, egui::TextureOptions::LINEAR);
                self.art_tex = Some((a.clone(), tex, accent(a)));
            }
            // a new track's cover comes a moment after its title: the old one stays instead of a blank
            (None, _) if since.is_some_and(|t| t.elapsed() < Duration::from_millis(1500)) => {}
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
        if self.settings.autostart != before.autostart {
            if self.autostart_rx.is_some() {
                // one at a time: two changes could finish in the wrong order
                self.settings.autostart = before.autostart;
            } else {
                let on = self.settings.autostart;
                let (tx, rx) = std::sync::mpsc::channel();
                self.autostart_rx = Some(rx);
                // a failed change leaves the opposite of what was asked, so `on == ok` is what is set now
                std::thread::spawn(move || {
                    let ok = settings::set_autostart(on);
                    tx.send((on == ok, !ok))
                });
            }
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

    /// Gives the keyboard back to the app that had it.
    pub(crate) fn close_clipboard(&mut self) {
        self.clip_opened = None;
        if let Some(app) = self.last_app {
            app.bring_front();
        }
    }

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
        spotlight::index().refresh();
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

    /// The dock follows the settings from here, and its media buttons come back here to the one media service.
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
        // always there, so the panel is not empty when it opens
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
            start: s.dock_start,
            info,
            search: dock_view::wants_search().then(|| self.search_extras()),
        });
        if let Some((tab, find)) = dock_view::take_page() {
            self.tab = tab;
            if let Some(program) = find {
                (self.apps_query, self.apps_startup, self.apps_scroll) = (program, false, 0);
            }
            self.force_open_until = Instant::now() + Duration::from_secs(6);
        }
        for hit in dock_view::take_hits() {
            self.run_hit(&hit);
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

    /// Quiet on the Mixer tab, which has its own sliders.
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
        self.apps_stale = true;
        self.show_toast(ToastIcon::Apps, &format!("{} removed", shorten(&app.name, 22)), body);
    }

    /// The keyboard is read every tick: a Caps Lock toast has to feel immediate.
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

    /// Also starts it again when its output was gone (headphones unplugged) and is back.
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

    /// Of several at once the last one stays on screen; the dock keeps them all.
    fn poll_plugins(&mut self) {
        for (title, body) in self.plugins.take_toasts() {
            self.show_toast(ToastIcon::Apps, &title, body);
        }
    }

    fn poll_downloads(&mut self) {
        for name in self.downloads.take_finished() {
            self.show_toast(ToastIcon::Download, "Download finished", shorten(&name, 40));
        }
    }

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
            let project = shorten(&s.project, 36);
            dock_view::record_agent(title, &project, &s.id);
            self.show_toast(ToastIcon::Agent, title, project);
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

    fn gestures(&mut self, hover: Option<egui::Pos2>, scroll: Vec2, middle: bool) {
        if middle && self.tab == Tab::Media {
            self.media.send(media::Cmd::Toggle);
        }
        // over the tab row, scrolling switches pages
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
                let n = self.history.items().len();
                (0..3).for_each(|_| bump(&mut self.clip_scroll, n.saturating_sub(clip_rows(n))));
            }
        }
    }

    /// The window keeps its size and only its drawn region follows the shape: a resize shows a frame of the old picture in the wrong place.
    /// Returns the target size and whether it moves.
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
                } else if self.tab == Tab::Agents && self.settings.agents {
                    AGENTS_H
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
        // never smaller again, should a screen ever outgrow `WINDOW`
        let win = vec2(snap(WINDOW.x), snap(WINDOW.y)).max(want).max(self.win);
        // Spotlight floats at 22% of the screen height; everything else hangs from the top edge
        let monitor = ctx.input(|i| i.viewport().monitor_size);
        let top = if mode == Mode::Spot { monitor.map_or(0.0, |m| (m.y * 0.22).round()) } else { 0.0 };
        let resized = win != self.win;
        if resized || top != self.last_top {
            self.win = win;
            self.last_top = top;
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(win));
            if let Some(mon) = monitor {
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos2(((mon.x - win.x) / 2.0).round(), top)));
            }
        }
        // both ends of the way while it moves, so the region changes twice a transition and not every frame
        let region = if shape_moving { self.region.max(want) } else { want };
        if resized || region != self.region {
            self.region = region;
            ctx.send_viewport_cmd(egui::ViewportCommand::Region(Rect::from_min_size(pos2((win.x - region.x) / 2.0, 0.0), region)));
        }
        (target, shape_moving)
    }

    fn poll_update(&mut self, ctx: &egui::Context) {
        if self.updater.restart_due() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        let due = match self.update_at {
            None => self.launched.elapsed() > Duration::from_secs(20),
            // a failed check is tried again after an hour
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

    fn note_player(&mut self, source: &str) {
        if source != self.source {
            if !self.source.is_empty() && !source.is_empty() {
                self.show_toast(ToastIcon::Volume, "Now playing from", source.to_owned());
            }
            self.source = source.to_owned();
        }
    }

    /// Also runs just before a page is drawn, or a new page flashes at full strength for one frame before it fades in.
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
        (self.apps_stale, self.apps_scroll, self.timer_edit) = (true, 0, None);
        if self.tab == Tab::Settings && self.autostart_rx.is_none() {
            // on a thread: asking the task scheduler takes longer than a frame of the page change
            let (tx, rx) = std::sync::mpsc::channel();
            self.autostart_rx = Some(rx);
            std::thread::spawn(move || tx.send((settings::autostart_enabled(), false)));
        }
        if self.tab != Tab::Controls {
            self.radios.unwatch();
        }
    }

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
        self.last_app = paste::Target::in_front().or(self.last_app);
        if let Some((on, failed)) = self.autostart_rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            (self.settings.autostart, self.autostart_rx) = (on, None);
            if failed {
                self.settings.save();
                self.show_toast(ToastIcon::Apps, "Could not change autostart", "Run Camel as administrator".to_owned());
            }
        }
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
        // after the clipboard, so "Copied" does not replace the reason a paste failed
        self.poll_paste();
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let now = Instant::now();
        let dt = now.duration_since(self.last_frame).as_secs_f32();
        self.last_frame = now;
        let m = self.media.state();
        self.sync_art(&ctx, &m.art, m.since);
        self.sync_logo(&ctx, &m.logo);
        self.note_player(&m.source);
        if self.toast.as_ref().is_some_and(|t| t.until + FADE_OUT < now) {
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
        // mid-transition the window is larger than the shape; its transparent margin is not hover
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
        } else if self.toast.as_ref().is_some_and(|t| t.until >= now) {
            Mode::Toast
        } else {
            Mode::Compact
        };
        if mode != self.mode {
            self.prev_mode = self.mode;
            self.prev_size = self.size;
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
        self.size = target;

        self.sync_tab();
        let fading = self.tab_at.elapsed() < Duration::from_millis(200);
        let moving = shape_moving || fading;
        // 30 fps is plenty unless something springs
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

        // not while music animates the pill: the pages come back one fault at a time, as a stutter
        if mode == Mode::Compact && !moving && !m.playing && self.trim_at.elapsed() > Duration::from_secs(30) {
            self.trim_at = now;
            monitor::trim_memory();
        }

        'panel: {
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

            // the old content fades out while the shape changes, or an empty black box shows for a moment
            if self.prev_mode != mode && mode != Mode::Spot {
                let out = 1.0 - (self.mode_at.elapsed().as_secs_f32() / FADE_OUT.as_secs_f32()).clamp(0.0, 1.0);
                if out > 0.0 {
                    let old = Rect::from_min_size(pos2((win_rect.center().x - self.prev_size.x / 2.0).round(), win_rect.top()), self.prev_size);
                    match self.prev_mode {
                        Mode::Compact => self.draw_compact(ui, old, &m, out),
                        Mode::Toast => self.draw_toast(ui, old, out),
                        Mode::Open => self.draw_open(ui, old, &m, out),
                        Mode::Spot => {}
                    }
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
