//! Tokens Claude Code used today, from its transcripts. Cache reads are not counted: they would dominate the figure.

use chrono::{DateTime, Local, NaiveDate};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// A longer line holds an image or a whole file, and must not fill the memory.
const MAX_LINE: u64 = 8 * 1024 * 1024;

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
}

impl Tokens {
    pub fn total(self) -> u64 {
        self.input.saturating_add(self.output)
    }

    pub fn add(&mut self, t: Tokens) {
        self.input = self.input.saturating_add(t.input);
        self.output = self.output.saturating_add(t.output);
    }
}

/// Returns where the last whole line ended; one still being written is left for next time.
pub(crate) fn each_line(path: &Path, offset: u64, f: impl FnMut(&str)) -> std::io::Result<u64> {
    let mut file = std::fs::File::open(path)?;
    file.seek(SeekFrom::Start(offset))?;
    lines_from(file, offset, f)
}

fn lines_from(file: impl Read, offset: u64, mut f: impl FnMut(&str)) -> std::io::Result<u64> {
    let mut reader = BufReader::with_capacity(256 * 1024, file);
    let (mut buf, mut at, mut done, mut too_long) = (Vec::new(), offset, offset, false);
    loop {
        buf.clear();
        let n = reader.by_ref().take(MAX_LINE).read_until(b'\n', &mut buf)? as u64;
        at += n;
        if buf.last() != Some(&b'\n') {
            // the end of the file: the rest of this line may be written any moment
            if n < MAX_LINE {
                return Ok(done);
            }
            too_long = true;
            continue;
        }
        if !too_long {
            f(&String::from_utf8_lossy(&buf));
        }
        (too_long, done) = (false, at);
    }
}

/// A message is written again as it streams in, so the biggest count wins.
type Message = (NaiveDate, Tokens);

pub(crate) struct Usage {
    pub id: String,
    pub day: NaiveDate,
    pub model: Option<String>,
    pub tokens: Tokens,
}

pub(crate) fn parse_usage(line: &str) -> Option<Usage> {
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
    let input = n("input_tokens").saturating_add(n("cache_creation_input_tokens"));
    let model = v.pointer("/message/model").and_then(Value::as_str).map(str::to_owned);
    Some(Usage { id, day, model, tokens: Tokens { input, output: n("output_tokens") } })
}

#[derive(Default)]
struct File {
    /// Always the end of a whole line.
    offset: u64,
    messages: HashMap<String, Message>,
}

impl File {
    /// A file that got shorter was rewritten, so it starts again.
    fn read_new(&mut self, path: &Path) {
        let Ok(len) = std::fs::metadata(path).map(|m| m.len()) else { return };
        if len < self.offset {
            *self = File::default();
        }
        if len == self.offset {
            return;
        }
        let messages = &mut self.messages;
        let read = each_line(path, self.offset, |line| {
            if let Some(Usage { id, day, tokens: t, .. }) = parse_usage(line) {
                let entry = messages.entry(id).or_insert((day, t));
                entry.1.input = entry.1.input.max(t.input);
                entry.1.output = entry.1.output.max(t.output);
            }
        });
        // tried again next time
        self.offset = read.unwrap_or(self.offset);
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
    /// Only transcripts that changed in the last 36 hours are read.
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
        let Usage { id, tokens: t, .. } = parse_usage(&line("m1", "2026-11-24T05:00:00.000Z", 10, 200, 30)).unwrap();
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
        // only the new part is read, and the unfinished line is not lost
        let mut more = std::fs::OpenOptions::new().append(true).open(&file).unwrap();
        std::io::Write::write_all(&mut more, format!("amp\":\"{ts}\"}}\n{}\n", line("d", &ts, 2, 0, 3)).as_bytes()).unwrap();
        assert_eq!(counter.today(&dir, today), Tokens { input: 5 + 101 + 2, output: 40 + 7 + 3 });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_line_that_is_too_long_is_skipped_and_an_unfinished_one_waits() {
        let file = std::env::temp_dir().join(format!("camel-lines-{}", std::process::id()));
        std::fs::write(&file, format!("a\n{}\nb\nhalf", "x".repeat(MAX_LINE as usize + 5))).unwrap();
        let mut lines = Vec::new();
        let end = each_line(&file, 0, |l| lines.push(l.trim_end().to_owned())).unwrap();
        assert_eq!(lines, ["a", "b"]);
        assert_eq!(end, std::fs::metadata(&file).unwrap().len() - 4);
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn a_line_finished_while_it_is_read_is_not_taken_for_a_long_one() {
        /// Each read gives the next part; an empty one is the end of the file at that moment.
        struct Growing(Vec<&'static [u8]>);
        impl Read for Growing {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let part = if self.0.is_empty() { &b""[..] } else { self.0.remove(0) };
                buf[..part.len()].copy_from_slice(part);
                Ok(part.len())
            }
        }
        let mut lines = Vec::new();
        let end = lines_from(Growing(vec![b"a\nhal", b"", b"f\n"]), 10, |l| lines.push(l.to_owned())).unwrap();
        assert_eq!((lines.as_slice(), end), (["a\n".to_owned()].as_slice(), 12), "the half line is left for next time");
    }

    #[test]
    fn numbers_are_shortened() {
        assert_eq!([compact(950), compact(12_340), compact(1_250_000)], ["950", "12.3K", "1.2M"]);
    }
}
