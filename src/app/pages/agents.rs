use crate::activity::{self, Ai};
use crate::agents::Status;
use crate::app::Notch;
use crate::prelude::*;
use chrono::{Datelike, Days, Local, NaiveDate};
use std::time::Duration;

const ROWS: usize = 3;

/// "now", "5m" or "2h".
fn ago(secs: u64) -> String {
    match secs {
        0..60 => "now".to_owned(),
        60..3600 => format!("{}m", secs / 60),
        _ => format!("{}h", secs / 3600),
    }
}

fn ai_color(ai: Ai) -> Color32 {
    match ai {
        Ai::Claude => Color32::from_rgb(217, 119, 87),
        Ai::Gpt => Color32::from_rgb(16, 185, 145),
        Ai::Gemini => Color32::from_rgb(76, 141, 246),
        Ai::Other => Color32::from_rgb(155, 140, 185),
    }
}

fn cell_color(ai: Option<Ai>, level: usize) -> Color32 {
    ai.map_or(fill(18), |ai| fade(ai_color(ai), [0.0, 0.35, 0.55, 0.78, 1.0][level]))
}

/// "Tue, Dec 22  ·  Claude 1.2M  ·  OpenAI 30.0K".
fn day_text(date: NaiveDate, day: &activity::Day) -> String {
    let mut text = date.format("%a, %b %-d").to_string();
    for ai in Ai::ALL {
        let n = day[ai as usize].total();
        if n > 0 {
            text += &format!("  \u{b7}  {} {}", ai.name(), crate::tokens::compact(n));
        }
    }
    if activity::day_total(day) == 0 { text + "  \u{b7}  no AI used" } else { text + " tokens" }
}

/// A name is left out where the next would run into it.
fn month_labels(first: NaiveDate) -> Vec<(usize, String)> {
    let starts: Vec<NaiveDate> = (0..HEAT_WEEKS).filter_map(|w| first.checked_add_days(Days::new(7 * w as u64))).collect();
    let mut labels: Vec<(usize, String)> = Vec::new();
    for (w, d) in starts.iter().enumerate() {
        if w == 0 || starts[w - 1].month() != d.month() {
            if labels.last().is_some_and(|(at, _)| w - at < 2) {
                labels.pop();
            }
            labels.push((w, d.format("%b").to_string()));
        }
    }
    labels
}

