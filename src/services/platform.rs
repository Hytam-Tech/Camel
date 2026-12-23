//! Process-level Windows glue: elevation, global hotkey, tray menu, fonts, window frame.

use global_hotkey::hotkey::{Code, HotKey, Modifiers as HkMods};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use tray_icon::menu::{CheckMenuItem, Menu, MenuId, MenuItem};
use tray_icon::{TrayIcon, TrayIconBuilder};

/// A Windows tool by absolute path. Camel runs elevated, and a program started by bare name is looked up in Camel's own
/// folder first, where a file dropped by a less privileged process would win.
pub(crate) fn system_tool(name: &str) -> PathBuf {
    let root = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
    root.join("System32").join(name)
}

/// Opens `target` as the signed-in user, without Camel's elevation, by asking the desktop Explorer window to start it
/// (the documented "ShellWindows -> IShellDispatch2::ShellExecute" route). Fails, and starts nothing, if Explorer is
/// not running: falling back to a direct start would hand the program administrator rights.
pub(crate) fn open_unelevated(target: &std::ffi::OsStr, args: &str) -> bool {
    shell_execute_unelevated(target, args, "open")
}

/// `open_unelevated` with another verb. With "runas", Explorer asks Windows for the rights, and Windows shows its own
/// UAC prompt: the program never inherits Camel's elevation.
pub(crate) fn shell_execute_unelevated(target: &std::ffi::OsStr, args: &str, verb: &str) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::System::Com::{CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, IDispatch, IServiceProvider};
    use windows::Win32::System::Variant::VARIANT;
    use windows::Win32::UI::Shell::{
        CSIDL_DESKTOP, IShellBrowser, IShellDispatch2, IShellFolderViewDual, IShellWindows, SID_STopLevelBrowser, SVGIO_BACKGROUND, SWC_DESKTOP,
        SWFO_NEEDDISPATCH, ShellWindows,
    };
    use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};
    use windows::core::{BSTR, Interface};
    let target = BSTR::from_wide(&target.encode_wide().collect::<Vec<_>>());
    let run = || -> windows::core::Result<()> {
        unsafe {
            // already initialised on the UI thread (OLE drag and drop) is fine; the result is not needed
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER)?;
            let mut hwnd = 0;
            let desktop = windows.FindWindowSW(&VARIANT::from(CSIDL_DESKTOP as i32), &VARIANT::default(), SWC_DESKTOP, &mut hwnd, SWFO_NEEDDISPATCH)?;
            let browser: IShellBrowser = desktop.cast::<IServiceProvider>()?.QueryService(&SID_STopLevelBrowser)?;
            // the view only hands out IDispatch for its background; IShellFolderViewDual is asked of that
            let background: IDispatch = browser.QueryActiveShellView()?.GetItemObject(SVGIO_BACKGROUND)?;
            let view: IShellFolderViewDual = background.cast()?;
            let shell: IShellDispatch2 = view.Application()?.cast()?;
            // Explorer starts the program, so it needs leave to bring the new window to the front
            let _ = AllowSetForegroundWindow(ASFW_ANY);
            shell.ShellExecute(&target, &VARIANT::from(args), &VARIANT::from(""), &VARIANT::from(verb), &VARIANT::from(1i32))
        }
    };
    run().is_ok()
}

/// Static imports are covered by `/DEPENDENTLOADFLAG` in build.rs; this does the same for DLLs loaded later, so one
/// dropped next to camel.exe is never picked up by the elevated process.
pub(crate) fn load_dlls_from_system32_only() {
    use windows::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories};
    let _ = unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) };
}

/// Set by the hotkey callback. With an event handler installed the crate's channel stays empty.
pub(crate) static HOTKEY_PRESSED: AtomicBool = AtomicBool::new(false);
pub(crate) static CLIP_HOTKEY_PRESSED: AtomicBool = AtomicBool::new(false);

/// Alt+Space for Spotlight and Alt+Shift+V for the clipboard list. Windows itself uses neither for a paste (Win+V is
/// its own history), and Ctrl+Shift+V and Ctrl+Alt+V are taken by browsers, terminals and Office.
pub(crate) struct Hotkeys {
    mgr: GlobalHotKeyManager,
    spotlight: HotKey,
    clipboard: HotKey,
}

impl Hotkeys {
    /// The press only sets a flag; the window's ticker reads it on its next wake-up, which is at most 100 ms away
    /// (eframe's own idle loop polled every 250 ms, so this is no slower than before).
    pub(crate) fn new() -> Option<Self> {
        let mgr = GlobalHotKeyManager::new().ok()?;
        let spotlight = HotKey::new(Some(HkMods::ALT), Code::Space);
        let clipboard = HotKey::new(Some(HkMods::ALT | HkMods::SHIFT), Code::KeyV);
        let clip_id = clipboard.id();
        GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
            if e.state == HotKeyState::Pressed {
                let flag = if e.id == clip_id { &CLIP_HOTKEY_PRESSED } else { &HOTKEY_PRESSED };
                flag.store(true, Ordering::Relaxed);
            }
        }));
        Some(Self { mgr, spotlight, clipboard })
    }

    pub(crate) fn set_spotlight(&self, on: bool) -> bool {
        self.set(self.spotlight, on)
    }

    pub(crate) fn set_clipboard(&self, on: bool) -> bool {
        self.set(self.clipboard, on)
    }

    /// False when Windows refused, which for switching on means another program has the keys.
    fn set(&self, key: HotKey, on: bool) -> bool {
        if on { self.mgr.register(key) } else { self.mgr.unregister(key) }.is_ok()
    }
}

