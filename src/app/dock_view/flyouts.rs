//! The dock's own panels, one open at a time above the status cluster: calendar, Camel's notices, sound, Wi-Fi and
//! Bluetooth, the state of the PC, and the other programs' tray icons. What a panel needs (a mixer, the Wi-Fi list, the
//! tray) is started when it opens and dropped when it closes.

use super::*;
use crate::app::pages::clock::month_grid;
use crate::app::{Tab, ToastIcon};
use crate::{channels, radios, system, tray, weather, widgets, wifi};
use chrono::{Datelike as _, Local, Months, NaiveDate};
use gpui_kit::component::badge::Badge;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable as _, Selectable as _};
use gpui_kit::{Entity, FocusHandle, Subscription};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

/// Room above the bar for the tallest panel, in rems, and the most a panel takes of it: its lists scroll past their share.
pub(super) const ROOM: f32 = 31.5;
const PANEL_H: f32 = 30.0;
const PANEL_W: f32 = 20.0;
/// Notices kept; older ones are dropped.
const MAX_NOTICES: usize = 50;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Flyout {
    Calendar,
    Notices,
    Sound,
    Wifi,
    System,
    Tray,
}

/// What the system panel shows, from the monitor the notch already has. The drives and rates are read while it is open.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct Info {
    pub(crate) battery: Option<(u8, bool)>,
    pub(crate) cpu: f32,
    pub(crate) ram: f32,
    /// Used and total, in GiB.
    pub(crate) ram_gb: (f32, f32),
    /// Bytes per second: received, sent, and read or written on the disks. None until a second has been measured.
    pub(crate) rates: Option<(f64, f64, f64)>,
    /// Each drive with its used and total GiB.
    pub(crate) drives: Vec<(String, f32, f32)>,
    pub(crate) weather: Option<weather::Weather>,
}

static WANTS_INFO: AtomicBool = AtomicBool::new(false);

/// Whether the system panel is open, so the notch only does the costlier reads then.
pub(crate) fn wants_info() -> bool {
    WANTS_INFO.load(Ordering::Relaxed)
}

/// The newest entries first, and how many the user has not seen.
struct Log<T> {
    entries: VecDeque<T>,
    unread: usize,
}

impl<T> Log<T> {
    const fn new() -> Self {
        Self { entries: VecDeque::new(), unread: 0 }
    }

    fn push(&mut self, entry: T) {
        self.entries.push_front(entry);
        self.entries.truncate(MAX_NOTICES);
        self.unread = (self.unread + 1).min(self.entries.len());
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.unread = 0;
    }
}

struct Notice {
    icon: ToastIcon,
    title: String,
    body: String,
    at: chrono::DateTime<Local>,
}

/// Where a click on a notice leads.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Source {
    Page(Tab),
    Panel(Flyout),
    Downloads,
}

/// Where a notice came from, told by its icon and, where several places share one, by its words.
fn source(icon: ToastIcon, title: &str, body: &str) -> Source {
    match icon {
        ToastIcon::Download => Source::Downloads,
        ToastIcon::Agent => Source::Page(Tab::Agents),
        ToastIcon::Timer if title.contains("Reminder") || body.starts_with("Reminder") || title == "Ticked off" => Source::Page(Tab::Tasks),
        ToastIcon::Timer => Source::Page(Tab::Timer),
        ToastIcon::Apps if title.contains("Camel") || title.contains("pdate") || title.contains("autostart") => Source::Page(Tab::Settings),
        ToastIcon::Apps => Source::Page(Tab::Apps),
        ToastIcon::Volume if title == "Now playing from" => Source::Page(Tab::Media),
        ToastIcon::Volume => Source::Panel(Flyout::Sound),
        ToastIcon::Battery | ToastIcon::BatteryLow => Source::Panel(Flyout::System),
        ToastIcon::Online if title == "Weather city" => Source::Page(Tab::Clock),
        ToastIcon::Online | ToastIcon::Offline => Source::Panel(Flyout::Wifi),
        // copied text and key presses are not logged
        ToastIcon::Awake | ToastIcon::Clipboard | ToastIcon::Keyboard => Source::Page(Tab::Controls),
    }
}

/// Pages a click on a notice asked for, for the notch to open.
static PAGES: Mutex<Vec<Tab>> = Mutex::new(Vec::new());

pub(in crate::app) fn take_page() -> Option<Tab> {
    PAGES.lock().unwrap_or_else(PoisonError::into_inner).drain(..).next_back()
}

/// Camel's notices since it started. In memory only.
static NOTICES: Mutex<Log<Notice>> = Mutex::new(Log::new());

/// Keeps a toast for the notification panel. Key presses and copied text are left out: they would push out what matters,
/// and copied text must not outlive the clipboard history the user can clear or switch off.
pub(in crate::app) fn record(icon: ToastIcon, title: &str, body: &str) {
    if matches!(icon, ToastIcon::Keyboard | ToastIcon::Clipboard) {
        return;
    }
    let notice = Notice { icon, title: title.to_owned(), body: body.to_owned(), at: Local::now() };
    NOTICES.lock().unwrap_or_else(PoisonError::into_inner).push(notice);
}