impl Notch {
    fn heatmap(&self, ui: &mut egui::Ui, o: egui::Pos2, a: f32) {
        let p = ui.painter().clone();
        let grid = Rect::from_min_size(o + vec2(OPEN_W - MARGIN - HEAT_W, HEAT_TOP), vec2(HEAT_W, 7.0 * HEAT_PITCH - 3.0));
        let Some(history) = self.agents.activity() else {
            p.text(grid.center(), Align2::CENTER_CENTER, "Adding up the past months\u{2026}", font(12.0), fade(DIM, a));
            return;
        };
        let today = Local::now().date_naive();
        let first = activity::first_day(today, HEAT_WEEKS);
        let date_at = |week: usize, row: usize| first.checked_add_days(Days::new((7 * week + row) as u64)).filter(|d| *d <= today);
        let shown = || history.range(first..=today).map(|(_, day)| day);
        let marks = activity::thresholds(shown().map(activity::day_total));

        for (week, name) in month_labels(first) {
            p.text(pos2(grid.left() + week as f32 * HEAT_PITCH, grid.top() - GAP), Align2::LEFT_CENTER, name, font(9.0), fade(DIM, a));
        }
        for (row, name) in [(1, "Mon"), (3, "Wed"), (5, "Fri")] {
            let y = grid.top() + row as f32 * HEAT_PITCH + HEAT_CELL / 2.0;
            p.text(pos2(o.x + MARGIN, y), Align2::LEFT_CENTER, name, font(9.0), fade(DIM, a));
        }
        for (week, row) in (0..HEAT_WEEKS).flat_map(|w| (0..7).map(move |r| (w, r))) {
            let Some(date) = date_at(week, row) else { continue };
            let day = history.get(&date).copied().unwrap_or_default();
            let cell = Rect::from_min_size(grid.min + vec2(week as f32, row as f32) * HEAT_PITCH, Vec2::splat(HEAT_CELL));
            p.rect_filled(cell, 2.0, fade(cell_color(activity::dominant(&day), activity::level(activity::day_total(&day), marks)), a));
        }
        let resp = ui.interact(grid, ui.scope_id().with("heatmap"), Sense::hover());
        if let Some(at) = ui.input(|i| i.pointer.hover_pos()).filter(|at| grid.contains(*at)) {
            let cell = (at - grid.min) / HEAT_PITCH;
            if let Some(date) = date_at(cell.x as usize, (cell.y as usize).min(6)) {
                resp.on_hover_text(day_text(date, &history.get(&date).copied().unwrap_or_default()));
            }
        }

        let y = o.y + HEAT_LEGEND_Y;
        let mut x = o.x + MARGIN;
        let used: Vec<Ai> = Ai::ALL.into_iter().filter(|ai| shown().any(|day| day[*ai as usize].total() > 0)).collect();
        for ai in &used {
            p.rect_filled(Rect::from_center_size(pos2(x + HEAT_CELL / 2.0, y), Vec2::splat(HEAT_CELL)), 2.0, fade(ai_color(*ai), a));
            x = p.text(pos2(x + HEAT_CELL + GAP_S, y), Align2::LEFT_CENTER, ai.name(), font(10.0), fade(GRAY, a)).right() + GAP_L;
        }
        if used.is_empty() {
            p.text(pos2(x, y), Align2::LEFT_CENTER, "No AI use found yet", font(10.0), fade(DIM, a));
        }
        let more = p.text(pos2(o.x + OPEN_W - MARGIN, y), Align2::RIGHT_CENTER, "More", font(10.0), fade(DIM, a));
        let scale = more.left() - GAP_S - 5.0 * HEAT_PITCH + 3.0;
        for level in 0..5 {
            let cell = Rect::from_center_size(pos2(scale + level as f32 * HEAT_PITCH + HEAT_CELL / 2.0, y), Vec2::splat(HEAT_CELL));
            let ai = used.first().copied().unwrap_or(Ai::Other);
            p.rect_filled(cell, 2.0, fade(cell_color((level > 0).then_some(ai), level), a));
        }
        p.text(pos2(scale - GAP_S, y), Align2::RIGHT_CENTER, "Less", font(10.0), fade(DIM, a));
    }

