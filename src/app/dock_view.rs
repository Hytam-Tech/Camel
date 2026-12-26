//! The dock that replaces the Windows taskbar, in a window of its own; the notch feeds it a `Feed` every tick.

mod flyouts;
mod start_menu;

use self::flyouts::{Flyout, Panels, battery_glyph, volume_glyph};
pub(crate) use self::flyouts::{Info, wants_info};
pub(in crate::app) use self::flyouts::{record, record_agent, take_page};
pub(in crate::app) use self::start_menu::{take_hits, wants_search};
use crate::dock::{self, Click, Item, Target};
use crate::{genie, media, mixer, monitor, shell_icon, taskbar, ui, winkey};
use gpui_kit::assets::IconName as Glyph;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Icon, Placement, Sizable as _, Theme, ThemeMode, h_flex, v_flex};
use gpui_kit::{
    AnyElement, AppContext as _, AssetSource, Bounds, Context, DismissEvent, Hsla, InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, ObjectFit, ParentElement as _, Pixels, Render, RenderImage, SharedString, StatefulInteractiveElement as _, Styled as _,
    StyledImage as _, Task, Window, WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, canvas, div, img, prelude::FluentBuilder as _, px,
    rems, size,
};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// What the notch hands the dock every tick. An item is `None` when it is switched off or has nothing to show.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct Feed {
    pub(crate) on: bool,
    pub(crate) hide_fullscreen: bool,
    pub(crate) size: u8,
    pub(crate) autohide: bool,
    pub(crate) volume: bool,
    pub(crate) network: bool,
    /// Percent and whether it is charging.
    pub(crate) battery: Option<(u8, bool)>,
    /// Title, artist and whether it plays.
    pub(crate) media: Option<(String, String, bool, Option<Arc<media::Art>>)>,
    /// Degrees and the WMO weather code.
    pub(crate) weather: Option<(f32, u8)>,
    /// CPU and memory, in percent.
    pub(crate) readings: Option<(f32, f32)>,
    pub(crate) tray: bool,
    /// Camel's Start menu instead of Windows' own.
    pub(crate) start: bool,
    pub(crate) info: Option<Info>,
    /// Only while the Start menu is open.
    pub(crate) search: Option<crate::spotlight::Extras>,
}

static FEED: Mutex<Option<Feed>> = Mutex::new(None);
static MEDIA_COMMANDS: Mutex<Vec<media::Cmd>> = Mutex::new(Vec::new());

pub(crate) fn publish(feed: Feed) {
    *FEED.lock().unwrap_or_else(PoisonError::into_inner) = Some(feed);
}

pub(crate) fn take_media_commands() -> Vec<media::Cmd> {
    std::mem::take(&mut *MEDIA_COMMANDS.lock().unwrap_or_else(PoisonError::into_inner))
}

fn send_media(cmd: media::Cmd) {
    MEDIA_COMMANDS.lock().unwrap_or_else(PoisonError::into_inner).push(cmd);
}

const TITLE: &str = "Camel Dock";
/// Pixels asked of the shell: sharp up to the large size at 200% scale.
const ICON_PX: i32 = 96;
/// Pixels handed to GPUI at 100% scale; it has no mipmaps, so a much larger picture comes out jagged.
const DRAWN_PX: f32 = 64.0;
/// Time constant of the magnification, in seconds.
const EASE: f32 = 0.045;
/// Ticks the pointer must be gone: right after the bar widens, the measured buttons do not line up with it.
const LEAVE_TICKS: u8 = 4;
const MAX_PREVIEWS: usize = 4;
/// Seconds an auto-hidden dock takes to slide in or out.
const SLIDE: f32 = 0.18;
/// Seconds the previews take to fade in or out.
const FADE: f32 = 0.12;

gpui_kit::assets::icon_assets!(
    DockIcons,
    [
        LayoutGrid,
        SlidersHorizontal,
        AppWindow,
        Volume,
        Volume1,
        Volume2,
        VolumeX,
        Wifi,
        WifiOff,
        SkipBack,
        SkipForward,
        Cloud,
        CloudSun,
        CloudFog,
        CloudRain,
        CloudSnow,
        CloudLightning,
        Pin,
        PinOff,
        ShieldCheck,
        X,
        Bluetooth,
        Download,
        Lock,
        Timer,
        WifiHigh,
        WifiLow,
        WifiZero,
        EthernetPort,
        Power,
        LogOut,
        Calculator,
        Trash,
        Zap,
        Monitor
    ]
);

pub(crate) struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui_kit::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        if let Some(bytes) = DockIcons.load(path)? {
            return Ok(Some(bytes));
        }
        gpui_kit::assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> gpui_kit::Result<Vec<SharedString>> {
        let mut paths = gpui_kit::assets::Assets.list(path)?;
        paths.extend(DockIcons.list(path)?);
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}

/// A button's key, its picture and its program's name.
type IconReply = (String, Option<([usize; 2], Vec<u8>)>, Option<String>);

/// Slot and icon sizes in rems for the three icon sizes.
fn metrics(size: u8) -> (f32, f32) {
    match size {
        0 => (2.0, 1.5),
        2 => (3.0, 2.5),
        _ => (2.5, 2.0),
    }
}

/// How much larger the biggest icon gets, and over how many slots the growth fades out.
const MAGNIFY: f32 = 0.5;
const MAGNIFY_REACH: f32 = 2.5;

/// The scale of an icon whose resting place is `slots` slot widths from the pointer.
fn magnify(slots: f32) -> f32 {
    let t = (slots.abs() / MAGNIFY_REACH).min(1.0);
    1.0 + MAGNIFY * (t * std::f32::consts::FRAC_PI_2).cos().powi(2)
}

/// The left edge of something `width` wide centred on `center`, kept inside `room`.
fn centred(center: f32, width: f32, room: f32, margin: f32) -> f32 {
    (center - width / 2.0).clamp(margin, (room - width - margin).max(margin))
}

/// The span (left, right) that `x` is on; in a gap, the nearest.
fn nearest(x: f32, spans: impl Iterator<Item = (f32, f32)>) -> Option<usize> {
    let away = |(left, right): (f32, f32)| (left - x).max(x - right).max(0.0);
    spans.map(away).enumerate().min_by(|a, b| a.1.total_cmp(&b.1)).map(|(i, _)| i)
}

/// A step towards `goal`, which it reaches instead of creeping up to it forever.
fn glide(from: f32, goal: f32, k: f32) -> f32 {
    let next = from + (goal - from) * k;
    if (goal - next).abs() < 0.5 { goal } else { next }
}

/// Puts the live picture inside `b`, keeping the window's shape.
fn show_thumb(thumb: &taskbar::Thumb, (sw, sh): (i32, i32), b: Bounds<Pixels>, scale: f32, alpha: f32) {
    let (bw, bh) = (f32::from(b.size.width), f32::from(b.size.height));
    let k = (bw / sw as f32).min(bh / sh as f32);
    let (tw, th) = (sw as f32 * k, sh as f32 * k);
    let (x, y) = (f32::from(b.origin.x) + (bw - tw) / 2.0, f32::from(b.origin.y) + (bh - th) / 2.0);
    let phys = |v: f32| (v * scale).round() as i32;
    thumb.show(windows::Win32::Foundation::RECT { left: phys(x), top: phys(y), right: phys(x + tw), bottom: phys(y + th) }, (alpha * 255.0).round() as u8);
}

/// Copied out of the theme, so building the bar does not hold the theme borrowed.
#[derive(Clone, Copy)]
struct Colors {
    surface: Hsla,
    text: Hsla,
    border: Hsla,
    muted: Hsla,
    primary: Hsla,
    hover: Hsla,
}

/// Held weakly: a menu whose button disappears goes without a DismissEvent.
#[derive(Clone, Default)]
struct OpenMenu(Rc<RefCell<Option<gpui_kit::WeakEntity<PopupMenu>>>>);

