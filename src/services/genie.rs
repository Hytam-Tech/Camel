//! The dock's minimize and restore animation: a DWM thumbnail moves, the window itself is only minimized or restored.

use crate::taskbar::{self, Thumb};
use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{SendError, Sender, channel};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DWMWA_TRANSITIONS_FORCEDISABLED, DwmFlush, DwmGetWindowAttribute, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, EnumWindows, GetPropW, GetWindowPlacement, HWND_TOPMOST, LWA_ALPHA, MSG, PM_REMOVE, PeekMessageW,
    RemovePropW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SetLayeredWindowAttributes, SetPropW, SetWindowPos, WINDOWPLACEMENT,
    WPF_RESTORETOMAXIMIZED, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{BOOL, PCWSTR, w};

const DURATION: Duration = Duration::from_millis(220);
/// How long a program gets to answer before the overlay goes anyway.
const PATIENCE: Duration = Duration::from_millis(300);
/// Marks windows whose own animation is off: that setting outlives Camel and cannot be read back.
const MARK: PCWSTR = w!("CamelTransitionsOff");

struct Job {
    window: isize,
    icon: Option<RECT>,
    opening: bool,
}

/// The placement does not know where a snapped window sits, so its frame on screen is kept too.
type Seen = HashMap<isize, (RECT, RECT)>;

/// Clicks waiting; while there are any, the running animation jumps to its end.
static PENDING: AtomicUsize = AtomicUsize::new(0);

/// `icon` is in physical pixels. Plain focus changes queue up too, or a running restore would take the focus from a later click.
pub fn run(window: isize, icon: Option<RECT>, opening: bool) {
    static QUEUE: OnceLock<Sender<Job>> = OnceLock::new();
    PENDING.fetch_add(1, Ordering::Relaxed);
    let queue = QUEUE.get_or_init(|| {
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            // left by a run that was killed together with its watchdog
            release_all();
            let mut seen = Seen::new();
            for job in rx {
                PENDING.fetch_sub(1, Ordering::Relaxed);
                play(&job, &mut seen);
            }
        });
        tx
    });
    if let Err(SendError(job)) = queue.send(Job { window, icon, opening }) {
        plain(job.window, job.opening);
    }
}

fn plain(window: isize, opening: bool) {
    if opening { taskbar::focus(window) } else { taskbar::minimize(window) }
}

fn play(job: &Job, seen: &mut Seen) {
    let h = taskbar::hwnd(job.window);
    let act = || plain(job.window, job.opening);
    let minimized = || taskbar::minimized(job.window);
    // an earlier click may have done it already
    let animate = minimized() == job.opening && !crate::system::reduced_motion();
    let Some(stage) = job.icon.filter(|_| animate).and_then(|icon| Stage::new(job, icon, seen)) else { return act() };
    if job.opening {
        stage.run(true);
        let _still = Still::new(h);
        act();
        wait_until(|| !minimized());
        // the program paints its first frame under the picture
        (0..4).for_each(|_| next_frame());
    } else {
        stage.thumb.show(stage.at(0.0), 255);
        // on screen before the window goes, so there is no gap
        (0..2).for_each(|_| next_frame());
        // refused for a program with more rights than Camel
        let Some(_still) = Still::new(h) else {
            drop(stage);
            return act();
        };
        act();
        if wait_until(minimized) {
            stage.run(false);
        }
    }
}

fn wait_until(done: impl Fn() -> bool) -> bool {
    let start = Instant::now();
    while !done() {
        if start.elapsed() > PATIENCE {
            return false;
        }
        next_frame();
    }
    true
}

/// Also answers what was sent to the overlay meanwhile.
fn next_frame() {
    // SAFETY: a live message buffer, filled before it is dispatched.
    unsafe {
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            DispatchMessageW(&msg);
        }
        if DwmFlush().is_err() {
            std::thread::sleep(Duration::from_millis(8));
        }
    }
}

/// Covers both ends of the way and never changes size.
struct Stage {
    // before the overlay, so it is dropped first
    thumb: Thumb,
    overlay: Overlay,
    window: RECT,
    icon: RECT,
}

impl Stage {
    fn new(job: &Job, icon: RECT, seen: &mut Seen) -> Option<Self> {
        let h = taskbar::hwnd(job.window);
        let mut place = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        // SAFETY: a live struct with its size set.
        unsafe { GetWindowPlacement(h, &mut place) }.ok()?;
        let normal = place.rcNormalPosition;
        let known = if job.opening {
            seen.remove(&job.window).filter(|(then, _)| *then == normal).map(|(_, frame)| frame)
        } else {
            let frame = frame_bounds(h)?;
            // closed windows are not tracked; the list only has to stay small
            if seen.len() > 64 {
                seen.clear();
            }
            seen.insert(job.window, (normal, frame));
            Some(frame)
        };
        let overlay = Overlay::new()?;
        let thumb = Thumb::new(overlay.0.0 as isize, job.window)?;
        let source = thumb.source_size();
        let window = known.filter(|f| !job.opening || size(f) == source).unwrap_or_else(|| {
            let maximized = place.flags.contains(WPF_RESTORETOMAXIMIZED);
            restored(normal, source, maximized, &monitor_of(h))
        });
        if size(&window).0 <= 0 || size(&window).1 <= 0 {
            return None;
        }
        let stage = Self { icon: fit(size(&window), icon), thumb, overlay, window };
        stage.thumb.show(stage.at(if job.opening { 1.0 } else { 0.0 }), if job.opening { 0 } else { 255 });
        stage.overlay.cover(union(&stage.window, &stage.icon));
        Some(stage)
    }

