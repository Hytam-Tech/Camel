//! Camel's Start menu: a dock panel over the search of Alt+Space, opened by the Start button and the Windows key.

use super::flyouts::{Flyout, caption, note, open_page};
use super::*;
use crate::actions::Action;
use crate::app::Tab;
use crate::spotlight::{self, Entry, Hit, Kind};
use crate::start::{self, Dir};
use gpui_kit::component::input::{Enter, Escape, Input, InputEvent, InputState, MoveDown, MoveLeft, MoveRight, MoveUp};
use gpui_kit::component::{Selectable as _, StyledExt as _};
use gpui_kit::{Entity, Focusable as _, ScrollHandle, ScrollStrategy, Subscription, UniformListScrollHandle, uniform_list};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// In rems.
pub(super) const PANEL_H: f32 = 40.0;
pub(super) const PANEL_W: f32 = 36.0;
/// Six of these fill the panel's width without its padding.
const TILE_W: f32 = 5.7;
const TILE_H: f32 = 4.75;
const COLUMNS: usize = 6;
const ICON: f32 = 2.0;
const ROWS: usize = 9;

static WANTS_SEARCH: AtomicBool = AtomicBool::new(false);
/// What only the notch can run.
static HITS: Mutex<Vec<Hit>> = Mutex::new(Vec::new());

/// Reminders and copied texts are only handed over while the menu is open.
pub(in crate::app) fn wants_search() -> bool {
    WANTS_SEARCH.load(Ordering::Relaxed)
}

pub(in crate::app) fn take_hits() -> Vec<Hit> {
    std::mem::take(&mut *HITS.lock().unwrap_or_else(PoisonError::into_inner))
}

pub(super) fn closed() {
    WANTS_SEARCH.store(false, Ordering::Relaxed);
}

/// A row of the All apps list.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Row {
    Letter(char),
    /// Counted in `StartMenu::apps`.
    App(usize),
}

/// `names` are sorted, but not always by their heading: digits and signs have the same one.
fn list_rows<'a>(names: impl Iterator<Item = &'a str>) -> Vec<Row> {
    let mut out = Vec::new();
    let mut under = None;
    for (i, name) in names.enumerate() {
        let letter = start::letter(name);
        if under.replace(letter) != Some(letter) {
            out.push(Row::Letter(letter));
        }
        out.push(Row::App(i));
    }
    out
}

pub(super) struct StartMenu {
    input: Entity<InputState>,
    _typed: Subscription,
    /// Windows' All apps, and the index version it is from.
    apps: Vec<Entry>,
    version: u32,
    /// Counted in `apps`.
    pins: Vec<usize>,
    recent: Vec<usize>,
    rows: Vec<Row>,
    query: String,
    hits: Vec<Hit>,
    rates: u32,
    /// In the hits, or in the pins, the recent apps and the list, one after the other.
    chosen: Option<usize>,
    /// The hit that asked for a second Enter.
    armed: Option<usize>,
    power: bool,
    power_armed: Option<Action>,
    list: UniformListScrollHandle,
    results: ScrollHandle,
    icons: HashMap<PathBuf, Option<Arc<RenderImage>>>,
    asked: HashSet<PathBuf>,
    icon_tx: std::sync::mpsc::Sender<(PathBuf, Option<Arc<RenderImage>>)>,
    icon_rx: std::sync::mpsc::Receiver<(PathBuf, Option<Arc<RenderImage>>)>,
    /// Collects the icons of the results just typed for; a new search replaces it.
    _icon_wait: Task<()>,
    /// A window for the ticker to bring forward.
    pub(super) raise: Option<isize>,
    /// How often to ask again while Windows keeps another window in front.
    tries: u8,
}

