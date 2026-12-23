use crate::app::{Mode, Notch, ToastIcon};
use crate::clipboard::{self, Item};
use crate::paste::Paste;
use crate::prelude::*;

/// Puts an item on the clipboard. False when Windows did not take it (another program holds the clipboard).
fn copy(item: &Item) -> bool {
    let Ok(mut cb) = arboard::Clipboard::new() else { return false };
    match item {
        Item::Text(t) => cb.set_text(t.clone()).is_ok(),
        Item::Image(pic) => pic.to_rgba().is_some_and(|(w, h, rgba)| {
            cb.set_image(arboard::ImageData { width: w as usize, height: h as usize, bytes: std::borrow::Cow::Owned(rgba) }).is_ok()
        }),
    }
}

impl Notch {
    /// Copies entry `i` and starts pasting it into the app that was in front before Camel.
    fn paste_item(&mut self, i: usize) {
        let Some(slot) = self.history.items().get(i) else { return };
        if !copy(&slot.item) {
            self.show_toast(ToastIcon::Clipboard, "Could not copy", "Another program is using the clipboard".to_owned());
            return;
        }
        self.clip_opened = None;
        self.paste = self.last_app.map(Paste::new);
    }

    pub(crate) fn tab_clipboard(&mut self, ui: &mut egui::Ui, o: egui::Pos2, a: f32) {
        let p = ui.painter().clone();
        // the page is drawn a little longer while it fades out; keys and clicks only count while it is open
        let live = self.mode == Mode::Open && self.paste.is_none();
        let typing = ui.input(|i| i.viewport().focused) == Some(true);
        if live && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.close_clipboard();
        }
        let n = self.history.items().len();
        if n == 0 {
            p.text(o + vec2(OPEN_W / 2.0, 86.0), Align2::CENTER_CENTER, "Text and pictures you copy show up here", font(12.0), fade(DIM, a));
            return;
        }

        let clear = Rect::from_min_size(o + vec2(OPEN_W - MARGIN - CLIP_CLEAR_W, TOP), vec2(CLIP_CLEAR_W, CLIP_SEARCH_H));
        let c = hit(ui, "clipclear", clear);
        p.text(
            pos2(clear.right() - ROW_PAD, clear.center().y),
            Align2::RIGHT_CENTER,
            "Clear",
            bold(11.0),
            fade(if c.hovered() { Color32::WHITE } else { GRAY }, a),
        );
        let search = Rect::from_min_max(o + vec2(MARGIN, TOP), pos2(clear.left() - GAP, clear.bottom()));
        p.rect_filled(search, CLIP_SEARCH_H / 2.0, fade(fill(16), a));
        let mut query = self.clip_query.clone();
        let field = search.shrink2(vec2(10.0, 0.0));
        let edit = ui.put(
            field,
            egui::TextEdit::singleline(&mut query)
                .font(font(12.0))
                .frame(egui::Frame::NONE)
                .desired_width(field.width())
                .hint_text(egui::RichText::new("Search. Click a row to paste, right-click to remove").color(fade(DIM, a)))
                .text_color(fade(Color32::WHITE, a)),
        );
        if self.clip_opened.is_some() && !edit.has_focus() {
            edit.request_focus();
        }
        if query != self.clip_query {
            (self.clip_scroll, self.clip_sel) = (0, 0);
            self.clip_query = query;
        }