    /// In the overlay's pixels.
    fn at(&self, t: f32) -> RECT {
        let (r, o) = (between(&self.window, &self.icon, t), union(&self.window, &self.icon));
        RECT { left: r.left - o.left, top: r.top - o.top, right: r.right - o.left, bottom: r.bottom - o.top }
    }

    fn run(&self, opening: bool) {
        let start = Instant::now();
        loop {
            let p = if PENDING.load(Ordering::Relaxed) > 0 { 1.0 } else { (start.elapsed().as_secs_f32() / DURATION.as_secs_f32()).min(1.0) };
            let t = if opening { 1.0 - ease(p) } else { ease(p) };
            self.thumb.show(self.at(t), opacity(t));
            next_frame();
            if p >= 1.0 {
                return;
            }
        }
    }
}

struct Overlay(HWND);

impl Overlay {
    /// See-through without a surface of its own; layered and transparent together let clicks through.
    fn new() -> Option<Self> {
        let style = WS_EX_NOREDIRECTIONBITMAP | WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        // SAFETY: a class Windows brings, and handles made here.
        unsafe {
            let h = CreateWindowExW(style, w!("STATIC"), None, WS_POPUP, 0, 0, 0, 0, None, None, None, None).ok()?;
            let this = Self(h);
            SetLayeredWindowAttributes(h, Default::default(), 255, LWA_ALPHA).ok()?;
            let _ = set_transitions_off(h, true);
            Some(this)
        }
    }

    fn cover(&self, r: RECT) {
        let (w, h) = size(&r);
        // SAFETY: the overlay lives as long as `self`. Two steps: a move to a screen of another scale is over before it shows.
        unsafe {
            let _ = SetWindowPos(self.0, Some(HWND_TOPMOST), r.left, r.top, w, h, SWP_NOACTIVATE);
            let _ = SetWindowPos(self.0, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW);
        }
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        // SAFETY: made on this thread, destroyed once.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

fn set_transitions_off(h: HWND, off: bool) -> windows::core::Result<()> {
    let off = BOOL::from(off);
    // SAFETY: the attribute is a BOOL, and the value lives through the call.
    unsafe { DwmSetWindowAttribute(h, DWMWA_TRANSITIONS_FORCEDISABLED, (&raw const off).cast(), size_of::<BOOL>() as u32) }
}

/// Windows' own animation off for one window; the mark is set before and removed after.
struct Still(HWND);

impl Still {
    fn new(h: HWND) -> Option<Self> {
        // SAFETY: the value is only ever compared with null, never used as a handle.
        unsafe { SetPropW(h, MARK, Some(HANDLE(std::ptr::dangling_mut()))) }.ok()?;
        let still = Self(h);
        set_transitions_off(h, true).ok()?;
        Some(still)
    }
}

impl Drop for Still {
    fn drop(&mut self) {
        release(self.0);
    }
}

fn release(h: HWND) {
    if set_transitions_off(h, false).is_ok() {
        // SAFETY: a static name; a window that is gone makes it fail.
        let _ = unsafe { RemovePropW(h, MARK) };
    }
}

pub fn release_all() {
    unsafe extern "system" fn each(h: HWND, _: LPARAM) -> BOOL {
        // SAFETY: a window Windows just listed, and a static name.
        if !unsafe { GetPropW(h, MARK) }.is_invalid() {
            release(h);
        }
        true.into()
    }
    // SAFETY: the callback takes nothing from the parameter.
    let _ = unsafe { EnumWindows(Some(each), LPARAM(0)) };
}

/// Without the invisible edges the window is resized by.
fn frame_bounds(h: HWND) -> Option<RECT> {
    let mut r = RECT::default();
    // SAFETY: the attribute is a RECT, written into a live one.
    unsafe { DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS, (&raw mut r).cast(), size_of::<RECT>() as u32) }.ok()?;
    Some(r)
}

fn monitor_of(h: HWND) -> MONITORINFO {
    let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: a live struct with its size set.
    let _ = unsafe { GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut mi) };
    mi
}

fn size(r: &RECT) -> (i32, i32) {
    (r.right - r.left, r.bottom - r.top)
}