impl OpenMenu {
    fn get(&self) -> bool {
        self.0.borrow().as_ref().is_some_and(|m| m.upgrade().is_some())
    }

    /// Notes the menu as open until it is dismissed.
    fn track(&self, view: &gpui_kit::WeakEntity<DockView>, cx: &mut Context<PopupMenu>) {
        *self.0.borrow_mut() = Some(cx.weak_entity());
        let (open, view) = (self.clone(), view.clone());
        cx.subscribe_self(move |_, _: &DismissEvent, cx| {
            *open.0.borrow_mut() = None;
            let view = view.clone();
            cx.defer(move |cx| {
                let _ = view.update(cx, |_, cx| cx.notify());
            });
        })
        .detach();
    }
}

#[derive(Clone)]
struct DragPin {
    key: String,
    image: Option<Arc<RenderImage>>,
}

impl Render for DragPin {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_8().opacity(0.8).when_some(self.image.clone(), |d, i| d.child(img(i).object_fit(ObjectFit::Contain).size_full()))
    }
}

pub(crate) struct DockView {
    hwnd: isize,
    on: bool,
    shown: bool,
    /// How far the bar is below the screen's edge: 0 in place, 1 gone.
    slide: f32,
    slid_at: Instant,
    feed: Feed,
    logo: Option<Arc<RenderImage>>,
    quiet: bool,
    pins: Vec<Target>,
    items: Vec<Item>,
    order: Vec<String>,
    titles: HashMap<isize, String>,
    /// The window the user last worked in: what a click compares against.
    foreground: isize,
    icons: HashMap<String, Option<Arc<RenderImage>>>,
    names: HashMap<String, String>,
    icon_tx: std::sync::mpsc::Sender<IconReply>,
    icon_rx: std::sync::mpsc::Receiver<IconReply>,
    clock: (String, String),
    h24: bool,
    master: Option<mixer::Master>,
    volume: Option<(f32, bool)>,
    online: Option<bool>,
    wired: bool,
    online_rx: Option<std::sync::mpsc::Receiver<(Option<bool>, bool)>>,
    /// Measured while painting, in window coordinates: the bar, each button, the preview panel.
    bar: Rc<Cell<Bounds<Pixels>>>,
    slots: Rc<RefCell<HashMap<String, Bounds<Pixels>>>>,
    panel: Rc<Cell<Bounds<Pixels>>>,
    hovered: bool,
    /// The pointer and each button's resting centre, from the bar's centre, which stays put while the bar widens.
    pointer_x: Option<f32>,
    rest: HashMap<String, f32>,
    rem: f32,
    scales: HashMap<String, f32>,
    eased: std::time::Instant,
    away: u8,
    /// The same for the preview: the pointer can leave it and still be on the dock.
    preview_away: u8,
    menu_open: OpenMenu,
    /// The button whose windows are asked for; `None` while the panel fades out.
    preview: Option<String>,
    /// The button whose windows the panel shows, and their live pictures.
    peeked: String,
    thumbs: Vec<(isize, Rc<taskbar::Thumb>, (i32, i32))>,
    /// How solid the panel is, its centre and width on the way to another button, and when they last moved.
    peek: f32,
    peek_at: Option<(f32, f32)>,
    peek_moved: Instant,
    fitted: (f32, f32, i32, i32),
    /// The parts of the window that take the pointer, as left, top, right, bottom.
    clip: Vec<[i32; 4]>,
    panels: Panels,
    start: start_menu::StartMenu,
    tray_host: Option<crate::tray::Host>,
    reserved: Option<(isize, i32)>,
    ticks: u32,
    _ticker: Task<()>,
}

pub(crate) fn open(cx: &mut gpui_kit::App, font: SharedString) {
    Theme::change(ThemeMode::Dark, None, cx);
    Theme::update(cx, |t| {
        t.font_family = font;
        t.colors.primary = crate::gui::text::hsla(ui::accent_color());
        t.colors.background = t.transparent;
    });
    // the watchdog covers what this cannot (a kill)
    cx.on_app_quit(|_| async { taskbar::restore_if_hidden() }).detach();
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds { origin: gpui_kit::point(px(0.0), px(0.0)), size: size(px(480.0), px(64.0)) })),
        titlebar: None,
        focus: false,
        show: false,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        app_id: Some("Camel".to_owned()),
        inactive_frame_interval: None,
        ..WindowOptions::default()
    };
    gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| DockView::new(window, cx))).detach();
}

const TICK: Duration = Duration::from_millis(100);
const QUIET_TICK: Duration = Duration::from_millis(500);

