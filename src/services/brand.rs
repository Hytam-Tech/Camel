//! The platform a browser is playing, read off its window title, and a small logo for it.

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Platform {
    YouTube,
    YouTubeMusic,
    Spotify,
    SoundCloud,
}

/// Only the window of the tab that plays names the track, so a background tab gives None.
pub fn platform(window: &str, track: &str) -> Option<Platform> {
    let (window, track) = (window.to_lowercase(), track.trim().to_lowercase());
    if track.is_empty() || !window.contains(&track) {
        return None;
    }
    if window.contains("youtube music") {
        Some(Platform::YouTubeMusic)
    } else if window.contains("- youtube") {
        Some(Platform::YouTube)
    } else if window.contains("spotify") || window.contains(&format!("{track} • ")) {
        Some(Platform::Spotify)
    } else {
        window.contains("soundcloud").then_some(Platform::SoundCloud)
    }
}

pub const SIZE: usize = 32;

/// Colour of one point; x and y run from -1 to 1.
fn paint(p: Platform, x: f32, y: f32) -> Option<[u8; 3]> {
    const WHITE: [u8; 3] = [255, 255, 255];
    let r = x.hypot(y);
    let play = |left: f32, right: f32, half: f32| x >= left && x <= right && y.abs() <= half * (right - x) / (right - left);
    match p {
        Platform::YouTube => {
            let (dx, dy) = ((x.abs() - 0.65).max(0.0), (y.abs() - 0.35).max(0.0));
            (dx.hypot(dy) <= 0.35).then(|| if play(-0.25, 0.4, 0.38) { WHITE } else { [255, 0, 0] })
        }
        Platform::YouTubeMusic => (r <= 1.0).then(|| if play(-0.22, 0.4, 0.36) || (r - 0.62).abs() <= 0.06 { WHITE } else { [255, 0, 0] }),
        Platform::Spotify => (r <= 1.0).then(|| {
            // three arcs of circles centred below the logo
            let d = x.hypot(y - 1.2);
            let arc = [(1.5, 0.11, 0.62), (1.17, 0.09, 0.52), (0.87, 0.075, 0.42)]
                .into_iter()
                .any(|(radius, half, wide)| (d - radius).abs() <= half && x.abs() <= wide);
            if arc { [0, 0, 0] } else { [30, 215, 96] }
        }),
        Platform::SoundCloud => (r <= 1.0).then(|| {
            let bar = ((x + 0.6) / 0.24).rem_euclid(1.0) < 0.55 && (-0.6..0.05).contains(&x) && y > -0.1 - (x + 0.6) * 0.5 && y < 0.35;
            let cloud = x >= 0.05 && ((x - 0.15).hypot(y) <= 0.38 || (x - 0.45).hypot(y - 0.1) <= 0.25) && y < 0.35;
            if bar || cloud { WHITE } else { [255, 85, 0] }
        }),
    }
}

/// Straight-alpha RGBA, `SIZE` square.
pub fn icon(p: Platform) -> Vec<u8> {
    const N: usize = 4;
    let at = |px: usize, s: usize| (px as f32 + (s as f32 + 0.5) / N as f32) / SIZE as f32 * 2.0 - 1.0;
    let mut out = Vec::with_capacity(SIZE * SIZE * 4);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let (mut sum, mut hits) = ([0u32; 3], 0u32);
            for (sy, sx) in (0..N).flat_map(|sy| (0..N).map(move |sx| (sy, sx))) {
                if let Some(c) = paint(p, at(x, sx), at(y, sy)) {
                    hits += 1;
                    sum.iter_mut().zip(c).for_each(|(s, c)| *s += u32::from(c));
                }
            }
            out.extend(sum.map(|s| (s / hits.max(1)) as u8));
            out.push((hits * 255 / (N * N) as u32) as u8);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_platform_is_read_from_the_window_of_the_playing_tab() {
        let p = |w, t| platform(w, t);
        assert_eq!(p("Sal Priadi - Gala Bunga Matahari - YouTube — Zen Browser", "Gala Bunga Matahari"), Some(Platform::YouTube));
        assert_eq!(p("Yellow - YouTube Music - Google Chrome", "Yellow"), Some(Platform::YouTubeMusic));
        assert_eq!(p("Yellow • Coldplay — Zen Browser", "Yellow"), Some(Platform::Spotify));
        assert_eq!(p("Stream Yellow by Coldplay | SoundCloud - Brave", "Yellow"), Some(Platform::SoundCloud));
        assert_eq!(p("Inbox - Gmail - Google Chrome", "Yellow"), None);
        assert_eq!(p("Other video - YouTube", "Yellow"), None, "the tab that plays is in the background");
        assert_eq!(p("Anything - YouTube", ""), None);
    }

    #[test]
    fn every_logo_has_solid_and_clear_pixels() {
        for p in [Platform::YouTube, Platform::YouTubeMusic, Platform::Spotify, Platform::SoundCloud] {
            let rgba = icon(p);
            assert_eq!(rgba.len(), SIZE * SIZE * 4);
            assert_eq!(rgba[3], 0, "{p:?} corner");
            assert_eq!(rgba[(SIZE * SIZE / 2 + SIZE / 2) * 4 + 3], 255, "{p:?} middle");
        }
    }
}
