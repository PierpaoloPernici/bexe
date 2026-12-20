use super::*;
use crate::telemetry::Metrics;
use ratatui::layout::Rect;
use tui_big_text::{BigText, PixelSize};

pub(super) fn draw(
    frame: &mut Frame,
    area: Rect,
    metrics: Option<&Metrics>,
    accent: Style,
    muted: Style,
) {
    let rates = metrics.map(Metrics::rates).unwrap_or_default();
    let columns = Layout::horizontal([Constraint::Percentage(50); 2]).areas::<2>(area);
    for (i, (column, rate)) in columns.into_iter().zip(rates).enumerate() {
        let name = if i == 0 { "DECODE" } else { "PREFILL" };
        let value = match rate.value {
            Some(v) if i == 0 => format!("{v:.1}"),
            Some(v) => format!("{v:.0}"),
            None => "—".into(),
        };
        let style = if rate.live {
            accent
        } else {
            Style::default().add_modifier(Modifier::BOLD)
        };
        let source = if rate.value.is_none() {
            ""
        } else {
            rate.source
        };
        let row = |y| Rect::new(column.x, column.y + y, column.width, 1);
        if column.height == 0 {
            continue;
        }
        if column.height == 1 {
            frame.render_widget(
                Line::from(vec![
                    Span::styled(format!(" {name} "), muted),
                    Span::styled(value, style),
                    Span::styled(format!(" tok/s  {source}"), muted),
                ]),
                column,
            );
            continue;
        }
        frame.render_widget(
            Line::from(vec![
                Span::styled(format!(" {name}   "), muted),
                Span::styled(source, if rate.live { accent } else { muted }),
            ]),
            row(0),
        );
        let digits = value.len() as u16;
        let (size, width) = if digits * 8 + 9 <= column.width {
            (PixelSize::HalfHeight, 8)
        } else {
            (PixelSize::Quadrant, 4)
        };
        if column.height >= 5 && digits * width + 9 <= column.width && rate.value.is_some() {
            let number = BigText::builder()
                .pixel_size(size)
                .style(style)
                .lines(vec![Line::raw(value)])
                .build();
            frame.render_widget(
                number,
                Rect::new(column.x + 1, column.y + 1, digits * width, 4),
            );
            frame.render_widget(
                Line::styled("tok/s", muted),
                Rect::new(column.x + digits * width + 2, column.y + 4, 5, 1),
            );
        } else {
            frame.render_widget(
                Line::from(vec![
                    Span::styled(format!(" {value} "), style),
                    Span::styled("tok/s", muted),
                ]),
                row(if column.height >= 5 { 3 } else { 1 }),
            );
        }
        if let Some(m) = metrics.filter(|_| column.height >= 7) {
            let history = if i == 0 {
                &m.history.tok_s
            } else {
                &m.history.prefill_tok_s_mean
            };
            let plot = Rect::new(
                column.x + 1,
                column.y + 5,
                column.width.saturating_sub(4),
                column.height - 6,
            );
            let samples = &history[history.len().saturating_sub(60)..];
            if let Some(peak) = samples.iter().flatten().copied().reduce(f64::max) {
                let top = (peak * 1.05).ceil().max(1.);
                let label = if top >= 1000. {
                    format!("{:.1}k", top / 1000.)
                } else {
                    format!("{top:.0}")
                };
                if plot.width as usize > label.len() + 8 {
                    let width = label.len() as u16;
                    frame.render_widget(
                        Line::styled(label, muted),
                        Rect::new(plot.right() - width, plot.y, width, 1),
                    );
                    chart(
                        frame,
                        Rect {
                            width: plot.width - width - 1,
                            ..plot
                        },
                        samples,
                        top,
                        accent,
                    );
                } else {
                    chart(frame, plot, samples, top, accent);
                }
            }
        }
    }
}

pub(super) fn chart(
    frame: &mut Frame,
    area: Rect,
    history: &[Option<f64>],
    maximum: f64,
    accent: Style,
) {
    let color = accent.fg.unwrap_or(Color::Reset);
    use ratatui::widgets::canvas::{Canvas, Line as Segment};
    let samples = &history[history.len().saturating_sub(60)..];
    if samples.is_empty() || area.width < 2 {
        return;
    }

    let graph = Canvas::default()
        .background_color(if color == Color::Reset {
            Color::Reset
        } else {
            theme::BG
        })
        .x_bounds([0., 59.])
        .y_bounds([0., maximum.max(1.)])
        .paint(|ctx| {
            let mut last = None;
            for (i, sample) in samples.iter().enumerate() {
                let Some(y) = *sample else {
                    last = None;
                    continue;
                };
                let x = (60 - samples.len() + i) as f64;
                let (x1, y1) = last.unwrap_or((x, y));
                ctx.draw(&Segment {
                    x1,
                    y1,
                    x2: x,
                    y2: y,
                    color,
                });
                last = Some((x, y));
            }
        });
    frame.render_widget(graph, area);
    // Color the rendered Braille cells so steep segments span the gradient too.
    if color != Color::Reset {
        let buf = frame.buffer_mut();
        for y in area.top()..area.bottom() {
            let level =
                (area.bottom() - y - 1) as f64 / area.height.saturating_sub(1).max(1) as f64;
            let tint = theme::heat(level);
            for x in area.left()..area.right() {
                let cell = &mut buf[(x, y)];
                if cell.symbol() != " " {
                    cell.set_fg(tint);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chart_preserves_missing_samples() {
        let mut t = Terminal::new(ratatui::backend::TestBackend::new(60, 5)).unwrap();
        let mut history = [Some(0.); 60];
        history[15] = Some(100.);
        history[20..40].fill(None);
        t.draw(|f| chart(f, f.area(), &history, 105., Style::default().fg(Color::Red)))
            .unwrap();
        let buf = t.backend().buffer();
        assert!(buf.content()[..60].iter().any(|c| c.symbol() != " "));
        assert!(buf.content()[..60].iter().any(|c| c.fg == theme::heat(1.)));
        assert_eq!(buf[(0, 4)].fg, theme::heat(0.));
        for y in 0..5 {
            assert_eq!(buf[(30, y)].symbol(), " ");
        }
        t.draw(|f| chart(f, f.area(), &history, 105., Style::default()))
            .unwrap();
        assert!(
            t.backend()
                .buffer()
                .content()
                .iter()
                .all(|c| c.fg == Color::Reset)
        );
    }
}
