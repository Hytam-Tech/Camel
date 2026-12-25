//! The search behind Alt+Space and the Start menu: calculator, apps, Windows settings and files.

use crate::dock::Target;
use crate::start::{self, Store};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Calc,
    App,
    /// A page of the Windows settings.
    Setting,
    File,
    Web,
    /// `Hit::action` says which.
    Action,
}

#[derive(Clone)]
pub struct Hit {
    pub action: Option<crate::actions::Action>,
    pub kind: Kind,
    pub title: String,
    pub detail: String,
    pub path: PathBuf,
}

#[derive(Clone, Copy, PartialEq)]
enum Source {
    /// Listed by Windows under All apps.
    App,
    /// In a Start menu folder, but not listed: mostly uninstallers and documents.
    Shortcut,
    Setting,
    File,
}

#[derive(Clone)]
pub struct Entry {
    lower: String,
    pub name: String,
    /// What starts it: a file, `shell:AppsFolder\<id>` or `ms-settings:<page>`.
    pub path: PathBuf,
    source: Source,
    /// What can be shown in its folder or run as administrator; none for a Store app.
    pub exe: Option<PathBuf>,
    pub args: String,
}

impl Entry {
    fn new(name: String, path: PathBuf, source: Source) -> Self {
        Self { lower: name.to_lowercase(), name, path, source, exe: None, args: String::new() }
    }

    /// For the dock, which only knows programs without arguments and Store apps.
    pub fn target(&self) -> Option<Target> {
        if let Some(id) = self.store_id() {
            return Some(Target::App(id.to_owned()));
        }
        self.exe.clone().filter(|e| self.args.is_empty() && crate::dock::pinnable(e)).map(Target::Exe)
    }

    pub fn store_id(&self) -> Option<&str> {
        self.path.to_str()?.strip_prefix(APPS_FOLDER).filter(|id| crate::dock::valid_app_id(id))
    }

    pub fn hit(&self) -> Hit {
        let folder = |p: &Path| p.parent().map(|p| p.display().to_string());
        let (kind, detail) = match self.source {
            Source::App => (Kind::App, self.exe.as_deref().and_then(folder)),
            Source::Shortcut => (Kind::App, folder(&self.path)),
            Source::Setting => (Kind::Setting, Some("Windows settings".to_owned())),
            Source::File => (Kind::File, folder(&self.path)),
        };
        Hit { action: None, kind, title: self.name.clone(), detail: detail.unwrap_or_default(), path: self.path.clone() }
    }
}

const APPS_FOLDER: &str = r"shell:AppsFolder\";

#[derive(Default)]
struct Lists {
    /// Apps, shortcuts and settings, by name.
    apps: Arc<Vec<Entry>>,
    files: Arc<Vec<Entry>>,
    version: u32,
    /// When the apps were last asked for.
    asked: Option<Instant>,
}

#[derive(Clone, Default)]
pub struct Index(Arc<Mutex<Lists>>);

/// The one index of this run, for Alt+Space and the Start menu. The first call starts reading it in the background.
pub fn index() -> &'static Index {
    static INDEX: OnceLock<Index> = OnceLock::new();
    INDEX.get_or_init(|| {
        let index = Index::default();
        index.refresh();
        let to = index.clone();
        std::thread::spawn(move || {
            let mut files = Vec::new();
            if let Some(home) = std::env::var_os("USERPROFILE") {
                for d in ["Desktop", "Documents", "Downloads"] {
                    walk(&Path::new(&home).join(d), 4, false, &mut files);
                }
            }
            to.lists().files = Arc::new(files);
        });
        index
    })
}

impl Index {
    fn lists(&self) -> std::sync::MutexGuard<'_, Lists> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Reads the apps again in the background, for programs installed or removed since; the old list serves meanwhile.
    pub fn refresh(&self) {
        let mut lists = self.lists();
        if lists.asked.is_some_and(|t| t.elapsed() < Duration::from_secs(30)) {
            return;
        }
        lists.asked = Some(Instant::now());
        let to = self.clone();
        std::thread::spawn(move || {
            let apps = read_apps();
            let mut lists = to.lists();
            let same = lists.apps.len() == apps.len() && lists.apps.iter().zip(&apps).all(|(a, b)| a.name == b.name && a.path == b.path && a.exe == b.exe);
            if !same {
                lists.apps = Arc::new(apps);
                lists.version += 1;
            }
        });
    }

