//! Persistent, staggered model matrix. Animation time is independent of HTTP sampling.
use super::CrystalMode;
use super::theme;
use crate::telemetry::ExpertsMap;
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
};
use std::time::{Duration, Instant};
use unicode_width::UnicodeWidthStr;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Phase {
    Starting,
    Loading(Option<f64>),
    Ready,
    Idle,
    Prefill,
    Decode,
    Unloading,
    Empty,
    Error,
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Architecture {
    Dense,
    Moe,
    Unknown,
}

pub(super) fn tier_color(tier: u8) -> Color {
    match tier {
        0 => theme::VRAM,
        1 => theme::PEER,
        2 => theme::RAM,
        3 => theme::WARN,
        _ => theme::UNMAPPED,
    }
}

#[derive(Clone, Copy, Default)]
struct Sample {
    tier: Option<u8>,
    routed: f64,
    recent: f64,
}

// Cache the projection across animation frames. The server may reuse a model
// name across loads, so compare the actual source values, not the name.
#[derive(Default)]
struct Projection {
    tiers: Vec<u8>,
    rates: Vec<f64>,
    recent: Vec<f64>,
    cells: Vec<Sample>,
    peak: f64,
    floor: f64,
}

impl Projection {
    fn update(&mut self, map: &ExpertsMap, count: usize) {
        let rates = if map.kind.as_deref() == Some("experts")
            && map.routed.len() == map.tier.len()
            && map.routed.iter().all(|n| n.is_finite() && *n >= 0.0)
        {
            map.routed.as_slice()
        } else {
            &[]
        };
        let recent = if map.recent.len() == map.tier.len() && !rates.is_empty() {
            map.recent.as_slice()
        } else {
            &[]
        };
        if self.cells.len() == count
            && self.tiers == map.tier
            && self.rates == rates
            && self.recent == recent
        {
            return;
        }
        self.tiers.clone_from(&map.tier);
        self.rates.clear();
        self.rates.extend_from_slice(rates);
        self.recent.clear();
        self.recent.extend_from_slice(recent);
        self.cells.clear();
        self.peak = 0.0;
        self.floor = 0.0;
        let n = map.tier.len();
        for index in 0..count {
            // Place each sample exactly once even when the display is larger.
            let boundary = |x: usize| (x * n + count / 2) / count;
            let from = boundary(index);
            let to = boundary(index + 1);
            // Preserve source order. A tie or absent majority has no single tier.
            let mut votes = [0; 4];
            for &tier in &map.tier[from..to] {
                if let Some(vote) = votes.get_mut(tier as usize) {
                    *vote += 1;
                }
            }
            let tier = votes
                .iter()
                .position(|v| *v > (to - from) / 2)
                .map(|t| t as u8);
            let routed = rates.get(from..to).map_or(0.0, |slice| slice.iter().sum());
            self.peak = self.peak.max(routed);
            let recent = recent.get(from..to).map_or(0.0, |slice| slice.iter().sum());
            self.cells.push(Sample {
                tier,
                routed,
                recent,
            });
        }
        if self.peak > 0.0 && !self.cells.is_empty() {
            let mut values: Vec<f64> = self.cells.iter().map(|c| c.routed).collect();
            values.sort_by(f64::total_cmp);
            let median = values[values.len() / 2];
            self.floor = if median < self.peak { median } else { 0.0 };
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ResolvedMode {
    Large,
    Compact,
    Glyph,
}

fn resolve_mode(area: Rect, mode: CrystalMode, color: bool, ascii: bool) -> ResolvedMode {
    if ascii || !color {
        return ResolvedMode::Glyph;
    }
    match mode {
        CrystalMode::Large => {
            if area.width >= 12 && area.height >= 4 {
                ResolvedMode::Large
            } else if area.width >= 8 && area.height >= 3 {
                ResolvedMode::Compact
            } else {
                ResolvedMode::Glyph
            }
        }
        CrystalMode::Compact => {
            if area.width >= 8 && area.height >= 3 {
                ResolvedMode::Compact
            } else {
                ResolvedMode::Glyph
            }
        }
        CrystalMode::Glyph => ResolvedMode::Glyph,
        CrystalMode::Auto => {
            if area.width >= 60 && area.height >= 9 {
                ResolvedMode::Large
            } else if area.width >= 32 && area.height >= 6 {
                ResolvedMode::Compact
            } else {
                ResolvedMode::Glyph
            }
        }
    }
}

struct HexSpec {
    step_x: usize,
    step_y: usize,
    stagger: usize,
    center_x: usize,
    height: usize,
    solid: &'static [(i32, i32)],
    hollow: &'static [(i32, i32)],
}

const HEX_LARGE_SOLID: &[(i32, i32)] = &[
    (0, 0),
    (-1, 1),
    (0, 1),
    (1, 1),
    (-2, 2),
    (-1, 2),
    (0, 2),
    (1, 2),
    (2, 2),
    (-2, 3),
    (-1, 3),
    (0, 3),
    (1, 3),
    (2, 3),
    (-1, 4),
    (0, 4),
    (1, 4),
    (0, 5),
];

const HEX_LARGE_HOLLOW: &[(i32, i32)] = &[
    (0, 0),
    (-1, 1),
    (1, 1),
    (-2, 2),
    (2, 2),
    (-2, 3),
    (2, 3),
    (-1, 4),
    (1, 4),
    (0, 5),
];

const HEX_COMPACT_SOLID: &[(i32, i32)] = &[
    (0, 0),
    (-1, 1),
    (0, 1),
    (1, 1),
    (-1, 2),
    (0, 2),
    (1, 2),
    (0, 3),
];

const HEX_COMPACT_HOLLOW: &[(i32, i32)] = &[(0, 0), (-1, 1), (1, 1), (-1, 2), (1, 2), (0, 3)];

const HEX_LARGE: HexSpec = HexSpec {
    step_x: 6,
    step_y: 4,
    stagger: 3,
    center_x: 2,
    height: 6,
    solid: HEX_LARGE_SOLID,
    hollow: HEX_LARGE_HOLLOW,
};

const HEX_COMPACT: HexSpec = HexSpec {
    step_x: 4,
    step_y: 3,
    stagger: 2,
    center_x: 1,
    height: 4,
    solid: HEX_COMPACT_SOLID,
    hollow: HEX_COMPACT_HOLLOW,
};

struct HalfblockLayout {
    cols: usize,
    rows: usize,
    canvas_x: u16,
    canvas_y: u16,
    canvas_w: usize,
    canvas_px_h: usize,
    canvas_h: usize,
    marker_room: bool,
}

fn halfblock_layout(area: Rect, spec: &HexSpec) -> HalfblockLayout {
    let cap_w = usize::from(area.width.min(116));
    let cap_h = usize::from(area.height.min(20));
    let px_h = cap_h * 2;
    let tail_y = spec.height - spec.step_y;
    let rows = (px_h.saturating_sub(tail_y) / spec.step_y).max(1);
    let canvas_px_h = rows * spec.step_y + tail_y;
    let canvas_h = canvas_px_h.div_ceil(2);
    let stagger_pad = spec.step_x - spec.stagger - 1;
    let single_slack = 1;
    let cols = if rows > 1 {
        (cap_w.saturating_sub(stagger_pad) / spec.step_x).max(1)
    } else {
        (cap_w.saturating_add(single_slack) / spec.step_x).max(1)
    };
    let canvas_w = if rows > 1 {
        cols * spec.step_x + stagger_pad
    } else {
        cols * spec.step_x - single_slack
    };
    let canvas_x = area.x + area.width.saturating_sub(canvas_w as u16) / 2;
    let canvas_y = area.y + area.height.saturating_sub(canvas_h as u16) / 2;
    let marker_room = canvas_x >= area.x.saturating_add(2)
        && usize::from(area.right()) >= usize::from(canvas_x) + canvas_w + 2;
    HalfblockLayout {
        cols,
        rows,
        canvas_x,
        canvas_y,
        canvas_w,
        canvas_px_h,
        canvas_h,
        marker_room,
    }
}

#[derive(Default)]
pub(super) struct State {
    phase: Option<Phase>,
    dissolving: bool,
    since: Option<Instant>,
    interval: Option<Duration>,
    last_draw: Option<Instant>,
    progress_shown: Option<f64>,
    size: (usize, usize),
    // Center-out growth order, indexed by row-major display position.
    rank: Vec<usize>,
    projection: Projection,
    pixels: Vec<Color>,
}

impl State {
    pub(super) fn new_model(&mut self) {
        self.phase = None;
        self.dissolving = false;
        self.since = None;
        self.interval = None;
        self.last_draw = None;
        self.progress_shown = None;
        self.projection = Projection::default();
    }

    #[cfg(test)]
    pub(super) fn is_animating(&self) -> bool {
        self.interval.is_some()
    }

    pub(super) fn frame_interval(&self) -> Option<Duration> {
        self.interval
    }

    pub(super) fn has_unmapped(&self) -> bool {
        self.projection.cells.iter().any(|c| c.tier.is_none())
    }

    fn resize(&mut self, cols: usize, rows: usize) {
        if self.size == (cols, rows) {
            return;
        }
        self.size = (cols, rows);
        let mut order: Vec<_> = (0..cols * rows).collect();
        // Distance on an odd-row offset hex grid. Break ties deterministically
        // so the growth front stays still between progress reports.
        order.sort_unstable_by_key(|&i| {
            let row = i / cols;
            let dx = (2 * (i % cols) + row % 2).abs_diff(2 * (cols / 2) + (rows / 2) % 2);
            let dy = row.abs_diff(rows / 2);
            (dy.max((dx + dy) / 2), (i as u32).wrapping_mul(2654435761))
        });
        self.rank.resize(order.len(), 0);
        for (rank, i) in order.into_iter().enumerate() {
            self.rank[i] = rank;
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        phase: Phase,
        arch: Architecture,
        map: Option<&ExpertsMap>,
        color: bool,
        ascii: bool,
        animate: bool,
        mode: CrystalMode,
        now: Instant,
    ) {
        use Phase::*;
        self.interval = None;
        if area.is_empty() {
            return;
        }
        let ascii = ascii
            || ["⬢", "⬡", "◆", "◇", "·", "○"]
                .iter()
                .any(|s| s.width() != 1);
        let resolved = resolve_mode(area, mode, color, ascii);
        let spec = match resolved {
            ResolvedMode::Large => Some(&HEX_LARGE),
            ResolvedMode::Compact => Some(&HEX_COMPACT),
            ResolvedMode::Glyph => None,
        };
        let hb = spec.map(|s| halfblock_layout(area, s));
        // Keep the visual centered on wide dashboards. These are display limits;
        // the telemetry projection always uses the actual sample array length.
        let glyph_w = area.width.min(96);
        let glyph_h = area.height.min(12);
        let glyph_area = Rect::new(
            area.x + (area.width - glyph_w) / 2,
            area.y + (area.height - glyph_h) / 2,
            glyph_w,
            glyph_h,
        );
        let (cols, rows, marker_room, marker_x, marker_origin_y) = match &hb {
            Some(l) => (
                l.cols,
                l.rows,
                l.marker_room,
                l.canvas_x.saturating_sub(2),
                l.canvas_y,
            ),
            None => (
                usize::from(glyph_area.width / 2).max(1),
                usize::from(glyph_area.height),
                area.width >= glyph_w.saturating_add(4),
                glyph_area.x.saturating_sub(2),
                glyph_area.y,
            ),
        };
        self.resize(cols, rows);
        let count = self.rank.len();
        let resident = matches!(phase, Ready | Idle | Decode | Prefill);
        let map = map.filter(|m| {
            resident
                && !m.tier.is_empty()
                && matches!(
                    (arch, m.kind.as_deref()),
                    (Architecture::Moe, Some("experts")) | (Architecture::Dense, Some("weights"))
                )
        });
        if let Some(m) = map {
            self.projection.update(m, count);
        }
        let measured = map.is_some() && !self.projection.rates.is_empty();
        let previous = self.phase.replace(phase);
        if !previous.is_some_and(|p| std::mem::discriminant(&p) == std::mem::discriminant(&phase)) {
            self.dissolving =
                phase == Empty && matches!(previous, Some(Ready | Idle | Decode | Prefill));
            if !(phase == Empty && previous == Some(Unloading)) {
                self.since = Some(now);
            } else {
                self.dissolving = true;
            }
        }
        let elapsed = now
            .saturating_duration_since(self.since.unwrap_or(now))
            .as_secs_f64();
        let phase = if self.dissolving && elapsed < 0.8 {
            Unloading
        } else {
            phase
        };
        let t = if animate { elapsed } else { 0.0 };
        let dt = self
            .last_draw
            .map_or(0.0, |prev| {
                now.saturating_duration_since(prev).as_secs_f64()
            })
            .min(0.25);
        self.last_draw = Some(now);
        let period = match phase {
            Starting => 50,
            Loading(_) => 50,
            Ready if elapsed < 0.70 => 50,
            Prefill => 50,
            Decode if !measured || self.projection.peak > 0.0 => 67,
            Unloading if elapsed < 0.8 => 50,
            Error if elapsed < 0.35 => 67,
            _ => 0,
        };
        if animate && period > 0 {
            self.interval = Some(Duration::from_millis(period));
        }
        let formed_f = match phase {
            Loading(Some(p)) => {
                let target = p.clamp(0.0, 100.0);
                let next = match self.progress_shown {
                    Some(cur) if animate && target >= cur => {
                        if (target - cur).abs() < 0.15 {
                            target
                        } else {
                            cur + (target - cur) * (1.0 - (-dt * 7.5).exp())
                        }
                    }
                    _ => target,
                };
                self.progress_shown = Some(next);
                next * (count - 1) as f64 / 100.0
            }
            Unloading if animate => {
                self.progress_shown = None;
                (1.0 - t / 0.8).max(0.0) * count as f64
            }
            _ => {
                self.progress_shown = None;
                0.0
            }
        };
        let formed = formed_f.round() as usize;
        let head = (t / if phase == Prefill { 0.85 } else { 2.2 } * rows as f64) % rows as f64;
        // A wide layout has a free gutter for the sweep or busiest measured row.
        if marker_room && animate {
            let marker = match phase {
                Prefill => Some(head as usize),
                Decode if arch == Architecture::Dense => Some(head as usize),
                Decode if measured && self.projection.peak > 0.0 => self
                    .projection
                    .cells
                    .iter()
                    .position(|c| c.routed == self.projection.peak)
                    .map(|i| i / cols),
                _ => None,
            };
            if let Some(row) = marker {
                let style = if color {
                    Style::default().fg(theme::ACCENT)
                } else {
                    Style::default().add_modifier(Modifier::BOLD)
                };
                let my = match spec {
                    Some(s) => marker_origin_y + ((row * s.step_y + s.height / 2) / 2) as u16,
                    None => marker_origin_y + row as u16,
                };
                frame.buffer_mut()[(marker_x, my)]
                    .set_symbol(if ascii { ">" } else { "●" })
                    .set_style(style);
            }
        }
        let pulse = (t * 5.0).cos() * 0.5 + 0.5;
        let wave = (t * 0.6).fract();
        if let (Some(_), Some(l)) = (spec, &hb) {
            let needed = l.canvas_w * l.canvas_px_h;
            self.pixels.resize(needed, theme::BG);
            self.pixels.fill(theme::BG);
        }
        for (i, &rank) in self.rank.iter().enumerate() {
            let row = i / cols;
            let col = i % cols;
            let sample = map.map(|_| self.projection.cells[i]).unwrap_or_default();
            let mut stone = sample.tier.map_or(theme::UNMAPPED, tier_color);
            if phase == Decode && measured && sample.routed == 0.0 && sample.recent > 0.0 {
                // Subtle warm burnt-orange afterglow only for idle recently routed experts.
                stone = theme::thermal(stone, 0.10 * (1.0 - 1.0 / (1.0 + sample.recent)));
            }
            let radius = (rank as f64 / count as f64).sqrt();
            let mut solid = resident;
            let mut bright = false;
            let mut fg = theme::RAISED;
            match phase {
                Starting | Loading(None) => {
                    let glow = (1.0 - (radius - wave).abs() / 0.14).max(0.0);
                    let seed = (1..=6).contains(&rank);
                    solid = seed || (animate && phase != Starting && rank != 0 && glow > 0.25);
                    if solid {
                        if seed {
                            fg = theme::thermal(theme::UNMAPPED, 0.25 + 0.45 * pulse);
                            bright = animate && pulse > 0.7;
                        } else {
                            fg = theme::thermal(theme::UNMAPPED, 0.15 + 0.65 * glow);
                            bright = animate && glow > 0.6;
                        }
                    }
                }
                Loading(Some(_)) | Unloading => {
                    solid = rank != 0 && rank <= formed;
                    if solid {
                        let edge_width = ((count as f64) / 16.0).max(2.0);
                        let dist = (formed_f - rank as f64).max(0.0);
                        if dist < edge_width {
                            let edge_glow = (1.0 - dist / edge_width) * (0.45 + 0.35 * pulse);
                            fg = theme::thermal(theme::UNMAPPED, edge_glow);
                            bright = animate && edge_glow > 0.35;
                        } else {
                            fg = theme::UNMAPPED;
                        }
                    } else if rank != 0 && formed == 0 && phase != Unloading && rank <= 6 {
                        fg = theme::blend(theme::RULE, theme::FG_3, pulse * 0.5);
                        bright = animate && pulse > 0.5;
                    }
                }
                Error => {
                    let flash = if animate {
                        (1.0 - t / 0.35).max(0.0)
                    } else {
                        0.0
                    };
                    fg = theme::blend(theme::RULE, theme::ERR, 0.28 + 0.72 * flash);
                    solid = flash > 0.0;
                    bright = flash > 0.0;
                }
                Empty | Unavailable => {}
                _ => {
                    let activity = match phase {
                        Ready if animate && t < 0.70 => {
                            let front = t / 0.70 * 1.25;
                            (1.0 - (radius - front).abs() / 0.28).max(0.0)
                        }
                        Decode
                            if arch == Architecture::Moe
                                && measured
                                && self.projection.peak > 0.0 =>
                        {
                            let span = self.projection.peak - self.projection.floor;
                            let norm = if span > 0.0 {
                                ((sample.routed - self.projection.floor) / span).clamp(0.0, 1.0)
                            } else {
                                (sample.routed / self.projection.peak).clamp(0.0, 1.0)
                            };
                            let strength = norm.powf(1.25);
                            strength * if animate { 0.86 + 0.14 * pulse } else { 1.0 }
                        }
                        Prefill | Decode
                            if animate && (phase == Prefill || arch == Architecture::Dense) =>
                        {
                            let d = (head + rows as f64 - row as f64) % rows as f64;
                            let trail = (if phase == Prefill { 3.2_f64 } else { 2.8 })
                                .min((rows as f64 - 0.5).max(1.0));
                            let u = (1.0 - d / trail).max(0.0);
                            u.powf(1.2)
                        }
                        Decode if animate && arch == Architecture::Moe && !measured => {
                            // Illustrative sparse pulses only when routing is unavailable.
                            let moe_wave = (t * 0.45).fract();
                            let offset = f64::from((i as u32).wrapping_mul(2654435761))
                                / f64::from(u32::MAX);
                            (1.0 - (offset + moe_wave).fract() * 10.5)
                                .max(0.0)
                                .powf(1.35)
                        }
                        Decode if animate && arch == Architecture::Unknown => 0.18 * pulse,
                        _ => 0.0,
                    };
                    bright = activity >= 0.25;
                    let base = if phase == Ready && animate && t < 0.70 {
                        let front = t / 0.70 * 1.25;
                        let settle = ((front - radius) / 0.28 + 0.5).clamp(0.0, 1.0);
                        theme::blend(theme::UNMAPPED, stone, settle)
                    } else {
                        stone
                    };
                    fg = if phase == Decode && arch == Architecture::Moe {
                        theme::thermal_peak(base, activity)
                    } else {
                        theme::thermal(base, activity)
                    };
                    if phase == Prefill && activity > 0.92 {
                        fg = theme::EMBER_HOT;
                    }
                }
            }
            if let (Some(s), Some(l)) = (spec, &hb) {
                let cx = (col * s.step_x + (row % 2) * s.stagger + s.center_x) as i32;
                let y0 = (row * s.step_y) as i32;
                let mask = if solid { s.solid } else { s.hollow };
                for &(dx, dy) in mask {
                    let px = cx + dx;
                    let py = y0 + dy;
                    if px >= 0 && py >= 0 {
                        let (px, py) = (px as usize, py as usize);
                        if px < l.canvas_w && py < l.canvas_px_h {
                            self.pixels[py * l.canvas_w + px] = fg;
                        }
                    }
                }
            } else {
                let x = glyph_area.x
                    + (2 * col + (row % 2).min(usize::from(glyph_area.width - 1))) as u16;
                let y = glyph_area.y + row as u16;
                let (glyph, style) = glyph(ascii, color, solid, bright, fg, sample.tier, resident);
                frame.buffer_mut()[(x, y)]
                    .set_symbol(glyph)
                    .set_style(style);
            }
        }
        if let Some(l) = hb {
            let buf = frame.buffer_mut();
            for cy in 0..l.canvas_h {
                let top_row = 2 * cy * l.canvas_w;
                let bot_row = (2 * cy + 1) * l.canvas_w;
                let has_bot = 2 * cy + 1 < l.canvas_px_h;
                let y = l.canvas_y + cy as u16;
                for cx in 0..l.canvas_w {
                    let top = self.pixels[top_row + cx];
                    let bot = if has_bot {
                        self.pixels[bot_row + cx]
                    } else {
                        theme::BG
                    };
                    if top == theme::BG && bot == theme::BG {
                        continue;
                    }
                    let (sym, style) = if top == bot {
                        ("█", Style::default().fg(top).bg(theme::BG))
                    } else if top == theme::BG {
                        ("▄", Style::default().fg(bot).bg(theme::BG))
                    } else if bot == theme::BG {
                        ("▀", Style::default().fg(top).bg(theme::BG))
                    } else {
                        ("▀", Style::default().fg(top).bg(bot))
                    };
                    buf[(l.canvas_x + cx as u16, y)]
                        .set_symbol(sym)
                        .set_style(style);
                }
            }
        }
    }
}

fn glyph(
    ascii: bool,
    color: bool,
    solid: bool,
    bright: bool,
    fg: Color,
    tier: Option<u8>,
    resident: bool,
) -> (&'static str, Style) {
    let mut style = Style::default();
    if color {
        style = style.fg(fg);
    } else if bright {
        style = style.add_modifier(Modifier::BOLD);
    } else if !solid {
        style = style.add_modifier(Modifier::DIM);
    }
    let glyph = if ascii {
        match (bright, solid, tier) {
            (true, _, _) => "#",
            (_, false, _) => ".",
            (_, _, Some(0)) => "V",
            (_, _, Some(1)) => "P",
            (_, _, Some(2)) => "R",
            (_, _, Some(3)) => "S",
            _ => "o",
        }
    } else if !color && bright {
        "◆"
    } else if !solid {
        "⬡"
    } else if color {
        "⬢"
    } else {
        match tier {
            Some(1) => "◇",
            Some(2) => "⬡",
            Some(3) => "·",
            None if resident => "○",
            _ => "⬢",
        }
    };
    (glyph, style)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend, buffer::Buffer};

    #[allow(clippy::too_many_arguments)]
    fn render_at(
        state: &mut State,
        width: u16,
        height: u16,
        phase: Phase,
        arch: Architecture,
        map: Option<&ExpertsMap>,
        mode: CrystalMode,
        now: Instant,
        animate: bool,
    ) -> Buffer {
        let mut term = Terminal::new(TestBackend::new(width, height)).unwrap();
        term.draw(|frame| {
            state.draw(
                frame,
                frame.area(),
                phase,
                arch,
                map,
                true,
                false,
                animate,
                mode,
                now,
            )
        })
        .unwrap();
        term.backend().buffer().clone()
    }

    fn render(
        state: &mut State,
        phase: Phase,
        arch: Architecture,
        map: Option<&ExpertsMap>,
        now: Instant,
        animate: bool,
    ) -> Buffer {
        render_at(
            state,
            20,
            7,
            phase,
            arch,
            map,
            CrystalMode::Auto,
            now,
            animate,
        )
    }

    #[test]
    fn formation_keeps_the_core_empty_until_ready_and_stops() {
        let mut state = State::default();
        let now = Instant::now();
        let mut settle = |phase, start_ms, end_ms| {
            let mut last = render(
                &mut state,
                phase,
                Architecture::Unknown,
                None,
                now + Duration::from_millis(start_ms),
                true,
            );
            let mut ms = start_ms + 50;
            while ms <= end_ms {
                last = render(
                    &mut state,
                    phase,
                    Architecture::Unknown,
                    None,
                    now + Duration::from_millis(ms),
                    true,
                );
                ms += 50;
            }
            last
        };
        let full = |buf: &Buffer| buf.content().iter().filter(|c| c.symbol() == "⬢").count();
        assert_eq!(full(&settle(Phase::Starting, 0, 0)), 6);
        assert_eq!(full(&settle(Phase::Loading(Some(0.0)), 100, 100)), 0);
        assert_eq!(full(&settle(Phase::Loading(Some(42.0)), 150, 1650)), 29);
        let pending = settle(Phase::Loading(Some(100.0)), 1700, 3200);
        assert_eq!(full(&pending), 69);
        assert_eq!(pending[(11, 3)].symbol(), "⬡");
        let ready = settle(Phase::Ready, 3300, 3300);
        assert_eq!(ready[(11, 3)].fg, theme::ACCENT);
        assert_eq!(full(&ready), 70);
        assert_eq!(
            settle(Phase::Ready, 4100, 4100),
            settle(Phase::Idle, 4200, 4200)
        );
        assert!(!state.is_animating());
    }

    #[test]
    fn loading_progress_eases_smoothly_across_coarse_updates() {
        let mut state = State::default();
        let now = Instant::now();
        let full = |buf: &Buffer| buf.content().iter().filter(|c| c.symbol() == "⬢").count();
        let mut frame = |p, ms| {
            render(
                &mut state,
                Phase::Loading(Some(p)),
                Architecture::Unknown,
                None,
                now + Duration::from_millis(ms),
                true,
            )
        };
        assert_eq!(full(&frame(0.0, 0)), 0);
        let mid1 = full(&frame(50.0, 50));
        let mid2 = full(&frame(50.0, 150));
        let mut settled = mid2;
        let mut ms = 200;
        while ms <= 1500 {
            settled = full(&frame(50.0, ms));
            ms += 50;
        }
        assert!(0 < mid1 && mid1 < mid2 && mid2 <= settled);
        assert_eq!(settled, (0.5 * 69.0_f64).round() as usize);
    }

    #[test]
    fn dense_rows_and_prefill_waves_are_distinct() {
        let now = Instant::now();
        let mut state = State::default();
        let frame = render(
            &mut state,
            Phase::Decode,
            Architecture::Dense,
            None,
            now,
            true,
        );
        assert_eq!(
            frame
                .content()
                .iter()
                .filter(|c| c.fg == theme::ACCENT)
                .count(),
            10
        );
        let next = render(
            &mut state,
            Phase::Decode,
            Architecture::Dense,
            None,
            now + Duration::from_millis(450),
            true,
        );
        assert_ne!(frame, next);
        let read = render(
            &mut state,
            Phase::Prefill,
            Architecture::Dense,
            None,
            now,
            true,
        );
        assert_eq!(
            read.content()
                .iter()
                .filter(|c| c.fg == theme::EMBER_HOT)
                .count(),
            10
        );
    }

    #[test]
    fn measured_moe_never_lights_unrouted_or_duplicate_samples() {
        let mut map = ExpertsMap {
            kind: Some("experts".into()),
            tier: vec![0, 1, 2, 3],
            routed: vec![0., 6., 0., 0.],
            ..Default::default()
        };
        let mut state = State::default();
        let now = Instant::now();
        for animate in [false, true] {
            let frame = render(
                &mut state,
                Phase::Decode,
                Architecture::Moe,
                Some(&map),
                now,
                animate,
            );
            for color in [theme::VRAM, theme::EMBER_PEAK, theme::RAM, theme::WARN] {
                assert_eq!(frame.content().iter().filter(|c| c.fg == color).count(), 1);
            }
            assert_eq!(state.is_animating(), animate);
        }
        map.routed.fill(0.);
        let frame = render(
            &mut state,
            Phase::Decode,
            Architecture::Moe,
            Some(&map),
            now,
            true,
        );
        assert!(
            frame
                .content()
                .iter()
                .all(|c| c.fg != theme::ACCENT && c.fg != theme::EMBER_PEAK)
        );
        assert!(!state.is_animating());
        let lost = render(
            &mut state,
            Phase::Unavailable,
            Architecture::Moe,
            Some(&map),
            now,
            true,
        );
        assert!(!lost.content().iter().any(|c| c.symbol() == "⬢"));
    }

    #[test]
    fn compact_projection_preserves_lookup_sum_and_rejects_partial_arrays() {
        let mut map = ExpertsMap {
            kind: Some("experts".into()),
            tier: vec![0, 0, 3, 1, 2, 3],
            routed: vec![0., 1., 0., 0., 2., 3.],
            ..Default::default()
        };
        let mut projection = Projection::default();
        projection.update(&map, 2);
        assert_eq!(projection.cells[0].tier, Some(0));
        assert_eq!(projection.cells[1].tier, None);
        assert_eq!(projection.cells[1].routed, 5.);
        map.routed.pop();
        projection.update(&map, 2);
        assert!(projection.rates.is_empty());
    }

    #[test]
    fn finite_transitions_stop_and_reduced_motion_never_ticks() {
        let mut state = State::default();
        let now = Instant::now();
        for phase in [Phase::Unloading, Phase::Error, Phase::Ready] {
            state.new_model();
            render(&mut state, phase, Architecture::Unknown, None, now, true);
            assert!(state.frame_interval().is_some());
            render(
                &mut state,
                phase,
                Architecture::Unknown,
                None,
                now + Duration::from_secs(2),
                true,
            );
            assert!(!state.is_animating());
        }
        for phase in [
            Phase::Starting,
            Phase::Loading(None),
            Phase::Decode,
            Phase::Prefill,
            Phase::Empty,
        ] {
            let a = render(&mut state, phase, Architecture::Dense, None, now, false);
            let b = render(
                &mut state,
                phase,
                Architecture::Dense,
                None,
                now + Duration::from_secs(1),
                false,
            );
            assert_eq!(a, b);
            assert!(!state.is_animating());
        }
    }

    #[test]
    fn external_unload_dissolves_once_and_stops() {
        let now = Instant::now();
        let mut state = State::default();
        render(
            &mut state,
            Phase::Idle,
            Architecture::Dense,
            None,
            now,
            true,
        );
        let before = render(
            &mut state,
            Phase::Empty,
            Architecture::Unknown,
            None,
            now,
            true,
        );
        assert!(state.is_animating());
        let after = render(
            &mut state,
            Phase::Empty,
            Architecture::Unknown,
            None,
            now + Duration::from_secs(1),
            true,
        );
        assert_ne!(before, after);
        assert!(!state.is_animating());
    }

    #[test]
    fn ascii_and_monochrome_distinguish_unknown_placement() {
        for color in [true, false] {
            for (tier, expected) in [
                (None, "o"),
                (Some(0), "V"),
                (Some(1), "P"),
                (Some(2), "R"),
                (Some(3), "S"),
            ] {
                assert_eq!(
                    glyph(true, color, true, false, theme::BORDER, tier, true).0,
                    expected
                );
            }
        }
        assert_eq!(
            glyph(false, false, true, false, theme::BORDER, None, true).0,
            "○"
        );
        assert_eq!(
            glyph(false, false, true, false, theme::BORDER, Some(0), true).0,
            "⬢"
        );
    }

    #[test]
    fn dense_decode_decays_across_three_trailing_rows() {
        let now = Instant::now();
        let mut state = State::default();
        let map = ExpertsMap {
            kind: Some("weights".into()),
            tier: vec![1; 70],
            ..Default::default()
        };
        let frame = render(
            &mut state,
            Phase::Decode,
            Architecture::Dense,
            Some(&map),
            now,
            true,
        );
        let row_fg = |row: u16| {
            let x = row % 2;
            frame[(x, row)].fg
        };
        let trail = 2.8_f64;
        assert_eq!(row_fg(0), theme::ACCENT);
        assert_eq!(
            row_fg(6),
            theme::thermal(theme::PEER, (1.0 - 1.0 / trail).powf(1.2))
        );
        assert_eq!(
            row_fg(5),
            theme::thermal(theme::PEER, (1.0 - 2.0 / trail).powf(1.2))
        );
        for row in [1, 2, 3, 4] {
            assert_eq!(row_fg(row), theme::PEER);
        }
    }

    #[test]
    fn moe_activation_overlays_thermal_and_preserves_unactivated_tiers() {
        let now = Instant::now();
        let mut state = State::default();
        // Measured MoE: active cell lights up, recent gets warm afterglow, untouched keep tier colors.
        let mut tier = vec![0; 70];
        tier[1] = 1;
        tier[2] = 2;
        tier[3] = 3;
        tier[4] = 9;
        let mut routed = vec![0.0; 70];
        routed[1] = 5.0;
        let mut recent = vec![0.0; 70];
        recent[2] = 2.0;
        let map = ExpertsMap {
            kind: Some("experts".into()),
            tier,
            routed,
            recent,
            ..Default::default()
        };
        let frame = render(
            &mut state,
            Phase::Decode,
            Architecture::Moe,
            Some(&map),
            now,
            true,
        );
        assert_eq!(
            frame
                .content()
                .iter()
                .filter(|c| c.fg == theme::VRAM)
                .count(),
            66
        );
        assert_eq!(
            frame
                .content()
                .iter()
                .filter(|c| c.fg == theme::EMBER_PEAK)
                .count(),
            1
        );
        assert_eq!(
            frame
                .content()
                .iter()
                .filter(|c| c.fg == theme::WARN)
                .count(),
            1
        );
        assert_eq!(
            frame
                .content()
                .iter()
                .filter(|c| c.fg == theme::UNMAPPED)
                .count(),
            1
        );
        let recent_expected = theme::thermal(theme::RAM, 0.10 * (1.0 - 1.0 / 3.0));
        assert_ne!(recent_expected, theme::RAM);
        assert_eq!(
            frame
                .content()
                .iter()
                .filter(|c| c.fg == recent_expected)
                .count(),
            1
        );

        // Illustrative MoE: sparse thermal overlay, majority stay at exact placement color.
        state.new_model();
        let unrouted = ExpertsMap {
            kind: Some("experts".into()),
            tier: [0, 1, 2, 3].repeat(18)[..70].to_vec(),
            ..Default::default()
        };
        let frame = render(
            &mut state,
            Phase::Decode,
            Architecture::Moe,
            Some(&unrouted),
            now,
            true,
        );
        let placements = [theme::VRAM, theme::PEER, theme::RAM, theme::WARN];
        let hex_cells: Vec<_> = frame
            .content()
            .iter()
            .filter(|c| c.symbol() == "⬢")
            .collect();
        assert_eq!(hex_cells.len(), 70);
        let untouched = hex_cells
            .iter()
            .filter(|c| placements.contains(&c.fg))
            .count();
        let thermal_cells = hex_cells.len() - untouched;
        assert!(thermal_cells > 0);
        assert!(untouched > thermal_cells);
    }

    #[test]
    fn small_windows_and_monochrome_ascii_are_safe() {
        let mut state = State::default();
        for (w, h) in [(1, 1), (1, 5), (2, 1), (50, 20)] {
            let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
            term.draw(|frame| {
                state.draw(
                    frame,
                    frame.area(),
                    Phase::Prefill,
                    Architecture::Moe,
                    None,
                    false,
                    true,
                    true,
                    CrystalMode::Auto,
                    Instant::now(),
                )
            })
            .unwrap();
            assert!(
                term.backend()
                    .buffer()
                    .content()
                    .iter()
                    .all(|c| c.symbol().is_ascii() && c.fg == Color::Reset)
            );
        }
    }

    #[test]
    fn resolve_mode_respects_thresholds_fallbacks_and_overrides() {
        let spacious = Rect::new(0, 0, 96, 12);
        let medium = Rect::new(0, 0, 48, 8);
        let tiny = Rect::new(0, 0, 20, 5);
        assert_eq!(
            resolve_mode(spacious, CrystalMode::Auto, true, false),
            ResolvedMode::Large
        );
        assert_eq!(
            resolve_mode(medium, CrystalMode::Auto, true, false),
            ResolvedMode::Compact
        );
        assert_eq!(
            resolve_mode(tiny, CrystalMode::Auto, true, false),
            ResolvedMode::Glyph
        );
        assert_eq!(
            resolve_mode(spacious, CrystalMode::Auto, false, false),
            ResolvedMode::Glyph
        );
        assert_eq!(
            resolve_mode(spacious, CrystalMode::Auto, true, true),
            ResolvedMode::Glyph
        );
        assert_eq!(
            resolve_mode(spacious, CrystalMode::Compact, true, false),
            ResolvedMode::Compact
        );
        assert_eq!(
            resolve_mode(spacious, CrystalMode::Glyph, true, false),
            ResolvedMode::Glyph
        );
        assert_eq!(
            resolve_mode(Rect::new(0, 0, 10, 3), CrystalMode::Large, true, false),
            ResolvedMode::Compact
        );
        assert_eq!(
            resolve_mode(Rect::new(0, 0, 7, 3), CrystalMode::Compact, true, false),
            ResolvedMode::Glyph
        );
    }

    #[test]
    fn halfblock_masks_have_zero_overlap_and_stay_in_bounds() {
        for (spec, area) in [
            (&HEX_LARGE, Rect::new(0, 0, 96, 14)),
            (&HEX_LARGE, Rect::new(0, 0, 116, 20)),
            (&HEX_LARGE, Rect::new(0, 0, 12, 4)),
            (&HEX_COMPACT, Rect::new(0, 0, 48, 8)),
            (&HEX_COMPACT, Rect::new(0, 0, 116, 20)),
            (&HEX_COMPACT, Rect::new(0, 0, 8, 3)),
        ] {
            let layout = halfblock_layout(area, spec);
            assert!(layout.canvas_w <= usize::from(area.width));
            assert!(layout.canvas_h <= usize::from(area.height));
            let mut owner = vec![usize::MAX; layout.canvas_w * layout.canvas_px_h];
            for row in 0..layout.rows {
                for col in 0..layout.cols {
                    let id = row * layout.cols + col;
                    let cx = (col * spec.step_x + (row % 2) * spec.stagger + spec.center_x) as i32;
                    let y0 = (row * spec.step_y) as i32;
                    for &(dx, dy) in spec.solid {
                        let px = cx + dx;
                        let py = y0 + dy;
                        assert!(px >= 0 && py >= 0);
                        let (px, py) = (px as usize, py as usize);
                        assert!(px < layout.canvas_w && py < layout.canvas_px_h);
                        let slot = py * layout.canvas_w + px;
                        assert_eq!(
                            owner[slot],
                            usize::MAX,
                            "overlap at ({px}, {py}) between {} and {id}",
                            owner[slot]
                        );
                        owner[slot] = id;
                    }
                }
            }
        }
    }

    #[test]
    fn large_and_compact_render_dense_wave_and_moe_placement() {
        let now = Instant::now();
        let dense = ExpertsMap {
            kind: Some("weights".into()),
            tier: vec![0; 120],
            ..Default::default()
        };
        for (w, h, mode) in [(96, 14, CrystalMode::Large), (48, 8, CrystalMode::Compact)] {
            let mut state = State::default();
            let buf = render_at(
                &mut state,
                w,
                h,
                Phase::Decode,
                Architecture::Dense,
                Some(&dense),
                mode,
                now,
                true,
            );
            assert!(
                buf.content()
                    .iter()
                    .any(|c| matches!(c.symbol(), "▀" | "▄" | "█"))
            );
            assert!(
                buf.content()
                    .iter()
                    .any(|c| c.fg == theme::ACCENT || c.bg == theme::ACCENT)
            );
            assert!(
                buf.content()
                    .iter()
                    .any(|c| c.fg == theme::VRAM || c.bg == theme::VRAM)
            );
        }

        let mut moe_tier = vec![0; 90];
        moe_tier[25..50].fill(1);
        moe_tier[50..75].fill(2);
        moe_tier[75..90].fill(9);
        let moe = ExpertsMap {
            kind: Some("experts".into()),
            tier: moe_tier,
            routed: (0..90).map(|i| if i == 10 { 9.0 } else { 0.0 }).collect(),
            recent: (0..90).map(|i| if i == 25 { 2.0 } else { 0.0 }).collect(),
            ..Default::default()
        };
        let mut state = State::default();
        let buf = render_at(
            &mut state,
            96,
            14,
            Phase::Decode,
            Architecture::Moe,
            Some(&moe),
            CrystalMode::Auto,
            now,
            true,
        );
        for expected in [
            theme::VRAM,
            theme::PEER,
            theme::RAM,
            theme::UNMAPPED,
            theme::EMBER_PEAK,
        ] {
            assert!(
                buf.content()
                    .iter()
                    .any(|c| c.fg == expected || c.bg == expected),
                "missing color {expected:?} in A1 MoE render"
            );
        }
    }

    #[test]
    fn resizing_and_full_lifecycle_stay_clean() {
        let now = Instant::now();
        let mut state = State::default();
        let map = ExpertsMap {
            kind: Some("weights".into()),
            tier: [0, 1, 2].repeat(40),
            ..Default::default()
        };
        let sizes = [(96, 14), (48, 8), (20, 7), (96, 14)];
        for (idx, (w, h)) in sizes.into_iter().enumerate() {
            let buf = render_at(
                &mut state,
                w,
                h,
                Phase::Decode,
                Architecture::Dense,
                Some(&map),
                CrystalMode::Auto,
                now + Duration::from_millis(idx as u64 * 120),
                true,
            );
            assert!(buf.content().iter().any(|c| c.symbol() != " "));
        }
        let phases = [
            Phase::Starting,
            Phase::Loading(Some(0.0)),
            Phase::Loading(Some(50.0)),
            Phase::Ready,
            Phase::Prefill,
            Phase::Decode,
            Phase::Unloading,
            Phase::Empty,
        ];
        for (idx, phase) in phases.into_iter().enumerate() {
            render_at(
                &mut state,
                96,
                14,
                phase,
                Architecture::Dense,
                Some(&map),
                CrystalMode::Auto,
                now + Duration::from_millis(500 + idx as u64 * 200),
                true,
            );
        }
    }

    #[test]
    fn ready_transition_crossfades_from_unmapped_to_placement_and_stops() {
        let now = Instant::now();
        let mut state = State::default();
        let map = ExpertsMap {
            kind: Some("weights".into()),
            tier: vec![0; 90],
            ..Default::default()
        };
        let has_color = |buf: &Buffer, color: Color| {
            buf.content().iter().any(|c| c.fg == color || c.bg == color)
        };
        let t0 = render_at(
            &mut state,
            96,
            14,
            Phase::Ready,
            Architecture::Dense,
            Some(&map),
            CrystalMode::Auto,
            now,
            true,
        );
        assert!(state.is_animating());
        assert!(has_color(&t0, theme::ACCENT));
        assert!(has_color(&t0, theme::UNMAPPED));

        let mid = render_at(
            &mut state,
            96,
            14,
            Phase::Ready,
            Architecture::Dense,
            Some(&map),
            CrystalMode::Auto,
            now + Duration::from_millis(350),
            true,
        );
        assert!(state.is_animating());
        assert!(has_color(&mid, theme::VRAM));

        let settled = render_at(
            &mut state,
            96,
            14,
            Phase::Ready,
            Architecture::Dense,
            Some(&map),
            CrystalMode::Auto,
            now + Duration::from_millis(800),
            true,
        );
        assert!(!state.is_animating());
        for cell in settled.content() {
            if matches!(cell.symbol(), "▀" | "▄" | "█") {
                assert!(
                    cell.fg == theme::VRAM || cell.fg == theme::BG,
                    "unexpected fg {:?} after Ready settle",
                    cell.fg
                );
                assert!(
                    cell.bg == theme::VRAM || cell.bg == theme::BG,
                    "unexpected bg {:?} after Ready settle",
                    cell.bg
                );
            }
        }
    }

    #[test]
    fn realistic_moe_256_experts_across_all_adaptive_modes() {
        let now = Instant::now();
        let mut tier = vec![0; 256];
        tier[80..150].fill(1);
        tier[150..210].fill(2);
        tier[210..256].fill(3);
        let mut routed = vec![0.0; 256];
        routed[15] = 10.0;
        routed[100] = 6.0;
        routed[175] = 10.0;
        let mut recent = vec![0.0; 256];
        recent[50] = 2.5;
        let mut map = ExpertsMap {
            kind: Some("experts".into()),
            tier,
            routed,
            recent,
            total: Some(256),
            ..Default::default()
        };
        let has_color = |buf: &Buffer, color: Color| {
            buf.content().iter().any(|c| c.fg == color || c.bg == color)
        };
        for (w, h, expected_mode) in [
            (110, 16, ResolvedMode::Large),
            (52, 9, ResolvedMode::Compact),
            (28, 7, ResolvedMode::Glyph),
        ] {
            assert_eq!(
                resolve_mode(Rect::new(0, 0, w, h), CrystalMode::Auto, true, false),
                expected_mode
            );
            let mut state = State::default();
            let buf = render_at(
                &mut state,
                w,
                h,
                Phase::Decode,
                Architecture::Moe,
                Some(&map),
                CrystalMode::Auto,
                now,
                true,
            );
            for color in [
                theme::VRAM,
                theme::PEER,
                theme::RAM,
                theme::WARN,
                theme::EMBER_PEAK,
            ] {
                assert!(
                    has_color(&buf, color),
                    "missing {color:?} in {expected_mode:?} ({w}x{h})"
                );
            }
            assert!(state.is_animating());
        }
        map.routed.fill(0.0);
        let mut state = State::default();
        let idle = render_at(
            &mut state,
            110,
            16,
            Phase::Decode,
            Architecture::Moe,
            Some(&map),
            CrystalMode::Auto,
            now,
            true,
        );
        assert!(!state.is_animating());
        assert!(!has_color(&idle, theme::ACCENT));
        assert!(!has_color(&idle, theme::EMBER_PEAK));
    }

    #[test]
    fn idle_has_zero_ticks_and_steady_frames_avoid_reallocations() {
        let now = Instant::now();
        let mut state = State::default();
        for phase in [Phase::Idle, Phase::Empty, Phase::Unavailable] {
            state.new_model();
            render_at(
                &mut state,
                96,
                14,
                phase,
                Architecture::Dense,
                None,
                CrystalMode::Auto,
                now,
                true,
            );
            assert!(
                state.frame_interval().is_none(),
                "expected no tick for {phase:?}"
            );
        }
        for (phase, ms) in [
            (Phase::Ready, 800u64),
            (Phase::Unloading, 1000),
            (Phase::Error, 500),
        ] {
            state.new_model();
            render_at(
                &mut state,
                96,
                14,
                phase,
                Architecture::Dense,
                None,
                CrystalMode::Auto,
                now,
                true,
            );
            render_at(
                &mut state,
                96,
                14,
                phase,
                Architecture::Dense,
                None,
                CrystalMode::Auto,
                now + Duration::from_millis(ms),
                true,
            );
            assert!(
                state.frame_interval().is_none(),
                "expected {phase:?} to stop after {ms}ms"
            );
        }
        for phase in [
            Phase::Starting,
            Phase::Loading(Some(50.0)),
            Phase::Ready,
            Phase::Prefill,
            Phase::Decode,
            Phase::Unloading,
            Phase::Error,
        ] {
            state.new_model();
            render_at(
                &mut state,
                96,
                14,
                phase,
                Architecture::Dense,
                None,
                CrystalMode::Auto,
                now,
                false,
            );
            assert!(
                state.frame_interval().is_none(),
                "expected no tick with animate=false for {phase:?}"
            );
        }

        let map = ExpertsMap {
            kind: Some("weights".into()),
            tier: vec![0; 171],
            ..Default::default()
        };
        state.new_model();
        render_at(
            &mut state,
            116,
            20,
            Phase::Decode,
            Architecture::Dense,
            Some(&map),
            CrystalMode::Auto,
            now,
            true,
        );
        let cap = state.pixels.capacity();
        assert!(cap > 0);
        for frame_idx in 1..=60u64 {
            render_at(
                &mut state,
                116,
                20,
                Phase::Decode,
                Architecture::Dense,
                Some(&map),
                CrystalMode::Auto,
                now + Duration::from_millis(frame_idx * 67),
                true,
            );
            assert_eq!(
                state.pixels.capacity(),
                cap,
                "pixels buffer reallocated on frame {frame_idx}"
            );
        }
    }

    #[test]
    fn measured_moe_keeps_low_routing_calm_and_highlights_peaks() {
        let now = Instant::now();
        let mut state = State::default();
        let map = ExpertsMap {
            kind: Some("experts".into()),
            tier: vec![0, 0, 0, 0],
            routed: vec![0.0, 2.0, 5.0, 10.0],
            recent: vec![0.0; 4],
            ..Default::default()
        };
        let buf = render_at(
            &mut state,
            4,
            2,
            Phase::Decode,
            Architecture::Moe,
            Some(&map),
            CrystalMode::Glyph,
            now,
            false,
        );
        let l1 = |a: Color, b: Color| -> u32 {
            let (Color::Rgb(ar, ag, ab), Color::Rgb(br, bg, bb)) = (a, b) else {
                panic!("expected RGB colors");
            };
            ar.abs_diff(br) as u32 + ag.abs_diff(bg) as u32 + ab.abs_diff(bb) as u32
        };
        assert_eq!(buf[(0, 0)].fg, theme::VRAM);
        assert_eq!(buf[(3, 1)].fg, theme::EMBER_PEAK);
        let low = buf[(2, 0)].fg;
        let old_low = theme::thermal(theme::VRAM, 0.2_f64.sqrt());
        assert!(l1(low, theme::VRAM) < l1(low, theme::EMBER_PEAK));
        assert!(l1(low, theme::VRAM) < l1(old_low, theme::VRAM));
    }

    #[test]
    fn measured_moe_subtracts_uniform_background_floor() {
        let now = Instant::now();
        let mut state = State::default();
        let map = ExpertsMap {
            kind: Some("experts".into()),
            tier: vec![0; 10],
            routed: vec![30.0, 31.0, 32.0, 33.0, 34.0, 35.0, 60.0, 70.0, 95.0, 100.0],
            recent: vec![0.0; 10],
            ..Default::default()
        };
        let buf = render_at(
            &mut state,
            10,
            2,
            Phase::Decode,
            Architecture::Moe,
            Some(&map),
            CrystalMode::Glyph,
            now,
            false,
        );
        let l1 = |a: Color, b: Color| -> u32 {
            let (Color::Rgb(ar, ag, ab), Color::Rgb(br, bg, bb)) = (a, b) else {
                panic!("expected RGB colors");
            };
            ar.abs_diff(br) as u32 + ag.abs_diff(bg) as u32 + ab.abs_diff(bb) as u32
        };
        let cell_fg = |i: usize| -> Color {
            let row = (i / 5) as u16;
            let col = (i % 5) as u16;
            buf[(2 * col + (row % 2), row)].fg
        };
        for i in 0..6 {
            assert_eq!(
                cell_fg(i),
                theme::VRAM,
                "background cell {i} should stay at base VRAM"
            );
        }
        assert_eq!(cell_fg(9), theme::EMBER_PEAK);
        let hot = cell_fg(8);
        assert!(l1(hot, theme::EMBER_PEAK) < l1(hot, theme::VRAM));
    }
}
