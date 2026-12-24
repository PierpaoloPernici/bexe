use ratatui::style::Color;

// Mineral surfaces and ember accents from the Basalt mark and web console.
pub(super) const BG: Color = Color::from_u32(0x0E1114);
pub(super) const FG: Color = Color::from_u32(0xE9ECEE);
pub(super) const FG_2: Color = Color::from_u32(0x9CA5AD);
pub(super) const FG_3: Color = Color::from_u32(0x7E8993);
pub(super) const RAISED: Color = Color::from_u32(0x1E252B);
pub(super) const ACCENT: Color = Color::from_u32(0xFF8045);
pub(super) const ONLINE: Color = Color::from_u32(0x8BBBA2);
pub(super) const OK: Color = ONLINE;
pub(super) const WARN: Color = Color::from_u32(0xE9C341);
pub(super) const ERR: Color = Color::from_u32(0xD93A5B);
pub(super) const GLASS: Color = Color::from_u32(0x6E9CC9);
pub(super) const VRAM: Color = Color::from_u32(0x3A2B24);
pub(super) const EMBER_HOT: Color = Color::from_u32(0xFFB17A);
pub(super) const EMBER_PEAK: Color = Color::from_u32(0xFFE28A);
pub(super) const PEER: Color = Color::from_u32(0x465560);
pub(super) const RAM: Color = Color::from_u32(0x20292F);
pub(super) const UNMAPPED: Color = Color::from_u32(0x343D43);
pub(super) const TRAIL_PRIMARY: Color = Color::from_u32(0xAE5B37);
pub(super) const TRAIL_SECONDARY: Color = Color::from_u32(0x794833);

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

