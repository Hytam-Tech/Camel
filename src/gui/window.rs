//! The window and the frame loop; size, position and visibility go straight to Win32 on its HWND.

use super::paint::Entry;
use super::text::Fonts;
use super::{Context, DroppedFile, Key, Modifiers, Pos2, Press, Rect, Ui, Vec2, ViewportCommand, WindowLevel, pos2, render, text, vec2};
use gpui_kit::{
    AppContext as _, Bounds, Context as GpuiCx, ExternalPaths, FocusHandle, Focusable, InteractiveElement, IntoElement, ParentElement, Render, SharedString,
    Styled, Window, WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, canvas, div, px, size,
};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;
use windows::Win32::Foundation::HWND;

/// `logic` runs even while the window is hidden, `ui` draws.
pub(crate) trait App: 'static {
    fn logic(&mut self, ctx: &Context);
    fn ui(&mut self, ui: &mut Ui);
}

/// Read once a frame.
static SCALE: AtomicU32 = AtomicU32::new(1.0f32.to_bits());

pub(crate) fn scale_factor() -> f32 {
    f32::from_bits(SCALE.load(Ordering::Relaxed))
}

/// Input since the last frame, drained into `InputState`.
#[derive(Default)]
struct Pending {
    primary_clicked: bool,
    secondary_clicked: bool,
    middle_clicked: bool,
    down: bool,
    released: bool,
    press_origin: Option<Pos2>,
    scroll: Vec2,
    presses: Vec<Press>,
    /// Expires on its own, so a drag that leaves without dropping lets go of the Shelf.
    files_over: Option<std::time::Instant>,
    dropped: Vec<PathBuf>,
}

struct Root {
    app: Rc<RefCell<Box<dyn App>>>,
    ctx: Context,
    pending: Rc<RefCell<Pending>>,
    focus: FocusHandle,
    focused: bool,
}