/// The panels' part of the dock's state.
pub(super) struct Panels {
    pub(super) open: Option<Flyout>,
    /// Where the open panel was painted; empty until it has been.
    pub(super) rect: Rc<Cell<Bounds<Pixels>>>,
    pub(super) focus: FocusHandle,
    /// The window in front when last looked: another one coming forward closes the panel.
    front: isize,
    pub(super) unread: usize,
    /// The first of the month the calendar shows, and the weekday its rows start on (Monday = 0).
    month: NaiveDate,
    week_start: u32,
    mixer: Option<mixer::Mixer>,
    /// Name of each output, and whether it is the default one.
    outputs: Vec<(String, bool)>,
    /// A slider per app name, and the master's under `None`.
    sliders: Vec<(Option<String>, Entity<SliderState>, Subscription)>,
    /// When a slider last moved under the pointer: it is not moved from outside at the same time.
    slid: Instant,
    wifi: Option<wifi::Service>,
    networks: Option<wifi::Snapshot>,
    radios: Option<radios::Radios>,
    radio: radios::Snapshot,
    /// The tray icons and their pictures as last drawn, and which revision of them that is.
    tray: Vec<(tray::Icon, Option<Arc<RenderImage>>)>,
    tray_seen: u64,
}

impl Panels {
    pub(super) fn new(focus: FocusHandle) -> Self {
        Self {
            open: None,
            rect: Rc::new(Cell::new(Bounds::default())),
            focus,
            front: 0,
            unread: 0,
            month: Local::now().date_naive(),
            week_start: 0,
            mixer: None,
            outputs: Vec::new(),
            sliders: Vec::new(),
            slid: Instant::now(),
            wifi: None,
            networks: None,
            radios: None,
            radio: radios::Snapshot::default(),
            tray: Vec::new(),
            tray_seen: 0,
        }
    }
}

/// The month as six weeks of seven days, so the panel keeps its height from month to month. `first` is the weekday of the
/// 1st and `week_start` the one the rows begin with, both Monday = 0.
fn month_cells(first: u32, days: u32, week_start: u32) -> [Option<u32>; 42] {
    let lead = (first + 7 - week_start % 7) % 7;
    std::array::from_fn(|i| (i as u32 + 1).checked_sub(lead).filter(|d| (1..=days).contains(d)))
}

pub(super) fn volume_glyph(level: f32, muted: bool) -> Glyph {
    match level {
        _ if muted || level <= 0.0 => Glyph::VolumeX,
        l if l < 0.34 => Glyph::Volume,
        l if l < 0.67 => Glyph::Volume1,
        _ => Glyph::Volume2,
    }
}

pub(super) fn battery_glyph(pct: u8, charging: bool) -> Glyph {
    match pct {
        _ if charging => Glyph::BatteryCharging,
        0..=15 => Glyph::BatteryWarning,
        16..=40 => Glyph::BatteryLow,
        41..=75 => Glyph::BatteryMedium,
        _ => Glyph::BatteryFull,
    }
}

fn signal_glyph(signal: u8) -> Glyph {
    match wifi::bars(signal) {
        0 => Glyph::WifiZero,
        1 => Glyph::WifiLow,
        2 => Glyph::WifiHigh,
        _ => Glyph::Wifi,
    }
}

fn notice_glyph(icon: ToastIcon) -> Glyph {
    match icon {
        ToastIcon::Clipboard | ToastIcon::Keyboard | ToastIcon::Apps => Glyph::Info,
        ToastIcon::Awake => Glyph::Sun,
        ToastIcon::Volume => Glyph::Volume2,
        ToastIcon::Timer => Glyph::Timer,
        ToastIcon::Battery => Glyph::BatteryCharging,
        ToastIcon::BatteryLow => Glyph::BatteryWarning,
        ToastIcon::Online => Glyph::Wifi,
        ToastIcon::Offline => Glyph::WifiOff,
        ToastIcon::Agent => Glyph::Bot,
        ToastIcon::Download => Glyph::Download,
    }
}

impl DockView {
    pub(super) fn toggle_flyout(&mut self, which: Flyout, window: &mut Window, cx: &mut Context<Self>) {
        if self.panels.open == Some(which) {
            self.dismiss_flyout(cx);
        } else {
            self.open_flyout(which, window, cx);
        }
    }

    /// Only for input handlers: bringing the window forward from elsewhere would re-enter GPUI while it is borrowed.
    fn open_flyout(&mut self, which: Flyout, window: &mut Window, cx: &mut Context<Self>) {
        // DWM would draw the live previews over the panel
        self.close_preview();
        self.close_flyout();
        let p = &mut self.panels;
        p.open = Some(which);
        match which {
            Flyout::Calendar => (p.month, p.week_start) = (Local::now().date_naive(), system::first_weekday()),
            Flyout::Notices => {}
            Flyout::Sound => self.read_sound(window, cx),
            Flyout::Wifi => {
                p.wifi = Some(wifi::Service::spawn());
                let radios = p.radios.get_or_insert_with(radios::Radios::spawn);
                radios.watch();
                p.radio = radios.state();
            }
            Flyout::System => WANTS_INFO.store(true, Ordering::Relaxed),
            Flyout::Tray => drop(self.read_tray(window)),
        }
        // the keyboard comes along, for Escape. Not GPUI's `activate_window`, which types a key to get its way
        window.focus(&self.panels.focus, cx);
        taskbar::bring_front(self.hwnd);
        self.panels.front = taskbar::front();
        cx.notify();
    }