impl StartMenu {
    pub(super) fn new(window: &mut Window, cx: &mut Context<DockView>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search apps, settings, files and the web"));
        let typed = cx.subscribe_in(&input, window, |view: &mut DockView, input, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::Change) {
                view.start.query = input.read(cx).value().to_string();
                (view.start.armed, view.start.power, view.start.power_armed) = (None, false, None);
                view.search_start();
                view.start.chosen = (!view.start.hits.is_empty()).then_some(0);
                view.start.results.scroll_to_item(0);
                view.start.load_hit_icons(icon_side(window));
                view.await_hit_icons(cx);
                cx.notify();
            }
        });
        let (icon_tx, icon_rx) = std::sync::mpsc::channel();
        Self {
            input,
            _typed: typed,
            apps: Vec::new(),
            version: 0,
            pins: Vec::new(),
            recent: Vec::new(),
            rows: Vec::new(),
            query: String::new(),
            hits: Vec::new(),
            rates: 0,
            chosen: None,
            armed: None,
            power: false,
            power_armed: None,
            list: UniformListScrollHandle::new(),
            results: ScrollHandle::new(),
            icons: HashMap::new(),
            asked: HashSet::new(),
            icon_tx,
            icon_rx,
            _icon_wait: Task::ready(()),
            raise: None,
            tries: 0,
        }
    }

    fn searching(&self) -> bool {
        !self.query.trim().is_empty()
    }

    /// The app at a place counted like `chosen` without a search.
    fn app_at(&self, i: usize) -> Option<&Entry> {
        let (p, r) = (self.pins.len(), self.recent.len());
        let at = if i < p { self.pins[i] } else { *self.recent.get(i - p).unwrap_or(&(i.checked_sub(p + r)?)) };
        self.apps.get(at)
    }

    fn read_pins(&mut self) {
        let by_key: HashMap<String, usize> = self.apps.iter().enumerate().map(|(i, e)| (start::key(&e.path), i)).collect();
        start::with(|store| {
            self.pins = store.pins().iter().filter_map(|k| by_key.get(k).copied()).collect();
            self.recent = store.recent().into_iter().filter_map(|k| by_key.get(k).copied()).filter(|i| !self.pins.contains(i)).take(COLUMNS).collect();
        });
    }

    fn load_hit_icons(&mut self, side: u32) {
        let files: Vec<PathBuf> = self.hits.iter().filter(|h| has_icon(h)).map(|h| h.path.clone()).collect();
        self.load_icons(files, side);
    }

    /// Returns whether any arrived.
    fn take_icons(&mut self) -> bool {
        let mut any = false;
        while let Ok((path, icon)) = self.icon_rx.try_recv() {
            self.icons.insert(path, icon);
            any = true;
        }
        any
    }

    fn awaits_icons(&self) -> bool {
        self.hits.iter().any(|h| has_icon(h) && !self.icons.contains_key(&h.path))
    }

    /// On one worker thread: the shell takes up to hundreds of ms for an icon.
    fn load_icons(&mut self, paths: impl IntoIterator<Item = PathBuf>, side: u32) {
        let new: Vec<PathBuf> = paths.into_iter().filter(|p| self.asked.insert(p.clone())).collect();
        if new.is_empty() {
            return;
        }
        let tx = self.icon_tx.clone();
        std::thread::spawn(move || {
            for path in new {
                let icon = shell_icon::image_rgba(&path.to_string_lossy(), side as i32).or_else(|| shell_icon::icon_rgba(&path));
                if tx.send((path, icon.and_then(|i| render_image(i, side)))).is_err() {
                    return;
                }
            }
        });
    }
}

fn icon_side(window: &Window) -> u32 {
    (ICON * f32::from(window.rem_size()) * window.scale_factor()).round() as u32
}

/// Whether the shell has a picture for this result.
fn has_icon(hit: &Hit) -> bool {
    matches!(hit.kind, Kind::App | Kind::File)
}

fn hit_glyph(hit: &Hit) -> Glyph {
    match (hit.kind, &hit.action) {
        (_, Some(Action::Lock)) => Glyph::Lock,
        (_, Some(Action::Sleep)) => Glyph::Moon,
        (_, Some(Action::Restart)) => Glyph::RotateCw,
        (_, Some(Action::Shutdown)) => Glyph::Power,
        (_, Some(Action::SignOut)) => Glyph::LogOut,
        (_, Some(Action::Timer(_) | Action::Remind(_) | Action::Snooze)) => Glyph::Timer,
        (Kind::Calc, _) => Glyph::Calculator,
        (Kind::Setting, _) => Glyph::Settings,
        (Kind::Web, _) => Glyph::Globe,
        (Kind::File, _) => Glyph::File,
        (Kind::App, _) => Glyph::AppWindow,
        (Kind::Action, _) => Glyph::Zap,
    }
}

