use ratatui::style::Color;

// Basalt serve/web/app.css, including the online label override.
pub(super) const BG: Color = Color::from_u32(0x090B0D);
pub(super) const FG: Color = Color::from_u32(0xE9ECEE);
pub(super) const FG_2: Color = Color::from_u32(0xA7B0B8);
pub(super) const FG_3: Color = Color::from_u32(0x7E8993);
pub(super) const RAISED: Color = Color::from_u32(0x1E252B);
pub(super) const ACCENT: Color = Color::from_u32(0xFF7A3D);
pub(super) const ONLINE: Color = Color::from_u32(0x9DAF55);
pub(super) const OK: Color = Color::from_u32(0xA3B84B);
pub(super) const WARN: Color = Color::from_u32(0xE9C341);
pub(super) const ERR: Color = Color::from_u32(0xD93A5B);
pub(super) const GLASS: Color = Color::from_u32(0x6E9CC9);
pub(super) const T_PEER: Color = Color::from_u32(0x9A86E0);

// Higher contrast for single-cell terminal lines.
pub(super) const BORDER: Color = Color::from_u32(0x43505C);
pub(super) const DIVIDER: Color = Color::from_u32(0x38434E);
pub(super) const RULE: Color = Color::from_u32(0x2A333C);

// The decorative contours retain their subdued terminal tones.
pub(super) fn contour(level: i32, fade: f32) -> Color {
    let (r, g, b) = match level {
        2 => (191., 137., 69.),
        3 | 5 => (201., 86., 35.),
        7 | 13 => (121., 55., 30.),
        _ => (43., 53., 62.),
    };
    let tint = |base: f32, target: f32| (base + (target - base) * fade) as u8;
    let Color::Rgb(red, green, blue) = BG else {
        unreachable!()
    };
    Color::Rgb(
        tint(red.into(), r),
        tint(green.into(), g),
        tint(blue.into(), b),
    )
}

/// Basalt's CSS --heat gradient, sampled at a normalized position.
pub(super) fn heat(fraction: f64) -> Color {
    const STOPS: [(f64, [u8; 3]); 6] = [
        (0.0, [42, 51, 60]),
        (0.30, [90, 42, 30]),
        (0.48, [184, 64, 26]),
        (0.64, [242, 102, 43]),
        (0.82, [255, 181, 71]),
        (1.0, [255, 241, 214]),
    ];
    let x = fraction.clamp(0., 1.);
    let i = STOPS.partition_point(|(p, _)| *p < x).max(1);
    let (a, low) = STOPS[i - 1];
    let (b, high) = STOPS[i];
    let t = (x - a) / (b - a);
    let channel = |k: usize| (low[k] as f64 * (1. - t) + high[k] as f64 * t).round() as u8;
    Color::Rgb(channel(0), channel(1), channel(2))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gradient_matches_basalt_stops_and_interpolates() {
        assert_eq!(heat(-1.), Color::Rgb(42, 51, 60));
        assert_eq!(heat(0.39), Color::Rgb(137, 53, 28));
        assert_eq!(heat(0.64), Color::Rgb(242, 102, 43));
        assert_eq!(heat(2.), Color::Rgb(255, 241, 214));
    }
}
