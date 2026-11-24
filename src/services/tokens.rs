//! How many tokens Claude Code used today, added up from the `usage` that every assistant message carries in its transcript
//! (`~/.claude/projects/*/*.jsonl`). Only what each file gained since the last look is read. Nothing leaves the PC.
//!
//! "Input" is the text that was not served from the prompt cache (new input plus cache writes); the many tokens re-read
//! from the cache are not counted, or the figure would be dominated by them. Sub-agent transcripts are not included.

use chrono::{DateTime, Local, NaiveDate};
use serde_json::Value;
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
}

/// One assistant message: the day it was written and what it used. The same message is written again as it streams in,
/// each time with a larger count, so the biggest one wins.
type Message = (NaiveDate, Tokens);

fn parse_usage(line: &str) -> Option<(String, Message)> {
    if !line.contains("\"usage\"") {
        return None;
    }
    let v: Value = serde_json::from_str(line).ok()?;
    if v.get("type")?.as_str()? != "assistant" {
        return None;
    }
    let id = v.pointer("/message/id")?.as_str()?.to_owned();
    let day = DateTime::parse_from_rfc3339(v.get("timestamp")?.as_str()?).ok()?.with_timezone(&Local).date_naive();
    let n = |key: &str| v.pointer(&format!("/message/usage/{key}")).and_then(Value::as_u64).unwrap_or(0);
    let input = n("input_tokens") + n("cache_creation_input_tokens");
    Some((id, (day, Tokens { input, output: n("output_tokens") })))
}

#[derive(Default)]
struct File {
    /// Bytes already read; always the end of a whole line.
    offset: u64,
    messages: HashMap<String, Message>,
}

impl File {
    /// Reads what was added since last time. A file that got shorter was rewritten, so it starts again.
    fn read_new(&mut self, path: &Path) {
        let Ok(mut f) = std::fs::File::open(path) else { return };
        let len = f.metadata().map_or(0, |m| m.len());
        if len < self.offset {
            *self = File::default();
        }
        if len == self.offset || f.seek(SeekFrom::Start(self.offset)).is_err() {
            return;
        }
        let mut bytes = Vec::new();
        if f.take(len - self.offset).read_to_end(&mut bytes).is_err() {
            return;
        }
        // a line still being written has no newline yet: leave it for next time
        let Some(end) = bytes.iter().rposition(|b| *b == b'\n') else { return };
        for line in String::from_utf8_lossy(&bytes[..end]).lines() {
            if let Some((id, (day, t))) = parse_usage(line) {
                let entry = self.messages.entry(id).or_insert((day, t));
                entry.1.input = entry.1.input.max(t.input);
                entry.1.output = entry.1.output.max(t.output);
            }
        }
        self.offset += end as u64 + 1;
    }

    fn on(&self, day: NaiveDate) -> Tokens {
        self.messages
            .values()
            .filter(|(d, _)| *d == day)
            .fold(Tokens::default(), |sum, (_, t)| Tokens { input: sum.input + t.input, output: sum.output + t.output })
    }
}

#[derive(Default)]
pub struct Counter {
    files: HashMap<PathBuf, File>,
}

impl Counter {
    /// The total for `day` over the transcripts under `root` that changed in the last 36 hours.
    pub fn today(&mut self, root: &Path, day: NaiveDate) -> Tokens {
        let recent = SystemTime::now() - Duration::from_secs(36 * 3600);
        let mut paths = Vec::new();
        for dir in std::fs::read_dir(root).into_iter().flatten().flatten().filter(|d| d.path().is_dir()) {
            for f in std::fs::read_dir(dir.path()).into_iter().flatten().flatten() {
                let path = f.path();
                if path.extension().is_some_and(|e| e == "jsonl") && f.metadata().and_then(|m| m.modified()).is_ok_and(|t| t >= recent) {
                    paths.push(path);
                }
            }
        }
        self.files.retain(|p, _| paths.contains(p));
        let mut sum = Tokens::default();
        for path in paths {
            let file = self.files.entry(path.clone()).or_default();
            file.read_new(&path);
            let t = file.on(day);
            sum = Tokens { input: sum.input + t.input, output: sum.output + t.output };
        }
        sum
    }
}

/// "950", "12.3K" or "1.2M".
pub fn compact(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..1_000_000 => format!("{:.1}K", n as f64 / 1e3),
        _ => format!("{:.1}M", n as f64 / 1e6),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(id: &str, ts: &str, input: u64, cache_write: u64, out: u64) -> String {
        format!(
            r#"{{"type":"assistant","timestamp":"{ts}","message":{{"id":"{id}","usage":{{"input_tokens":{input},"cache_creation_input_tokens":{cache_write},"cache_read_input_tokens":99999,"output_tokens":{out}}}}}}}"#
        )
    }

    #[test]
    fn input_counts_new_text_and_cache_writes_but_not_cache_reads() {
        let (id, (_, t)) = parse_usage(&line("m1", "2026-11-24T05:00:00.000Z", 10, 200, 30)).unwrap();
        assert_eq!((id.as_str(), t), ("m1", Tokens { input: 210, output: 30 }));
        assert!(parse_usage(r#"{"type":"user","usage":1}"#).is_none());
        assert!(parse_usage("not json with \"usage\"").is_none());
    }

    #[test]
    fn a_streamed_message_counts_once_at_its_largest_and_only_on_its_own_day() {
        let dir = std::env::temp_dir().join(format!("camel-tokens-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("proj")).unwrap();
        let file = dir.join("proj").join("s.jsonl");
        let ts = Local::now().to_rfc3339();
        let old = (Local::now() - chrono::Duration::days(3)).to_rfc3339();
        let body = [line("a", &ts, 5, 0, 10), line("a", &ts, 5, 0, 40), line("b", &ts, 1, 100, 7), line("c", &old, 1000, 0, 1000)].join("\n");
        std::fs::write(&file, format!("{body}\n{{\"type\":\"assistant\",\"timest")).unwrap(); // the last line is still being written
        let mut counter = Counter::default();
        let today = Local::now().date_naive();
        assert_eq!(counter.today(&dir, today), Tokens { input: 5 + 101, output: 40 + 7 });
        // more arrives later: only the new part is read, and the unfinished line is not lost
        let mut more = std::fs::OpenOptions::new().append(true).open(&file).unwrap();
        std::io::Write::write_all(&mut more, format!("amp\":\"{ts}\"}}\n{}\n", line("d", &ts, 2, 0, 3)).as_bytes()).unwrap();
        assert_eq!(counter.today(&dir, today), Tokens { input: 5 + 101 + 2, output: 40 + 7 + 3 });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn numbers_are_shortened() {
        assert_eq!([compact(950), compact(12_340), compact(1_250_000)], ["950", "12.3K", "1.2M"]);
    }
}
