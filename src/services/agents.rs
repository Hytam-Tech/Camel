//! Claude Code sessions on this PC. Claude Code writes every session as a JSON-lines transcript under
//! `~/.claude/projects/<project>/<session>.jsonl`. This reads only the end of the recently changed ones and works out
//! whether a session is working, waits for you, or is done. Nothing is installed into Claude Code and nothing leaves the PC.
//!
//! The state is a guess from the last transcript entry and how long ago the file changed: the transcript does not say
//! whether a tool is waiting for your approval or just runs for a long time.

use serde_json::Value;
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

/// Sessions untouched for longer than this are not listed.
const RECENT: u64 = 2 * 3600;
/// How much of the end of a transcript is read. One line can hold a whole file or an image, so this is generous.
const TAIL_BYTES: u64 = 256 * 1024;
/// A tool call that has been quiet this long is probably waiting for you (or runs a long job).
const TOOL_QUIET: u64 = 15;
/// A prompt or tool result with no answer yet: the model is still thinking this long.
const THINKING: u64 = 90;
const MAX_SESSIONS: usize = 5;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Status {
    Working,
    /// Probably waits for you to approve a tool.
    Waiting,
    Done,
}

#[derive(Clone, Debug)]
pub struct Session {
    pub id: String,
    pub project: String,
    /// The folder the session works in, when the transcript names one that still exists.
    pub folder: Option<PathBuf>,
    pub title: String,
    pub status: Status,
    /// Seconds since the transcript last changed.
    pub age: u64,
}

/// What the last message in a transcript says.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Last {
    /// The assistant finished its turn.
    EndTurn,
    /// The assistant called a tool that has no result yet.
    ToolUse,
    /// A prompt or a tool result: the model has to answer.
    Input,
    /// The assistant is part way through a message.
    Streaming,
    Unknown,
}

#[derive(Debug, PartialEq)]
struct Tail {
    last: Last,
    cwd: Option<String>,
    title: Option<String>,
}

/// Reads the end of a transcript: the last message, the folder the session runs in and its title.
fn parse_tail(text: &str) -> Tail {
    let (mut last, mut cwd, mut title) = (Last::Unknown, None, None);
    for line in text.lines().rev() {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        if cwd.is_none() {
            cwd = v.get("cwd").and_then(Value::as_str).map(str::to_owned);
        }
        match v.get("type").and_then(Value::as_str) {
            Some("ai-title") if title.is_none() => title = v.get("aiTitle").and_then(Value::as_str).map(str::to_owned),
            Some("last-prompt") if title.is_none() => title = v.get("lastPrompt").and_then(Value::as_str).map(str::to_owned),
            Some("assistant") if last == Last::Unknown => {
                last = match v.pointer("/message/stop_reason").and_then(Value::as_str) {
                    Some("tool_use") => Last::ToolUse,
                    Some(_) => Last::EndTurn,
                    None => Last::Streaming,
                };
            }
            Some("user") if last == Last::Unknown => last = Last::Input,
            _ => {}
        }
        if last != Last::Unknown && cwd.is_some() && title.is_some() {
            break;
        }
    }
    Tail { last, cwd, title }
}

/// `None` when the session is too old to list.
fn status(last: Last, age: u64) -> Option<Status> {
    if age > RECENT {
        return None;
    }
    Some(match last {
        Last::EndTurn | Last::Unknown => Status::Done,
        Last::ToolUse if age < TOOL_QUIET => Status::Working,
        Last::ToolUse => Status::Waiting,
        Last::Input | Last::Streaming if age < THINKING => Status::Working,
        Last::Input | Last::Streaming => Status::Done,
    })
}

/// The last folder of a path from either kind of separator: "D:\\Project\\Camel" is "Camel".
fn project_name(cwd: &str) -> String {
    cwd.trim_end_matches(['\\', '/']).rsplit(['\\', '/']).next().filter(|s| !s.is_empty()).unwrap_or("Claude Code").to_owned()
}

fn read_tail(path: &Path) -> Option<String> {
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let start = len.saturating_sub(TAIL_BYTES);
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut bytes = Vec::new();
    f.take(TAIL_BYTES).read_to_end(&mut bytes).ok()?;
    let mut text = String::from_utf8_lossy(&bytes).into_owned();
    if start > 0 {
        // the cut is in the middle of a line: drop that line
        text = text.split_once('\n').map(|(_, rest)| rest.to_owned()).unwrap_or_default();
    }
    Some(text)
}

fn projects_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join(".claude").join("projects"))
}

/// The recently changed transcripts, newest first, with the seconds since each changed.
fn recent_files(root: &Path) -> Vec<(PathBuf, u64)> {
    let now = SystemTime::now();
    let mut out = Vec::new();
    let Ok(dirs) = std::fs::read_dir(root) else { return out };
    for dir in dirs.flatten().filter(|d| d.path().is_dir()) {
        let Ok(files) = std::fs::read_dir(dir.path()) else { continue };
        for f in files.flatten() {
            let path = f.path();
            if path.extension().is_none_or(|e| e != "jsonl") {
                continue;
            }
            let age = f.metadata().and_then(|m| m.modified()).ok().and_then(|t| now.duration_since(t).ok()).map_or(u64::MAX, |d| d.as_secs());
            if age <= RECENT {
                out.push((path, age));
            }
        }
    }
    out.sort_by_key(|(_, age)| *age);
    out.truncate(MAX_SESSIONS);
    out
}

