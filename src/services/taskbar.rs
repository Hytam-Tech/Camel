//! The Windows taskbar while Camel's dock replaces it: hiding it, always giving it back with the auto-hide setting the
//! user had, reserving the dock's strip of screen, listing the windows, and the shell keys the dock presses.
//!
//! The taskbar is hidden by switching it to auto-hide (so it stops reserving its strip) and hiding its windows. The
//! setting it had is written to `%APPDATA%\Camel\taskbar-state` first, so it can be put back by whoever runs next:
//! Camel when the dock is switched off or Camel quits, the `--watch-taskbar` process when Camel is killed or crashes,
//! the next start, or `camel.exe --restore-taskbar`.

use crate::dock::WinInfo;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::UI::Shell::{ABE_BOTTOM, ABM_GETSTATE, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS, ABM_SETSTATE, APPBARDATA, SHAppBarMessage};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, IsWindowVisible, SW_HIDE, SW_SHOWNA, ShowWindow, WM_APP};
use windows::core::w;

const ABS_AUTOHIDE: u32 = 0x1;
const ABS_ALWAYSONTOP: u32 = 0x2;

/// Set while this process has the taskbar hidden; the panic hook gives it back only then.
static HIDDEN: AtomicBool = AtomicBool::new(false);

fn state_path() -> Option<PathBuf> {
    crate::settings::data_dir().map(|d| d.join("taskbar-state"))
}

/// Whether a hidden taskbar's original setting is on disk: Camel hid it and did not give it back.
pub fn saved() -> bool {
    state_path().is_some_and(|p| p.exists())
}

/// The setting as saved. The file is user-writable, so only the two auto-hide bits are ever taken from it.
fn parse_state(text: &str) -> Option<u32> {
    text.trim().parse::<u32>().ok().map(|s| s & (ABS_AUTOHIDE | ABS_ALWAYSONTOP))
}

fn bar_data(hwnd: HWND) -> APPBARDATA {
    APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, hWnd: hwnd, ..Default::default() }
}

/// Explorer's own taskbar window. Camel (`tray::Host`) and other shells put windows of the same class in front of it, so
/// it is told apart by its process: the one that owns the desktop. None while Explorer is not running.
pub fn explorer_tray() -> Option<HWND> {
    use windows::Win32::UI::WindowsAndMessaging::GetShellWindow;
    // SAFETY: no arguments.
    let shell = pid_of(unsafe { GetShellWindow() });
    if shell == 0 {
        return None;
    }
    let mut after = None;
    // a window that closes meanwhile ends the walk early, and a list that keeps changing does not hold it here
    for _ in 0..32 {
        // SAFETY: a static class name, and a window handle Windows gave.
        let h = unsafe { FindWindowExW(None, after, w!("Shell_TrayWnd"), None) }.ok().filter(|h| !h.is_invalid())?;
        if pid_of(h) == shell {
            return Some(h);
        }
        after = Some(h);
    }
    None
}

fn primary_tray() -> HWND {
    explorer_tray().unwrap_or_default()
}

/// The taskbar of the main screen and the ones of the other screens.
fn trays() -> Vec<HWND> {
    let mut out = vec![primary_tray()];
    let mut after = HWND::default();
    while let Ok(h) = unsafe { FindWindowExW(None, Some(after), w!("Shell_SecondaryTrayWnd"), None) } {
        if h.is_invalid() || out.contains(&h) {
            break;
        }
        out.push(h);
        after = h;
    }
    out.retain(|h| !h.is_invalid());
    out
}

pub(crate) fn state() -> u32 {
    let mut d = bar_data(HWND::default());
    unsafe { SHAppBarMessage(ABM_GETSTATE, &mut d) as u32 }
}

fn set_state(s: u32) {
    let mut d = bar_data(primary_tray());
    d.lParam = LPARAM(s as isize);
    unsafe { SHAppBarMessage(ABM_SETSTATE, &mut d) };
}