    /// Changes with the list of apps; 0 until it has been read.
    pub fn version(&self) -> u32 {
        self.lists().version
    }

    /// What Windows lists under All apps, by name.
    pub fn apps(&self) -> Vec<Entry> {
        let all = self.lists().apps.clone();
        all.iter().filter(|e| e.source == Source::App).cloned().collect()
    }

    pub fn find(&self, path: &Path) -> Option<Entry> {
        self.lists().apps.iter().find(|e| e.path == path).cloned()
    }
}

fn read_apps() -> Vec<Entry> {
    let mut all: Vec<Entry> = crate::shell_icon::start_apps()
        .into_iter()
        .map(|a| Entry { exe: a.exe.filter(|e| e.is_file()), args: a.args, ..Entry::new(a.name, PathBuf::from(format!("{APPS_FOLDER}{}", a.id)), Source::App) })
        .collect();
    let mut shortcuts = Vec::new();
    for var in ["ProgramData", "APPDATA"] {
        if let Some(base) = std::env::var_os(var) {
            walk(&Path::new(&base).join(r"Microsoft\Windows\Start Menu\Programs"), 6, true, &mut shortcuts);
        }
    }
    // when Windows gave no list, the shortcuts are the list
    let source = if all.is_empty() { Source::App } else { Source::Shortcut };
    let listed: std::collections::HashSet<String> = all.iter().map(|e| e.lower.clone()).collect();
    all.extend(shortcuts.into_iter().filter(|e| !listed.contains(&e.lower)).map(|e| Entry { source, exe: Some(e.path.clone()), ..e }));
    all.extend(SETTINGS.iter().map(|(name, words, page)| {
        let e = Entry::new((*name).to_owned(), PathBuf::from(format!("ms-settings:{page}")), Source::Setting);
        Entry { lower: format!("{} {words}", e.lower), ..e }
    }));
    all.sort_by(|a, b| a.lower.cmp(&b.lower));
    all
}

/// Name, other words it is found by, and the page.
const SETTINGS: [(&str, &str, &str); 44] = [
    ("Display settings", "screen resolution brightness scale monitor hdr", "display"),
    ("Night light", "blue light", "nightlight"),
    ("Graphics settings", "gpu", "display-advancedgraphics"),
    ("Sound settings", "audio volume output input microphone speaker", "sound"),
    ("Notifications settings", "do not disturb", "notifications"),
    ("Power and battery", "sleep screen timeout energy", "powersleep"),
    ("Storage settings", "disk space storage sense cleanup", "storagesense"),
    ("Multitasking", "snap virtual desktops", "multitasking"),
    ("Remote Desktop settings", "rdp", "remotedesktop"),
    ("About this PC", "system info specs device name windows version", "about"),
    ("Clipboard settings", "clipboard history sync", "clipboard"),
    ("Bluetooth and devices", "pair headset", "bluetooth"),
    ("Printers and scanners", "print", "printers"),
    ("Mouse settings", "pointer speed scroll", "mousetouchpad"),
    ("Touchpad settings", "gestures", "devices-touchpad"),
    ("Typing settings", "keyboard autocorrect", "typing"),
    ("AutoPlay", "usb", "autoplay"),
    ("Network and internet", "ethernet", "network-status"),
    ("Wi-Fi settings", "wifi wireless", "network-wifi"),
    ("VPN settings", "", "network-vpn"),
    ("Mobile hotspot", "tethering", "network-mobilehotspot"),
    ("Airplane mode", "flight", "network-airplanemode"),
    ("Proxy settings", "", "network-proxy"),
    ("Personalization", "theme", "personalization"),
    ("Background settings", "wallpaper desktop picture", "personalization-background"),
    ("Colors settings", "dark mode light mode accent transparency", "colors"),
    ("Lock screen settings", "", "lockscreen"),
    ("Themes settings", "", "themes"),
    ("Fonts settings", "", "fonts"),
    ("Installed apps", "uninstall add or remove programs", "appsfeatures"),
    ("Default apps", "default browser file types", "defaultapps"),
    ("Startup apps", "autostart", "startupapps"),
    ("Your info", "account picture", "yourinfo"),
    ("Sign-in options", "password pin fingerprint windows hello", "signinoptions"),
    ("Date and time", "clock timezone time zone", "dateandtime"),
    ("Language and region", "keyboard layout locale format", "regionlanguage"),
    ("Game Mode", "gaming", "gaming-gamemode"),
    ("Accessibility settings", "ease of access magnifier narrator", "easeofaccess"),
    ("Text size", "bigger font", "easeofaccess-display"),
    ("Privacy and security", "permissions", "privacy"),
    ("Camera privacy", "webcam", "privacy-webcam"),
    ("Microphone privacy", "mic", "privacy-microphone"),
    ("Windows Update", "check for updates", "windowsupdate"),
    ("Recovery", "reset this pc", "recovery"),
];

