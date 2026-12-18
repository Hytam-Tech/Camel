//! The painter: pages call it exactly as they called egui's, and it records a display list that `render` replays into
//! GPUI once the frame's layout is done. Recording instead of painting straight through is what keeps `Painter`
//! cheap to clone and `&self`, and it is also what lets `ui::scaled` rescale what a closure just drew.

use super::Context;
use super::text::{FontId, Galley, LayoutJob};
use ecolor::Color32;
use emath::{Align2, Pos2, Rangef, Rect, TSTransform, pos2, vec2};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

/// A corner radius. egui took `impl Into<CornerRadius>`, so the pages pass both `5.0` and `5`.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Radius(pub f32);

impl From<f32> for Radius {
    fn from(v: f32) -> Self {
        Self(v)
    }
}

impl From<i32> for Radius {
    fn from(v: i32) -> Self {
        Self(v as f32)
    }
}

impl From<u8> for Radius {
    fn from(v: u8) -> Self {
        Self(f32::from(v))
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Stroke {
    pub width: f32,
    pub color: Color32,
}

impl Stroke {
    pub const NONE: Self = Self { width: 0.0, color: Color32::TRANSPARENT };

    pub fn new(width: f32, color: impl Into<Color32>) -> Self {
        Self { width, color: color.into() }
    }
}

/// Which side of the rectangle's edge the stroke sits on.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum StrokeKind {
    Inside,
    Middle,
}

/// A triangle soup with a colour per vertex, for the shapes a rounded rectangle cannot make: the notch's flared ears
/// and the filled area under a graph.
#[derive(Clone, Default)]
pub struct Mesh {
    pub vertices: Vec<(Pos2, Color32)>,
    pub indices: Vec<u32>,
}

impl Mesh {
    pub fn colored_vertex(&mut self, pos: Pos2, color: Color32) {
        self.vertices.push((pos, color));
    }

    pub fn add_triangle(&mut self, a: u32, b: u32, c: u32) {
        self.indices.extend([a, b, c]);
    }
}

#[derive(Clone)]
pub enum Shape {
    Rect {
        rect: Rect,
        radius: Radius,
        fill: Color32,
        stroke: Stroke,
        kind: StrokeKind,
    },
    Circle {
        center: Pos2,
        radius: f32,
        fill: Color32,
        stroke: Stroke,
    },
    /// A filled and/or stroked polygon. `closed` also closes the stroke back to the first point.
    Poly {
        points: Vec<Pos2>,
        fill: Color32,
        stroke: Stroke,
        closed: bool,
    },
    Text {
        pos: Pos2,
        galley: Arc<Galley>,
    },
    Mesh(Mesh),
    Image {
        rect: Rect,
        radius: Radius,
        tex: super::TextureHandle,
        tint: Color32,
    },
}

impl Shape {
    pub fn line(points: Vec<Pos2>, stroke: Stroke) -> Self {
        Self::Poly { points, fill: Color32::TRANSPARENT, stroke, closed: false }
    }

    pub fn closed_line(points: Vec<Pos2>, stroke: Stroke) -> Self {
        Self::Poly { points, fill: Color32::TRANSPARENT, stroke, closed: true }
    }

    pub fn convex_polygon(points: Vec<Pos2>, fill: impl Into<Color32>, stroke: Stroke) -> Self {
        Self::Poly { points, fill: fill.into(), stroke, closed: true }
    }

    pub fn mesh(mesh: Mesh) -> Self {
        Self::Mesh(mesh)
    }

