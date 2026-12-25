//! Every size and spacing in the UI, in points. The tests at the bottom fail when a page no longer fits its height.

use crate::gui::{Vec2, vec2};

pub(crate) const PILL_W: f32 = 196.0;
pub(crate) const PILL_H: f32 = 34.0;
pub(crate) const READINGS_W: f32 = 64.0;
/// The room left and right of a lyric line, how much taller the notch gets, and the widest it becomes.
pub(crate) const LYRIC_PAD: f32 = 32.0;
pub(crate) const LYRIC_EXTRA_H: f32 = 20.0;
pub(crate) const LYRIC_MAX_W: f32 = 380.0;
pub(crate) const OPEN_W: f32 = 460.0;
pub(crate) const OPEN_H: f32 = 136.0;
/// The side margin below the strips keeps the round bottom corners clear of the cards.
pub(crate) const MIXER_H: f32 = TOP + 152.0 + MARGIN;
pub(crate) const CONTROLS_TILE_H: f32 = 34.0;
pub(crate) const CONTROLS_H: f32 = TOP + 3.0 * CONTROLS_TILE_H + 2.0 * 8.0 + 13.0;
pub(crate) const STATS_TILE_H: f32 = 46.0;
pub(crate) const STATS_PANEL_H: f32 = 78.0;
pub(crate) const STATS_H: f32 = TOP + STATS_TILE_H + GAP + STATS_PANEL_H + GAP_L;
/// A cell is a day and a column a week; 31 weeks fill the content width beside the weekday names.
pub(crate) const HEAT_WEEKS: usize = 31;
pub(crate) const HEAT_CELL: f32 = 10.0;
pub(crate) const HEAT_PITCH: f32 = HEAT_CELL + 3.0;
pub(crate) const HEAT_TOP: f32 = TOP + 2.0 * ROW_PITCH + ROW_H + GAP_L + GAP_L;
pub(crate) const HEAT_W: f32 = HEAT_WEEKS as f32 * HEAT_PITCH - 3.0;
pub(crate) const HEAT_LEGEND_Y: f32 = HEAT_TOP + 7.0 * HEAT_PITCH - 3.0 + GAP_L;
pub(crate) const HEAT_TODAY_Y: f32 = HEAT_LEGEND_Y + 5.0 + GAP_L;
pub(crate) const AGENTS_H: f32 = HEAT_TODAY_Y + 14.0;
/// Transparent margin each side of the body, for the flared top corners.
pub(crate) const EAR: f32 = 19.0;
/// The notch's window from the start, big enough for every screen: it is cut to the shape instead of resized.
pub(crate) const WINDOW: Vec2 = vec2(SPOT_W + 2.0 * EAR, 320.0);
/// The closed notch in minimal mode; its window is taller, so it is easy to hover.
pub(crate) const MINIMAL: Vec2 = vec2(96.0, 6.0);
pub(crate) const MINIMAL_WIN_H: f32 = 14.0;
pub(crate) const TOAST: Vec2 = vec2(300.0, 44.0);
// Outer margins sit on a 4 px grid, inner gaps come from the Fibonacci scale; the tests pin these numbers.
pub(crate) const PHI: f32 = std::f32::consts::GOLDEN_RATIO;
pub(crate) const MARGIN: f32 = 16.0;
/// The tab bar ends at y = 30.
pub(crate) const TOP: f32 = 35.0;
pub(crate) const GAP_S: f32 = 5.0;
pub(crate) const GAP: f32 = 8.0;
pub(crate) const GAP_L: f32 = 13.0;
pub(crate) const ROW_PAD: f32 = 8.0;
pub(crate) const ROW_H: f32 = 22.0;
pub(crate) const ROW_PITCH: f32 = 24.0;
pub(crate) const CLIP_SEARCH_H: f32 = 20.0;
pub(crate) const CLIP_CLEAR_W: f32 = 56.0;
pub(crate) const CLIP_TOP: f32 = TOP + CLIP_SEARCH_H + GAP_S;
pub(crate) const APPS_TOP: f32 = TOP + 20.0 + GAP_S;
/// Three to nine rows (Ctrl+1 to Ctrl+9); it does not follow the search, so the page keeps its size while typing.
pub(crate) fn clip_rows(items: usize) -> usize {
    items.clamp(3, 9)
}
pub(crate) fn clip_h(items: usize) -> f32 {
    OPEN_H + (clip_rows(items) - 3) as f32 * ROW_PITCH
}
pub(crate) const SETTINGS_ROW: f32 = 21.0;
pub(crate) const SETTINGS_GENERAL_H: f32 = APPS_TOP + 5.0 * SETTINGS_ROW + GAP_S + MARGIN;
pub(crate) const SETTINGS_DOCK_H: f32 = SETTINGS_GENERAL_H + SETTINGS_ROW;
pub(crate) const CAL_TOP: f32 = TOP + 35.0;
pub(crate) const CAL_ROW_H: f32 = 13.0;
pub(crate) const CAL_DISC: f32 = 8.5;

