//! Calendar events from an iCalendar (.ics) text: the plain events and the repeating ones (RRULE with DAILY, WEEKLY with
//! BYDAY, MONTHLY and YEARLY, INTERVAL, COUNT, UNTIL and EXDATE), turned into the occurrences that fall in a time window.
//!
//! Times with a `TZID` are read as local time of this PC, and the rest of RRULE (BYSETPOS, BYMONTHDAY lists and so on) is
//! not understood: such an event shows only its first occurrence.

use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc, Weekday};
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub summary: String,
    /// Unix seconds.
    pub start: i64,
    pub end: i64,
    pub all_day: bool,
}

/// The most occurrences of one repeating event that are looked at, so a rule like "every day, for ever" costs little.
const MAX_STEPS: usize = 3000;

/// Lines that continue the one before them (they start with a space or a tab) are joined to it.
fn unfold(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for raw in text.lines() {
        match (raw.strip_prefix([' ', '\t']), lines.last_mut()) {
            (Some(rest), Some(last)) => last.push_str(rest),
            _ => lines.push(raw.trim_end().to_owned()),
        }
    }
    lines
}

fn unescape(s: &str) -> String {
    s.replace("\\n", " ").replace("\\N", " ").replace("\\,", ",").replace("\\;", ";").replace("\\\\", "\\")
}

/// "DTSTART;TZID=Europe/Oslo:20261124T093000" is the name "DTSTART", its parameters and the value.
fn split_line(line: &str) -> Option<(String, String, String)> {
    let (head, value) = line.split_once(':')?;
    let mut parts = head.split(';');
    let name = parts.next()?.to_uppercase();
    Some((name, parts.collect::<Vec<_>>().join(";").to_uppercase(), value.to_owned()))
}

fn local_to_ts(naive: NaiveDateTime) -> Option<i64> {
    // a time that does not exist (the clock jumped forward) or exists twice takes the earlier reading
    Local.from_local_datetime(&naive).earliest().map(|t| t.timestamp())
}

/// A DTSTART, DTEND or EXDATE value: (the time as local wall-clock, whether it is a whole day).
fn parse_time(value: &str, params: &str) -> Option<(NaiveDateTime, bool)> {
    let v = value.trim();
    if v.len() == 8 || params.contains("VALUE=DATE") && !params.contains("DATE-TIME") {
        let d = NaiveDate::parse_from_str(&v[..8.min(v.len())], "%Y%m%d").ok()?;
        return Some((d.and_time(NaiveTime::MIN), true));
    }
    if let Some(utc) = v.strip_suffix('Z') {
        let t = NaiveDateTime::parse_from_str(utc, "%Y%m%dT%H%M%S").ok()?;
        return Some((Utc.from_utc_datetime(&t).with_timezone(&Local).naive_local(), false));
    }
    NaiveDateTime::parse_from_str(v, "%Y%m%dT%H%M%S").ok().map(|t| (t, false))
}

#[derive(Default)]
struct Raw {
    summary: String,
    start: Option<(NaiveDateTime, bool)>,
    end: Option<(NaiveDateTime, bool)>,
    duration: Option<Duration>,
    rrule: Option<String>,
    exdates: HashSet<NaiveDateTime>,
    cancelled: bool,
}

/// "PT1H30M", "P1D" or "P1W".
fn parse_duration(s: &str) -> Option<Duration> {
    let s = s.strip_prefix('P')?;
    let (date, time) = s.split_once('T').unwrap_or((s, ""));
    let mut secs = 0i64;
    for (part, units) in [(date, [('W', 604_800), ('D', 86_400)]), (time, [('H', 3600), ('M', 60)])] {
        let mut num = String::new();
        for c in part.chars() {
            if c.is_ascii_digit() {
                num.push(c);
            } else if let Some((_, k)) = units.iter().find(|(u, _)| *u == c) {
                secs += num.parse::<i64>().ok()? * k;
                num.clear();
            }
        }
    }
    if let Some(sec) = time.split('M').next_back().and_then(|t| t.strip_suffix('S')) {
        secs += sec.parse::<i64>().unwrap_or(0);
    }
    Some(Duration::seconds(secs))
}