    /// `points` cut into `dash` long pieces with `gap` between them, following the path.
    pub fn dashed_line(points: &[Pos2], stroke: Stroke, dash: f32, gap: f32) -> Vec<Self> {
        let mut out = Vec::new();
        let (period, mut at) = (dash + gap, 0.0f32);
        for w in points.windows(2) {
            let (a, b) = (w[0], w[1]);
            let len = (b - a).length();
            if len <= 0.0 {
                continue;
            }
            let dir = (b - a) / len;
            // `at` carries the position within the dash period across segment joins, so the pattern never restarts
            let mut t = -(at % period);
            while t < len {
                let (s, e) = (t.max(0.0), (t + dash).min(len));
                if e > s {
                    out.push(Self::line(vec![a + dir * s, a + dir * e], stroke));
                }
                t += period;
            }
            at += len;
        }
        out
    }

    fn transform(&mut self, t: TSTransform) {
        let p = |q: Pos2| t * q;
        match self {
            Self::Rect { rect, radius, stroke, .. } => {
                *rect = Rect::from_min_max(p(rect.min), p(rect.max));
                radius.0 *= t.scaling;
                stroke.width *= t.scaling;
            }
            Self::Circle { center, radius, stroke, .. } => {
                *center = p(*center);
                *radius *= t.scaling;
                stroke.width *= t.scaling;
            }
            Self::Poly { points, stroke, .. } => {
                points.iter_mut().for_each(|q| *q = p(*q));
                stroke.width *= t.scaling;
            }
            Self::Text { pos, .. } => *pos = p(*pos),
            Self::Mesh(m) => m.vertices.iter_mut().for_each(|(q, _)| *q = p(*q)),
            Self::Image { rect, radius, .. } => {
                *rect = Rect::from_min_max(p(rect.min), p(rect.max));
                radius.0 *= t.scaling;
            }
        }
    }
}

impl From<Mesh> for Shape {
    fn from(m: Mesh) -> Self {
        Self::Mesh(m)
    }
}

pub(crate) struct Entry {
    pub(crate) clip: Rect,
    pub(crate) shape: Shape,
}

#[derive(Clone)]
pub struct Painter {
    list: Rc<RefCell<Vec<Entry>>>,
    clip: Rect,
    ctx: Context,
}

impl Painter {
    pub(crate) fn new(ctx: Context, clip: Rect) -> Self {
        Self { list: Rc::new(RefCell::new(Vec::new())), clip, ctx }
    }

    pub fn ctx(&self) -> &Context {
        &self.ctx
    }

    pub fn clip_rect(&self) -> Rect {
        self.clip
    }

    /// A painter onto the same display list that clips to `rect` as well.
    pub fn with_clip_rect(&self, rect: Rect) -> Self {
        Self { list: self.list.clone(), clip: self.clip.intersect(rect), ctx: self.ctx.clone() }
    }

    pub(crate) fn set_clip_rect(&mut self, rect: Rect) {
        self.clip = rect;
    }

    pub fn add(&self, shape: impl Into<Shape>) {
        self.list.borrow_mut().push(Entry { clip: self.clip, shape: shape.into() });
    }

    pub fn extend(&self, shapes: impl IntoIterator<Item = Shape>) {
        let mut list = self.list.borrow_mut();
        list.extend(shapes.into_iter().map(|shape| Entry { clip: self.clip, shape }));
    }

    /// How many shapes have been recorded; the mark `scaled` takes before it runs a drawing closure.
    pub fn len(&self) -> usize {
        self.list.borrow().len()
    }

    /// Rescales everything recorded since `from`. This is how the icons keep their proportions at any size: positions,
    /// radii and stroke widths move together.
    pub fn transform_since(&self, from: usize, t: TSTransform) {
        for e in self.list.borrow_mut()[from..].iter_mut() {
            e.shape.transform(t);
        }
    }

    pub fn rect_filled(&self, rect: Rect, radius: impl Into<Radius>, fill: impl Into<Color32>) {
        self.add(Shape::Rect { rect, radius: radius.into(), fill: fill.into(), stroke: Stroke::NONE, kind: StrokeKind::Inside });
    }