fn walk(dir: &Path, depth: u32, apps: bool, out: &mut Vec<Entry>) {
    const CAP: usize = 60_000;
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        if out.len() >= CAP {
            return;
        }
        let path = e.path();
        let fname = e.file_name().to_string_lossy().into_owned();
        if fname.starts_with('.') || fname == "node_modules" || fname == "target" {
            continue;
        }
        // file_type() comes free with the directory listing; is_dir() on the path costs a stat per entry
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            if depth > 0 {
                walk(&path, depth - 1, apps, out);
            }
            continue;
        }
        let ext = path.extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default();
        if apps && !matches!(ext.as_str(), "lnk" | "exe" | "url") {
            continue;
        }
        let name = if apps { path.file_stem().unwrap_or_default().to_string_lossy().into_owned() } else { fname };
        out.push(Entry::new(name, path, if apps { Source::Shortcut } else { Source::File }));
    }
}

/// How well the name fits; the steps are further apart than what use can add, except between beginnings and word starts.
const EXACT: f32 = 1100.0;
const BEGINS: f32 = 800.0;
const WORDS: f32 = 600.0;
const INITIALS: f32 = 500.0;
const INSIDE: f32 = 300.0;
const TYPO: f32 = 250.0;

/// Whether a word of `text` begins with `part`.
fn word_starts(text: &str, part: &str) -> bool {
    text.match_indices(part).any(|(i, _)| !text[..i].ends_with(char::is_alphanumeric))
}

/// "vsc" for Visual Studio Code.
fn has_initials(text: &str, q: &str) -> bool {
    let mut words = text.split(|c: char| !c.is_alphanumeric()).filter_map(|w| w.chars().next());
    q.chars().count() >= 2 && q.chars().all(|c| words.next() == Some(c))
}

/// One letter wrong, missing, extra, or two swapped.
fn one_slip(a: &[char], b: &[char]) -> bool {
    let i = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let (a, b) = (&a[i..], &b[i..]);
    let rest = |s: &[char], from: usize| s.get(from..).map(<[char]>::to_vec);
    let same = |x: Option<Vec<char>>, y: Option<Vec<char>>| x.is_some() && x == y;
    a == b
        || same(rest(a, 1), rest(b, 1))
        || same(rest(a, 0), rest(b, 1))
        || same(rest(a, 1), rest(b, 0))
        || a.len() >= 2 && b.len() >= 2 && a[0] == b[1] && a[1] == b[0] && a[2..] == b[2..]
}

/// "spotfy" and "chrmoe" still find their app. Short or several words are left alone: too much would match.
fn mistyped(text: &str, q: &str) -> bool {
    let q: Vec<char> = q.chars().collect();
    if q.len() < 4 || q.contains(&' ') {
        return false;
    }
    text.split(|c: char| !c.is_alphanumeric()).any(|word| {
        let word: Vec<char> = word.chars().collect();
        // the first letter is rarely the wrong one, and insisting on it keeps the noise out
        word.first() == q.first() && (q.len() - 1..=q.len() + 1).any(|n| word.get(..n).is_some_and(|start| one_slip(start, &q)))
    })
}

/// `q` in lower case. None when it does not match at all.
fn fit(e: &Entry, q: &str) -> Option<f32> {
    let app = e.source != Source::File;
    let base = if e.lower == q {
        EXACT
    } else if e.lower.starts_with(q) {
        BEGINS
    } else if q.split_whitespace().all(|part| e.lower.contains(part)) {
        if q.split_whitespace().all(|part| word_starts(&e.lower, part)) { WORDS } else { INSIDE }
    } else if app && has_initials(&e.lower, q) {
        INITIALS
    } else if app && mistyped(&e.lower, q) {
        TYPO
    } else {
        return None;
    };
    Some(match e.source {
        Source::App => base,
        Source::Setting => base - 90.0,
        Source::Shortcut => base - 150.0,
        // even a file with exactly this name comes after the apps that have a word beginning with it
        Source::File => base / 2.0 - 10.0,
    })
}

