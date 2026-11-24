//! Plugins: small Rhai scripts that add things to the notch without changing Camel. A plugin is a folder under
//! `%APPDATA%\Camel\plugins\<name>` with a `plugin.json` and a `main.rhai`.
//!
//! The script can only do what the functions below let it. It has no access to files, processes, the clipboard or the
//! registry, it cannot import other scripts, and it runs under a limit on how much work one call may do. The one outside
//! thing it can reach is the network, and only the hosts that `plugin.json` lists, over https.
//!
//! ```text
//! plugin.json  {"name": "Sun", "description": "...", "hosts": ["api.example.com"], "interval": 60, "config": {"city": "Oslo"}}
//! main.rhai    fn tick() { pill("hello"); rows([["Label", "value"]]); toast("Title", "Body"); }
//! ```
//!
//! `tick()` runs when the plugin loads and then every `interval` seconds (at least 5). Functions the script can call:
//! `http_get(url)`, `json(text)`, `now()`, `pill(text)`, `rows([[label, value], ...])`, `toast(title, body)`,
//! `store_get(key)` and `store_set(key, value)`. `config` holds the `config` object of `plugin.json`.

use rhai::{AST, Array, Dynamic, Engine, EvalAltResult, Map, Scope};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

const MAX_SCRIPT: u64 = 64 * 1024;
const MAX_BODY: u64 = 1024 * 1024;
const MIN_INTERVAL: u64 = 5;
/// The most work one call of the script may do, counted in operations of the interpreter.
const MAX_OPS: u64 = 1_000_000;
/// At most one toast per plugin in this many seconds, so a loop in a script cannot flood the screen.
const TOAST_GAP: Duration = Duration::from_secs(5);

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Manifest {
    pub name: String,
    pub description: String,
    /// The hosts `http_get` may reach, exactly as written in the address ("api.example.com").
    pub hosts: Vec<String>,
    /// Seconds between two runs of `tick()`.
    pub interval: u64,
    pub config: serde_json::Value,
}

impl Default for Manifest {
    fn default() -> Self {
        Self { name: String::new(), description: String::new(), hosts: Vec::new(), interval: 60, config: serde_json::Value::Null }
    }
}

/// What a plugin shows. Written by the script's thread and read by the UI.
#[derive(Default, Clone, Debug)]
pub struct View {
    pub name: String,
    pub description: String,
    pub hosts: Vec<String>,
    pub rows: Vec<(String, String)>,
    pub pill: String,
    /// What went wrong the last time the script ran, if it did.
    pub error: Option<String>,
}

#[derive(Default)]
struct Shared {
    view: View,
    toasts: Vec<(String, String)>,
}

type State = Arc<Mutex<Shared>>;

fn lock(s: &State) -> std::sync::MutexGuard<'_, Shared> {
    s.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether `url` may be fetched: https, and a host that is on the list. A user name in the address ("a@b") is refused,
/// because it changes which host the address really goes to.
pub fn host_allowed(url: &str, hosts: &[String]) -> Result<(), String> {
    let rest = url.strip_prefix("https://").ok_or("Only https addresses are allowed")?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.contains('@') {
        return Err("An address with a user name is not allowed".into());
    }
    let host = authority.rsplit_once(':').map_or(authority, |(h, port)| if port.chars().all(|c| c.is_ascii_digit()) { h } else { authority });
    if hosts.iter().any(|h| h.eq_ignore_ascii_case(host)) { Ok(()) } else { Err(format!("{host} is not in the hosts of this plugin")) }
}

/// Where a redirect to `location` leads from `current`: an absolute https address, or a path on the same host.
fn next_url(current: &str, location: &str) -> Option<String> {
    if location.starts_with("https://") {
        return Some(location.to_owned());
    }
    let authority = current.strip_prefix("https://")?.split(['/', '?', '#']).next()?;
    let path = location.strip_prefix('/').filter(|p| !p.starts_with('/'))?;
    Some(format!("https://{authority}/{path}"))
}

/// A page as text. Redirects are followed by hand and every address on the way is checked against `hosts`, or a listed host
/// could send the script to any other address, a device on the local network for one.
fn fetch(url: &str, hosts: &[String]) -> Result<String, String> {
    let agent: ureq::Agent =
        ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(10))).max_redirects(0).max_redirects_will_error(false).build().into();
    let mut url = url.to_owned();
    for _ in 0..4 {
        host_allowed(&url, hosts)?;
        let mut resp = agent.get(&url).call().map_err(|e| e.to_string())?;
        if matches!(resp.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
            let location = resp.headers().get("location").and_then(|v| v.to_str().ok()).ok_or("A redirect without a place to go")?;
            url = next_url(&url, location).ok_or("A redirect that is not allowed")?;
            continue;
        }
        return resp.body_mut().with_config().limit(MAX_BODY).read_to_string().map_err(|e| e.to_string());
    }
    Err("Too many redirects".into())
}