        let found = self.history.find(&self.clip_query);
        let rows = clip_rows(n);
        let (mut pick, mut remove, mut pin, mut read, mut reveal) = (None, None, None, None, None);
        let (up, down, enter, digit) = ui.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::ArrowUp),
                i.consume_key(Modifiers::NONE, Key::ArrowDown),
                i.consume_key(Modifiers::NONE, Key::Enter),
                (1..=9u8).find(|d| i.consume_key(Modifiers::CTRL, Key::Digit(*d))),
            )
        });
        (self.clip_sel, self.clip_scroll) = clipboard::move_selection(self.clip_sel, self.clip_scroll, i32::from(down) - i32::from(up), rows, found.len());
        if enter {
            pick = found.get(self.clip_sel).copied();
        }
        if let Some(d) = digit {
            pick = found.iter().skip(self.clip_scroll).take(rows).nth(usize::from(d) - 1).copied();
        }

        if found.is_empty() {
            p.text(o + vec2(OPEN_W / 2.0, 96.0), Align2::CENTER_CENTER, "Nothing matches", font(12.0), fade(DIM, a));
        }
        let alive: std::collections::HashSet<u64> =
            self.history.items().iter().filter_map(|s| if let Item::Image(p) = &s.item { Some(p.id) } else { None }).collect();
        self.clip_thumbs.retain(|k, _| alive.contains(k));
        for (slot, &idx) in found.iter().skip(self.clip_scroll).take(rows).enumerate() {
            let row = Rect::from_min_size(o + vec2(MARGIN, CLIP_TOP + slot as f32 * ROW_PITCH), vec2(OPEN_W - 2.0 * MARGIN, ROW_H));
            let resp = hit(ui, &format!("clip{idx}"), row);
            let hover = over(ui, row);
            if typing && self.clip_scroll + slot == self.clip_sel {
                p.rect_filled(row, 8.0, fade(fill(40), a));
            } else if hover {
                p.rect_filled(row, 8.0, fade(fill(22), a));
            }
            let entry = &self.history.items()[idx];
            // the end of the row holds the buttons while hovered, and otherwise the number for Ctrl+1 to Ctrl+9
            let more = matches!(entry.item, Item::Image(_)) || entry.secret.is_some();
            let used = if hover { 36.0 + if more { 40.0 } else { 0.0 } } else { 14.0 };
            let q = p.with_clip_rect(Rect::from_x_y_ranges(row.left() + ROW_PAD..=row.right() - ROW_PAD - used, row.y_range()));
            match &entry.item {
                Item::Text(_) => {
                    let color = if entry.hidden() { GRAY } else { Color32::WHITE };
                    q.text(pos2(row.left() + ROW_PAD, row.center().y), Align2::LEFT_CENTER, entry.line(90), font(12.0), fade(color, a));
                }
                Item::Image(pic) => {
                    let [tw, th] = pic.thumb.0;
                    let tex = self.clip_thumbs.entry(pic.id).or_insert_with(|| {
                        ui.ctx().load_texture(
                            format!("clip-{}", pic.id),
                            egui::ColorImage::from_rgba_unmultiplied(pic.thumb.0, &pic.thumb.1),
                            egui::TextureOptions::LINEAR,
                        )
                    });
                    let s = (30.0 / tw as f32).min(16.0 / th as f32);
                    let thumb = Rect::from_center_size(pos2(row.left() + ROW_PAD + 15.0, row.center().y), vec2(tw as f32 * s, th as f32 * s));
                    egui::Image::new(&*tex).corner_radius(3).tint(fade(Color32::WHITE, a)).paint_at(ui, thumb);
                    q.text(pos2(row.left() + ROW_PAD + 30.0 + GAP, row.center().y), Align2::LEFT_CENTER, entry.line(90), font(12.0), fade(Color32::WHITE, a));
                    if !hover {
                        q.text(pos2(row.right() - ROW_PAD - used, row.center().y), Align2::RIGHT_CENTER, format!("{} KB", pic.kb()), font(10.5), fade(DIM, a));
                    }
                }
            }
            // a pinned row carries a blue dot; hovering shows the Pin / Unpin button
            if entry.pinned {
                p.circle_filled(pos2(row.left() + 4.0, row.center().y), 1.5, fade(accent_color(), a));
            }
            if typing && !hover {
                p.text(pos2(row.right() - ROW_PAD, row.center().y), Align2::RIGHT_CENTER, (slot + 1).to_string(), font(10.5), fade(DIM, a));
            }
            if hover {
                let b = Rect::from_center_size(pos2(row.right() - ROW_PAD - 16.0, row.center().y), vec2(40.0, ROW_H));
                let r = hit(ui, &format!("pin{idx}"), b);
                let col = if r.hovered() { Color32::WHITE } else { GRAY };
                p.text(b.right_center(), Align2::RIGHT_CENTER, if entry.pinned { "Unpin" } else { "Pin" }, bold(10.5), fade(col, a));
                if r.clicked() {
                    pin = Some(idx);
                }
                // a picture can be read for its text (Windows OCR, on this PC), a hidden secret can be shown
                if more {
                    let image = matches!(entry.item, Item::Image(_));
                    let t = Rect::from_center_size(pos2(b.left() - 18.0, row.center().y), vec2(36.0, ROW_H));
                    let (label, tip) = match (image, entry.hidden()) {
                        (true, _) => ("Text", "Copy the text in this picture"),
                        (_, true) => ("Show", "Looks like a secret, so it is hidden here. Pasting gives the original"),
                        _ => ("Hide", "Hide it again"),
                    };
                    let r = hit(ui, &format!("more{idx}"), t).on_hover_text(tip);
                    p.text(t.right_center(), Align2::RIGHT_CENTER, label, bold(10.5), fade(if r.hovered() { Color32::WHITE } else { GRAY }, a));
                    if r.clicked() {
                        *(if image { &mut read } else { &mut reveal }) = Some(idx);
                    }
                }
            }
            if resp.clicked() {
                pick = Some(idx);
            }
            if resp.secondary_clicked() {
                remove = Some(idx);
            }
        }
        if !live {
            return;
        }
        if let Some(i) = pick {
            self.paste_item(i);
        }
        if let Some(i) = read
            && let Item::Image(pic) = &self.history.items()[i].item
            && let Some((w, h, rgba)) = pic.to_rgba()
        {
            self.read_picture(w, h, rgba);
        }
        if let Some(i) = reveal {
            self.history.toggle_reveal(i);
        }
        if let Some(i) = pin
            && !self.history.toggle_pin(i)
        {
            self.show_toast(ToastIcon::Clipboard, "Pin limit reached", "Unpin one first".to_owned());
        }
        if let Some(i) = remove {
            self.history.remove(i);
        }
        if c.clicked() {
            self.history.clear();
        }
    }
}