    pub fn rect_stroke(&self, rect: Rect, radius: impl Into<Radius>, stroke: Stroke, kind: StrokeKind) {
        self.add(Shape::Rect { rect, radius: radius.into(), fill: Color32::TRANSPARENT, stroke, kind });
    }

    pub fn circle_filled(&self, center: Pos2, radius: f32, fill: impl Into<Color32>) {
        self.add(Shape::Circle { center, radius, fill: fill.into(), stroke: Stroke::NONE });
    }

    pub fn circle_stroke(&self, center: Pos2, radius: f32, stroke: Stroke) {
        self.add(Shape::Circle { center, radius, fill: Color32::TRANSPARENT, stroke });
    }

    pub fn line_segment(&self, points: [Pos2; 2], stroke: Stroke) {
        self.add(Shape::line(points.to_vec(), stroke));
    }

    pub fn hline(&self, x: impl Into<Rangef>, y: f32, stroke: Stroke) {
        let x = x.into();
        self.line_segment([pos2(x.min, y), pos2(x.max, y)], stroke);
    }

    pub fn image(&self, tex: &super::TextureHandle, rect: Rect, _uv: Rect, tint: Color32) {
        self.add(Shape::Image { rect, radius: Radius(0.0), tex: tex.clone(), tint });
    }

    pub fn layout_no_wrap(&self, text: String, font: FontId, color: Color32) -> Arc<Galley> {
        self.ctx.fonts().layout_no_wrap(text, font, color)
    }

    pub fn layout(&self, text: String, font: FontId, color: Color32, wrap_width: f32) -> Arc<Galley> {
        self.ctx.fonts().layout(text, font, color, wrap_width, gpui_kit::TextAlign::Left)
    }

    pub fn layout_job(&self, job: LayoutJob) -> Arc<Galley> {
        let align = if job.halign == emath::Align::Center { gpui_kit::TextAlign::Center } else { gpui_kit::TextAlign::Left };
        self.ctx.fonts().layout(job.text, job.font, job.color, job.wrap_width, align)
    }

    /// Paints an already shaped galley with its top-left at `pos`. The colour argument is egui's fallback for
    /// unstyled sections; the galley already carries the colour it was laid out with.
    pub fn galley(&self, pos: Pos2, galley: Arc<Galley>, _fallback: Color32) {
        self.add(Shape::Text { pos, galley });
    }

    /// Lays out one line and paints it anchored by `align`. Returns the rectangle it covered.
    pub fn text(&self, pos: Pos2, align: Align2, text: impl ToString, font: FontId, color: Color32) -> Rect {
        let galley = self.layout_no_wrap(text.to_string(), font, color);
        let rect = align.anchor_size(pos, galley.size());
        self.add(Shape::Text { pos: rect.min, galley });
        rect
    }

