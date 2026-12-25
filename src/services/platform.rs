//! Process-level Windows glue: elevation, hotkeys, tray menu, window frame.

use global_hotkey::hotkey::{Code, HotKey, Modifiers as HkMods};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use tray_icon::menu::{CheckMenuItem, Menu, MenuId, MenuItem};
use tray_icon::{TrayIcon, TrayIconBuilder};

/// By absolute path: a bare name is looked up in Camel's own folder first, where anyone may have put a file.
pub(crate) fn system_tool(name: &str) -> PathBuf {
    let root = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
    root.join("System32").join(name)
}

/// As the signed-in user, through Explorer. Fails without it: a direct start would hand over administrator rights.
pub(crate) fn open_unelevated(target: &std::ffi::OsStr, args: &str) -> bool {
    shell_execute_unelevated(target, args, "open")
}

/// With "runas", Windows shows its own UAC prompt; Camel's rights are never inherited.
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
            // already initialised on the UI thread is fine
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER)?;
            let mut hwnd = 0;
            let desktop = windows.FindWindowSW(&VARIANT::from(CSIDL_DESKTOP as i32), &VARIANT::default(), SWC_DESKTOP, &mut hwnd, SWFO_NEEDDISPATCH)?;
            let browser: IShellBrowser = desktop.cast::<IServiceProvider>()?.QueryService(&SID_STopLevelBrowser)?;
            // the view only hands out IDispatch for its background
            let background: IDispatch = browser.QueryActiveShellView()?.GetItemObject(SVGIO_BACKGROUND)?;
            let view: IShellFolderViewDual = background.cast()?;
            let shell: IShellDispatch2 = view.Application()?.cast()?;
            // Explorer needs leave to bring the new window to the front
            let _ = AllowSetForegroundWindow(ASFW_ANY);
            shell.ShellExecute(&target, &VARIANT::from(args), &VARIANT::from(""), &VARIANT::from(verb), &VARIANT::from(1i32))
        }
    };
    run().is_ok()
}

/// For DLLs loaded later; static imports are covered by `/DEPENDENTLOADFLAG` in build.rs.
pub(crate) fn load_dlls_from_system32_only() {
    use windows::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories};
    let _ = unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) };
}

/// Set by the hotkey callback: with one installed the crate's channel stays empty.
pub(crate) static HOTKEY_PRESSED: AtomicBool = AtomicBool::new(false);
pub(crate) static CLIP_HOTKEY_PRESSED: AtomicBool = AtomicBool::new(false);

/// Alt+Space and Alt+Shift+V: Ctrl+Shift+V and Ctrl+Alt+V are taken by browsers, terminals and Office.
pub(crate) struct Hotkeys {
    mgr: GlobalHotKeyManager,
    spotlight: HotKey,
    clipboard: HotKey,
}

impl Hotkeys {
    /// The press only sets a flag, which the window's ticker reads within 100 ms.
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

    /// False when another program has the keys.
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

/// The frame, border and round corners would outline the transparent margins. Must run on the window's own thread.
pub(crate) fn strip_window_frame(handle: isize) {
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::Graphics::Dwm::{DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DwmSetWindowAttribute};
    use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_STYLE, GetWindowLongPtrW, SPI_SETWORKAREA, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SendMessageW, SetWindowLongPtrW,
        SetWindowPos, WINDOW_STYLE, WM_NCCALCSIZE, WM_SETTINGCHANGE, WS_BORDER, WS_CAPTION, WS_DLGFRAME, WS_SYSMENU, WS_THICKFRAME,
    };

    // no non-client area: the client area is the whole window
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
        // left on, these bits make the window taller than its client area and push the notch off the screen edge
        let style = WINDOW_STYLE(GetWindowLongPtrW(hwnd, GWL_STYLE) as u32);
        let bare = WINDOW_STYLE(style.0 & !(WS_CAPTION | WS_BORDER | WS_DLGFRAME | WS_SYSMENU | WS_THICKFRAME).0);
        SetWindowLongPtrW(hwnd, GWL_STYLE, bare.0 as isize);
        let _ = SetWindowSubclass(hwnd, Some(no_frame), 1, 0);
        let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        // makes GPUI measure the frame again: it pads every resize by the one it saw at the start
        SendMessageW(hwnd, WM_SETTINGCHANGE, Some(WPARAM(SPI_SETWORKAREA.0 as usize)), Some(LPARAM(0)));
    }
}

/// False when another Camel already holds `name`. Waits a little: after an update the old copy is still
/// closing. The mutex is held until the process ends.
pub(crate) fn only_instance(name: &str) -> bool {
    use windows::Win32::Foundation::{WAIT_ABANDONED, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};
    // SAFETY: a live string; the handle is never closed.
    match unsafe { CreateMutexW(None, false, &windows::core::HSTRING::from(name)) } {
        // SAFETY: the handle was just made.
        Ok(mutex) => matches!(unsafe { WaitForSingleObject(mutex, 5000) }, WAIT_OBJECT_0 | WAIT_ABANDONED),
        // a copy that runs as administrator does not let an ordinary one open it
        Err(_) => false,
    }
}

/// Not a manifest, which would make `cargo run` fail. `--elevated` marks the copy that was asked, so it cannot loop.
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
    fn a_second_copy_is_refused_while_the_first_holds_the_name() {
        let name = format!(r"Local\camel-test-{}", std::process::id());
        assert!(super::only_instance(&name));
        // another thread stands in for another process: the same thread may take its own mutex again
        assert!(!std::thread::spawn(move || super::only_instance(&name)).join().unwrap());
    }

    #[test]
    fn system_tools_resolve_to_real_files_under_system32() {
        for name in ["shutdown.exe", "schtasks.exe"] {
            let path = super::system_tool(name);
            assert!(path.is_absolute() && path.exists(), "{path:?}");
            assert!(path.to_string_lossy().to_lowercase().contains("system32"));
        }
    }
}