impl DockView {
    /// The Windows key, which is no input of the dock's window: the window is brought forward later, by the ticker.
    pub(super) fn start_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.on || !self.feed.start {
            return;
        }
        if self.panels.open == Some(Flyout::Start) {
            self.close_flyout();
            if taskbar::front() == self.hwnd {
                self.start.raise = Some(self.foreground);
            }
            cx.notify();
            return;
        }
        if let Some(fg) = taskbar::foreground() {
            self.foreground = fg;
        }
        self.show(true, window);
        self.prepare_flyout(Flyout::Start, window, cx);
        self.start.raise = Some(self.hwnd);
    }

    pub(super) fn open_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        WANTS_SEARCH.store(true, Ordering::Relaxed);
        spotlight::index().refresh();
        let s = &mut self.start;
        s.read_pins();
        s.query.clear();
        s.hits.clear();
        (s.chosen, s.armed, s.power, s.power_armed, s.tries) = (None, None, false, None, 5);
        s.list.scroll_to_item(0, ScrollStrategy::Top);
        s.input.clone().update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
    }

    /// Runs with the dock, so the apps and their icons are there before the menu first opens. Returns whether to draw again.
    pub(super) fn tick_start(&mut self, searched_other: bool, window: &Window) -> bool {
        winkey::set(self.feed.start);
        let open = self.panels.open == Some(Flyout::Start);
        if !self.feed.start {
            if open {
                self.close_flyout();
            }
            return open;
        }
        let mut changed = false;
        let version = spotlight::index().version();
        let news = version != self.start.version;
        if news {
            let s = &mut self.start;
            s.version = version;
            s.apps = spotlight::index().apps();
            s.rows = list_rows(s.apps.iter().map(|e| e.name.as_str()));
            s.read_pins();
            // the ones shown at the top first
            let first = s.pins.iter().chain(&s.recent).copied().chain(0..s.apps.len());
            let paths: Vec<PathBuf> = first.map(|i| s.apps[i].path.clone()).collect();
            s.load_icons(paths, icon_side(window));
            if !s.searching() {
                // counted in the old list
                s.chosen = None;
            }
            changed = true;
        }
        changed |= self.start.take_icons();
        if open && self.start.searching() {
            if news || searched_other || self.start.rates != crate::rates::version() {
                self.search_start();
                changed = true;
            }
            self.start.load_hit_icons(icon_side(window));
        }
        changed && open
    }

    /// The ticker is too slow for this: the rows would stand without their icons for a moment.
    fn await_hit_icons(&mut self, cx: &mut Context<Self>) {
        self.start._icon_wait = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(8)).await;
                let waiting = this.update(cx, |v, cx| {
                    if v.start.take_icons() {
                        cx.notify();
                    }
                    v.panels.open == Some(Flyout::Start) && v.start.awaits_icons()
                });
                if !matches!(waiting, Ok(true)) {
                    break;
                }
            }
        });
    }

    /// Typing works from the moment the menu shows, whatever was clicked in it.
    pub(super) fn keep_start_focused(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let s = &mut self.start;
        if taskbar::front() == self.hwnd {
            s.tries = 0;
        } else if s.tries > 0 {
            s.tries -= 1;
            s.raise = Some(self.hwnd);
        }
        if !self.menu_open.get() && !s.input.read(cx).focus_handle(cx).is_focused(window) {
            s.input.clone().update(cx, |input, cx| input.focus(window, cx));
        }
    }

    fn search_start(&mut self) {
        let none = spotlight::Extras::default();
        let extras = self.feed.search.as_ref().unwrap_or(&none);
        let s = &mut self.start;
        s.rates = crate::rates::version();
        let chosen = s.chosen.and_then(|i| s.hits.get(i)).map(|h| (h.path.clone(), h.title.clone()));
        s.hits = if s.searching() { start::with(|store| spotlight::search(spotlight::index(), &s.query, extras, store, ROWS - 1)) } else { Vec::new() };
        // the rows may have moved: Enter must not open or confirm another one than was chosen
        s.armed = None;
        s.chosen = chosen.and_then(|(path, title)| s.hits.iter().position(|h| h.path == path && h.title == title));
    }

    fn start_arrow(&mut self, dir: Dir, cx: &mut Context<Self>) {
        let s = &mut self.start;
        let searching = s.searching();
        // while typing, sideways moves the cursor in the text
        if searching && matches!(dir, Dir::Left | Dir::Right) {
            return;
        }
        let rows = if searching { start::rows(0, 0, s.hits.len(), 1) } else { start::rows(s.pins.len(), s.recent.len(), s.apps.len(), COLUMNS) };
        s.chosen = start::step(&rows, s.chosen, dir);
        s.armed = None;
        if let Some(i) = s.chosen {
            if searching {
                s.results.scroll_to_item(i);
            } else if let Some(app) = i.checked_sub(s.pins.len() + s.recent.len())
                && let Some(row) = s.rows.iter().position(|r| *r == Row::App(app))
            {
                s.list.scroll_to_item(row, ScrollStrategy::Nearest);
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn start_enter(&mut self, admin: bool, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let Some(i) = self.start.chosen else { return };
        if admin {
            let entry =
                if self.start.searching() { self.start.hits.get(i).and_then(|h| spotlight::index().find(&h.path)) } else { self.start.app_at(i).cloned() };
            if let Some(entry) = entry {
                self.run_elevated(&entry, cx);
            }
        } else if self.start.searching() {
            self.pick_hit(i, cx);
        } else if let Some(hit) = self.start.app_at(i).map(Entry::hit) {
            self.open_hit(&hit, cx);
        }
    }

    /// Store apps have no program file, and Windows does not run them as administrator either.
    fn run_elevated(&mut self, entry: &Entry, cx: &mut Context<Self>) {
        let Some(exe) = &entry.exe else { return };
        spotlight::note_use(&entry.path);
        taskbar::run_as_admin(exe, &entry.args);
        self.close_flyout();
        cx.notify();
    }

    /// The keyboard is not given back first: the window that had it would cover the one that opens.
    fn open_hit(&mut self, hit: &Hit, cx: &mut Context<Self>) {
        spotlight::open(hit);
        self.close_flyout();
        cx.notify();
    }

    fn pick_hit(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(hit) = self.start.hits.get(i).cloned() else { return };
        if hit.action.as_ref().is_some_and(Action::needs_confirm) && self.start.armed != Some(i) {
            (self.start.armed, self.start.chosen) = (Some(i), Some(i));
            cx.notify();
        } else if matches!(hit.kind, Kind::Action | Kind::Calc) {
            HITS.lock().unwrap_or_else(PoisonError::into_inner).push(hit);
            self.dismiss_flyout(cx);
        } else {
            self.open_hit(&hit, cx);
        }
    }

    fn pick_power(&mut self, action: Action, cx: &mut Context<Self>) {
        if action.needs_confirm() && self.start.power_armed.as_ref() != Some(&action) {
            self.start.power_armed = Some(action);
            cx.notify();
            return;
        }
        let hit = Hit { action: Some(action), kind: Kind::Action, title: String::new(), detail: String::new(), path: PathBuf::new() };
        HITS.lock().unwrap_or_else(PoisonError::into_inner).push(hit);
        self.dismiss_flyout(cx);
    }

    pub(super) fn start_menu(&self, c: Colors, cx: &mut Context<Self>) -> AnyElement {
        let admin = cx.listener(|v, e: &KeyDownEvent, _, cx| {
            let k = &e.keystroke;
            if k.key == "enter" && k.modifiers.control && k.modifiers.shift {
                v.start_enter(true, cx);
            }
        });
        let body = if self.start.searching() { self.start_results(c, cx) } else { self.start_home(c, cx) };
        v_flex()
            .size_full()
            .gap_2()
            // before the search field sees them
            .capture_action(cx.listener(|v, _: &MoveUp, _, cx| v.start_arrow(Dir::Up, cx)))
            .capture_action(cx.listener(|v, _: &MoveDown, _, cx| v.start_arrow(Dir::Down, cx)))
            .capture_action(cx.listener(|v, _: &MoveLeft, _, cx| v.start_arrow(Dir::Left, cx)))
            .capture_action(cx.listener(|v, _: &MoveRight, _, cx| v.start_arrow(Dir::Right, cx)))
            .capture_action(cx.listener(|v, _: &Enter, _, cx| v.start_enter(false, cx)))
            .capture_action(cx.listener(|v, _: &Escape, _, cx| {
                cx.stop_propagation();
                v.dismiss_flyout(cx);
            }))
            .capture_key_down(admin)
            .child(Input::new(&self.start.input).aria_label("Search").prefix(Icon::new(Glyph::Search).size_4().text_color(c.muted)))
            .child(body)
            .child(self.start_footer(c, cx))
            .into_any_element()
    }

    fn start_home(&self, c: Colors, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.start;
        if s.apps.is_empty() {
            return div().flex_1().child(note(c, "Reading the installed apps")).into_any_element();
        }
        let grid = |first: usize, n: usize, cx: &mut Context<Self>| -> Vec<AnyElement> {
            (first..first + n).filter_map(|i| Some(self.start_tile(i, s.app_at(i)?, c, cx))).collect()
        };
        let pins = grid(0, s.pins.len(), cx);
        let recent = grid(s.pins.len(), s.recent.len(), cx);
        let rows = uniform_list("dock-start-apps", s.rows.len(), cx.processor(move |v, range, _, cx| v.start_rows(range, c, cx)));
        v_flex()
            .flex_1()
            .min_h_0()
            .gap_1()
            .child(caption(c, "Pinned"))
            .child(if pins.is_empty() {
                note(c, "Right-click an app to pin it here").into_any_element()
            } else {
                h_flex().id("dock-start-pins").flex_none().flex_wrap().max_h(rems(2.0 * TILE_H)).overflow_y_scroll().children(pins).into_any_element()
            })
            .when(!recent.is_empty(), |d| d.child(caption(c, "Recently used")).child(h_flex().flex_none().children(recent)))
            .child(caption(c, "All apps"))
            .child(rows.track_scroll(&s.list).flex_1().min_h_0())
            .into_any_element()
    }

    fn start_icon(&self, path: &Path, fallback: Glyph, size: f32, c: Colors) -> AnyElement {
        match self.start.icons.get(path).cloned().flatten() {
            Some(image) => img(image).object_fit(ObjectFit::Contain).size(rems(size)).flex_none().into_any_element(),
            None => Icon::new(fallback).size(rems(size * 0.75)).flex_none().text_color(c.muted).into_any_element(),
        }
    }

    fn start_tile(&self, i: usize, app: &Entry, c: Colors, cx: &mut Context<Self>) -> AnyElement {
        let hit = app.hit();
        Button::new(("dock-start-tile", i))
            .ghost()
            .w(rems(TILE_W))
            .h(rems(TILE_H))
            .p_1()
            .selected(self.start.chosen == Some(i))
            .accessibility_label(app.name.clone())
            .tooltip(app.name.clone())
            .child(
                v_flex()
                    .w_full()
                    .gap_1()
                    .items_center()
                    .child(self.start_icon(&app.path, Glyph::AppWindow, ICON, c))
                    .child(div().w_full().text_xs().text_center().truncate().child(app.name.clone())),
            )
            .on_click(cx.listener(move |v, _, _, cx| v.open_hit(&hit, cx)))
            .context_menu(self.app_menu(app.clone(), cx))
            .into_any_element()
    }

    /// Letters and apps have the same height: the list only measures one.
    fn start_rows(&self, range: std::ops::Range<usize>, c: Colors, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let s = &self.start;
        let before = s.pins.len() + s.recent.len();
        range
            .filter_map(|r| {
                let row = match *s.rows.get(r)? {
                    Row::Letter(letter) => h_flex()
                        .h(rems(2.25))
                        .px_2()
                        .items_end()
                        .pb_1()
                        .text_xs()
                        .font_semibold()
                        .text_color(c.muted)
                        .child(letter.to_string())
                        .into_any_element(),
                    Row::App(i) => {
                        let app = s.apps.get(i)?;
                        let hit = app.hit();
                        Button::new(("dock-start-app", i))
                            .ghost()
                            .w_full()
                            .h(rems(2.25))
                            .px_2()
                            .selected(s.chosen == Some(before + i))
                            .accessibility_label(app.name.clone())
                            .child(
                                h_flex()
                                    .w_full()
                                    .gap_2()
                                    .items_center()
                                    .child(self.start_icon(&app.path, Glyph::AppWindow, 1.5, c))
                                    .child(div().flex_1().min_w_0().text_sm().truncate().child(app.name.clone())),
                            )
                            .on_click(cx.listener(move |v, _, _, cx| v.open_hit(&hit, cx)))
                            .context_menu(self.app_menu(app.clone(), cx))
                            .into_any_element()
                    }
                };
                Some(row)
            })
            .collect()
    }

    fn start_results(&self, c: Colors, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.start;
        let rows = s.hits.iter().enumerate().map(|(i, hit)| {
            let armed = s.armed == Some(i);
            let kind = match hit.kind {
                Kind::Calc => "Copy",
                Kind::App => "App",
                Kind::Setting => "Setting",
                Kind::File => "File",
                Kind::Web => "Web",
                Kind::Action if armed => "Confirm",
                Kind::Action => "Action",
            };
            let detail = if armed { "Press Enter again to confirm".to_owned() } else { hit.detail.clone() };
            let row = Button::new(("dock-start-hit", i))
                .ghost()
                .w_full()
                .h(rems(2.875))
                .px_2()
                .selected(s.chosen == Some(i))
                .accessibility_label(hit.title.clone())
                .child(
                    h_flex()
                        .w_full()
                        .gap_3()
                        .items_center()
                        .child(div().w(rems(ICON)).flex().justify_center().child(self.start_icon(&hit.path, hit_glyph(hit), ICON, c)))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(div().text_sm().truncate().child(hit.title.clone()))
                                .when(!detail.is_empty(), |d| d.child(div().text_xs().text_color(c.muted).truncate().child(detail))),
                        )
                        .child(div().text_xs().text_color(c.muted).child(kind)),
                )
                .on_click(cx.listener(move |v, _, _, cx| v.pick_hit(i, cx)));
            match spotlight::index().find(&hit.path).filter(|_| hit.kind == Kind::App) {
                Some(entry) => row.context_menu(self.app_menu(entry, cx)).into_any_element(),
                None => row.into_any_element(),
            }
        });
        v_flex().id("dock-start-results").flex_1().min_h_0().gap_0p5().overflow_y_scroll().track_scroll(&s.results).children(rows).into_any_element()
    }

    fn start_footer(&self, c: Colors, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.start;
        let choices = [
            ("dock-power-lock", Glyph::Lock, "Lock", Action::Lock),
            ("dock-power-sleep", Glyph::Moon, "Sleep", Action::Sleep),
            ("dock-power-out", Glyph::LogOut, "Sign out", Action::SignOut),
            ("dock-power-restart", Glyph::RotateCw, "Restart", Action::Restart),
            ("dock-power-off", Glyph::Power, "Shut down", Action::Shutdown),
        ];
        let choices = choices.into_iter().filter(|_| s.power).map(|(id, glyph, name, action)| {
            let armed = s.power_armed.as_ref() == Some(&action);
            let button = Button::new(id).small().icon(Icon::new(glyph)).label(if armed { format!("{name}?") } else { name.to_owned() });
            let button = if armed { button.danger().tooltip("Click again to confirm") } else { button.ghost() };
            button.on_click(cx.listener(move |v, _, _, cx| v.pick_power(action.clone(), cx)))
        });
        h_flex()
            .flex_none()
            .pt_2()
            .gap_1()
            .items_center()
            .border_t_1()
            .border_color(c.border)
            .child(Icon::new(Glyph::User).size_4().text_color(c.muted))
            .child(div().flex_1().min_w_0().truncate().child(std::env::var("USERNAME").unwrap_or_default()))
            .children(choices)
            .child(Button::new("dock-start-power").ghost().small().icon(Icon::new(Glyph::Power)).tooltip("Power").selected(s.power).on_click(cx.listener(
                |v, _, _, cx| {
                    (v.start.power, v.start.power_armed) = (!v.start.power, None);
                    cx.notify();
                },
            )))
            .into_any_element()
    }

    fn app_menu(&self, app: Entry, cx: &mut Context<Self>) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let menu_open = self.menu_open.clone();
        let view = cx.entity().downgrade();
        move |mut menu, _, mcx| {
            menu_open.track(&view, mcx);
            // the window has to take the pointer beside the panel too, now that the menu may be there
            let opened = view.clone();
            mcx.defer(move |cx| {
                let _ = opened.update(cx, |_, cx| cx.notify());
            });
            let item = |label: &'static str, glyph: Glyph, act: fn(&mut DockView, &Entry, &mut Context<DockView>)| {
                let (view, app) = (view.clone(), app.clone());
                PopupMenuItem::new(label).icon(Icon::new(glyph)).on_click(move |_, _, cx| {
                    let _ = view.update(cx, |v, cx| act(v, &app, cx));
                })
            };
            let pinned = start::with(|s| s.pinned(&start::key(&app.path)));
            let (label, glyph) = if pinned { ("Unpin from Start", Glyph::PinOff) } else { ("Pin to Start", Glyph::Pin) };
            menu = menu.item(item(label, glyph, |v, app, cx| {
                let installed: HashSet<String> = v.start.apps.iter().map(|e| start::key(&e.path)).collect();
                start::change(|s| {
                    s.toggle_pin(&start::key(&app.path), |k| installed.contains(k));
                });
                v.start.read_pins();
                v.start.chosen = v.start.chosen.filter(|_| v.start.searching());
                cx.notify();
            }));
            if let Some(target) = app.target() {
                let docked = view.upgrade().is_some_and(|v| v.read(mcx).pins.iter().any(|p| p.key() == target.key()));
                let (label, glyph) = if docked { ("Unpin from dock", Glyph::PinOff) } else { ("Pin to dock", Glyph::Pin) };
                menu = menu.item(item(label, glyph, |v, app, cx| {
                    if let Some(target) = app.target() {
                        v.toggle_pin(&target, cx);
                    }
                }));
            }
            if app.exe.is_some() {
                menu = menu
                    .separator()
                    .item(item("Open file location", Glyph::FolderOpen, |v, app, cx| {
                        if let Some(exe) = &app.exe {
                            taskbar::open_location(exe);
                        }
                        v.close_flyout();
                        cx.notify();
                    }))
                    .item(item("Run as administrator", Glyph::ShieldCheck, |v, app, cx| v.run_elevated(app, cx)));
            }
            menu.separator().item(item("Uninstall", Glyph::Trash, |v, app, cx| {
                if app.store_id().is_some() {
                    // the Apps page only knows desktop programs
                    spotlight::launch(Path::new("ms-settings:appsfeatures"));
                    v.close_flyout();
                    cx.notify();
                } else {
                    v.dismiss_flyout(cx);
                    open_page(Tab::Apps, Some(app.name.clone()));
                }
            }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_has_a_heading_per_letter_and_every_app_once() {
        let rows = list_rows(["7-Zip", "[Tool]", "Blender", "brave", "Code"].into_iter());
        assert_eq!(rows, [Row::Letter('#'), Row::App(0), Row::App(1), Row::Letter('B'), Row::App(2), Row::App(3), Row::Letter('C'), Row::App(4)]);
        assert!(list_rows(std::iter::empty()).is_empty());
    }
}
