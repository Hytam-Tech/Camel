//! Camel's UI toolkit: immediate-mode drawing and input on top of GPUI.
//!
//! The pages were written against egui and they still are: they take a `Painter`, do their own `Rect` maths from
//! `layout.rs` and hit-test with `ui.interact`. This module keeps that shape and hands the result to GPUI, which owns
//! the window, the renderer, text shaping and the event loop. `render` turns the recorded display list into GPUI
//! primitives; `window` runs the frame.

pub(crate) mod paint;
pub(crate) mod render;
pub(crate) mod text;
pub(crate) mod textedit;
pub(crate) mod window;

pub(crate) use ::emath;
pub(crate) use ecolor::Color32;
pub(crate) use emath::{Align, Align2, Pos2, Rect, Vec2, pos2, vec2};
pub(crate) use paint::{Mesh, Painter, Radius, Shape, Stroke, StrokeKind};
pub(crate) use text::{FontFamily, FontId, Galley, RichText};
pub(crate) use textedit::TextEdit;

/// egui's `epaint` module held `Mesh` and its `text` module held `LayoutJob`; two pages still reach for them by
/// those paths.
pub(crate) mod epaint {
    pub(crate) use super::paint::Mesh;
}

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

// ---- identity

/// A widget's identity across frames, so hover and focus survive a repaint. Hashed, like egui's.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct Id(u64);

impl Id {
    pub fn new(source: impl std::hash::Hash) -> Self {
        use std::hash::Hasher;
        let mut h = std::collections::hash_map::DefaultHasher::new();
        source.hash(&mut h);
        Self(h.finish())
    }

    pub fn with(self, source: impl std::hash::Hash) -> Self {
        Self::new((self.0, Id::new(source).0))
    }
}

// ---- interaction

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Sense {
    click: bool,
    drag: bool,
}

impl Sense {
    pub fn hover() -> Self {
        Self { click: false, drag: false }
    }

    pub fn click() -> Self {
        Self { click: true, drag: false }
    }

    pub fn drag() -> Self {
        Self { click: false, drag: true }
    }

    pub fn click_and_drag() -> Self {
        Self { click: true, drag: true }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CursorIcon {
    Default,
    PointingHand,
    Text,
    None,
}

/// Primary and Secondary are never asked for by name, but `button_clicked` answers for all three.
#[allow(dead_code)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PointerButton {
    Primary,
    Secondary,
    Middle,
}

/// What happened to one widget this frame.
pub struct Response {
    pub id: Id,
    ctx: Context,
    hovered: bool,
    clicked: bool,
    secondary_clicked: bool,
    dragged: bool,
    drag_started: bool,
    drag_stopped: bool,
    pointer: Option<Pos2>,
}

impl Response {
    pub fn hovered(&self) -> bool {
        self.hovered
    }

    pub fn clicked(&self) -> bool {
        self.clicked
    }

    pub fn secondary_clicked(&self) -> bool {
        self.secondary_clicked
    }

    pub fn dragged(&self) -> bool {
        self.dragged
    }

    pub fn drag_started(&self) -> bool {
        self.drag_started
    }

    pub fn drag_stopped(&self) -> bool {
        self.drag_stopped
    }

    /// Where the pointer is while it interacts with this widget.
    pub fn interact_pointer_pos(&self) -> Option<Pos2> {
        self.pointer
    }

    pub fn has_focus(&self) -> bool {
        self.ctx.0.focus.get() == Some(self.id)
    }

    pub fn request_focus(&self) {
        self.ctx.0.focus.set(Some(self.id));
    }

    /// Focus moved away since the last frame. The text fields commit on it.
    pub fn lost_focus(&self) -> bool {
        self.ctx.0.prev_focus.get() == Some(self.id) && self.ctx.0.focus.get() != Some(self.id)
    }

    pub fn on_hover_cursor(self, cursor: CursorIcon) -> Self {
        if self.hovered {
            self.ctx.set_cursor_icon(cursor);
        }
        self
    }

