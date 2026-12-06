//! The single-line text field: the Spotlight query, the app search, the task line and the timer's length.
//!
//! It owns the keys it needs (characters, Backspace, Delete, Home/End, left/right and paste) and lets everything else
//! through, because the pages read Enter, Escape and the arrows themselves right after drawing the field.

use super::{Align2, Color32, CursorIcon, FontId, Frame, Key, Painter, Pos2, Rect, Response, RichText, Sense, Ui, pos2, vec2};
use std::time::Duration;

#[derive(Default)]
pub(crate) struct State {
    /// Caret position as a byte offset into the text.
    caret: usize,
    /// How far the text is scrolled left so the caret stays in view.
    scroll: f32,
}

pub struct TextEdit<'a> {
    text: &'a mut String,
    font: FontId,
    color: Color32,
    hint: Option<RichText>,
    align: Align2,
    desired_width: f32,
}

impl<'a> TextEdit<'a> {
    pub fn singleline(text: &'a mut String) -> Self {
        Self {
            text,
            font: FontId::new(12.0, super::FontFamily::Proportional),
            color: Color32::WHITE,
            hint: None,
            align: Align2::LEFT_CENTER,
            desired_width: f32::INFINITY,
        }
    }

    pub fn font(mut self, font: FontId) -> Self {
        self.font = font;
        self
    }

    /// Camel always draws the field's background itself, so this only ever says "none".
    pub fn frame(self, _frame: Frame) -> Self {
        self
    }

    pub fn desired_width(mut self, w: f32) -> Self {
        self.desired_width = w;
        self
    }

    pub fn hint_text(mut self, hint: RichText) -> Self {
        self.hint = Some(hint);
        self
    }

    pub fn text_color(mut self, color: Color32) -> Self {
        self.color = color;
        self
    }

    pub fn align(mut self, align: Align2) -> Self {
        self.align = align;
        self
    }

    pub(crate) fn show(mut self, ui: &mut Ui, rect: Rect) -> Response {
        let id = ui.scope_id().with(("edit", rect.min.x.to_bits(), rect.min.y.to_bits()));
        let resp = ui.interact(rect, id, Sense::click());
        if resp.clicked() {
            resp.request_focus();
        }
        let resp = resp.on_hover_cursor(CursorIcon::Text);
        let focused = resp.has_focus();

        let mut state = ui.ctx().0.edits.borrow_mut().remove(&id).unwrap_or_default();
        state.caret = state.caret.min(self.text.len());
        if focused {
            self.handle_keys(ui, &mut state);
        }

        let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        let baseline_y = rect.center().y;
        if self.text.is_empty() && !focused {
            if let Some(hint) = &self.hint {
                let g = p.layout_no_wrap(hint.text.clone(), self.font.clone(), hint.color);
                p.galley(pos2(rect.left(), baseline_y - g.size().y / 2.0), g, hint.color);
            }
        } else {
            let before = p.layout_no_wrap(self.text[..state.caret].to_owned(), self.font.clone(), self.color);
            let caret_x = before.size().x;
            let room = self.desired_width.min(rect.width());
            // keep the caret inside the field: scroll left once the text in front of it is wider than the room
            state.scroll = state.scroll.min(caret_x).max(caret_x - room + 2.0).max(0.0);
            let g = p.layout_no_wrap(self.text.clone(), self.font.clone(), self.color);
            let at = pos2(rect.left() - state.scroll, baseline_y - g.size().y / 2.0);
            let h = g.size().y;
            p.galley(at, g, self.color);
            if focused {
                // a steady blink, and a wake-up so it keeps blinking while nothing else moves
                ui.ctx().request_repaint_after(Duration::from_millis(250));
                if ui.ctx().time().rem_euclid(1.0) < 0.5 {
                    caret(&p, pos2(rect.left() - state.scroll + caret_x, baseline_y), h, self.color);
                }
            }
        }
        if focused && self.text.is_empty() && ui.ctx().time().rem_euclid(1.0) < 0.5 {
            let h = super::text::line_height(self.font.size);
            caret(&p, pos2(rect.left(), baseline_y), h, self.color);
        }

        ui.ctx().0.edits.borrow_mut().insert(id, state);
        resp
    }

