//! The Windows key on its own, for Camel's Start menu. No key is ever held back, logged or kept: all that is remembered is
//! one flag, whether the Windows key is down and still alone.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Mutex, PoisonError};
use std::task::{Context, Waker};
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU,
    VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT, LLKHF_UP, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, SetTimer, SetWindowsHookExW,
    UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_QUIT, WM_TIMER,
};

/// Assigned to no key. Pressed between the Windows key's down and up, it makes Windows see a combination and keep its Start menu shut.
const NO_KEY: VIRTUAL_KEY = VIRTUAL_KEY(0xE8);
/// In `dwExtraInfo` of the keys sent here.
const OWN: usize = 0x4361_6D6C;
/// Windows drops a hook that was once too slow, without telling.
const RENEW_MS: u32 = 60_000;

#[derive(Clone, Copy, Debug)]
enum Key {
    /// `repeat`: it was down already. `clean`: no Ctrl, Alt, Shift or other Windows key is held.
    WinDown {
        repeat: bool,
        clean: bool,
    },
    WinUp,
    OtherDown,
    OtherUp,
}

/// Whether the Windows key is still alone after this event, and whether this event opens the menu.
fn step(alone: bool, key: Key) -> (bool, bool) {
    match key {
        Key::WinDown { repeat: true, .. } | Key::OtherUp => (alone, false),
        // set anew, so an up that was never seen (the lock screen took it) cannot linger
        Key::WinDown { repeat: false, clean } => (clean, false),
        Key::WinUp => (false, alone),
        Key::OtherDown => (false, false),
    }
}

thread_local! {
    static ALONE: Cell<bool> = const { Cell::new(false) };
}

static PRESSED: AtomicBool = AtomicBool::new(false);
static WAITING: Mutex<Option<Waker>> = Mutex::new(None);

/// Whether the key was pressed alone since the last call; if not, the task is woken when it is.
pub fn poll(cx: &Context) -> bool {
    *WAITING.lock().unwrap_or_else(PoisonError::into_inner) = Some(cx.waker().clone());
    PRESSED.swap(false, Ordering::AcqRel)
}

fn announce() {
    PRESSED.store(true, Ordering::Release);
    let waker = WAITING.lock().unwrap_or_else(PoisonError::into_inner).take();
    if let Some(w) = waker {
        w.wake();
    }
}

/// False when Windows refused it (a program that runs as administrator is in front and Camel does not).
fn press_no_key() -> bool {
    let key = |flags: KEYBD_EVENT_FLAGS| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: NO_KEY, dwFlags: flags, dwExtraInfo: OWN, ..Default::default() } },
    };
    // SAFETY: a live array and the size of its items.
    unsafe { SendInput(&[key(KEYBD_EVENT_FLAGS(0)), key(KEYEVENTF_KEYUP)], size_of::<INPUT>() as i32) == 2 }
}

fn held(vk: VIRTUAL_KEY) -> bool {
    // SAFETY: no pointers. Inside the hook this is the state before the key being reported.
    unsafe { GetAsyncKeyState(i32::from(vk.0)) < 0 }
}

/// Always hands the key on, so nothing can get stuck, whatever happens here.
unsafe extern "system" fn on_key(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for HC_ACTION Windows passes a live KBDLLHOOKSTRUCT.
        let k = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        if k.dwExtraInfo != OWN {
            let vk = VIRTUAL_KEY(k.vkCode as u16);
            let key = match (vk == VK_LWIN || vk == VK_RWIN, k.flags.contains(LLKHF_UP)) {
                (true, true) => Key::WinUp,
                (true, false) => {
                    let other = if vk == VK_LWIN { VK_RWIN } else { VK_LWIN };
                    Key::WinDown { repeat: held(vk), clean: ![VK_CONTROL, VK_MENU, VK_SHIFT, other].into_iter().any(held) }
                }
                (false, true) => Key::OtherUp,
                (false, false) => Key::OtherDown,
            };
            let (alone, open) = step(ALONE.get(), key);
            // before the key is sent: that calls this function again
            ALONE.set(alone);
            if open && press_no_key() {
                announce();
            }
        }
    }
    // SAFETY: the arguments are passed on as they came.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

struct Hook(HHOOK);

impl Hook {
    fn new() -> Option<Self> {
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        // SAFETY: `on_key` lives as long as the program.
        unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), GetModuleHandleW(None).ok().map(Into::into), 0) }.ok().map(Self)
    }
}

impl Drop for Hook {
    fn drop(&mut self) {
        // SAFETY: made in `new` and removed once.
        let _ = unsafe { UnhookWindowsHookEx(self.0) };
    }
}