pub(crate) struct Tray {
    _icon: Option<TrayIcon>,
    pub(crate) settings: Option<MenuId>,
    pub(crate) quit: Option<MenuId>,
    pub(crate) awake: Option<CheckMenuItem>,
    pub(crate) minimal: Option<CheckMenuItem>,
}

pub(crate) fn make_tray(minimal: bool) -> Tray {
    // brand mark, 32 px small cut (transparent: reads on light and dark taskbars)
    let icon = image::load_from_memory(include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/brand/symbol-32.png")))
        .ok()
        .and_then(|i| tray_icon::Icon::from_rgba(i.to_rgba8().into_raw(), 32, 32).ok());
    let menu = Menu::new();
    let awake = CheckMenuItem::new("Keep awake", true, false, None);
    let minimal = CheckMenuItem::new("Minimal notch", true, minimal, None);
    let settings = MenuItem::new("Settings", true, None);
    let quit = MenuItem::new("Quit", true, None);
    if menu.append_items(&[&awake, &minimal, &settings, &quit]).is_err() {
        return Tray { _icon: None, settings: None, quit: None, awake: None, minimal: None };
    }
    let mut b = TrayIconBuilder::new().with_menu(Box::new(menu)).with_tooltip("Camel");
    if let Some(icon) = icon {
        b = b.with_icon(icon);
    }
    Tray { _icon: b.build().ok(), settings: Some(settings.id().clone()), quit: Some(quit.id().clone()), awake: Some(awake), minimal: Some(minimal) }
}

/// Removes everything Windows draws around the window itself: the 1px non-client edge at the top that shows when the
/// window floats away from the screen edge (Spotlight), the Windows 11 border and the rounded corners. They would
/// outline the transparent margins. Must run on the window's own thread.
pub(crate) fn strip_window_frame(handle: isize) {
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::Graphics::Dwm::{DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DwmSetWindowAttribute};
    use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_STYLE, GetWindowLongPtrW, SPI_SETWORKAREA, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SendMessageW, SetWindowLongPtrW,
        SetWindowPos, WINDOW_STYLE, WM_NCCALCSIZE, WM_SETTINGCHANGE, WS_BORDER, WS_CAPTION, WS_DLGFRAME, WS_SYSMENU, WS_THICKFRAME,
    };

    // No non-client area at all: the client area is the whole window.
    unsafe extern "system" fn no_frame(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM, _id: usize, _data: usize) -> LRESULT {
        if msg == WM_NCCALCSIZE && wparam.0 != 0 {
            return LRESULT(0);
        }
        unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
    }

    if handle == 0 {
        return;
    }
    let hwnd = HWND(handle as *mut std::ffi::c_void);
    let corners = DWMWCP_DONOTROUND;
    let no_border = 0xFFFF_FFFEu32; // DWMWA_COLOR_NONE
    unsafe {
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &raw const corners as *const _, 4);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, &raw const no_border as *const _, 4);
        // The caption and border bits are cleared as well as handled in WM_NCCALCSIZE: left on, they make the window
        // a few pixels taller than its client area, which pushed the whole notch down off the screen edge.
        let style = WINDOW_STYLE(GetWindowLongPtrW(hwnd, GWL_STYLE) as u32);
        let bare = WINDOW_STYLE(style.0 & !(WS_CAPTION | WS_BORDER | WS_DLGFRAME | WS_SYSMENU | WS_THICKFRAME).0);
        SetWindowLongPtrW(hwnd, GWL_STYLE, bare.0 as isize);
        let _ = SetWindowSubclass(hwnd, Some(no_frame), 1, 0);
        let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        // GPUI measured how thick the frame was while the window still had one and pads every resize by it, which
        // made the window wider and taller than asked and left the notch off-centre. It re-measures on
        // WM_SETTINGCHANGE, and now that the frame is gone the padding it finds is nothing.
        SendMessageW(hwnd, WM_SETTINGCHANGE, Some(WPARAM(SPI_SETWORKAREA.0 as usize)), Some(LPARAM(0)));
    }
}

/// Release builds run elevated, so Camel can move leftovers out of Program Files and write machine-wide startup flags.
/// A manifest would make `cargo run` fail with "requires elevation", so the exe asks for it itself: it reopens
/// itself through the UAC prompt and exits. Declining the prompt just keeps this unelevated copy running.
/// `--no-elevate` skips the request; `--elevated` marks the copy that was already asked, so it can never loop.
#[cfg(not(debug_assertions))]
pub(crate) fn ensure_admin() {
    use windows::Win32::UI::Shell::{IsUserAnAdmin, ShellExecuteW};
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::{HSTRING, w};
    let args: Vec<String> = std::env::args().skip(1).collect();
    if unsafe { IsUserAnAdmin() }.as_bool() || args.iter().any(|a| a == "--elevated" || a == "--no-elevate") {
        return;
    }
    let Ok(exe) = std::env::current_exe() else { return };
    let params = args.iter().map(|a| format!("\"{a}\"")).chain(["--elevated".to_owned()]).collect::<Vec<_>>().join(" ");
    let r = unsafe { ShellExecuteW(None, w!("runas"), &HSTRING::from(exe.as_os_str()), &HSTRING::from(params), None, SW_SHOWNORMAL) };
    if r.0 as isize > 32 {
        std::process::exit(0);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn system_tools_resolve_to_real_files_under_system32() {
        for name in ["shutdown.exe", "schtasks.exe"] {
            let path = super::system_tool(name);
            assert!(path.is_absolute() && path.exists(), "{path:?}");
            assert!(path.to_string_lossy().to_lowercase().contains("system32"));
        }
    }
}