    fn handle_keys(&mut self, ui: &Ui, state: &mut State) {
        ui.input_mut(|i| {
            for idx in 0..i.presses.len() {
                if i.consumed.contains(&idx) {
                    continue;
                }
                let press = i.presses[idx].clone();
                let m = press.modifiers;
                let mut eat = true;
                match press.key {
                    Some(Key::Backspace) if state.caret > 0 => {
                        let at = prev_boundary(self.text, state.caret, m.ctrl);
                        self.text.replace_range(at..state.caret, "");
                        state.caret = at;
                    }
                    Some(Key::Delete) if state.caret < self.text.len() => {
                        let to = next_boundary(self.text, state.caret, m.ctrl);
                        self.text.replace_range(state.caret..to, "");
                    }
                    Some(Key::ArrowLeft) => state.caret = prev_boundary(self.text, state.caret, m.ctrl),
                    Some(Key::ArrowRight) => state.caret = next_boundary(self.text, state.caret, m.ctrl),
                    Some(Key::Home) => state.caret = 0,
                    Some(Key::End) => state.caret = self.text.len(),
                    Some(Key::A) if m.ctrl => {
                        // no selection to show, so select-all is "clear and start over", which is what it is used for
                        self.text.clear();
                        state.caret = 0;
                    }
                    Some(Key::V) if m.ctrl => {
                        if let Some(s) = paste() {
                            let s = s.replace(['\n', '\r'], " ");
                            self.text.insert_str(state.caret, &s);
                            state.caret += s.len();
                        }
                    }
                    // Enter, Escape and the up/down arrows belong to the page, not to the field
                    Some(Key::Enter | Key::Escape | Key::ArrowUp | Key::ArrowDown | Key::Tab) => eat = false,
                    _ => match press.text.filter(|t| !t.is_empty() && !m.ctrl && !m.alt) {
                        Some(t) => {
                            self.text.insert_str(state.caret, &t);
                            state.caret += t.len();
                        }
                        None => eat = false,
                    },
                }
                if eat {
                    i.consumed.push(idx);
                }
            }
        });
    }
}

fn caret(p: &Painter, at: Pos2, height: f32, color: Color32) {
    p.rect_filled(Rect::from_center_size(at, vec2(1.5, height.max(10.0) * 0.8)), 0.75, color);
}

/// The previous character boundary, or the start of the previous word with Ctrl held.
fn prev_boundary(s: &str, from: usize, word: bool) -> usize {
    if from == 0 {
        return 0;
    }
    if word {
        let head = &s[..from];
        let trimmed = head.trim_end();
        return trimmed.rfind(char::is_whitespace).map_or(0, |i| i + 1);
    }
    s[..from].char_indices().next_back().map_or(0, |(i, _)| i)
}

fn next_boundary(s: &str, from: usize, word: bool) -> usize {
    if from >= s.len() {
        return s.len();
    }
    if word {
        let tail = &s[from..];
        let skip = tail.find(char::is_whitespace).map_or(tail.len(), |i| i);
        let rest = &tail[skip..];
        return from + skip + rest.len() - rest.trim_start().len();
    }
    from + s[from..].chars().next().map_or(0, char::len_utf8)
}

fn paste() -> Option<String> {
    arboard::Clipboard::new().ok()?.get_text().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_caret_walks_characters_and_words() {
        let s = "hello wide world";
        assert_eq!(next_boundary(s, 0, false), 1);
        assert_eq!(prev_boundary(s, 5, false), 4);
        assert_eq!(next_boundary(s, 0, true), 6, "Ctrl+Right lands on the next word");
        assert_eq!(prev_boundary(s, 11, true), 6, "Ctrl+Left lands on the start of this word");
        assert_eq!(prev_boundary(s, 0, true), 0);
        assert_eq!(next_boundary(s, s.len(), true), s.len());
    }

    #[test]
    fn the_caret_never_splits_a_character() {
        let s = "héllo 夜";
        let mut at = 0;
        while at < s.len() {
            at = next_boundary(s, at, false);
            assert!(s.is_char_boundary(at), "{at}");
        }
        while at > 0 {
            at = prev_boundary(s, at, false);
            assert!(s.is_char_boundary(at), "{at}");
        }
    }

    #[test]
    fn a_word_delete_takes_the_space_after_it() {
        assert_eq!(next_boundary("buy milk now", 0, true), 4);
        assert_eq!(&"buy milk now"[4..], "milk now");
    }
}
