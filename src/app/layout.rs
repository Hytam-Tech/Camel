//! Every size and spacing in the UI, in egui points (1 point = 1 px at 100% display scale; egui scales for the rest).
//! Change sizes here, not in the pages. The tests at the bottom fail when a page would no longer fit its height.

use crate::gui::{Vec2, vec2};

pub(crate) const PILL_W: f32 = 196.0;
pub(crate) const PILL_H: f32 = 34.0;
/// How much wider the closed notch is when it shows CPU and RAM.
pub(crate) const READINGS_W: f32 = 64.0;
/// The closed notch grows to show a lyric line under the clock: the room kept left and right of it, how much taller the
/// notch gets, and the widest it becomes.
pub(crate) const LYRIC_PAD: f32 = 32.0;
pub(crate) const LYRIC_EXTRA_H: f32 = 20.0;
pub(crate) const LYRIC_MAX_W: f32 = 380.0;
pub(crate) const OPEN_W: f32 = 460.0;
pub(crate) const OPEN_H: f32 = 136.0;
/// The mixer page: strips 152 px tall, and the side margin (16) below them so the round bottom corners clear the cards.
pub(crate) const MIXER_H: f32 = TOP + 152.0 + MARGIN;
/// The Controls page has room to breathe: three rows of 34 px tiles with 8 px gaps, and one standard gap (13) below.
pub(crate) const CONTROLS_TILE_H: f32 = 34.0;
pub(crate) const CONTROLS_H: f32 = TOP + 3.0 * CONTROLS_TILE_H + 2.0 * 8.0 + 13.0;
/// The Stats page: a row of five tiles, then two panels (usage history and the busiest programs), and one standard gap below.
pub(crate) const STATS_TILE_H: f32 = 46.0;
pub(crate) const STATS_PANEL_H: f32 = 78.0;
pub(crate) const STATS_H: f32 = TOP + STATS_TILE_H + GAP + STATS_PANEL_H + GAP_L;
/// Transparent margin each side of the body, room for the flared top corners.
pub(crate) const EAR: f32 = 19.0;
/// The closed notch in minimal mode: a thin line in a taller, transparent window so it is easy to hover.
pub(crate) const MINIMAL: Vec2 = vec2(96.0, 6.0);
pub(crate) const MINIMAL_WIN_H: f32 = 14.0;
pub(crate) const TOAST: Vec2 = vec2(300.0, 44.0);
// Outer margins sit on a 4 px grid. Proportions use the golden ratio, and inner gaps come from the Fibonacci scale
// (3, 5, 8, 13, 21, 34), whose neighbouring steps keep that ratio, so nested paddings never look arbitrary.
// The tests at the bottom of this file pin these numbers.
pub(crate) const PHI: f32 = std::f32::consts::GOLDEN_RATIO;
/// Left and right margin of every screen.
pub(crate) const MARGIN: f32 = 16.0;
/// Content starts one Fibonacci step (5) below the tab bar, which ends at y = 30.
pub(crate) const TOP: f32 = 35.0;
/// Fibonacci steps for the gaps between things.
pub(crate) const GAP_S: f32 = 5.0;
pub(crate) const GAP: f32 = 8.0;
pub(crate) const GAP_L: f32 = 13.0;
/// Text inset inside a list row or a settings group.
pub(crate) const ROW_PAD: f32 = 8.0;
/// List rows are 22 px tall on a 24 px pitch.
pub(crate) const ROW_H: f32 = 22.0;
pub(crate) const ROW_PITCH: f32 = 24.0;
/// The clipboard's search field and the Clear button beside it.
pub(crate) const CLIP_SEARCH_H: f32 = 20.0;
pub(crate) const CLIP_CLEAR_W: f32 = 56.0;
/// First row of the clipboard list (below its search field) and of the apps list (below 20 px chips).
pub(crate) const CLIP_TOP: f32 = TOP + CLIP_SEARCH_H + GAP_S;
pub(crate) const APPS_TOP: f32 = TOP + 20.0 + GAP_S;
/// The clipboard page grows with its history from three rows to nine, one for each of Ctrl+1 to Ctrl+9; then it scrolls.
/// It does not follow the search, so the page keeps its size while the user types.
pub(crate) fn clip_rows(items: usize) -> usize {
    items.clamp(3, 9)
}
pub(crate) fn clip_h(items: usize) -> f32 {
    OPEN_H + (clip_rows(items) - 3) as f32 * ROW_PITCH
}
/// Settings rows are 21 px; the General page has four rows per column and the accent colour row under them.
pub(crate) const SETTINGS_ROW: f32 = 21.0;
pub(crate) const SETTINGS_GENERAL_H: f32 = APPS_TOP + 5.0 * SETTINGS_ROW + GAP_S + MARGIN;
/// The Dock page has a fifth row above its icon size row.
pub(crate) const SETTINGS_DOCK_H: f32 = SETTINGS_GENERAL_H + SETTINGS_ROW;
/// Month grid: weekday letters, first row, row pitch and the radius of the disc behind today.
pub(crate) const CAL_TOP: f32 = TOP + 35.0;
pub(crate) const CAL_ROW_H: f32 = 13.0;
pub(crate) const CAL_DISC: f32 = 8.5;

/// The content width cut in the golden ratio with a Fibonacci gutter between the parts: (major, minor).
pub(crate) fn phi_columns() -> (f32, f32) {
    let w = OPEN_W - 2.0 * MARGIN - GAP_L;
    let minor = w / (1.0 + PHI);
    (w - minor, minor)
}
/// A tab icon is 14 px (a 16 px drawing scaled by `ui::icon_fit`), with one Fibonacci step (5 px) above and below: 14 + 2 x 5.
pub(crate) const TAB_PILL_H: f32 = 24.0;
/// A tab that is not chosen is an icon in a pill the height plus one Fibonacci step (5) wide. The chosen tab grows to also
/// show its name beside the icon.
pub(crate) const TAB_W: f32 = 29.0;
/// Space between the tab groups: a Fibonacci step.
pub(crate) const GROUP_GAP: f32 = 8.0;
/// The track around the pills: the pill inset is 2 px, so its height is the pill height + 4.
pub(crate) const TAB_INSET: f32 = 2.0;

/// The width of the chosen tab: the icon cell, the name, and one standard gap after it.
pub(crate) fn tab_open_w(label_w: f32) -> f32 {
    TAB_W - GAP_S + 2.0 + label_w + GAP
}

/// Left edge of each tab inside the track, with a gap before every group after the first. `groups` says which group
/// each tab is in, in order.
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
    fn content_columns_follow_the_golden_ratio() {
        let (major, minor) = phi_columns();
        assert!((major / minor - PHI).abs() < 0.005, "{major} : {minor}");
        assert!((major + minor + GAP_L - (OPEN_W - 2.0 * MARGIN)).abs() < 0.01);
        // the timer's controls (presets, stepper, reset) end inside the wide column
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
        // a 16 px drawing scaled to fit leaves one Fibonacci step (5 px) above and below
        assert_eq!(TAB_PILL_H - 16.0 * ui::icon_fit(TAB_PILL_H), 2.0 * GAP_S);
        // a collapsed pill is the height plus one Fibonacci step
        assert_eq!(TAB_W, TAB_PILL_H + GAP_S);
        // gaps come from the Fibonacci scale
        assert!([3.0, 5.0, 8.0, 13.0, 21.0, 34.0].contains(&GROUP_GAP));
        // the bar leaves room for both privacy dots and the battery readout on its right (leftmost at x = 302), with the
        // biggest group open and the widest name chosen ("Clipboard" in bold 11 px is about 56 px wide)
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
