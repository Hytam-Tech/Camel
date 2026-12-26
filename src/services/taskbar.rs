//! The Windows taskbar while the dock replaces it; its setting is saved to disk first, so any later run can give it back.

use crate::dock::WinInfo;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::UI::Shell::{ABE_BOTTOM, ABM_GETSTATE, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS, ABM_SETSTATE, APPBARDATA, SHAppBarMessage};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, IsWindowVisible, SW_HIDE, SW_SHOWNA, ShowWindow, WM_APP};
use windows::core::w;

const ABS_AUTOHIDE: u32 = 0x1;
const ABS_ALWAYSONTOP: u32 = 0x2;

/// Set while this process has the taskbar hidden.
static HIDDEN: AtomicBool = AtomicBool::new(false);

fn state_path() -> Option<PathBuf> {
    crate::settings::data_dir().map(|d| d.join("taskbar-state"))
}

/// Camel hid the taskbar and did not give it back.
pub fn saved() -> bool {
    state_path().is_some_and(|p| p.exists())
}

/// The file is user-writable, so only the two auto-hide bits are taken from it.
fn parse_state(text: &str) -> Option<u32> {
    text.trim().parse::<u32>().ok().map(|s| s & (ABS_AUTOHIDE | ABS_ALWAYSONTOP))
}

fn bar_data(hwnd: HWND) -> APPBARDATA {
    APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, hWnd: hwnd, ..Default::default() }
}

/// Camel and other shells put windows of the same class in front, so it is told apart by the process that owns the desktop.
pub fn explorer_tray() -> Option<HWND> {
    use windows::Win32::UI::WindowsAndMessaging::GetShellWindow;
    // SAFETY: no arguments.
    let shell = pid_of(unsafe { GetShellWindow() });
    if shell == 0 {
        return None;
    }
    let mut after = None;
    // bounded, because the list can change while it is walked
    for _ in 0..32 {
        // SAFETY: a static class name and a handle Windows gave.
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

/// Of every screen.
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

/// Safe to repeat. Hides nothing and returns false when the setting could not be saved: nothing could give it back.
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

/// Safe to call from anywhere and more than once.
pub fn restore() {
    if let Some(path) = state_path() {
        if let Some(s) = std::fs::read_to_string(&path).ok().as_deref().and_then(parse_state) {
            set_state(s);
        }
        let _ = std::fs::remove_file(&path);
    }
    HIDDEN.store(false, Ordering::Relaxed);
    // a window the dock was minimizing when Camel ended
    crate::genie::release_all();
    for t in trays() {
        let _ = unsafe { ShowWindow(t, SW_SHOWNA) };
    }
}

/// For the panic hook and the exit paths.
pub fn restore_if_hidden() {
    if HIDDEN.load(Ordering::Relaxed) {
        restore();
    }
}

/// A second process that gives the taskbar back however this one ends.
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

/// Nothing needs to answer it: the dock re-reserves its strip when Explorer restarts.
const APPBAR_CALLBACK: u32 = WM_APP + 0x51;

/// In physical pixels.
pub fn primary_monitor() -> RECT {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint};
    let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe {
        let _ = GetMonitorInfoW(MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY), &mut mi);
    }
    mi.rcMonitor
}

/// In physical pixels. Explorer frees the strip when the window is destroyed, even after a crash.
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

/// In physical screen pixels.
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

pub fn pointer_at_bottom() -> bool {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
    let mut p = POINT::default();
    let m = primary_monitor();
    unsafe { GetCursorPos(&mut p) }.is_ok() && p.y >= m.bottom - 2 && (m.left..m.right).contains(&p.x)
}

/// A new one means Explorer restarted and the strip must be reserved again.
pub fn tray_id() -> isize {
    primary_tray().0 as isize
}

fn pid_of(hwnd: HWND) -> u32 {
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid
}

