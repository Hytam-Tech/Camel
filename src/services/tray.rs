//! The programs' tray icons. Windows has no way to list them, so while the dock replaces the taskbar Camel stands in for it:
//! a hidden window with the taskbar's class name (`Shell_TrayWnd`), kept in front of Explorer's, is the one programs find
//! when they add, change or remove an icon. Each message is noted here and passed on to Explorer, which keeps its own
//! complete list: when Camel stops, or dies, the window is gone and everything goes to Explorer again.
//!
//! The technique is the one ManagedShell and Zebar use. Any program can send to this window, so what arrives is untrusted.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError, mpsc};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowW, GetCursorPos, GetMessageW, GetWindowRect,
    GetWindowThreadProcessId, HICON, HWND_BROADCAST, HWND_TOPMOST, InSendMessage, IsWindow, MSG, PostMessageW, PostThreadMessageW, RegisterClassW,
    RegisterWindowMessageW, SMTO_ABORTIFHUNG, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SendMessageTimeoutW, SendNotifyMessageW, SetTimer, SetWindowPos,
    UnregisterClassW, WM_CLOSE, WM_COMMAND, WM_CONTEXTMENU, WM_COPYDATA, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP,
    WM_SYSCOMMAND, WM_TIMER, WM_USER, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{GUID, PCWSTR, w};

/// What `Shell_NotifyIcon` puts in front of its data, and in `COPYDATASTRUCT::dwData`.
const SIGNATURE: u32 = 0x3475_3423;
const COPY_NOTIFY_ICON: usize = 1;
/// The data is under 1 KB; anything much larger is not from `Shell_NotifyIcon`.
const MAX_DATA: usize = 4096;
/// Icons kept at most, so a program that adds them without end cannot fill the memory.
const MAX_ICONS: usize = 256;
/// How long Explorer gets to answer a message passed on to it.
const PATIENCE_MS: u32 = 3000;

const NIM_ADD: u32 = 0;
const NIM_MODIFY: u32 = 1;
const NIM_DELETE: u32 = 2;
const NIM_SETVERSION: u32 = 4;
const NIF_MESSAGE: u32 = 0x01;
const NIF_ICON: u32 = 0x02;
const NIF_TIP: u32 = 0x04;
const NIF_STATE: u32 = 0x08;
const NIF_GUID: u32 = 0x20;
const NIS_HIDDEN: u32 = 0x01;
const NIN_SELECT: u32 = WM_USER;

type Image = ([usize; 2], Vec<u8>);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Icon {
    owner: isize,
    pid: u32,
    uid: u32,
    guid: Option<GUID>,
    /// What the owner wants to be sent; None until it has said so, and then it cannot be clicked.
    message: Option<u32>,
    /// The behaviour the owner asked for with NIM_SETVERSION: 0, 3 or 4.
    version: u32,
    hidden: bool,
    pub tip: String,
    /// Size and straight RGBA.
    pub image: Option<Image>,
}

/// One `Shell_NotifyIcon` call. A field is None when its flag was not set, which leaves the icon's own as it is.
#[derive(Debug, Default, PartialEq)]
struct Call {
    kind: u32,
    owner: isize,
    uid: u32,
    guid: Option<GUID>,
    message: Option<u32>,
    icon: Option<isize>,
    tip: Option<String>,
    hidden: Option<bool>,
    version: u32,
}

/// Reads what `Shell_NotifyIcon` sends: the signature, the NIM_ message, and a NOTIFYICONDATAW whose handles are 32 bits
/// wide in every process. None when it is not that. Fields past the end of a shorter, older form are left out.
fn parse(data: &[u8]) -> Option<Call> {
    let dword = |at: usize| Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?));
    if dword(0)? != SIGNATURE {
        return None;
    }
    let flags = dword(20)?;
    let has = |flag: u32| flags & flag != 0;
    // Windows widens a 32-bit handle by its sign
    let handle = |at: usize| Some(dword(at)? as i32 as isize);
    let tip = || {
        let units: Vec<u16> = data.get(32..288)?.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes(*b)).collect();
        Some(parse_tip(&units))
    };
    let guid = || data.get(944..960)?.try_into().ok().map(guid_from).filter(|g| *g != GUID::zeroed());
    let mask = dword(292).unwrap_or(0);
    Some(Call {
        kind: dword(4)?,
        owner: handle(12)?,
        uid: dword(16)?,
        guid: if has(NIF_GUID) { guid() } else { None },
        // programs pick a message of their own; one below WM_USER would make a click send a system message (WM_CLOSE...)
        message: if has(NIF_MESSAGE) { dword(24).filter(|m| (WM_USER..=0xFFFF).contains(m)) } else { None },
        icon: if has(NIF_ICON) { handle(28) } else { None },
        tip: if has(NIF_TIP) { tip() } else { None },
        hidden: if has(NIF_STATE) && mask & NIS_HIDDEN != 0 { dword(288).map(|s| s & NIS_HIDDEN != 0) } else { None },
        version: dword(808).unwrap_or(0),
    })
}

