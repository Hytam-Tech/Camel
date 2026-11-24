// Prayer times from aladhan.com. Change "city", "country" and "method" in plugin.json.
// method: 2 ISNA, 3 Muslim World League, 4 Umm al-Qura, 5 Egypt, 11 Singapore, 20 Kemenag (Indonesia).
// More at https://aladhan.com/calculation-methods

fn minutes(hm) {
    hm.sub_string(0, 2).parse_int() * 60 + hm.sub_string(3, 2).parse_int()
}

fn tick() {
    let names = ["Fajr", "Dhuhr", "Asr", "Maghrib", "Isha"];
    let t = now();
    let today = t.year * 10000 + t.month * 100 + t.day;

    // fetch once a day (and again after a failure)
    if store_get("day") != today {
        // replace() changes its text in place, and config cannot be changed, so work on copies
        let city = config.city;
        let country = config.country;
        city.replace(" ", "%20");
        country.replace(" ", "%20");
        let url = "https://api.aladhan.com/v1/timingsByCity?city=" + city + "&country=" + country + "&method=" + config.method;
        store_set("timings", json(http_get(url)).data.timings);
        store_set("day", today);
    }

    let timings = store_get("timings");
    let now_min = t.hour * 60 + t.minute;
    let rows_list = [];
    let next_name = "";
    let next_min = 0;
    let next_gap = 24 * 60 * 2;

    for name in names {
        let hm = timings[name].sub_string(0, 5);
        rows_list.push([name, hm]);
        let m = minutes(hm);
        let gap = m - now_min;
        // the time itself: tell once
        if gap == 0 && store_get("told") != today + name {
            store_set("told", today + name);
            toast("Time for " + name, hm);
        }
        if gap > 0 && gap < next_gap {
            next_gap = gap;
            next_name = name;
            next_min = m;
        }
    }

    // after Isha the next prayer is tomorrow's Fajr
    if next_name == "" {
        next_name = "Fajr";
        next_min = minutes(timings["Fajr"]);
        next_gap = next_min + 24 * 60 - now_min;
    }

    rows(rows_list);
    let h = next_gap / 60;
    let m = next_gap % 60;
    let left = if h > 0 { h + "h " + m + "m" } else { m + "m" };
    pill(next_name + " " + (next_min / 60) + ":" + (if next_min % 60 < 10 { "0" } else { "" }) + (next_min % 60) + " · in " + left);
}
