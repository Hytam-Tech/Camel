//! The dock that replaces the taskbar: which windows get a button, how they group with the pinned apps, what a click
//! does, and the pins file. Pure logic; `services::taskbar` talks to Windows and `app::dock_view` draws it.

use std::path::{Path, PathBuf};

/// One top-level window as Windows describes it, read by `taskbar::windows`.
#[derive(Clone, Debug, Default)]
pub struct WinInfo {
    pub hwnd: isize,
    pub title: String,
    /// Full path of the program that owns the window, empty when it could not be read.
    pub exe: String,
    /// The packaged app it belongs to (a Store app, or a packaged desktop app such as Windows Terminal), empty for an
    /// ordinary program.
    pub app_id: String,
    pub visible: bool,
    /// DWM hides it: a suspended Store app, or a window on another virtual desktop.
    pub cloaked: bool,
    pub owned: bool,
    pub tool: bool,
    pub app_window: bool,
    pub no_activate: bool,
}

/// The rule Alt+Tab and the taskbar use: a visible, uncloaked, titled window that is either unowned or asks for a
/// taskbar button, and is not a tool or no-activate window unless it asks for one.
pub fn is_task_window(w: &WinInfo) -> bool {
    if !w.visible || w.cloaked || w.title.trim().is_empty() {
        return false;
    }
    if w.app_window {
        return true;
    }
    !w.owned && !w.tool && !w.no_activate
}

/// What a dock button starts and takes its icon from: a program file, or a packaged app by its AppUserModelID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Exe(PathBuf),
    App(String),
}

impl Target {
    /// Stable identity, the same for a pin and for the windows it groups.
    pub fn key(&self) -> String {
        match self {
            Self::Exe(p) => p.to_string_lossy().to_lowercase(),
            Self::App(id) => format!("app:{}", id.to_lowercase()),
        }
    }

    /// The name the shell knows it by: what is started, and what its icon is asked for.
    pub fn shell_name(&self) -> String {
        match self {
            Self::Exe(p) => p.to_string_lossy().into_owned(),
            Self::App(id) => format!(r"shell:AppsFolder\{id}"),
        }
    }

    pub fn exe(&self) -> Option<&Path> {
        match self {
            Self::Exe(p) => Some(p),
            Self::App(_) => None,
        }
    }

    fn name(&self) -> String {
        match self {
            Self::Exe(p) => p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
            // "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App": the part before the publisher hash reads best
            Self::App(id) => id.split(['_', '!']).next().unwrap_or(id).rsplit('.').next().unwrap_or(id).to_owned(),
        }
    }
}

/// How a window is grouped. A packaged app is grouped by its app id: Store apps all run inside ApplicationFrameHost,
/// so their program file says nothing about which app they are. A window with neither is a button of its own.
fn target_of(w: &WinInfo) -> Option<Target> {
    if valid_app_id(&w.app_id) {
        return Some(Target::App(w.app_id.clone()));
    }
    let exe = w.exe.to_lowercase();
    (!exe.is_empty() && !exe.ends_with(r"\applicationframehost.exe")).then(|| Target::Exe(PathBuf::from(&w.exe)))
}

/// One dock button: a pinned program, a running one, or both.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// Stable identity: `Target::key`, or `window:<hwnd>` for a window that has nothing to start.
    pub key: String,
    pub target: Option<Target>,
    pub title: String,
    /// Its windows, topmost first.
    pub windows: Vec<isize>,
    pub pinned: bool,
}

/// Pinned programs first, in pin order, then running programs in the order they first appeared. `order` remembers
/// that order across refreshes: Windows lists windows by z-order, which changes on every focus change, and buttons that
/// jumped around on every click would be impossible to aim at.
pub fn build_items(pins: &[Target], windows: &[WinInfo], order: &mut Vec<String>) -> Vec<Item> {
    let mut items: Vec<Item> =
        pins.iter().map(|t| Item { key: t.key(), target: Some(t.clone()), title: t.name(), windows: Vec::new(), pinned: true }).collect();
    let mut running: Vec<Item> = Vec::new();
    for w in windows.iter().filter(|w| is_task_window(w)) {
        let target = target_of(w);
        let key = target.as_ref().map_or_else(|| format!("window:{}", w.hwnd), Target::key);
        if let Some(item) = items.iter_mut().chain(running.iter_mut()).find(|i| i.key == key) {
            if item.windows.is_empty() {
                item.title.clone_from(&w.title);
            }
            item.windows.push(w.hwnd);
            continue;
        }
        running.push(Item { key, target, title: w.title.clone(), windows: vec![w.hwnd], pinned: false });
    }
    order.retain(|k| running.iter().any(|i| &i.key == k));
    for i in &running {
        if !order.contains(&i.key) {
            order.push(i.key.clone());
        }
    }
    running.sort_by_key(|i| order.iter().position(|k| *k == i.key));
    items.extend(running);
    items
}