/// Hides the taskbar on every screen, saving its setting first. Safe to call again and again: it puts back only
/// what Explorer brought back (a restarted Explorer, a new screen). Returns false, and hides nothing, when the setting
/// could not be saved, because then nothing could give the taskbar back as it was.
pub fn hide() -> bool {
    let Some(path) = state_path() else { return false };
    if !path.exists() {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if crate::settings::write_atomic(&path, state().to_string().as_bytes()).is_err() {
            return false;
        }
    }
    HIDDEN.store(true, Ordering::Relaxed);
    let s = state();
    if s & ABS_AUTOHIDE == 0 {
        set_state(s | ABS_AUTOHIDE);
    }
    for t in trays() {
        if unsafe { IsWindowVisible(t) }.as_bool() {
            let _ = unsafe { ShowWindow(t, SW_HIDE) };
        }
    }
    true
}

/// Gives the taskbar back: the saved auto-hide setting, then its windows. Showing the windows is harmless when they
/// were never hidden, so this is safe to call from anywhere and more than once.
pub fn restore() {
    if let Some(path) = state_path() {
        if let Some(s) = std::fs::read_to_string(&path).ok().as_deref().and_then(parse_state) {
            set_state(s);
        }
        let _ = std::fs::remove_file(&path);
    }
    HIDDEN.store(false, Ordering::Relaxed);
    for t in trays() {
        let _ = unsafe { ShowWindow(t, SW_SHOWNA) };
    }
}

/// For the panic hook and the exit paths: gives the taskbar back only if this process took it.
pub fn restore_if_hidden() {
    if HIDDEN.load(Ordering::Relaxed) {
        restore();
    }
}

/// Starts `camel.exe --watch-taskbar <pid>` once per run: a small second process that waits for this one to end, however
/// it ends (Quit, a crash, Task Manager), and then gives the taskbar back.
pub fn spawn_watchdog() {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::Relaxed) {
        return;
    }
    use std::os::windows::process::CommandExt;
    let Ok(exe) = std::env::current_exe() else { return };
    let started = std::process::Command::new(exe)
        .args(["--watch-taskbar", &std::process::id().to_string()])
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .spawn();
    if started.is_err() {
        STARTED.store(false, Ordering::Relaxed);
    }
}

/// The watchdog's whole life: wait for `pid` to end, then restore the taskbar.
pub fn watch(pid: u32) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
    if let Ok(h) = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) } {
        unsafe {
            WaitForSingleObject(h, INFINITE);
            let _ = CloseHandle(h);
        }
    }
    restore();
}

/// The message Explorer would send about the reserved strip. Nothing needs to answer it: the dock re-reserves its strip
/// on its own when Explorer restarts.
const APPBAR_CALLBACK: u32 = WM_APP + 0x51;

/// The main screen's rectangle in physical pixels.
pub fn primary_monitor() -> RECT {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint};
    let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe {
        let _ = GetMonitorInfoW(MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY), &mut mi);
    }
    mi.rcMonitor
}

/// Reserves a strip `height` physical pixels tall along the bottom of the main screen for `hwnd`, so maximized windows
/// stop above the dock. Explorer frees the strip by itself when the window is destroyed, even after a crash.
pub fn reserve(hwnd: isize, height: i32) {
    let hwnd = HWND(hwnd as *mut std::ffi::c_void);
    let mut d = bar_data(hwnd);
    d.uCallbackMessage = APPBAR_CALLBACK;
    unsafe { SHAppBarMessage(ABM_NEW, &mut d) };
    let m = primary_monitor();
    d.uEdge = ABE_BOTTOM;
    d.rc = RECT { left: m.left, top: m.bottom - height, right: m.right, bottom: m.bottom };
    unsafe { SHAppBarMessage(ABM_QUERYPOS, &mut d) };
    d.rc.top = d.rc.bottom - height;
    unsafe { SHAppBarMessage(ABM_SETPOS, &mut d) };
}

pub fn unreserve(hwnd: isize) {
    let mut d = bar_data(HWND(hwnd as *mut std::ffi::c_void));
    unsafe { SHAppBarMessage(ABM_REMOVE, &mut d) };
}

/// The pointer and a window's rectangle, both in physical screen pixels.
pub fn pointer_and_rect(h: isize) -> Option<(windows::Win32::Foundation::POINT, RECT)> {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetWindowRect};
    let (mut p, mut r) = (POINT::default(), RECT::default());
    unsafe {
        GetCursorPos(&mut p).ok()?;
        GetWindowRect(hwnd(h), &mut r).ok()?
    };
    Some((p, r))
}