fn to_text(d: &Dynamic) -> String {
    d.clone().into_string().unwrap_or_else(|_| d.to_string())
}

/// One plugin's interpreter, ready to run `tick()`.
struct Runner {
    engine: Engine,
    ast: AST,
    scope: Scope<'static>,
}

impl Runner {
    fn new(manifest: &Manifest, source: &str, state: &State) -> Result<Self, String> {
        let mut engine = Engine::new();
        engine.set_max_operations(MAX_OPS);
        engine.set_max_string_size(256 * 1024);
        engine.set_max_array_size(1000);
        engine.set_max_map_size(500);
        engine.set_max_call_levels(32);
        engine.set_max_expr_depths(64, 32);
        engine.disable_symbol("eval");
        engine.on_print(|_| {});
        engine.on_debug(|_, _, _| {});

        let hosts = manifest.hosts.clone();
        engine.register_fn("http_get", move |url: &str| -> Result<String, Box<EvalAltResult>> { Ok(fetch(url, &hosts)?) });

        engine.register_fn("json", |text: &str| -> Result<Dynamic, Box<EvalAltResult>> {
            let value: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
            rhai::serde::to_dynamic(value)
        });
        engine.register_fn("ics", |text: &str, from: i64, to: i64| -> Array {
            crate::ics::events(text, from, to)
                .into_iter()
                .take(200)
                .map(|e| {
                    let mut m = Map::new();
                    m.insert("summary".into(), e.summary.into());
                    m.insert("start".into(), e.start.into());
                    m.insert("end".into(), e.end.into());
                    m.insert("all_day".into(), e.all_day.into());
                    m.into()
                })
                .collect()
        });
        engine.register_fn("fmt_time", |ts: i64, fmt: &str| crate::ics::format_time(ts, fmt));
        engine.register_fn("now", || -> Map {
            use chrono::{Datelike, Local, Timelike};
            let t = Local::now();
            let mut m = Map::new();
            for (k, v) in [
                ("year", i64::from(t.year())),
                ("month", i64::from(t.month())),
                ("day", i64::from(t.day())),
                ("hour", i64::from(t.hour())),
                ("minute", i64::from(t.minute())),
                ("second", i64::from(t.second())),
                // 1 is Monday and 7 is Sunday
                ("weekday", i64::from(t.weekday().number_from_monday())),
                ("ts", t.timestamp()),
            ] {
                m.insert(k.into(), v.into());
            }
            m
        });
        let s = state.clone();
        engine.register_fn("pill", move |text: &str| lock(&s).view.pill = text.chars().take(80).collect());
        let s = state.clone();
        engine.register_fn("rows", move |list: Array| {
            lock(&s).view.rows = list
                .iter()
                .take(12)
                .map(|row| {
                    let parts = row.clone().into_array().unwrap_or_default();
                    let at = |i: usize| parts.get(i).map(|p| to_text(p).chars().take(80).collect()).unwrap_or_default();
                    if parts.is_empty() { (to_text(row).chars().take(80).collect(), String::new()) } else { (at(0), at(1)) }
                })
                .collect();
        });
        let (s, last) = (state.clone(), Arc::new(Mutex::new(None::<Instant>)));
        engine.register_fn("toast", move |title: &str, body: &str| {
            let mut last = last.lock().unwrap_or_else(PoisonError::into_inner);
            if last.is_some_and(|t| t.elapsed() < TOAST_GAP) {
                return;
            }
            *last = Some(Instant::now());
            lock(&s).toasts.push((title.chars().take(40).collect(), body.chars().take(60).collect()));
        });
        let store: Arc<Mutex<HashMap<String, Dynamic>>> = Arc::default();
        let kept = store.clone();
        engine.register_fn("store_get", move |key: &str| -> Dynamic {
            kept.lock().unwrap_or_else(PoisonError::into_inner).get(key).cloned().unwrap_or(Dynamic::UNIT)
        });
        engine.register_fn("store_set", move |key: &str, value: Dynamic| {
            let mut map = store.lock().unwrap_or_else(PoisonError::into_inner);
            if map.len() < 100 || map.contains_key(key) {
                map.insert(key.to_owned(), value);
            }
        });

        let ast = engine.compile(source).map_err(|e| e.to_string())?;
        let mut scope = Scope::new();
        scope.push_constant("config", rhai::serde::to_dynamic(&manifest.config).unwrap_or(Dynamic::UNIT));
        Ok(Self { engine, ast, scope })
    }