/// The best first: how well the name fits plus how much it is used, then the shorter name.
fn rank<'a>(entries: impl Iterator<Item = &'a Entry>, q: &str, store: &Store, now: i64) -> Vec<(f32, &'a Entry)> {
    let mut found: Vec<(f32, &Entry)> = entries
        .filter_map(|e| {
            let used = |e: &Entry| if e.source == Source::File { 0.0 } else { store.boost(&start::key(&e.path), now) };
            fit(e, q).map(|score| (score + used(e), e))
        })
        .collect();
    found.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.name.len().cmp(&b.1.name.len())).then_with(|| a.1.lower.cmp(&b.1.lower)));
    found.dedup_by(|a, b| a.1.lower == b.1.lower && a.1.source == b.1.source);
    found
}

/// What the search answers from besides the index.
#[derive(Clone, Default, PartialEq)]
pub struct Extras {
    /// The keep-awake state, so its row can offer to turn it off.
    pub awake: bool,
    pub reminders: Vec<crate::reminders::Reminder>,
    /// The copied texts, newest first.
    pub clips: Vec<String>,
}

/// At most `limit` rows and the web one.
pub fn search(index: &Index, query: &str, extras: &Extras, store: &Store, limit: usize) -> Vec<Hit> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let mut hits = Vec::new();
    if let Some(v) = calc(&q) {
        hits.push(Hit { action: None, kind: Kind::Calc, title: fmt_num(v), detail: format!("{query} ="), path: PathBuf::new() });
    }
    if let Some((title, detail)) = crate::actions::convert(query)
        .or_else(|| crate::worldtime::answer(query))
        .or_else(|| crate::currency::answer(query))
        .or_else(|| crate::color::answer(query))
    {
        hits.push(Hit { action: None, kind: Kind::Calc, title, detail, path: PathBuf::new() });
    }
    // "clip" lists the last texts, "clip invoice" those with the word
    let clip_rest = ["clipboard", "clip"].iter().find_map(|k| q.strip_prefix(k).filter(|r| r.is_empty() || r.starts_with(' '))).map(str::trim);
    if let Some(rest) = clip_rest {
        for text in extras.clips.iter().filter(|t| rest.is_empty() || crate::clipboard::matches(t, rest)).take(5) {
            let action = Some(crate::actions::Action::CopyText(text.clone()));
            hits.push(Hit {
                action,
                kind: Kind::Action,
                title: crate::clipboard::preview(text, 80),
                detail: "Clipboard history \u{b7} Enter copies it again".to_owned(),
                path: PathBuf::new(),
            });
        }
    }
    let actions: Vec<Hit> = crate::actions::suggest(query, extras.awake, &extras.reminders)
        .into_iter()
        .map(|s| Hit { action: Some(s.action), kind: Kind::Action, title: s.title, detail: s.detail, path: PathBuf::new() })
        .collect();
    let (apps, files) = {
        let lists = index.lists();
        (lists.apps.clone(), lists.files.clone())
    };
    let ranked = rank(apps.iter().chain(files.iter()), &q, store, chrono::Local::now().timestamp());
    let room = limit.saturating_sub(hits.len() + actions.len());
    // "not" is more likely the beginning of Notepad than of the notes action
    let before = if crate::actions::half_typed(query) { ranked.iter().take_while(|(score, _)| *score >= WORDS).count().min(room) } else { 0 };
    let mut found = ranked.into_iter().take(room).map(|(_, e)| e.hit());
    hits.extend(found.by_ref().take(before));
    hits.extend(actions);
    hits.extend(found);
    hits.push(web_hit(query.trim()));
    hits
}

/// Opens the text when it is a link, otherwise searches the web for it.
fn web_hit(q: &str) -> Hit {
    let direct = q.starts_with("http://") || q.starts_with("https://") || q.starts_with("www.");
    let (title, detail, url) = if direct {
        let url = if q.starts_with("www.") { format!("https://{q}") } else { q.to_owned() };
        (format!("Open {q}"), "Default browser".to_owned(), url)
    } else {
        (format!("Search the web for \"{q}\""), "DuckDuckGo, private window".to_owned(), format!("{SEARCH}{}", url_encode(q)))
    };
    Hit { action: None, kind: Kind::Web, title, detail, path: PathBuf::from(url) }
}