    pub(crate) fn tab_agents(&mut self, ui: &mut egui::Ui, o: egui::Pos2, a: f32) {
        let p = ui.painter().clone();
        if !self.settings.agents {
            p.text(o + vec2(OPEN_W / 2.0, 92.0), Align2::CENTER_CENTER, "Claude Code sessions are off. Turn them on in Settings.", font(12.0), fade(DIM, a));
            return;
        }
        self.heatmap(ui, o, a);
        let middle = o + vec2(OPEN_W / 2.0, TOP + ROW_PITCH + ROW_H / 2.0);
        if !self.agents.installed {
            p.text(middle, Align2::CENTER_CENTER, "Claude Code was not found on this PC.", font(12.0), fade(DIM, a));
            return;
        }
        let used = self.agents.tokens();
        if used.input + used.output > 0 {
            let text = format!("Today  {} in  \u{b7}  {} out", crate::tokens::compact(used.input), crate::tokens::compact(used.output));
            p.text(o + vec2(OPEN_W / 2.0, HEAT_TODAY_Y), Align2::CENTER_CENTER, text, font(10.5), fade(DIM, a));
        }
        let sessions = self.agents.sessions();
        if sessions.is_empty() {
            p.text(middle, Align2::CENTER_CENTER, "No Claude Code session in the last two hours.", font(12.0), fade(DIM, a));
            return;
        }
        let time = ui.input(|i| i.time) as f32;
        if sessions.iter().any(|s| s.status == Status::Working) {
            ui.ctx().request_repaint_after(Duration::from_millis(33));
        }
        for (slot, s) in sessions.iter().take(ROWS).enumerate() {
            let row = Rect::from_min_size(o + vec2(MARGIN, TOP + slot as f32 * ROW_PITCH), vec2(OPEN_W - 2.0 * MARGIN, ROW_H));
            if over(ui, row) {
                p.rect_filled(row, 8.0, fade(fill(18), a));
            }
            let resp = hit(ui, &format!("agent{slot}"), row).on_hover_text("Go to the app it runs in");
            if resp.clicked()
                && !crate::agents::open_app(&s.id)
                && let Some(folder) = &s.folder
            {
                crate::spotlight::launch(folder);
            }
            let (color, label) = match s.status {
                Status::Working => (accent_color(), "Working"),
                Status::Waiting => (ORANGE, "Needs you"),
                Status::Done => (GREEN, "Done"),
            };
            let glow = if s.status == Status::Working { 0.55 + 0.45 * (time * 4.0).sin().abs() } else { 1.0 };
            p.circle_filled(pos2(row.left() + ROW_PAD + 4.0, row.center().y), 3.5, fade(color, a * glow));
            let right = format!("{label}  {}", ago(s.age));
            let right_w = p.layout_no_wrap(right.clone(), font(10.5), Color32::WHITE).size().x;
            p.text(
                pos2(row.right() - ROW_PAD, row.center().y),
                Align2::RIGHT_CENTER,
                right,
                font(10.5),
                fade(if s.status == Status::Done { DIM } else { color }, a),
            );
            let text_x = row.left() + ROW_PAD + 16.0;
            let project_w = p.layout_no_wrap(s.project.clone(), bold(12.0), Color32::WHITE).size().x;
            let clip = Rect::from_x_y_ranges(text_x..=row.right() - ROW_PAD - right_w - GAP, row.y_range());
            let q = p.with_clip_rect(clip);
            q.text(pos2(text_x, row.center().y), Align2::LEFT_CENTER, &s.project, bold(12.0), fade(Color32::WHITE, a));
            q.text(pos2(text_x + project_w + GAP, row.center().y), Align2::LEFT_CENTER, shorten(&s.title, 60), font(11.0), fade(GRAY, a));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cell_shows_the_ai_and_the_amount() {
        assert_eq!(cell_color(None, 0), fill(18));
        assert_eq!(cell_color(Some(Ai::Gemini), 4), ai_color(Ai::Gemini));
        let strength: Vec<u8> = (1..5).map(|l| cell_color(Some(Ai::Claude), l).a()).collect();
        assert!(strength.is_sorted_by(|a, b| a < b), "{strength:?}");
    }

    #[test]
    fn hover_text_names_every_ai() {
        let date = NaiveDate::from_ymd_opt(2026, 12, 22).unwrap();
        let mut day = activity::Day::default();
        assert_eq!(day_text(date, &day), "Tue, Dec 22  \u{b7}  no AI used");
        day[Ai::Claude as usize].input = 1_200_000;
        day[Ai::Gpt as usize].output = 30_000;
        assert_eq!(day_text(date, &day), "Tue, Dec 22  \u{b7}  Claude 1.2M  \u{b7}  OpenAI 30.0K tokens");
    }

    #[test]
    fn month_names_do_not_touch() {
        // May 24 and 31 are the only columns of May; every later month has at least four
        let labels = month_labels(NaiveDate::from_ymd_opt(2026, 5, 24).unwrap());
        assert_eq!(labels.iter().map(|(w, m)| (*w, m.as_str())).take(3).collect::<Vec<_>>(), [(0, "May"), (2, "Jun"), (6, "Jul")]);
        assert_eq!(month_labels(NaiveDate::from_ymd_opt(2026, 5, 31).unwrap())[0], (1, "Jun".to_owned()));
    }
}