    fn tick(&mut self) -> Result<(), String> {
        self.engine.call_fn::<Dynamic>(&mut self.scope, &self.ast, "tick", ()).map(|_| ()).map_err(|e| e.to_string())
    }
}

/// The manifest and script of a plugin folder.
fn read_plugin(dir: &Path) -> Result<(Manifest, String), String> {
    let text = std::fs::read_to_string(dir.join("plugin.json")).map_err(|e| format!("plugin.json: {e}"))?;
    let mut manifest: Manifest = serde_json::from_str(&text).map_err(|e| format!("plugin.json: {e}"))?;
    if manifest.name.trim().is_empty() {
        manifest.name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    }
    manifest.interval = manifest.interval.max(MIN_INTERVAL);
    let script = dir.join("main.rhai");
    if std::fs::metadata(&script).map_err(|e| format!("main.rhai: {e}"))?.len() > MAX_SCRIPT {
        return Err("main.rhai is bigger than 64 KB".into());
    }
    Ok((manifest, std::fs::read_to_string(&script).map_err(|e| format!("main.rhai: {e}"))?))
}

pub fn plugins_dir() -> Option<PathBuf> {
    crate::settings::data_dir().map(|d| d.join("plugins"))
}

pub struct Service {
    plugins: Vec<State>,
    enabled: Arc<AtomicBool>,
}

impl Service {
    /// Loads every plugin folder and starts one thread for each. A folder that cannot be loaded still shows up, with the reason.
    pub fn spawn(enabled: bool) -> Self {
        let flag = Arc::new(AtomicBool::new(enabled));
        let mut plugins = Vec::new();
        let mut dirs: Vec<PathBuf> =
            plugins_dir().and_then(|d| std::fs::read_dir(d).ok()).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        dirs.sort();
        for dir in dirs {
            let state: State = Arc::default();
            lock(&state).view.name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            plugins.push(state.clone());
            let flag = flag.clone();
            std::thread::spawn(move || {
                let (manifest, source) = match read_plugin(&dir) {
                    Ok(p) => p,
                    Err(e) => {
                        lock(&state).view.error = Some(e);
                        return;
                    }
                };
                {
                    let mut s = lock(&state);
                    s.view.name.clone_from(&manifest.name);
                    s.view.description.clone_from(&manifest.description);
                    s.view.hosts.clone_from(&manifest.hosts);
                }
                let mut runner = match Runner::new(&manifest, &source, &state) {
                    Ok(r) => r,
                    Err(e) => {
                        lock(&state).view.error = Some(e);
                        return;
                    }
                };
                loop {
                    if flag.load(Ordering::Relaxed) {
                        let result = runner.tick();
                        lock(&state).view.error = result.err();
                    }
                    for _ in 0..manifest.interval {
                        std::thread::sleep(Duration::from_secs(1));
                    }
                }
            });
        }
        Self { plugins, enabled: flag }
    }

    pub fn set_enabled(&self, on: bool) {
        self.enabled.store(on, Ordering::Relaxed);
    }

    pub fn views(&self) -> Vec<View> {
        self.plugins.iter().map(|p| lock(p).view.clone()).collect()
    }

    /// The first text a plugin wants in the closed notch.
    pub fn pill(&self) -> Option<String> {
        if !self.enabled.load(Ordering::Relaxed) {
            return None;
        }
        self.plugins.iter().map(|p| lock(p).view.pill.clone()).find(|t| !t.trim().is_empty())
    }