    pub fn on_hover_text(self, text: impl ToString) -> Self {
        if self.hovered
            && let Some(p) = self.ctx.0.input.borrow().pointer.hover_pos()
        {
            *self.ctx.0.tooltip.borrow_mut() = Some((p, text.to_string()));
        }
        self
    }
}

// ---- input

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Key {
    ArrowUp,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    Enter,
    Escape,
    Backspace,
    Delete,
    Home,
    End,
    Tab,
    Space,
    A,
    V,
    /// 1 to 9.
    Digit(u8),
}

impl Key {
    /// GPUI names keys as lowercase strings.
    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "up" => Self::ArrowUp,
            "down" => Self::ArrowDown,
            "left" => Self::ArrowLeft,
            "right" => Self::ArrowRight,
            "enter" => Self::Enter,
            "escape" => Self::Escape,
            "backspace" => Self::Backspace,
            "delete" => Self::Delete,
            "home" => Self::Home,
            "end" => Self::End,
            "tab" => Self::Tab,
            "space" => Self::Space,
            "a" => Self::A,
            "v" => Self::V,
            _ => match name.as_bytes() {
                [d @ b'1'..=b'9'] => Self::Digit(d - b'0'),
                _ => return None,
            },
        })
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Modifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

impl Modifiers {
    pub const NONE: Self = Self { shift: false, ctrl: false, alt: false };
    pub const CTRL: Self = Self { shift: false, ctrl: true, alt: false };
}

/// One key press this frame: the key, its modifiers and the character it would type.
#[derive(Clone)]
pub struct Press {
    pub key: Option<Key>,
    pub modifiers: Modifiers,
    pub text: Option<String>,
}

#[derive(Clone, Copy, Default)]
pub struct PointerState {
    pub(crate) pos: Option<Pos2>,
    /// Kept after the pointer leaves, for widgets that ask where it last was.
    pub(crate) latest: Option<Pos2>,
    pub(crate) down: bool,
    pub(crate) primary_clicked: bool,
    pub(crate) secondary_clicked: bool,
    pub(crate) middle_clicked: bool,
    pub(crate) press_origin: Option<Pos2>,
    pub(crate) released: bool,
}

impl PointerState {
    pub fn hover_pos(&self) -> Option<Pos2> {
        self.pos
    }

    pub fn latest_pos(&self) -> Option<Pos2> {
        self.latest
    }

    pub fn any_down(&self) -> bool {
        self.down
    }

    pub fn primary_clicked(&self) -> bool {
        self.primary_clicked
    }

    pub fn button_clicked(&self, button: PointerButton) -> bool {
        match button {
            PointerButton::Primary => self.primary_clicked,
            PointerButton::Secondary => self.secondary_clicked,
            PointerButton::Middle => self.middle_clicked,
        }
    }
}

/// Files being dragged over the window, and the ones just dropped on it.
#[derive(Default, Clone)]
pub struct RawInput {
    pub hovered_files: Vec<PathBuf>,
    pub dropped_files: Vec<DroppedFile>,
}

#[derive(Clone)]
pub struct DroppedFile(pub PathBuf);

impl DroppedFile {
    pub fn path(&self) -> &Path {
        &self.0
    }
}

#[derive(Clone, Copy, Default)]
pub struct ViewportInfo {
    pub focused: Option<bool>,
    pub monitor_size: Option<Vec2>,
}

pub struct InputState {
    pub pointer: PointerState,
    pub raw: RawInput,
    pub modifiers: Modifiers,
    pub smooth_scroll_delta: Vec2,
    /// Seconds since the app started, for the animations that are driven by the clock.
    pub time: f64,
    pub stable_dt: f32,
    pub(crate) presses: Vec<Press>,
    pub(crate) consumed: Vec<usize>,
    pub(crate) viewport: ViewportInfo,
    pub(crate) screen: Rect,
}

impl Default for InputState {
    fn default() -> Self {
        Self {
            pointer: PointerState::default(),
            raw: RawInput::default(),
            modifiers: Modifiers::NONE,
            smooth_scroll_delta: Vec2::ZERO,
            time: 0.0,
            stable_dt: 0.0,
            presses: Vec::new(),
            consumed: Vec::new(),
            viewport: ViewportInfo::default(),
            screen: Rect::NOTHING,
        }
    }
}

impl InputState {
    pub fn viewport(&self) -> ViewportInfo {
        self.viewport
    }

    pub fn key_pressed(&self, key: Key) -> bool {
        self.presses.iter().enumerate().any(|(i, p)| p.key == Some(key) && !self.consumed.contains(&i))
    }