impl DockView {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let hwnd = crate::gui::window::hwnd(window).0 as isize;
        prepare_window(hwnd);
        let ticker = cx.spawn_in(window, async move |this, cx| {
            let mut every = TICK;
            loop {
                let mut timer = std::pin::pin!(cx.background_executor().timer(every));
                // the Windows key does not wait for the next tick
                let pressed = std::future::poll_fn(|task| match winkey::poll(task) {
                    true => std::task::Poll::Ready(true),
                    false => timer.as_mut().poll(task).map(|()| false),
                })
                .await;
                let front = this.update_in(cx, |view, window, cx| {
                    if pressed {
                        view.start_key(window, cx)
                    } else {
                        view.tick(window, cx)
                    }
                    (view.start.raise.take(), view.quiet)
                });
                every = if matches!(front, Ok((_, true))) { QUIET_TICK } else { TICK };
                match front.map(|(raise, _)| raise) {
                    // only here, where GPUI is not borrowed: Windows messages the dock's own window meanwhile
                    Ok(Some(h)) => taskbar::raise(h),
                    Ok(None) => {}
                    Err(_) => break,
                }
            }
        });
        let (icon_tx, icon_rx) = std::sync::mpsc::channel();
        Self {
            hwnd,
            on: false,
            shown: false,
            slide: 1.0,
            slid_at: Instant::now(),
            feed: Feed::default(),
            pins: Vec::new(),
            items: Vec::new(),
            order: Vec::new(),
            titles: HashMap::new(),
            foreground: 0,
            icons: HashMap::new(),
            names: HashMap::new(),
            icon_tx,
            icon_rx,
            logo: None,
            quiet: false,
            clock: (String::new(), String::new()),
            h24: crate::system::use_24h(),
            master: None,
            volume: None,
            online: None,
            wired: false,
            online_rx: None,
            bar: Rc::new(Cell::new(Bounds::default())),
            slots: Rc::new(RefCell::new(HashMap::new())),
            panel: Rc::new(Cell::new(Bounds::default())),
            hovered: false,
            pointer_x: None,
            rest: HashMap::new(),
            rem: 16.0,
            scales: HashMap::new(),
            eased: std::time::Instant::now(),
            away: 0,
            preview_away: 0,
            menu_open: OpenMenu::default(),
            preview: None,
            peeked: String::new(),
            thumbs: Vec::new(),
            peek: 0.0,
            peek_at: None,
            peek_moved: Instant::now(),
            fitted: (0.0, 0.0, 0, 0),
            clip: Vec::new(),
            panels: Panels::new(cx.focus_handle()),
            start: start_menu::StartMenu::new(window, cx),
            tray_host: None,
            reserved: None,
            ticks: 0,
            _ticker: ticker,
        }
    }

    /// Runs ten times a second.
    fn tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let feed = FEED.lock().unwrap_or_else(PoisonError::into_inner).clone().unwrap_or_default();
        let mut changed = feed != self.feed;
        let searched_other = feed.search.is_some() && feed.search != self.feed.search;
        let art = |f: &Feed| f.media.as_ref().and_then(|m| m.3.clone());
        if art(&feed) != art(&self.feed) {
            let logo = art(&feed).and_then(|a| render_image((a.size, a.rgba.clone()), a.size[0] as u32));
            if let Some(old) = std::mem::replace(&mut self.logo, logo) {
                let _ = window.drop_image(old);
            }
        }
        self.feed = feed;
        if self.feed.on != self.on {
            self.on = self.feed.on;
            if self.on {
                if !taskbar::hide() {
                    self.on = false;
                    return;
                }
                taskbar::spawn_watchdog();
                self.pins = dock::load_pins();
            } else {
                self.close_preview();
                self.tray_host = None;
                self.online_rx = None;
                winkey::set(false);
                taskbar::unreserve(self.hwnd);
                self.reserved = None;
                taskbar::restore();
                self.show(false, window);
                return;
            }
        }
        if !self.on {
            return;
        }
        self.ticks = self.ticks.wrapping_add(1);
        if !self.feed.tray {
            self.tray_host = None;
        } else if self.tray_host.is_none() && self.ticks % 50 == 1 {
            self.tray_host = crate::tray::Host::start();
        }
        if self.ticks % 10 == 1 {
            // Explorer brings its taskbar back after a restart, a new screen or a changed setting
            taskbar::hide();
            set_topmost(self.hwnd);
            if self.ticks % 50 == 1 {
                // a new default output (headphones)
                self.master = mixer::Master::new();
                self.h24 = crate::system::use_24h();
            }
        }
        if !self.feed.network {
            self.online_rx = None;
        } else if let Some((online, wired)) = self.online_rx.get_or_insert_with(crate::system::watch_online).try_iter().last() {
            changed |= (online, wired) != (self.online, self.wired);
            (self.online, self.wired) = (online, wired);
        }
        changed |= self.tick_start(searched_other, window);
        changed |= self.tick_flyout(window, cx);
        let volume = if self.feed.volume { self.master.as_ref().and_then(mixer::Master::read) } else { None };
        changed |= volume != self.volume;
        self.volume = volume;
        // checked against the theme itself: the saved colour may be read after the theme was made and before this view
        let accent = crate::gui::text::hsla(ui::accent_color());
        if cx.theme().colors.primary != accent {
            Theme::update(cx, |t| t.colors.primary = accent);
            changed = true;
        }

        // the bar may not have heard the pointer leave
        let pointer = self.pointer(window);
        // a magnified icon sticks out above the bar
        let over_bar = pointer.is_some_and(|p| self.bar.get().contains(&p) || self.slots.borrow().values().any(|b| b.contains(&p)));
        let over_preview = self.preview.as_ref().is_some_and(|key| {
            let (panel, bar) = (self.panel.get(), self.bar.get());
            // from the magnified icon's top down to the bar's bottom
            let on_button = self.slots.borrow().get(key).is_some_and(|b| {
                pointer.is_some_and(|p| {
                    p.x >= b.origin.x
                        && p.x <= b.origin.x + b.size.width
                        && p.y >= b.origin.y - b.size.height * MAGNIFY
                        && p.y <= bar.origin.y + bar.size.height
                })
            });
            // down to the bar: the pointer crosses the gap on its way up
            let on_panel =
                pointer.is_some_and(|p| p.x >= panel.origin.x && p.x <= panel.origin.x + panel.size.width && p.y >= panel.origin.y && p.y <= bar.origin.y);
            on_button || on_panel
        });
        self.away = if over_bar || over_preview || self.menu_open.get() { 0 } else { self.away.saturating_add(1) };
        // on the clock or the status icons the preview has to go, though that is still the dock
        self.preview_away = if over_preview || self.menu_open.get() { 0 } else { self.preview_away.saturating_add(1) };
        if self.preview.is_some() && self.preview_away >= LEAVE_TICKS {
            self.preview = None;
            changed = true;
        }
        if self.pointer_x.is_some() && pointer.is_some_and(|p| !self.over_apps(p.x)) {
            self.pointer_x = None;
            changed = true;
        }
        if self.away >= LEAVE_TICKS && (self.hovered || self.pointer_x.is_some()) {
            self.hovered = false;
            self.pointer_x = None;
            changed = true;
        }

        let fullscreen = self.feed.hide_fullscreen && monitor::fullscreen_app();
        let reveal = !self.feed.autohide
            || self.panels.open.is_some()
            || self.menu_open.get()
            || over_bar
            || over_preview
            || (self.shown && self.away < LEAVE_TICKS)
            || taskbar::pointer_at_bottom();
        // the Windows key brings the Start menu up over a full-screen app too
        self.show(self.panels.open == Some(Flyout::Start) || (!fullscreen && reveal), window);
        // in case no frame ran to finish the way out
        if !self.shown && self.slide < 1.0 && self.slid_at.elapsed() > Duration::from_millis(500) {
            self.slide = 1.0;
            show_window(self.hwnd, false);
        }
        // under a game there is nothing to follow; the Windows key wakes the ticker by itself
        self.quiet = fullscreen && !self.shown;

        if self.ticks.is_multiple_of(3) {
            changed |= self.refresh_items();
        }
        while let Ok((key, rgba, name)) = self.icon_rx.try_recv() {
            let px = (DRAWN_PX * window.scale_factor()).round() as u32;
            self.names.extend(name.map(|n| (key.clone(), n)));
            self.icons.insert(key, rgba.and_then(|icon| render_image(icon, px.min(ICON_PX as u32))));
            changed = true;
        }
        let now = chrono::Local::now();
        let clock = (crate::widgets::clock_text(&now, self.h24), now.format("%a %-d %b").to_string());
        changed |= clock != self.clock;
        self.clock = clock;
        self.fit(window);
        if changed {
            cx.notify();
        }
    }

    /// Returns whether the buttons changed.
    fn refresh_items(&mut self) -> bool {
        let before = self.foreground;
        if let Some(fg) = taskbar::foreground() {
            self.foreground = fg;
        }
        let windows = taskbar::windows();
        self.titles = windows.iter().map(|w| (w.hwnd, w.title.clone())).collect();
        let items = dock::build_items(&self.pins, &windows, &mut self.order);
        for item in &items {
            let Some(target) = item.target.clone() else { continue };
            if !self.icons.contains_key(&item.key) {
                self.icons.insert(item.key.clone(), None);
                let (tx, key) = (self.icon_tx.clone(), item.key.clone());
                std::thread::spawn(move || {
                    let rgba = shell_icon::image_rgba(&target.shell_name(), ICON_PX).or_else(|| target.exe().and_then(shell_icon::icon_rgba));
                    tx.send((key, rgba, shell_icon::display_name(&target.shell_name())))
                });
            }
        }
        // also while it fades out: without its button the panel is not drawn, and the pictures would stay
        if !self.thumbs.is_empty() && !items.iter().any(|i| i.key == self.peeked && !i.windows.is_empty()) {
            self.close_preview();
        }
        // the running mark under an icon follows the window in front
        let changed = items != self.items || self.foreground != before;
        self.slots.borrow_mut().retain(|key, _| items.iter().any(|i| &i.key == key));
        self.items = items;
        if changed {
            self.sync_thumbs();
        }
        changed
    }

    fn pointer(&self, window: &Window) -> Option<gpui_kit::Point<Pixels>> {
        let (p, r) = taskbar::pointer_and_rect(self.hwnd)?;
        let scale = window.scale_factor();
        let inside = (r.left..r.right).contains(&p.x) && (r.top..r.bottom).contains(&p.y);
        inside.then(|| gpui_kit::point(px((p.x - r.left) as f32 / scale), px((p.y - r.top) as f32 / scale)))
    }

    fn show(&mut self, show: bool, window: &mut Window) {
        if show == self.shown {
            return;
        }
        self.shown = show;
        self.slid_at = Instant::now();
        // only auto-hide slides: a full-screen app gets its screen back at once
        let slides = self.on && self.feed.autohide && !(self.feed.hide_fullscreen && monitor::fullscreen_app()) && !crate::system::reduced_motion();
        if !slides {
            self.slide = if show { 0.0 } else { 1.0 };
        }
        if show {
            show_window(self.hwnd, true);
            set_topmost(self.hwnd);
        } else {
            self.close_flyout();
            (self.pointer_x, self.hovered) = (None, false);
            // sliding takes longer than the fade, so the previews leave on the way down
            self.preview = None;
            if !slides {
                self.close_preview();
                self.scales.clear();
                show_window(self.hwnd, false);
            }
        }
        window.refresh();
    }

    /// How far below its place to draw the dock, in pixels. The window hides once it is all the way down.
    fn ease_slide(&mut self, window: &mut Window) -> f32 {
        let goal = if self.shown { 0.0 } else { 1.0 };
        if self.slide != goal {
            let now = Instant::now();
            // the first frame after a rest must not jump the whole way
            let step = now.duration_since(self.slid_at).as_secs_f32().min(1.0 / 60.0) / SLIDE;
            self.slid_at = now;
            self.slide += (goal - self.slide).clamp(-step, step);
            window.request_animation_frame();
        }
        let s = self.slide;
        s * s * (3.0 - 2.0 * s) * (metrics(self.feed.size).0 + 1.5) * self.rem
    }

    fn open_preview(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.preview.as_deref() == Some(key) || self.menu_open.get() || self.panels.open.is_some() {
            return;
        }
        let has_windows = self.items.iter().any(|i| i.key == key && !i.windows.is_empty());
        self.preview = has_windows.then(|| key.to_owned());
        self.preview_away = 0;
        if has_windows {
            key.clone_into(&mut self.peeked);
            // the panel travels to the next button, unless Windows asks for no movement
            if crate::system::reduced_motion() {
                self.peek_at = None;
            }
            self.sync_thumbs();
        }
        cx.notify();
    }

    /// At once: DWM draws the pictures over menus and panels.
    fn close_preview(&mut self) {
        self.preview = None;
        self.thumbs.clear();
        (self.peek, self.peek_at) = (0.0, None);
    }

    fn sync_thumbs(&mut self) {
        let want: Vec<isize> =
            self.items.iter().find(|i| i.key == self.peeked).map(|i| i.windows.iter().take(MAX_PREVIEWS).copied().collect()).unwrap_or_default();
        self.thumbs.retain(|(w, ..)| want.contains(w));
        for w in want {
            if !self.thumbs.iter().any(|(t, ..)| *t == w)
                && let Some(thumb) = taskbar::Thumb::new(self.hwnd, w)
            {
                let size = thumb.source_size();
                self.thumbs.push((w, Rc::new(thumb), size));
            }
        }
    }

    /// The window is never resized on hover, which shows a stretched frame: its region is cut to what is drawn, so clicks beside it pass.
    fn fit(&mut self, window: &mut Window) {
        let bar = self.bar.get();
        if bar.size.width <= px(0.0) {
            return;
        }
        let rem = f32::from(window.rem_size());
        let scale = window.scale_factor();
        let m = taskbar::primary_monitor();
        let margin = rem * 0.5;
        let base_h = f32::from(bar.size.height) + 2.0 * margin;
        // never the whole screen: a window that covers it counts as a full-screen app
        let tallest = (m.bottom - m.top) as f32 / scale * 0.95;
        let (w, h) = ((m.right - m.left) as f32 / scale, (base_h + rem * flyouts::ROOM).min(tallest));
        let phys = |v: f32| (v * scale).round() as i32;
        let (x, y) = (m.left, m.bottom - phys(h));
        if self.fitted != (w, h, x, y) {
            self.fitted = (w, h, x, y);
            self.clip.clear();
            window.resize(size(px(w), px(h)));
            use windows::Win32::UI::WindowsAndMessaging::{HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOSIZE, SetWindowPos};
            let _ = unsafe { SetWindowPos(handle(self.hwnd), Some(HWND_TOPMOST), x, y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE) };
        }
        // until the icons are back down
        let magnified = self.scales.values().any(|s| *s > 1.0);
        let open = self.hovered || magnified || !self.thumbs.is_empty() || self.menu_open.get();
        let mut clip = vec![if open {
            [0, phys((h - base_h - rem * 13.0).max(0.0)), phys(w), phys(h)]
        } else {
            let (left, top) = (f32::from(bar.origin.x), f32::from(bar.origin.y));
            [phys(left - margin), phys(top - margin), phys(left + f32::from(bar.size.width) + margin), phys(h)]
        }];
        if self.panels.open.is_some() {
            let p = self.panels.rect.get();
            // a context menu may reach out of the panel
            clip.push(if p.size.width > px(0.0) && !self.menu_open.get() {
                let (left, top) = (f32::from(p.origin.x), f32::from(p.origin.y));
                [phys(left - margin), phys(top - margin), phys(left + f32::from(p.size.width) + margin), phys(top + f32::from(p.size.height) + margin)]
            } else {
                // not painted yet
                [0, 0, phys(w), phys(h)]
            });
        }
        if self.clip != clip {
            set_region(self.hwnd, &clip);
            self.clip = clip;
        }
        let want = (!self.feed.autohide).then(|| (taskbar::tray_id(), phys(base_h)));
        if want != self.reserved {
            match want {
                Some((_, height)) => taskbar::reserve(self.hwnd, height),
                None => taskbar::unreserve(self.hwnd),
            }
            self.reserved = want;
        }
    }

    fn toggle_pin(&mut self, target: &Target, cx: &mut Context<Self>) {
        if dock::toggle_pin(&mut self.pins, target) {
            dock::save_pins(&self.pins);
            self.refresh_items();
            cx.notify();
        }
    }

    fn move_pin(&mut self, from: &str, to: &str, cx: &mut Context<Self>) {
        if dock::move_pin(&mut self.pins, from, to) {
            dock::save_pins(&self.pins);
            self.refresh_items();
            cx.notify();
        }
    }

    /// The resting centres are taken on the way in, while nothing is magnified.
    fn point_at(&mut self, x: Pixels, cx: &mut Context<Self>) {
        let bar = self.bar.get();
        let centre = |b: &Bounds<Pixels>| f32::from(b.origin.x) + f32::from(b.size.width) / 2.0;
        let middle = centre(&bar);
        if self.pointer_x.is_none() && self.scales.values().all(|s| *s <= 1.0) {
            self.rest = self.slots.borrow().iter().map(|(k, b)| (k.clone(), centre(b) - middle)).collect();
        }
        self.hovered = true;
        self.pointer_x = self.over_apps(x).then(|| f32::from(x) - middle);
        cx.notify();
    }

    fn over_apps(&self, x: Pixels) -> bool {
        let slots = self.slots.borrow();
        let left = slots.values().map(|b| b.origin.x).min_by(|a, b| f32::from(*a).total_cmp(&f32::from(*b)));
        let right = slots.values().map(|b| b.origin.x + b.size.width).max_by(|a, b| f32::from(*a).total_cmp(&f32::from(*b)));
        left.zip(right).is_some_and(|(left, right)| x >= left && x <= right)
    }

    fn scale_of(&self, key: &str, slot: f32) -> f32 {
        match (self.pointer_x, self.rest.get(key)) {
            (Some(x), Some(rest)) if !self.menu_open.get() && self.panels.open.is_none() => magnify((x - rest) / slot),
            _ => 1.0,
        }
    }

    fn ease_scales(&mut self, window: &mut Window) {
        let now = std::time::Instant::now();
        // the first frame after a rest must not jump the whole way
        let step = now.duration_since(self.eased).as_secs_f32().min(1.0 / 60.0);
        self.eased = now;
        let k = 1.0 - (-step / EASE).exp();
        let slot = metrics(self.feed.size).0 * self.rem;
        let targets: Vec<(String, f32)> = self.items.iter().map(|i| (i.key.clone(), self.scale_of(&i.key, slot))).collect();
        let mut moving = false;
        for (key, target) in targets {
            let scale = self.scales.entry(key).or_insert(1.0);
            *scale += (target - *scale) * k;
            if (target - *scale).abs() < 0.005 {
                *scale = target;
            } else {
                moving = true;
            }
        }
        if moving {
            window.request_animation_frame();
        }
    }

    fn name_of(&self, item: &Item) -> String {
        self.names.get(&item.key).cloned().or_else(|| item.target.as_ref().map(Target::name)).unwrap_or_else(|| item.title.clone())
    }

    /// On the screen, in physical pixels.
    fn icon_rect(&self, key: &str, scale: f32) -> Option<windows::Win32::Foundation::RECT> {
        let b = *self.slots.borrow().get(key)?;
        let (_, r) = taskbar::pointer_and_rect(self.hwnd)?;
        let phys = |v: Pixels| (f32::from(v) * scale).round() as i32;
        let (left, top) = (r.left + phys(b.origin.x), r.top + phys(b.origin.y));
        Some(windows::Win32::Foundation::RECT { left, top, right: left + phys(b.size.width), bottom: top + phys(b.size.height) })
    }

    /// Not a tooltip: that waits, does not follow the magnified icon, and misses a button entered again.
    fn name_label(&self, window: &Window, c: Colors, cx: &Context<Self>) -> Option<AnyElement> {
        if self.menu_open.get() || self.panels.open.is_some() || (self.preview.is_some() && !self.thumbs.is_empty()) {
            return None;
        }
        let bar = self.bar.get();
        let x = f32::from(bar.origin.x) + f32::from(bar.size.width) / 2.0 + self.pointer_x?;
        let slots = self.slots.borrow();
        let shown: Vec<_> = self.items.iter().filter_map(|i| Some((i, *slots.get(&i.key)?))).collect();
        let edges = |b: &Bounds<Pixels>| (f32::from(b.origin.x), f32::from(b.origin.x + b.size.width));
        let (item, b) = shown[nearest(x, shown.iter().map(|(_, b)| edges(b)))?];
        let name = SharedString::from(self.name_of(item).replace(['\r', '\n'], " "));
        let rem = f32::from(window.rem_size());
        let (font_size, pad, view) = (rem * 0.75, rem * 0.5, window.viewport_size());
        let mut style = window.text_style();
        style.font_family = cx.theme().font_family.clone();
        let text_w = window.text_system().shape_line(name.clone(), px(font_size), &[style.to_run(name.len())], None).width;
        // a pixel more than measured, or rounding could cut the last letter off
        let width = (f32::from(text_w).ceil() + 1.0 + 2.0 * pad + 2.0).min(rem * 16.0);
        let (left, right) = edges(&b);
        Some(
            div()
                .absolute()
                .left(px(centred((left + right) / 2.0, width, f32::from(view.width), rem * 0.5)))
                .bottom(view.height - b.origin.y + px(rem * 0.375))
                .w(px(width))
                .px(px(pad))
                .py_0p5()
                .rounded(cx.theme().radius)
                .border_1()
                .border_color(c.border)
                .bg(c.surface)
                .text_color(c.text)
                .text_size(px(font_size))
                .truncate()
                .child(name)
                .into_any_element(),
        )
    }

    fn item(&self, item: &Item, c: Colors, cx: &mut Context<Self>) -> AnyElement {
        let (slot, icon_size) = metrics(self.feed.size);
        let scale = self.scales.get(&item.key).copied().unwrap_or(1.0);
        let (slot, icon_size) = (slot * scale, icon_size * scale);
        let running = !item.windows.is_empty();
        let active = item.windows.contains(&self.foreground);
        let group: SharedString = format!("dock-item:{}", item.key).into();
        let image = self.icons.get(&item.key).cloned().flatten();
        let icon = div().size(rems(icon_size)).flex().items_center().justify_center().child(match image.clone() {
            Some(image) => img(image).object_fit(ObjectFit::Contain).size_full().into_any_element(),
            None => Icon::new(Glyph::AppWindow).size(rems(icon_size)).text_color(c.muted).into_any_element(),
        });
        // shape as well as colour
        let indicator = div().h_0p5().rounded_full().when(running, |d| if active { d.w_4().bg(c.primary) } else { d.w_1().bg(c.muted) });
        let view = cx.entity().downgrade();
        let hover_key = item.key.clone();
        let clear = gpui_kit::transparent_black();
        let button = Button::new(group.clone())
            .custom(ButtonCustomVariant::new(cx).color(clear).hover(clear).active(clear).foreground(c.text))
            .size(rems(slot))
            // Button's own padding would clip the icon
            .p_0()
            .group(group.clone())
            .child(v_flex().items_center().child(icon).child(indicator))
            .on_hover({
                let view = view.clone();
                move |hovered, _, cx| {
                    if *hovered {
                        let _ = view.update(cx, |v, cx| v.open_preview(&hover_key, cx));
                    }
                }
            })
            .on_click({
                let (view, item) = (view.clone(), item.clone());
                move |_, window, cx| {
                    let foreground = view.upgrade().map_or(0, |v| v.read(cx).foreground);
                    match dock::on_click(&item, foreground, taskbar::minimized) {
                        Some(Click::Launch(target)) => taskbar::launch(&target),
                        Some(Click::Focus(h)) => move_window(&view, &item.key, h, true, window, cx),
                        Some(Click::Minimize(h)) => {
                            // a second click must not wait for Windows to say that the window is no longer in front
                            let _ = view.update(cx, |v, _| v.foreground = 0);
                            move_window(&view, &item.key, h, false, window, cx);
                        }
                        None => {}
                    }
                }
            });
        let menu_open = self.menu_open.clone();
        let menu_item = item.clone();
        let menu_view = view.clone();
        let button = button.context_menu(move |mut menu, _, mcx| {
            menu_open.track(&menu_view, mcx);
            let view_opened = menu_view.clone();
            mcx.defer(move |cx| {
                // DWM draws the live previews over the menu
                let _ = view_opened.update(cx, |v, cx| {
                    v.close_preview();
                    cx.notify();
                });
            });
            if let Some(target) = menu_item.target.clone() {
                let pin = target.clone();
                let view = menu_view.clone();
                let (label, glyph) = if menu_item.pinned { ("Unpin from dock", Glyph::PinOff) } else { ("Pin to dock", Glyph::Pin) };
                menu = menu.item(PopupMenuItem::new(label).icon(Icon::new(glyph)).on_click(move |_, _, cx| {
                    let _ = view.update(cx, |v, cx| v.toggle_pin(&pin, cx));
                }));
                let again = target.clone();
                menu = menu.item(PopupMenuItem::new("New window").icon(Icon::new(Glyph::Plus)).on_click(move |_, _, _| taskbar::launch(&again)));
                if let Some(exe) = target.exe().map(std::path::Path::to_path_buf) {
                    let elevated = exe.clone();
                    menu = menu
                        .item(PopupMenuItem::new("Open file location").icon(Icon::new(Glyph::FolderOpen)).on_click(move |_, _, _| taskbar::open_location(&exe)))
                        .item(
                            PopupMenuItem::new("Run as administrator")
                                .icon(Icon::new(Glyph::ShieldCheck))
                                .on_click(move |_, _, _| taskbar::run_as_admin(&elevated, "")),
                        );
                }
            }
            if !menu_item.windows.is_empty() {
                let windows = menu_item.windows.clone();
                let label = if windows.len() > 1 { "Close all windows" } else { "Close window" };
                let ending = taskbar::can_end(&windows).then(|| windows.clone());
                menu = menu
                    .separator()
                    .item(PopupMenuItem::new(label).icon(Icon::new(Glyph::X)).on_click(move |_, _, _| windows.iter().for_each(|w| taskbar::close(*w))));
                if let Some(windows) = ending {
                    menu = menu.item(PopupMenuItem::new("End task").icon(Icon::new(Glyph::CircleX)).on_click(move |_, _, _| taskbar::end_task(&windows)));
                }
            }
            menu
        });

        let slots = self.slots.clone();
        let key = item.key.clone();
        let again = item.target.clone();
        let mut slot_el = div()
            .id(SharedString::from(format!("dock-slot:{}", item.key)))
            .relative()
            .rounded(cx.theme().radius)
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| this.point_at(e.position.x, cx)))
            .child(button)
            // pinned to the corner: without it an absolute child is measured below the button
            .child(canvas(move |b, _, _| slots.borrow_mut().insert(key, b), |_, _, _, _| {}).absolute().top_0().left_0().size_full())
            .on_mouse_up(MouseButton::Middle, move |_, _, _| {
                if let Some(t) = &again {
                    taskbar::launch(t);
                }
            });
        if item.pinned {
            let drag = DragPin { key: item.key.clone(), image };
            let to = item.key.clone();
            slot_el = slot_el
                .on_drag(drag, |pin, _, _, cx| cx.new(|_| pin.clone()))
                .drag_over::<DragPin>(move |s, _, _, _| s.bg(c.hover))
                .on_drop(cx.listener(move |this, pin: &DragPin, _, cx| this.move_pin(&pin.key, &to, cx)));
        }
        slot_el.into_any_element()
    }

    /// Fades in and out, and travels from one button to the next with the pictures inside it.
    fn preview_panel(&mut self, window: &mut Window, c: Colors, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.thumbs.is_empty() {
            return None;
        }
        let now = Instant::now();
        // the first frame after a rest must not jump the whole way
        let step = now.duration_since(self.peek_moved).as_secs_f32().min(1.0 / 60.0);
        self.peek_moved = now;
        let goal = if self.preview.is_some() { 1.0 } else { 0.0 };
        self.peek += (goal - self.peek).clamp(-step / FADE, step / FADE);
        if self.preview.is_none() && self.peek <= 0.0 {
            self.close_preview();
            return None;
        }
        let key = self.peeked.clone();
        let anchor = *self.slots.borrow().get(&key)?;
        let rem = f32::from(window.rem_size());
        let (shot_h, min_w, max_w) = (rem * 6.0, rem * 4.5, rem * 10.0);
        let widths: Vec<f32> = self.thumbs.iter().map(|(_, _, (w, h))| (shot_h * *w as f32 / *h as f32).clamp(min_w, max_w)).collect();
        let (pad, gap) = (rem * 0.375, rem * 0.25);
        let panel_w = widths.iter().map(|w| w + 2.0 * pad).sum::<f32>() + gap * (widths.len() as f32 - 1.0) + 2.0 * gap + 2.0;
        let window_w = f32::from(window.viewport_size().width);
        // the resting place, so the live pictures do not chase the magnifying icon
        let bar = self.bar.get();
        let center = match self.rest.get(&key) {
            Some(rest) => f32::from(bar.origin.x) + f32::from(bar.size.width) / 2.0 + rest,
            None => f32::from(anchor.origin.x) + f32::from(anchor.size.width) / 2.0,
        };
        let k = 1.0 - (-step / EASE).exp();
        let (from_x, from_w) = self.peek_at.unwrap_or((center, panel_w));
        let (at_x, at_w) = (glide(from_x, center, k), glide(from_w, panel_w, k));
        self.peek_at = Some((at_x, at_w));
        if self.peek != goal || (at_x, at_w) != (center, panel_w) {
            window.request_animation_frame();
        }
        // on the way, the cards share what the panel has of its new width
        let pictures: f32 = widths.iter().sum();
        let share = ((at_w - (panel_w - pictures)) / pictures).max(0.0);
        let (panel_w, left) = (at_w, centred(at_x, at_w, window_w, rem * 0.5));
        let (alpha, scale) = (self.peek, window.scale_factor());
        let lift = gap * 2.0 + metrics(self.feed.size).0 * MAGNIFY * rem;
        let bottom = f32::from(window.viewport_size().height) - f32::from(self.bar.get().origin.y) + lift;
        let panel = self.panel.clone();
        let name = self.items.iter().find(|i| i.key == key).map(|i| self.name_of(i)).unwrap_or_default();
        let view = cx.entity().downgrade();
        let cards: Vec<AnyElement> =
            self.thumbs
                .iter()
                .zip(widths)
                .map(|((w, thumb, source), width)| {
                    let (hwnd, thumb, source, width) = (*w, thumb.clone(), *source, width * share);
                    let title = self.titles.get(&hwnd).cloned().unwrap_or_default();
                    let (view, key) = (view.clone(), key.clone());
                    v_flex()
                        .id(SharedString::from(format!("dock-preview:{hwnd}")))
                        .w(px(width + 2.0 * pad))
                        .p(px(pad))
                        .gap_1()
                        .rounded(cx.theme().radius)
                        .hover(move |s| s.bg(c.hover))
                        .on_click(move |_, window, cx| move_window(&view, &key, hwnd, true, window, cx))
                        .child(
                            h_flex().gap_1().items_center().child(div().flex_1().min_w_0().text_xs().truncate().child(title)).child(
                                Button::new(SharedString::from(format!("dock-preview-close:{hwnd}")))
                                    .ghost()
                                    .xsmall()
                                    .icon(Icon::new(Glyph::X))
                                    .tooltip("Close window")
                                    .on_click(move |_, _, _| taskbar::close(hwnd)),
                            ),
                        )
                        // DWM draws the live picture here, placed in the same frame as the panel
                        .child(
                            div().w(px(width)).h(px(shot_h)).relative().child(
                                canvas(|_, _, _| (), move |b, _, _, _| show_thumb(&thumb, source, b, scale, alpha)).absolute().top_0().left_0().size_full(),
                            ),
                        )
                        .into_any_element()
                })
                .collect();
        Some(
            v_flex()
                .id("dock-previews")
                .absolute()
                .left(px(left))
                .bottom(px(bottom))
                .w(px(panel_w))
                .p(px(gap))
                .gap(px(gap))
                .rounded(cx.theme().radius_lg)
                .border_1()
                .border_color(c.border)
                .bg(c.surface)
                .text_color(c.text)
                .shadow_lg()
                .opacity(alpha)
                .child(canvas(move |b, _, _| panel.set(b), |_, _, _, _| {}).absolute().top_0().left_0().size_full())
                .child(div().w_full().px(px(pad)).text_xs().text_center().truncate().child(name))
                .child(h_flex().gap(px(gap)).children(cards))
                .into_any_element(),
        )
    }

    fn status(&self, c: Colors, slot: f32, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = Vec::new();
        if let Some((title, artist, playing, _)) = &self.feed.media {
            let line = if artist.is_empty() { title.clone() } else { format!("{artist} – {title}") };
            out.push(
                h_flex()
                    .id("dock-media")
                    .gap_0p5()
                    // room to the separators on both sides
                    .px_1p5()
                    .items_center()
                    .children(self.logo.clone().map(|logo| img(logo).size_4()))
                    .child(div().max_w(rems(7.0)).px_1().text_xs().truncate().child(line))
                    .child(media_button("dock-media-prev", Glyph::SkipBack, "Previous", media::Cmd::Prev))
                    .child(media_button(
                        "dock-media-toggle",
                        if *playing { Glyph::Pause } else { Glyph::Play },
                        if *playing { "Pause" } else { "Play" },
                        media::Cmd::Toggle,
                    ))
                    .child(media_button("dock-media-next", Glyph::SkipForward, "Next", media::Cmd::Next))
                    .into_any_element(),
            );
            // the song keeps to itself
            out.push(div().w_px().h(rems(slot * 0.6)).mx_0p5().bg(c.border).into_any_element());
        }
        if self.feed.tray {
            out.push(self.panel_button(status_button("dock-tray-icons", Glyph::ChevronUp, "Tray icons", slot), Flyout::Tray, cx).into_any_element());
        }
        if let Some((temp, code)) = self.feed.weather {
            let button = Button::new("dock-weather")
                .ghost()
                .h(rems(slot))
                .px_1()
                .tooltip(crate::weather::describe(code))
                .tooltip_placement(Placement::Top)
                .child(h_flex().gap_1().items_center().child(Icon::new(weather_glyph(code)).size_4()).child(div().text_sm().child(format!("{temp:.0}°"))));
            out.push(self.panel_button(button, Flyout::System, cx).into_any_element());
        }
        if let Some((cpu, ram)) = self.feed.readings {
            out.push(
                v_flex()
                    .px_0p5()
                    .text_xs()
                    .line_height(rems(0.9))
                    .text_color(c.muted)
                    .child(format!("CPU {cpu:.0}%"))
                    .child(format!("RAM {ram:.0}%"))
                    .into_any_element(),
            );
        }
        if self.feed.network {
            let (glyph, tip) = match self.online {
                Some(false) if !self.wired => (Glyph::WifiOff, "No internet"),
                Some(false) => (Glyph::EthernetPort, "Ethernet, no internet"),
                _ if self.wired => (Glyph::EthernetPort, "Connected by Ethernet"),
                Some(true) => (Glyph::Wifi, "Connected to the internet"),
                None => (Glyph::Wifi, "Network"),
            };
            out.push(self.panel_button(status_button("dock-network", glyph, tip, slot), Flyout::Wifi, cx).into_any_element());
        }
        if let Some((level, muted)) = self.volume {
            let tip = if muted { "Muted. Scroll to change".to_owned() } else { format!("Volume {:.0}%. Scroll to change", level * 100.0) };
            out.push(
                div()
                    .id("dock-volume-scroll")
                    .on_scroll(move |e, _, _| {
                        let dy = f32::from(e.delta.pixel_delta(px(20.0)).y);
                        if dy != 0.0
                            && let Some(m) = mixer::Master::new()
                            && let Some((now, _)) = m.read()
                        {
                            m.set_level(now + 0.02 * dy.signum());
                        }
                    })
                    .child(self.panel_button(status_button("dock-volume", volume_glyph(level, muted), &tip, slot), Flyout::Sound, cx))
                    .into_any_element(),
            );
        }
        if let Some((pct, charging)) = self.feed.battery {
            let glyph = battery_glyph(pct, charging);
            let button = Button::new("dock-battery")
                .ghost()
                .h(rems(slot))
                .px_1()
                .tooltip(format!("{pct}%{}", if charging { ", charging" } else { "" }))
                .tooltip_placement(Placement::Top)
                .child(h_flex().gap_1().items_center().child(Icon::new(glyph).size_4()).child(div().text_xs().child(format!("{pct}%"))));
            out.push(self.panel_button(button, Flyout::System, cx).into_any_element());
        }
        out
    }
}