const SEARCH: &str = "https://duckduckgo.com/?q=";

/// The switch that makes a browser open a private window, by its program name.
fn private_flag(exe: &Path) -> Option<&'static str> {
    Some(match exe.file_stem()?.to_str()?.to_ascii_lowercase().as_str() {
        "firefox" | "zen" | "librewolf" | "waterfox" | "floorp" => "-private-window",
        "chrome" | "brave" | "vivaldi" | "chromium" | "thorium" => "--incognito",
        "msedge" => "--inprivate",
        "opera" => "--private",
        _ => return None,
    })
}

/// The program Windows opens https links with.
fn default_browser() -> Option<PathBuf> {
    use windows::Win32::UI::Shell::{ASSOCF_NONE, ASSOCSTR_EXECUTABLE, AssocQueryStringW};
    use windows::core::{PWSTR, w};
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: the buffer and its length are live for the call.
    unsafe { AssocQueryStringW(ASSOCF_NONE, ASSOCSTR_EXECUTABLE, w!("https"), None, Some(PWSTR(buf.as_mut_ptr())), &mut len) }.ok().ok()?;
    Some(PathBuf::from(String::from_utf16_lossy(&buf[..(len as usize).saturating_sub(1)])))
}

/// Opens a web search in a private window. False when the browser has no known switch for one.
fn open_private(url: &str) -> bool {
    let Some(exe) = default_browser() else { return false };
    // the address is percent-encoded, so it holds no quote or space
    private_flag(&exe).is_some_and(|flag| crate::platform::open_unelevated(exe.as_os_str(), &format!("{flag} \"{url}\"")))
}

fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Starts an app, a settings page, a file or a link; what apps are opened is remembered for the order of the next search.
pub fn open(hit: &Hit) {
    if matches!(hit.kind, Kind::App | Kind::Setting) {
        note_use(&hit.path);
    }
    launch(&hit.path);
}

pub fn note_use(path: &Path) {
    let key = start::key(path);
    start::change(|s| s.note_use(&key, chrono::Local::now().timestamp()));
}

/// Without administrator rights, on its own thread: the call pumps window messages, which must not happen mid-frame.
pub fn launch(path: &Path) {
    let target = path.as_os_str().to_owned();
    std::thread::spawn(move || {
        let private = target.to_str().is_some_and(|t| t.starts_with(SEARCH) && open_private(t));
        if !private {
            crate::platform::open_unelevated(&target, "");
        }
    });
}

fn fmt_num(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 { format!("{v:.0}") } else { format!("{v:.8}").trim_end_matches('0').trim_end_matches('.').to_owned() }
}

/// Needs an operator or parenthesis, so "42" alone is not a result.
pub fn calc(s: &str) -> Option<f64> {
    if !s.contains(['+', '-', '*', '/', '^', '(', '%']) {
        return None;
    }
    let chars: Vec<char> = s.chars().filter(|c| !c.is_whitespace()).collect();
    let mut p = Parser { c: &chars, i: 0 };
    let v = p.expr()?;
    (p.i == chars.len() && v.is_finite()).then_some(v)
}