fn guid_from(b: [u8; 16]) -> GUID {
    let [a0, a1, a2, a3, b0, b1, c0, c1, rest @ ..] = b;
    GUID { data1: u32::from_le_bytes([a0, a1, a2, a3]), data2: u16::from_le_bytes([b0, b1]), data3: u16::from_le_bytes([c0, c1]), data4: rest }
}

/// The text up to its end (or all of it, when it has none), with line breaks and other control characters as spaces.
fn parse_tip(units: &[u16]) -> String {
    let end = units.iter().position(|c| *c == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end]).chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().trim().to_owned()
}

/// Every icon, in the order they were added.
#[derive(Default)]
struct Table(Vec<Icon>);

impl Table {
    /// An icon with a GUID is known by it, any other by its window and number.
    fn find(&self, call: &Call) -> Option<usize> {
        self.0.iter().position(|i| match call.guid {
            Some(g) => i.guid == Some(g),
            None => i.owner == call.owner && i.uid == call.uid,
        })
    }

    /// Applies a call that Explorer `accepted` or not. `image_of` reads an icon handle and `program_of` names a window's
    /// process and program; the second gives None for a window that does not exist. Returns whether the icon is new.
    fn apply(&mut self, call: Call, accepted: bool, image_of: impl Fn(isize) -> Option<Image>, program_of: impl Fn(isize) -> Option<(u32, String)>) -> bool {
        let at = self.find(&call);
        if call.kind == NIM_DELETE {
            if let Some(at) = at {
                self.0.remove(at);
            }
            return false;
        }
        let known = match call.kind {
            NIM_ADD => true,
            // Explorer takes a change to an icon not seen here: it was there before Camel, and did not add itself again
            NIM_MODIFY => at.is_some() || accepted,
            NIM_SETVERSION => at.is_some(),
            _ => false,
        };
        if !known {
            return false;
        }
        if at.is_none() {
            let Some((pid, program)) = program_of(call.owner).filter(|_| self.0.len() < MAX_ICONS) else { return false };
            self.0.push(Icon { owner: call.owner, pid, uid: call.uid, guid: call.guid, tip: program, ..Icon::default() });
        }
        let index = at.unwrap_or(self.0.len() - 1);
        let icon = &mut self.0[index];
        if call.kind == NIM_SETVERSION {
            // the number shares its place with a time-out, so only the ones that exist are taken
            icon.version = if matches!(call.version, 3 | 4) { call.version } else { 0 };
            return false;
        }
        // an icon known by its GUID may come back from a new window of its program
        if call.kind == NIM_ADD
            && icon.owner != call.owner
            && let Some((pid, _)) = program_of(call.owner)
        {
            (icon.owner, icon.pid, icon.uid) = (call.owner, pid, call.uid);
        }
        if let Some(m) = call.message {
            icon.message = Some(m);
        }
        if let Some(handle) = call.icon {
            icon.image = image_of(handle);
        }
        // a program without a tooltip keeps its name there
        if let Some(tip) = call.tip.filter(|t| !t.is_empty()) {
            icon.tip = tip;
        }
        if let Some(hidden) = call.hidden {
            icon.hidden = hidden;
        }
        at.is_none()
    }
}

static TABLE: Mutex<Table> = Mutex::new(Table(Vec::new()));
/// Goes up with every change, so the dock only copies the icons when there is something new.
static REVISION: AtomicU64 = AtomicU64::new(1);