/// A parsed tail is kept until the file changes, so an idle session costs no reading.
type Cache = HashMap<PathBuf, (u64, Tail)>;

fn scan(root: &Path, cache: &mut Cache) -> Vec<Session> {
    let files = recent_files(root);
    cache.retain(|p, _| files.iter().any(|(f, _)| f == p));
    let mut sessions = Vec::new();
    for (path, age) in files {
        let size = std::fs::metadata(&path).map_or(0, |m| m.len());
        if cache.get(&path).is_none_or(|(s, _)| *s != size) {
            let Some(text) = read_tail(&path) else { continue };
            cache.insert(path.clone(), (size, parse_tail(&text)));
        }
        let Some((_, tail)) = cache.get(&path) else { continue };
        let Some(status) = status(tail.last, age) else { continue };
        let project = tail.cwd.as_deref().map_or_else(|| "Claude Code".to_owned(), project_name);
        let folder = tail.cwd.as_deref().map(PathBuf::from).filter(|p| p.is_dir());
        sessions.push(Session {
            id: path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
            title: tail.title.clone().unwrap_or_else(|| project.clone()),
            folder,
            project,
            status,
            age,
        });
    }
    sessions
}

pub struct Service {
    state: Arc<Mutex<Vec<Session>>>,
    tokens: Arc<Mutex<crate::tokens::Tokens>>,
    enabled: Arc<AtomicBool>,
    /// Claude Code is installed on this PC, so the page has something to show.
    pub installed: bool,
}

impl Service {
    pub fn spawn(enabled: bool) -> Self {
        let state = Arc::new(Mutex::new(Vec::new()));
        let tokens = Arc::new(Mutex::new(crate::tokens::Tokens::default()));
        let flag = Arc::new(AtomicBool::new(enabled));
        let root = projects_dir().filter(|d| d.is_dir());
        let installed = root.is_some();
        if let Some(root) = root {
            let (state, flag, tokens) = (state.clone(), flag.clone(), tokens.clone());
            std::thread::spawn(move || {
                let mut cache = Cache::new();
                let mut counter = crate::tokens::Counter::default();
                loop {
                    let found = if flag.load(Ordering::Relaxed) { scan(&root, &mut cache) } else { Vec::new() };
                    *state.lock().unwrap_or_else(PoisonError::into_inner) = found;
                    if flag.load(Ordering::Relaxed) {
                        *tokens.lock().unwrap_or_else(PoisonError::into_inner) = counter.today(&root, chrono::Local::now().date_naive());
                    }
                    std::thread::sleep(Duration::from_secs(2));
                }
            });
        }
        Self { state, tokens, enabled: flag, installed }
    }

    pub fn set_enabled(&self, on: bool) {
        self.enabled.store(on, Ordering::Relaxed);
    }

    /// What deserves a glance in the closed notch: a session that waits for you, else one that works.
    pub fn attention(&self) -> Option<Status> {
        let list = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        [Status::Waiting, Status::Working].into_iter().find(|w| list.iter().any(|s| s.status == *w))
    }

    /// What Claude Code used today, in tokens.
    pub fn tokens(&self) -> crate::tokens::Tokens {
        *self.tokens.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn sessions(&self) -> Vec<Session> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CWD: &str = r#"{"type":"user","cwd":"D:\\Project\\Camel","message":{"role":"user","content":"hi"}}"#;

    fn assistant(stop: &str) -> String {
        format!(r#"{{"type":"assistant","message":{{"role":"assistant","stop_reason":{stop}}}}}"#)
    }

    #[test]
    fn last_message_decides_what_the_session_is_doing() {
        for (stop, want) in [(r#""end_turn""#, Last::EndTurn), (r#""tool_use""#, Last::ToolUse), ("null", Last::Streaming)] {
            assert_eq!(parse_tail(&format!("{CWD}\n{}\n", assistant(stop))).last, want, "{stop}");
        }
        assert_eq!(parse_tail(&format!("{}\n{CWD}\n", assistant(r#""end_turn""#))).last, Last::Input);
        assert_eq!(parse_tail("").last, Last::Unknown);
    }

    #[test]
    fn lines_that_are_not_messages_are_skipped() {
        let t = parse_tail(&format!(
            "{CWD}\n{}\n{{\"type\":\"pr-link\"}}\nnot json\n{{\"type\":\"ai-title\",\"aiTitle\":\"Fix lyrics\"}}\n",
            assistant(r#""end_turn""#)
        ));
        assert_eq!((t.last, t.title.as_deref(), t.cwd.as_deref()), (Last::EndTurn, Some("Fix lyrics"), Some(r"D:\Project\Camel")));
    }

    #[test]
    fn status_follows_the_state_and_the_age() {
        assert_eq!(status(Last::EndTurn, 5), Some(Status::Done));
        assert_eq!(status(Last::ToolUse, 3), Some(Status::Working));
        assert_eq!(status(Last::ToolUse, 40), Some(Status::Waiting));
        assert_eq!(status(Last::Input, 30), Some(Status::Working));
        assert_eq!(status(Last::Input, 300), Some(Status::Done));
        assert_eq!(status(Last::ToolUse, RECENT + 1), None);
    }

    #[test]
    fn project_is_the_last_folder() {
        assert_eq!(project_name(r"D:\Project\Camel"), "Camel");
        assert_eq!(project_name("/home/me/app/"), "app");
        assert_eq!(project_name(""), "Claude Code");
    }
}