#[derive(Clone, Debug, PartialEq)]
pub enum Click {
    Launch(Target),
    Focus(isize),
    Minimize(isize),
}

/// What a click on `item` does, given the window the user was last working in: start a program that is not running,
/// bring its window forward, minimize it when it already is in front, and step through its windows when it has several.
pub fn on_click(item: &Item, foreground: isize) -> Option<Click> {
    let Some(first) = item.windows.first() else { return item.target.clone().map(Click::Launch) };
    match item.windows.iter().position(|w| *w == foreground) {
        Some(_) if item.windows.len() == 1 => Some(Click::Minimize(foreground)),
        Some(i) => Some(Click::Focus(item.windows[(i + 1) % item.windows.len()])),
        None => Some(Click::Focus(*first)),
    }
}

/// Pins kept; the file does not grow without end.
pub const MAX_PINS: usize = 32;

/// A path the dock may start: a local, absolute `.exe`. The pins file is written by the user's own processes, so it
/// is checked like any other input: a UNC or device path (`\\server\x.exe`, `\\?\...`) would make Windows contact
/// another machine just to draw its icon, and a document or URL is not a program.
pub fn pinnable(p: &Path) -> bool {
    let s = p.as_os_str().to_string_lossy();
    p.is_absolute()
        && !s.starts_with(r"\\")
        && !s.starts_with("//")
        && s.len() < 1024
        && !s.contains('\0')
        && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe"))
}

/// A packaged app's id, `PackageFamilyName!AppId`: letters, digits and `._-` around one `!`. Anything else could carry
/// a path or arguments into the `shell:AppsFolder\<id>` it is started with.
pub fn valid_app_id(id: &str) -> bool {
    let Some((family, app)) = id.split_once('!') else { return false };
    let ok = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    id.len() <= 256 && ok(family) && ok(app)
}

fn valid(t: &Target) -> bool {
    match t {
        Target::Exe(p) => pinnable(p),
        Target::App(id) => valid_app_id(id),
    }
}

/// The pins in a pins file: a JSON array of program paths and `app:<AppUserModelID>` entries. Anything else is
/// dropped, as are duplicates.
pub fn parse_pins(text: &str) -> Vec<Target> {
    let list: Vec<String> = serde_json::from_str(text).unwrap_or_default();
    let mut out: Vec<Target> = Vec::new();
    for s in list {
        let t = match s.strip_prefix("app:") {
            Some(id) => Target::App(id.to_owned()),
            None => Target::Exe(PathBuf::from(s)),
        };
        if valid(&t) && !out.iter().any(|q| q.key() == t.key()) && out.len() < MAX_PINS {
            out.push(t);
        }
    }
    out
}

fn pins_path() -> Option<PathBuf> {
    crate::settings::data_dir().map(|d| d.join("dock.json"))
}

/// The saved pins whose program still exists.
pub fn load_pins() -> Vec<Target> {
    let text = pins_path().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
    parse_pins(&text).into_iter().filter(|t| t.exe().is_none_or(Path::is_file)).collect()
}

pub fn save_pins(pins: &[Target]) {
    let Some(path) = pins_path() else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let list: Vec<String> = pins
        .iter()
        .map(|t| match t {
            Target::Exe(p) => p.to_string_lossy().into_owned(),
            Target::App(id) => format!("app:{id}"),
        })
        .collect();
    if let Ok(json) = serde_json::to_string_pretty(&list) {
        let _ = crate::settings::write_atomic(&path, json.as_bytes());
    }
}