    /// Closes the panel and stops what it was reading.
    pub(super) fn close_flyout(&mut self) {
        let p = &mut self.panels;
        p.open = None;
        p.rect.set(Bounds::default());
        (p.mixer, p.wifi, p.networks) = (None, None, None);
        p.sliders.clear();
        if let Some(r) = &p.radios {
            r.unwatch();
        }
        WANTS_INFO.store(false, Ordering::Relaxed);
    }

    /// Closes the panel at the user's request, and gives the keyboard back to the window they were in.
    pub(super) fn dismiss_flyout(&mut self, cx: &mut Context<Self>) {
        self.close_flyout();
        if taskbar::front() == self.hwnd {
            taskbar::bring_front(self.foreground);
        }
        cx.notify();
    }

    /// Follows the open panel's data, and closes it once another window comes forward. Returns whether to draw again.
    pub(super) fn tick_flyout(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // started with the dock, so their state is known when the panel opens; they only look again while it is
        self.panels.radios.get_or_insert_with(radios::Radios::spawn);
        let open = self.panels.open;
        let mut changed = false;
        {
            let mut log = NOTICES.lock().unwrap_or_else(PoisonError::into_inner);
            if open == Some(Flyout::Notices) && log.unread > 0 {
                log.unread = 0;
                changed = true;
            }
            changed |= log.unread != self.panels.unread;
            self.panels.unread = log.unread;
        }
        let Some(open) = open else { return changed };
        // there is no window in front for a moment while the focus moves
        let front = taskbar::front();
        if front != 0 && front != self.panels.front {
            self.panels.front = front;
            if front != self.hwnd {
                self.close_flyout();
                return true;
            }
        }
        match open {
            Flyout::Sound => {
                if self.ticks.is_multiple_of(5) {
                    self.read_sound(window, cx);
                    changed = true;
                }
            }
            Flyout::Wifi => {
                let p = &mut self.panels;
                let (networks, radio) = (p.wifi.as_ref().map(wifi::Service::state), p.radios.as_ref().map(radios::Radios::state).unwrap_or_default());
                changed |= networks != p.networks || radio != p.radio;
                (p.networks, p.radio) = (networks, radio);
            }
            Flyout::Tray => changed |= self.read_tray(window),
            // these come with the feed and the clock
            Flyout::Calendar | Flyout::Notices | Flyout::System => {}
        }
        changed
    }

    /// Takes over the tray icons if they changed. Returns whether they did.
    fn read_tray(&mut self, window: &mut Window) -> bool {
        let p = &mut self.panels;
        let Some((revision, icons)) = tray::icons_after(p.tray_seen) else { return false };
        p.tray_seen = revision;
        let side = (16.0 * window.scale_factor()).round() as u32;
        let mut old = std::mem::take(&mut p.tray);
        for icon in icons {
            // most icons stay as they are when one of them changes
            let kept = old.iter().position(|(o, _)| o.image == icon.image).map(|i| old.swap_remove(i).1);
            let image = kept.unwrap_or_else(|| render_image(icon.image.clone()?, side));
            p.tray.push((icon, image));
        }
        // an animated icon is a new picture every time, and GPUI keeps each one until it is told
        for image in old.into_iter().filter_map(|(_, image)| image) {
            let _ = window.drop_image(image);
        }
        true
    }

    /// Reads the outputs and the apps that play, and moves the sliders to where they are.
    fn read_sound(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let default = system::audio_output().map(|(id, _)| id);
        let p = &mut self.panels;
        p.outputs = system::render_devices().into_iter().map(|(id, name)| (name, default.as_ref() == Some(&id))).collect();
        // a mixer belongs to one output
        if p.mixer.as_ref().is_some_and(|m| default.as_deref() != Some(m.device_id())) {
            p.mixer = None;
        }
        match &mut p.mixer {
            Some(m) => drop(m.refresh()),
            None => p.mixer = mixer::Mixer::new().ok(),
        }
        let mut levels: Vec<(Option<String>, f32)> = self.volume.iter().map(|(level, _)| (None, *level)).collect();
        levels.extend(self.playing_apps().into_iter().map(|(name, level, _)| (Some(name), level)));
        self.panels.sliders.retain(|(key, ..)| levels.iter().any(|(k, _)| k == key));
        for (key, level) in levels {
            let value = level * 100.0;
            match self.panels.sliders.iter().find(|(k, ..)| *k == key) {
                Some((_, slider, _)) => {
                    if self.panels.slid.elapsed() > Duration::from_millis(800) && (slider.read(cx).value().end() - value).abs() >= 1.0 {
                        slider.clone().update(cx, |s, cx| s.set_value(value, window, cx));
                    }
                }
                None => {
                    let slider = cx.new(|_| SliderState::new().min(0.0).max(100.0).step(1.0).default_value(value));
                    let name = key.clone();
                    let moved = cx.subscribe(&slider, move |view: &mut Self, _, event: &SliderEvent, cx| {
                        let (SliderEvent::Change(v) | SliderEvent::Release(v)) = event;
                        view.slide(name.as_deref(), v.end() / 100.0);
                        cx.notify();
                    });
                    self.panels.sliders.push((key, slider, moved));
                }
            }
        }
    }