/// Not from inside the view's `update`: Windows may message the dock's own window meanwhile.
fn move_window(view: &gpui_kit::WeakEntity<DockView>, key: &str, h: isize, forward: bool, window: &Window, cx: &gpui_kit::App) {
    let icon = view.upgrade().and_then(|v| v.read(cx).icon_rect(key, window.scale_factor()));
    genie::run(h, icon, forward);
}

fn status_button(id: &'static str, glyph: Glyph, tip: &str, slot: f32) -> Button {
    Button::new(id)
        .ghost()
        .w(rems(slot * 0.65))
        .h(rems(slot))
        .p_0()
        .tooltip(tip.to_owned())
        .tooltip_placement(Placement::Top)
        .child(Icon::new(glyph).size(rems(slot * 0.4)))
}

fn media_button(id: &'static str, glyph: Glyph, tip: &'static str, cmd: media::Cmd) -> Button {
    let cmd = Rc::new(RefCell::new(Some(cmd)));
    Button::new(id).ghost().xsmall().icon(Icon::new(glyph)).tooltip(tip).tooltip_placement(Placement::Top).on_click(move |_, _, _| {
        if let Some(c) = cmd.borrow_mut().take() {
            send_media(c);
        }
    })
}

fn weather_glyph(code: u8) -> Glyph {
    match code {
        0 => Glyph::Sun,
        1..=3 => Glyph::CloudSun,
        45 | 48 => Glyph::CloudFog,
        51..=67 | 80..=82 => Glyph::CloudRain,
        71..=77 | 85 | 86 => Glyph::CloudSnow,
        95..=99 => Glyph::CloudLightning,
        _ => Glyph::Cloud,
    }
}

