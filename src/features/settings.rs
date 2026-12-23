//! User settings, stored as JSON under %APPDATA%, plus autostart through a scheduled task.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Bumped when a default changes in a way that should reach files that already exist.
const VERSION: u32 = 2;

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub hover_expand: bool,
    pub always_on_top: bool,
    pub hide_fullscreen: bool,
    pub lyrics: bool,
    pub clipboard_toast: bool,
    pub privacy_dots: bool,
    pub spotlight: bool,
    pub autostart: bool,
    pub volume_hud: bool,
    pub auto_update: bool,
    pub key_toasts: bool,
    pub device_toasts: bool,
    pub minimal: bool,
    /// Camel's dock at the bottom of the screen in place of the Windows taskbar, which is hidden while it is on.
    pub dock: bool,
    /// Size of the dock's icons: 0 small, 1 medium, 2 large.
    pub dock_size: u8,
    /// The dock slides away until the pointer reaches the bottom edge, and leaves its strip to the windows.
    pub dock_autohide: bool,
    /// The dock's status items, each on its own switch.
    pub dock_volume: bool,
    pub dock_battery: bool,
    pub dock_network: bool,
    pub dock_media: bool,
    pub dock_weather: bool,
    pub dock_readings: bool,
    pub dock_tray: bool,
    /// Index of the accent colour in `ACCENTS`.
    pub accent: usize,
    /// Show the temperature and humidity of where you are on the Clock page. It contacts a weather service with your
    /// rounded location, so it can be switched off.
    pub weather: bool,
    /// Show the Claude Code sessions on this PC (read from its local transcripts) and tell when one is done or needs you.
    pub agents: bool,
    /// CPU and memory use in the closed notch, in a strip beside the cover.
    pub readings: bool,
    /// Tell when a browser download finishes and show that one is arriving, from the partial files in the Downloads folder.
    pub downloads: bool,
    /// Run the plugins found in %APPDATA%Camelplugins.
    pub plugins: bool,
    /// A city to use instead of the Windows location.
    pub city: String,
    /// Apps the user moved to another mixer channel, by lowercase app name.
    pub channel_overrides: std::collections::HashMap<String, usize>,
    /// Id of the output the sound of all apps is played through instead of the default one; empty is off.
    pub route_to: String,
    /// Seconds the user shifted the lyrics of a track by (Shift+click on a line), by lowercase "artist\ntitle".
    pub lyric_offsets: std::collections::HashMap<String, f64>,
    /// Which version of the defaults this file was written for; a file without one is older than any version.
    #[serde(default)]
    pub version: u32,
}

/// Tracks whose lyric shift is remembered; the file does not grow without end.
const MAX_LYRIC_OFFSETS: usize = 300;

impl Default for Settings {
    fn default() -> Self {
        Self {
            hover_expand: true,
            always_on_top: true,
            hide_fullscreen: true,
            lyrics: true,
            clipboard_toast: true,
            privacy_dots: true,
            spotlight: true,
            autostart: false,
            volume_hud: true,
            auto_update: true,
            key_toasts: true,
            device_toasts: true,
            minimal: false,
            dock: false,
            dock_size: 1,
            dock_autohide: false,
            dock_volume: true,
            dock_battery: true,
            dock_network: true,
            dock_media: true,
            dock_weather: true,
            dock_readings: false,
            dock_tray: true,
            accent: 0,
            weather: true,
            agents: true,
            readings: false,
            downloads: true,
            plugins: true,
            city: String::new(),
            channel_overrides: Default::default(),
            route_to: String::new(),
            lyric_offsets: Default::default(),
            version: VERSION,
        }
    }
}

/// %APPDATA%\Camel: settings, reminders and the crash log live here.
pub fn data_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("Camel"))
}

fn path() -> PathBuf {
    data_dir().unwrap_or_else(|| std::env::temp_dir().join("Camel")).join("settings.json")
}