/// The content width cut in the golden ratio: (major, minor).
pub(crate) fn phi_columns() -> (f32, f32) {
    let w = OPEN_W - 2.0 * MARGIN - GAP_L;
    let minor = w / (1.0 + PHI);
    (w - minor, minor)
}
/// A 14 px icon with 5 px above and below.
pub(crate) const TAB_PILL_H: f32 = 24.0;
pub(crate) const TAB_W: f32 = 29.0;
pub(crate) const GROUP_GAP: f32 = 8.0;
pub(crate) const TAB_INSET: f32 = 2.0;

pub(crate) fn tab_open_w(label_w: f32) -> f32 {
    TAB_W - GAP_S + 2.0 + label_w + GAP
}

/// Left edge of each tab inside the track; `groups` says which group each tab is in, in order.
pub(crate) fn tab_offsets(widths: &[f32], groups: &[usize]) -> Vec<f32> {
    let mut x = 0.0;
    widths
        .iter()
        .zip(groups)
        .map(|(w, g)| {
            let at = x + *g as f32 * GROUP_GAP;
            x += w;
            at
        })
        .collect()
}

pub(crate) const SPOT_W: f32 = 480.0;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{GROUPS, MAIN_TABS};
    use crate::ui;

    #[test]
    fn no_screen_outgrows_the_window() {
        let spot = 52.0 + 8.0 + 40.0 * 5.0;
        for h in [clip_h(usize::MAX), AGENTS_H, STATS_H, MIXER_H, CONTROLS_H, SETTINGS_DOCK_H, spot] {
            assert!(h <= WINDOW.y, "{h}");
        }
        assert!([OPEN_W, SPOT_W, LYRIC_MAX_W, TOAST.x].iter().all(|w| w + 2.0 * EAR <= WINDOW.x));
    }

    #[test]
    fn content_columns_follow_the_golden_ratio() {
        let (major, minor) = phi_columns();
        assert!((major / minor - PHI).abs() < 0.005, "{major} : {minor}");
        assert!((major + minor + GAP_L - (OPEN_W - 2.0 * MARGIN)).abs() < 0.01);
        let controls_end = MARGIN + (3.0 * 38.0 + 4.0) + GAP + (2.0 * 26.0 + 4.0) + GAP_L + 44.0;
        assert!(controls_end <= MARGIN + major, "controls end at {controls_end}");
    }

    #[test]
    fn spacing_comes_from_the_scale() {
        for g in [GAP_S, GAP, GAP_L, TOP - 30.0] {
            assert!([3.0, 5.0, 8.0, 13.0, 21.0, 34.0].contains(&g), "{g}");
        }
        assert_eq!(MARGIN % 4.0, 0.0);
        assert_eq!(ROW_H + 2.0, ROW_PITCH);
    }

    #[test]
    fn every_screen_keeps_a_bottom_margin() {
        let room = |bottom: f32, height: f32| height - bottom;
        let list = |top: f32| top + 2.0 * ROW_PITCH + ROW_H;
        for items in [0, 3, 4, 9, 200] {
            let last = CLIP_TOP + (clip_rows(items) - 1) as f32 * ROW_PITCH + ROW_H;
            assert!(room(last, clip_h(items)) >= GAP_S, "clipboard with {items} items");
        }
        assert_eq!((clip_rows(0), clip_rows(200)), (3, 9));
        assert!(room(list(APPS_TOP), OPEN_H) >= GAP_S, "apps");
        assert!(room(list(APPS_TOP + ROW_PITCH) - ROW_PITCH, OPEN_H) >= GAP_S, "apps with the leftovers banner");
        assert!(room(TOP + 90.0, OPEN_H) >= GAP_S, "shelf");
        assert!(room(TOP + 152.0, MIXER_H) >= GAP_L, "mixer strips");
        assert!(room(HEAT_TODAY_Y + 7.0, AGENTS_H) >= GAP_S, "agents: the line of today");
        const { assert!(HEAT_CELL * 2.0 + 3.0 <= OPEN_W - 2.0 * MARGIN - HEAT_W, "the weekday names fit beside the heatmap") };
        const { assert!(HEAT_W + HEAT_PITCH + 24.0 > OPEN_W - 2.0 * MARGIN, "no room for one more week") };
        assert!(room(TOP + 3.0 * CONTROLS_TILE_H + 2.0 * GAP, CONTROLS_H) >= GAP_L, "controls: three rows of tiles beside the weather card");
        assert!(room(APPS_TOP + 3.0 * 21.0, OPEN_H) >= GAP_S, "settings, three rows in a column");
        assert!(room(TOP + 75.0 + 18.0, OPEN_H) >= GAP_S, "media controls");
        assert!(room(TOP + 38.0 + 2.0 * ROW_PITCH + 7.0, OPEN_H) >= GAP_S, "mixer");
        let month = |rows: f32| CAL_TOP + (rows - 1.0) * CAL_ROW_H + CAL_DISC;
        const { assert!(CAL_DISC * 2.0 >= 13.0, "the disc is wider than a row of text") };
        const { assert!(CAL_DISC <= CAL_ROW_H - 4.0, "the disc stays clear of the digits in the rows above and below") };
        assert!(room(month(5.0), OPEN_H) >= GAP_S, "calendar, five rows");
        assert!(room(month(6.0), OPEN_H + 14.0) >= GAP_S, "calendar, six rows");
    }

    #[test]
    fn tab_bar_follows_the_rules() {
        assert_eq!(TAB_PILL_H - 16.0 * ui::icon_fit(TAB_PILL_H), 2.0 * GAP_S);
        assert_eq!(TAB_W, TAB_PILL_H + GAP_S);
        assert!([3.0, 5.0, 8.0, 13.0, 21.0, 34.0].contains(&GROUP_GAP));
        // room for the privacy dots and the battery on the right (from x = 302), with the widest name ("Clipboard") chosen
        for (open, (name, _)) in GROUPS.iter().enumerate() {
            let widths: Vec<f32> = GROUPS
                .iter()
                .enumerate()
                .flat_map(|(g, (_, pages))| pages.iter().enumerate().map(move |(i, _)| (g, i)))
                .map(|(g, i)| match (g == open, i) {
                    (true, 0) => tab_open_w(56.0),
                    (true, _) => TAB_W,
                    (false, 0) => TAB_W,
                    (false, _) => 0.0,
                })
                .collect();
            let groups: Vec<usize> = GROUPS.iter().enumerate().flat_map(|(g, (_, pages))| pages.iter().map(move |_| g)).collect();
            let offsets = tab_offsets(&widths, &groups);
            let last = widths.len() - 1;
            let track_right = 12.0 + offsets[last] + widths[last] + 2.0 * TAB_INSET;
            assert!(track_right + 8.0 <= 302.0, "tab bar with {name} open ends at {track_right}");
        }
        assert_eq!(tab_offsets(&[10.0, 10.0, 10.0], &[0, 0, 1]), [0.0, 10.0, 28.0], "the gap comes before each new group");
        assert_eq!(GROUPS.iter().map(|(_, pages)| pages.len()).sum::<usize>(), MAIN_TABS.len());
        assert!(GROUPS.iter().flat_map(|(_, pages)| pages.iter()).zip(MAIN_TABS).all(|(a, b)| *a == b), "groups list the pages in tab order");
    }
}