/// The shown icons and their revision, unless that is still `seen`.
pub fn icons_after(seen: u64) -> Option<(u64, Vec<Icon>)> {
    let table = TABLE.lock().unwrap_or_else(PoisonError::into_inner);
    let now = REVISION.load(Ordering::Relaxed);
    (now != seen).then(|| (now, table.0.iter().filter(|i| !i.hidden).cloned().collect()))
}

fn change(act: impl FnOnce(&mut Table) -> bool) -> bool {
    let mut table = TABLE.lock().unwrap_or_else(PoisonError::into_inner);
    let result = act(&mut table);
    REVISION.fetch_add(1, Ordering::Relaxed);
    result
}

fn handle(h: isize) -> HWND {
    HWND(h as *mut c_void)
}

fn pid_of(h: HWND) -> u32 {
    let mut pid = 0;
    // SAFETY: any value may be passed as the window; `pid` is a live out-pointer.
    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    pid
}

fn program_of(owner: isize) -> Option<(u32, String)> {
    let pid = pid_of(handle(owner));
    (pid != 0).then(|| (pid, crate::taskbar::program_name(pid)))
}

/// How the stand-in is set up. The tests use another class name and a window of their own in place of Explorer's.
#[derive(Clone, Copy)]
struct Setup {
    class: PCWSTR,
    /// The window everything is passed on to.
    explorer: fn() -> Option<HWND>,
    /// Ask every program to add its icons again.
    announce: bool,
}

// SAFETY: the class name points at a static string.
unsafe impl Send for Setup {}

thread_local! {
    /// The setup of the stand-in window running on this thread, and the id of the TaskbarCreated message.
    static SETUP: std::cell::Cell<Option<(Setup, u32)>> = const { std::cell::Cell::new(None) };
}

/// The stand-in window, running on its own thread for as long as this exists.
pub struct Host {
    thread: u32,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Host {
    /// Takes Explorer's place and asks the programs for their icons. None when the window could not be made.
    pub fn start() -> Option<Self> {
        Self::start_with(Setup { class: w!("Shell_TrayWnd"), explorer: crate::taskbar::explorer_tray, announce: true })
    }

    fn start_with(setup: Setup) -> Option<Self> {
        let (tx, rx) = mpsc::channel();
        let worker = std::thread::spawn(move || run(setup, &tx));
        // the thread answers once its window, and so its message queue, exists; it hangs up when there is none
        let thread = rx.recv().ok()?;
        Some(Self { thread, worker: Some(worker) })
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        // SAFETY: only integers are sent; a thread that has already ended makes the call fail.
        let _ = unsafe { PostThreadMessageW(self.thread, WM_QUIT, WPARAM(0), LPARAM(0)) };
        // never waits on this thread, only on Explorer, and that for `PATIENCE_MS` at most
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        change(|t| {
            t.0.clear();
            false
        });
    }
}

fn run(setup: Setup, ready: &mpsc::Sender<u32>) {
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::{ChangeWindowMessageFilterEx, MSGFLT_ALLOW};
    // SAFETY: the class and window live on this thread and are taken down below; every pointer is to a static string or a
    // live local, and `on_message` has the signature Windows calls.
    unsafe {
        let created = RegisterWindowMessageW(w!("TaskbarCreated"));
        SETUP.set(Some((setup, created)));
        let Ok(module) = GetModuleHandleW(None) else { return };
        let class = WNDCLASSW { lpfnWndProc: Some(on_message), hInstance: module.into(), lpszClassName: setup.class, ..Default::default() };
        if RegisterClassW(&class) == 0 {
            return;
        }
        // never shown, but programs that ask where the taskbar is get Explorer's place
        let mut r = RECT::default();
        if let Some(real) = (setup.explorer)() {
            let _ = GetWindowRect(real, &mut r);
        }
        let style = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        let window =
            CreateWindowExW(style, setup.class, None, WS_POPUP, r.left, r.top, r.right - r.left, r.bottom - r.top, None, None, Some(module.into()), None);
        if let Ok(window) = window {
            // Windows keeps messages of ordinary programs from an elevated one. These are the ones programs send to the
            // taskbar; they are only passed on to Explorer, which is not elevated.
            for msg in [WM_COPYDATA, WM_COMMAND, WM_SYSCOMMAND] {
                let _ = ChangeWindowMessageFilterEx(window, msg, MSGFLT_ALLOW, None);
            }
            SetTimer(Some(window), 1, 100, None);
            stay_first(window, setup.class);
            let _ = ready.send(GetCurrentThreadId());
            if setup.announce && created != 0 {
                // what Explorer says after a restart: programs answer by adding their icons again
                let _ = SendNotifyMessageW(HWND_BROADCAST, created, WPARAM(0), LPARAM(0));
            }
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                DispatchMessageW(&msg);
            }
            let _ = DestroyWindow(window);
        }
        let _ = UnregisterClassW(setup.class, Some(module.into()));
    }
}