    /// True once for a press of `key` with exactly `modifiers`, and hides it from everything after.
    pub fn consume_key(&mut self, modifiers: Modifiers, key: Key) -> bool {
        let found = self.presses.iter().enumerate().find(|(i, p)| p.key == Some(key) && p.modifiers == modifiers && !self.consumed.contains(i)).map(|(i, _)| i);
        if let Some(i) = found {
            self.consumed.push(i);
        }
        found.is_some()
    }
}

// ---- viewport commands

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WindowLevel {
    Normal,
    AlwaysOnTop,
}

#[derive(Clone, Copy, Debug)]
pub enum ViewportCommand {
    InnerSize(Vec2),
    OuterPosition(Pos2),
    Visible(bool),
    Focus,
    Close,
    WindowLevel(WindowLevel),
}

// ---- animation

struct Anim {
    from: f32,
    to: f32,
    started: Instant,
    secs: f32,
    easing: fn(f32) -> f32,
}

fn linear(t: f32) -> f32 {
    t
}

// ---- context

struct CtxInner {
    fonts: RefCell<Option<Rc<text::Fonts>>>,
    input: RefCell<InputState>,
    anim: RefCell<HashMap<Id, Anim>>,
    focus: Cell<Option<Id>>,
    prev_focus: Cell<Option<Id>>,
    cursor: Cell<CursorIcon>,
    tooltip: RefCell<Option<(Pos2, String)>>,
    cmds: RefCell<Vec<ViewportCommand>>,
    textures: RefCell<Vec<TextureHandle>>,
    /// The widget the pointer was over at the end of the last frame, topmost first. Resolving a click against the
    /// previous frame is how egui let a small button inside a big row win: the inner one registers last.
    hot: Cell<Option<Id>>,
    edits: RefCell<HashMap<Id, textedit::State>>,
    started: Instant,
}

/// Shared, cheap to clone, and the handle through which the pages reach fonts, input and the window.
#[derive(Clone)]
pub struct Context(Rc<CtxInner>);

impl Context {
    pub(crate) fn new() -> Self {
        Self(Rc::new(CtxInner {
            fonts: RefCell::new(None),
            input: RefCell::new(InputState::default()),
            anim: RefCell::new(HashMap::new()),
            focus: Cell::new(None),
            prev_focus: Cell::new(None),
            cursor: Cell::new(CursorIcon::Default),
            tooltip: RefCell::new(None),
            cmds: RefCell::new(Vec::new()),
            textures: RefCell::new(Vec::new()),
            hot: Cell::new(None),
            edits: RefCell::new(HashMap::new()),
            started: Instant::now(),
        }))
    }

    /// A context with no window behind it, for the tests that only exercise geometry.
    #[cfg(test)]
    pub(crate) fn detached() -> Self {
        Self::new()
    }

    pub(crate) fn set_fonts(&self, fonts: Rc<text::Fonts>) {
        *self.0.fonts.borrow_mut() = Some(fonts);
    }

    pub(crate) fn fonts(&self) -> Rc<text::Fonts> {
        self.0.fonts.borrow().clone().expect("fonts are installed before the first frame")
    }

    pub fn input<R>(&self, f: impl FnOnce(&InputState) -> R) -> R {
        f(&self.0.input.borrow())
    }

    pub fn input_mut<R>(&self, f: impl FnOnce(&mut InputState) -> R) -> R {
        f(&mut self.0.input.borrow_mut())
    }

    // The window redraws continuously (see `window::frame`), so the pages' pacing requests need nothing done with
    // them. They are kept because the pages ask for them, and they are where an adaptive driver would hook in.
    pub fn request_repaint(&self) {}

    pub fn request_repaint_after(&self, _after: Duration) {}

    pub fn send_viewport_cmd(&self, cmd: ViewportCommand) {
        self.0.cmds.borrow_mut().push(cmd);
    }

    pub fn set_cursor_icon(&self, cursor: CursorIcon) {
        self.0.cursor.set(cursor);
    }

    pub fn pixels_per_point(&self) -> f32 {
        window::scale_factor()
    }

