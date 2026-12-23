//! AI tokens per day from the session files of Claude Code, Codex and Gemini CLI; only hashes and counts are stored.

use crate::tokens::{Tokens, each_line, parse_usage};
use chrono::{DateTime, Datelike, Days, Local, NaiveDate};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, UNIX_EPOCH};

const SCAN_EVERY: Duration = Duration::from_secs(60);
const SAVE_EVERY: Duration = Duration::from_secs(600);
/// Days single messages are remembered, so a resumed session that copies old ones does not count them twice.
const KEEP_MESSAGES: i32 = 40;
const KEEP_DAYS: i32 = 400;
/// A Gemini CLI chat is one JSON document that has to be read whole.
const MAX_DOCUMENT: u64 = 64 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Ai {
    Claude,
    Gpt,
    Gemini,
    Other,
}

impl Ai {
    pub const ALL: [Ai; 4] = [Ai::Claude, Ai::Gpt, Ai::Gemini, Ai::Other];

    pub fn name(self) -> &'static str {
        match self {
            Ai::Claude => "Claude",
            Ai::Gpt => "OpenAI",
            Ai::Gemini => "Gemini",
            Ai::Other => "Other",
        }
    }

    /// The tools can be pointed at another provider, so the model says more than the tool.
    fn of_model(model: &str) -> Ai {
        let m = model.to_lowercase();
        let has = |names: &[&str]| names.iter().any(|n| m.contains(n));
        let short = m.rsplit('/').next().unwrap_or_default();
        if has(&["claude", "opus", "sonnet", "haiku"]) {
            Ai::Claude
        } else if has(&["gemini"]) {
            Ai::Gemini
        } else if has(&["gpt", "codex"]) || ["o1", "o3", "o4"].iter().any(|n| short.starts_with(n)) {
            Ai::Gpt
        } else {
            Ai::Other
        }
    }
}

/// One entry per `Ai::ALL`.
pub type Day = [Tokens; 4];
pub type History = BTreeMap<NaiveDate, Day>;

pub fn day_total(day: &Day) -> u64 {
    day.iter().fold(0, |sum, t| sum.saturating_add(t.total()))
}

pub fn dominant(day: &Day) -> Option<Ai> {
    // `rev`, so that a tie goes to the first one
    Ai::ALL.into_iter().rev().filter(|ai| day[*ai as usize].total() > 0).max_by_key(|ai| day[*ai as usize].total())
}

/// The quarters of the days with any use, so one huge day does not wash out the rest.
pub fn thresholds(totals: impl Iterator<Item = u64>) -> [u64; 3] {
    let mut used: Vec<u64> = totals.filter(|t| *t > 0).collect();
    used.sort_unstable();
    [1, 2, 3].map(|q| used.get(used.len() * q / 4).copied().unwrap_or(0))
}

/// 0 for a day without use, else 1 (less) to 4 (more).
pub fn level(total: u64, thresholds: [u64; 3]) -> usize {
    if total == 0 { 0 } else { 1 + thresholds.iter().filter(|t| total >= **t).count() }
}

/// The Sunday that starts the first of `weeks` columns; the last one holds `today`.
pub fn first_day(today: NaiveDate, weeks: usize) -> NaiveDate {
    let back = today.weekday().num_days_from_sunday() as u64 + 7 * (weeks as u64 - 1);
    today.checked_sub_days(Days::new(back)).unwrap_or(today)
}

