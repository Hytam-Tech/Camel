//! Polled system state: CPU/RAM/battery, mic+camera usage, clipboard changes.

use std::collections::VecDeque;
use std::time::{Duration, Instant};
use sysinfo::{Disks, Networks, ProcessRefreshKind, ProcessesToUpdate, System};
use windows::Win32::System::DataExchange::GetClipboardSequenceNumber;
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::UI::Shell::{QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState};
use winreg::{RegKey, enums::HKEY_CURRENT_USER};

/// Samples kept for the graphs, one per second.
pub const HISTORY: usize = 60;

const GIB: f32 = 1024.0 * 1024.0 * 1024.0;

#[derive(Default)]
pub struct Stats {
    pub cpu: f32,
    pub ram: f32,
    /// Used and total, in GiB.
    pub ram_gb: (f32, f32),
    pub cpu_hist: VecDeque<f32>,
    pub ram_hist: VecDeque<f32>,
    pub battery: Option<u8>,
    pub charging: bool,
    pub mic: bool,
    pub cam: bool,
}

/// Read only while a page shows it: listing processes and adapters is expensive.
#[derive(Default)]
pub struct Detail {
    /// Bytes per second.
    pub net_down: f64,
    pub net_up: f64,
    pub disk: f64,
    pub net_hist: VecDeque<f32>,
    pub disk_hist: VecDeque<f32>,
    /// (name, percent of the whole CPU), busiest first.
    pub top: Vec<(String, f32)>,
    /// Used and total, in GiB.
    pub drives: Vec<(String, f32, f32)>,
    /// False for the first reading after a pause: its rates are an average over the whole pause.
    pub current: bool,
}

pub struct Monitor {
    sys: System,
    nets: Networks,
    disks: Disks,
    pub stats: Stats,
    pub detail: Detail,
    at: Instant,
    detail_at: Instant,
    ticks: u32,
}

fn push(hist: &mut VecDeque<f32>, v: f32) {
    if hist.len() >= HISTORY {
        hist.pop_front();
    }
    hist.push_back(v);
}

/// "532 B/s", "13 KB/s", "2.4 MB/s".
pub fn format_rate(bytes_per_s: f64) -> String {
    if bytes_per_s < 1024.0 {
        format!("{bytes_per_s:.0} B/s")
    } else if bytes_per_s < 1024.0 * 1024.0 {
        format!("{:.0} KB/s", bytes_per_s / 1024.0)
    } else {
        format!("{:.1} MB/s", bytes_per_s / (1024.0 * 1024.0))
    }
}

impl Monitor {
    pub fn new() -> Self {
        Self {
            sys: System::new(),
            nets: Networks::new_with_refreshed_list(),
            disks: Disks::new_with_refreshed_list(),
            stats: Stats::default(),
            detail: Detail::default(),
            at: Instant::now() - Duration::from_secs(10),
            detail_at: Instant::now(),
            ticks: 0,
        }
    }