/// The pointer rests on the bottom edge of the main screen, which brings back a dock that hides itself.
pub fn pointer_at_bottom() -> bool {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
    let mut p = POINT::default();
    let m = primary_monitor();
    unsafe { GetCursorPos(&mut p) }.is_ok() && p.y >= m.bottom - 2 && (m.left..m.right).contains(&p.x)
}

/// Explorer's taskbar window, which is replaced when Explorer restarts; a new one means the strip must be reserved again.
pub fn tray_id() -> isize {
    primary_tray().0 as isize
}

fn pid_of(hwnd: HWND) -> u32 {
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid
}

/// The program's name without its folder and ".exe", empty when it cannot be read.
pub fn program_name(pid: u32) -> String {
    PathBuf::from(process_info(pid).0).file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The program file of a process, and the packaged app it runs as (empty for an ordinary program).
fn process_info(pid: u32) -> (String, String) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
    let Ok(h) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else { return Default::default() };
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    let exe = unsafe { QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, windows::core::PWSTR(buf.as_mut_ptr()), &mut len) }
        .map_or_else(|_| String::new(), |()| String::from_utf16_lossy(&buf[..len as usize]));
    let mut id = [0u16; 260];
    let mut id_len = id.len() as u32;
    let app = if unsafe { GetApplicationUserModelId(h, &mut id_len, Some(windows::core::PWSTR(id.as_mut_ptr()))) }.is_ok() {
        String::from_utf16_lossy(&id[..id_len.saturating_sub(1) as usize])
    } else {
        String::new()
    };
    let _ = unsafe { CloseHandle(h) };
    (exe, app)
}

/// A window's program and packaged app. A Store app's frame belongs to ApplicationFrameHost; the app itself owns the
/// CoreWindow inside it, so that is where its app id is read. A suspended app has none inside, and stays unnamed.
fn program_of(hwnd: HWND) -> (String, String) {
    use windows::Win32::UI::WindowsAndMessaging::FindWindowExW;
    let (exe, app) = process_info(pid_of(hwnd));
    if !exe.to_lowercase().ends_with(r"\applicationframehost.exe") {
        return (exe, app);
    }
    let core = unsafe { FindWindowExW(Some(hwnd), None, w!("Windows.UI.Core.CoreWindow"), None) };
    let app = core.ok().filter(|c| !c.is_invalid()).map(|c| process_info(pid_of(c)).1).unwrap_or_default();
    (exe, app)
}

/// Every top-level window, topmost first, described for `dock::is_task_window`.
pub fn windows() -> Vec<WinInfo> {
    use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GW_OWNER, GWL_EXSTYLE, GetWindow, GetWindowLongPtrW, GetWindowTextW, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    };
    unsafe extern "system" fn each(hwnd: HWND, out: LPARAM) -> windows_core::BOOL {
        unsafe { (*(out.0 as *mut Vec<HWND>)).push(hwnd) };
        true.into()
    }
    let mut all: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&raw mut all as isize));
    }
    all.into_iter()
        .filter(|h| unsafe { IsWindowVisible(*h) }.as_bool())
        .map(|h| unsafe {
            let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
            let mut cloaked = 0u32;
            let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, (&raw mut cloaked).cast(), 4);
            let mut title = [0u16; 256];
            let n = GetWindowTextW(h, &mut title).max(0) as usize;
            let mut info = WinInfo {
                hwnd: h.0 as isize,
                title: String::from_utf16_lossy(&title[..n]),
                exe: String::new(),
                app_id: String::new(),
                visible: true,
                cloaked: cloaked != 0,
                owned: GetWindow(h, GW_OWNER).is_ok_and(|o| !o.is_invalid()),
                tool: ex & WS_EX_TOOLWINDOW.0 != 0,
                app_window: ex & WS_EX_APPWINDOW.0 != 0,
                no_activate: ex & WS_EX_NOACTIVATE.0 != 0,
            };
            if crate::dock::is_task_window(&info) {
                (info.exe, info.app_id) = program_of(h);
            }
            info
        })
        .collect()
}