/// FNV-1a: stored hashes must stay the same between versions, which std's hasher does not promise.
fn hash(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
struct Message(i32, Ai, Tokens);

fn local_day(v: &Value) -> Option<i32> {
    Some(DateTime::parse_from_rfc3339(v.get("timestamp")?.as_str()?).ok()?.with_timezone(&Local).num_days_from_ce())
}

fn parse_claude(line: &str) -> Option<(u64, Message)> {
    let u = parse_usage(line)?;
    let ai = u.model.as_deref().map_or(Ai::Claude, Ai::of_model);
    Some((hash(&u.id), Message(u.day.num_days_from_ce(), ai, u.tokens)))
}

/// Codex names the model once per turn and repeats reports, so the running total serves as the id.
/// shortcut: a forked session that replays its parent's reports counts them again; needs a sample to tell them apart.
fn parse_codex(line: &str, file: u64, ai: &mut Ai) -> Option<(u64, Message)> {
    if !line.contains("\"token_count\"") && !line.contains("\"turn_context\"") {
        return None;
    }
    let v: Value = serde_json::from_str(line).ok()?;
    let payload = v.get("payload")?;
    if v.get("type")?.as_str()? == "turn_context" {
        *ai = payload.get("model").and_then(Value::as_str).map_or(Ai::Gpt, Ai::of_model);
        return None;
    }
    if payload.get("type")?.as_str()? != "token_count" {
        return None;
    }
    let n = |path: &str| payload.pointer(path).and_then(Value::as_u64).unwrap_or(0);
    let id = hash(&format!("{file}:{}:{}", n("/info/total_token_usage/input_tokens"), n("/info/total_token_usage/output_tokens")));
    let input = n("/info/last_token_usage/input_tokens").saturating_sub(n("/info/last_token_usage/cached_input_tokens"));
    Some((id, Message(local_day(&v)?, *ai, Tokens { input, output: n("/info/last_token_usage/output_tokens") })))
}

fn parse_gemini(v: &Value) -> Option<(u64, Message)> {
    let n = |key: &str| v.get("tokens").and_then(|t| t.get(key)).and_then(Value::as_u64).unwrap_or(0);
    let ai = v.get("model").and_then(Value::as_str).map_or(Ai::Gemini, Ai::of_model);
    let tokens = Tokens { input: n("input").saturating_sub(n("cached")), output: n("output").saturating_add(n("thoughts")) };
    Some((hash(v.get("id")?.as_str()?), Message(local_day(v)?, ai, tokens)))
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Tool {
    Claude,
    Codex,
    Gemini,
}

fn sources(home: &Path) -> [(Tool, PathBuf); 3] {
    [
        (Tool::Claude, home.join(".claude").join("projects")),
        (Tool::Codex, home.join(".codex").join("sessions")),
        (Tool::Gemini, home.join(".gemini").join("tmp")),
    ]
}

/// Links are not followed.
fn walk(tool: Tool, dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let (Ok(kind), path) = (entry.file_type(), entry.path()) else { continue };
        if kind.is_dir() && depth > 0 {
            walk(tool, &path, depth - 1, out);
        } else if kind.is_file() {
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or_default();
            // only the chats carry usage; the rest are logs of prompts
            let gemini_chat = tool == Tool::Gemini && path.components().any(|c| c.as_os_str() == "chats");
            if (tool != Tool::Gemini && ext == "jsonl") || (gemini_chat && matches!(ext, "json" | "jsonl")) {
                out.push(path);
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
struct Seen {
    size: u64,
    modified: u64,
    offset: u64,
    /// The model of the last turn (Codex).
    ai: Ai,
}

/// Messages are merged by id, so reading a file again, or a copy of it, changes nothing.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Store {
    files: HashMap<u64, Seen>,
    messages: HashMap<u64, Message>,
    /// Totals of the days before `folded`.
    days: BTreeMap<i32, Day>,
    folded: i32,
}

impl Store {
    /// None when a history is there that could not be read or set aside: it must not be written over.
    fn load(path: &Path) -> Option<Self> {
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) => return (e.kind() == std::io::ErrorKind::NotFound).then(Self::default),
        };
        serde_json::from_slice(&bytes).ok().or_else(|| std::fs::rename(path, path.with_extension("json.bak")).ok().map(|()| Self::default()))
    }

    fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        crate::settings::write_atomic(path, &serde_json::to_vec(self)?)
    }

    fn add(&mut self, (id, m): (u64, Message)) {
        if m.0 < self.folded || m.2.total() == 0 {
            return;
        }
        // a message is written again as it streams in, with a larger count
        let t = &mut self.messages.entry(id).or_insert(m).2;
        *t = Tokens { input: t.input.max(m.2.input), output: t.output.max(m.2.output) };
    }

    /// Returns whether anything was new, or `None` when `on` was switched off meanwhile.
    fn scan(&mut self, sources: &[(Tool, PathBuf)], today: i32, on: &AtomicBool) -> Option<bool> {
        let (mut present, mut changed) = (HashMap::new(), false);
        for (tool, root) in sources {
            let mut paths = Vec::new();
            walk(*tool, root, 8, &mut paths);
            for path in paths {
                if !on.load(Ordering::Relaxed) {
                    return None;
                }
                let key = hash(&path.to_string_lossy());
                let Ok(meta) = std::fs::metadata(&path) else { continue };
                let modified = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64);
                let old = self.files.get(&key).copied();
                if let Some(old) = old.filter(|s| (s.size, s.modified) == (meta.len(), modified)) {
                    present.insert(key, old);
                    continue;
                }
                // a file that got shorter was rewritten
                let mut seen = old.filter(|s| s.offset <= meta.len()).unwrap_or(Seen { size: 0, modified: 0, offset: 0, ai: Ai::Gpt });
                (seen.size, seen.modified) = (meta.len(), modified);
                if self.read(*tool, &path, key, &mut seen).is_err() {
                    // the next scan tries again
                    present.extend(old.map(|old| (key, old)));
                    continue;
                }
                present.insert(key, seen);
                changed = true;
            }
        }
        // only after every file was read: from here on, messages of older days are ignored
        changed |= self.files.len() != present.len();
        self.files = present;
        self.fold(today);
        Some(changed)
    }

    fn read(&mut self, tool: Tool, path: &Path, key: u64, seen: &mut Seen) -> std::io::Result<()> {
        if path.extension().is_some_and(|e| e == "json") {
            if seen.size <= MAX_DOCUMENT
                && let Ok(chat) = serde_json::from_slice::<Value>(&std::fs::read(path)?)
            {
                chat.get("messages").and_then(Value::as_array).into_iter().flatten().filter_map(parse_gemini).for_each(|m| self.add(m));
            }
            return Ok(());
        }
        let mut ai = seen.ai;
        seen.offset = each_line(path, seen.offset, |line| {
            let message = match tool {
                Tool::Claude => parse_claude(line),
                Tool::Codex => parse_codex(line, key, &mut ai),
                Tool::Gemini => serde_json::from_str(line).ok().as_ref().and_then(parse_gemini),
            };
            if let Some(m) = message {
                self.add(m);
            }
        })?;
        seen.ai = ai;
        Ok(())
    }

    fn fold(&mut self, today: i32) {
        self.folded = self.folded.max(today - KEEP_MESSAGES);
        for (_, m) in self.messages.extract_if(|_, m| m.0 < self.folded) {
            self.days.entry(m.0).or_default()[m.1 as usize].add(m.2);
        }
        self.days.retain(|d, _| *d >= today - KEEP_DAYS);
    }

    fn history(&self) -> History {
        let mut days = self.days.clone();
        for m in self.messages.values() {
            days.entry(m.0).or_default()[m.1 as usize].add(m.2);
        }
        days.into_iter().filter_map(|(d, t)| Some((NaiveDate::from_num_days_from_ce_opt(d)?, t))).collect()
    }
}

