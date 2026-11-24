//! Colour codes: "#ff8800" to "rgb(255, 136, 0)" and the other way round, with the HSL value for the detail line.

/// Hex digits of "#rgb" or "#rrggbb", with or without the hash.
fn parse_hex(s: &str) -> Option<(u8, u8, u8)> {
    let h = s.strip_prefix('#').unwrap_or(s);
    if !h.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let digit = |i: usize| u8::from_str_radix(&h[i..=i], 16).ok().map(|d| d * 17);
    let pair = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
    match h.len() {
        3 => Some((digit(0)?, digit(1)?, digit(2)?)),
        6 => Some((pair(0)?, pair(2)?, pair(4)?)),
        _ => None,
    }
}

/// "rgb(255, 136, 0)", "rgb 255 136 0" or "255,136,0".
fn parse_rgb(s: &str) -> Option<(u8, u8, u8)> {
    let inner = s.strip_prefix("rgb").unwrap_or(s).trim().trim_start_matches('(').trim_end_matches(')');
    let parts: Vec<u8> = inner.split(|c: char| c == ',' || c.is_whitespace()).filter(|p| !p.is_empty()).map(|p| p.parse().ok()).collect::<Option<_>>()?;
    match parts[..] {
        [r, g, b] => Some((r, g, b)),
        _ => None,
    }
}

fn hsl((r, g, b): (u8, u8, u8)) -> (u16, u8, u8) {
    let (r, g, b) = (f32::from(r) / 255.0, f32::from(g) / 255.0, f32::from(b) / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let l = (max + min) / 2.0;
    let d = max - min;
    if d == 0.0 {
        return (0, 0, (l * 100.0).round() as u8);
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs());
    let h = if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (((h * 60.0).round() as u16) % 360, (s * 100.0).round() as u8, (l * 100.0).round() as u8)
}

/// `(title, detail)` for what was typed when it is a colour: a hex code gives rgb(...), an rgb value gives the hex code.
/// A bare "ff8800" is only taken with the word "color" in front, or it would catch every word made of hex digits ("bad").
pub fn answer(query: &str) -> Option<(String, String)> {
    let q = query.trim().to_lowercase();
    let (word, rest) = match q.strip_prefix("color ").or_else(|| q.strip_prefix("colour ")) {
        Some(r) => (true, r.trim()),
        None => (false, q.as_str()),
    };
    let from_hex = (word || rest.starts_with('#')).then(|| parse_hex(rest)).flatten();
    let from_rgb = (word || rest.starts_with("rgb")).then(|| parse_rgb(rest)).flatten();
    let (rgb, as_hex) = match (from_hex, from_rgb) {
        (Some(c), _) => (c, false),
        (None, Some(c)) => (c, true),
        _ => return None,
    };
    let (r, g, b) = rgb;
    let (h, s, l) = hsl(rgb);
    let hex = format!("#{r:02X}{g:02X}{b:02X}");
    let rgb_text = format!("rgb({r}, {g}, {b})");
    let (title, first) = if as_hex { (hex, rgb_text) } else { (rgb_text, hex) };
    Some((title, format!("{first} \u{b7} hsl({h}, {s}%, {l}%)")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_becomes_rgb_and_rgb_becomes_hex() {
        assert_eq!(answer("#ff8800"), Some(("rgb(255, 136, 0)".into(), "#FF8800 \u{b7} hsl(32, 100%, 50%)".into())));
        assert_eq!(answer("#f80").map(|a| a.0), Some("rgb(255, 136, 0)".into()));
        assert_eq!(answer("rgb(255, 136, 0)").map(|a| a.0), Some("#FF8800".into()));
        assert_eq!(answer("color 255 136 0").map(|a| a.0), Some("#FF8800".into()));
        assert_eq!(answer("Color FF8800").map(|a| a.0), Some("rgb(255, 136, 0)".into()));
    }

    #[test]
    fn plain_words_and_bad_values_are_not_colours() {
        for q in ["bad", "face", "ff8800", "#ff88", "#gg0000", "rgb(300, 0, 0)", "rgb(1, 2)", "color", "chrome"] {
            assert_eq!(answer(q), None, "{q}");
        }
    }

    #[test]
    fn hsl_of_grey_and_primary_colours() {
        assert_eq!(hsl((128, 128, 128)), (0, 0, 50));
        assert_eq!(hsl((0, 0, 255)), (240, 100, 50));
        assert_eq!(hsl((255, 0, 0)), (0, 100, 50));
    }
}