fn weekday_of(code: &str) -> Option<Weekday> {
    // "MO", "1MO" and "-1FR" all mean the weekday; the count in front is not understood
    match code.trim_start_matches(|c: char| c.is_ascii_digit() || c == '-' || c == '+') {
        "MO" => Some(Weekday::Mon),
        "TU" => Some(Weekday::Tue),
        "WE" => Some(Weekday::Wed),
        "TH" => Some(Weekday::Thu),
        "FR" => Some(Weekday::Fri),
        "SA" => Some(Weekday::Sat),
        "SU" => Some(Weekday::Sun),
        _ => None,
    }
}

/// The starts of a repeating event, in order, as local wall-clock times, up to `limit`.
fn occurrences(start: NaiveDateTime, rule: &str, limit: NaiveDateTime) -> Vec<NaiveDateTime> {
    let get = |key: &str| rule.split(';').find_map(|p| p.strip_prefix(key).and_then(|v| v.strip_prefix('=')));
    let interval = get("INTERVAL").and_then(|v| v.parse::<i64>().ok()).filter(|v| *v > 0).unwrap_or(1);
    let count = get("COUNT").and_then(|v| v.parse::<usize>().ok());
    let until = get("UNTIL").and_then(|v| parse_time(v, "")).map(|(t, all_day)| if all_day { t + Duration::days(1) } else { t });
    let end = until.map_or(limit, |u| u.min(limit));
    let mut out: Vec<NaiveDateTime> = Vec::new();
    let push = |t: NaiveDateTime, out: &mut Vec<NaiveDateTime>| -> bool {
        if t < start {
            return true;
        }
        if t > end || count.is_some_and(|c| out.len() >= c) {
            return false;
        }
        out.push(t);
        true
    };
    let time = start.time();
    match get("FREQ") {
        Some("DAILY") => {
            for i in 0..MAX_STEPS as i64 {
                if !push(start + Duration::days(i * interval), &mut out) {
                    break;
                }
            }
        }
        Some("WEEKLY") => {
            let mut days: Vec<Weekday> = get("BYDAY").map(|v| v.split(',').filter_map(weekday_of).collect()).unwrap_or_default();
            if days.is_empty() {
                days.push(start.weekday());
            }
            days.sort_by_key(|d| d.num_days_from_monday());
            let monday = start.date() - Duration::days(i64::from(start.weekday().num_days_from_monday()));
            'weeks: for w in 0..MAX_STEPS as i64 {
                for d in &days {
                    let date = monday + Duration::weeks(w * interval) + Duration::days(i64::from(d.num_days_from_monday()));
                    if !push(date.and_time(time), &mut out) {
                        break 'weeks;
                    }
                }
            }
        }
        Some(f @ ("MONTHLY" | "YEARLY")) => {
            let step = if f == "MONTHLY" { interval } else { interval * 12 };
            for i in 0..MAX_STEPS as i64 {
                let months = i * step;
                let total = i64::from(start.year()) * 12 + i64::from(start.month0()) + months;
                // a day that the month does not have (the 31st in April) is skipped
                let Some(date) = NaiveDate::from_ymd_opt((total / 12) as i32, (total % 12) as u32 + 1, start.day()) else {
                    if total / 12 > i64::from(end.year()) + 1 {
                        break;
                    }
                    continue;
                };
                if !push(date.and_time(time), &mut out) {
                    break;
                }
            }
        }
        _ => {
            push(start, &mut out);
        }
    }
    out
}

fn expand(raw: &Raw, from: i64, to: i64, out: &mut Vec<Event>) {
    let Some((start, all_day)) = raw.start else { return };
    let length = match (raw.end, raw.duration) {
        (Some((end, _)), _) if end > start => end - start,
        (_, Some(d)) => d,
        _ if all_day => Duration::days(1),
        _ => Duration::zero(),
    };
    let to_naive = Local.timestamp_opt(to, 0).single().map_or(start, |t| t.naive_local());
    let starts = match &raw.rrule {
        Some(rule) => occurrences(start, rule, to_naive),
        None => vec![start],
    };
    for s in starts.into_iter().filter(|s| !raw.exdates.contains(s)) {
        let (Some(a), Some(b)) = (local_to_ts(s), local_to_ts(s + length)) else { continue };
        if a < to && b.max(a + 1) > from {
            out.push(Event { summary: raw.summary.clone(), start: a, end: b, all_day });
        }
    }
}