impl Render for DockView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // right after this frame, not at the next tick
        let view = cx.entity().downgrade();
        window.on_next_frame(move |window, cx| {
            let _ = view.update(cx, |v, _| {
                v.fit(window);
                if !v.shown && v.slide >= 1.0 {
                    show_window(v.hwnd, false);
                }
            });
        });
        let theme = cx.theme();
        let c = Colors {
            surface: theme.popover.opacity(0.94),
            text: theme.popover_foreground,
            border: theme.border,
            muted: theme.muted_foreground,
            primary: theme.primary,
            hover: theme.accent,
        };
        let radius = theme.radius_lg;
        self.rem = f32::from(window.rem_size());
        let (slot, ..) = metrics(self.feed.size);
        let bar = self.bar.clone();
        self.ease_scales(window);
        let drop = self.ease_slide(window);
        let items: Vec<_> = self.items.iter().map(|i| self.item(i, c, cx)).collect();
        let status = self.status(c, slot, cx);
        let bell = self.bell(c, slot, cx);
        let preview = self.preview_panel(window, c, cx);
        let label = self.name_label(window, c, cx);
        let flyout = self.flyout(window, c, cx);
        // a click outside the window takes the focus, which closes the panel too
        let keys = cx.listener(|this, e: &KeyDownEvent, _, cx| {
            if e.keystroke.key == "escape" && this.panels.open.is_some() {
                this.dismiss_flyout(cx);
            }
        });
        let outside = cx.listener(|this, e: &MouseDownEvent, _, cx| {
            if this.panels.open.is_some() && !this.menu_open.get() && !this.panels.rect.get().contains(&e.position) && !this.bar.get().contains(&e.position) {
                this.dismiss_flyout(cx);
            }
        });
        let system = self.panel_button(status_button("dock-system", Glyph::SlidersHorizontal, "System", slot), Flyout::System, cx);
        let clock = self.panel_button(
            Button::new("dock-clock").ghost().h(rems(slot)).px_1().tooltip("Calendar").tooltip_placement(Placement::Top).child(
                v_flex()
                    .items_end()
                    .text_xs()
                    .line_height(rems(0.9))
                    .child(div().child(self.clock.0.clone()))
                    .child(div().text_color(c.muted).child(self.clock.1.clone())),
            ),
            Flyout::Calendar,
            cx,
        );
        // leaving is the ticker's to notice: the pointer may only have moved up onto a magnified icon
        let hover = cx.listener(|this, hovered: &bool, _, cx| {
            this.hovered |= *hovered;
            cx.notify();
        });
        let follow = cx.listener(|this, e: &MouseMoveEvent, _, cx| this.point_at(e.position.x, cx));
        let start = Button::new("dock-start")
            .ghost()
            .size(rems(slot))
            .tooltip("Start")
            .tooltip_placement(Placement::Top)
            .child(Icon::new(Glyph::LayoutGrid).size(rems(slot * 0.5)).text_color(c.primary));
        let start = if self.feed.start { self.panel_button(start, Flyout::Start, cx) } else { start.on_click(|_, _, _| taskbar::press_win(None)) };
        let separator = || div().w_px().h(rems(slot * 0.6)).bg(c.border);
        let root = div().size_full().relative().top(px(drop)).flex().flex_col().justify_end().items_center().pb_1();
        root.track_focus(&self.panels.focus)
            .on_key_down(keys)
            .on_mouse_down(MouseButton::Left, outside)
            .children(preview)
            .children(label)
            .children(flyout)
            .child(
                h_flex()
                    .id("dock")
                    .flex_none()
                    .relative()
                    .p_0p5()
                    .gap_0p5()
                    .items_center()
                    .text_color(c.text)
                    .on_hover(hover)
                    .on_mouse_move(follow)
                    // a layer behind the icons: GPUI draws a border over children, which would cut through magnified icons
                    .child(div().absolute().top_0().left_0().size_full().rounded(radius).border_1().border_color(c.border).bg(c.surface).shadow_lg())
                    .child(canvas(move |b, _, _| bar.set(b), |_, _, _, _| {}).absolute().top_0().left_0().size_full())
                    .child(start)
                    .child(separator())
                    // a fixed height, so magnified icons grow upward out of the bar
                    .child(h_flex().h(rems(slot)).items_end().gap_0p5().children(items))
                    .child(separator())
                    .children(status)
                    .child(system)
                    .child(bell)
                    .child(clock)
                    .child(
                        Button::new("dock-show-desktop")
                            .ghost()
                            .h(rems(slot))
                            .tooltip("Show desktop")
                            .tooltip_placement(Placement::Top)
                            .child(Icon::new(Glyph::Monitor).size_4())
                            .on_click(|_, _, _| taskbar::press_win(Some(b'D'))),
                    ),
            )
    }
}