// Keep low values mineral and reserve the brightest ember for peaks.
pub(super) fn heat(fraction: f64) -> Color {
    let v = fraction.clamp(0., 1.);
    if v < 0.5 {
        blend(RULE, VRAM, v * 2.)
    } else if v < 0.85 {
        blend(VRAM, ACCENT, (v - 0.5) / 0.35)
    } else {
        blend(ACCENT, EMBER_HOT, (v - 0.85) / 0.15)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Depth {
    Rgb,
    Indexed,
    Basic,
}

fn depth(term: &str, colorterm: &str, term_program: &str) -> Depth {
    if matches!(colorterm, "truecolor" | "24bit")
        || ["direct", "ghostty", "kitty", "alacritty", "wezterm"]
            .iter()
            .any(|s| term.contains(s))
        || matches!(
            term_program.to_ascii_lowercase().as_str(),
            "rex" | "orca" | "ghostty" | "wezterm" | "iterm.app" | "alacritty" | "kitty"
        )
    {
        Depth::Rgb
    } else if term.contains("256color") {
        Depth::Indexed
    } else if term.is_empty() && cfg!(windows) {
        Depth::Rgb
    } else {
        Depth::Basic
    }
}

// Quantize after blending so all widgets share the same fallback.
pub(super) fn adapt(frame: &mut ratatui::Frame) {
    static DEPTH: std::sync::OnceLock<Depth> = std::sync::OnceLock::new();
    let depth = *DEPTH.get_or_init(|| {
        depth(
            &std::env::var("TERM").unwrap_or_default(),
            &std::env::var("COLORTERM").unwrap_or_default(),
            &std::env::var("TERM_PROGRAM").unwrap_or_default(),
        )
    });
    if depth != Depth::Rgb {
        for cell in &mut frame.buffer_mut().content {
            cell.fg = reduce(cell.fg, depth);
            cell.bg = reduce(cell.bg, depth);
        }
    }
}

fn reduce(color: Color, depth: Depth) -> Color {
    let Color::Rgb(r, g, b) = color else {
        return color;
    };
    if depth == Depth::Indexed {
        // Preserve the dark placement colors below the first xterm cube step.
        if color == VRAM {
            return Color::Indexed(94);
        }
        if color == PEER {
            return Color::Indexed(60);
        }
        if color == RAM {
            return Color::Indexed(236);
        }
        if color == UNMAPPED {
            return Color::Indexed(237);
        }
        if color == TRAIL_SECONDARY {
            return Color::Indexed(130);
        }
        if color == TRAIL_PRIMARY {
            return Color::Indexed(166);
        }
        if color == ACCENT {
            return Color::Indexed(208);
        }
        if color == EMBER_PEAK {
            return Color::Indexed(222);
        }
        if r.max(g).max(b) - r.min(g).min(b) < 24 {
            let gray = (u16::from(r) + u16::from(g) + u16::from(b)) / 3;
            return Color::Indexed(232 + (gray.saturating_sub(3) / 10).min(23) as u8);
        }
        let level = |v: u8| {
            if v < 48 {
                0
            } else {
                (v.saturating_sub(35) / 40).max(1)
            }
        };
        let rl = level(r);
        let gl = level(g);
        let mut bl = level(b);
        if r > g && g > b.saturating_add(10) && bl >= gl && gl > 0 {
            bl = gl - 1;
        }
        return Color::Indexed(16 + 36 * rl + 6 * gl + bl);
    }
    if color == WARN || color == EMBER_PEAK {
        Color::LightYellow
    } else if color == DIVIDER {
        Color::Gray
    } else if color == ERR {
        Color::LightRed
    } else if color == VRAM {
        Color::Red
    } else if color == PEER {
        Color::Blue
    } else if color == RAM {
        Color::DarkGray
    } else if color == UNMAPPED {
        Color::Gray
    } else if r > g.saturating_add(32) {
        Color::Yellow
    } else if b > r.saturating_add(45) {
        Color::Cyan
    } else if g > r.saturating_add(28) {
        Color::Green
    } else if g < 32 {
        Color::Black
    } else if g < 120 {
        Color::DarkGray
    } else if g < 205 {
        Color::Gray
    } else {
        Color::White
    }
}

/// Linearly blends `fg` over `base` by `alpha` clamped to `[0.0, 1.0]`.
pub(super) fn blend(base: Color, fg: Color, alpha: f64) -> Color {
    let (Color::Rgb(br, bg, bb), Color::Rgb(fr, fg_g, fb)) = (base, fg) else {
        return fg;
    };
    let a = alpha.clamp(0.0, 1.0);
    let mix = |b: u8, f: u8| (b as f64 + (f as f64 - b as f64) * a).round() as u8;
    Color::Rgb(mix(br, fr), mix(bg, fg_g), mix(bb, fb))
}

/// Maps thermal activation intensity in `[0.0, 1.0]` across the volcanic ember ramp.
pub(super) fn thermal(base: Color, intensity: f64) -> Color {
    let v = intensity.clamp(0.0, 1.0);
    if v <= 0.0 {
        base
    } else if v <= 0.33 {
        blend(base, TRAIL_SECONDARY, v / 0.33)
    } else if v <= 0.66 {
        blend(TRAIL_SECONDARY, TRAIL_PRIMARY, (v - 0.33) / 0.33)
    } else {
        blend(TRAIL_PRIMARY, ACCENT, (v - 0.66) / 0.34)
    }
}

/// Maps MoE activation intensity in `[0.0, 1.0]` from resident basalt to molten gold.
pub(super) fn thermal_peak(base: Color, intensity: f64) -> Color {
    let v = intensity.clamp(0.0, 1.0);
    if v <= 0.0 {
        base
    } else if v <= 0.25 {
        blend(base, TRAIL_SECONDARY, v / 0.25)
    } else if v <= 0.55 {
        blend(TRAIL_SECONDARY, TRAIL_PRIMARY, (v - 0.25) / 0.30)
    } else if v <= 0.80 {
        blend(TRAIL_PRIMARY, ACCENT, (v - 0.55) / 0.25)
    } else {
        blend(ACCENT, EMBER_PEAK, (v - 0.80) / 0.20)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mineral_scale_and_fallbacks() {
        assert_eq!(heat(-1.), RULE);
        assert_eq!(heat(0.5), VRAM);
        assert_eq!(heat(2.), EMBER_HOT);
        assert!(depth("screen-256color", "truecolor", "") == Depth::Rgb);
        assert!(depth("tmux-256color", "", "") == Depth::Indexed);
        assert!(depth("xterm-256color", "", "Rex") == Depth::Rgb);
        assert!(depth("xterm-256color", "", "Orca") == Depth::Rgb);
        for d in [Depth::Indexed, Depth::Basic] {
            assert_ne!(reduce(VRAM, d), reduce(PEER, d));
            assert_ne!(reduce(ACCENT, d), reduce(VRAM, d));
            assert_eq!(reduce(Color::Reset, d), Color::Reset);
        }
        let indexed: Vec<_> = [VRAM, PEER, RAM, UNMAPPED, ACCENT]
            .into_iter()
            .map(|c| reduce(c, Depth::Indexed))
            .collect();
        for i in 0..indexed.len() {
            for j in (i + 1)..indexed.len() {
                assert_ne!(indexed[i], indexed[j]);
            }
        }
        assert_ne!(
            reduce(TRAIL_SECONDARY, Depth::Indexed),
            reduce(VRAM, Depth::Indexed)
        );
    }

    #[test]
    fn thermal_ramps_and_clamps_intensity() {
        let base = VRAM;
        assert_eq!(thermal(base, -1.0), base);
        assert_eq!(thermal(base, 0.0), base);
        assert_eq!(thermal(base, 0.33), TRAIL_SECONDARY);
        assert_eq!(thermal(base, 0.66), TRAIL_PRIMARY);
        assert_eq!(thermal(base, 1.0), ACCENT);
        assert_eq!(thermal(base, 2.5), ACCENT);
    }

    #[test]
    fn thermal_peak_ramps_to_molten_gold_and_clamps() {
        let base = VRAM;
        assert_eq!(thermal_peak(base, -1.0), base);
        assert_eq!(thermal_peak(base, 0.0), base);
        assert_eq!(thermal_peak(base, 0.25), TRAIL_SECONDARY);
        assert_eq!(thermal_peak(base, 0.55), TRAIL_PRIMARY);
        assert_eq!(thermal_peak(base, 0.80), ACCENT);
        assert_eq!(thermal_peak(base, 1.0), EMBER_PEAK);
        assert_eq!(thermal_peak(base, 2.0), EMBER_PEAK);
    }

    #[test]
    fn indexed_thermal_ramp_avoids_pink_cube_entries() {
        for i in 0..=20 {
            for reduced in [
                reduce(thermal(VRAM, i as f64 / 20.0), Depth::Indexed),
                reduce(thermal_peak(VRAM, i as f64 / 20.0), Depth::Indexed),
            ] {
                if let Color::Indexed(idx) = reduced
                    && (16..=231).contains(&idx)
                {
                    let c = idx - 16;
                    let rl = c / 36;
                    let gl = (c / 6) % 6;
                    let bl = c % 6;
                    assert!(
                        !(rl > gl && bl > 0 && bl >= gl),
                        "pink/mauve cube entry {idx} ({rl},{gl},{bl}) at step {i}"
                    );
                }
            }
        }
    }

    #[test]
    fn blend_interpolates_rgb_clamps_alpha_and_falls_back() {
        let base = Color::Rgb(10, 20, 30);
        let fg = Color::Rgb(110, 220, 30);
        assert_eq!(blend(base, fg, -0.5), base);
        assert_eq!(blend(base, fg, 0.0), base);
        assert_eq!(blend(base, fg, 0.5), Color::Rgb(60, 120, 30));
        assert_eq!(blend(base, fg, 1.0), fg);
        assert_eq!(blend(base, fg, 2.0), fg);
        assert_eq!(blend(Color::Reset, fg, 0.5), fg);
        assert_eq!(blend(base, Color::Red, 0.5), Color::Red);
    }
}
