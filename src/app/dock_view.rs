//! The dock that replaces the Windows taskbar: a floating bar at the bottom centre of the main screen with Start, the
//! pinned and running programs (with live window previews), a status cluster whose buttons open Camel's own panels
//! (`flyouts`), the clock and show desktop. Built with GPUI Kit components in a window of its own; `features::dock` decides
//! what it shows and `services::taskbar` does what it asks of Windows.
//!
//! The notch owns the settings and the services (media, battery, weather, CPU) and hands the dock a `Feed` every tick;
//! the dock's own ticker notices, hides or gives back the taskbar, and shows or hides itself.

mod flyouts;

use self::flyouts::{Flyout, Panels, battery_glyph, volume_glyph};
pub(crate) use self::flyouts::{Info, wants_info};
pub(in crate::app) use self::flyouts::{record, take_page};
use crate::dock::{self, Click, Item, Target};
use crate::{media, mixer, monitor, shell_icon, taskbar, ui};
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
use std::time::Duration;

/// What the notch hands the dock every tick: the dock's settings, and the readings of the services it already runs.
/// A status item is `None` (or off) when its switch is off or there is nothing to show.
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
    /// CPU and memory use in percent.
    pub(crate) readings: Option<(f32, f32)>,
    /// The button that shows the other programs' tray icons.
    pub(crate) tray: bool,
    /// What the system panel shows, while it is open.
    pub(crate) info: Option<Info>,
}

static FEED: Mutex<Option<Feed>> = Mutex::new(None);
static MEDIA_COMMANDS: Mutex<Vec<media::Cmd>> = Mutex::new(Vec::new());

pub(crate) fn publish(feed: Feed) {
    *FEED.lock().unwrap_or_else(PoisonError::into_inner) = Some(feed);
}

/// The dock's previous, play and next presses, for the notch to pass to the one media service.
pub(crate) fn take_media_commands() -> Vec<media::Cmd> {
    std::mem::take(&mut *MEDIA_COMMANDS.lock().unwrap_or_else(PoisonError::into_inner))
}

fn send_media(cmd: media::Cmd) {
    MEDIA_COMMANDS.lock().unwrap_or_else(PoisonError::into_inner).push(cmd);
}

const TITLE: &str = "Camel Dock";
/// Icon pixels asked of the shell: sharp up to the large size at 200% scale.
const ICON_PX: i32 = 96;
/// Icon pixels handed to GPUI at 100% scale. It samples without mipmaps, so a 96 px picture drawn at 30 px comes out
/// jagged; this is about twice the resting size and a little over the magnified one.
const DRAWN_PX: f32 = 64.0;
/// Time constant of the magnification: how quickly an icon catches up with the pointer, in seconds.
const EASE: f32 = 0.045;
/// Ticks the pointer must be gone before the dock lets go of its preview and magnification. The window widens on
/// hover, and until it has been painted again the measured buttons do not line up with the pointer.
const LEAVE_TICKS: u8 = 4;
/// Previews shown for one button; a program with more windows shows its first ones.
const MAX_PREVIEWS: usize = 4;

// The Lucide icons the dock needs beyond GPUI Kit's default set.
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
        EthernetPort
    ]
);

/// GPUI Kit's component icons plus the dock's.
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

type IconReply = (String, Option<([usize; 2], Vec<u8>)>);

/// Slot and icon sizes in rems for the three icon sizes.
fn metrics(size: u8) -> (f32, f32) {
    match size {
        0 => (2.0, 1.5),
        2 => (3.0, 2.5),
        _ => (2.5, 2.0),
    }
}

/// How much larger the biggest icon gets, and how many slots away the growth fades out.
const MAGNIFY: f32 = 0.5;
const MAGNIFY_REACH: f32 = 2.5;

/// The macOS dock curve: the scale of an icon whose resting place is `slots` slot widths from the pointer.
fn magnify(slots: f32) -> f32 {
    let t = (slots.abs() / MAGNIFY_REACH).min(1.0);
    1.0 + MAGNIFY * (t * std::f32::consts::FRAC_PI_2).cos().powi(2)
}

/// The colours one frame needs, copied out of the theme so building the bar does not hold the theme borrowed.
#[derive(Clone, Copy)]
struct Colors {
    surface: Hsla,
    text: Hsla,
    border: Hsla,
    muted: Hsla,
    primary: Hsla,
    hover: Hsla,
}

