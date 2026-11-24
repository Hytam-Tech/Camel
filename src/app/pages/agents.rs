use crate::agents::Status;
use crate::app::Notch;
use crate::prelude::*;
use std::time::Duration;

const ROWS: usize = 3;

/// "now", "5m" or "2h": how long ago the session last did something.
fn ago(secs: u64) -> String {
    match secs {
        0..60 => "now".to_owned(),
        60..3600 => format!("{}m", secs / 60),
        _ => format!("{}h", secs / 3600),
    }
}

impl Notch {
    /// The Claude Code sessions on this PC: the project and title of each, and whether it works, waits for you or is done.
    /// Nothing is installed into Claude Code; the list comes from the transcripts it writes on this PC.
    pub(crate) fn tab_agents(&mut self, ui: &mut egui::Ui, o: egui::Pos2, a: f32) {
        let p = ui.painter().clone();
        let middle = o + vec2(OPEN_W / 2.0, 92.0);
        if !self.settings.agents {
            p.text(middle, Align2::CENTER_CENTER, "Claude Code sessions are off. Turn them on in Settings.", font(12.0), fade(DIM, a));
            return;
        }
        if !self.agents.installed {
            p.text(middle, Align2::CENTER_CENTER, "Claude Code was not found on this PC.", font(12.0), fade(DIM, a));
            return;
        }
        let used = self.agents.tokens();
        if used.input + used.output > 0 {
            let text = format!("Today  {} in  \u{b7}  {} out", crate::tokens::compact(used.input), crate::tokens::compact(used.output));
            p.text(o + vec2(OPEN_W / 2.0, OPEN_H - 14.0), Align2::CENTER_CENTER, text, font(10.5), fade(DIM, a));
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
            // a click opens the folder the session works in
            if let Some(folder) = &s.folder {
                let resp = hit(ui, &format!("agent{slot}"), row).on_hover_text(format!("Open {}", folder.display()));
                if resp.clicked() {
                    crate::spotlight::launch(folder);
                }
            }
            let (color, label) = match s.status {
                Status::Working => (accent_color(), "Working"),
                Status::Waiting => (ORANGE, "Needs you"),
                Status::Done => (GREEN, "Done"),
            };
            // a working session breathes, so it reads as alive from across the room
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
