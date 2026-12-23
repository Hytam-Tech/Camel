//! The Start menu's logic: its pins, how often each app was opened, and the keyboard's way through the panel.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

const MAX_PINS: usize = 24;
const MAX_USED: usize = 300;
/// The most that use can add to a search score.
pub const MAX_BOOST: f32 = 250.0;

/// Shown until the user pins or unpins something; the ones this PC does not have are left out.
const DEFAULT_PINS: [&str; 9] = [
    "Microsoft.Windows.Explorer",
    "MSEdge",
    "windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel",
    "Microsoft.WindowsStore_8wekyb3d8bbwe!App",
    "Microsoft.WindowsTerminal_8wekyb3d8bbwe!App",
    "Microsoft.WindowsNotepad_8wekyb3d8bbwe!App",
    "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App",
    "Microsoft.Windows.Photos_8wekyb3d8bbwe!App",
    "Microsoft.Paint_8wekyb3d8bbwe!App",
];

/// What the store knows an app by. The file is user-writable, so a key is only compared with the index, never started.
pub fn key(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Store {
    pins: Option<Vec<String>>,
    /// How many times an app was opened, and when last, in Unix seconds.
    used: HashMap<String, (u32, i64)>,
}

impl Store {
    pub fn pins(&self) -> Vec<String> {
        self.pins.clone().unwrap_or_else(|| DEFAULT_PINS.iter().map(|id| key(Path::new(&format!(r"shell:AppsFolder\{id}")))).collect())
    }

    pub fn pinned(&self, key: &str) -> bool {
        self.pins().iter().any(|p| p == key)
    }

    /// Returns whether anything changed.
    pub fn toggle_pin(&mut self, key: &str, installed: impl Fn(&str) -> bool) -> bool {
        let mut pins = self.pins();
        if let Some(i) = pins.iter().position(|p| p == key) {
            pins.remove(i);
        } else {
            // a removed program must not hold a place nobody can see
            pins.retain(|p| installed(p));
            if pins.len() >= MAX_PINS {
                return false;
            }
            pins.push(key.to_owned());
        }
        self.pins = Some(pins);
        true
    }

    pub fn note_use(&mut self, key: &str, now: i64) {
        let seen = self.used.entry(key.to_owned()).or_insert((0, now));
        *seen = (seen.0.saturating_add(1), now);
        if self.used.len() > MAX_USED
            && let Some(oldest) = self.used.iter().min_by_key(|(_, (_, last))| *last).map(|(k, _)| k.clone())
        {
            self.used.remove(&oldest);
        }
    }

    /// 0 for an app never opened, rising towards `MAX_BOOST`; old use counts for less.
    pub fn boost(&self, key: &str, now: i64) -> f32 {
        let Some((count, last)) = self.used.get(key) else { return 0.0 };
        let weight = match now.saturating_sub(*last) / 86_400 {
            ..=1 => 1.0,
            2..=7 => 0.7,
            8..=30 => 0.4,
            _ => 0.15,
        };
        let uses = *count as f32 * weight;
        MAX_BOOST * uses / (uses + 3.0)
    }

    /// The last opened first.
    pub fn recent(&self) -> Vec<&str> {
        let mut all: Vec<_> = self.used.iter().collect();
        all.sort_by(|a, b| b.1.1.cmp(&a.1.1).then(a.0.cmp(b.0)));
        all.into_iter().map(|(k, _)| k.as_str()).collect()
    }
}

fn path() -> Option<PathBuf> {
    crate::settings::data_dir().map(|d| d.join("start.json"))
}

/// The one store of this run, read from disk the first time.
pub fn with<R>(f: impl FnOnce(&mut Store) -> R) -> R {
    static STORE: Mutex<Option<Store>> = Mutex::new(None);
    let mut store = STORE.lock().unwrap_or_else(PoisonError::into_inner);
    f(store.get_or_insert_with(|| path().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()))
}

/// Changes the store and writes it to disk.
pub fn change(f: impl FnOnce(&mut Store)) {
    let json = with(|s| {
        f(s);
        serde_json::to_string_pretty(s)
    });
    if let (Some(path), Ok(json)) = (path(), json) {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = crate::settings::write_atomic(&path, json.as_bytes());
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Dir {
    Up,
    Down,
    Left,
    Right,
}

/// The visual rows as (first item, how many): the two grids `columns` wide, then one item per row.
pub fn rows(pinned: usize, recent: usize, listed: usize, columns: usize) -> Vec<(usize, usize)> {
    let grid = |first: usize, n: usize| (0..n).step_by(columns).map(move |i| (first + i, columns.min(n - i)));
    grid(0, pinned).chain(grid(pinned, recent)).chain((0..listed).map(|i| (pinned + recent + i, 1))).collect()
}

/// Where an arrow key leads. With nothing chosen yet, any arrow chooses the first item.
pub fn step(rows: &[(usize, usize)], from: Option<usize>, dir: Dir) -> Option<usize> {
    let (last, n) = *rows.last()?;
    let end = last + n - 1;
    let Some(from) = from.filter(|f| *f <= end) else { return Some(0) };
    let row = rows.iter().position(|(first, n)| (*first..first + n).contains(&from))?;
    let across = |to: (usize, usize)| to.0 + (from - rows[row].0).min(to.1 - 1);
    Some(match dir {
        Dir::Left => from.saturating_sub(1),
        Dir::Right => (from + 1).min(end),
        Dir::Up => row.checked_sub(1).map_or(from, |r| across(rows[r])),
        Dir::Down => rows.get(row + 1).map_or(from, |r| across(*r)),
    })
}

/// The heading an app is listed under.
pub fn letter(name: &str) -> char {
    name.chars().next().filter(|c| c.is_alphabetic()).and_then(|c| c.to_uppercase().next()).unwrap_or('#')
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 86_400;

    #[test]
    fn use_counts_more_when_it_is_frequent_and_recent_and_never_passes_the_limit() {
        let mut s = Store::default();
        let now = 1000 * DAY;
        assert_eq!(s.boost("a", now), 0.0);
        s.note_use("a", now);
        let once = s.boost("a", now);
        (0..5).for_each(|_| s.note_use("a", now));
        assert!(s.boost("a", now) > once && once > 0.0);
        assert!(s.boost("a", now + 5 * DAY) < s.boost("a", now) && s.boost("a", now + 90 * DAY) < s.boost("a", now + 20 * DAY));
        s.used.insert("b".into(), (u32::MAX, i64::MAX));
        assert!(s.boost("b", now) <= MAX_BOOST, "a file edited by hand cannot break the order");
        s.note_use("b", now);
        assert_eq!(s.recent()[0], "a");
    }

    #[test]
    fn the_store_forgets_the_app_opened_longest_ago() {
        let mut s = Store::default();
        for i in 0..=MAX_USED as i64 {
            s.note_use(&format!("app{i}"), i);
        }
        assert_eq!(s.used.len(), MAX_USED);
        assert!(!s.used.contains_key("app0") && s.recent()[0] == format!("app{MAX_USED}"));
    }

    #[test]
    fn unpinning_a_default_keeps_the_others_and_the_choice_is_saved() {
        let mut s = Store::default();
        let edge = r"shell:appsfolder\msedge";
        assert!(s.pinned(edge));
        assert!(s.toggle_pin(edge, |_| true) && !s.pinned(edge));
        assert_eq!(s.pins().len(), DEFAULT_PINS.len() - 1);
        let read: Store = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert!(!read.pinned(edge) && read.pins() == s.pins());
        for i in 0..MAX_PINS * 2 {
            s.toggle_pin(&format!("x{i}"), |_| true);
        }
        assert_eq!(s.pins().len(), MAX_PINS);
        assert!(s.toggle_pin("new", |k| k == "x1") && s.pins() == ["x1", "new"], "programs that are gone make room");
        assert!(serde_json::from_str::<Store>("{}").unwrap().pinned(edge));
    }

    #[test]
    fn arrows_walk_the_grids_and_the_list() {
        // 0..8 pinned in rows of 6, 8..11 recent, 11..14 listed
        let r = rows(8, 3, 3, 6);
        assert_eq!(r, [(0, 6), (6, 2), (8, 3), (11, 1), (12, 1), (13, 1)]);
        let go = |from, dir| step(&r, Some(from), dir).unwrap();
        assert_eq!(step(&r, None, Dir::Down), Some(0));
        assert_eq!((go(1, Dir::Down), go(5, Dir::Down)), (7, 7), "a shorter row takes its last item");
        assert_eq!((go(7, Dir::Down), go(10, Dir::Down), go(11, Dir::Down)), (9, 11, 12));
        assert_eq!((go(11, Dir::Up), go(9, Dir::Up), go(6, Dir::Up)), (8, 7, 0));
        assert_eq!((go(5, Dir::Right), go(8, Dir::Left)), (6, 7), "sideways runs on into the next row");
        assert_eq!((go(0, Dir::Up), go(0, Dir::Left), go(13, Dir::Down), go(13, Dir::Right)), (0, 0, 13, 13), "the ends hold");
        assert_eq!(step(&r, Some(99), Dir::Down), Some(0), "the list got shorter");
        assert_eq!(step(&[], None, Dir::Down), None);
        assert_eq!(step(&rows(0, 0, 2, 6), Some(0), Dir::Down), Some(1));
    }

    #[test]
    fn apps_are_listed_under_their_letter() {
        assert_eq!((letter("blender"), letter("Élan"), letter("7-Zip"), letter("")), ('B', 'É', '#', '#'));
    }
}