impl Focusable for Root {
    fn focus_handle(&self, _: &gpui_kit::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Root {
    fn render(&mut self, window: &mut Window, _cx: &mut GpuiCx<Self>) -> impl IntoElement {
        let (app, ctx, pending) = (self.app.clone(), self.ctx.clone(), self.pending.clone());
        // asking on every render would notify this view forever
        if !self.focused {
            self.focused = true;
            window.focus(&self.focus, _cx);
        }

        let press = pending.clone();
        let release = pending.clone();
        let scroll = pending.clone();
        let keys = pending.clone();
        let dropped = pending.clone();
        let hovering = pending.clone();

        div()
            .track_focus(&self.focus)
            .key_context("Camel")
            .size_full()
            .on_mouse_down(gpui_kit::MouseButton::Left, move |e, window, _| {
                let mut p = press.borrow_mut();
                p.down = true;
                p.press_origin = Some(point(e.position));
                window.refresh();
            })
            .on_mouse_up(gpui_kit::MouseButton::Left, move |_, window, _| {
                let mut p = release.borrow_mut();
                p.down = false;
                p.released = true;
                p.primary_clicked = true;
                window.refresh();
            })
            .on_mouse_up(gpui_kit::MouseButton::Right, {
                let p = pending.clone();
                move |_, window, _| {
                    p.borrow_mut().secondary_clicked = true;
                    window.refresh();
                }
            })
            .on_mouse_up(gpui_kit::MouseButton::Middle, {
                let p = pending.clone();
                move |_, window, _| {
                    p.borrow_mut().middle_clicked = true;
                    window.refresh();
                }
            })
            .on_scroll(move |e, window, _| {
                let d = e.delta.pixel_delta(px(20.0));
                let mut p = scroll.borrow_mut();
                p.scroll += vec2(f32::from(d.x), f32::from(d.y));
                window.refresh();
            })
            .on_key_down(move |e, window, _| {
                let k = &e.keystroke;
                keys.borrow_mut().presses.push(Press {
                    key: Key::parse(&k.key),
                    modifiers: Modifiers { shift: k.modifiers.shift, ctrl: k.modifiers.control, alt: k.modifiers.alt },
                    text: k.key_char.clone(),
                });
                window.refresh();
            })
            .on_drag_move::<ExternalPaths>(move |_, window, _| {
                hovering.borrow_mut().files_over = Some(std::time::Instant::now());
                window.refresh();
            })
            .on_drop::<ExternalPaths>(move |paths, window, _| {
                let mut p = dropped.borrow_mut();
                p.files_over = None;
                p.dropped.extend(paths.paths().iter().cloned());
                window.refresh();
            })
            .child(canvas(|_, _, _| (), move |bounds, _, window, cx| frame(bounds, &app, &ctx, &pending, window, cx)).size_full())
    }
}

fn point(p: gpui_kit::Point<gpui_kit::Pixels>) -> Pos2 {
    pos2(f32::from(p.x), f32::from(p.y))
}

fn frame(
    bounds: Bounds<gpui_kit::Pixels>,
    app: &Rc<RefCell<Box<dyn App>>>,
    ctx: &Context,
    pending: &Rc<RefCell<Pending>>,
    window: &mut Window,
    cx: &mut gpui_kit::App,
) {
    SCALE.store(window.scale_factor().to_bits(), Ordering::Relaxed);
    FRAMES.fetch_add(1, Ordering::Relaxed);
    let screen =
        Rect::from_min_size(pos2(f32::from(bounds.origin.x), f32::from(bounds.origin.y)), vec2(f32::from(bounds.size.width), f32::from(bounds.size.height)));
    let monitor = window.display(cx).map(|d| {
        let b = d.bounds();
        vec2(f32::from(b.size.width), f32::from(b.size.height))
    });

    // ---- input: `down`, `press_origin` and `files_over` carry across frames
    let mouse = pointer_in_window(window).unwrap_or_else(|| point(window.mouse_position()));
    let (clicks, scroll, presses, dropped, down, press_origin, files_over) = {
        let mut p = pending.borrow_mut();
        let clicks = (p.primary_clicked, p.secondary_clicked, p.middle_clicked, p.released);
        (p.primary_clicked, p.secondary_clicked, p.middle_clicked, p.released) = (false, false, false, false);
        let files_over = p.files_over.is_some_and(|t| t.elapsed() < Duration::from_millis(200));
        (clicks, std::mem::take(&mut p.scroll), std::mem::take(&mut p.presses), std::mem::take(&mut p.dropped), p.down, p.press_origin, files_over)
    };
    ctx.input_mut(|i| {
        let over = screen.contains(mouse);
        i.pointer.pos = over.then_some(mouse);
        i.pointer.latest = Some(mouse);
        i.pointer.down = down;
        i.pointer.released = clicks.3;
        i.pointer.press_origin = press_origin;
        i.pointer.primary_clicked = clicks.0 && over;
        i.pointer.secondary_clicked = clicks.1 && over;
        i.pointer.middle_clicked = clicks.2 && over;
        i.smooth_scroll_delta = scroll;
        i.presses = presses;
        i.consumed.clear();
        let m = window.modifiers();
        i.modifiers = Modifiers { shift: m.shift, ctrl: m.control, alt: m.alt };
        i.raw.hovered_files = if files_over { vec![PathBuf::new()] } else { Vec::new() };
        i.raw.dropped_files = dropped.into_iter().map(DroppedFile).collect();
        i.viewport.focused = Some(window.is_window_active());
        i.viewport.monitor_size = monitor;
        i.screen = screen;
        let now = ctx.time();
        i.stable_dt = (now - i.time).max(0.0) as f32;
        i.time = now;
    });

    // ---- the frame
    ctx.0.prev_focus.set(ctx.0.focus.get());
    let mut app = app.borrow_mut();
    app.logic(ctx);
    let mut ui = Ui::new(ctx.clone(), screen);
    app.ui(&mut ui);
    let (list, _) = ui.finish();
    render::paint(list, window, cx);
    paint_tooltip(ctx, screen, window, cx);
    ctx.drop_unused_textures(window);

    // ---- what the frame asked the window for
    apply_commands(ctx, window, cx);
    // keeps the loop turning: GPUI rebuilds the whole scene, so no frame can be skipped
    window.request_animation_frame();
}

/// Drawn last, so it sits over the page.
fn paint_tooltip(ctx: &Context, screen: Rect, window: &mut Window, cx: &mut gpui_kit::App) {
    let Some((at, text)) = ctx.0.tooltip.borrow_mut().take() else { return };
    let screen = ctx.0.region.get().unwrap_or(screen);
    let p = super::Painter::new(ctx.clone(), screen);
    let galley = p.layout_no_wrap(text, text::FontId::new(10.5, super::FontFamily::Proportional), ecolor::Color32::from_gray(230));
    let pad = vec2(6.0, 3.0);
    let size = galley.size() + pad * 2.0;
    // below the pointer, above it when there is no room, and never off the sides
    let x = (at.x - size.x / 2.0).clamp(screen.left() + 2.0, (screen.right() - size.x - 2.0).max(screen.left() + 2.0));
    let below = at.y + 16.0;
    let y = if below + size.y <= screen.bottom() - 2.0 { below } else { (at.y - size.y - 10.0).max(screen.top() + 2.0) };
    let box_rect = Rect::from_min_size(pos2(x, y), size);
    p.rect_filled(box_rect, 6.0, ecolor::Color32::from_rgb(44, 44, 46));
    p.rect_stroke(box_rect, 6.0, super::Stroke::new(1.0, ecolor::Color32::from_white_alpha(24)), super::StrokeKind::Inside);
    p.galley(box_rect.min + pad, galley, ecolor::Color32::WHITE);
    let (list, _): (Vec<Entry>, _) = (p.take(), ());
    render::paint(list, window, cx);
}

fn apply_commands(ctx: &Context, window: &mut Window, cx: &mut gpui_kit::App) {
    let cmds: Vec<ViewportCommand> = std::mem::take(&mut *ctx.0.cmds.borrow_mut());
    if cmds.is_empty() {
        return;
    }
    let hwnd = hwnd(window);
    let (mut inner, mut outer) = (None, None);
    for cmd in cmds {
        match cmd {
            ViewportCommand::InnerSize(v) => inner = Some(v),
            ViewportCommand::OuterPosition(p) => outer = Some(p),
            ViewportCommand::Visible(show) => platform_show(hwnd, show),
            ViewportCommand::Region(r) => {
                ctx.0.region.set(Some(r));
                let k = scale_factor();
                let (min, max) = ((r.min.to_vec2() * k).floor(), (r.max.to_vec2() * k).ceil());
                crate::app::dock_view::set_region(hwnd.0 as isize, &[[min.x as i32, min.y as i32, max.x as i32, max.y as i32]]);
            }
            ViewportCommand::Focus => platform_focus(hwnd),
            ViewportCommand::Close => cx.quit(),
            ViewportCommand::WindowLevel(level) => platform_level(hwnd, level == WindowLevel::AlwaysOnTop),
        }
    }
    // the size has to go through GPUI: a bare SetWindowPos leaves the renderer's surface at the old size
    if let Some(at) = outer {
        platform_move(hwnd, at, scale_factor());
    }
    if let Some(s) = inner {
        window.resize(size(px(s.x), px(s.y)));
    }
}

pub(crate) fn hwnd(window: &Window) -> HWND {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => HWND(h.hwnd.get() as *mut std::ffi::c_void),
        _ => HWND(std::ptr::null_mut()),
    }
}

/// GPUI cannot set a window's position.
fn platform_move(hwnd: HWND, at: Pos2, scale: f32) {
    use windows::Win32::UI::WindowsAndMessaging::{SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos};
    if hwnd.is_invalid() {
        return;
    }
    let phys = |v: f32| (v * scale).round() as i32;
    unsafe {
        let _ = SetWindowPos(hwnd, None, phys(at.x), phys(at.y), 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

/// Stands still while the window is hidden or GPUI drops a frame request; the timer in `run` then turns the loop.
static FRAMES: AtomicU32 = AtomicU32::new(0);

fn platform_show(hwnd: HWND, show: bool) {
    use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOWNOACTIVATE, ShowWindow};
    if !hwnd.is_invalid() {
        unsafe {
            let _ = ShowWindow(hwnd, if show { SW_SHOWNOACTIVATE } else { SW_HIDE });
        }
    }
}

/// GPUI's own `mouse_position` goes stale when the notch resizes under a still pointer, which made it open and shut in a loop.
fn pointer_in_window(window: &Window) -> Option<Pos2> {
    use windows::Win32::Foundation::{POINT, RECT};
    use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetWindowRect};
    let hwnd = hwnd(window);
    if hwnd.is_invalid() {
        return None;
    }
    let (mut p, mut r) = (POINT::default(), RECT::default());
    unsafe {
        GetCursorPos(&mut p).ok()?;
        GetWindowRect(hwnd, &mut r).ok()?;
    }
    let scale = window.scale_factor().max(0.01);
    Some(pos2((p.x - r.left) as f32 / scale, (p.y - r.top) as f32 / scale))
}

fn platform_title(hwnd: HWND, title: &str) {
    use windows::Win32::UI::WindowsAndMessaging::SetWindowTextW;
    if !hwnd.is_invalid() {
        unsafe {
            let _ = SetWindowTextW(hwnd, &windows::core::HSTRING::from(title));
        }
    }
}

fn platform_focus(hwnd: HWND) {
    use windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow;
    if !hwnd.is_invalid() {
        unsafe {
            let _ = SetForegroundWindow(hwnd);
        }
    }
}

fn platform_level(hwnd: HWND, on_top: bool) {
    use windows::Win32::UI::WindowsAndMessaging::{HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos};
    if !hwnd.is_invalid() {
        unsafe {
            let _ = SetWindowPos(hwnd, Some(if on_top { HWND_TOPMOST } else { HWND_NOTOPMOST }), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }
}

/// `then` opens the other windows once the app runs, and gets the UI face's family name.
pub(crate) fn run(
    title: &'static str,
    start: Vec2,
    always_on_top: bool,
    build: impl FnOnce(&Context) -> Box<dyn App> + 'static,
    then: impl FnOnce(&mut gpui_kit::App, SharedString) + 'static,
) {
    gpui_kit::application().with_assets(crate::app::dock_view::Assets).run(move |cx: &mut gpui_kit::App| {
        // the dock's components need it
        gpui_kit::init(cx);
        let (regular, bold) = install_fonts(cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: gpui_kit::point(px(0.0), px(0.0)), size: size(px(start.x), px(start.y)) })),
            titlebar: None,
            focus: false,
            show: true,
            // a tool window without frame or taskbar button, above the normal z-band
            kind: WindowKind::PopUp,
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            display_id: None,
            window_background: WindowBackgroundAppearance::Transparent,
            app_id: Some("Camel".to_owned()),
            window_min_size: None,
            window_decorations: None,
            tabbing_identifier: None,
            // full rate even though the notch is rarely the active window
            inactive_frame_interval: None,
            ..WindowOptions::default()
        };
        let ctx = Context::new();
        let family = regular.clone();
        let opening = cx.open_window(options, move |window, cx| {
            ctx.set_fonts(Rc::new(Fonts::new(window.text_system().clone(), regular, bold)));
            // a PopUp is not topmost by itself
            platform_level(hwnd(window), always_on_top);
            crate::platform::strip_window_frame(hwnd(window).0 as isize);
            // GPUI's `show` does not put a PopUp on screen on Windows
            platform_show(hwnd(window), true);
            // `monitor::keep_on_top` finds the window by this title
            platform_title(hwnd(window), title);
            let ctx2 = ctx.clone();
            cx.new(|cx| {
                // while no frame runs, this keeps the app's logic turning, or a hidden window would never come back
                cx.spawn_in(window, async move |this, cx| {
                    let mut seen = 0;
                    loop {
                        cx.background_executor().timer(Duration::from_millis(250)).await;
                        let frames = FRAMES.load(Ordering::Relaxed);
                        if std::mem::replace(&mut seen, frames) != frames {
                            continue;
                        }
                        let ok = this.update_in(cx, |root: &mut Root, window, cx| {
                            root.app.borrow_mut().logic(&root.ctx);
                            apply_commands(&root.ctx, window, cx);
                            cx.notify();
                        });
                        if ok.is_err() {
                            break;
                        }
                    }
                })
                .detach();
                Root {
                    app: Rc::new(RefCell::new(build(&ctx2))),
                    ctx: ctx2,
                    pending: Rc::new(RefCell::new(Pending::default())),
                    focus: cx.focus_handle(),
                    focused: false,
                }
            })
        });
        cx.spawn(async move |cx| {
            if opening.await.is_err() {
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
        then(cx, family);
    });
}

/// SF Pro only when its files are next to the exe, otherwise the embedded Open Sans (OFL).
fn install_fonts(cx: &mut gpui_kit::App) -> (SharedString, SharedString) {
    let exe = std::env::current_exe().ok().and_then(|p| p.parent().map(PathBuf::from)).unwrap_or_default();
    let dirs = [exe.join("fonts"), exe.join("../../fonts"), PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fonts")];
    let load = |file: &str| dirs.iter().find_map(|d| std::fs::read(d.join(file)).ok());
    let sf = (load("SF-Pro-Display-Regular.otf"), load("SF-Pro-Display-Semibold.otf"));
    let fonts = match &sf {
        (Some(r), Some(b)) => vec![std::borrow::Cow::Owned(r.clone()), std::borrow::Cow::Owned(b.clone())],
        _ => vec![
            std::borrow::Cow::Borrowed(include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/OpenSans-Regular.ttf")).as_slice()),
            std::borrow::Cow::Borrowed(include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/OpenSans-SemiBold.ttf")).as_slice()),
        ],
    };
    let installed = cx.text_system().add_fonts(fonts).is_ok();
    let family: SharedString = match (installed, sf.0.is_some() && sf.1.is_some()) {
        (true, true) => "SF Pro Display".into(),
        (true, false) => "Open Sans".into(),
        // nothing registered
        (false, _) => "Segoe UI".into(),
    };
    (family.clone(), family)
}