    /// At most once a second. `programs` is by far the slowest part.
    pub fn refresh_detail(&mut self, programs: bool) {
        let dt = self.detail_at.elapsed().as_secs_f64();
        if dt < 1.0 {
            return;
        }
        self.detail_at = Instant::now();
        self.nets.refresh(true);
        self.disks.refresh(true);
        let (down, up) = self.nets.iter().fold((0u64, 0u64), |(d, u), (_, n)| (d + n.received(), u + n.transmitted()));
        let disk = self.disks.iter().map(|d| d.usage()).fold(0u64, |t, u| t + u.read_bytes + u.written_bytes);
        let d = &mut self.detail;
        d.current = dt < 5.0;
        (d.net_down, d.net_up, d.disk) = (down as f64 / dt, up as f64 / dt, disk as f64 / dt);
        push(&mut d.net_hist, (d.net_down + d.net_up) as f32);
        push(&mut d.disk_hist, d.disk as f32);
        d.drives = self
            .disks
            .iter()
            .filter(|d| d.total_space() > 0)
            .map(|d| {
                let name = d.mount_point().to_string_lossy().trim_end_matches('\\').to_owned();
                (name, d.total_space().saturating_sub(d.available_space()) as f32 / GIB, d.total_space() as f32 / GIB)
            })
            .collect();
        d.drives.sort_by(|a, b| a.0.cmp(&b.0));
        if !programs {
            return;
        }

        self.sys.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing().with_cpu());
        let cores = self.sys.cpus().len().max(1) as f32;
        let mut procs: Vec<(String, f32)> = self
            .sys
            .processes()
            .values()
            .filter(|p| p.pid().as_u32() != 0)
            .map(|p| {
                let n = p.name().to_string_lossy().into_owned();
                (n.strip_suffix(".exe").map_or(n.clone(), str::to_owned), p.cpu_usage() / cores)
            })
            .collect();
        procs.sort_by(|a, b| b.1.total_cmp(&a.1));
        procs.truncate(5);
        self.detail.top = procs;
    }

    /// Returns whether the 1 Hz refresh ran. The registry walk for the mic and camera dots is slow, so every 2 s.
    pub fn refresh(&mut self, privacy: bool) -> bool {
        if self.at.elapsed() < Duration::from_secs(1) {
            return false;
        }
        self.at = Instant::now();
        self.sys.refresh_cpu_usage();
        self.sys.refresh_memory();
        let s = &mut self.stats;
        s.cpu = self.sys.global_cpu_usage();
        s.ram = 100.0 * self.sys.used_memory() as f32 / self.sys.total_memory().max(1) as f32;
        s.ram_gb = (self.sys.used_memory() as f32 / GIB, self.sys.total_memory() as f32 / GIB);
        push(&mut s.cpu_hist, s.cpu);
        push(&mut s.ram_hist, s.ram);

        let mut p = SYSTEM_POWER_STATUS::default();
        // 255 = battery level unknown (desktop PC)
        if unsafe { GetSystemPowerStatus(&mut p) }.is_ok() && p.BatteryLifePercent != 255 {
            s.battery = Some(p.BatteryLifePercent);
            s.charging = p.ACLineStatus == 1;
        } else {
            s.battery = None;
        }
        self.ticks = self.ticks.wrapping_add(1);
        if !privacy {
            (s.mic, s.cam) = (false, false);
        } else if self.ticks % 2 == 1 {
            s.mic = capability_in_use("microphone");
            s.cam = capability_in_use("webcam");
        }
        true
    }
}

/// A start time with no stop time means "in use right now".
fn capability_in_use(kind: &str) -> bool {
    let path = format!(r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\{kind}");
    let Ok(root) = RegKey::predef(HKEY_CURRENT_USER).open_subkey(&path) else {
        return false;
    };
    let busy = |k: &RegKey| k.get_value::<u64, _>("LastUsedTimeStart").is_ok_and(|v| v > 0) && k.get_value::<u64, _>("LastUsedTimeStop").is_ok_and(|v| v == 0);
    root.enum_keys().flatten().any(|name| {
        let Ok(k) = root.open_subkey(&name) else { return false };
        if name == "NonPackaged" { k.enum_keys().flatten().any(|n| k.open_subkey(n).is_ok_and(|c| busy(&c))) } else { busy(&k) }
    })
}

/// Drops cold pages from the working set; they fault back in on use.
pub fn trim_memory() {
    use windows::Win32::System::{ProcessStatus::EmptyWorkingSet, Threading::GetCurrentProcess};
    let _ = unsafe { EmptyWorkingSet(GetCurrentProcess()) };
}

/// The state belongs to the calling thread, so call it from the UI thread.
pub fn set_awake(on: bool) {
    use windows::Win32::System::Power::{ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState};
    let _ = unsafe { SetThreadExecutionState(if on { ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED } else { ES_CONTINUOUS }) };
}

pub fn clipboard_seq() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

pub enum Clip {
    Text(String),
    /// The source app (a password manager) asked to keep it out of the history. Not read, not stored.
    Hidden,
    /// RGBA pixels.
    Image {
        w: usize,
        h: usize,
        rgba: Vec<u8>,
    },
    /// Neither text nor a picture.
    Other,
}

/// `CanIncludeInClipboardHistory` is 0, or cannot be read: better to miss an item than to keep it.
fn kept_out_of_history() -> bool {
    use windows::Win32::Foundation::HGLOBAL;
    use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW};
    use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    // SAFETY: the clipboard is open while its memory is read, the size is checked first, and both are released.
    unsafe {
        let format = RegisterClipboardFormatW(windows::core::w!("CanIncludeInClipboardHistory"));
        if format == 0 || IsClipboardFormatAvailable(format).is_err() {
            return false;
        }
        if OpenClipboard(None).is_err() {
            return true;
        }
        let allowed = GetClipboardData(format).is_ok_and(|h| {
            let mem = HGLOBAL(h.0);
            let value = GlobalLock(mem).cast::<u32>();
            let yes = !value.is_null() && GlobalSize(mem) >= size_of::<u32>() && value.read_unaligned() != 0;
            let _ = GlobalUnlock(mem);
            yes
        });
        let _ = CloseClipboard();
        !allowed
    }
}

