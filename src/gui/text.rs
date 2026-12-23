//! Fonts and shaped text, in egui's terms (`FontId`, `Galley`).

use ecolor::Color32;
use emath::{Rect, Vec2, pos2, vec2};
use gpui_kit::{Font, FontWeight, SharedString, TextAlign, TextRun, WindowTextSystem, px};
use std::sync::Arc;

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub(crate) enum FontFamily {
    Proportional,
    Name(Arc<str>),
}

#[derive(Clone, PartialEq, Debug)]
pub(crate) struct FontId {
    pub size: f32,
    pub family: FontFamily,
}

impl FontId {
    pub fn new(size: f32, family: FontFamily) -> Self {
        Self { size, family }
    }
}

/// SF Pro is not redistributable, so it is used only when found next to the exe; Open Sans is embedded.
pub(crate) struct Fonts {
    text: std::rc::Rc<WindowTextSystem>,
    regular: SharedString,
    bold: SharedString,
}

impl Fonts {
    pub(crate) fn new(text: std::rc::Rc<WindowTextSystem>, regular: SharedString, bold: SharedString) -> Self {
        Self { text, regular, bold }
    }

    fn font(&self, id: &FontId) -> Font {
        let (family, weight) = match &id.family {
            // the semibold cut, not a synthesised bold
            FontFamily::Name(n) if &**n == "bold" => (self.bold.clone(), FontWeight::SEMIBOLD),
            _ => (self.regular.clone(), FontWeight::NORMAL),
        };
        Font { family, features: Default::default(), fallbacks: None, weight, style: Default::default() }
    }

    fn run(&self, id: &FontId, len: usize, color: Color32) -> TextRun {
        TextRun { len, font: self.font(id), color: hsla(color), background_color: None, underline: None, strikethrough: None }
    }

    pub(crate) fn layout_no_wrap(&self, text: String, id: FontId, color: Color32) -> Arc<Galley> {
        let text = one_line(text);
        let run = self.run(&id, text.len(), color);
        let line = self.text.shape_line(SharedString::from(text), px(id.size), &[run], None);
        let (w, h) = (f32::from(line.width), line_height(id.size));
        Arc::new(Galley {
            rect: Rect::from_min_size(pos2(0.0, 0.0), vec2(w, h)),
            line_height: h,
            ascent: f32::from(line.ascent),
            align: TextAlign::Left,
            shaped: Shaped::One(Box::new(line)),
        })
    }

    pub(crate) fn layout(&self, text: String, id: FontId, color: Color32, width: f32, align: TextAlign) -> Arc<Galley> {
        let text = one_line(text);
        let run = self.run(&id, text.len(), color);
        let lh = line_height(id.size);
        let lines = self.text.shape_text(SharedString::from(text.clone()), px(id.size), &[run], Some(px(width)), None).unwrap_or_default();
        let Some(line) = lines.into_iter().next() else {
            return self.layout_no_wrap(text, id, color);
        };
        let size = line.size(px(lh));
        Arc::new(Galley {
            rect: Rect::from_min_size(pos2(0.0, 0.0), vec2(f32::from(size.width), f32::from(size.height))),
            line_height: lh,
            ascent: f32::from(line.ascent()),
            align,
            shaped: Shaped::Wrapped(line),
        })
    }
}

/// GPUI's shaper panics on newlines.
fn one_line(text: String) -> String {
    if text.contains(['\n', '\r']) { text.replace(['\n', '\r'], " ") } else { text }
}

/// egui's default row height, which the pages' vertical centring relies on.
pub(crate) fn line_height(size: f32) -> f32 {
    (size * 1.25).round()
}

/// `Color32` carries premultiplied alpha, GPUI wants straight.
pub(crate) fn hsla(c: Color32) -> gpui_kit::Hsla {
    let [r, g, b, a] = c.to_srgba_unmultiplied();
    gpui_kit::Rgba { r: f32::from(r) / 255.0, g: f32::from(g) / 255.0, b: f32::from(b) / 255.0, a: f32::from(a) / 255.0 }.into()
}

pub(crate) enum Shaped {
    One(Box<gpui_kit::ShapedLine>),
    Wrapped(gpui_kit::WrappedLine),
}

pub(crate) struct Galley {
    /// Its origin is at (0, 0).
    pub rect: Rect,
    pub(crate) line_height: f32,
    pub(crate) ascent: f32,
    pub(crate) align: TextAlign,
    pub(crate) shaped: Shaped,
}

impl Galley {
    pub fn size(&self) -> Vec2 {
        self.rect.size()
    }

    /// Baseline of the first row, from the top edge.
    pub fn baseline(&self) -> f32 {
        (self.line_height - (self.ascent + self.descent())) / 2.0 + self.ascent
    }

    fn descent(&self) -> f32 {
        match &self.shaped {
            Shaped::One(l) => f32::from(l.descent),
            Shaped::Wrapped(l) => f32::from(l.descent()),
        }
    }

    /// 1 unless it wrapped.
    pub fn line_count(&self) -> usize {
        match &self.shaped {
            Shaped::One(_) => 1,
            Shaped::Wrapped(l) => l.wrap_boundaries().len() + 1,
        }
    }

    pub(crate) fn paint(&self, at: emath::Pos2, window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
        let origin = gpui_kit::point(px(at.x), px(at.y));
        let lh = px(self.line_height);
        let _ = match &self.shaped {
            Shaped::One(l) => l.paint(origin, lh, TextAlign::Left, None, window, cx),
            Shaped::Wrapped(l) => {
                let bounds = gpui_kit::Bounds { origin, size: gpui_kit::size(px(self.rect.width()), px(self.rect.height())) };
                l.paint(origin, lh, self.align, Some(bounds), window, cx)
            }
        };
    }
}

/// Only the colour is ever set.
pub(crate) struct RichText {
    pub(crate) text: String,
    pub(crate) color: Color32,
}

impl RichText {
    pub fn new(text: impl Into<String>) -> Self {
        Self { text: text.into(), color: Color32::WHITE }
    }

    pub fn color(mut self, color: Color32) -> Self {
        self.color = color;
        self
    }
}

/// One text in one font, wrapped and centred.
pub(crate) struct LayoutJob {
    pub text: String,
    pub font: FontId,
    pub color: Color32,
    pub wrap_width: f32,
    pub halign: emath::Align,
}

impl LayoutJob {
    pub fn simple(text: String, font: FontId, color: Color32, wrap_width: f32) -> Self {
        Self { text, font, color, wrap_width, halign: emath::Align::Min }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn row_height_follows_the_font_size() {
        assert_eq!(line_height(12.0), 15.0);
        assert_eq!(line_height(44.0), 55.0);
    }

    #[test]
    fn newlines_never_reach_the_shaper() {
        assert_eq!(one_line("a\nb\r\nc".to_owned()), "a b  c");
        assert_eq!(one_line("plain".to_owned()), "plain");
    }

    #[test]
    fn colours_survive_the_trip_to_gpui() {
        let to_u8 = |v: f32| (v * 255.0).round() as u8;
        let round = |c: Color32| {
            let back: gpui_kit::Rgba = hsla(c).into();
            [to_u8(back.r), to_u8(back.g), to_u8(back.b), to_u8(back.a)]
        };
        assert_eq!(round(Color32::from_rgb(10, 132, 255)), [10, 132, 255, 255]);
        // white at low alpha, not dark grey
        assert_eq!(round(Color32::from_white_alpha(40)), [255, 255, 255, 40]);
        assert_eq!(round(Color32::TRANSPARENT)[3], 0);
    }
}