/// The normal position includes the invisible edges and is counted from the corner of the work area.
fn restored(normal: RECT, (w, h): (i32, i32), maximized: bool, screen: &MONITORINFO) -> RECT {
    let (work, all) = (screen.rcWork, screen.rcMonitor);
    let (left, top) =
        if maximized { (work.left, work.top) } else { (normal.left + (size(&normal).0 - w) / 2 + work.left - all.left, normal.top + work.top - all.top) };
    RECT { left, top, right: left + w, bottom: top + h }
}

fn fit((w, h): (i32, i32), icon: RECT) -> RECT {
    let (iw, ih) = size(&icon);
    let k = (iw as f32 / w as f32).min(ih as f32 / h as f32);
    let (w, h) = ((w as f32 * k).round().max(1.0) as i32, (h as f32 * k).round().max(1.0) as i32);
    let (left, top) = (icon.left + (iw - w) / 2, icon.top + (ih - h) / 2);
    RECT { left, top, right: left + w, bottom: top + h }
}

fn union(a: &RECT, b: &RECT) -> RECT {
    RECT { left: a.left.min(b.left), top: a.top.min(b.top), right: a.right.max(b.right), bottom: a.bottom.max(b.bottom) }
}

fn between(a: &RECT, b: &RECT, t: f32) -> RECT {
    let mix = |a: i32, b: i32| (a as f32 + (b - a) as f32 * t).round() as i32;
    RECT { left: mix(a.left, b.left), top: mix(a.top, b.top), right: mix(a.right, b.right), bottom: mix(a.bottom, b.bottom) }
}

fn ease(p: f32) -> f32 {
    p * p * (3.0 - 2.0 * p)
}

fn opacity(t: f32) -> u8 {
    (((1.0 - t) / 0.3).clamp(0.0, 1.0) * 255.0).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT { left, top, right, bottom }
    }

    #[test]
    fn the_picture_goes_from_the_window_to_the_icon_in_the_windows_shape() {
        let window = rect(-1920, 100, -320, 1000);
        let icon = fit(size(&window), rect(900, 1030, 948, 1078));
        assert_eq!(icon, rect(900, 1040, 948, 1067), "centred, 16:9 in a square");
        assert_eq!((between(&window, &icon, 0.0), between(&window, &icon, 1.0)), (window, icon));
        let (w, h) = size(&between(&window, &icon, 0.5));
        assert!((w as f32 / h as f32 - 16.0 / 9.0).abs() < 0.02);
        assert_eq!(union(&window, &icon), rect(-1920, 100, 948, 1067));
        assert_eq!(size(&fit((4000, 10), rect(0, 0, 40, 40))), (40, 1), "never empty");
    }

    #[test]
    fn easing_starts_and_ends_still_and_never_turns_back() {
        assert_eq!((ease(0.0), ease(0.5), ease(1.0)), (0.0, 0.5, 1.0));
        assert!((0..100).all(|i| ease(i as f32 / 100.0) < ease((i + 1) as f32 / 100.0)));
        assert_eq!((opacity(0.0), opacity(0.5), opacity(1.0)), (255, 255, 0));
    }

    #[test]
    fn a_minimized_window_grows_back_to_where_it_was() {
        let screen = MONITORINFO { rcMonitor: rect(0, 0, 1920, 1080), rcWork: rect(0, 40, 1920, 1032), ..Default::default() };
        // from Windows 11 at 100%: 7 invisible pixels at the left, right and bottom
        assert_eq!(restored(rect(432, 112, 1565, 647), (1119, 528), false, &screen), rect(439, 152, 1558, 680));
        assert_eq!(restored(rect(276, 191, 1572, 887), (1920, 992), true, &screen), rect(0, 40, 1920, 1032));
    }

    #[test]
    fn a_marked_window_is_released_when_the_animation_ends_or_camel_did_not_end_it() {
        let h = unsafe { CreateWindowExW(Default::default(), w!("STATIC"), None, WS_POPUP, 0, 0, 0, 0, None, None, None, None) }.unwrap();
        let marked = || !unsafe { GetPropW(h, MARK) }.is_invalid();
        let still = Still::new(h).unwrap();
        assert!(marked());
        drop(still);
        assert!(!marked());
        std::mem::forget(Still::new(h).unwrap());
        assert!(marked());
        release_all();
        assert!(!marked());
        let _ = unsafe { DestroyWindow(h) };
        assert!(Still::new(h).is_none(), "a closed window is left alone");
    }

    #[test]
    fn the_overlay_can_be_made_and_takes_a_thumbnail() {
        let overlay = Overlay::new().expect("the styles go together");
        let source = unsafe { CreateWindowExW(Default::default(), w!("STATIC"), None, WS_POPUP, 0, 0, 300, 200, None, None, None, None) }.unwrap();
        assert!(Thumb::new(overlay.0.0 as isize, source.0 as isize).is_some());
        let _ = unsafe { DestroyWindow(source) };
    }
}
