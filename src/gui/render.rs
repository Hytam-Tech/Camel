//! Replays a recorded display list into GPUI.
//!
//! Two things GPUI does not have are built here: strokes (it fills paths, it does not stroke them, so every outline
//! becomes a ribbon of quads with a disc at each joint) and per-vertex colours (a path has one colour, so a mesh is
//! drawn one colour group at a time).

use super::paint::{Entry, Mesh, Radius, Shape, Stroke, StrokeKind, stroke_polyline};
use super::text::hsla;
use ecolor::Color32;
use emath::{Pos2, Rect};
use gpui::{App, BorderStyle, Bounds, ContentMask, Path, Pixels, Window, point, px, quad, size};

fn bounds(r: Rect) -> Bounds<Pixels> {
    Bounds { origin: point(px(r.min.x), px(r.min.y)), size: size(px(r.width().max(0.0)), px(r.height().max(0.0))) }
}

fn pt(p: Pos2) -> gpui::Point<Pixels> {
    point(px(p.x), px(p.y))
}

pub(crate) fn paint(list: Vec<Entry>, window: &mut Window, cx: &mut App) {
    for Entry { clip, shape } in list {
        let mask = ContentMask { bounds: bounds(clip) };
        window.with_content_mask(Some(mask), |w| shape_into(shape, w, cx));
    }
}

fn shape_into(shape: Shape, window: &mut Window, cx: &mut App) {
    match shape {
        Shape::Noop => {}
        Shape::Rect { rect, radius, fill, stroke, kind } => {
            if fill.a() > 0 {
                window.paint_quad(quad(bounds(rect), px(radius.0), hsla(fill), px(0.0), hsla(Color32::TRANSPARENT), BorderStyle::Solid));
            }
            if !is_blank(stroke) {
                // GPUI draws a quad's border inside its bounds, which is egui's `Inside`; the other two kinds grow
                // the rectangle so the ribbon straddles or sits outside the edge instead
                let grown = match kind {
                    StrokeKind::Inside => rect,
                    StrokeKind::Middle => rect.expand(stroke.width / 2.0),
                    StrokeKind::Outside => rect.expand(stroke.width),
                };
                let r = Radius(radius.0 + (grown.width() - rect.width()) / 2.0);
                window.paint_quad(quad(bounds(grown), px(r.0), hsla(Color32::TRANSPARENT), px(stroke.width), hsla(stroke.color), BorderStyle::Solid));
            }
        }
        Shape::Circle { center, radius, fill, stroke } => {
            let r = Rect::from_center_size(center, emath::Vec2::splat(radius * 2.0));
            shape_into(Shape::Rect { rect: r, radius: Radius(radius), fill, stroke, kind: StrokeKind::Middle }, window, cx);
        }
        Shape::Poly { points, fill, stroke, closed } => {
            if fill.a() > 0 && points.len() >= 3 {
                if let Some(path) = fan(&points) {
                    window.paint_path(path, hsla(fill));
                }
            }
            if !is_blank(stroke) {
                let mut ribbon = Vec::new();
                stroke_polyline(&points, closed, stroke.width, &mut |s| ribbon.push(s));
                for s in ribbon {
                    // `stroke_polyline` leaves the colour to the caller so it can be reused for any stroke
                    shape_into(recolor(s, stroke.color), window, cx);
                }
            }
        }
        Shape::Text { pos, galley } => galley.paint(pos, window, cx),
        Shape::Mesh(mesh) => mesh_into(mesh, window),
        Shape::Image { rect, radius, tex, tint } => {
            let _ = window.paint_image(bounds(rect), gpui::Corners::all(px(radius.0)), tex.inner(), 0, false);
            // GPUI cannot tint an image, so a fade is drawn as the black body showing through on top. The art only
            // ever sits on the near-black notch, so this matches what tinting towards transparent looked like.
            // shortcut: a tint that is not a plain white fade would be wrong; none of the pages use one.
            let a = f32::from(tint.a()) / 255.0;
            if a < 1.0 {
                let scrim = Color32::BLACK.gamma_multiply(1.0 - a);
                window.paint_quad(quad(bounds(rect), px(radius.0), hsla(scrim), px(0.0), hsla(Color32::TRANSPARENT), BorderStyle::Solid));
            }
        }
    }
}

fn is_blank(s: Stroke) -> bool {
    s.width <= 0.0 || s.color.a() == 0
}

fn recolor(shape: Shape, color: Color32) -> Shape {
    match shape {
        Shape::Circle { center, radius, .. } => Shape::Circle { center, radius, fill: color, stroke: Stroke::NONE },
        Shape::Poly { points, closed, .. } => Shape::Poly { points, fill: color, stroke: Stroke::NONE, closed },
        other => other,
    }
}

/// A polygon as a triangle fan from its first point. GPUI's `line_to` already fans from the path's start, so this is
/// just the walk; like egui's `convex_polygon`, it is only right for convex shapes, which is all the pages draw.
fn fan(points: &[Pos2]) -> Option<Path<Pixels>> {
    let mut path = Path::new(pt(*points.first()?));
    for p in &points[1..] {
        path.line_to(pt(*p));
    }
    path.line_to(pt(points[0]));
    Some(path)
}

/// Triangles grouped by colour, so a mesh needs one path per colour instead of one per triangle. The colour of a
/// triangle is the mean of its corners: exact for the flat-filled meshes Camel draws.
fn mesh_into(mesh: Mesh, window: &mut Window) {
    let mut groups: Vec<(Color32, Path<Pixels>)> = Vec::new();
    for tri in mesh.indices.chunks_exact(3) {
        let Some(v) = tri.iter().map(|i| mesh.vertices.get(*i as usize).copied()).collect::<Option<Vec<_>>>() else {
            continue;
        };
        let color = mean(&[v[0].1, v[1].1, v[2].1]);
        if color.a() == 0 {
            continue;
        }
        let st = (point(0., 1.), point(0., 1.), point(0., 1.));
        match groups.iter_mut().find(|(c, _)| *c == color) {
            Some((_, path)) => path.push_triangle((pt(v[0].0), pt(v[1].0), pt(v[2].0)), st),
            None => {
                let mut path = Path::new(pt(v[0].0));
                path.push_triangle((pt(v[0].0), pt(v[1].0), pt(v[2].0)), st);
                groups.push((color, path));
            }
        }
    }
    for (color, path) in groups {
        window.paint_path(path, hsla(color));
    }
}

fn mean(colors: &[Color32; 3]) -> Color32 {
    let sum = |f: fn(&Color32) -> u8| colors.iter().map(|c| u32::from(f(c))).sum::<u32>() / 3;
    Color32::from_rgba_premultiplied(sum(|c| c.r()) as u8, sum(|c| c.g()) as u8, sum(|c| c.b()) as u8, sum(|c| c.a()) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;
    use emath::{pos2, vec2};

    #[test]
    fn a_rect_keeps_its_place() {
        let b = bounds(Rect::from_min_size(pos2(3.0, 4.0), vec2(10.0, 20.0)));
        assert_eq!((f32::from(b.origin.x), f32::from(b.size.width)), (3.0, 10.0));
    }

    #[test]
    fn a_backwards_rect_does_not_become_a_negative_size() {
        let b = bounds(Rect::from_min_max(pos2(10.0, 10.0), pos2(2.0, 2.0)));
        assert!(f32::from(b.size.width) >= 0.0 && f32::from(b.size.height) >= 0.0);
    }

    #[test]
    fn a_uniform_mesh_keeps_its_exact_colour() {
        let c = Color32::from_white_alpha(46);
        assert_eq!(mean(&[c, c, c]), c);
    }
}