/// Without folder and ".exe"; empty when it cannot be read.
pub fn program_name(pid: u32) -> String {
    PathBuf::from(process_info(pid).0).file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The program file, and the packaged app it runs as (empty for an ordinary program).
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

/// A Store app's frame belongs to ApplicationFrameHost; the app owns the CoreWindow inside it.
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

/// Topmost first.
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

/// None when it is one of Camel's.
pub fn foreground() -> Option<isize> {
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    let h = unsafe { GetForegroundWindow() };
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    (!h.is_invalid() && pid != std::process::id()).then_some(h.0 as isize)
}

pub(crate) fn hwnd(h: isize) -> HWND {
    HWND(h as *mut std::ffi::c_void)
}

pub fn minimized(h: isize) -> bool {
    // SAFETY: Windows checks the handle.
    unsafe { windows::Win32::UI::WindowsAndMessaging::IsIconic(hwnd(h)) }.as_bool()
}

/// Each process's parent and program name.
fn process_tree() -> HashMap<u32, (u32, String)> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
    let mut tree = HashMap::new();
    // SAFETY: the snapshot is closed here; the entry is a live out-value with its size set.
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return tree };
        let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snapshot, &mut e);
        while more.is_ok() {
            let len = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
            tree.insert(e.th32ProcessID, (e.th32ParentProcessID, String::from_utf16_lossy(&e.szExeFile[..len]).to_lowercase()));
            more = Process32NextW(snapshot, &mut e);
        }
        let _ = CloseHandle(snapshot);
    }
    tree
}

/// `pid` and the processes that started it, up to the desktop.
fn lineage(tree: &HashMap<u32, (u32, String)>, mut pid: u32) -> Vec<u32> {
    let mut out = Vec::new();
    // a reused parent id can make a loop
    while let Some((parent, name)) = tree.get(&pid)
        && name != "explorer.exe"
        && !out.contains(&pid)
    {
        out.push(pid);
        pid = *parent;
    }
    out
}

/// The window of the app a process runs in, out of `windows` as (owner, handle).
fn host_window(tree: &HashMap<u32, (u32, String)>, pid: u32, windows: &[(u32, isize)]) -> Option<isize> {
    let chain = lineage(tree, pid);
    let owned = chain.iter().find_map(|p| windows.iter().find(|(owner, _)| owner == p));
    // Orca starts its terminals from a windowless copy of itself, so the window belongs to a process of the
    // same name outside the chain. Shells and Claude are left out: another one's window says nothing.
    let namesake = || {
        let name = |p: &u32| tree.get(p).map(|(_, name)| name.as_str());
        let apps = chain
            .iter()
            .rev()
            .filter_map(name)
            .filter(|n| !["claude.exe", "node.exe", "pwsh.exe", "powershell.exe", "cmd.exe", "bash.exe", "conhost.exe"].contains(n));
        apps.into_iter().find_map(|app| windows.iter().find(|(owner, _)| name(owner) == Some(app)))
    };
    owned.or_else(namesake).map(|(_, h)| *h)
}

/// Brings forward the window of the app (terminal or editor) that a Claude Code process runs in.
pub fn focus_host_of(pid: u32) -> bool {
    let tree = process_tree();
    // the id may have been given to another program since it was written down
    if !tree.get(&pid).is_some_and(|(_, name)| name == "claude.exe" || name == "node.exe") {
        return false;
    }
    let windows: Vec<(u32, isize)> = windows().iter().filter(|w| w.visible).map(|w| (pid_of(hwnd(w.hwnd)), w.hwnd)).collect();
    let found = host_window(&tree, pid, &windows);
    if let Some(h) = found {
        focus(h);
    }
    found.is_some()
}

/// Windows only lets the process that had the last input do this.
pub fn focus(h: isize) {
    use windows::Win32::UI::WindowsAndMessaging::{SW_RESTORE, SetForegroundWindow, ShowWindowAsync};
    unsafe {
        if minimized(h) {
            let _ = ShowWindowAsync(hwnd(h), SW_RESTORE);
        }
        let _ = SetForegroundWindow(hwnd(h));
    }
}

/// Camel's own included; 0 for the moment there is none.
pub fn front() -> isize {
    // SAFETY: no arguments.
    unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() }.0 as isize
}

/// Only works in answer to the user's input, like `focus`.
pub fn bring_front(h: isize) {
    if !minimized(h) {
        // SAFETY: Windows checks the handle.
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(hwnd(h)) };
    }
}