/// The occurrences of the events in `text` that start before `to` and end after `from`, by start time.
pub fn events(text: &str, from: i64, to: i64) -> Vec<Event> {
    let mut out = Vec::new();
    let mut current: Option<Raw> = None;
    for line in unfold(text) {
        if line.eq_ignore_ascii_case("BEGIN:VEVENT") {
            current = Some(Raw::default());
        } else if line.eq_ignore_ascii_case("END:VEVENT") {
            if let Some(raw) = current.take().filter(|r| !r.cancelled) {
                expand(&raw, from, to, &mut out);
            }
        } else if let (Some(raw), Some((name, params, value))) = (current.as_mut(), split_line(&line)) {
            match name.as_str() {
                "SUMMARY" => raw.summary = unescape(&value),
                "DTSTART" => raw.start = parse_time(&value, &params),
                "DTEND" => raw.end = parse_time(&value, &params),
                "DURATION" => raw.duration = parse_duration(&value),
                "RRULE" => raw.rrule = Some(value.to_uppercase()),
                "EXDATE" => raw.exdates.extend(value.split(',').filter_map(|v| parse_time(v, &params)).map(|(t, _)| t)),
                "STATUS" => raw.cancelled = value.eq_ignore_ascii_case("CANCELLED"),
                _ => {}
            }
        }
    }
    out.sort_by_key(|e| (e.start, e.summary.clone()));
    out
}