    /// An image the renderer can draw. GPUI keeps the pixels; the handle is a cheap clone.
    pub fn load_texture(&self, _name: impl Into<String>, image: ColorImage, _options: TextureOptions) -> TextureHandle {
        let tex = TextureHandle::new(image);
        self.0.textures.borrow_mut().push(tex.clone());
        tex
    }

    fn animate(&self, id: Id, to: f32, secs: f32, easing: fn(f32) -> f32) -> f32 {
        let mut anim = self.0.anim.borrow_mut();
        let now = Instant::now();
        let a = anim.entry(id).or_insert(Anim { from: to, to, started: now, secs, easing });
        if a.to != to {
            // retarget from wherever the animation is now, so a flip mid-flight does not jump
            let t = (now.duration_since(a.started).as_secs_f32() / a.secs.max(1e-4)).clamp(0.0, 1.0);
            a.from = a.from + (a.to - a.from) * (a.easing)(t);
            a.to = to;
            a.started = now;
            a.secs = secs;
            a.easing = easing;
        }
        let t = (now.duration_since(a.started).as_secs_f32() / a.secs.max(1e-4)).clamp(0.0, 1.0);
        if t < 1.0 {
            self.request_repaint();
        }
        a.from + (a.to - a.from) * (a.easing)(t)
    }

    pub fn animate_value_with_time(&self, id: Id, target: f32, secs: f32) -> f32 {
        self.animate(id, target, secs, linear)
    }

    pub fn animate_bool_with_time(&self, id: Id, value: bool, secs: f32) -> f32 {
        self.animate(id, if value { 1.0 } else { 0.0 }, secs, linear)
    }

    pub fn animate_bool_with_time_and_easing(&self, id: Id, value: bool, secs: f32, easing: fn(f32) -> f32) -> f32 {
        self.animate(id, if value { 1.0 } else { 0.0 }, secs, easing)
    }

    /// Seconds since launch. Matches what egui put in `input().time`.
    pub(crate) fn time(&self) -> f64 {
        self.0.started.elapsed().as_secs_f64()
    }
}

// ---- textures

#[derive(Clone, Copy)]
pub struct TextureOptions;

impl TextureOptions {
    pub const LINEAR: Self = Self;
}

/// RGBA pixels on their way to the renderer.
pub struct ColorImage {
    pub size: [usize; 2],
    pub(crate) bgra: Vec<u8>,
}

impl ColorImage {
    /// `rgba` is straight (not premultiplied) RGBA, as the album art and shell icons arrive. GPUI's atlas wants
    /// BGRA, so the red and blue channels are swapped here, the same way GPUI's own image loader does it.
    pub fn from_rgba_unmultiplied(size: [usize; 2], rgba: &[u8]) -> Self {
        let mut bgra = rgba.to_vec();
        for px in bgra.as_chunks_mut::<4>().0.iter_mut() {
            px.swap(0, 2);
        }
        Self { size, bgra }
    }
}

#[derive(Clone)]
pub struct TextureHandle(Arc<gpui_kit::RenderImage>);

impl TextureHandle {
    fn new(image: ColorImage) -> Self {
        let [w, h] = image.size;
        let buf = image::RgbaImage::from_raw(w as u32, h as u32, image.bgra).unwrap_or_else(|| image::RgbaImage::new(1, 1));
        Self(Arc::new(gpui_kit::RenderImage::new(vec![image::Frame::new(buf)])))
    }

    pub(crate) fn inner(&self) -> Arc<gpui_kit::RenderImage> {
        self.0.clone()
    }
}

/// `Image::new(tex).corner_radius(r).tint(c).paint_at(ui, rect)`, the three-call shape the pages use.
pub struct Image {
    tex: TextureHandle,
    radius: Radius,
    tint: Color32,
}

impl Image {
    pub fn new(tex: &TextureHandle) -> Self {
        Self { tex: tex.clone(), radius: Radius(0.0), tint: Color32::WHITE }
    }

    pub fn corner_radius(mut self, radius: impl Into<Radius>) -> Self {
        self.radius = radius.into();
        self
    }

    pub fn tint(mut self, tint: Color32) -> Self {
        self.tint = tint;
        self
    }

    pub fn paint_at(self, ui: &mut Ui, rect: Rect) {
        ui.painter().add(Shape::Image { rect, radius: self.radius, tex: self.tex, tint: self.tint });
    }
}