fn handle(h: isize) -> windows::Win32::Foundation::HWND {
    windows::Win32::Foundation::HWND(h as *mut std::ffi::c_void)
}

fn show_window(h: isize, show: bool) {
    use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOWNOACTIVATE, ShowWindow};
    let _ = unsafe { ShowWindow(handle(h), if show { SW_SHOWNOACTIVATE } else { SW_HIDE }) };
}

/// Windows owns the region once it is set.
pub(crate) fn set_region(h: isize, rects: &[[i32; 4]]) {
    use windows::Win32::Graphics::Gdi::{CombineRgn, CreateRectRgn, DeleteObject, RGN_OR, SetWindowRgn};
    // SAFETY: every region is made here; the parts are deleted here, and `all` is Windows' after the last call.
    unsafe {
        let all = CreateRectRgn(0, 0, 0, 0);
        for [left, top, right, bottom] in rects {
            let part = CreateRectRgn(*left, *top, *right, *bottom);
            CombineRgn(Some(all), Some(all), Some(part), RGN_OR);
            let _ = DeleteObject(part.into());
        }
        SetWindowRgn(handle(h), Some(all), true);
    }
}

fn set_topmost(h: isize) {
    use windows::Win32::UI::WindowsAndMessaging::{HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos};
    let _ = unsafe { SetWindowPos(handle(h), Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) };
}