/// Pins `target` at the end, or unpins it when it is already pinned. Returns whether anything changed.
pub fn toggle_pin(pins: &mut Vec<Target>, target: &Target) -> bool {
    if let Some(i) = pins.iter().position(|p| p.key() == target.key()) {
        pins.remove(i);
        return true;
    }
    if !valid(target) || pins.len() >= MAX_PINS {
        return false;
    }
    pins.push(target.clone());
    true
}

/// Moves the pin `from` to where the pin `to` is (dragging one pin onto another). Returns whether anything moved.
pub fn move_pin(pins: &mut Vec<Target>, from: &str, to: &str) -> bool {
    let (Some(a), Some(b)) = (pins.iter().position(|p| p.key() == from), pins.iter().position(|p| p.key() == to)) else { return false };
    if a == b {
        return false;
    }
    let t = pins.remove(a);
    pins.insert(b, t);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win(hwnd: isize, exe: &str, title: &str) -> WinInfo {
        WinInfo { hwnd, title: title.into(), exe: exe.into(), visible: true, ..Default::default() }
    }

    fn exe(p: &str) -> Target {
        Target::Exe(PathBuf::from(p))
    }

    #[test]
    fn only_real_app_windows_get_a_button() {
        assert!(is_task_window(&win(1, r"C:\a.exe", "Doc")));
        assert!(!is_task_window(&WinInfo { visible: false, ..win(1, "", "Doc") }), "hidden");
        assert!(!is_task_window(&WinInfo { cloaked: true, ..win(1, "", "Doc") }), "other desktop or suspended");
        assert!(!is_task_window(&win(1, "", "  ")), "untitled");
        assert!(!is_task_window(&WinInfo { tool: true, ..win(1, "", "Palette") }), "tool window");
        assert!(!is_task_window(&WinInfo { owned: true, ..win(1, "", "Find") }), "owned dialog");
        assert!(!is_task_window(&WinInfo { no_activate: true, ..win(1, "", "Toast") }));
        assert!(is_task_window(&WinInfo { owned: true, tool: true, app_window: true, ..win(1, "", "Asks") }), "WS_EX_APPWINDOW wins");
    }

    #[test]
    fn windows_group_by_program_and_join_their_pin() {
        let pins = vec![exe(r"C:\Apps\Editor.exe")];
        let wins = [win(10, r"c:\apps\editor.exe", "a.txt"), win(11, r"C:\Web\browser.exe", "Site"), win(12, r"C:\Apps\Editor.exe", "b.txt")];
        let items = build_items(&pins, &wins, &mut Vec::new());
        assert_eq!(items.len(), 2);
        assert!(items[0].pinned && items[0].windows == vec![10, 12] && items[0].title == "a.txt", "case does not split a program");
        assert_eq!((items[1].pinned, items[1].windows.clone()), (false, vec![11]));
    }

    #[test]
    fn store_apps_group_by_app_id_and_join_their_pin() {
        let host = r"C:\Windows\System32\ApplicationFrameHost.exe";
        let calc = "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App";
        let wins = [
            WinInfo { app_id: calc.into(), ..win(1, host, "Calculator") },
            WinInfo { app_id: calc.into(), ..win(2, host, "Calculator") },
            WinInfo { app_id: "Microsoft.Windows.Settings_cw5n1h2txyewy!App".into(), ..win(3, host, "Settings") },
            win(4, host, "Unknown frame"),
        ];
        let items = build_items(&[Target::App(calc.into())], &wins, &mut Vec::new());
        assert_eq!(items.len(), 3);
        assert!(items[0].pinned && items[0].windows == vec![1, 2] && items[0].title == "Calculator");
        assert_eq!(items[1].target, Some(Target::App("Microsoft.Windows.Settings_cw5n1h2txyewy!App".into())));
        assert_eq!((items[2].key.as_str(), items[2].target.clone()), ("window:4", None), "a frame without an app id cannot be launched");
        assert_eq!(Target::App(calc.into()).name(), "WindowsCalculator");
        assert_eq!(Target::App(calc.into()).shell_name(), format!(r"shell:AppsFolder\{calc}"));
    }

    #[test]
    fn running_buttons_keep_their_place_when_the_z_order_changes() {
        let mut order = Vec::new();
        let (a, b) = (win(1, r"C:\a.exe", "A"), win(2, r"C:\b.exe", "B"));
        let first: Vec<_> = build_items(&[], &[a.clone(), b.clone()], &mut order).into_iter().map(|i| i.key).collect();
        let after_focus: Vec<_> = build_items(&[], &[b.clone(), a.clone()], &mut order).into_iter().map(|i| i.key).collect();
        assert_eq!(first, after_focus);
        build_items(&[], std::slice::from_ref(&b), &mut order);
        let reopened: Vec<_> = build_items(&[], &[a, b], &mut order).into_iter().map(|i| i.key).collect();
        assert_eq!(reopened, vec![r"c:\b.exe".to_owned(), r"c:\a.exe".to_owned()], "a closed program comes back at the end");
    }

    #[test]
    fn a_click_launches_focuses_minimizes_or_cycles() {
        let mut item = Item { key: "k".into(), target: Some(exe(r"C:\a.exe")), title: "A".into(), windows: vec![], pinned: true };
        assert_eq!(on_click(&item, 0), Some(Click::Launch(exe(r"C:\a.exe"))));
        item.windows = vec![5];
        assert_eq!(on_click(&item, 9), Some(Click::Focus(5)));
        assert_eq!(on_click(&item, 5), Some(Click::Minimize(5)));
        item.windows = vec![5, 6, 7];
        assert_eq!(on_click(&item, 6), Some(Click::Focus(7)));
        assert_eq!(on_click(&item, 7), Some(Click::Focus(5)), "wraps around");
        item.target = None;
        item.windows.clear();
        assert_eq!(on_click(&item, 0), None);
    }

    #[test]
    fn the_pins_file_is_checked_like_untrusted_input() {
        let text = r#"[
            "C:\\Apps\\Editor.exe", "c:\\apps\\editor.EXE",
            "\\\\server\\share\\evil.exe", "\\\\?\\C:\\x.exe", "relative.exe",
            "C:\\Docs\\notes.txt", "https://example.com/a.exe", "C:\\Tools\\b.exe",
            "app:Microsoft.WindowsCalculator_8wekyb3d8bbwe!App", "app:x!y\\..\\..\\cmd.exe", "app:NoBang", "app:a!b c"
        ]"#;
        assert_eq!(
            parse_pins(text),
            vec![exe(r"C:\Apps\Editor.exe"), exe(r"C:\Tools\b.exe"), Target::App("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App".into())]
        );
        assert!(parse_pins("not json").is_empty());
        assert!(parse_pins(r#"{"a": 1}"#).is_empty());
        let many: Vec<String> = (0..100).map(|i| format!(r"C:\a{i}.exe")).collect();
        assert_eq!(parse_pins(&serde_json::to_string(&many).unwrap()).len(), MAX_PINS);
    }

    #[test]
    fn pinning_toggles_and_refuses_what_it_could_not_start() {
        let mut pins = Vec::new();
        assert!(toggle_pin(&mut pins, &exe(r"C:\a.exe")) && pins.len() == 1);
        assert!(toggle_pin(&mut pins, &exe(r"c:\A.EXE")) && pins.is_empty(), "unpins regardless of case");
        assert!(!toggle_pin(&mut pins, &exe(r"\\host\a.exe")) && pins.is_empty());
        assert!(!toggle_pin(&mut pins, &Target::App("bad id".into())));
    }

    #[test]
    fn a_dragged_pin_takes_the_place_of_the_one_it_is_dropped_on() {
        let mut pins = vec![exe(r"C:\a.exe"), exe(r"C:\b.exe"), exe(r"C:\c.exe")];
        assert!(move_pin(&mut pins, r"c:\c.exe", r"c:\a.exe"));
        assert_eq!(pins, vec![exe(r"C:\c.exe"), exe(r"C:\a.exe"), exe(r"C:\b.exe")]);
        assert!(move_pin(&mut pins, r"c:\c.exe", r"c:\b.exe"));
        assert_eq!(pins, vec![exe(r"C:\a.exe"), exe(r"C:\b.exe"), exe(r"C:\c.exe")]);
        assert!(!move_pin(&mut pins, r"c:\a.exe", r"c:\a.exe"));
        assert!(!move_pin(&mut pins, r"c:\zzz.exe", r"c:\a.exe"), "a running, unpinned program has no place to move");
    }
}