    /// Name, level and mute of each app that plays; one with several sessions is one app, as in the mixer page.
    fn playing_apps(&self) -> Vec<(String, f32, bool)> {
        let Some(m) = &self.panels.mixer else { return Vec::new() };
        let all: Vec<usize> = (0..m.apps.len()).collect();
        let one = channels::one_per_app(&all, |i| m.apps[i].name.clone());
        one.into_iter().map(|i| (m.apps[i].name.clone(), m.apps[i].level, m.apps[i].muted)).collect()
    }

    /// Runs `act` on every session of the app called `name`.
    fn with_app(&mut self, name: &str, act: impl Fn(&mut mixer::Mixer, usize)) {
        let Some(m) = &mut self.panels.mixer else { return };
        for i in 0..m.apps.len() {
            if m.apps[i].name.eq_ignore_ascii_case(name) {
                act(m, i);
            }
        }
    }

    /// A slider was moved: the app's, or the master's for `None`.
    fn slide(&mut self, app: Option<&str>, level: f32) {
        self.panels.slid = Instant::now();
        match app {
            Some(name) => self.with_app(name, |m, i| m.set_app(i, level)),
            None => {
                if let Some(m) = &self.master {
                    m.set_level(level);
                    // as in Windows, turning the sound up ends the mute
                    if level > 0.0 && self.volume.is_some_and(|(_, muted)| muted) {
                        m.set_muted(false);
                    }
                }
            }
        }
    }

    pub(super) fn flyout(&self, window: &Window, c: Colors, cx: &mut Context<Self>) -> Option<AnyElement> {
        let open = self.panels.open?;
        let body = match open {
            Flyout::Calendar => self.calendar(c, cx),
            Flyout::Notices => self.notices(c, cx),
            Flyout::Sound => self.sound(c, cx),
            Flyout::Wifi => self.wifi(c, cx),
            Flyout::System => self.system(c),
            Flyout::Tray => self.tray(c, cx),
        };
        // lined up with the end of the bar, where the status cluster is
        let (bar, view) = (self.bar.get(), window.viewport_size());
        let right = view.width - (bar.origin.x + bar.size.width);
        let bottom = view.height - bar.origin.y + px(f32::from(window.rem_size()) * 0.5);
        let rect = self.panels.rect.clone();
        Some(
            div()
                .id("dock-flyout")
                .absolute()
                .right(right)
                .bottom(bottom)
                .w(rems(PANEL_W))
                .max_h(rems(PANEL_H))
                .p_3()
                .occlude()
                .rounded(cx.theme().radius_lg)
                .border_1()
                .border_color(c.border)
                .bg(c.surface)
                .text_color(c.text)
                .text_sm()
                .shadow_lg()
                .child(canvas(move |b, _, _| rect.set(b), |_, _, _, _| {}).absolute().top_0().left_0().size_full())
                .child(body)
                .into_any_element(),
        )
    }

    fn calendar(&self, c: Colors, cx: &mut Context<Self>) -> AnyElement {
        let today = Local::now().date_naive();
        let month = self.panels.month;
        let start = self.panels.week_start;
        let (first, days) = month_grid(month);
        let this_month = (month.year(), month.month()) == (today.year(), today.month());
        let turn = |id: &'static str, glyph: Glyph, tip: &'static str, by: fn(NaiveDate) -> Option<NaiveDate>| {
            Button::new(id).ghost().xsmall().icon(Icon::new(glyph)).tooltip(tip).on_click(cx.listener(move |v, _, _, cx| {
                v.panels.month = by(v.panels.month).unwrap_or(v.panels.month);
                cx.notify();
            }))
        };
        let cell = || div().flex_1().h(rems(2.0)).flex().items_center().justify_center();
        let letters = (0..7).map(|i| cell().text_xs().text_color(c.muted).child(["M", "T", "W", "T", "F", "S", "S"][((start + i) % 7) as usize]));
        let cells = month_cells(first, days, start);
        let weeks = cells.chunks(7).map(|week| {
            h_flex().children(week.iter().enumerate().map(|(column, day)| {
                let Some(day) = day else { return cell() };
                let is_today = this_month && *day == today.day();
                let weekend = (start as usize + column) % 7 >= 5;
                cell().child(
                    div()
                        .size(rems(1.75))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .when(weekend, |d| d.text_color(c.muted))
                        .when(is_today, |d| d.bg(c.primary).text_color(c.text))
                        .child(day.to_string()),
                )
            }))
        });
        v_flex()
            .child(div().text_2xl().child(self.clock.0.clone()))
            .child(div().text_color(c.muted).child(today.format("%A, %-d %B %Y").to_string()))
            .child(
                h_flex()
                    .mt_3()
                    .gap_1()
                    .items_center()
                    .child(div().flex_1().child(month.format("%B %Y").to_string()))
                    .when(!this_month, |d| {
                        d.child(Button::new("dock-month-today").ghost().xsmall().label("Today").on_click(cx.listener(|v, _, _, cx| {
                            v.panels.month = Local::now().date_naive();
                            cx.notify();
                        })))
                    })
                    .child(turn("dock-month-prev", Glyph::ChevronLeft, "Previous month", |m| m.checked_sub_months(Months::new(1))))
                    .child(turn("dock-month-next", Glyph::ChevronRight, "Next month", |m| m.checked_add_months(Months::new(1)))),
            )
            .child(h_flex().children(letters))
            .children(weeks)
            .into_any_element()
    }

