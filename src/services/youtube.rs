//! Where the song starts in a music video, found by lining the lyrics up with the video's YouTube
//! subtitles. The endpoints are YouTube's own and unpublished: any failure means no answer.

use serde_json::{Value, json};
use std::time::Duration;

/// A word of the subtitles and the second it is shown.
type Word = (String, f64);

const WEB: &str = "Mozilla/5.0";
const ANDROID: &str = "com.google.android.youtube/20.10.38 (Linux; U; Android 11) gzip";

/// How far a video's length may be from the player's.
const SAME_LENGTH: f64 = 2.0;
/// Offsets this close are the same offset.
const CLOSE: f64 = 1.5;

fn words(s: &str) -> impl Iterator<Item = String> + '_ {
    s.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase)
}

/// "5.28", "5:28" or "1:02:03".
fn seconds(clock: &str) -> Option<f64> {
    clock.split([':', '.']).try_fold(0.0, |total, part| Some(total * 60.0 + part.parse::<u32>().ok()? as f64))
}

/// Ids of the search results that are as long as what plays.
fn same_length(found: &Value, dur: f64, out: &mut Vec<String>) {
    if let Some(v) = found.get("videoRenderer")
        && let Some(id) = v["videoId"].as_str()
        && let Some(length) = v["lengthText"]["simpleText"].as_str().and_then(seconds)
        && (length - dur).abs() <= SAME_LENGTH
    {
        out.push(id.to_owned());
    }
    match found {
        Value::Object(map) => map.values().for_each(|v| same_length(v, dur, out)),
        Value::Array(list) => list.iter().for_each(|v| same_length(v, dur, out)),
        _ => {}
    }
}

fn subtitle_words(captions: &Value) -> Vec<Word> {
    let mut out = Vec::new();
    for event in captions["events"].as_array().into_iter().flatten() {
        let start = event["tStartMs"].as_f64().unwrap_or(0.0);
        for seg in event["segs"].as_array().into_iter().flatten() {
            let at = (start + seg["tOffsetMs"].as_f64().unwrap_or(0.0)) / 1000.0;
            out.extend(words(seg["utf8"].as_str().unwrap_or_default()).map(|w| (w, at)));
        }
    }
    out
}

/// The one shift most lyric lines agree on. None when too few do, or another shift does nearly as well.
fn align(lines: &[(f64, String)], subtitles: &[Word]) -> Option<f64> {
    // for every line that has words to look for, the shifts that would put it where they are sung
    let shifts: Vec<Vec<f64>> = lines
        .iter()
        .filter_map(|(start, text)| {
            let head: Vec<String> = words(text).take(3).collect();
            if head.len() < 2 {
                return None;
            }
            let found = subtitles.windows(head.len()).filter(|w| w.iter().zip(&head).all(|((a, _), b)| a == b));
            Some(found.map(|w| w[0].1 - start).collect())
        })
        .collect();
    let support = |d: f64| shifts.iter().filter(|line| line.iter().any(|x| (x - d).abs() <= CLOSE)).count();
    let all: Vec<(f64, usize)> = shifts.iter().flatten().map(|&d| (d, support(d))).collect();
    let &(best, count) = all.iter().max_by_key(|(_, n)| *n)?;
    let other = all.iter().filter(|(d, _)| (d - best).abs() > 2.0 * CLOSE).map(|(_, n)| *n).max().unwrap_or(0);
    if count < 3.max(shifts.len() / 5) || count < other + 2 {
        return None;
    }
    let mut near: Vec<f64> = shifts.iter().filter_map(|line| line.iter().copied().find(|x| (x - best).abs() <= CLOSE)).collect();
    near.sort_by(f64::total_cmp);
    near.get(near.len() / 2).copied()
}