/// `bring_front` for the Windows key, which was not typed into Camel: an empty mouse event makes Camel the last to have had input.
pub fn raise(h: isize) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_MOUSE, SendInput};
    // SAFETY: all zeros is a mouse event that moves and presses nothing.
    unsafe { SendInput(&[INPUT { r#type: INPUT_MOUSE, ..Default::default() }], size_of::<INPUT>() as i32) };
    bring_front(h);
}

pub fn minimize(h: isize) {
    use windows::Win32::UI::WindowsAndMessaging::{SW_MINIMIZE, ShowWindowAsync};
    let _ = unsafe { ShowWindowAsync(hwnd(h), SW_MINIMIZE) };
}

/// A live DWM picture of another window; dropping it stops it.
pub struct Thumb(isize);

impl Thumb {
    pub fn new(dest: isize, source: isize) -> Option<Self> {
        use windows::Win32::Graphics::Dwm::DwmRegisterThumbnail;
        unsafe { DwmRegisterThumbnail(hwnd(dest), hwnd(source)) }.ok().map(Self)
    }

    /// In physical pixels.
    pub fn source_size(&self) -> (i32, i32) {
        use windows::Win32::Graphics::Dwm::DwmQueryThumbnailSourceSize;
        unsafe { DwmQueryThumbnailSourceSize(self.0) }.map_or((16, 10), |s| (s.cx.max(1), s.cy.max(1)))
    }

    /// `rect` is in physical pixels of the destination's client area.
    pub fn show(&self, rect: RECT, opacity: u8) {
        use windows::Win32::Graphics::Dwm::{
            DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY, DWM_TNP_RECTDESTINATION, DWM_TNP_SOURCECLIENTAREAONLY, DWM_TNP_VISIBLE, DwmUpdateThumbnailProperties,
        };
        let props = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY | DWM_TNP_SOURCECLIENTAREAONLY,
            rcDestination: rect,
            opacity,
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

pub fn open_location(exe: &std::path::Path) {
    let explorer = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from).join("explorer.exe");
    // a Windows path cannot contain a quote
    let args = format!("/select,\"{}\"", exe.display());
    std::thread::spawn(move || crate::platform::open_unelevated(explorer.as_os_str(), &args));
}

/// Through Explorer, so Windows shows its own UAC prompt instead of the program inheriting Camel's rights.
pub fn run_as_admin(target: &std::path::Path, args: &str) {
    let (target, args) = (target.as_os_str().to_owned(), args.to_owned());
    std::thread::spawn(move || crate::platform::shell_execute_unelevated(&target, &args, "runas"));
}

pub fn launch(target: &crate::dock::Target) {
    let name = std::ffi::OsString::from(target.shell_name());
    std::thread::spawn(move || crate::platform::open_unelevated(&name, ""));
}

/// It may still ask to save.
pub fn close(h: isize) {
    use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};
    let _ = unsafe { PostMessageW(Some(hwnd(h)), WM_CLOSE, WPARAM(0), LPARAM(0)) };
}

/// Not a part of Windows, not Camel, and not the frame that hosts every Store app.
fn endable(exe: &str) -> bool {
    let name = exe.rsplit('\\').next().unwrap_or_default().to_lowercase();
    let name = name.trim_end_matches(".exe");
    !name.is_empty() && name != "applicationframehost" && !crate::actions::protected(name)
}

/// A Store app's process is the one owning the CoreWindow in its frame.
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

/// As Task Manager does: nothing gets to save.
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

/// Alone (Start) or with a letter (`D` shows the desktop).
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
        // the value depends on the PC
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

#[cfg(test)]
mod lineage_tests {
    #[test]
    fn a_session_is_followed_up_to_the_app_but_not_the_desktop() {
        let tree = [(4, (3, "claude.exe")), (3, (2, "pwsh.exe")), (2, (1, "code.exe")), (1, (0, "explorer.exe"))];
        let tree = tree.into_iter().map(|(p, (parent, name))| (p, (parent, name.to_owned()))).collect();
        assert_eq!(super::lineage(&tree, 4), [4, 3, 2]);
    }

    #[test]
    fn an_app_that_hosts_its_terminals_without_a_window_is_found_by_name() {
        let tree = [
            (5, (4, "claude.exe")),
            (4, (3, "pwsh.exe")),
            (3, (2, "orca-terminal-host.exe")),
            (2, (99, "orca.exe")),
            (7, (1, "orca.exe")),
            (8, (1, "claude.exe")),
        ];
        let tree = tree.into_iter().map(|(p, (parent, name))| (p, (parent, name.to_owned()))).collect();
        assert_eq!(super::host_window(&tree, 5, &[(8, 80), (7, 70)]), Some(70));
        assert_eq!(super::host_window(&tree, 5, &[(8, 80)]), None);
    }
}