/// The dock takes no focus on a click, so the user's window stays in front; a right click does, for the menu's keyboard.
fn prepare_window(h: isize) {
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetWindowLongPtrW, MA_NOACTIVATE, SW_HIDE, SetWindowLongPtrW, SetWindowTextW, ShowWindow, WM_ENDSESSION, WM_MOUSEACTIVATE, WM_RBUTTONDOWN,
        WS_EX_NOACTIVATE,
    };
    unsafe extern "system" fn on_message(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM, _id: usize, _data: usize) -> LRESULT {
        if msg == WM_ENDSESSION && wparam.0 != 0 {
            taskbar::restore_if_hidden();
        }
        if msg == WM_MOUSEACTIVATE && (lparam.0 >> 16) as u32 & 0xFFFF != WM_RBUTTONDOWN {
            return LRESULT(MA_NOACTIVATE as isize);
        }
        unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
    }
    if h == 0 {
        return;
    }
    crate::platform::strip_window_frame(h);
    unsafe {
        let ex = GetWindowLongPtrW(handle(h), GWL_EXSTYLE);
        SetWindowLongPtrW(handle(h), GWL_EXSTYLE, ex | WS_EX_NOACTIVATE.0 as isize);
        let _ = SetWindowTextW(handle(h), &windows::core::HSTRING::from(TITLE));
        let _ = SetWindowSubclass(handle(h), Some(on_message), 2, 0);
        let _ = ShowWindow(handle(h), SW_HIDE);
    }
}

