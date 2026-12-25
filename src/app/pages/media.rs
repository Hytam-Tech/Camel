use crate::app::Notch;
use crate::media;
use crate::prelude::*;

impl Notch {
    pub(crate) fn tab_media(&mut self, ui: &mut egui::Ui, o: egui::Pos2, m: &media::State, a: f32, time: f32) {
        let p = ui.painter().clone();
        let accent = self.accent();
        let play = ui.ctx().animate_bool_with_time(ui.scope_id().with("play"), m.playing, 0.3);
        let side = 72.0 * (0.85 + 0.15 * play);
        let block_h = 75.0 + 18.0;
        let art = Rect::from_center_size(o + vec2(MARGIN + 36.0, TOP + block_h / 2.0), Vec2::splat(side));
        if self.art_tex.is_some() {
            ui::glow(&p, art.center(), 58.0, fade(accent, 0.42 * play * a));
        }
        match &self.art_tex {
            Some((_, tex, _)) => egui::Image::new(tex).corner_radius(11).tint(fade(Color32::WHITE, a)).paint_at(ui, art),
            None => {
                p.rect_filled(art, 11.0, fade(fill(14), a));
                ui::music_note(&p, art.center(), fade(DIM, a), art.width() / 72.0 * 2.3);
            }
        }
        if self.art_tex.is_some() {
            p.rect_stroke(art, 11.0, Stroke::new(1.0, fade(fill(28), a)), StrokeKind::Inside);
        }
        if let Some((_, tex)) = &self.logo_tex {
            egui::Image::new(tex).tint(fade(Color32::WHITE, a)).paint_at(ui, Rect::from_center_size(art.right_bottom() - vec2(8.0, 8.0), Vec2::splat(20.0)));
        }
        if m.players > 1 {
            let tip = format!("Playing from {}. Click to switch player.", m.source);
            if hit(ui, "art", art).on_hover_text(tip).clicked() {
                self.media.send(media::Cmd::NextPlayer);
            }
        }

        let x0 = o.x + MARGIN + 72.0 + GAP_L;
        let x1 = o.x + OPEN_W - MARGIN;
        let pos = m.position();
        let has_lyrics = self.settings.lyrics && m.lyrics.is_some();
        if has_lyrics {
            let button = Rect::from_center_size(pos2(x1 - 11.0, o.y + TOP + 9.0), Vec2::splat(22.0));
            let resp = hit(ui, "lyrics-toggle", button).on_hover_text(if self.lyrics_view { "Show the player" } else { "Show lyrics" });
            let tint = crate::widgets::lyric_tint(accent);
            if self.lyrics_view {
                p.circle_filled(button.center(), 11.0, fade(tint, 0.2 * a));
            }
            if resp.hovered() {
                p.circle_filled(button.center(), 11.0, fade(fill(26), a));
            }
            ui::icon_lyrics(&p, button.center(), fade(if self.lyrics_view { tint } else { Color32::WHITE }, a));
            if resp.clicked() {
                self.lyrics_view = !self.lyrics_view;
            }
        }
        let view = ui.ctx().animate_bool_with_time(ui.scope_id().with("lyrics-view"), has_lyrics && self.lyrics_view, 0.2);
        if view > 0.0 {
            self.draw_lyrics(ui, o, (x0, x1 - 26.0), m, a * view);
        }
        if view >= 1.0 {
            return;
        }
        let a = a * (1.0 - view);
        let (title, artist) = if m.title.is_empty() { ("Not playing", "") } else { (m.title.as_str(), m.artist.as_str()) };
        let text_w = x1 - x0 - if has_lyrics { 26.0 } else { 0.0 };
        ui::marquee(&p, pos2(x0, o.y + TOP), text_w, title, bold(14.0), fade(Color32::WHITE, a), time);
        ui::marquee(&p, pos2(x0, o.y + TOP + 20.0), text_w, artist, font(12.0), fade(GRAY, a), time);

        if m.dur > 0.0 {
            let cy = o.y + TOP + 50.0;
            let bar = Rect::from_x_y_ranges(x0 + 36.0..=x1 - 40.0, cy - 6.0..=cy + 6.0);
            if let Some(f) = seek_bar(ui, bar, pos / m.dur, a) {
                self.media.send(media::Cmd::Seek(f * m.dur));
            }
            p.text(pos2(x0, cy), Align2::LEFT_CENTER, fmt_time(pos), font(11.0), fade(GRAY, a));
            p.text(pos2(x1, cy), Align2::RIGHT_CENTER, format!("-{}", fmt_time((m.dur - pos).max(0.0))), font(11.0), fade(GRAY, a));
        }

        let cy = o.y + TOP + 75.0;
        let cx = (x0 + x1) / 2.0;
        let control = |ui: &mut egui::Ui, name: &str, dx: f32, size: f32, icon: fn(&egui::Painter, egui::Pos2, Color32)| {
            let r = Rect::from_center_size(pos2(cx + dx, cy), Vec2::splat(size));
            let resp = hit(ui, name, r);
            if resp.hovered() {
                p.circle_filled(r.center(), size / 2.0, fade(fill(26), a));
            }
            icon(&p, r.center(), fade(Color32::WHITE, a));
            resp.clicked()
        };
        if control(ui, "prev", -38.0, 28.0, ui::icon_prev) {
            self.media.send(media::Cmd::Prev);
        }
        let toggled = if m.playing { control(ui, "toggle", 0.0, 36.0, ui::icon_pause) } else { control(ui, "toggle", 0.0, 36.0, ui::icon_play) };
        if toggled {
            self.media.send(media::Cmd::Toggle);
        }
        if control(ui, "next", 38.0, 28.0, ui::icon_next) {
            self.media.send(media::Cmd::Next);
        }
    }

