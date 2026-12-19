//! Static contour lines sampled on the terminal's 2 × 4 Braille dot grid.
use ratatui::{Frame, layout::Rect, style::Color};

pub(super) fn draw(frame: &mut Frame, panel: Rect) {
    paint(frame, &pattern(frame.area(), panel));
}

#[derive(Default)]
pub(super) struct Background {
    screen: Rect,
    panel: Rect,
    dots: Vec<Dot>,
}

impl Background {
    pub(super) fn draw(&mut self, frame: &mut Frame, panel: Rect) {
        if self.screen != frame.area() || self.panel != panel {
            self.screen = frame.area();
            self.panel = panel;
            self.dots = pattern(self.screen, panel);
        }
        paint(frame, &self.dots);
    }
}

type Dot = ((u16, u16), char, Color);

fn paint(frame: &mut Frame, dots: &[Dot]) {
    let buffer = frame.buffer_mut();
    for &(pos, symbol, color) in dots {
        buffer[pos].set_char(symbol).set_fg(color);
    }
}

fn pattern(screen: Rect, panel: Rect) -> Vec<Dot> {
    let mut result = Vec::new();
    if screen.width - panel.width < 18 && screen.height - panel.height < 10 {
        return result;
    }
    for y in screen.top()..screen.bottom() {
        for x in screen.left()..screen.right() {
            let dx = panel
                .left()
                .saturating_sub(x)
                .max((x + 1).saturating_sub(panel.right()));
            let dy = panel
                .top()
                .saturating_sub(y)
                .max((y + 1).saturating_sub(panel.bottom()));
            let distance = dx.max(dy.saturating_mul(2));
            if distance <= 4 {
                continue;
            }
            let fade = (f32::from(distance - 4) / 16.).min(1.);
            let mut dots = 0;
            let mut level = 0;
            for (row, bits) in [[1, 8], [2, 16], [4, 32], [64, 128]]
                .into_iter()
                .enumerate()
            {
                for (col, bit) in bits.into_iter().enumerate() {
                    let u = f32::from(x - screen.x) + col as f32 * 0.5;
                    let v = f32::from(y - screen.y) * 2. + row as f32 * 0.5;
                    let h = terrain(u, v, screen);
                    let n = (h / 4.).round();
                    if (h - 4. * n).abs() < 0.27 {
                        dots |= bit;
                        level = n as i32;
                    }
                }
            }
            if dots == 0 {
                continue;
            }
            let (r, g, b) = match level {
                2 => (191., 137., 69.),
                3 | 5 => (201., 86., 35.),
                7 | 13 => (121., 55., 30.),
                _ => (43., 53., 62.),
            };
            let tint = |base: f32, target: f32| (base + (target - base) * fade) as u8;
            result.push((
                (x, y),
                char::from_u32(0x2800 + dots).unwrap(),
                Color::Rgb(tint(9., r), tint(11., g), tint(13., b)),
            ));
        }
    }
    result
}

fn terrain(x: f32, y: f32, screen: Rect) -> f32 {
    let w = f32::from(screen.width);
    let h = f32::from(screen.height) * 2.;
    let u = x + 3. * (y * 0.14 + x * 0.06).sin() + 1.4 * (y * 0.29).cos();
    let v = y + 3.4 * (x * 0.11 - y * 0.04).cos() + 1.2 * (x * 0.27 + y * 0.13).sin();
    // Two elongated peaks near opposite corners, joined by a smooth saddle.
    let a = ((u - 0.88 * w) * 0.54).hypot(v - h);
    let b = ((u - 0.08 * w) * 0.65).hypot(v + 6.) + 10.;
    a.min(b) - (20. - (a - b).abs()).max(0.).powi(2) / 80.
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn keeps_panel_and_gutter_clear() {
        let mut t = Terminal::new(TestBackend::new(168, 50)).unwrap();
        let panel = Rect::new(26, 15, 116, 20);
        t.draw(|f| draw(f, panel)).unwrap();
        let buf = t.backend().buffer();
        let mut count = 0;
        for y in 0..50 {
            for x in 0..168 {
                if buf[(x, y)].symbol() != " " {
                    assert!(!(22..146).contains(&x) || !(13..37).contains(&y));
                    count += 1;
                }
            }
        }
        assert!(count > 100);
    }
}