    /// The (title, body) of the toasts the plugins asked for since the last call.
    pub fn take_toasts(&self) -> Vec<(String, String)> {
        self.plugins.iter().flat_map(|p| std::mem::take(&mut lock(p).toasts)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(manifest: &Manifest, script: &str) -> (State, Result<(), String>) {
        let state: State = Arc::default();
        let mut runner = Runner::new(manifest, script, &state).unwrap();
        let result = runner.tick();
        (state, result)
    }

    #[test]
    fn only_https_addresses_of_listed_hosts_are_allowed() {
        let hosts = vec!["api.example.com".to_owned()];
        assert!(host_allowed("https://api.example.com/v1?a=b", &hosts).is_ok());
        assert!(host_allowed("https://API.example.com:443/x", &hosts).is_ok());
        for bad in [
            "http://api.example.com/",
            "https://evil.com/",
            "https://api.example.com.evil.com/",
            "https://api.example.com@evil.com/",
            "https://evil.com#api.example.com",
            "https://sub.api.example.com/",
            "file:///c:/windows/win.ini",
            "api.example.com",
        ] {
            assert!(host_allowed(bad, &hosts).is_err(), "{bad}");
        }
        assert!(host_allowed("https://api.example.com/", &[]).is_err());
    }

    #[test]
    fn a_redirect_may_only_stay_on_the_host_or_name_a_full_https_address() {
        assert_eq!(next_url("https://a.com/x?y=1", "/new/page").as_deref(), Some("https://a.com/new/page"));
        assert_eq!(next_url("https://a.com/x", "https://b.com/z").as_deref(), Some("https://b.com/z"));
        for bad in ["//evil.com/x", "http://evil.com/", "relative/path", "file:///c:/x", ""] {
            assert_eq!(next_url("https://a.com/x", bad), None, "{bad}");
        }
        // the address a redirect leads to is checked again against the hosts
        let hosts = vec!["a.com".to_owned()];
        assert!(host_allowed(&next_url("https://a.com/x", "https://192.168.0.1/admin").unwrap(), &hosts).is_err());
        assert!(host_allowed(&next_url("https://a.com/x", "/ok").unwrap(), &hosts).is_ok());
    }

    #[test]
    fn a_manifest_has_defaults_and_a_floor_for_the_interval() {
        let m: Manifest = serde_json::from_str(r#"{"name":"Sun","hosts":["a.b"],"config":{"city":"Oslo"}}"#).unwrap();
        assert_eq!((m.name.as_str(), m.interval, m.hosts.len()), ("Sun", 60, 1));
        let dir = std::env::temp_dir().join(format!("camel-plugin-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("plugin.json"), r#"{"interval":1}"#).unwrap();
        std::fs::write(dir.join("main.rhai"), "fn tick() {}").unwrap();
        let (m, _) = read_plugin(&dir).unwrap();
        assert_eq!(m.interval, MIN_INTERVAL);
        assert!(!m.name.is_empty(), "the folder name stands in for a missing name");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_script_can_set_the_pill_the_rows_and_keep_state() {
        let m = Manifest { config: serde_json::json!({"city": "Oslo"}), ..Manifest::default() };
        let (state, result) = run(
            &m,
            r#"
            fn tick() {
                let n = store_get("n");
                if n == () { n = 0; }
                store_set("n", n + 1);
                pill("hi " + config.city);
                rows([["Count", n + 1], "just a line"]);
                let t = now();
                if t.year < 2000 { throw "bad clock"; }
                let v = json("{\"a\": [1, 2, 3]}");
                rows([["Sum", v.a[0] + v.a[1] + v.a[2]]]);
            }
            "#,
        );
        assert_eq!(result, Ok(()));
        let s = lock(&state);
        assert_eq!(s.view.pill, "hi Oslo");
        assert_eq!(s.view.rows, [("Sum".to_owned(), "6".to_owned())]);
    }

    #[test]
    fn a_script_can_read_a_calendar_and_format_times() {
        let (state, result) = run(
            &Manifest::default(),
            r#"
            fn tick() {
                let text = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nSUMMARY:Lunch\nDTSTART:20261124T120000\nDTEND:20261124T130000\nEND:VEVENT\nEND:VCALENDAR";
                let events = ics(text, 0, 4102444800);
                pill(events[0].summary + " " + fmt_time(events[0].start, "%H:%M") + " " + events.len());
            }
            "#,
        );
        assert_eq!(result, Ok(()));
        assert_eq!(lock(&state).view.pill, "Lunch 12:00 1");
    }

    #[test]
    fn toasts_are_limited_and_errors_are_reported() {
        let (state, result) = run(&Manifest::default(), r#"fn tick() { toast("a", "b"); toast("c", "d"); }"#);
        assert_eq!(result, Ok(()));
        assert_eq!(lock(&state).toasts.len(), 1, "the second toast came too soon");
        let (_, result) = run(&Manifest::default(), r#"fn tick() { throw "boom"; }"#);
        assert!(result.unwrap_err().contains("boom"));
    }

    #[test]
    fn a_script_cannot_loop_for_ever_read_files_import_or_reach_another_host() {
        let (_, result) = run(&Manifest::default(), "fn tick() { loop { } }");
        assert!(result.unwrap_err().to_lowercase().contains("too many operations"));
        let (_, result) = run(&Manifest::default(), r#"fn tick() { http_get("https://evil.com/"); }"#);
        assert!(result.unwrap_err().contains("not in the hosts"));
        assert!(Runner::new(&Manifest::default(), r#"import "x" as y; fn tick() {}"#, &State::default()).is_err(), "no modules");
        assert!(Runner::new(&Manifest::default(), r#"fn tick() { eval("1"); }"#, &State::default()).is_err(), "no eval");
        let (_, result) = run(&Manifest::default(), r#"fn tick() { open_file("c:/windows/win.ini"); }"#);
        assert!(result.is_err(), "there is no file function");
    }
}

#[cfg(test)]
mod example_tests {
    use super::*;

    /// Runs the prayer-times example against the real aladhan.com, so it needs the network: `cargo test -- --ignored`.
    #[test]
    #[ignore = "needs the network"]
    fn the_prayer_times_example_works_against_the_real_service() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples").join("plugins").join("prayer-times");
        let (manifest, script) = read_plugin(&dir).unwrap();
        let state: State = Arc::default();
        let mut runner = Runner::new(&manifest, &script, &state).unwrap();
        runner.tick().unwrap();
        let view = lock(&state).view.clone();
        assert_eq!(view.rows.len(), 5, "{view:?}");
        assert!(view.rows.iter().all(|(_, t)| t.len() == 5 && t.as_bytes()[2] == b':'), "{view:?}");
        assert!(view.pill.contains(" in "), "{}", view.pill);
        eprintln!("pill: {}\nrows: {:?}", view.pill, view.rows);
    }
}

#[cfg(test)]
mod calendar_example_tests {
    use super::*;

    /// Runs the calendar example on a calendar made for the occasion (the page fetch is swapped for the text).
    #[test]
    fn the_calendar_example_shows_the_next_event_and_tells_before_it_starts() {
        use chrono::{Duration as D, Local};
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples").join("plugins").join("calendar");
        let (manifest, script) = read_plugin(&dir).unwrap();
        let at = |m: i64| (Local::now() + D::minutes(m)).format("%Y%m%dT%H%M%S").to_string();
        let ics = format!(
            "BEGIN:VCALENDAR\nBEGIN:VEVENT\nSUMMARY:Standup\nDTSTART:{}\nDTEND:{}\nEND:VEVENT\nBEGIN:VEVENT\nSUMMARY:Dentist\nDTSTART:{}\nDTEND:{}\nEND:VEVENT\nEND:VCALENDAR",
            at(6),
            at(36),
            at(26 * 60),
            at(27 * 60)
        );
        // a Rhai string cannot hold a real line break, so the breaks are written as \n
        let script = script.replace("http_get(config.url)", &format!("\"{}\"", ics.replace('\n', "\\n")));
        assert!(script.contains("Standup"), "the fetch was swapped");
        let state: State = Arc::default();
        let mut runner = Runner::new(&manifest, &script, &state).unwrap();
        runner.tick().unwrap();
        let s = lock(&state);
        assert!(s.view.pill.starts_with("Standup \u{b7} in "), "{}", s.view.pill);
        assert_eq!(s.view.rows.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["Standup", "Dentist"]);
        assert_eq!(s.toasts.len(), 1, "the notice before it starts");
        assert_eq!(s.toasts[0].0, "Standup");
    }
}

#[cfg(test)]
mod redirect_tests {
    use super::*;

    /// Needs the network: `cargo test -- --ignored`.
    #[test]
    #[ignore = "needs the network"]
    fn a_redirect_to_another_host_is_refused_and_one_inside_the_host_works() {
        let hosts = vec!["httpbin.org".to_owned()];
        let err = fetch("https://httpbin.org/redirect-to?url=https%3A%2F%2Fexample.com%2F&status=302", &hosts).unwrap_err();
        assert!(err.contains("example.com") && err.contains("not in the hosts"), "{err}");
        let ok = fetch("https://httpbin.org/redirect-to?url=%2Fget&status=302", &hosts).unwrap();
        assert!(ok.contains("httpbin.org/get"), "{ok}");
    }
}