fn post(agent: &ureq::Agent, endpoint: &str, ua: &str, body: Value) -> Option<Value> {
    let url = format!("https://www.youtube.com/youtubei/v1/{endpoint}?prettyPrint=false");
    agent.post(url).header("User-Agent", ua).send_json(body).ok()?.body_mut().with_config().limit(8 << 20).read_json().ok()
}

/// Seconds the lyrics must be moved to fit the video called `title` that lasts `dur`.
pub fn offset(title: &str, artist: &str, dur: f64, lines: &[(f64, String)]) -> Option<f64> {
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(10))).build().into();
    let web = json!({"client": {"clientName": "WEB", "clientVersion": "2.20250101.00.00"}});
    let found = post(&agent, "search", WEB, json!({"context": web, "query": format!("{artist} {title}")}))?;
    let mut ids = Vec::new();
    same_length(&found, dur, &mut ids);
    let phone = json!({"client": {"clientName": "ANDROID", "clientVersion": "20.10.38", "androidSdkVersion": 30}});
    ids.iter().take(2).find_map(|id| {
        let player = post(&agent, "player", ANDROID, json!({"context": phone, "videoId": id}))?;
        // the search guessed: only a video with this very title is the one that plays
        if !words(player["videoDetails"]["title"].as_str()?).eq(words(title)) {
            return None;
        }
        let tracks = player["captions"]["playerCaptionsTracklistRenderer"]["captionTracks"].as_array()?;
        tracks.iter().take(3).find_map(|track| {
            let url = track["baseUrl"].as_str()?;
            if !url.starts_with("https://www.youtube.com/") {
                return None;
            }
            let url = format!("{}&fmt=json3", url.replace("&fmt=srv3", ""));
            let captions: Value = agent.get(url).header("User-Agent", ANDROID).call().ok()?.body_mut().read_json().ok()?;
            align(lines, &subtitle_words(&captions))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sung(at: &[(f64, &str)]) -> Vec<Word> {
        at.iter().flat_map(|(t, text)| words(text).map(move |w| (w, *t))).collect()
    }

    fn lyrics() -> Vec<(f64, String)> {
        ["one two three", "four five six", "seven eight nine", "ten eleven twelve"]
            .iter()
            .enumerate()
            .map(|(i, t)| (i as f64 * 10.0, (*t).to_owned()))
            .collect()
    }

    #[test]
    fn the_shift_most_lines_agree_on_is_taken() {
        let video = sung(&[(40.2, "One, two three!"), (50.0, "four five six"), (59.8, "seven eight nine"), (99.0, "ten eleven twelve")]);
        assert_eq!(align(&lyrics(), &video), Some(40.0));
    }

    #[test]
    fn too_little_or_two_ways_is_no_answer() {
        assert_eq!(align(&lyrics(), &sung(&[(40.0, "one two three"), (50.0, "four five six")])), None);
        assert_eq!(align(&lyrics(), &[]), None);
        let twice: Vec<(f64, &str)> =
            [40.0, 100.0].iter().flat_map(|d| [(*d, "one two three"), (d + 10.0, "four five six"), (d + 20.0, "seven eight nine")]).collect();
        assert_eq!(align(&lyrics(), &sung(&twice)), None);
    }

    #[test]
    fn lengths_are_read_with_either_mark() {
        assert_eq!(seconds("5.28"), Some(328.0));
        assert_eq!(seconds("1:02:03"), Some(3723.0));
        assert_eq!(seconds("LIVE"), None);
    }

    /// Online: `cargo test finds_the_start_of_a_music_video -- --ignored --nocapture`
    #[test]
    #[ignore = "needs the network"]
    fn finds_the_start_of_a_music_video() {
        let title = "Sal Priadi - Gala bunga matahari (Official Music Video)";
        let (lines, _) = crate::lyrics::fetch("Sal Priadi", title, 327.0).unwrap().unwrap();
        let shift = offset(title, "Sal Priadi", 327.0, &lines);
        println!("shift {shift:?}");
        assert!(shift.is_some_and(|s| s > 20.0));
    }
}