/// Programs find the first window of the class from the top, so this one has to be above Explorer's.
fn stay_first(window: HWND, class: PCWSTR) {
    // SAFETY: `class` is a static string and `window` this thread's own.
    unsafe {
        if FindWindowW(class, None).is_ok_and(|first| first != window) {
            let _ = SetWindowPos(window, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }
}

/// Notes the icon messages, and passes everything meant for the taskbar on to Explorer with its answer.
unsafe extern "system" fn on_message(window: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: the default handler of this thread's own window, with the arguments it was called with.
    let default = || unsafe { DefWindowProcW(window, msg, wparam, lparam) };
    let Some((setup, created)) = SETUP.get() else { return default() };
    match msg {
        WM_TIMER => {
            stay_first(window, setup.class);
            // a program that was killed never removes its icon
            let dead = |i: &Icon| pid_of(handle(i.owner)) != i.pid;
            if TABLE.lock().unwrap_or_else(PoisonError::into_inner).0.iter().any(dead) {
                change(|t| {
                    t.0.retain(|i| !dead(i));
                    false
                });
            }
            LRESULT(0)
        }
        WM_COPYDATA => {
            // SAFETY: Windows only delivers WM_COPYDATA through a synchronous send, and hands over a copy of the sender's
            // struct and of `cbData` bytes at `lpData` that lives until this returns.
            let call = unsafe {
                (lparam.0 as *const COPYDATASTRUCT)
                    .as_ref()
                    .filter(|d| d.dwData == COPY_NOTIFY_ICON && !d.lpData.is_null() && d.cbData as usize <= MAX_DATA)
                    .and_then(|d| parse(std::slice::from_raw_parts(d.lpData.cast(), d.cbData as usize)))
            };
            // Explorer first, with no lock held: other programs' messages come in while this waits
            let answer = forward(&setup, msg, wparam, lparam);
            let Some(call) = call else { return answer };
            let adding = call.kind == NIM_ADD;
            // icon handles work across the processes of one desktop, but only while the owner waits for this answer
            let new = change(|t| t.apply(call, answer.0 != 0, |icon| crate::shell_icon::shared_icon_rgba(HICON(icon as *mut c_void)), program_of));
            // Explorer already has the icons that are added again, and says no; to the program it did work
            if adding && new { LRESULT(1) } else { answer }
        }
        // the broadcast reaches Explorer's window by itself
        m if m == created => default(),
        // WM_CLOSE too: it is for the taskbar, and must not close this window
        WM_COMMAND | WM_SYSCOMMAND | WM_CLOSE => forward(&setup, msg, wparam, lparam),
        m if m >= WM_USER => forward(&setup, msg, wparam, lparam),
        _ => default(),
    }
}

/// Sends a message on to Explorer the way it came: posted, or sent with an answer for the program that waits for it.
fn forward(setup: &Setup, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let Some(explorer) = (setup.explorer)() else { return LRESULT(0) };
    let mut answer = 0usize;
    // SAFETY: the arguments are the ones received; a WM_COPYDATA pointer is alive until `on_message` returns, and Windows
    // copies its data into Explorer. `answer` is a live out-pointer.
    unsafe {
        if InSendMessage().as_bool() {
            SendMessageTimeoutW(explorer, msg, wparam, lparam, SMTO_ABORTIFHUNG, PATIENCE_MS, Some(&mut answer));
        } else {
            let _ = PostMessageW(Some(explorer), msg, wparam, lparam);
        }
    }
    LRESULT(answer as isize)
}

#[derive(Clone, Copy, Debug)]
pub enum Press {
    Left,
    Double,
    Right,
}

/// What Explorer sends for a click, as (wparam, lparam). Up to version 3 that is the icon's number and the mouse event;
/// version 4 packs the pointer into the first and the number into the second. From version 3 on a click is followed by
/// what it means: NIN_SELECT or WM_CONTEXTMENU.
fn click_messages(version: u32, uid: u32, (x, y): (i32, i32), press: Press) -> Vec<(usize, isize)> {
    let (mouse, meaning) = match press {
        Press::Left => ([WM_LBUTTONDOWN, WM_LBUTTONUP], NIN_SELECT),
        Press::Double => ([WM_LBUTTONDBLCLK, WM_LBUTTONUP], NIN_SELECT),
        Press::Right => ([WM_RBUTTONDOWN, WM_RBUTTONUP], WM_CONTEXTMENU),
    };
    let pack = |low: u32, high: u32| (low & 0xFFFF) | (high & 0xFFFF) << 16;
    mouse
        .into_iter()
        .chain((version >= 3).then_some(meaning))
        .map(|event| if version >= 4 { (pack(x as u32, y as u32) as usize, pack(event, uid) as i32 as isize) } else { (uid as usize, event as isize) })
        .collect()
}

impl Icon {
    /// The icon's window, while it still belongs to the program that added it.
    pub fn window(&self) -> Option<isize> {
        (pid_of(handle(self.owner)) == self.pid).then_some(self.owner)
    }
}

/// Tells an icon's program that it was clicked.
pub fn click(icon: &Icon, press: Press) {
    let owner = handle(icon.owner);
    let Some(message) = icon.message else { return };
    // the window may have closed, and its handle been given to another program, since the icon was drawn
    // SAFETY: any value may be passed to IsWindow.
    if !unsafe { IsWindow(Some(owner)) }.as_bool() || pid_of(owner) != icon.pid {
        return;
    }
    let mut at = POINT::default();
    // SAFETY: `at` is a live out-pointer; the rest only sends integers, with a message from the range programs define for
    // themselves (`parse`). Posted, not sent: Camel's own icon opens its menu from here, which must not happen inside a
    // click handler of the dock. It fails, harmlessly, when the owner runs as administrator and Camel does not.
    unsafe {
        let _ = GetCursorPos(&mut at);
        // so its menu can come to the front, and close again on a click elsewhere
        let _ = AllowSetForegroundWindow(icon.pid);
        for (wparam, lparam) in click_messages(icon.version, icon.uid, (at.x, at.y), press) {
            let _ = PostMessageW(Some(owner), message, WPARAM(wparam), LPARAM(lparam));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What shell32 sends, field by field at the places it puts them.
    struct Wire(Vec<u8>);

    impl Wire {
        fn new(kind: u32, owner: isize, uid: u32, flags: u32) -> Self {
            let mut w = Self(vec![0; 968]);
            w.put(0, SIGNATURE).put(4, kind).put(8, 956).put(12, owner as u32).put(16, uid).put(20, flags);
            w
        }

        fn put(&mut self, at: usize, v: u32) -> &mut Self {
            self.0[at..at + 4].copy_from_slice(&v.to_le_bytes());
            self
        }

        fn tip(&mut self, tip: &str) -> &mut Self {
            for (i, c) in tip.encode_utf16().enumerate() {
                self.0[32 + i * 2..34 + i * 2].copy_from_slice(&c.to_le_bytes());
            }
            self
        }

        fn guid(&mut self, n: u8) -> &mut Self {
            self.0[944..960].fill(n);
            self
        }
    }

    fn apply(t: &mut Table, w: &Wire) -> bool {
        // Explorer refuses all; window 0 does not exist; the picture is as wide as the handle's value
        t.apply(parse(&w.0).unwrap(), false, |i| Some(([i as usize, 1], Vec::new())), |o| (o != 0).then(|| (o as u32 * 10, "prog".to_owned())))
    }

    #[test]
    fn a_call_is_read_and_anything_else_is_refused() {
        let mut w = Wire::new(NIM_ADD, 0x1234, 7, NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_STATE | NIF_GUID);
        w.put(24, WM_USER + 1).put(28, 0x55).tip("Sync\r\nok").put(288, NIS_HIDDEN).put(292, NIS_HIDDEN).guid(9);
        let call = parse(&w.0).unwrap();
        assert_eq!((call.kind, call.owner, call.uid, call.message, call.icon), (NIM_ADD, 0x1234, 7, Some(WM_USER + 1), Some(0x55)));
        assert_eq!((call.tip.as_deref(), call.hidden, call.guid), (Some("Sync  ok"), Some(true), Some(guid_from([9; 16]))));

        for cut in 0..w.0.len() {
            let _ = parse(&w.0[..cut]); // never reads past what arrived
        }
        assert_eq!(parse(&w.0[..27]).map(|c| c.message), Some(None), "a field that was cut off is left out");
        w.put(0, 1);
        assert_eq!(parse(&w.0), None, "wrong signature");

        let bare = parse(&Wire::new(NIM_MODIFY, 1, 0, 0).0).unwrap();
        assert_eq!((bare.message, bare.icon, bare.tip, bare.hidden, bare.guid), (None, None, None, None, None), "no flag, no field");
        for bad in [0, 0x10, WM_USER - 1, 0x1_0000] {
            assert_eq!(parse(&Wire::new(NIM_ADD, 1, 0, NIF_MESSAGE).put(24, bad).0).unwrap().message, None, "a click never sends {bad:#x}");
        }
        assert_eq!(parse_tip(&[0x41; 128]).len(), 128, "a tooltip without an end stops where the field does");
    }

    #[test]
    fn icons_are_added_changed_hidden_and_removed() {
        let mut t = Table::default();
        assert!(apply(&mut t, Wire::new(NIM_ADD, 5, 1, NIF_MESSAGE | NIF_ICON | NIF_TIP).put(24, WM_USER + 1).put(28, 16).tip("One")));
        assert!(!apply(&mut t, Wire::new(NIM_ADD, 5, 1, NIF_TIP).tip("Again")), "the same icon is not new");
        assert!(apply(&mut t, &Wire::new(NIM_ADD, 5, 2, 0)));
        assert_eq!((t.0.len(), t.0[1].tip.as_str()), (2, "prog"), "without a tooltip it has its program's name");

        apply(&mut t, Wire::new(NIM_MODIFY, 5, 1, NIF_ICON).put(28, 32));
        apply(&mut t, Wire::new(NIM_SETVERSION, 5, 1, 0).put(808, 4));
        let one = &t.0[0];
        assert_eq!((one.tip.as_str(), one.message, one.version), ("Again", Some(WM_USER + 1), 4), "only what was sent changes");
        assert_eq!(one.image.as_ref().map(|i| i.0[0]), Some(32));
        apply(&mut t, Wire::new(NIM_SETVERSION, 5, 1, 0).put(808, 10_000));
        assert_eq!(t.0[0].version, 0, "a time-out is not a version");

        apply(&mut t, Wire::new(NIM_MODIFY, 5, 1, NIF_STATE).put(288, 1).put(292, 1));
        assert!(t.0[0].hidden);
        apply(&mut t, Wire::new(NIM_MODIFY, 5, 1, NIF_STATE).put(288, 0).put(292, 2));
        assert!(t.0[0].hidden, "the mask says the hidden bit is not meant");

        apply(&mut t, &Wire::new(NIM_DELETE, 5, 1, 0));
        assert_eq!(t.0.iter().map(|i| i.uid).collect::<Vec<_>>(), [2]);
        assert!(!apply(&mut t, &Wire::new(NIM_ADD, 0, 1, 0)) && t.0.len() == 1, "no window, no icon");
        assert!(!apply(&mut t, &Wire::new(NIM_SETVERSION, 5, 99, 0)) && !apply(&mut t, &Wire::new(77, 5, 98, 0)) && t.0.len() == 1);
        assert!(!apply(&mut t, &Wire::new(NIM_MODIFY, 5, 97, 0)) && t.0.len() == 1, "a change to an icon nobody has");
        let late = parse(&Wire::new(NIM_MODIFY, 5, 97, 0).0).unwrap();
        assert!(t.apply(late, true, |_| None, |_| Some((50, String::new()))) && t.0.len() == 2, "one that only Explorer had");
        for uid in 0..MAX_ICONS as u32 + 50 {
            apply(&mut t, &Wire::new(NIM_ADD, 6, uid, 0));
        }
        assert_eq!(t.0.len(), MAX_ICONS);
    }

    #[test]
    fn an_icon_with_a_guid_keeps_it_over_a_new_window() {
        let mut t = Table::default();
        apply(&mut t, Wire::new(NIM_ADD, 5, 1, NIF_GUID).guid(3));
        assert!(!apply(&mut t, Wire::new(NIM_ADD, 8, 2, NIF_GUID).guid(3)));
        assert_eq!((t.0.len(), t.0[0].owner, t.0[0].pid, t.0[0].uid), (1, 8, 80, 2));
        apply(&mut t, Wire::new(NIM_DELETE, 0, 0, NIF_GUID).guid(3));
        assert!(t.0.is_empty());
    }

    #[test]
    fn a_click_has_the_form_the_program_asked_for() {
        let old = click_messages(0, 7, (100, 200), Press::Right);
        assert_eq!(old, [(7, WM_RBUTTONDOWN as isize), (7, WM_RBUTTONUP as isize)]);
        let three = click_messages(3, 7, (100, 200), Press::Left);
        assert_eq!(three.last(), Some(&(7, NIN_SELECT as isize)));
        let four = click_messages(4, 7, (100, 200), Press::Right);
        assert_eq!(four.last(), Some(&(200 << 16 | 100, (7 << 16 | WM_CONTEXTMENU) as isize)));
        // a screen left of the main one has negative coordinates, 16 bits each
        assert_eq!(click_messages(4, 1, (-5, 10), Press::Double)[0], (10 << 16 | 0xFFFB, (1 << 16 | WM_LBUTTONDBLCLK) as isize));
    }

    static EXPLORER: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
    static GOT: Mutex<Vec<(u32, usize)>> = Mutex::new(Vec::new());

    fn stub() -> Option<HWND> {
        Some(handle(EXPLORER.load(Ordering::Relaxed))).filter(|h| !h.is_invalid())
    }

    unsafe extern "system" fn stub_message(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        if msg == WM_COPYDATA {
            // SAFETY: as in `on_message`.
            let size = unsafe { (*(l.0 as *const COPYDATASTRUCT)).cbData } as usize;
            GOT.lock().unwrap().push((msg, size));
            return LRESULT(0); // as Explorer answers an icon it already has
        }
        if msg == WM_COMMAND || msg == WM_USER + 372 {
            GOT.lock().unwrap().push((msg, w.0));
            return LRESULT(42);
        }
        // SAFETY: the arguments this was called with.
        unsafe { DefWindowProcW(h, msg, w, l) }
    }

    /// The real window and protocol, under another class name and with a stand-in for Explorer: nothing on the desktop
    /// notices.
    #[test]
    fn the_window_notes_icons_and_passes_everything_on() {
        // SAFETY: windows, class and strings are made here and outlive their use; payloads outlive the synchronous sends.
        unsafe {
            let (tx, rx) = mpsc::channel();
            let explorer = std::thread::spawn(move || {
                let class = WNDCLASSW { lpfnWndProc: Some(stub_message), lpszClassName: w!("CamelTestExplorer"), ..Default::default() };
                RegisterClassW(&class);
                let h = CreateWindowExW(Default::default(), w!("CamelTestExplorer"), None, WS_POPUP, 0, 0, 0, 0, None, None, None, None).unwrap();
                EXPLORER.store(h.0 as isize, Ordering::Relaxed);
                tx.send(windows::Win32::System::Threading::GetCurrentThreadId()).unwrap();
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                    DispatchMessageW(&msg);
                }
                h.0 as isize
            });
            let explorer_thread = rx.recv().unwrap();
            let setup = Setup { class: w!("CamelTestTray"), explorer: stub, announce: false };
            let host = Host::start_with(setup).expect("the window is made");
            let tray = FindWindowW(w!("CamelTestTray"), None).unwrap();
            let send = |data: &[u8], kind: usize| {
                let copy = COPYDATASTRUCT { dwData: kind, cbData: data.len() as u32, lpData: data.as_ptr() as *mut c_void };
                let mut answer = 0;
                let sent = SendMessageTimeoutW(tray, WM_COPYDATA, WPARAM(0), LPARAM(&raw const copy as isize), SMTO_ABORTIFHUNG, 5000, Some(&mut answer));
                assert_ne!(sent.0, 0, "answered");
                answer
            };
            let owner = EXPLORER.load(Ordering::Relaxed);
            let add = Wire::new(NIM_ADD, owner, 3, NIF_MESSAGE | NIF_TIP).put(24, WM_USER + 9).tip("Test icon").0.clone();
            assert_eq!(send(&add, 1), 1, "an icon new to Camel is a success, though Explorer has it");
            assert_eq!(send(&add, 1), 0, "after that Explorer's answer stands");
            assert_eq!(send(&add[..8], 1), 0, "too short");
            assert_eq!(send(&[0; 40], 0), 0, "an appbar message");
            assert_eq!(send(&vec![0xFF; 100_000], 1), 0, "far too long");
            let (revision, icons) = icons_after(0).unwrap();
            assert_eq!(icons.iter().map(|i| (i.tip.as_str(), i.pid)).collect::<Vec<_>>(), [("Test icon", std::process::id())]);
            assert!(icons_after(revision).is_none(), "nothing new");

            let mut answer = 0;
            SendMessageTimeoutW(tray, WM_COMMAND, WPARAM(419), LPARAM(0), SMTO_ABORTIFHUNG, 5000, Some(&mut answer));
            assert_eq!(answer, 42, "a sent message brings Explorer's answer back");
            PostMessageW(Some(tray), WM_USER + 372, WPARAM(5), LPARAM(0)).unwrap();
            PostMessageW(Some(tray), WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(300));
            let sizes = [(WM_COPYDATA, 968), (WM_COPYDATA, 968), (WM_COPYDATA, 8), (WM_COPYDATA, 40), (WM_COPYDATA, 100_000)];
            assert_eq!(*GOT.lock().unwrap(), [&sizes[..], &[(WM_COMMAND, 419), (WM_USER + 372, 5)]].concat());
            assert!(IsWindow(Some(tray)).as_bool(), "a WM_CLOSE for the taskbar is not for this window");

            // the owner's window went with that WM_CLOSE: its icon goes at the next look
            assert!(!IsWindow(Some(handle(owner))).as_bool());
            assert!(icons_after(0).unwrap().1.is_empty(), "an icon does not outlive its window");
            drop(host);
            assert!(!IsWindow(Some(tray)).as_bool() && FindWindowW(w!("CamelTestTray"), None).is_err(), "gone with the host");
            drop(Host::start_with(setup).expect("it can be started again"));
            let _ = PostThreadMessageW(explorer_thread, WM_QUIT, WPARAM(0), LPARAM(0));
            explorer.join().unwrap();
        }
    }

    /// Stands in for the real taskbar for three seconds. Every program is asked to add its icon again, as after a restart
    /// of Explorer. Run by hand, with Camel closed:
    /// `cargo test --bin camel reads_this_pcs_tray -- --ignored --nocapture`
    #[test]
    #[ignore = "takes the taskbar's place for a moment"]
    fn reads_this_pcs_tray() {
        let real = crate::taskbar::explorer_tray().expect("Explorer runs");
        // SAFETY: a static class name.
        let first = || unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }.unwrap();
        assert_eq!(first(), real, "nothing else stands in for the taskbar");
        let before = crate::taskbar::state();
        let host = Host::start().expect("the window is made");
        std::thread::sleep(std::time::Duration::from_secs(3));
        assert_ne!(first(), real, "programs find Camel's window");
        assert_eq!(crate::taskbar::explorer_tray(), Some(real), "Camel still finds Explorer's");
        assert_eq!(crate::taskbar::state(), before, "appbar calls go through to Explorer and back");
        let all = std::mem::take(&mut change_for_test().0);
        drop(host);
        assert_eq!(first(), real, "Explorer is first again");
        println!(
            "{} icons, {} hidden, {} without a picture, {} not clickable",
            all.len(),
            all.iter().filter(|i| i.hidden).count(),
            all.iter().filter(|i| i.image.is_none()).count(),
            all.iter().filter(|i| i.message.is_none()).count()
        );
        for i in &all {
            println!("  v{} {:?} {}", i.version, i.image.as_ref().map(|p| p.0), crate::taskbar::program_name(i.pid));
        }
    }

    fn change_for_test() -> std::sync::MutexGuard<'static, Table> {
        TABLE.lock().unwrap()
    }
}