/// GPUI's atlas wants BGRA.
fn render_image((size, rgba): ([usize; 2], Vec<u8>), side: u32) -> Option<Arc<RenderImage>> {
    let full = image::RgbaImage::from_raw(size[0] as u32, size[1] as u32, rgba)?;
    let mut buf = image::imageops::resize(&full, side, side, image::imageops::FilterType::Lanczos3);
    round_corners(&mut buf);
    for px in buf.pixels_mut() {
        px.0.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buf)])))
}

/// So square tiles sit evenly beside round ones, as in the macOS dock.
fn round_corners(icon: &mut image::RgbaImage) {
    let (w, h) = (icon.width() as f32, icon.height() as f32);
    let r = w.min(h) * 0.22;
    for (x, y, p) in icon.enumerate_pixels_mut() {
        let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
        let (dx, dy) = ((r - x.min(w - x)).max(0.0), (r - y.min(h - y)).max(0.0));
        let inside = (r - dx.hypot(dy) + 0.5).clamp(0.0, 1.0);
        p.0[3] = (f32::from(p.0[3]) * inside).round() as u8;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_weather_code_has_an_icon_and_rain_is_rain() {
        assert!(matches!(weather_glyph(0), Glyph::Sun));
        assert!(matches!(weather_glyph(63), Glyph::CloudRain));
        assert!(matches!(weather_glyph(75), Glyph::CloudSnow));
        assert!(matches!(weather_glyph(200), Glyph::Cloud));
    }

    #[test]
    fn square_icons_get_round_corners_and_keep_their_middle() {
        let mut icon = image::RgbaImage::from_pixel(56, 56, image::Rgba([10, 20, 30, 255]));
        round_corners(&mut icon);
        assert_eq!(icon.get_pixel(0, 0).0[3], 0);
        assert_eq!(icon.get_pixel(55, 55).0[3], 0);
        assert_eq!(icon.get_pixel(28, 0).0[3], 255);
        assert_eq!(icon.get_pixel(28, 28).0, [10, 20, 30, 255]);
    }

    #[test]
    fn magnification_is_largest_under_the_pointer_and_fades_out() {
        assert!((magnify(0.0) - (1.0 + MAGNIFY)).abs() < 1e-6);
        assert!(magnify(1.0) > magnify(2.0) && magnify(1.0) == magnify(-1.0));
        assert!((magnify(MAGNIFY_REACH) - 1.0).abs() < 1e-6 && (magnify(9.0) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn the_preview_panel_travels_to_the_next_button_and_stops_there() {
        let mut x = 100.0;
        let mut steps = 0;
        while x != 400.0 {
            let next = glide(x, 400.0, 0.3);
            assert!(next > x && next <= 400.0);
            (x, steps) = (next, steps + 1);
        }
        assert!(steps > 5 && steps < 30, "{steps}");
        assert_eq!(glide(400.0, 400.0, 0.3), 400.0);
    }

    #[test]
    fn a_name_is_centred_on_its_icon_and_stays_on_the_screen() {
        assert_eq!(centred(500.0, 100.0, 1920.0, 8.0), 450.0);
        assert_eq!(centred(20.0, 100.0, 1920.0, 8.0), 8.0);
        assert_eq!(centred(1900.0, 100.0, 1920.0, 8.0), 1812.0);
        assert_eq!(centred(50.0, 300.0, 200.0, 8.0), 8.0, "wider than the window");
    }

    #[test]
    fn the_name_belongs_to_the_icon_under_the_pointer_and_does_not_blink_in_a_gap() {
        let spans = [(0.0, 40.0), (42.0, 100.0), (102.0, 140.0)];
        let at = |x| nearest(x, spans.into_iter());
        assert_eq!((at(5.0), at(45.0), at(139.0)), (Some(0), Some(1), Some(2)));
        assert_eq!((at(40.5), at(41.5), at(-9.0)), (Some(0), Some(1), Some(0)));
        assert_eq!(nearest(1.0, std::iter::empty()), None);
    }

    #[test]
    fn icon_sizes_grow_and_fit_their_slot() {
        let sizes: Vec<_> = (0..3).map(metrics).collect();
        assert!(sizes.windows(2).all(|w| w[0].0 < w[1].0 && w[0].1 < w[1].1));
        assert!(sizes.iter().all(|(slot, icon)| icon < slot));
        assert_eq!(metrics(9), metrics(1), "an unknown size from the file is medium");
    }
}