    pub(crate) fn take(&self) -> Vec<Entry> {
        std::mem::take(&mut self.list.borrow_mut())
    }
}

/// A soft radial glow: concentric discs of falling alpha. GPUI fills a path with one colour, so a per-vertex
/// gradient fan is not available; rings are the cheap stand-in and read the same at the one size Camel uses it.
/// shortcut: banding would show on a glow much wider than 60 px, raise RINGS if one is ever drawn bigger.
pub(crate) fn glow_rings(p: &Painter, c: Pos2, r: f32, col: Color32) {
    const RINGS: usize = 12;
    for i in (0..RINGS).rev() {
        let t = (i + 1) as f32 / RINGS as f32;
        // alpha falls as (1 - t)^2 like the linear fan did once the discs stack
        p.circle_filled(c, r * t, col.gamma_multiply((1.0 - t) * (1.0 - t) / RINGS as f32 * 6.0));
    }
}

/// `points` as a filled ribbon `width` wide: one quad per segment, plus a disc at every joint so corners and caps
/// are round. GPUI has no stroked-path primitive, so this is how every stroke in the UI is drawn.
pub(crate) fn stroke_polyline(points: &[Pos2], closed: bool, width: f32, out: &mut impl FnMut(Shape)) {
    let stroke = Stroke::NONE;
    let half = (width / 2.0).max(0.1);
    let n = points.len();
    if n == 0 {
        return;
    }
    if n == 1 {
        out(Shape::Circle { center: points[0], radius: half, fill: Color32::WHITE, stroke });
        return;
    }
    let segments = if closed { n } else { n - 1 };
    for i in 0..segments {
        let (a, b) = (points[i], points[(i + 1) % n]);
        let d = b - a;
        let len = d.length();
        if len < 1e-4 {
            continue;
        }
        let off = vec2(-d.y, d.x) / len * half;
        out(Shape::Poly { points: vec![a + off, b + off, b - off, a - off], fill: Color32::WHITE, stroke, closed: true });
    }
    // Joints, and on an open path the two caps, keep the ribbon from showing notches where the direction changes.
    // Below about a pixel the discs are smaller than the ribbon and only cost draw calls.
    if width > 1.2 {
        for p in points {
            out(Shape::Circle { center: *p, radius: half, fill: Color32::WHITE, stroke });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dashed_line_keeps_its_rhythm_across_corners() {
        let pts = [pos2(0.0, 0.0), pos2(10.0, 0.0), pos2(10.0, 10.0)];
        let dashes = Shape::dashed_line(&pts, Stroke::new(1.0, Color32::WHITE), 6.0, 5.0);
        // 20 px of path at an 11 px period: dashes start at 0 and 11, and the second one carries on past the corner
        assert_eq!(dashes.len(), 2);
        let ends = |s: &Shape| match s {
            Shape::Poly { points, .. } => (points[0], points[1]),
            _ => panic!("not a line"),
        };
        assert_eq!(ends(&dashes[0]), (pos2(0.0, 0.0), pos2(6.0, 0.0)));
        // 1 px into the second segment is 11 px along the path, so the rhythm did not restart at the corner
        assert_eq!(ends(&dashes[1]), (pos2(10.0, 1.0), pos2(10.0, 7.0)));
    }

    #[test]
    fn scaling_a_run_moves_positions_radii_and_strokes_together() {
        let p = Painter::new(Context::detached(), Rect::EVERYTHING);
        p.circle_stroke(pos2(10.0, 10.0), 4.0, Stroke::new(2.0, Color32::WHITE));
        p.transform_since(0, TSTransform::new(emath::Vec2::ZERO, 0.5));
        let list = p.take();
        match list[0].shape {
            Shape::Circle { center, radius, stroke, .. } => {
                assert_eq!((center, radius, stroke.width), (pos2(5.0, 5.0), 2.0, 1.0));
            }
            _ => panic!("not a circle"),
        }
    }

    #[test]
    fn a_stroked_segment_becomes_a_ribbon_of_its_width() {
        let mut shapes = Vec::new();
        stroke_polyline(&[pos2(0.0, 0.0), pos2(10.0, 0.0)], false, 2.0, &mut |s| shapes.push(s));
        let quad = shapes.iter().find_map(|s| match s {
            Shape::Poly { points, .. } => Some(points.clone()),
            _ => None,
        });
        assert_eq!(quad.unwrap(), vec![pos2(0.0, 1.0), pos2(10.0, 1.0), pos2(10.0, -1.0), pos2(0.0, -1.0)]);
    }

    #[test]
    fn a_clipped_painter_shares_the_display_list() {
        let p = Painter::new(Context::detached(), Rect::EVERYTHING);
        let q = p.with_clip_rect(Rect::from_min_size(pos2(0.0, 0.0), vec2(5.0, 5.0)));
        q.circle_filled(pos2(0.0, 0.0), 1.0, Color32::WHITE);
        assert_eq!(p.len(), 1, "shapes drawn through the clipped painter land in the same list");
        assert_eq!(p.take()[0].clip.width(), 5.0);
    }
}
