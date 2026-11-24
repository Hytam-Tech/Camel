use crate::app::Notch;
use crate::prelude::*;

const MAX_CARDS: usize = 3;
const MAX_ROWS: usize = 5;

impl Notch {
    /// One card for each plugin: its name, the lines it set with `rows()` and, in red, what went wrong with it.
    /// With no plugin, a hint where to put one.
    pub(crate) fn tab_plugins(&mut self, ui: &mut egui::Ui, o: egui::Pos2, a: f32) {
        let p = ui.painter().clone();
        let middle = o + vec2(OPEN_W / 2.0, 92.0);
        if !self.settings.plugins {
            p.text(middle, Align2::CENTER_CENTER, "Plugins are off. Turn them on in Settings.", font(12.0), fade(DIM, a));
            return;
        }
        let views = self.plugins.views();
        if views.is_empty() {
            let folder = crate::plugins::plugins_dir();
            let area = Rect::from_center_size(middle, vec2(OPEN_W - 2.0 * MARGIN, 40.0));
            let resp = hit(ui, "pluginsdir", area).on_hover_text("Open the plugins folder");
            p.text(
                middle - vec2(0.0, 8.0),
                Align2::CENTER_CENTER,
                "No plugins yet. A plugin is a folder with plugin.json and main.rhai.",
                font(12.0),
                fade(DIM, a),
            );
            p.text(
                middle + vec2(0.0, 10.0),
                Align2::CENTER_CENTER,
                "Click here to open the plugins folder",
                font(11.0),
                fade(if resp.hovered() { Color32::WHITE } else { GRAY }, a),
            );
            if resp.clicked()
                && let Some(dir) = folder
            {
                let _ = std::fs::create_dir_all(&dir);
                crate::spotlight::launch(&dir);
            }
            return;
        }
        let shown = views.len().min(MAX_CARDS);
        let w = (OPEN_W - 2.0 * MARGIN - GAP * (shown - 1) as f32) / shown as f32;
        for (i, v) in views.iter().take(shown).enumerate() {
            let card = Rect::from_min_size(o + vec2(MARGIN + i as f32 * (w + GAP), TOP), vec2(w, OPEN_H - TOP - GAP_S));
            p.rect_filled(card, 10.0, fade(fill(14), a));
            let clip = p.with_clip_rect(card.shrink(ROW_PAD));
            let tip = if v.hosts.is_empty() { "No network access".to_owned() } else { format!("Reaches {}", v.hosts.join(", ")) };
            let head = Rect::from_min_size(card.min, vec2(w, 22.0));
            hit(ui, &format!("plugin{i}"), head).on_hover_text(tip);
            clip.text(card.min + vec2(ROW_PAD, 12.0), Align2::LEFT_CENTER, &v.name, bold(11.5), fade(Color32::WHITE, a));
            if let Some(e) = &v.error {
                clip.text(card.min + vec2(ROW_PAD, 32.0), Align2::LEFT_TOP, shorten(e, 60), font(10.0), fade(RED, a));
                continue;
            }
            for (r, (label, value)) in v.rows.iter().take(MAX_ROWS).enumerate() {
                let y = card.top() + 28.0 + r as f32 * 13.5;
                clip.text(pos2(card.left() + ROW_PAD, y), Align2::LEFT_CENTER, label, font(10.5), fade(GRAY, a));
                clip.text(pos2(card.right() - ROW_PAD, y), Align2::RIGHT_CENTER, value, bold(10.5), fade(Color32::WHITE, a));
            }
            if v.rows.is_empty() {
                clip.text(card.min + vec2(ROW_PAD, 32.0), Align2::LEFT_TOP, "Nothing to show yet", font(10.5), fade(DIM, a));
            }
        }
    }
}