impl Settings {
    pub fn load() -> Self {
        let Some(mut s) = std::fs::read_to_string(path()).ok().and_then(|s| serde_json::from_str::<Self>(&s).ok()) else { return Self::default() };
        if s.migrate() {
            s.save();
        }
        s
    }

    /// Stamps an older file with the current version. Never flips a user choice: switching the weather (which sends a
    /// rough location to open-meteo) back on for someone who turned it off would share data without consent.
    /// Returns whether anything changed.
    fn migrate(&mut self) -> bool {
        if self.version >= VERSION {
            return false;
        }
        self.version = VERSION;
        true
    }

    /// The remembered lyric shift of a track, 0 when there is none.
    pub fn lyric_offset(&self, track: &str) -> f64 {
        self.lyric_offsets.get(&track.to_lowercase()).copied().unwrap_or(0.0)
    }

    /// Remembers the lyric shift of a track; a shift under a tenth of a second is no shift and is forgotten.
    pub fn set_lyric_offset(&mut self, track: &str, seconds: f64) {
        let key = track.to_lowercase();
        if seconds.abs() < 0.1 {
            self.lyric_offsets.remove(&key);
            return;
        }
        if self.lyric_offsets.len() >= MAX_LYRIC_OFFSETS && !self.lyric_offsets.contains_key(&key) {
            self.lyric_offsets.clear(); // shortcut: forgets all, not the oldest; a map has no order, and 300 tracks is a lot of nudging
        }
        self.lyric_offsets.insert(key, seconds);
    }

    pub fn save(&self) {
        let p = path();
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = write_atomic(&p, json.as_bytes());
        }
    }
}

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

fn schtasks(args: &[&str]) -> bool {
    use std::os::windows::process::CommandExt;
    std::process::Command::new(crate::platform::system_tool("schtasks.exe")).args(args).creation_flags(0x0800_0000).output().is_ok_and(|o| o.status.success())
}

