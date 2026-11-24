// A calendar from a private .ics link. Put the link in "url" and its host in "hosts" (both in plugin.json).
// Repeating events are expanded. Times with a time zone name are read as this PC's time.

fn tick() {
    let t = now();
    let ts = t.ts;

    // load the calendar every 10 minutes (and again after a failure)
    let fetched = store_get("fetched");
    if fetched == () || ts - fetched > 600 {
        let text = http_get(config.url);
        // events that end after one hour ago and start within the next 7 days
        store_set("events", ics(text, ts - 3600, ts + 7 * 86400));
        store_set("fetched", ts);
    }

    let events = store_get("events");
    let rows_list = [];
    let shown = false;

    for e in events {
        if e.end <= ts && !(e.all_day && e.start <= ts) { continue; }
        let when = if e.all_day { fmt_time(e.start, "%a") + " all day" } else { fmt_time(e.start, "%a %H:%M") };
        if e.start <= ts && ts < e.end { when = "now"; }
        if rows_list.len() < 5 { rows_list.push([e.summary, when]); }

        let gap = (e.start - ts) / 60;
        if !shown && !e.all_day {
            if e.start <= ts {
                pill(e.summary + " · now");
                shown = true;
            } else if gap <= 60 {
                pill(e.summary + " · in " + gap + "m");
                shown = true;
            }
        }
        // tell once, a few minutes before it starts
        let id = e.summary + e.start;
        if !e.all_day && gap >= 0 && gap <= config.remind_minutes && store_get("told") != id {
            store_set("told", id);
            toast(e.summary, "in " + gap + " min, at " + fmt_time(e.start, "%H:%M"));
        }
    }

    if !shown { pill(""); }
    rows(rows_list);
}