pub fn read_clipboard() -> Clip {
    use windows::Win32::System::DataExchange::{IsClipboardFormatAvailable, RegisterClipboardFormatW};
    let format = unsafe { RegisterClipboardFormatW(windows::core::w!("ExcludeClipboardContentFromMonitorProcessing")) };
    if format != 0 && unsafe { IsClipboardFormatAvailable(format) }.is_ok() {
        return Clip::Hidden;
    }
    if kept_out_of_history() {
        return Clip::Hidden;
    }
    let Ok(mut cb) = arboard::Clipboard::new() else { return Clip::Other };
    if let Ok(t) = cb.get_text()
        && !t.trim().is_empty()
    {
        return Clip::Text(t);
    }
    match cb.get_image() {
        // before copying: a huge picture would allocate gigabytes
        Ok(img) if (img.width as u64) * (img.height as u64) > crate::clipboard::MAX_PIXELS => Clip::Other,
        Ok(img) => Clip::Image { w: img.width, h: img.height, rgba: img.bytes.into_owned() },
        Err(_) => Clip::Other,
    }
}

pub fn beep() {
    use windows::Win32::System::Diagnostics::Debug::MessageBeep;
    use windows::Win32::UI::WindowsAndMessaging::MB_ICONASTERISK;
    let _ = unsafe { MessageBeep(MB_ICONASTERISK) };
}

/// Windows' notification state reports "busy" too eagerly, so the window in front must cover its monitor too.
pub fn fullscreen_app() -> bool {
    unsafe { SHQueryUserNotificationState() }.is_ok_and(|s| matches!(s, QUNS_BUSY | QUNS_RUNNING_D3D_FULL_SCREEN | QUNS_PRESENTATION_MODE))
        && foreground_covers_monitor()
}

/// Fill the screen without being a full-screen app: desktop, taskbar, Alt+Tab, Task View.
const SHELL_CLASSES: [&str; 9] = [
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "XamlExplorerHostIslandWindow",
    "MultitaskingViewFrame",
    "TaskSwitcherWnd",
    "Windows.UI.Core.CoreWindow",
    "ForegroundStaging",
];

fn foreground_covers_monitor() -> bool {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
    use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetForegroundWindow, GetWindowRect};
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            return false;
        }
        let mut name = [0u16; 64];
        let n = GetClassNameW(hwnd, &mut name).max(0) as usize;
        if SHELL_CLASSES.contains(&String::from_utf16_lossy(&name[..n]).as_str()) {
            return false;
        }
        let mut r = RECT::default();
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetWindowRect(hwnd, &mut r).is_err() || !GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut mi).as_bool() {
            return false;
        }
        let m = mi.rcMonitor;
        r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom
    }
}

/// Windows can demote a topmost window after full-screen apps, UAC prompts and Alt+Tab.
pub fn keep_on_top() {
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos};
    if let Ok(hwnd) = unsafe { FindWindowW(None, windows::core::w!("Camel")) } {
        let _ = unsafe { SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn foreground_check_does_not_panic() {
        // only proves the calls are wired
        let _ = super::foreground_covers_monitor();
        let _ = super::fullscreen_app();
    }

    #[test]
    fn rates_read_as_bytes_kilobytes_or_megabytes() {
        assert_eq!(format_rate(0.0), "0 B/s");
        assert_eq!(format_rate(532.0), "532 B/s");
        assert_eq!(format_rate(13.0 * 1024.0), "13 KB/s");
        assert_eq!(format_rate(2.4 * 1024.0 * 1024.0), "2.4 MB/s");
    }

    #[test]
    fn history_keeps_the_last_samples_only() {
        let mut h = VecDeque::new();
        for i in 0..HISTORY + 10 {
            push(&mut h, i as f32);
        }
        assert_eq!((h.len(), h.front().copied(), h.back().copied()), (HISTORY, Some(10.0), Some((HISTORY + 9) as f32)));
    }
}