/// `None` until the first scan is done.
pub type Shared = Arc<Mutex<Option<Arc<History>>>>;

/// Reads nothing while `on` is not set.
pub fn spawn(on: Arc<AtomicBool>) -> Shared {
    let shared = Shared::default();
    let out = shared.clone();
    let (Some(home), Some(data)) = (std::env::var_os("USERPROFILE"), crate::settings::data_dir()) else { return shared };
    let (sources, file) = (sources(Path::new(&home)), data.join("ai-activity.json"));
    std::thread::spawn(move || {
        let publish = |store: &Store| *out.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(store.history()));
        let mut store = None;
        let (mut may_save, mut unsaved, mut saved_at) = (true, false, None::<Instant>);
        loop {
            if !on.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_secs(2));
                continue;
            }
            let store = store.get_or_insert_with(|| {
                let loaded = Store::load(&file);
                may_save = loaded.is_some();
                let store = loaded.unwrap_or_default();
                if !store.files.is_empty() {
                    publish(&store);
                }
                store
            });
            if let Some(changed) = store.scan(&sources, Local::now().num_days_from_ce(), &on) {
                publish(store);
                unsaved |= changed;
                if may_save && unsaved && saved_at.is_none_or(|t| t.elapsed() >= SAVE_EVERY) {
                    // tried again later
                    unsaved = store.save(&file).is_err();
                    saved_at = Some(Instant::now());
                }
                std::thread::sleep(SCAN_EVERY);
            }
        }
    });
    shared
}

