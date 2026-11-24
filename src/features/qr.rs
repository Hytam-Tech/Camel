//! A QR code for a piece of text, as the pixels of a picture.

use qrcode::{Color, QrCode};

/// Pixels on a side of one dark or light square.
const SCALE: usize = 8;
/// Light squares around the code. Scanners need them to find the edge.
const QUIET: usize = 4;

/// Black squares on white, with a quiet zone, as `(width, height, RGBA)`. None when the text is too long for a QR code.
pub fn render(text: &str) -> Option<(usize, usize, Vec<u8>)> {
    let code = QrCode::new(text.as_bytes()).ok()?;
    let n = code.width();
    let size = (n + 2 * QUIET) * SCALE;
    let colors = code.to_colors();
    let mut rgba = vec![255u8; size * size * 4];
    for y in 0..size {
        for x in 0..size {
            let (cx, cy) = (x / SCALE, y / SCALE);
            let dark = cx >= QUIET && cy >= QUIET && cx < n + QUIET && cy < n + QUIET && colors[(cy - QUIET) * n + (cx - QUIET)] == Color::Dark;
            if dark {
                let i = (y * size + x) * 4;
                rgba[i..i + 3].fill(0);
            }
        }
    }
    Some((size, size, rgba))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_a_square_picture_with_a_white_border_and_dark_squares() {
        let (w, h, px) = render("https://example.com").unwrap();
        assert_eq!(w, h);
        assert_eq!(px.len(), w * h * 4);
        assert_eq!(w % SCALE, 0);
        // the quiet zone is white all the way around
        assert!(px[..QUIET * SCALE * w * 4].iter().all(|b| *b == 255));
        // the finder pattern in the top-left corner starts with a dark square
        let corner = (QUIET * SCALE * w + QUIET * SCALE) * 4;
        assert_eq!(px[corner..corner + 4], [0, 0, 0, 255]);
    }

    #[test]
    fn text_that_is_too_long_gives_nothing() {
        assert!(render(&"x".repeat(4000)).is_none());
    }
}