/// A pinned button being dragged to a new place; it is also what follows the pointer.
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
    /// The setting as this view last acted on it.
    on: bool,
    shown: bool,
    feed: Feed,
    /// The playing app's icon, ready to draw.
    logo: Option<Arc<RenderImage>>,
    pins: Vec<Target>,
    items: Vec<Item>,
    order: Vec<String>,
    titles: HashMap<isize, String>,
    /// The window the user last worked in. A click on the dock leaves it in front, but it is kept apart from the live
    /// foreground anyway, so a click always compares against the user's window.
    foreground: isize,
    icons: HashMap<String, Option<Arc<RenderImage>>>,
    icon_tx: std::sync::mpsc::Sender<IconReply>,
    icon_rx: std::sync::mpsc::Receiver<IconReply>,
    clock: (String, String),
    h24: bool,
    accent: ecolor::Color32,
    master: Option<mixer::Master>,
    volume: Option<(f32, bool)>,
    online: Option<bool>,
    wired: bool,
    online_rx: Option<std::sync::mpsc::Receiver<(Option<bool>, bool)>>,
    /// Sizes measured while painting, in window coordinates: the bar, each button, the preview panel, each preview.
    bar: Rc<Cell<Bounds<Pixels>>>,
    slots: Rc<RefCell<HashMap<String, Bounds<Pixels>>>>,
    panel: Rc<Cell<Bounds<Pixels>>>,
    shots: Rc<RefCell<HashMap<isize, Bounds<Pixels>>>>,
    hovered: bool,
    /// The pointer and each button's resting centre, both as pixels from the bar's centre, which stays put while the
    /// bar widens. `rem` is the window's rem size at the last frame.
    pointer_x: Option<f32>,
    rest: HashMap<String, f32>,
    rem: f32,
    /// Each button's scale on screen, easing towards what the pointer asks for, and when it last moved.
    scales: HashMap<String, f32>,
    eased: std::time::Instant,
    away: u8,
    /// The same count for the preview: the pointer can leave it and still be on the dock.
    preview_away: u8,
    menu_open: Rc<Cell<bool>>,
    /// The button whose windows are previewed, and the live pictures of those windows.
    preview: Option<String>,
    thumbs: Vec<(isize, taskbar::Thumb, (i32, i32))>,
    fitted: (f32, f32, i32, i32),
    /// The parts of the window that are drawn and take the pointer, each as left, top, right, bottom in its own pixels.
    clip: Vec<[i32; 4]>,
    panels: Panels,
    /// Stands in for the taskbar to receive the programs' tray icons, while the dock shows them.
    tray_host: Option<crate::tray::Host>,
    reserved: Option<(isize, i32)>,
    ticks: u32,
    _ticker: Task<()>,
}