#[cfg(test)]
mod tests {
    use super::*;

    static ON: AtomicBool = AtomicBool::new(true);

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    fn t(input: u64, output: u64) -> Tokens {
        Tokens { input, output }
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("camel-activity-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn claude_line(id: &str, ts: &str, model: &str, input: u64, output: u64) -> String {
        format!(
            r#"{{"type":"assistant","timestamp":"{ts}","message":{{"id":"{id}","model":"{model}","usage":{{"input_tokens":{input},"cache_read_input_tokens":9999,"output_tokens":{output}}}}}}}"#
        ) + "\n"
    }

    fn codex_line(total: u64, input: u64, cached: u64, output: u64) -> String {
        format!(
            r#"{{"timestamp":"2026-12-20T12:00:00Z","type":"event_msg","payload":{{"type":"token_count","info":{{"total_token_usage":{{"input_tokens":{total},"output_tokens":1}},"last_token_usage":{{"input_tokens":{input},"cached_input_tokens":{cached},"output_tokens":{output}}}}}}}}}"#
        )
    }

    #[test]
    fn the_model_decides_the_ai() {
        for (model, ai) in [
            ("claude-opus-5-5", Ai::Claude),
            ("gpt-5.5", Ai::Gpt),
            ("openrouter/o3-mini", Ai::Gpt),
            ("gemini-3-flash-preview", Ai::Gemini),
            ("oc/deepseek-v4-flash-free", Ai::Other),
            ("", Ai::Other),
        ] {
            assert_eq!(Ai::of_model(model), ai, "{model}");
        }
        assert!(Ai::ALL.iter().enumerate().all(|(i, ai)| *ai as usize == i));
    }

    #[test]
    fn a_day_takes_the_colour_of_the_ai_used_most() {
        assert_eq!(dominant(&Day::default()), None);
        assert_eq!(dominant(&[t(5, 5), t(20, 1), t(0, 0), t(0, 3)]), Some(Ai::Gpt));
        assert_eq!(dominant(&[t(5, 5), t(10, 0), t(0, 0), t(0, 0)]), Some(Ai::Claude));
    }

    #[test]
    fn levels_are_the_quarters_of_the_used_days() {
        let marks = thresholds([0, 10, 1_000_000, 20, 0, 30].into_iter());
        assert_eq!([0, 10, 20, 30, 1_000_000].map(|n| level(n, marks)), [0, 1, 2, 3, 4]);
        assert_eq!(level(7, thresholds([7].into_iter())), 4);
        assert_eq!(level(0, thresholds([].into_iter())), 0);
    }

    #[test]
    fn columns_start_on_sunday_and_the_last_one_holds_today() {
        assert_eq!(first_day(date(2026, 12, 23), 1), date(2026, 12, 20));
        assert_eq!(first_day(date(2026, 12, 20), 2), date(2026, 12, 13));
        assert_eq!(first_day(date(2026, 12, 26), 31), date(2026, 5, 24));
    }

    #[test]
    fn codex_counts_each_report_once_and_without_the_cache() {
        let mut ai = Ai::Gpt;
        let (id, m) = parse_codex(&codex_line(100, 100, 40, 7), 1, &mut ai).unwrap();
        assert_eq!((m.1, m.2), (Ai::Gpt, t(60, 7)));
        assert_eq!(m.0, DateTime::parse_from_rfc3339("2026-12-20T12:00:00Z").unwrap().with_timezone(&Local).num_days_from_ce());
        assert_eq!(parse_codex(&codex_line(100, 100, 40, 7), 1, &mut ai).unwrap().0, id);
        assert_ne!(parse_codex(&codex_line(200, 100, 40, 7), 1, &mut ai).unwrap().0, id);
        assert!(parse_codex(r#"{"type":"turn_context","payload":{"model":"local/qwen"}}"#, 1, &mut ai).is_none());
        assert_eq!(parse_codex(&codex_line(300, 1, 5, 0), 1, &mut ai).unwrap().1.1, Ai::Other);
        for bad in ["", "\"token_count\"", r#"{"type":"event_msg","payload":"token_count"}"#, r#"{"payload":{"type":"token_count","info":null},"type":"x"}"#] {
            assert!(parse_codex(bad, 1, &mut ai).is_none(), "{bad}");
        }
    }

    #[test]
    fn gemini_chats_are_read_as_a_document_or_as_lines() {
        let dir = temp("gemini");
        let chats = dir.join("project").join("chats");
        std::fs::create_dir_all(&chats).unwrap();
        let message = |id: &str| {
            format!(
                r#"{{"id":"{id}","timestamp":"2026-12-20T12:00:00Z","type":"gemini","model":"gemini-3-flash","tokens":{{"input":100,"output":5,"cached":30,"thoughts":2}}}}"#
            )
        };
        std::fs::write(chats.join("a.json"), format!(r#"{{"messages":[{},{{"type":"user","id":"u"}},7]}}"#, message("a"))).unwrap();
        std::fs::write(chats.join("b.jsonl"), format!("{}\nnot json\n", message("b"))).unwrap();
        std::fs::write(chats.join("broken.json"), "{").unwrap();
        std::fs::write(dir.join("project").join("logs.json"), format!(r#"{{"messages":[{}]}}"#, message("c"))).unwrap();
        let mut store = Store::default();
        store.scan(&[(Tool::Gemini, dir.clone())], date(2026, 12, 23).num_days_from_ce(), &ON);
        assert_eq!(store.history().into_values().collect::<Vec<_>>(), [[t(0, 0), t(0, 0), t(140, 14), t(0, 0)]]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn days_survive_deleted_files_and_copies_count_once() {
        let dir = temp("cache");
        let root = dir.join("projects");
        std::fs::create_dir_all(root.join("p").join("s").join("subagents")).unwrap();
        let sources = [(Tool::Claude, root.clone())];
        let noon = "2026-12-20T12:00:00Z";
        let day = DateTime::parse_from_rfc3339(noon).unwrap().with_timezone(&Local).date_naive();
        let today = day.num_days_from_ce();
        let first = claude_line("a", noon, "claude-x", 5, 1) + claude_line("a", noon, "claude-x", 5, 40).as_str();
        std::fs::write(root.join("p").join("1.jsonl"), &first).unwrap();
        std::fs::write(root.join("p").join("s").join("subagents").join("agent.jsonl"), claude_line("b", noon, "gpt-5", 2, 2)).unwrap();
        let mut store = Store::default();
        assert_eq!(store.scan(&sources, today, &ON), Some(true));
        assert_eq!(store.history()[&day], [t(5, 40), t(2, 2), t(0, 0), t(0, 0)]);
        assert_eq!(store.scan(&sources, today, &ON), Some(false), "nothing changed");

        // a restart, a resumed session that starts with a copy, the original deleted
        let cache = dir.join("cache.json");
        store.save(&cache).unwrap();
        assert!(!std::fs::read_to_string(&cache).unwrap().contains("projects"), "no paths in the cache");
        let mut store = Store::load(&cache).unwrap();
        std::fs::write(root.join("p").join("2.jsonl"), first + claude_line("c", noon, "claude-x", 100, 0).as_str()).unwrap();
        std::fs::remove_file(root.join("p").join("1.jsonl")).unwrap();
        assert_eq!(store.scan(&sources, today, &ON), Some(true));
        assert_eq!(store.history()[&day][0], t(105, 40));

        // much later only the total is left
        std::fs::remove_dir_all(&root).unwrap();
        store.scan(&sources, today + KEEP_MESSAGES + 1, &ON);
        assert!(store.messages.is_empty() && store.files.is_empty());
        store.add(parse_claude(&claude_line("a", noon, "claude-x", 5, 40)).unwrap());
        assert_eq!(store.history()[&day], [t(105, 40), t(2, 2), t(0, 0), t(0, 0)]);
        store.scan(&sources, today + KEEP_DAYS + 1, &ON);
        assert!(store.history().is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_history_that_cannot_be_read_is_never_written_over() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = temp("load");
        let cache = dir.join("cache.json");
        assert!(Store::load(&cache).is_some_and(|s| s.files.is_empty()), "a first start");
        std::fs::write(&cache, "{ broken").unwrap();
        let locked = std::fs::OpenOptions::new().read(true).share_mode(0).open(&cache).unwrap();
        assert!(Store::load(&cache).is_none(), "in use by another program");
        drop(locked);
        assert!(Store::load(&cache).is_some_and(|s| s.files.is_empty()));
        assert!(!cache.exists() && std::fs::read_to_string(dir.join("cache.json.bak")).unwrap() == "{ broken", "set aside");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_that_cannot_be_opened_is_read_later() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = temp("locked");
        let (file, sources) = (dir.join("a.jsonl"), [(Tool::Claude, dir.clone())]);
        let ts = "2026-12-20T12:00:00Z";
        let total = |s: &Store| s.history().values().map(day_total).sum::<u64>();
        let today = date(2026, 12, 23).num_days_from_ce();
        std::fs::write(&file, claude_line("a", ts, "claude-x", 5, 1)).unwrap();
        let lock = || std::fs::OpenOptions::new().read(true).share_mode(0).open(&file).unwrap();
        let mut store = Store::default();
        let locked = lock();
        assert_eq!((store.scan(&sources, today, &ON), total(&store)), (Some(false), 0));
        drop(locked);
        assert_eq!((store.scan(&sources, today, &ON), total(&store)), (Some(true), 6));

        std::fs::write(&file, claude_line("a", ts, "claude-x", 5, 1) + claude_line("b", ts, "claude-x", 10, 0).as_str()).unwrap();
        let locked = lock();
        assert_eq!((store.scan(&sources, today, &ON), total(&store)), (Some(false), 6));
        drop(locked);
        assert_eq!((store.scan(&sources, today, &ON), total(&store)), (Some(true), 16));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn switching_off_stops_a_scan() {
        let dir = temp("off");
        std::fs::write(dir.join("a.jsonl"), claude_line("a", "2026-12-20T12:00:00Z", "claude-x", 5, 1)).unwrap();
        let mut store = Store::default();
        assert_eq!(store.scan(&[(Tool::Claude, dir.clone())], 0, &AtomicBool::new(false)), None);
        assert!(store.messages.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Real session files, prints only counts: `cargo test real_scan -- --ignored --nocapture`
    #[test]
    #[ignore = "reads the real session files of this PC"]
    fn real_scan() {
        let dir = temp("real");
        let (cache, today) = (dir.join("cache.json"), Local::now().num_days_from_ce());
        let sources = sources(Path::new(&std::env::var_os("USERPROFILE").unwrap()));
        let mut store = Store::default();
        let start = Instant::now();
        store.scan(&sources, today, &ON);
        println!("first scan {:?}: {} files, {} messages", start.elapsed(), store.files.len(), store.messages.len());
        let start = Instant::now();
        store.save(&cache).unwrap();
        println!("save {:?}: {} bytes", start.elapsed(), std::fs::metadata(&cache).unwrap().len());
        let start = Instant::now();
        let mut store = Store::load(&cache).unwrap();
        println!("load {:?}", start.elapsed());
        let start = Instant::now();
        store.scan(&sources, today, &ON);
        println!("cached scan {:?}", start.elapsed());
        let history = store.history();
        let per_ai = Ai::ALL.map(|ai| (ai.name(), history.values().filter(|d| d[ai as usize].total() > 0).count()));
        println!("{} days with use, per AI {per_ai:?}, {} tokens", history.len(), history.values().map(day_total).sum::<u64>());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