/// Only ever used as `Frame::NONE`, to say a text field draws no background of its own.
#[derive(Clone, Copy)]
pub struct Frame;

impl Frame {
    pub const NONE: Self = Self;
}

// ---- ui

/// The drawing surface for one frame: a painter, the shared context and the interaction bookkeeping.
pub struct Ui {
    painter: Painter,
    ctx: Context,
    max_rect: Rect,
    /// Every widget that asked to interact this frame, in registration order, with the clip it was under. The last
    /// one containing the pointer is the one that gets the next frame's hover and clicks.
    seen: Vec<(Id, Rect, Rect)>,
}

impl Ui {
    pub(crate) fn new(ctx: Context, max_rect: Rect) -> Self {
        Self { painter: Painter::new(ctx.clone(), max_rect), ctx, max_rect, seen: Vec::new() }
    }

    pub fn ctx(&self) -> &Context {
        &self.ctx
    }

    pub fn painter(&self) -> &Painter {
        &self.painter
    }

    pub fn max_rect(&self) -> Rect {
        self.max_rect
    }

    pub fn clip_rect(&self) -> Rect {
        self.painter.clip_rect()
    }

    pub fn set_clip_rect(&mut self, rect: Rect) {
        self.painter.set_clip_rect(rect);
    }

    pub fn input<R>(&self, f: impl FnOnce(&InputState) -> R) -> R {
        self.ctx.input(f)
    }

    pub fn input_mut<R>(&self, f: impl FnOnce(&mut InputState) -> R) -> R {
        self.ctx.input_mut(f)
    }

    /// The namespace widget ids hang off. Camel draws one page at a time, so a single root is enough.
    pub fn scope_id(&self) -> Id {
        Id::new("camel")
    }

    pub fn interact(&mut self, rect: Rect, id: Id, sense: Sense) -> Response {
        let clip = self.painter.clip_rect();
        self.seen.push((id, rect, clip));
        let input = self.ctx.0.input.borrow();
        // Topmost wins, decided at the end of the previous frame. Doing it live would hand the hit to whichever
        // widget asked first, which is the row rather than the button inside it.
        let hovered = self.ctx.0.hot.get() == Some(id) && input.pointer.pos.is_some();
        // a drag belongs to the widget the press started in, even once the pointer has left it
        let owns_press = input.pointer.press_origin.is_some_and(|p| rect.contains(p) && clip.contains(p));
        let dragging = sense.drag && input.pointer.down && owns_press;
        let r = Response {
            id,
            ctx: self.ctx.clone(),
            hovered,
            clicked: sense.click && hovered && input.pointer.primary_clicked,
            secondary_clicked: sense.click && hovered && input.pointer.secondary_clicked,
            dragged: dragging,
            drag_started: dragging && input.pointer.primary_clicked,
            drag_stopped: sense.drag && owns_press && input.pointer.released,
            pointer: if dragging || hovered || (owns_press && input.pointer.released) { input.pointer.latest } else { None },
        };
        drop(input);
        if r.clicked {
            // clicking anything that is not a text field drops the caret, as egui did
            self.ctx.0.focus.set(None);
        }
        r
    }

    /// Puts a widget in `rect`. The only widget Camel has is the single-line text field.
    pub fn put(&mut self, rect: Rect, widget: TextEdit<'_>) -> Response {
        widget.show(self, rect)
    }

