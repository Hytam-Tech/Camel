//! Downloads in progress, seen as the partial files that browsers keep in the Downloads folder while a file arrives
//! (`.crdownload` for Chrome and Edge, `.part` for Firefox). Only the names and sizes in that folder are read. A download
//! that is done makes the partial file go away; the finished name is then reported once.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

const PARTIAL: [&str; 3] = ["crdownload", "part", "opdownload"];
/// A partial file that has not grown for this long is paused or abandoned, not "in progress".
const STALE: u64 = 8;

#[derive(Clone, Debug, PartialEq)]
pub struct Active {
    /// The name the file will have when it is done.
    pub name: String,
    pub bytes: u64,
    /// Bytes per second over the last look.
    pub speed: f64,
}

#[derive(Default)]
struct Shared {
    active: Vec<Active>,
    finished: Vec<String>,
}

/// "report.pdf.crdownload" is "report.pdf". None for a file that is not partial.
fn final_name(file: &str) -> Option<String> {
    let (stem, ext) = file.rsplit_once('.')?;
    (PARTIAL.contains(&ext.to_lowercase().as_str()) && !stem.is_empty()).then(|| stem.to_owned())
}

/// What is known between two looks: the size each partial file had.
#[derive(Default)]
struct Tracker {
    seen: HashMap<String, u64>,
}

impl Tracker {
    /// `partials` are the files now in the folder as (final name, bytes, seconds since changed). Returns who is in progress
    /// and the names of the downloads that finished since the last look; `done` says whether a finished file with that name
    /// exists, or is the newest file in the folder when the browser picked another name.
    fn step(&mut self, partials: &[(String, u64, u64)], dt: f64, done: impl Fn(&str) -> Option<String>) -> (Vec<Active>, Vec<String>) {
        let mut active = Vec::new();
        for (name, bytes, age) in partials {
            let before = self.seen.get(name).copied().unwrap_or(*bytes);
            if *age <= STALE {
                active.push(Active { name: name.clone(), bytes: *bytes, speed: bytes.saturating_sub(before) as f64 / dt.max(0.1) });
            }
        }
        let gone: Vec<String> = self.seen.keys().filter(|n| !partials.iter().any(|(p, ..)| p == *n)).cloned().collect();
        let finished = gone.iter().filter_map(|n| done(n)).collect();
        self.seen = partials.iter().map(|(n, b, _)| (n.clone(), *b)).collect();
        (active, finished)
    }
}

fn downloads_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join("Downloads")).filter(|d| d.is_dir())
}

fn list_partials(dir: &Path) -> Vec<(String, u64, u64)> {
    let now = SystemTime::now();
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    entries
        .flatten()
        .filter_map(|e| {
            let name = final_name(&e.file_name().to_string_lossy())?;
            let meta = e.metadata().ok()?;
            let age = meta.modified().ok().and_then(|t| now.duration_since(t).ok()).map_or(u64::MAX, |d| d.as_secs());
            Some((name, meta.len(), age))
        })
        .collect()
}

/// The file a finished download turned into: the expected name, or else the newest file of the last seconds.
fn finished_file(dir: &Path, expected: &str) -> Option<String> {
    if dir.join(expected).is_file() {
        return Some(expected.to_owned());
    }
    let now = SystemTime::now();
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| final_name(&e.file_name().to_string_lossy()).is_none())
        .filter_map(|e| {
            let age = e.metadata().ok()?.modified().ok().and_then(|t| now.duration_since(t).ok())?;
            (age < Duration::from_secs(15)).then(|| (age, e.file_name().to_string_lossy().into_owned()))
        })
        .min()
        .map(|(_, n)| n)
}

pub struct Service {
    shared: Arc<Mutex<Shared>>,
    enabled: Arc<AtomicBool>,
}

impl Service {
    pub fn spawn(enabled: bool) -> Self {
        let shared = Arc::new(Mutex::new(Shared::default()));
        let flag = Arc::new(AtomicBool::new(enabled));
        if let Some(dir) = downloads_dir() {
            let (shared, flag) = (shared.clone(), flag.clone());
            std::thread::spawn(move || {
                let mut tracker = Tracker::default();
                loop {
                    if flag.load(Ordering::Relaxed) {
                        let (active, finished) = tracker.step(&list_partials(&dir), 1.0, |n| finished_file(&dir, n));
                        let mut s = shared.lock().unwrap_or_else(PoisonError::into_inner);
                        s.active = active;
                        s.finished.extend(finished);
                    } else {
                        tracker = Tracker::default();
                        *shared.lock().unwrap_or_else(PoisonError::into_inner) = Shared::default();
                    }
                    std::thread::sleep(Duration::from_secs(1));
                }
            });
        }
        Self { shared, enabled: flag }
    }

    pub fn set_enabled(&self, on: bool) {
        self.enabled.store(on, Ordering::Relaxed);
    }

    /// The downloads that are arriving now.
    pub fn active(&self) -> Vec<Active> {
        self.shared.lock().unwrap_or_else(PoisonError::into_inner).active.clone()
    }

    /// The names of the downloads that finished since the last call, each reported once.
    pub fn take_finished(&self) -> Vec<String> {
        std::mem::take(&mut self.shared.lock().unwrap_or_else(PoisonError::into_inner).finished)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_names_lose_their_extension() {
        assert_eq!(final_name("report.pdf.crdownload").as_deref(), Some("report.pdf"));
        assert_eq!(final_name("a.zip.PART").as_deref(), Some("a.zip"));
        assert_eq!(final_name("report.pdf"), None);
        assert_eq!(final_name(".crdownload"), None);
    }

    #[test]
    fn a_growing_file_is_in_progress_and_its_disappearance_is_a_finished_download() {
        let mut t = Tracker::default();
        let (a, f) = t.step(&[("a.zip".into(), 1000, 0)], 1.0, |_| None);
        assert_eq!((a.len(), f.len()), (1, 0));
        let (a, f) = t.step(&[("a.zip".into(), 3500, 0)], 1.0, |_| None);
        assert_eq!(a[0].speed, 2500.0);
        assert!(f.is_empty());
        let (a, f) = t.step(&[], 1.0, |n| Some(n.to_owned()));
        assert!(a.is_empty());
        assert_eq!(f, ["a.zip"]);
        // reported once
        assert!(t.step(&[], 1.0, |n| Some(n.to_owned())).1.is_empty());
    }

    #[test]
    fn a_cancelled_download_is_not_reported_and_a_paused_one_is_not_in_progress() {
        let mut t = Tracker::default();
        let (a, _) = t.step(&[("a.zip".into(), 10, 60)], 1.0, |_| None);
        assert!(a.is_empty(), "no change for a minute: paused");
        assert!(t.step(&[], 1.0, |_| None).1.is_empty(), "no finished file appeared: cancelled");
    }
}