/// The local time of a unix time as text ("%a %H:%M"), for scripts.
pub fn format_time(ts: i64, fmt: &str) -> String {
    DateTime::from_timestamp(ts, 0).map(|t| t.with_timezone(&Local).format(fmt).to_string()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ts(y: i32, m: u32, d: u32, h: u32, min: u32) -> i64 {
        local_to_ts(NaiveDate::from_ymd_opt(y, m, d).unwrap().and_hms_opt(h, min, 0).unwrap()).unwrap()
    }

    fn cal(body: &str) -> String {
        format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{body}END:VCALENDAR\r\n")
    }

    #[test]
    fn a_plain_event_with_folded_and_escaped_text() {
        let text = cal("BEGIN:VEVENT\r\nSUMMARY:Lunch\\, with\r\n  Sam\r\nDTSTART:20261124T120000\r\nDTEND:20261124T130000\r\nEND:VEVENT\r\n");
        let e = events(&text, ts(2026, 11, 24, 0, 0), ts(2026, 11, 25, 0, 0));
        assert_eq!(e, [Event { summary: "Lunch, with Sam".into(), start: ts(2026, 11, 24, 12, 0), end: ts(2026, 11, 24, 13, 0), all_day: false }]);
        assert!(events(&text, ts(2026, 11, 25, 0, 0), ts(2026, 11, 26, 0, 0)).is_empty(), "outside the window");
    }

    #[test]
    fn utc_times_all_day_events_durations_and_cancelled_events() {
        let utc = Utc.with_ymd_and_hms(2026, 11, 24, 8, 30, 0).unwrap().timestamp();
        let text = cal(concat!(
            "BEGIN:VEVENT\r\nSUMMARY:Call\r\nDTSTART:20261124T083000Z\r\nDURATION:PT1H30M\r\nEND:VEVENT\r\n",
            "BEGIN:VEVENT\r\nSUMMARY:Holiday\r\nDTSTART;VALUE=DATE:20261125\r\nEND:VEVENT\r\n",
            "BEGIN:VEVENT\r\nSUMMARY:Gone\r\nSTATUS:CANCELLED\r\nDTSTART:20261124T100000\r\nEND:VEVENT\r\n",
        ));
        let e = events(&text, utc - 86_400, utc + 3 * 86_400);
        assert_eq!(e.len(), 2, "{e:?}");
        assert_eq!((e[0].summary.as_str(), e[0].start, e[0].end - e[0].start), ("Call", utc, 5400));
        assert_eq!((e[1].summary.as_str(), e[1].all_day, e[1].start), ("Holiday", true, ts(2026, 11, 25, 0, 0)));
        assert_eq!(e[1].end, ts(2026, 11, 26, 0, 0));
    }

    #[test]
    fn a_weekly_event_on_chosen_days_repeats_with_count_and_exdate() {
        // Tuesdays and Thursdays at 09:00, 5 times; the second one is cancelled
        let text = cal(concat!(
            "BEGIN:VEVENT\r\nSUMMARY:Standup\r\nDTSTART:20261124T090000\r\nDTEND:20261124T091500\r\n",
            "RRULE:FREQ=WEEKLY;BYDAY=TU,TH;COUNT=5\r\nEXDATE:20261126T090000\r\nEND:VEVENT\r\n",
        ));
        let days: Vec<i64> = events(&text, ts(2026, 11, 1, 0, 0), ts(2027, 1, 1, 0, 0)).iter().map(|e| e.start).collect();
        // Tue 24 Nov, (Thu 26 Nov cancelled), Tue 1 Dec, Thu 3 Dec, Tue 8 Dec
        assert_eq!(days, [ts(2026, 11, 24, 9, 0), ts(2026, 12, 1, 9, 0), ts(2026, 12, 3, 9, 0), ts(2026, 12, 8, 9, 0)]);
    }

    #[test]
    fn daily_monthly_and_yearly_rules_and_until() {
        let rule = |r: &str| {
            let text = cal(&format!("BEGIN:VEVENT\r\nSUMMARY:X\r\nDTSTART:20261130T080000\r\nRRULE:{r}\r\nEND:VEVENT\r\n"));
            events(&text, ts(2026, 11, 1, 0, 0), ts(2027, 12, 31, 0, 0)).iter().map(|e| e.start).collect::<Vec<_>>()
        };
        assert_eq!(rule("FREQ=DAILY;INTERVAL=2;COUNT=3"), [ts(2026, 11, 30, 8, 0), ts(2026, 12, 2, 8, 0), ts(2026, 12, 4, 8, 0)]);
        assert_eq!(rule("FREQ=DAILY;UNTIL=20261202T080000").len(), 3);
        // the 30th: February has none and is skipped
        let monthly = rule("FREQ=MONTHLY;COUNT=4");
        assert_eq!(monthly, [ts(2026, 11, 30, 8, 0), ts(2026, 12, 30, 8, 0), ts(2027, 1, 30, 8, 0), ts(2027, 3, 30, 8, 0)]);
        assert_eq!(rule("FREQ=YEARLY"), [ts(2026, 11, 30, 8, 0), ts(2027, 11, 30, 8, 0)]);
        assert_eq!(rule("FREQ=SOMETIMES").len(), 1, "an unknown rule shows the first occurrence only");
    }

    #[test]
    fn a_rule_that_never_ends_is_cut_at_the_window() {
        let text = cal("BEGIN:VEVENT\r\nSUMMARY:Daily\r\nDTSTART:20200101T080000\r\nRRULE:FREQ=DAILY\r\nEND:VEVENT\r\n");
        let e = events(&text, ts(2026, 11, 24, 0, 0), ts(2026, 11, 27, 0, 0));
        assert_eq!(e.len(), 3);
    }

    #[test]
    fn durations_and_garbage() {
        assert_eq!(parse_duration("PT45M"), Some(Duration::minutes(45)));
        assert_eq!(parse_duration("P1DT2H"), Some(Duration::hours(26)));
        assert_eq!(parse_duration("P2W"), Some(Duration::weeks(2)));
        assert!(events("not a calendar", 0, i64::MAX / 4).is_empty());
        assert_eq!(format_time(ts(2026, 11, 24, 9, 5), "%H:%M"), "09:05");
    }
}