    fn notices(&self, c: Colors, cx: &mut Context<Self>) -> AnyElement {
        let log = NOTICES.lock().unwrap_or_else(PoisonError::into_inner);
        let clear = (!log.entries.is_empty()).then(|| {
            Button::new("dock-notices-clear").ghost().xsmall().label("Clear all").on_click(cx.listener(|_, _, _, cx| {
                NOTICES.lock().unwrap_or_else(PoisonError::into_inner).clear();
                cx.notify();
            }))
        });
        let rows = log.entries.iter().enumerate().map(|(i, n)| {
            let from = source(n.icon, &n.title, &n.body);
            h_flex()
                .id(("dock-notice", i))
                .cursor_pointer()
                .rounded(cx.theme().radius)
                .hover(|d| d.bg(c.muted.opacity(0.15)))
                .on_click(cx.listener(move |v, _, window, cx| v.go_to(from, window, cx)))
                .gap_2()
                .items_start()
                .child(Icon::new(notice_glyph(n.icon)).size_4().mt_0p5().text_color(c.primary))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().child(n.title.clone()))
                        .when(!n.body.is_empty(), |d| d.child(div().text_xs().text_color(c.muted).truncate().child(n.body.clone()))),
                )
                .child(div().text_xs().text_color(c.muted).child(widgets::clock_text(&n.at, self.h24)))
        });
        v_flex()
            .gap_2()
            .child(heading("Notifications").children(clear))
            .child(if log.entries.is_empty() { note(c, "Nothing new from Camel").into_any_element() } else { list("dock-notices", rows).into_any_element() })
            .into_any_element()
    }

    fn go_to(&mut self, from: Source, window: &mut Window, cx: &mut Context<Self>) {
        match from {
            Source::Panel(which) => self.open_flyout(which, window, cx),
            Source::Page(tab) => {
                self.dismiss_flyout(cx);
                PAGES.lock().unwrap_or_else(PoisonError::into_inner).push(tab);
            }
            Source::Downloads => {
                self.dismiss_flyout(cx);
                // Explorer answers in its own time
                std::thread::spawn(|| crate::platform::open_unelevated("shell:Downloads".as_ref(), ""));
            }
        }
    }

    fn sound(&self, c: Colors, cx: &mut Context<Self>) -> AnyElement {
        let slider = |key: Option<&str>, label: String| {
            let state = self.panels.sliders.iter().find(|(k, ..)| k.as_deref() == key).map(|(_, s, _)| s.clone())?;
            let value = state.read(cx).value().end();
            Some(
                h_flex()
                    .flex_1()
                    .gap_2()
                    .items_center()
                    .child(div().flex_1().child(Slider::new(&state).accessibility_label(label).bg(c.primary)))
                    .child(div().w(rems(2.25)).text_xs().text_right().text_color(c.muted).child(format!("{value:.0}%"))),
            )
        };
        let master = self.volume.map(|(level, muted)| {
            h_flex()
                .gap_2()
                .items_center()
                .child(
                    Button::new("dock-master-mute")
                        .ghost()
                        .small()
                        .icon(Icon::new(volume_glyph(level, muted)))
                        .tooltip(if muted { "Unmute" } else { "Mute" })
                        .on_click(cx.listener(move |v, _, _, _| {
                            if let Some(m) = &v.master {
                                m.set_muted(!muted);
                            }
                        })),
                )
                .children(slider(None, "Volume".to_owned()))
        });
        let outputs = self.panels.outputs.iter().map(|(name, default)| {
            h_flex()
                .gap_2()
                .items_center()
                .when(!default, |d| d.text_color(c.muted))
                .child(div().size_4().when(*default, |d| d.child(Icon::new(Glyph::Check).size_4().text_color(c.primary))))
                .child(div().flex_1().min_w_0().truncate().child(name.clone()))
        });
        let apps: Vec<_> = self
            .playing_apps()
            .into_iter()
            .enumerate()
            .map(|(i, (name, level, muted))| {
                let app = name.clone();
                v_flex().child(div().text_xs().truncate().child(name.clone())).child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            Button::new(("dock-app-mute", i))
                                .ghost()
                                .small()
                                .icon(Icon::new(volume_glyph(level, muted)))
                                .tooltip(if muted { "Unmute" } else { "Mute" })
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    v.with_app(&app, |m, i| m.set_app_muted(i, !muted));
                                    cx.notify();
                                })),
                        )
                        .children(slider(Some(&name), format!("Volume of {name}"))),
                )
            })
            .collect();
        v_flex()
            .gap_2()
            .child(heading("Sound"))
            .child(match master {
                Some(m) => m.into_any_element(),
                None => note(c, "No sound output").into_any_element(),
            })
            .child(caption(c, "Output"))
            .child(list("dock-outputs", outputs).max_h(rems(7.0)))
            .child(caption(c, "Apps"))
            .child(if apps.is_empty() { note(c, "Nothing is playing").into_any_element() } else { list("dock-apps", apps).into_any_element() })
            .into_any_element()
    }

    fn wifi(&self, c: Colors, cx: &mut Context<Self>) -> AnyElement {
        let radio = |id: &'static str, glyph: Glyph, name: &'static str, kind: radios::Kind, on: Option<bool>| {
            h_flex()
                .gap_2()
                .items_center()
                .child(Icon::new(glyph).size_4())
                .child(div().flex_1().child(name))
                .when(on.is_none(), |d| d.child(div().text_xs().text_color(c.muted).child("Not available")))
                .child(Switch::new(id).checked(on == Some(true)).disabled(on.is_none()).color(c.primary).accessibility_label(name).on_click(cx.listener(
                    move |v, on: &bool, _, cx| {
                        if let Some(r) = &v.panels.radios {
                            r.set(kind, *on);
                        }
                        cx.notify();
                    },
                )))
        };
        let state = &self.panels.radio;
        let batteries = state.batteries.iter().map(|(name, pct)| {
            h_flex().pl_6().text_xs().text_color(c.muted).child(div().flex_1().min_w_0().truncate().child(name.clone())).child(format!("{pct}%"))
        });
        let snapshot = self.panels.networks.as_ref();
        let joining = snapshot.and_then(|s| s.joining.clone());
        let networks = match snapshot.map(|s| &s.status) {
            None | Some(wifi::Status::Loading) => note(c, "Looking for networks").into_any_element(),
            Some(wifi::Status::Unavailable(why)) => note(c, why.clone()).into_any_element(),
            Some(wifi::Status::Ready(nets)) if nets.is_empty() => note(c, "No networks in range").into_any_element(),
            Some(wifi::Status::Ready(nets)) => list(
                "dock-networks",
                nets.iter().enumerate().map(|(i, net)| {
                    let target = net.clone();
                    let action = |label: &'static str| Button::new(("dock-network-action", i)).xsmall().label(label);
                    h_flex()
                        .h(rems(1.75))
                        .gap_2()
                        .items_center()
                        .child(Icon::new(signal_glyph(net.signal)).size_4().text_color(if net.connected { c.primary } else { c.text }))
                        .child(div().flex_1().min_w_0().truncate().child(net.ssid.clone()))
                        .when(net.secured, |d| d.child(Icon::new(Glyph::Lock).size_3().text_color(c.muted)))
                        .child(if joining.as_ref() == Some(&net.ssid) {
                            div().text_xs().text_color(c.muted).child("Connecting").into_any_element()
                        } else if net.connected {
                            action("Disconnect")
                                .on_click(cx.listener(move |v, _, _, _| {
                                    if let Some(w) = &v.panels.wifi {
                                        w.leave(target.clone());
                                    }
                                }))
                                .into_any_element()
                        } else if net.profile.is_some() {
                            action("Connect")
                                .disabled(joining.is_some())
                                .on_click(cx.listener(move |v, _, _, _| {
                                    if let Some(w) = &v.panels.wifi {
                                        w.join(target.clone());
                                    }
                                }))
                                .into_any_element()
                        } else {
                            div().text_xs().text_color(c.muted).child("Not saved in Windows").into_any_element()
                        })
                }),
            )
            .into_any_element(),
        };
        let online = match self.online {
            Some(true) => "Connected to the internet",
            Some(false) => "No internet",
            None => "Connection unknown",
        };
        v_flex()
            .gap_2()
            .child(heading("Network").child(div().text_xs().text_color(c.muted).child(online)))
            .when(self.wired, |d| {
                let row = h_flex().gap_2().items_center().child(Icon::new(Glyph::EthernetPort).size_4());
                d.child(row.child(div().flex_1().child("Ethernet")).child(div().text_xs().text_color(c.muted).child("Connected")))
            })
            .child(radio("dock-wifi", Glyph::Wifi, "Wi-Fi", radios::Kind::WiFi, state.wifi))
            .child(radio("dock-bluetooth", Glyph::Bluetooth, "Bluetooth", radios::Kind::Bluetooth, state.bluetooth))
            .children(batteries)
            .child(caption(c, "Wi-Fi networks"))
            .children(snapshot.and_then(|s| s.error.clone()).map(|e| note(c, e)))
            .child(networks)
            .into_any_element()
    }

    fn system(&self, c: Colors) -> AnyElement {
        let Some(info) = &self.feed.info else { return v_flex().gap_2().child(heading("System")).child(note(c, "Reading")).into_any_element() };
        let line = |name: SharedString, value: String| {
            h_flex().gap_2().child(div().flex_1().min_w_0().truncate().child(name)).child(div().text_color(c.muted).child(value))
        };
        let gauge = |name: SharedString, value: String, pct: f32| {
            let id = SharedString::from(format!("dock-gauge:{name}"));
            v_flex().gap_1().child(line(name.clone(), value)).child(Progress::new(id).value(pct).color(c.primary).accessibility_label(name))
        };
        let rate = |r: Option<f64>| r.map_or_else(|| "Measuring".to_owned(), monitor::format_rate);
        let weather = info.weather.as_ref().map(|w| {
            h_flex().gap_2().items_center().child(Icon::new(weather_glyph(w.code)).size_5()).child(div().text_lg().child(format!("{:.0}°", w.temp))).child(
                v_flex().flex_1().min_w_0().text_xs().text_color(c.muted).child(div().truncate().child(w.place.clone())).child(format!(
                    "{}, humidity {}%",
                    crate::weather::describe(w.code),
                    w.humidity
                )),
            )
        });
        let battery = match info.battery {
            Some((pct, charging)) => h_flex()
                .gap_2()
                .items_center()
                .child(Icon::new(battery_glyph(pct, charging)).size_4())
                .child(gauge("Battery".into(), format!("{pct}%{}", if charging { ", charging" } else { "" }), f32::from(pct)).flex_1())
                .into_any_element(),
            None => line("Battery".into(), "None".to_owned()).into_any_element(),
        };
        v_flex()
            .gap_2()
            .child(heading("System"))
            .children(weather)
            .child(battery)
            .child(gauge("CPU".into(), format!("{:.0}%", info.cpu), info.cpu))
            .child(gauge("Memory".into(), format!("{:.1} of {:.1} GB", info.ram_gb.0, info.ram_gb.1), info.ram))
            .child(
                list(
                    "dock-drives",
                    info.drives
                        .iter()
                        .map(|(name, used, total)| gauge(format!("Drive {name}").into(), format!("{used:.0} of {total:.0} GB"), 100.0 * used / total)),
                )
                .max_h(rems(8.0)),
            )
            .child(line("Disk activity".into(), rate(info.rates.map(|r| r.2))))
            .child(line("Download".into(), rate(info.rates.map(|r| r.0))))
            .child(line("Upload".into(), rate(info.rates.map(|r| r.1))))
            .into_any_element()
    }

    fn tray(&self, c: Colors, cx: &mut Context<Self>) -> AnyElement {
        let body = match self.panels.tray.as_slice() {
            _ if self.tray_host.is_none() => note(c, "Camel could not take over the tray").into_any_element(),
            [] => note(c, "No tray icons").into_any_element(),
            icons => h_flex()
                .flex_wrap()
                .gap_1()
                .children(icons.iter().enumerate().map(|(i, (icon, image))| {
                    let tip = if icon.tip.is_empty() { "Unnamed icon".to_owned() } else { icon.tip.clone() };
                    let left = icon.clone();
                    Button::new(("dock-tray", i))
                        .ghost()
                        .size(rems(2.0))
                        .p_0()
                        .accessibility_label(tip.clone())
                        .tooltip(tip)
                        .tooltip_placement(Placement::Top)
                        .child(match image.clone() {
                            Some(image) => img(image).object_fit(ObjectFit::Contain).size(rems(1.0)).into_any_element(),
                            None => Icon::new(Glyph::AppWindow).size_4().text_color(c.muted).into_any_element(),
                        })
                        .on_click(move |e, _, _| tray::click(&left, if e.click_count() == 2 { tray::Press::Double } else { tray::Press::Left }))
                        .context_menu(self.tray_menu(icon.clone(), cx))
                }))
                .into_any_element(),
        };
        v_flex().gap_2().child(heading("Tray icons")).child(body).into_any_element()
    }

    /// Right-click on a tray icon: open it, show the program's own menu as the taskbar would, or end it.
    fn tray_menu(&self, icon: tray::Icon, cx: &mut Context<Self>) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let menu_open = self.menu_open.clone();
        let view = cx.entity().downgrade();
        move |mut menu, _, mcx| {
            menu_open.set(true);
            let (closed, view) = (menu_open.clone(), view.clone());
            mcx.subscribe_self(move |_, _: &DismissEvent, cx| {
                closed.set(false);
                let view = view.clone();
                cx.defer(move |cx| {
                    let _ = view.update(cx, |_, cx| cx.notify());
                });
            })
            .detach();
            let (open, own) = (icon.clone(), icon.clone());
            menu = menu
                .item(PopupMenuItem::new("Open").icon(Icon::new(Glyph::AppWindow)).on_click(move |_, _, _| tray::click(&open, tray::Press::Double)))
                .item(PopupMenuItem::new("App menu").icon(Icon::new(Glyph::Ellipsis)).on_click(move |_, _, _| tray::click(&own, tray::Press::Right)));
            if let Some(window) = icon.window().filter(|w| taskbar::can_end(&[*w])) {
                menu =
                    menu.separator().item(PopupMenuItem::new("End task").icon(Icon::new(Glyph::CircleX)).on_click(move |_, _, _| taskbar::end_task(&[window])));
            }
            menu
        }
    }

    /// A button of the status cluster that opens a panel, lit while it is open.
    pub(super) fn panel_button(&self, button: Button, which: Flyout, cx: &mut Context<Self>) -> Button {
        button.selected(self.panels.open == Some(which)).on_click(cx.listener(move |v, _, window, cx| v.toggle_flyout(which, window, cx)))
    }

    /// The bell, with the number of notices not seen yet.
    pub(super) fn bell(&self, c: Colors, slot: f32, cx: &mut Context<Self>) -> AnyElement {
        let tip = match self.panels.unread {
            0 => "Notifications".to_owned(),
            1 => "1 new notification".to_owned(),
            n => format!("{n} new notifications"),
        };
        let button = self.panel_button(status_button("dock-notifications", Glyph::Bell, &tip, slot), Flyout::Notices, cx);
        // around the button, which would clip it
        Badge::new().count(self.panels.unread).max(9).color(c.primary).child(button).into_any_element()
    }
}