/// Windows calls the hook on the thread that made it, which must do nothing else than wait for messages.
fn listen(started: Sender<u32>) {
    use windows::Win32::System::Threading::{GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_HIGHEST};
    let mut msg = MSG::default();
    // SAFETY: `msg` is a live out-value; the rest takes no pointers.
    unsafe {
        // gives the thread its message queue, so the WM_QUIT from `set` cannot come too early
        let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
        if started.send(GetCurrentThreadId()).is_err() {
            return;
        }
        let mut hook = Hook::new();
        SetTimer(None, 0, RENEW_MS, None);
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            if msg.message == WM_TIMER && !ALONE.get() {
                drop(hook.take());
                hook = Hook::new();
            }
        }
    }
}

/// Safe to repeat. Windows removes the hook itself when Camel ends, however it ends.
pub fn set(on: bool) {
    static THREAD: Mutex<Option<u32>> = Mutex::new(None);
    let mut thread = THREAD.lock().unwrap_or_else(PoisonError::into_inner);
    if on == thread.is_some() {
        return;
    }
    if let Some(id) = thread.take() {
        // SAFETY: no pointers; a thread that is gone is an error Windows reports.
        let _ = unsafe { PostThreadMessageW(id, WM_QUIT, WPARAM(0), LPARAM(0)) };
        return;
    }
    let (tx, rx) = channel();
    std::thread::spawn(move || listen(tx));
    *thread = rx.recv().ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOWN: Key = Key::WinDown { repeat: false, clean: true };
    const REPEAT: Key = Key::WinDown { repeat: true, clean: true };

    /// How many times the menu opens, and whether the key still counts as alone at the end.
    fn run(keys: &[Key]) -> (usize, bool) {
        keys.iter().fold((0, false), |(opened, alone), key| {
            let (alone, open) = step(alone, *key);
            (opened + usize::from(open), alone)
        })
    }

    #[test]
    fn the_windows_key_alone_opens_the_menu_once() {
        assert_eq!(run(&[DOWN, Key::WinUp]), (1, false));
        assert_eq!(run(&[DOWN, REPEAT, REPEAT, Key::WinUp]), (1, false), "held down for a while");
        assert_eq!(run(&[DOWN, Key::WinUp, DOWN, Key::WinUp]), (2, false), "open and shut");
        assert_eq!(run(&[Key::WinUp]), (0, false), "the hook started while it was down");
        assert_eq!(run(&[DOWN, Key::WinUp, Key::WinUp]), (1, false));
    }

    #[test]
    fn a_combination_never_opens_it() {
        assert_eq!(run(&[DOWN, Key::OtherDown, Key::OtherUp, Key::WinUp]), (0, false), "Win+E");
        assert_eq!(run(&[DOWN, Key::OtherDown, Key::WinUp, Key::OtherUp]), (0, false), "Win let go first");
        assert_eq!(run(&[DOWN, Key::OtherDown, REPEAT, Key::OtherUp, REPEAT, Key::WinUp]), (0, false), "a repeat does not make it alone again");
        assert_eq!(run(&[DOWN, Key::OtherDown, Key::OtherDown, Key::OtherUp, Key::OtherUp, Key::WinUp]), (0, false), "Win+Shift+S");
        assert_eq!(run(&[Key::OtherDown, Key::WinDown { repeat: false, clean: false }, Key::WinUp, Key::OtherUp]), (0, false), "Ctrl+Win, both Win keys");
    }

    #[test]
    fn a_key_let_go_late_while_typing_fast_is_not_a_combination() {
        assert_eq!(run(&[Key::OtherDown, DOWN, Key::OtherUp, Key::WinUp]), (1, false));
    }

    #[test]
    fn an_up_that_was_never_seen_does_not_change_the_next_press() {
        // Win+L: the lock screen gets the up
        assert_eq!(run(&[DOWN, Key::OtherDown, DOWN, Key::WinUp]), (1, false));
        // the desktop was taken away while the key was still alone
        assert_eq!(run(&[DOWN, Key::OtherDown, Key::OtherUp]), (0, false), "typing afterwards opens nothing");
        assert_eq!(run(&[DOWN, DOWN, Key::WinUp]), (1, false));
    }

    #[test]
    fn no_order_of_keys_leaves_it_alone_after_the_key_is_up_or_another_is_pressed() {
        let all = [DOWN, REPEAT, Key::WinDown { repeat: false, clean: false }, Key::WinUp, Key::OtherDown, Key::OtherUp];
        for n in 0..all.len().pow(5) {
            let keys: Vec<Key> = (0..5).map(|i| all[n / all.len().pow(i) % all.len()]).collect();
            let (_, alone) = run(&keys);
            if matches!(keys[4], Key::WinUp | Key::OtherDown) {
                assert!(!alone, "{keys:?}");
            }
            // opened at the last event: the latest fresh press was clean and nothing was pressed since
            let before = run(&keys[..4]).0;
            if run(&keys).0 > before {
                let press = keys.iter().rposition(|k| matches!(k, Key::WinDown { repeat: false, .. })).unwrap();
                assert!(matches!(keys[press], Key::WinDown { clean: true, .. }), "{keys:?}");
                assert!(!keys[press..4].iter().any(|k| matches!(k, Key::OtherDown | Key::WinUp)), "{keys:?}");
            }
        }
    }
}