/// Opens the dock's window, hidden until the setting is on. `font` is the face the notch uses.
pub(crate) fn open(cx: &mut gpui_kit::App, font: SharedString) {
    Theme::change(ThemeMode::Dark, None, cx);
    Theme::update(cx, |t| {
        t.font_family = font;
        t.colors.primary = crate::gui::text::hsla(ui::accent_color());
        // the window around the bar is see-through; the bar paints its own surface
        t.colors.background = t.transparent;
    });
    // the dock owns these Windows will not undo for it; the watchdog covers what this cannot (a kill)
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

impl DockView {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let hwnd = crate::gui::window::hwnd(window).0 as isize;
        prepare_window(hwnd);
        let ticker = cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                if this.update_in(cx, |view, window, cx| view.tick(window, cx)).is_err() {
                    break;
                }
            }
        });
        let (icon_tx, icon_rx) = std::sync::mpsc::channel();
        Self {
            hwnd,
            on: false,
            shown: false,
            feed: Feed::default(),
            pins: Vec::new(),
            items: Vec::new(),
            order: Vec::new(),
            titles: HashMap::new(),
            foreground: 0,
            icons: HashMap::new(),
            icon_tx,
            icon_rx,
            logo: None,
            clock: (String::new(), String::new()),
            h24: crate::system::use_24h(),
            accent: ui::accent_color(),
            master: None,
            volume: None,
            online: None,
            wired: false,
            online_rx: None,
            bar: Rc::new(Cell::new(Bounds::default())),
            slots: Rc::new(RefCell::new(HashMap::new())),
            panel: Rc::new(Cell::new(Bounds::default())),
            shots: Rc::new(RefCell::new(HashMap::new())),
            hovered: false,
            pointer_x: None,
            rest: HashMap::new(),
            rem: 16.0,
            scales: HashMap::new(),
            eased: std::time::Instant::now(),
            away: 0,
            preview_away: 0,
            menu_open: Rc::new(Cell::new(false)),
            preview: None,
            thumbs: Vec::new(),
            fitted: (0.0, 0.0, 0, 0),
            clip: Vec::new(),
            panels: Panels::new(cx.focus_handle()),
            tray_host: None,
            reserved: None,
            ticks: 0,
            _ticker: ticker,
        }
    }

    /// Runs ten times a second; the costlier reads run on every third or tenth tick.
    fn tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let feed = FEED.lock().unwrap_or_else(PoisonError::into_inner).clone().unwrap_or_default();
        let mut changed = feed != self.feed;
        let art = |f: &Feed| f.media.as_ref().and_then(|m| m.3.clone());
        if art(&feed) != art(&self.feed) {
            self.logo = art(&feed).and_then(|a| render_image((a.size, a.rgba.clone()), a.size[0] as u32));
        }
        self.feed = feed;
        if self.feed.on != self.on {
            self.on = self.feed.on;
            if self.on {
                if !taskbar::hide() {
                    // the taskbar's setting could not be saved, so it is not touched at all
                    self.on = false;
                    return;
                }
                taskbar::spawn_watchdog();
                self.pins = dock::load_pins();
            } else {
                self.close_preview();
                self.tray_host = None;
                self.online_rx = None;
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
            // Explorer brings its taskbar back after it restarts, a screen is added, or the setting is changed in
            // Windows; once a second is soon enough and costs nothing when there is nothing to do
            taskbar::hide();
            set_topmost(self.hwnd);
            if self.ticks % 50 == 1 {
                // a new default output (headphones) is picked up here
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
        changed |= self.tick_flyout(window, cx);
        let volume = if self.feed.volume { self.master.as_ref().and_then(mixer::Master::read) } else { None };
        changed |= volume != self.volume;
        self.volume = volume;
        let accent = ui::accent_color();
        if accent != self.accent {
            self.accent = accent;
            Theme::update(cx, |t| t.colors.primary = crate::gui::text::hsla(accent));
        }

        // the pointer has moved off the bar and its preview, though the bar may not have heard it leave
        let pointer = self.pointer(window);
        // a magnified icon sticks out above the bar and still counts as the dock
        let over_bar = pointer.is_some_and(|p| self.bar.get().contains(&p) || self.slots.borrow().values().any(|b| b.contains(&p)));
        let over_preview = self.preview.as_ref().is_some_and(|key| {
            let on_button = self.slots.borrow().get(key).is_some_and(|b| pointer.is_some_and(|p| b.contains(&p)));
            let (panel, bar) = (self.panel.get(), self.bar.get());
            // down to the bar, not just the panel: the pointer crosses the gap on its way up
            let on_panel =
                pointer.is_some_and(|p| p.x >= panel.origin.x && p.x <= panel.origin.x + panel.size.width && p.y >= panel.origin.y && p.y <= bar.origin.y);
            on_button || on_panel
        });
        self.away = if over_bar || over_preview || self.menu_open.get() { 0 } else { self.away.saturating_add(1) };
        // the preview belongs to its button: on the clock or the status icons it has to go, though that is still the dock
        self.preview_away = if over_preview || self.menu_open.get() { 0 } else { self.preview_away.saturating_add(1) };
        if self.preview.is_some() && self.preview_away >= LEAVE_TICKS {
            self.close_preview();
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
        self.show(!fullscreen && reveal, window);

        if self.ticks.is_multiple_of(3) {
            changed |= self.refresh_items();
        }
        while let Ok((key, rgba)) = self.icon_rx.try_recv() {
            let px = (DRAWN_PX * window.scale_factor()).round() as u32;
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

    /// Reads the windows again and asks for the icons not seen yet. Returns whether the buttons changed.
    fn refresh_items(&mut self) -> bool {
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
                    tx.send((key, rgba))
                });
            }
        }
        if let Some(key) = &self.preview
            && !items.iter().any(|i| &i.key == key && !i.windows.is_empty())
        {
            self.close_preview();
        }
        let changed = items != self.items;
        self.slots.borrow_mut().retain(|key, _| items.iter().any(|i| &i.key == key));
        self.items = items;
        if changed {
            self.sync_thumbs();
        }
        changed
    }

    /// The pointer in window coordinates, when it is over the window.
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
        if !show {
            self.close_preview();
            self.close_flyout();
        }
        use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOWNOACTIVATE, ShowWindow};
        let _ = unsafe { ShowWindow(handle(self.hwnd), if show { SW_SHOWNOACTIVATE } else { SW_HIDE }) };
        if show {
            set_topmost(self.hwnd);
            window.refresh();
        }
    }

    fn open_preview(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.preview.as_deref() == Some(key) || self.menu_open.get() || self.panels.open.is_some() {
            return;
        }
        let has_windows = self.items.iter().any(|i| i.key == key && !i.windows.is_empty());
        self.preview = has_windows.then(|| key.to_owned());
        self.preview_away = 0;
        self.sync_thumbs();
        cx.notify();
    }

    fn close_preview(&mut self) {
        self.preview = None;
        self.thumbs.clear();
    }

    /// Registers a live picture for each previewed window, and drops the ones no longer previewed.
    fn sync_thumbs(&mut self) {
        let want: Vec<isize> = self
            .preview
            .as_ref()
            .and_then(|k| self.items.iter().find(|i| &i.key == k))
            .map(|i| i.windows.iter().take(MAX_PREVIEWS).copied().collect())
            .unwrap_or_default();
        self.thumbs.retain(|(w, ..)| want.contains(w));
        for w in want {
            if !self.thumbs.iter().any(|(t, ..)| *t == w)
                && let Some(thumb) = taskbar::Thumb::new(self.hwnd, w)
            {
                let size = thumb.source_size();
                self.thumbs.push((w, thumb, size));
            }
        }
    }

    /// Puts each live picture into the frame drawn for it, keeping the window's shape.
    fn place_thumbs(&self, window: &Window) {
        let scale = window.scale_factor();
        let shots = self.shots.borrow();
        for (w, thumb, (sw, sh)) in &self.thumbs {
            let Some(b) = shots.get(w) else { continue };
            let (bw, bh) = (f32::from(b.size.width), f32::from(b.size.height));
            let k = (bw / *sw as f32).min(bh / *sh as f32);
            let (tw, th) = (*sw as f32 * k, *sh as f32 * k);
            let (x, y) = (f32::from(b.origin.x) + (bw - tw) / 2.0, f32::from(b.origin.y) + (bh - th) / 2.0);
            let phys = |v: f32| (v * scale).round() as i32;
            thumb.show(windows::Win32::Foundation::RECT { left: phys(x), top: phys(y), right: phys(x + tw), bottom: phys(y + th) });
        }
    }

    /// Gives the window one size, the screen's width and room above the bar for previews, menus and tooltips, stands
    /// it on the bottom edge of the main screen, and reserves the bar's strip so maximized windows end above it (unless
    /// the dock hides itself). The window is never resized on hover: a resize shows the old picture stretched for a
    /// frame, and leaves what was measured in it behind. Instead its region is cut down to the bar, and to an open panel,
    /// so the see-through part does not take the clicks meant for what is behind it.
    fn fit(&mut self, window: &mut Window) {
        let bar = self.bar.get();
        if bar.size.width <= px(0.0) {
            return;
        }
        let rem = f32::from(window.rem_size());
        let scale = window.scale_factor();
        let m = taskbar::primary_monitor();
        // the bar floats this far above the screen edge, and the same around its sides for its shadow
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
        // open while anything still sticks out of the bar, the icons on their way back down included
        let magnified = self.scales.values().any(|s| *s > 1.0);
        let open = self.hovered || magnified || self.preview.is_some() || self.menu_open.get();
        let mut clip = vec![if open {
            // previews, menus and tooltips need this much; a panel brings its own rectangle
            [0, phys((h - base_h - rem * 13.0).max(0.0)), phys(w), phys(h)]
        } else {
            let (left, top) = (f32::from(bar.origin.x), f32::from(bar.origin.y));
            [phys(left - margin), phys(top - margin), phys(left + f32::from(bar.size.width) + margin), phys(h)]
        }];
        if self.panels.open.is_some() {
            let p = self.panels.rect.get();
            clip.push(if p.size.width > px(0.0) {
                let (left, top) = (f32::from(p.origin.x), f32::from(p.origin.y));
                [phys(left - margin), phys(top - margin), phys(left + f32::from(p.size.width) + margin), phys(top + f32::from(p.size.height) + margin)]
            } else {
                // not painted yet, so where it goes is not known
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

    /// Follows the pointer along the dock. The resting centres are taken on the way in, while nothing is magnified.
    fn point_at(&mut self, x: Pixels, cx: &mut Context<Self>) {
        let bar = self.bar.get();
        let centre = |b: &Bounds<Pixels>| f32::from(b.origin.x) + f32::from(b.size.width) / 2.0;
        let middle = centre(&bar);
        if self.pointer_x.is_none() && self.scales.values().all(|s| *s <= 1.0) {
            self.rest = self.slots.borrow().iter().map(|(k, b)| (k.clone(), centre(b) - middle)).collect();
        }
        self.hovered = true;
        // only the app icons magnify: past them the dock lets go of them at once
        self.pointer_x = self.over_apps(x).then(|| f32::from(x) - middle);
        cx.notify();
    }

    /// Whether `x` is within the row of app icons.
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

    /// Moves every button's scale a frame closer to its target, and asks for the next frame until all have arrived.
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
        // a dot while it runs, a longer accent bar while it is the window in front: shape as well as colour
        let indicator = div().h_0p5().rounded_full().when(running, |d| if active { d.w_4().bg(c.primary) } else { d.w_1().bg(c.muted) });
        let action = dock::on_click(item, self.foreground);
        let view = cx.entity().downgrade();
        let hover_key = item.key.clone();
        let clear = gpui_kit::transparent_black();
        let mut button = Button::new(group.clone())
            .custom(ButtonCustomVariant::new(cx).color(clear).hover(clear).active(clear).foreground(c.text))
            .size(rems(slot))
            // Button pads a button with children by a fifth of its size a side and clips the rest, which cut the icons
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
            .on_click(move |_, _, _| match &action {
                Some(Click::Launch(target)) => taskbar::launch(target),
                Some(Click::Focus(h)) => taskbar::focus(*h),
                Some(Click::Minimize(h)) => taskbar::minimize(*h),
                None => {}
            });
        if !running {
            // a running program shows its windows' titles in the preview instead
            button = button.tooltip(item.title.clone()).tooltip_placement(Placement::Top);
        }
        let menu_open = self.menu_open.clone();
        let menu_item = item.clone();
        let menu_view = view.clone();
        let button = button.context_menu(move |mut menu, _, mcx| {
            menu_open.set(true);
            let (closed, view_closed) = (menu_open.clone(), menu_view.clone());
            mcx.subscribe_self(move |_, _: &DismissEvent, cx| {
                closed.set(false);
                let view = view_closed.clone();
                cx.defer(move |cx| {
                    let _ = view.update(cx, |_, cx| cx.notify());
                });
            })
            .detach();
            let view_opened = menu_view.clone();
            mcx.defer(move |cx| {
                // DWM draws the live previews over everything in the window, the menu included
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
                                .on_click(move |_, _, _| taskbar::run_as_admin(&elevated)),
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
            .child(canvas(move |b, _, _| slots.borrow_mut().insert(key, b), |_, _, _, _| {}).absolute().size_full())
            // a middle click opens another window of the program, as on the taskbar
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

    /// The live previews of the hovered button's windows, above it. Each shows the window's title and a close button;
    /// a click brings that window forward.
    fn preview_panel(&self, window: &Window, c: Colors, cx: &mut Context<Self>) -> Option<AnyElement> {
        let key = self.preview.as_ref()?;
        let anchor = *self.slots.borrow().get(key)?;
        if self.thumbs.is_empty() {
            return None;
        }
        let rem = f32::from(window.rem_size());
        let (shot_h, min_w, max_w) = (rem * 6.0, rem * 4.5, rem * 10.0);
        let widths: Vec<f32> = self.thumbs.iter().map(|(_, _, (w, h))| (shot_h * *w as f32 / *h as f32).clamp(min_w, max_w)).collect();
        let (pad, gap) = (rem * 0.375, rem * 0.25);
        let panel_w = widths.iter().map(|w| w + 2.0 * pad).sum::<f32>() + gap * (widths.len() as f32 - 1.0) + 2.0 * gap + 2.0;
        let window_w = f32::from(window.viewport_size().width);
        // centred on the button's resting place, so the live pictures do not chase the magnifying icon
        let bar = self.bar.get();
        let center = match self.rest.get(key) {
            Some(rest) => f32::from(bar.origin.x) + f32::from(bar.size.width) / 2.0 + rest,
            None => f32::from(anchor.origin.x) + f32::from(anchor.size.width) / 2.0,
        };
        let left = (center - panel_w / 2.0).clamp(rem * 0.5, (window_w - panel_w - rem * 0.5).max(rem * 0.5));
        // above the bar and above the magnified icons that stick out of it
        let lift = gap * 2.0 + metrics(self.feed.size).0 * MAGNIFY * rem;
        let bottom = f32::from(window.viewport_size().height) - f32::from(self.bar.get().origin.y) + lift;
        let panel = self.panel.clone();
        let cards: Vec<AnyElement> = self
            .thumbs
            .iter()
            .zip(widths)
            .map(|((w, ..), width)| {
                let hwnd = *w;
                let title = self.titles.get(&hwnd).cloned().unwrap_or_default();
                let shots = self.shots.clone();
                v_flex()
                    .id(SharedString::from(format!("dock-preview:{hwnd}")))
                    .w(px(width + 2.0 * pad))
                    .p(px(pad))
                    .gap_1()
                    .rounded(cx.theme().radius)
                    .hover(move |s| s.bg(c.hover))
                    .on_click(move |_, _, _| taskbar::focus(hwnd))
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
                    // the window's live picture is drawn here by DWM, over the window
                    .child(
                        div()
                            .w(px(width))
                            .h(px(shot_h))
                            .relative()
                            .child(canvas(move |b, _, _| shots.borrow_mut().insert(hwnd, b), |_, _, _, _| {}).absolute().size_full()),
                    )
                    .into_any_element()
            })
            .collect();
        Some(
            h_flex()
                .id("dock-previews")
                .absolute()
                .left(px(left))
                .bottom(px(bottom))
                .p(px(gap))
                .gap(px(gap))
                .rounded(cx.theme().radius_lg)
                .border_1()
                .border_color(c.border)
                .bg(c.surface)
                .text_color(c.text)
                .shadow_lg()
                .child(canvas(move |b, _, _| panel.set(b), |_, _, _, _| {}).absolute().size_full())
                .children(cards)
                .into_any_element(),
        )
    }

    /// Volume, battery, network, now playing, weather and CPU and RAM, each only when its switch is on and it has
    /// something to show.
    fn status(&self, c: Colors, slot: f32, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = Vec::new();
        if self.feed.tray {
            out.push(self.panel_button(status_button("dock-tray-icons", Glyph::ChevronUp, "Tray icons", slot), Flyout::Tray, cx).into_any_element());
        }
        if let Some((title, artist, playing, _)) = &self.feed.media {
            let line = if artist.is_empty() { title.clone() } else { format!("{artist} – {title}") };
            out.push(
                h_flex()
                    .id("dock-media")
                    .gap_0p5()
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
        // one command per click; the button is rebuilt every frame with a fresh one
        if let Some(c) = cmd.borrow_mut().take() {
            send_media(c);
        }
    })
}

/// The WMO code as one of the weather icons.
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
        // the window and the live previews follow the new layout right after this frame, not at the next tick
        let view = cx.entity().downgrade();
        window.on_next_frame(move |window, cx| {
            let _ = view.update(cx, |v, _| {
                v.fit(window);
                v.place_thumbs(window);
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
        let items: Vec<_> = self.items.iter().map(|i| self.item(i, c, cx)).collect();
        let status = self.status(c, slot, cx);
        let bell = self.bell(c, slot, cx);
        let preview = self.preview_panel(window, c, cx);
        let flyout = self.flyout(window, c, cx);
        // Escape, or a click on the see-through part of the window; a click elsewhere takes the focus, which closes it too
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
        // a hairline is a physical boundary, so it stays one pixel at every zoom
        let separator = || div().w_px().h(rems(slot * 0.6)).bg(c.border);
        let root = div().size_full().relative().flex().flex_col().justify_end().items_center().pb_1();
        root.track_focus(&self.panels.focus).on_key_down(keys).on_mouse_down(MouseButton::Left, outside).children(preview).children(flyout).child(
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
                // the surface is a layer behind the icons: GPUI draws a border over its element's children, which would
                // cut a line through every magnified icon
                .child(div().absolute().top_0().left_0().size_full().rounded(radius).border_1().border_color(c.border).bg(c.surface).shadow_lg())
                .child(canvas(move |b, _, _| bar.set(b), |_, _, _, _| {}).absolute().top_0().left_0().size_full())
                .child(
                    Button::new("dock-start")
                        .ghost()
                        .size(rems(slot))
                        .tooltip("Start")
                        .tooltip_placement(Placement::Top)
                        .child(Icon::new(Glyph::LayoutGrid).size(rems(slot * 0.5)).text_color(c.primary))
                        .on_click(|_, _, _| taskbar::press_win(None)),
                )
                .child(separator())
                // a fixed height, so the bar stays put and the magnified icons grow upward out of it
                .child(h_flex().h(rems(slot)).items_end().gap_0p5().children(items))
                .child(separator())
                .children(status)
                .child(system)
                .child(bell)
                .child(clock)
                // the Windows sliver at the far end: a click shows the desktop, another brings the windows back
                .child(
                    Button::new("dock-show-desktop")
                        .ghost()
                        .w_2()
                        .h(rems(slot))
                        .tooltip("Show desktop")
                        .tooltip_placement(Placement::Top)
                        .child(div().w_px().h(rems(slot * 0.5)).bg(c.border))
                        .on_click(|_, _, _| taskbar::press_win(Some(b'D'))),
                ),
        )
    }
}

fn handle(h: isize) -> windows::Win32::Foundation::HWND {
    windows::Win32::Foundation::HWND(h as *mut std::ffi::c_void)
}

/// Cuts the window down to some rectangles of itself. Windows owns the region once it is set.
fn set_region(h: isize, rects: &[[i32; 4]]) {
    use windows::Win32::Graphics::Gdi::{CombineRgn, CreateRectRgn, DeleteObject, RGN_OR, SetWindowRgn};
    // SAFETY: plain GDI calls. Every region is made here; the parts are deleted here, and `all` is Windows' after the last
    // call and not touched again.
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

/// A taskbar does not take the focus: a click on it leaves the user's window in front, which is what makes "click the
/// window in front to minimize it" work. GPUI activates its windows on every click, so the left and middle clicks are
/// answered here first; a right click still activates the dock, so its menu gets the keyboard (arrows, Enter, Escape).
/// The dock also gives the taskbar back when Windows signs out or shuts down.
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

/// A shell icon's RGBA as an image GPUI can draw; its atlas wants BGRA.
fn render_image((size, rgba): ([usize; 2], Vec<u8>), side: u32) -> Option<Arc<RenderImage>> {
    let full = image::RgbaImage::from_raw(size[0] as u32, size[1] as u32, rgba)?;
    let mut buf = image::imageops::resize(&full, side, side, image::imageops::FilterType::Lanczos3);
    round_corners(&mut buf);
    for px in buf.pixels_mut() {
        px.0.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buf)])))
}

/// Rounds the corners the way the macOS dock's icons are, so square tiles sit evenly beside round ones. An icon with
/// see-through corners already is not changed.
fn round_corners(icon: &mut image::RgbaImage) {
    let (w, h) = (icon.width() as f32, icon.height() as f32);
    let r = w.min(h) * 0.22;
    for (x, y, p) in icon.enumerate_pixels_mut() {
        // how far the pixel's centre is into a corner, on each axis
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
    fn icon_sizes_grow_and_fit_their_slot() {
        let sizes: Vec<_> = (0..3).map(metrics).collect();
        assert!(sizes.windows(2).all(|w| w[0].0 < w[1].0 && w[0].1 < w[1].1));
        assert!(sizes.iter().all(|(slot, icon)| icon < slot));
        assert_eq!(metrics(9), metrics(1), "an unknown size from the file is medium");
    }
}
