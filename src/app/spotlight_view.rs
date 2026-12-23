//! The Spotlight search box (global hotkey): query field, result list, keyboard navigation.

use crate::app::Notch;
use crate::prelude::*;
use crate::{actions, spotlight};

/// Twice the size it is drawn at.
const SPOT_ICON_PX: i32 = 52;

/// The shell may answer with a larger picture, which would come out jagged.
fn shrink((size, rgba): ([usize; 2], Vec<u8>)) -> Option<([usize; 2], Vec<u8>)> {
    let full = image::RgbaImage::from_raw(size[0] as u32, size[1] as u32, rgba)?;
    let side = SPOT_ICON_PX as u32;
    Some(([side as usize; 2], image::imageops::resize(&full, side, side, image::imageops::FilterType::Triangle).into_raw()))
}

impl Notch {
    /// On a worker thread: the shell takes up to hundreds of ms for a `.lnk`. Failures are cached as `None`.
    fn spot_icon(&mut self, ctx: &egui::Context, path: &std::path::Path) {
        while let Ok((p, rgba)) = self.spot_icon_rx.try_recv() {
            let tex = rgba.map(|(size, px): ([usize; 2], Vec<u8>)| {
                ctx.load_texture("spot_icon", egui::ColorImage::from_rgba_unmultiplied(size, &px), egui::TextureOptions::LINEAR)
            });
            self.spot_icons.insert(p, tex);
            ctx.request_repaint();
        }
        if !self.spot_icons.contains_key(path) && self.spot_icons_asked.insert(path.to_path_buf()) {
            let (tx, path) = (self.spot_icon_tx.clone(), path.to_path_buf());
            std::thread::spawn(move || {
                // a Start app has no file to ask about
                let start_app = || crate::shell_icon::image_rgba(&path.to_string_lossy(), SPOT_ICON_PX).and_then(shrink);
                let _ = tx.send((path.clone(), crate::shell_icon::icon_rgba(&path).or_else(start_app)));
            });
        }
    }