fn heading(title: &'static str) -> gpui_kit::Div {
    h_flex().gap_2().items_center().child(div().flex_1().text_base().child(title))
}

fn caption(c: Colors, text: &'static str) -> gpui_kit::Div {
    div().mt_1().text_xs().text_color(c.muted).child(text)
}

/// A sentence in place of a list that has nothing to show.
fn note(c: Colors, text: impl Into<SharedString>) -> gpui_kit::Div {
    div().text_color(c.muted).child(text.into())
}

/// Rows that scroll once they are taller than the panel has room for.
fn list(id: &'static str, rows: impl IntoIterator<Item = impl IntoElement>) -> gpui_kit::Stateful<gpui_kit::Div> {
    v_flex().id(id).gap_2().max_h(rems(14.0)).overflow_y_scroll().children(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_notice_leads_back_to_where_it_came_from() {
        assert_eq!(source(ToastIcon::Download, "Download finished", "a.zip"), Source::Downloads);
        assert_eq!(source(ToastIcon::Timer, "Tea", "Reminder. Type snooze for 10 more minutes"), Source::Page(Tab::Tasks));
        assert_eq!(source(ToastIcon::Timer, "Timer started", "5 min"), Source::Page(Tab::Timer));
        assert_eq!(source(ToastIcon::Apps, "Camel 1.0 is available", ""), Source::Page(Tab::Settings));
        assert_eq!(source(ToastIcon::Online, "Back online", "Internet"), Source::Panel(Flyout::Wifi));
    }

    #[test]
    fn the_month_starts_under_its_weekday_whatever_the_week_starts_on() {
        // November 2026 starts on a Sunday (6) and has 30 days
        let monday = month_cells(6, 30, 0);
        assert_eq!(monday.iter().position(|d| *d == Some(1)), Some(6));
        assert_eq!(monday.iter().position(|d| *d == Some(30)), Some(35));
        let sunday = month_cells(6, 30, 6);
        assert_eq!((sunday[0], sunday[29], sunday[30]), (Some(1), Some(30), None));
        let saturday = month_cells(6, 30, 5);
        assert_eq!((saturday[0], saturday[1]), (None, Some(1)));
        for first in 0..7 {
            for start in 0..7 {
                assert_eq!(month_cells(first, 31, start).iter().flatten().count(), 31, "every day has a place");
            }
        }
    }

    #[test]
    fn the_log_keeps_the_newest_and_never_counts_more_than_it_holds() {
        let mut log = Log::new();
        for i in 0..MAX_NOTICES + 5 {
            log.push(i);
        }
        assert_eq!((log.entries.len(), log.unread), (MAX_NOTICES, MAX_NOTICES));
        assert_eq!((log.entries.front(), log.entries.back()), (Some(&(MAX_NOTICES + 4)), Some(&5)));
        log.unread = 0;
        log.push(99);
        assert_eq!(log.unread, 1);
        log.clear();
        assert!(log.entries.is_empty() && log.unread == 0);
    }

    #[test]
    fn copied_text_and_key_presses_are_not_logged() {
        let count = || NOTICES.lock().unwrap().entries.len();
        record(ToastIcon::Clipboard, "Copied", "secret");
        record(ToastIcon::Keyboard, "Caps Lock on", "");
        assert_eq!(count(), 0);
        record(ToastIcon::Download, "Download finished", "a.zip");
        assert_eq!(count(), 1);
    }
}