    pub(crate) fn finish(self) -> (Vec<paint::Entry>, Context) {
        let pointer = self.ctx.input(|i| i.pointer.pos);
        let hot = pointer.and_then(|p| self.seen.iter().rev().find(|(_, r, c)| r.contains(p) && c.contains(p)).map(|(id, ..)| *id));
        self.ctx.0.hot.set(hot);
        (self.painter.take(), self.ctx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_stable_and_distinct() {
        let root = Id::new("camel");
        assert_eq!(root.with(("tab", 2)), Id::new("camel").with(("tab", 2)));
        assert_ne!(root.with(("tab", 2)), root.with(("tab", 3)));
        assert_ne!(root.with("seek"), root.with("fader"));
    }

    /// A small button drawn inside a big row registers after it, and must be the one that reacts, or the clipboard's
    /// pin and the shelf's remove button would be dead.
    #[test]
    fn the_last_widget_over_the_pointer_wins_not_the_first() {
        let ctx = Context::detached();
        ctx.input_mut(|i| {
            i.pointer.pos = Some(pos2(45.0, 5.0));
            i.pointer.latest = Some(pos2(45.0, 5.0));
            i.pointer.primary_clicked = true;
        });
        let row = Rect::from_min_size(Pos2::ZERO, vec2(50.0, 10.0));
        let button = Rect::from_min_size(pos2(40.0, 0.0), vec2(10.0, 10.0));
        // the first frame only records which widgets are where
        let mut ui = Ui::new(ctx.clone(), Rect::EVERYTHING);
        ui.interact(row, Id::new("row"), Sense::click());
        ui.interact(button, Id::new("pin"), Sense::click());
        ui.finish();

        let mut ui = Ui::new(ctx, Rect::EVERYTHING);
        let row_resp = ui.interact(row, Id::new("row"), Sense::click());
        let pin_resp = ui.interact(button, Id::new("pin"), Sense::click());
        assert!(pin_resp.clicked() && pin_resp.hovered(), "the button inside the row takes the click");
        assert!(!row_resp.clicked() && !row_resp.hovered(), "the row under it does not");
    }

    #[test]
    fn a_widget_outside_its_clip_is_not_hit() {
        let ctx = Context::detached();
        ctx.input_mut(|i| i.pointer.pos = Some(pos2(5.0, 5.0)));
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(50.0, 50.0));
        let mut ui = Ui::new(ctx.clone(), Rect::EVERYTHING);
        // clipped to a region the pointer is not in
        ui.set_clip_rect(Rect::from_min_size(pos2(100.0, 100.0), vec2(50.0, 50.0)));
        ui.interact(rect, Id::new("hidden"), Sense::click());
        ui.finish();
        let mut ui = Ui::new(ctx, Rect::EVERYTHING);
        ui.set_clip_rect(Rect::from_min_size(pos2(100.0, 100.0), vec2(50.0, 50.0)));
        assert!(!ui.interact(rect, Id::new("hidden"), Sense::click()).hovered());
    }

    #[test]
    fn a_drag_stays_with_the_widget_the_press_started_in() {
        let ctx = Context::detached();
        ctx.input_mut(|i| {
            i.pointer.pos = Some(pos2(500.0, 500.0)); // pointer has left the widget
            i.pointer.latest = Some(pos2(500.0, 500.0));
            i.pointer.press_origin = Some(pos2(5.0, 5.0));
            i.pointer.down = true;
        });
        let mut ui = Ui::new(ctx, Rect::EVERYTHING);
        let r = ui.interact(Rect::from_min_size(Pos2::ZERO, vec2(10.0, 10.0)), Id::new("fader"), Sense::drag());
        assert!(r.dragged() && r.interact_pointer_pos() == Some(pos2(500.0, 500.0)));
    }

    #[test]
    fn consume_key_hides_the_press_from_everyone_after() {
        let ctx = Context::detached();
        ctx.input_mut(|i| i.presses.push(Press { key: Some(Key::Enter), modifiers: Modifiers::NONE, text: None }));
        assert!(ctx.input(|i| i.key_pressed(Key::Enter)));
        assert!(ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter)));
        assert!(!ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter)));
        assert!(!ctx.input(|i| i.key_pressed(Key::Enter)));
    }

    #[test]
    fn an_animation_reaches_its_target_and_retargets_without_jumping() {
        let ctx = Context::detached();
        let id = Id::new("play");
        assert_eq!(ctx.animate_bool_with_time(id, false, 0.3), 0.0);
        // a flip starts from where it is now, not from the far end
        let v = ctx.animate_bool_with_time(id, true, 0.3);
        assert!((0.0..0.2).contains(&v), "{v}");
        assert_eq!(ctx.animate_value_with_time(Id::new("instant"), 8.0, 0.0), 8.0);
    }

    #[test]
    fn rgba_becomes_bgra_for_the_atlas() {
        let img = ColorImage::from_rgba_unmultiplied([1, 1], &[10, 20, 30, 255]);
        assert_eq!(img.bgra, vec![30, 20, 10, 255]);
    }
}
