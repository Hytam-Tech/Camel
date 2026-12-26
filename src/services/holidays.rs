//! Indonesia's public holidays for the dock's calendar, from Google's public calendar. Saved on disk, so it works offline.

use chrono::{DateTime, Local, NaiveDate};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

const URL: &str = "https://calendar.google.com/calendar/ical/en.indonesian%23holiday%40group.v.calendar.google.com/public/basic.ics";
/// How old the saved copy may get. Decrees move dates a few times a year.
const FRESH: Duration = Duration::from_secs(7 * 86_400);
/// How often the age is looked at again, which is also the wait after a failed request.
const RECHECK: Duration = Duration::from_secs(5 * 60);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Holiday {
    pub date: NaiveDate,
    pub name: String,
}

struct State {
    list: Arc<[Holiday]>,
    checked: Option<Instant>,
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(|| Mutex::new(State { list: Arc::default(), checked: None }));

/// What is known now, by date; reading the saved copy and fetching a new one happen in the background.
pub fn list() -> Arc<[Holiday]> {
    let mut s = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    if s.checked.is_none_or(|at| at.elapsed() > RECHECK) {
        s.checked = Some(Instant::now());
        std::thread::spawn(refresh);
    }
    s.list.clone()
}

fn refresh() {
    let path = crate::settings::data_dir().map(|d| d.join("holidays.ics"));
    if let Some(path) = &path {
        if let Ok(text) = std::fs::read_to_string(path) {
            keep(parse(&text));
        }
        let age = std::fs::metadata(path).and_then(|m| m.modified()).ok().and_then(|at| at.elapsed().ok());
        if age.is_some_and(|age| age < FRESH) {
            return;
        }
    }
    let Some(text) = fetch() else { return };
    let holidays = parse(&text);
    // an error page or an empty calendar must not replace a good copy
    if holidays.is_empty() {
        return;
    }
    if let Some(path) = path {
        let _ = path.parent().map(std::fs::create_dir_all);
        let _ = std::fs::write(path, text);
    }
    keep(holidays);
}

fn keep(holidays: Vec<Holiday>) {
    if !holidays.is_empty() {
        STATE.lock().unwrap_or_else(PoisonError::into_inner).list = holidays.into();
    }
}

fn fetch() -> Option<String> {
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(10))).build().into();
    let mut resp = agent.get(URL).header("User-Agent", format!("Camel/{}", crate::update::VERSION)).call().ok()?;
    resp.body_mut().read_to_string().ok()
}

/// The calendar mixes days off with observances (Ramadan starting, New Year's Eve); only the description tells them apart.
fn parse(text: &str) -> Vec<Holiday> {
    crate::ics::events(text, 0, i64::MAX / 4)
        .into_iter()
        .filter(|e| e.description.starts_with("Public holiday"))
        .filter_map(|e| Some(Holiday { date: DateTime::from_timestamp(e.start, 0)?.with_timezone(&Local).date_naive(), name: e.summary }))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_days_off_and_leaves_observances_out() {
        let event =
            |date: &str, name: &str, kind: &str| format!("BEGIN:VEVENT\r\nDTSTART;VALUE=DATE:{date}\r\nDESCRIPTION:{kind}\r\nSUMMARY:{name}\r\nEND:VEVENT\r\n");
        let text = [
            event("20261225", "Christmas Day", "Public holiday"),
            event("20261231", "New Year's Eve", "Observance\\nTo hide observances\\, go to Google\r\n  Calendar Settings"),
            event("20270310", "Idul Fitri (tentative)", "Public holiday\\nDate is tentative and may change."),
        ]
        .concat();
        let found: Vec<_> = parse(&text).into_iter().map(|h| (h.date.to_string(), h.name)).collect();
        assert_eq!(found, [("2026-12-25".into(), "Christmas Day".into()), ("2027-03-10".into(), "Idul Fitri (tentative)".into())]);
        assert!(parse("<html>not a calendar</html>").is_empty());
    }

    /// Online: `cargo test --bin camel gets_real_holidays -- --ignored --nocapture`
    #[test]
    #[ignore = "needs the network"]
    fn gets_real_holidays() {
        let found = parse(&fetch().unwrap());
        found.iter().filter(|h| h.date.to_string().starts_with("2026-")).for_each(|h| println!("{} {}", h.date, h.name));
        assert!(found.iter().any(|h| h.name == "Indonesian Independence Day"));
    }
}
