//! Pasting into the app that was in front before Camel: gives that window the keyboard back, then presses Ctrl+V.
//! Nothing is pressed unless that exact window really is in front again; the item stays on the clipboard either way.

use crate::taskbar;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HWND;

/// A window of another program, with its process: Windows reuses window handles.
#[derive(Clone, Copy, PartialEq)]
pub struct Target {
    hwnd: isize,
    pid: u32,
}

fn pid_of(hwnd: isize) -> u32 {
    let mut pid = 0;
    // SAFETY: Windows checks the handle; a stale one leaves the pid 0.
    unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(HWND(hwnd as *mut std::ffi::c_void), Some(&mut pid)) };
    pid
}

impl Target {
    /// The window in front, unless it is one of Camel's.
    pub fn in_front() -> Option<Self> {
        taskbar::foreground().map(|hwnd| Self { hwnd, pid: pid_of(hwnd) })
    }

    fn alive(self) -> bool {
        self.pid != 0 && pid_of(self.hwnd) == self.pid
    }

    /// Gives it the keyboard. False when the window is gone.
    pub fn bring_front(self) -> bool {
        let alive = self.alive();
        if alive {
            taskbar::bring_front(self.hwnd);
        }
        alive
    }
}

#[derive(Debug, PartialEq)]
pub enum Outcome {
    Pasted,
    /// The program runs as administrator and Camel does not: Windows drops the keys without an error.
    Blocked,
    /// The window is gone, or another one is in front.
    Lost,
}

pub struct Paste {
    target: Target,
    /// Its window was asked to come to the front.
    asked: bool,
    until: Instant,
}

#[derive(Debug, PartialEq)]
enum Step {
    Wait,
    BringFront,
    Press,
    GiveUp,
}

/// Focus only moves once the keys that picked the item are up. A held Enter would repeat into the other app, and a held
/// Ctrl or Shift would change the shortcut; waiting means no key ever has to be released on the user's behalf.
fn step(keys_down: bool, asked: bool, in_front: bool, late: bool) -> Step {
    match (keys_down, asked, in_front) {
        (false, false, _) => Step::BringFront,
        (false, true, true) => Step::Press,
        _ if late => Step::GiveUp,
        _ => Step::Wait,
    }
}

impl Paste {
    pub fn new(target: Target) -> Self {
        Self { target, asked: false, until: Instant::now() + Duration::from_secs(2) }
    }

    /// Called every frame until it returns how it ended.
    pub fn poll(&mut self) -> Option<Outcome> {
        let in_front = Target::in_front() == Some(self.target);
        match step(keys_down(), self.asked, in_front, Instant::now() > self.until) {
            Step::Wait => None,
            Step::GiveUp => Some(Outcome::Lost),
            Step::BringFront => {
                if !self.target.bring_front() {
                    return Some(Outcome::Lost);
                }
                (self.asked, self.until) = (true, Instant::now() + Duration::from_millis(700));
                None
            }
            Step::Press if blocked(self.target.pid) => Some(Outcome::Blocked),
            Step::Press => Some(if press_ctrl_v() { Outcome::Pasted } else { Outcome::Blocked }),
        }
    }
}

/// Whether a modifier, Enter or a digit is held.
fn keys_down() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_NUMPAD1, VK_NUMPAD9, VK_RETURN, VK_RWIN, VK_SHIFT};
    [VK_CONTROL, VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN, VK_RETURN]
        .into_iter()
        .map(|k| k.0)
        .chain(u16::from(b'1')..=u16::from(b'9'))
        .chain(VK_NUMPAD1.0..=VK_NUMPAD9.0)
        // SAFETY: takes a key code and only reads; the top bit (a negative value) means the key is down.
        .any(|k| unsafe { GetAsyncKeyState(i32::from(k)) } < 0)
}

fn blocked(pid: u32) -> bool {
    // SAFETY: no arguments.
    let admin = unsafe { windows::Win32::UI::Shell::IsUserAnAdmin() }.as_bool();
    // a token Camel may not even read belongs to a more privileged program
    !admin && elevated(pid).unwrap_or(true)
}

/// Whether a process runs with administrator rights; None when Windows does not let Camel look.
fn elevated(pid: u32) -> Option<bool> {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
    use windows::Win32::System::Threading::{OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION};
    // SAFETY: both handles are closed once, and the buffer is a TOKEN_ELEVATION with its own size.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut token = HANDLE::default();
        let opened = OpenProcessToken(process, TOKEN_QUERY, &mut token);
        let _ = CloseHandle(process);
        opened.ok()?;
        let mut info = TOKEN_ELEVATION::default();
        let mut len = 0;
        let read = GetTokenInformation(token, TokenElevation, Some((&raw mut info).cast()), size_of::<TOKEN_ELEVATION>() as u32, &mut len);
        let _ = CloseHandle(token);
        read.ok()?;
        Some(info.TokenIsElevated != 0)
    }
}

fn press_ctrl_v() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_V,
    };
    let key = |vk: VIRTUAL_KEY, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) }, ..Default::default() } },
    };
    let keys = [key(VK_CONTROL, false), key(VK_V, false), key(VK_V, true), key(VK_CONTROL, true)];
    // SAFETY: a slice of INPUT with the size of one.
    unsafe { SendInput(&keys, size_of::<INPUT>() as i32) == keys.len() as u32 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_pressed_before_the_window_is_back_and_the_keys_are_up() {
        // Ctrl+1 is still held: focus stays, even when the window is in front already
        assert_eq!(step(true, false, false, false), Step::Wait);
        assert_eq!(step(true, true, true, false), Step::Wait);
        assert_eq!(step(false, false, false, false), Step::BringFront);
        assert_eq!(step(false, true, false, false), Step::Wait, "asked, not there yet");
        assert_eq!(step(false, true, true, false), Step::Press);
        // too late: another window took the focus, or the keys never came up
        assert_eq!(step(false, true, false, true), Step::GiveUp);
        assert_eq!(step(true, false, false, true), Step::GiveUp);
        assert_eq!(step(true, true, true, true), Step::GiveUp);
    }

    #[test]
    fn a_window_that_is_gone_is_not_a_target() {
        assert!(!Target { hwnd: 0, pid: 0 }.alive());
        assert!(!Target { hwnd: 0, pid: std::process::id() }.alive());
    }

    #[test]
    fn rights_can_be_read_for_a_process_of_our_own() {
        // SAFETY: no arguments.
        let admin = unsafe { windows::Win32::UI::Shell::IsUserAnAdmin() }.as_bool();
        assert_eq!(elevated(std::process::id()), Some(admin));
        assert!(!blocked(std::process::id()));
        assert_eq!(elevated(0), None);
    }
}