    pub(crate) fn draw_spotlight(&mut self, ui: &mut egui::Ui, rect: Rect, a: f32) {
        let ctx = ui.ctx().clone();
        let o = rect.min;
        let p = ui.painter().clone();

        let (down, up, enter, esc) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::ArrowDown),
                i.consume_key(Modifiers::NONE, Key::ArrowUp),
                i.consume_key(Modifiers::NONE, Key::Enter),
                i.consume_key(Modifiers::NONE, Key::Escape),
            )
        });
        let n = self.spot.hits.len();
        if n > 0 {
            if down {
                (self.spot.sel, self.spot.armed) = ((self.spot.sel + 1) % n, None);
            }
            if up {
                (self.spot.sel, self.spot.armed) = ((self.spot.sel + n - 1) % n, None);
            }
        }
        if esc {
            self.spot.open = false;
        }
        if enter {
            self.activate(self.spot.sel);
        }

        ui::icon_search(&p, o + vec2(28.0, 25.0), fade(GRAY, a));
        let edit_rect = Rect::from_min_size(o + vec2(50.0, 8.0), vec2(SPOT_W - 70.0, 36.0));
        // a copy: with the string taken out, every frame looks like a keystroke and resets the selection
        let mut query = self.spot.query.clone();
        let resp = ui.put(
            edit_rect,
            egui::TextEdit::singleline(&mut query)
                .font(font(20.0))
                .frame(egui::Frame::NONE)
                .desired_width(edit_rect.width())
                .hint_text(egui::RichText::new("Spotlight Search").color(fade(DIM, a)))
                .text_color(fade(Color32::WHITE, a))
                .align(egui::Align2::LEFT_CENTER),
        );
        if !resp.has_focus() {
            resp.request_focus();
        }
        let typed = query != self.spot.query;
        if typed || self.spot.rates_version != crate::rates::version() {
            self.spot.rates_version = crate::rates::version();
            let extras = self.search_extras();
            self.spot.hits = crate::start::with(|store| spotlight::search(spotlight::index(), &query, &extras, store, 5));
            if typed {
                self.spot.armed = None;
                self.spot.sel = 0;
            }
        }
        self.spot.query = query;

        if self.spot.hits.is_empty() {
            return;
        }
        p.line_segment([o + vec2(0.0, 52.0), o + vec2(SPOT_W, 52.0)], Stroke::new(1.0, fade(fill(22), a)));
        // before the row loop, which borrows self
        let icon_paths: Vec<std::path::PathBuf> = self
            .spot
            .hits
            .iter()
            .filter(|h| matches!(h.kind, spotlight::Kind::App | spotlight::Kind::File) && !h.path.as_os_str().is_empty())
            .map(|h| h.path.clone())
            .collect();
        for path in &icon_paths {
            self.spot_icon(&ctx, path);
        }
        let mut clicked = None;
        for (i, h) in self.spot.hits.iter().enumerate() {
            let row = Rect::from_min_size(o + vec2(8.0, 58.0 + i as f32 * 40.0), vec2(SPOT_W - 16.0, 36.0));
            let selected = i == self.spot.sel;
            let armed = self.spot.armed == Some(i);
            if selected {
                p.rect_filled(row, 9.0, fade(if armed { RED } else { accent_color() }, a));
            }
            let ic = Rect::from_center_size(pos2(row.left() + 22.0, row.center().y), Vec2::splat(24.0));
            let real = self.spot_icons.get(&h.path).and_then(|o| o.as_ref());
            if let Some(tex) = real {
                p.image(tex, ic, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), fade(Color32::WHITE, a));
            } else {
                let (bg, glyph): (Color32, fn(&egui::Painter, egui::Pos2, Color32)) = match h.kind {
                    spotlight::Kind::Calc => (ORANGE, ui::icon_calc),
                    spotlight::Kind::App => (accent_color(), ui::icon_app),
                    spotlight::Kind::Setting => (Color32::from_gray(99), ui::icon_gear),
                    spotlight::Kind::File => (Color32::from_gray(99), ui::icon_file),
                    spotlight::Kind::Web => (GREEN, ui::icon_search),
                    spotlight::Kind::Action => h.action.as_ref().map_or((Color32::from_gray(99), ui::icon_close), action_style),
                };
                ui::tile(&p, ic, fade(if selected { fill(46) } else { bg }, a));
                ui::scaled(&p, ic.center(), ui::icon_fit(ic.height()), || glyph(&p, ic.center(), fade(Color32::WHITE, a)));
            }
            let sub = if selected { fill(190) } else { GRAY };
            let q = p.with_clip_rect(Rect::from_x_y_ranges(row.left() + 42.0..=row.right() - 92.0, row.top()..=row.bottom()));
            let y = if h.detail.is_empty() { row.center().y - 8.0 } else { row.top() + 4.0 };
            q.text(pos2(row.left() + 42.0, y), Align2::LEFT_TOP, &h.title, bold(13.0), fade(Color32::WHITE, a));
            if armed {
                q.text(pos2(row.left() + 42.0, row.top() + 20.0), Align2::LEFT_TOP, "Press Enter again to confirm", font(10.0), fade(Color32::WHITE, a));
            } else if !h.detail.is_empty() {
                q.text(pos2(row.left() + 42.0, row.top() + 20.0), Align2::LEFT_TOP, &h.detail, font(10.0), fade(sub, a));
            }
            let kind = match h.kind {
                spotlight::Kind::Calc => "Copy result",
                spotlight::Kind::App => "Application",
                spotlight::Kind::Setting => "Setting",
                spotlight::Kind::File => "File",
                spotlight::Kind::Web => "Web",
                spotlight::Kind::Action => {
                    if armed {
                        "Confirm"
                    } else {
                        "Action"
                    }
                }
            };
            if selected {
                let right = row.right() - 12.0;
                let key = p.layout_no_wrap("↩".into(), bold(11.0), fade(Color32::WHITE, a));
                let kw = key.size().x.max(11.0) + 10.0;
                let cap = Rect::from_min_size(pos2(right - kw, row.center().y - 10.0), vec2(kw, 20.0));
                p.rect_filled(cap, 5.0, fade(fill(255), a * 0.22));
                p.galley(cap.center() - key.size() / 2.0, key, fade(Color32::WHITE, a));
                let label = p.layout_no_wrap(kind.into(), font(10.0), fade(fill(220), a));
                p.galley(pos2(cap.left() - 8.0 - label.size().x, row.center().y - label.size().y / 2.0), label, fade(fill(220), a));
            } else {
                p.text(pos2(row.right() - 12.0, row.center().y), Align2::RIGHT_CENTER, kind, font(10.0), fade(DIM, a));
            }

            if ui.interact(row, ui.scope_id().with(("hit", i)), Sense::click()).clicked() {
                clicked = Some(i);
            }
        }
        if let Some(i) = clicked {
            self.activate(i);
        }
    }
}

fn action_style(a: &actions::Action) -> (Color32, fn(&egui::Painter, egui::Pos2, Color32)) {
    use crate::actions::Action::*;
    match a {
        Lock => (accent_color(), ui::icon_lock),
        Sleep => (Color32::from_rgb(94, 92, 230), ui::icon_sleep),
        Restart => (ORANGE, ui::icon_power),
        Shutdown => (RED, ui::icon_power),
        SignOut => (Color32::from_gray(99), ui::icon_power),
        KeepAwake => (GREEN, ui::icon_sun),
        Timer(_) => (ORANGE, ui::icon_timer),
        Kill(_) => (RED, ui::icon_close),
        Mute(false) => (Color32::from_gray(99), ui::icon_speaker),
        Mute(true) => (RED, ui::icon_mic),
        Note(_) | OpenNotes => (ORANGE, ui::icon_clipboard),
        Update => (GREEN, ui::icon_app),
        Diagnostics => (GRAY, ui::icon_app),
        Ocr | CopyText(_) => (accent_color(), ui::icon_clipboard),
        Qr(_) => (Color32::from_gray(99), ui::icon_grid),
        Weather | City(_) => (accent_color(), ui::icon_cloud),
        Remind(_) | Snooze => (ORANGE, ui::icon_timer),
        Done(_) => (GREEN, ui::icon_timer),
    }
}