/// The window in front, unless it belongs to Camel itself.
pub fn foreground() -> Option<isize> {
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    let h = unsafe { GetForegroundWindow() };
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    (!h.is_invalid() && pid != std::process::id()).then_some(h.0 as isize)
}

fn hwnd(h: isize) -> HWND {
    HWND(h as *mut std::ffi::c_void)
}

/// Brings a window forward, restoring it first when it is minimized. Windows only lets the process that had the last
/// input do this; the click on the dock was that input.
pub fn focus(h: isize) {
    use windows::Win32::UI::WindowsAndMessaging::{IsIconic, SW_RESTORE, SetForegroundWindow, ShowWindowAsync};
    unsafe {
        if IsIconic(hwnd(h)).as_bool() {
            let _ = ShowWindowAsync(hwnd(h), SW_RESTORE);
        }
        let _ = SetForegroundWindow(hwnd(h));
    }
}

/// The window in front, Camel's own included; 0 for the moment there is none.
pub fn front() -> isize {
    // SAFETY: no arguments.
    unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() }.0 as isize
}

/// Gives a window the keyboard, unless it is minimized or gone. Like `focus`, it only works in answer to the user's input.
pub fn bring_front(h: isize) {
    use windows::Win32::UI::WindowsAndMessaging::{IsIconic, SetForegroundWindow};
    // SAFETY: Windows checks the handle; a stale one makes both calls fail.
    unsafe {
        if !IsIconic(hwnd(h)).as_bool() {
            let _ = SetForegroundWindow(hwnd(h));
        }
    }
}

pub fn minimize(h: isize) {
    use windows::Win32::UI::WindowsAndMessaging::{SW_MINIMIZE, ShowWindowAsync};
    let _ = unsafe { ShowWindowAsync(hwnd(h), SW_MINIMIZE) };
}

/// A live picture of another window, drawn by DWM into a rectangle of the dock's own window. Dropping it stops it.
pub struct Thumb(isize);

impl Thumb {
    pub fn new(dest: isize, source: isize) -> Option<Self> {
        use windows::Win32::Graphics::Dwm::DwmRegisterThumbnail;
        unsafe { DwmRegisterThumbnail(hwnd(dest), hwnd(source)) }.ok().map(Self)
    }

    /// The source window's size in physical pixels, for the aspect ratio.
    pub fn source_size(&self) -> (i32, i32) {
        use windows::Win32::Graphics::Dwm::DwmQueryThumbnailSourceSize;
        unsafe { DwmQueryThumbnailSourceSize(self.0) }.map_or((16, 10), |s| (s.cx.max(1), s.cy.max(1)))
    }

    /// Shows it in `rect`, in physical pixels of the dock window's client area.
    pub fn show(&self, rect: RECT) {
        use windows::Win32::Graphics::Dwm::{
            DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY, DWM_TNP_RECTDESTINATION, DWM_TNP_SOURCECLIENTAREAONLY, DWM_TNP_VISIBLE, DwmUpdateThumbnailProperties,
        };
        let props = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY | DWM_TNP_SOURCECLIENTAREAONLY,
            rcDestination: rect,
            opacity: 255,
            fVisible: true.into(),
            fSourceClientAreaOnly: false.into(),
            ..Default::default()
        };
        let _ = unsafe { DwmUpdateThumbnailProperties(self.0, &props) };
    }
}

impl Drop for Thumb {
    fn drop(&mut self) {
        let _ = unsafe { windows::Win32::Graphics::Dwm::DwmUnregisterThumbnail(self.0) };
    }
}

/// Opens Explorer with the program's file selected, as the user.
pub fn open_location(exe: &std::path::Path) {
    let explorer = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from).join("explorer.exe");
    // a Windows path cannot contain a quote, so quoting it is enough to keep it one argument
    let args = format!("/select,\"{}\"", exe.display());
    std::thread::spawn(move || crate::platform::open_unelevated(explorer.as_os_str(), &args));
}

/// Starts `target` through Explorer with the "runas" verb, so Windows shows its own UAC prompt. Camel's own rights are
/// never handed down: started from an elevated Camel directly it would get them without asking.
pub fn run_as_admin(target: &std::path::Path) {
    let target = target.as_os_str().to_owned();
    std::thread::spawn(move || crate::platform::shell_execute_unelevated(&target, "", "runas"));
}