/// The real state, not the saved setting: a task or a `Run` entry exists.
/// Writes `bytes` to a sibling `.tmp` file, then renames it over `path`. A crash or power loss mid-save leaves the old
/// file intact instead of an empty one (a plain `fs::write` truncates first, and `load` would then fall back to defaults).
pub fn write_atomic(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

pub fn autostart_enabled() -> bool {
    use winreg::{RegKey, enums::*};
    let in_run = RegKey::predef(HKEY_CURRENT_USER).open_subkey(RUN_KEY).is_ok_and(|k| k.get_value::<String, _>("Camel").is_ok());
    in_run || schtasks(&["/Query", "/TN", "Camel"])
}

/// Starts Camel at logon. A program that asks for administrator rights is silently skipped when it starts from the
/// `Run` key, so the release exe is registered as a scheduled task instead, elevated only from Program Files. The plain `Run`
/// entry is the fallback when the task cannot be created (an unelevated debug build). Returns whether the requested
/// state was reached: a task made by an elevated Camel cannot be deleted by an unelevated one.
pub fn set_autostart(on: bool) -> bool {
    use winreg::{RegKey, enums::*};
    let run = || RegKey::predef(HKEY_CURRENT_USER).create_subkey(RUN_KEY).ok().map(|(k, _)| k);
    if !on {
        schtasks(&["/Delete", "/TN", "Camel", "/F"]);
        if let Some(k) = run() {
            let _ = k.delete_value("Camel");
        }
        return !autostart_enabled();
    }
    let Ok(exe) = std::env::current_exe() else { return false };
    // A fresh, unpredictable name opened with create_new: a fixed name in %TEMP% could be swapped by another process
    // between the write and schtasks reading it, registering its own command to run elevated at logon.
    let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let file = std::env::temp_dir().join(format!("camel-task-{}-{nonce}.xml", std::process::id()));
    // schtasks wants UTF-16 with a byte order mark
    let utf16: Vec<u8> =
        std::iter::once(0xFEFFu16).chain(task_xml(&exe.to_string_lossy(), admin_only_folder(&exe)).encode_utf16()).flat_map(u16::to_le_bytes).collect();
    let written = std::fs::OpenOptions::new().write(true).create_new(true).open(&file).and_then(|mut f| std::io::Write::write_all(&mut f, &utf16));
    let made = written.is_ok() && schtasks(&["/Create", "/TN", "Camel", "/XML", &file.to_string_lossy(), "/F"]);
    let _ = std::fs::remove_file(&file);
    if let Some(k) = run() {
        if made {
            let _ = k.delete_value("Camel"); // the task replaces an older Run entry
        } else {
            let _ = k.set_value("Camel", &format!("\"{}\"", exe.display()));
        }
    }
    autostart_enabled()
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// True when `exe` lives under Program Files, which only administrators can write. Only then may the logon task run
/// elevated: from a user-writable folder (Downloads), any process could swap the exe or plant a DLL beside it and be
/// started as administrator at the next logon without a UAC prompt.
pub(crate) fn admin_only_folder(exe: &Path) -> bool {
    ["ProgramFiles", "ProgramFiles(x86)"].iter().filter_map(std::env::var_os).any(|d| exe.starts_with(d))
}

/// Logon task (elevated only when `elevated`), and none of the schtasks defaults that stop a task on battery power.
fn task_xml(exe: &str, elevated: bool) -> String {
    let level = if elevated { "HighestAvailable" } else { "LeastPrivilege" };
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <Triggers><LogonTrigger><Enabled>true</Enabled></LogonTrigger></Triggers>
  <Principals><Principal id="Author"><LogonType>InteractiveToken</LogonType><RunLevel>{level}</RunLevel></Principal></Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
  </Settings>
  <Actions Context="Author"><Exec><Command>{}</Command></Exec></Actions>
</Task>"#,
        xml_escape(exe),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_xml_runs_on_battery_escapes_the_path_and_elevates_only_from_program_files() {
        let x = task_xml(r"C:\Tom & Jerry\camel.exe", true);
        assert!(x.contains("<RunLevel>HighestAvailable</RunLevel>"));
        assert!(task_xml("c.exe", false).contains("<RunLevel>LeastPrivilege</RunLevel>"));
        assert!(!admin_only_folder(Path::new(r"C:\Users\me\Downloads\camel.exe")));
        assert!(x.contains("<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>"));
        assert!(x.contains(r"<Command>C:\Tom &amp; Jerry\camel.exe</Command>"));
    }

    #[test]
    fn a_lyric_shift_is_remembered_per_track_and_bounded() {
        let mut s = Settings::default();
        assert_eq!(s.lyric_offset("A\nSong"), 0.0);
        s.set_lyric_offset("A\nSong", -2.5);
        assert_eq!(s.lyric_offset("a\nsong"), -2.5, "case does not matter");
        s.set_lyric_offset("A\nSong", 0.05);
        assert!(s.lyric_offsets.is_empty(), "a shift of nothing is forgotten");
        for i in 0..=MAX_LYRIC_OFFSETS {
            s.set_lyric_offset(&format!("t{i}"), 1.0);
        }
        assert!(s.lyric_offsets.len() <= MAX_LYRIC_OFFSETS && s.lyric_offset(&format!("t{MAX_LYRIC_OFFSETS}")) == 1.0);
        let old: Settings = serde_json::from_str(r#"{"lyrics":true}"#).unwrap();
        assert!(old.lyric_offsets.is_empty(), "a file from before this existed still loads");
    }

    #[test]
    fn migrating_an_old_file_keeps_the_users_choices() {
        let mut old: Settings = serde_json::from_str(r#"{"lyrics":true,"weather":false}"#).unwrap();
        assert_eq!(old.version, 0, "a file without a version is older than any version");
        assert!(old.migrate() && !old.weather && old.version == VERSION, "weather stays off");
        assert!(!old.migrate());
        assert!(Settings::default().weather && Settings::default().version == VERSION);
    }
}