struct Parser<'a> {
    c: &'a [char],
    i: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.c.get(self.i).copied()
    }

    fn expr(&mut self) -> Option<f64> {
        let mut v = self.term()?;
        while let Some(op @ ('+' | '-')) = self.peek() {
            self.i += 1;
            let r = self.term()?;
            if op == '+' { v += r } else { v -= r }
        }
        Some(v)
    }

    fn term(&mut self) -> Option<f64> {
        let mut v = self.power()?;
        while let Some(op @ ('*' | '/' | '%')) = self.peek() {
            self.i += 1;
            let r = self.power()?;
            match op {
                '*' => v *= r,
                '/' => v /= r,
                _ => v %= r,
            }
        }
        Some(v)
    }

    fn power(&mut self) -> Option<f64> {
        let b = self.unary()?;
        if self.peek() == Some('^') {
            self.i += 1;
            return Some(b.powf(self.power()?));
        }
        Some(b)
    }

    fn unary(&mut self) -> Option<f64> {
        match self.peek()? {
            '-' => {
                self.i += 1;
                Some(-self.unary()?)
            }
            '+' => {
                self.i += 1;
                self.unary()
            }
            '(' => {
                self.i += 1;
                let v = self.expr()?;
                (self.peek()? == ')').then(|| self.i += 1)?;
                Some(v)
            }
            _ => {
                let start = self.i;
                while self.peek().is_some_and(|c| c.is_ascii_digit() || c == '.') {
                    self.i += 1;
                }
                self.c[start..self.i].iter().collect::<String>().parse().ok()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str) -> Entry {
        Entry::new(name.to_owned(), PathBuf::from(format!("{APPS_FOLDER}{name}")), Source::App)
    }

    fn file(name: &str) -> Entry {
        Entry::new(name.to_owned(), PathBuf::from(format!(r"C:\Docs\{name}")), Source::File)
    }

    fn order(entries: &[Entry], q: &str, store: &Store) -> Vec<String> {
        rank(entries.iter(), q, store, 1000).into_iter().map(|(_, e)| e.name.clone()).collect()
    }

    fn used(name: &str, times: usize) -> Store {
        let mut s = Store::default();
        (0..times).for_each(|_| s.note_use(&start::key(&app(name).path), 1000));
        s
    }

    #[test]
    fn one_slip_of_the_fingers_still_finds_the_app() {
        for (name, q) in [("spotify", "spotfy"), ("google chrome", "chrmoe"), ("discord", "discrod"), ("notepad", "notpad"), ("steam", "stean")] {
            assert!(mistyped(name, q), "{q} for {name}");
        }
        assert!(!mistyped("spotify", "sptfy"), "two slips");
        assert!(!mistyped("steam", "teams"), "another first letter");
        assert!(!mistyped("paint", "pan"), "too short to guess");
    }

    #[test]
    fn apps_whose_name_or_word_begins_with_the_text_come_first() {
        let all = [file("code.txt"), app("Barcode Maker"), app("Visual Studio Code"), app("Codeblocks"), app("Code"), file("my code.md"), app("Paint")];
        assert_eq!(order(&all, "code", &Store::default()), ["Code", "Codeblocks", "Visual Studio Code", "code.txt", "Barcode Maker", "my code.md"]);
        assert_eq!(order(&all, "vsc", &Store::default()), ["Visual Studio Code"]);
        assert_eq!(order(&all, "code visual", &Store::default()), ["Visual Studio Code"], "words in any order");
        assert_eq!(order(&all, "studio c", &Store::default()), ["Visual Studio Code"]);
        assert!(order(&all, "zzz", &Store::default()).is_empty());
    }

    #[test]
    fn what_is_used_often_rises_but_not_above_a_better_kind_of_match() {
        let all = [app("Calculator"), app("Calendar"), app("Camera"), app("Visual Studio Code"), app("Discord")];
        assert_eq!(order(&all, "c", &Store::default())[..2], ["Camera", "Calendar"], "unused: the shorter name");
        assert_eq!(order(&all, "c", &used("Calculator", 1))[0], "Calculator");
        assert_eq!(order(&all, "c", &used("Visual Studio Code", 40))[0], "Visual Studio Code", "a word start may pass a beginning");
        assert_eq!(order(&all, "c", &used("Discord", 1000)).last().unwrap(), "Discord", "letters inside a word never do");
        let exact = [app("Code"), app("Code Insiders")];
        assert_eq!(order(&exact, "code", &used("Code Insiders", 1000))[0], "Code", "the whole name always wins");
    }

    #[test]
    fn an_unlisted_shortcut_comes_after_the_app_and_a_setting_is_found_by_other_words() {
        let mut all = read_settings_only();
        all.extend([app("Foo"), Entry { source: Source::Shortcut, ..app("Foo Uninstaller") }, app("Foo Player")]);
        assert_eq!(order(&all, "foo", &Store::default()), ["Foo", "Foo Player", "Foo Uninstaller"]);
        assert_eq!(order(&all, "wallpaper", &Store::default()), ["Background settings"]);
        assert_eq!(order(&all, "wifi", &Store::default()), ["Wi-Fi settings"]);
        assert_eq!(order(&all, "display", &Store::default())[0], "Display settings");
    }

    fn read_settings_only() -> Vec<Entry> {
        SETTINGS
            .iter()
            .map(|(n, w, p)| Entry { lower: format!("{} {w}", n.to_lowercase()), ..Entry::new((*n).to_owned(), p.into(), Source::Setting) })
            .collect()
    }

    #[test]
    fn a_half_typed_action_waits_behind_the_app_and_a_full_one_does_not() {
        let index = Index::default();
        index.lists().apps = Arc::new(vec![app("Notepad"), app("Notion"), app("Sleep Tracker")]);
        let titles = |q: &str| search(&index, q, &Extras::default(), &Store::default(), 5).into_iter().map(|h| h.title).collect::<Vec<_>>();
        assert_eq!(titles("not")[..3], ["Notion", "Notepad", "Open notes"]);
        assert_eq!(titles("sleep")[..2], ["Sleep", "Sleep Tracker"]);
        assert_eq!(titles("shu")[0], "Shut down");
        assert!(titles("not").last().unwrap().starts_with("Search the web"));
        index.lists().apps = Arc::new((0..9).map(|i| app(&format!("Note {i}"))).collect());
        let many = titles("not");
        assert!(many.len() == 6 && many[4] == "Open notes", "the action keeps its place among many apps");
    }

    #[test]
    fn only_what_the_dock_can_start_is_offered_to_it() {
        let calc = app("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App");
        assert_eq!(calc.target(), Some(Target::App("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App".into())));
        let exe = Entry { exe: Some(r"C:\Apps\a.exe".into()), ..app("MSEdge") };
        assert_eq!(exe.target(), Some(Target::Exe(r"C:\Apps\a.exe".into())));
        assert_eq!(Entry { args: "--profile x".into(), ..exe }.target(), None, "the dock would drop the arguments");
        assert_eq!(app("steam://rungameid/1").target(), None);
    }

    #[test]
    fn clip_lists_the_copied_texts_and_filters_them() {
        use super::{Extras, Index, Store, search};
        let clips = ["Invoice 4821", "buy milk", "invoice paid", "kX9$mP2vQ!7z"].map(str::to_owned).to_vec();
        let extras = Extras { clips, ..Extras::default() };
        let copies = |q: &str| -> Vec<String> {
            search(&Index::default(), q, &extras, &Store::default(), 5)
                .into_iter()
                .filter(|h| matches!(h.action, Some(crate::actions::Action::CopyText(_))))
                .map(|h| h.title)
                .collect()
        };
        assert_eq!(copies("clip")[..3], ["Invoice 4821", "buy milk", "invoice paid"]);
        assert!(copies("clip")[3].starts_with("Password"), "secrets are hidden here too");
        assert!(copies("clip kx9").is_empty());
        assert_eq!(copies("clipboard INVOICE"), ["Invoice 4821", "invoice paid"]);
        assert_eq!(copies("clip zzz"), Vec::<String>::new());
        assert!(copies("clipping").is_empty(), "only the word clip itself starts it");
    }

    #[test]
    fn known_browsers_get_their_private_switch() {
        assert_eq!(private_flag(Path::new(r"C:\Program Files\Mozilla Firefox\firefox.exe")), Some("-private-window"));
        assert_eq!(private_flag(Path::new(r"C:\x\MSEdge.exe")), Some("--inprivate"));
        assert_eq!(private_flag(Path::new(r"C:\x\other.exe")), None);
    }

    #[test]
    fn web_hits() {
        assert_eq!(url_encode("a b&c/é"), "a+b%26c%2F%C3%A9");
        let s = web_hit("rust lang");
        assert!(s.kind == Kind::Web && s.path.to_string_lossy() == "https://duckduckgo.com/?q=rust+lang");
        assert_eq!(web_hit("www.example.com").path.to_string_lossy(), "https://www.example.com");
        assert_eq!(web_hit("https://a.b/c?d=1").path.to_string_lossy(), "https://a.b/c?d=1");
    }

    #[test]
    fn evaluates() {
        assert_eq!(calc("2+3*4"), Some(14.0));
        assert_eq!(calc("(2+3)*4"), Some(20.0));
        assert_eq!(calc("2^3^2"), Some(512.0));
        assert_eq!(calc("-3+5"), Some(2.0));
        assert_eq!(calc("42"), None);
        assert_eq!(calc("2+"), None);
    }
}