    fn draw_lyrics(&mut self, ui: &mut egui::Ui, o: egui::Pos2, (x0, x1): (f32, f32), m: &media::State, a: f32) {
        let Some(lines) = m.lyrics.as_deref() else { return };
        let (video, dur) = (m.position(), m.dur);
        // a music video starts before the song does
        let pos = video - m.intro;
        const LINE_H: f32 = 24.0;
        let p = ui.painter().clone();
        // above the middle: one sung line stays in sight and two show what comes next
        let center = o.y + TOP + 32.0;
        let tint = crate::widgets::lyric_tint(self.accent());
        let region = Rect::from_x_y_ranges(x0 - 4.0..=x1 + 4.0, o.y + TOP - 4.0..=o.y + TOP + 92.0);
        let clip = p.with_clip_rect(region);

        let current = lines.partition_point(|(t, _)| *t <= pos + 0.25) as f32 - 1.0;
        let dt = ui.input(|i| i.stable_dt).min(0.1);
        self.lyric_pos =
            if (current - self.lyric_pos).abs() > 6.0 { current } else { self.lyric_pos + (current - self.lyric_pos) * (1.0 - (-dt * 10.0).exp()) };
        if (current - self.lyric_pos).abs() > 0.01 {
            ui.ctx().request_repaint();
        } else if let Some((t, _)) = lines.get((current + 1.0) as usize) {
            let wait = *t - 0.25 - pos;
            if wait.is_finite() && wait > 0.0 {
                ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(wait));
            }
        }

        let first = (self.lyric_pos - 3.0).floor().max(0.0) as usize;
        let last = ((self.lyric_pos + 3.0).ceil().max(0.0) as usize).min(lines.len().saturating_sub(1));
        let width = x1 - x0;
        let shown = |i: usize, text: &str| if text.is_empty() && (i as f32 - self.lyric_pos).abs() < 0.5 { "♪".to_owned() } else { text.to_owned() };
        // one size for every line: a gliding size would re-wrap the text every frame
        const SIZE: f32 = 14.0;
        let height = |i: usize, text: &str| p.layout(shown(i, text), bold(SIZE), Color32::WHITE, width).size().y.max(LINE_H - 4.0) + 4.0;
        // the fraction of `lyric_pos` slides the whole stack, so the glide stays smooth
        let range: Vec<usize> = (first..=last).collect();
        let heights: Vec<f32> = range.iter().map(|&i| lines.get(i).map_or(LINE_H, |l| height(i, &l.1))).collect();
        let base = (self.lyric_pos.floor().max(0.0) as usize).clamp(first, last);
        let frac = self.lyric_pos - base as f32;
        let mut mid = vec![0.0f32; range.len()];
        let at = base - first;
        for k in at + 1..range.len() {
            mid[k] = mid[k - 1] + (heights[k - 1] + heights[k]) / 2.0;
        }
        for k in (0..at).rev() {
            mid[k] = mid[k + 1] - (heights[k + 1] + heights[k]) / 2.0;
        }
        let slide = frac * if at + 1 < range.len() { (heights[at] + heights[at + 1]) / 2.0 } else { LINE_H };
        for (k, &i) in range.iter().enumerate() {
            let Some((start, text)) = lines.get(i) else { continue };
            let d = i as f32 - self.lyric_pos;
            let near = (1.0 - d.abs()).clamp(0.0, 1.0);
            let text = shown(i, text);
            if text.is_empty() {
                continue;
            }
            let y = center + mid[k] - slide;
            let hover_rect = Rect::from_min_size(pos2(x0 - 4.0, y - heights[k] / 2.0), vec2(width + 8.0, heights[k])).intersect(region);
            let tip = if dur > 0.0 { "Click to jump here." } else { "Click the line you hear to sync." };
            let resp = hit(ui, &format!("line{i}"), hover_rect).on_hover_text(tip);
            if resp.clicked() {
                self.media.send(media::Cmd::Seek(*start + m.intro));
            }
            // the sung line is coloured; the others are white, the past ones fainter than the coming ones
            let rest = if d < 0.0 { 0.28 } else { (0.66 - 0.16 * d).max(0.25) };
            let mut alpha = rest + (1.0 - rest) * near;
            if resp.hovered() {
                p.rect_filled(hover_rect, 6.0, fade(fill(16), a));
                alpha = alpha.max(0.9);
            }
            let color = fade(Color32::WHITE.lerp_to_gamma(tint, near), alpha * a);
            let galley = p.layout(text, bold(SIZE), color, width);
            clip.galley(pos2(x0, y - galley.size().y / 2.0), galley, color);
        }

        if dur <= 0.0 {
            return;
        }
        let bar = Rect::from_x_y_ranges(x0..=x1 + 26.0, o.y + TOP + 95.0..=o.y + TOP + 97.0);
        p.rect_filled(bar, 1.0, fade(fill(24), a));
        let done = (video / dur).clamp(0.0, 1.0) as f32;
        p.rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * done, bar.height())), 1.0, fade(tint, a));
    }
}