/// Starts a pinned program or packaged app as the user.
pub fn launch(target: &crate::dock::Target) {
    let name = std::ffi::OsString::from(target.shell_name());
    std::thread::spawn(move || crate::platform::open_unelevated(&name, ""));
}

/// Asks a window to close, the way its own close button would; it may still ask to save.
pub fn close(h: isize) {
    use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};
    let _ = unsafe { PostMessageW(Some(hwnd(h)), WM_CLOSE, WPARAM(0), LPARAM(0)) };
}

/// Whether "End task" may end the program at `exe`: not a part of Windows, not Camel, and not the frame that hosts
/// every Store app at once.
fn endable(exe: &str) -> bool {
    let name = exe.rsplit('\\').next().unwrap_or_default().to_lowercase();
    let name = name.trim_end_matches(".exe");
    !name.is_empty() && name != "applicationframehost" && !crate::actions::protected(name)
}

/// The process behind a window, when it may be ended. A Store app's is the one owning the CoreWindow in its frame.
fn end_target(h: isize) -> Option<u32> {
    use windows::Win32::UI::WindowsAndMessaging::FindWindowExW;
    let mut pid = pid_of(hwnd(h));
    if process_info(pid).0.to_lowercase().ends_with(r"\applicationframehost.exe") {
        let core = unsafe { FindWindowExW(Some(hwnd(h)), None, w!("Windows.UI.Core.CoreWindow"), None) };
        pid = core.ok().filter(|c| !c.is_invalid()).map(pid_of)?;
    }
    endable(&process_info(pid).0).then_some(pid)
}

pub fn can_end(windows: &[isize]) -> bool {
    windows.iter().any(|w| end_target(*w).is_some())
}

/// Ends the programs behind these windows at once, as Task Manager does: nothing gets to save.
pub fn end_task(windows: &[isize]) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};
    let mut pids: Vec<u32> = windows.iter().filter_map(|w| end_target(*w)).collect();
    pids.sort_unstable();
    pids.dedup();
    for pid in pids {
        if let Ok(process) = unsafe { OpenProcess(PROCESS_TERMINATE, false, pid) } {
            let _ = unsafe { TerminateProcess(process, 1) };
            let _ = unsafe { CloseHandle(process) };
        }
    }
}

/// Presses the Windows key, alone (Start) or with a letter (`D` shows the desktop).
pub fn press_win(with: Option<u8>) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_LWIN,
    };
    let key = |vk: VIRTUAL_KEY, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) }, ..Default::default() } },
    };
    let mut seq = vec![key(VK_LWIN, false)];
    if let Some(c) = with {
        seq.extend([key(VIRTUAL_KEY(u16::from(c)), false), key(VIRTUAL_KEY(u16::from(c)), true)]);
    }
    seq.push(key(VK_LWIN, true));
    unsafe { SendInput(&seq, size_of::<INPUT>() as i32) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_auto_hide_bits_are_taken_from_the_saved_file() {
        assert_eq!(parse_state("3\n"), Some(3));
        assert_eq!(parse_state("2"), Some(2));
        assert_eq!(parse_state("4294967295"), Some(3), "other bits are dropped");
        assert_eq!(parse_state("auto"), None);
        assert_eq!(parse_state(""), None);
    }

    #[test]
    fn the_taskbar_state_can_be_read() {
        // the value depends on the PC; this proves the call is wired and nothing outside the two bits comes back
        assert_eq!(state() & !(ABS_AUTOHIDE | ABS_ALWAYSONTOP), 0);
    }
}

#[cfg(test)]
mod end_task_tests {
    #[test]
    fn end_task_never_reaches_windows_camel_or_the_store_frame() {
        for exe in [r"C:\Windows\explorer.exe", r"C:\Windows\System32\ApplicationFrameHost.exe", r"D:\x\Camel.exe", r"C:\Windows\System32\dwm.exe", ""] {
            assert!(!super::endable(exe), "{exe}");
        }
        assert!(super::endable(r"C:\Program Files\Mozilla Firefox\firefox.exe"));
    }
}
