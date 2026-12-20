use super::*;
use crate::telemetry::{Metrics, Request};
use ratatui::layout::Rect;

fn read(prompt: Option<u64>, reused: Option<u64>) -> Option<u64> {
    prompt?.checked_sub(reused?)
}

fn rate(tokens: Option<u64>, ms: Option<f64>) -> Option<f64> {
    Some(tokens? as f64 * 1000. / ms.filter(|v| *v > 0.)?)
}

pub(super) fn draw(
    frame: &mut Frame,
    area: Rect,
    metrics: Option<&Metrics>,
    accent: Style,
    muted: Style,
) {
    let Some(m) = metrics else {
        frame.render_widget(
            Line::styled("Stats unavailable", muted),
            horizontal_margin(area),
        );
        return;
    };
    let colored = accent.fg.is_some();
    let value_style = if colored {
        Style::default().fg(theme::heat(1.))
    } else {
        Style::default()
    };
    let record = if colored {
        accent.fg(theme::heat(0.82))
    } else {
        accent
    };
    let area = if area.height >= 18 && area.width >= 48 {
        let rows = (area.height - 13).min(10);
        let [top, _, table] = Layout::vertical([
            Constraint::Fill(1),
            Constraint::Length(1),
            Constraint::Length(rows),
        ])
        .areas(area);
        recent(
            frame,
            horizontal_margin(table),
            &m.requests,
            muted,
            value_style,
        );
        top
    } else {
        area
    };
    let (last, totals) = if area.width >= 98 && area.height >= 6 {
        let [chart, right] = halves(area);
        let [last, totals] = Layout::horizontal([Constraint::Fill(1); 2])
            .spacing(3)
            .areas::<2>(right);
        bars(frame, chart, &m.requests, accent, muted);
        (last, totals)
    } else if area.width >= 48 {
        let area = horizontal_margin(area);
        Layout::horizontal([Constraint::Fill(1); 2])
            .spacing(2)
            .areas::<2>(area)
            .into()
    } else {
        let area = horizontal_margin(area);
        Layout::vertical([Constraint::Length(8), Constraint::Min(0)])
            .areas::<2>(area)
            .into()
    };

    let count = |n: Option<u64>| n.map(super::grouped);
    let speed = |v: Option<f64>| v.map(|v| format!("{v:.1} tok/s"));
    let seconds = |v: Option<f64>| v.map(|v| format!("{:.2} s", v / 1000.));
    let r = m.requests.first();
    let cache = r.and_then(|r| {
        let total = r.prompt_tokens.filter(|n| *n > 0)?;
        Some(format!("{:.0}%", r.reused? as f64 * 100. / total as f64))
    });
    let prefill = m.best.prefill.as_ref().and_then(|b| b.tok_s);
    let best = prefill.or_else(|| m.recent_prefill());
    let mut column = |area: Rect, title: &str, rows: &[(&str, Option<String>)]| {
        let mut lines = vec![Line::styled(title, muted), Line::default()];
        for (label, value) in rows {
            let best = label.starts_with("Best ") && value.is_some();
            let value = value.as_deref().unwrap_or("—");
            let space = (area.width as usize).saturating_sub(label.len() + value.chars().count());
            let mut line = Line::styled(*label, muted);
            if best && space >= 3 {
                line.push_span(" ".repeat(space - 2));
                line.push_span(Span::styled("⬢ ", record));
            } else {
                line.push_span(" ".repeat(space.max(1)));
            }
            line.push_span(Span::styled(value, value_style));
            lines.push(line);
        }
        frame.render_widget(Paragraph::new(lines), area);
    };
    column(
        last,
        "LAST REQUEST",
        &[
            ("Prompt", count(r.and_then(|r| r.prompt_tokens))),
            ("Generated", count(r.and_then(|r| r.output_tokens))),
            ("Cache hit", cache),
            ("Read time", seconds(r.and_then(|r| r.prompt_ms))),
            ("Decode", speed(r.and_then(|r| r.decode_tok_s))),
            (
                "Best decode",
                speed(m.best.decode.as_ref().and_then(|b| b.tok_s)),
            ),
            (
                if prefill.is_some() {
                    "Best prefill"
                } else {
                    "Recent prefill"
                },
                speed(best),
            ),
        ],
    );
    let t = &m.totals;
    column(
        totals,
        "TOTALS",
        &[
            ("Requests", count(t.requests)),
            ("Written", count(t.written)),
            ("Prompt", count(t.prompt)),
            ("Reused", count(t.reused)),
            ("Avg decode", speed(rate(t.written, t.decode_ms))),
            (
                "Avg read",
                speed(rate(read(t.prompt, t.reused), t.prompt_ms)),
            ),
            ("Reading", seconds(t.prompt_ms)),
            ("Generating", seconds(t.decode_ms)),
        ],
    );
}

fn halves(area: Rect) -> [Rect; 2] {
    Layout::horizontal([Constraint::Percentage(50), Constraint::Min(0)])
        .areas::<2>(area)
        .map(horizontal_margin)
}

fn recent(frame: &mut Frame, area: Rect, requests: &[Request], muted: Style, value: Style) {
    use ratatui::widgets::{Row, Table};
    let [title, body] = Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(area);
    frame.render_widget(Line::styled("RECENT REQUESTS   Newest first", muted), title);
    if requests.is_empty() {
        frame.render_widget(Line::styled("No requests yet", muted), body);
        return;
    }
    let columns = if area.width >= 90 {
        6
    } else if area.width >= 68 {
        4
    } else {
        3
    };
    let header = Row::new(
        [
            "Prompt",
            "Generated",
            "Decode",
            "Reused",
            "Read time",
            "Prefill",
        ]
        .into_iter()
        .take(columns),
    )
    .style(muted);
    let count = |v: Option<u64>| v.map_or_else(|| "—".into(), grouped);
    let speed = |v: Option<f64>| v.map_or_else(|| "—".into(), |v| format!("{v:.1} tok/s"));
    let rows = requests
        .iter()
        .take(body.height.saturating_sub(1) as usize)
        .map(|r| {
            Row::new(
                [
                    count(r.prompt_tokens),
                    count(r.output_tokens),
                    speed(r.decode_tok_s),
                    count(r.reused),
                    r.prompt_ms
                        .map_or_else(|| "—".into(), |ms| format!("{:.2} s", ms / 1000.)),
                    speed(rate(read(r.prompt_tokens, r.reused), r.prompt_ms)),
                ]
                .into_iter()
                .take(columns),
            )
            .style(value)
        });
    frame.render_widget(
        Table::new(rows, vec![Constraint::Fill(1); columns])
            .header(header)
            .column_spacing(1),
        body,
    );
}

fn bars(frame: &mut Frame, area: Rect, requests: &[Request], accent: Style, muted: Style) {
    let samples: Vec<_> = requests
        .iter()
        .take(24.min(area.width as usize / 2))
        .rev()
        .map(|r| read(r.prompt_tokens, r.reused).zip(r.output_tokens))
        .collect();
    let mut lines = vec![
        Line::styled(
            format!("TOKENS PER REQUEST   Last {}", samples.len()),
            muted,
        ),
        Line::default(),
        Line::from(vec![
            Span::styled("⢕ Prompt read   ", muted),
            Span::styled("█ Generated", accent),
        ]),
        Line::default(),
    ];
    if samples.is_empty() {
        lines.push(Line::styled("No requests yet", muted));
    } else {
        let max_tokens = samples
            .iter()
            .flatten()
            .map(|(p, g)| p.saturating_add(*g))
            .max()
            .unwrap_or(0);
        let peak = max_tokens.max(1);
        let height = area.height.saturating_sub(5);
        let width = area.width as usize;
        let bar_width = (width / samples.len()).saturating_sub(1).min(7);
        let intervals = samples.len().saturating_sub(1).max(1);
        for y in (1..=height).rev() {
            let generated = if accent.fg.is_some() {
                accent.fg(theme::heat(0.48 + 0.52 * y as f64 / height as f64))
            } else {
                accent
            };
            let mut line = Line::default();
            for (i, sample) in samples.iter().enumerate() {
                let start = i * (width - bar_width) / intervals;
                let gap = start.saturating_sub(line.width());
                let scale = |n: u64| (n as u128 * height as u128).div_ceil(peak as u128);
                let (glyph, style) = match sample {
                    Some((p, g)) if *g == 0 && scale(*p) >= y as u128 => ("⢕", muted),
                    Some((p, _))
                        if (*p as u128 * height as u128 + peak as u128 / 2) / peak as u128
                            >= y as u128 =>
                    {
                        ("⢕", muted)
                    }
                    Some((p, g)) if scale(p.saturating_add(*g)) >= y as u128 => ("█", generated),
                    None if y == 1 => ("─", muted),
                    _ => (" ", muted),
                };
                line.push_span(Span::styled(
                    " ".repeat(gap) + &glyph.repeat(bar_width),
                    style,
                ));
            }
            lines.push(line);
        }
        lines.push(Line::styled(
            format!(
                "Oldest{:^w$}Latest",
                if max_tokens > 0 {
                    format!("Peak {}", super::grouped(max_tokens))
                } else {
                    String::new()
                },
                w = width.saturating_sub(12)
            ),
            muted,
        ));
    }
    frame.render_widget(Paragraph::new(lines), area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;

    #[test]
    fn recent_table_follows_chart_and_groups_counts() {
        let m:Metrics=serde_json::from_str(r#"{"requests":[{"prompt_tokens":14151,"reused":0,"output_tokens":32}],"totals":{"requests":1234567}}"#).unwrap();
        let mut t = Terminal::new(TestBackend::new(144, 22)).unwrap();
        t.draw(|f| draw(f, f.area(), Some(&m), Style::default(), Style::default()))
            .unwrap();
        let text: String = t
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(text.contains("1,234,567"));
        let (chart, table) = text.split_once("RECENT REQUESTS").unwrap();
        assert!(chart.contains("Peak 14,183") && chart.contains("Latest"));
        assert!(table.contains("14,151") && table.contains("Generated"));
    }

    #[test]
    fn read_rate_excludes_cached_tokens_and_requires_timing() {
        assert_eq!(rate(read(Some(1200), Some(200)), Some(500.)), Some(2000.));
        assert_eq!(rate(Some(100), Some(0.)), None);
        assert_eq!(read(Some(100), None), None);
    }

    #[test]
    fn stats_heat_and_records_respect_color_mode() {
        let m: Metrics = serde_json::from_str(r#"{"best":{"decode":{"tok_s":120}},"requests":[{"prompt_tokens":0,"reused":0,"output_tokens":100}]}"#).unwrap();
        let mut t = Terminal::new(TestBackend::new(144, 12)).unwrap();
        for color in [Some(Color::Red), None] {
            let accent = Style {
                fg: color,
                ..Default::default()
            };
            t.draw(|f| draw(f, f.area(), Some(&m), accent, Style::default()))
                .unwrap();
            let buf = t.backend().buffer();
            let record = buf.content().iter().find(|c| c.symbol() == "⬢").unwrap();
            assert_eq!(record.fg, color.map_or(Color::Reset, |_| theme::heat(0.82)));
            assert_eq!(
                buf[(1, 4)].fg,
                color.map_or(Color::Reset, |_| theme::heat(1.))
            );
            if color.is_none() {
                assert!(buf.content().iter().all(|c| c.fg == Color::Reset));
            }
        }
    }

    #[test]
    fn sparse_bars_stay_narrow_and_span_the_chart() {
        let request = r#"{"prompt_tokens":0,"reused":0,"output_tokens":10}"#;
        let requests: Vec<Request> = (0..4)
            .map(|_| serde_json::from_str(request).unwrap())
            .collect();
        let mut terminal = Terminal::new(TestBackend::new(70, 12)).unwrap();
        terminal
            .draw(|f| bars(f, f.area(), &requests, Style::default(), Style::default()))
            .unwrap();
        let row: String = (0..70)
            .map(|x| terminal.backend().buffer()[(x, 10)].symbol())
            .collect();
        assert!(row.starts_with('█') && row.ends_with('█'));
        assert_eq!(row.split_whitespace().collect::<Vec<_>>(), ["███████"; 4]);
    }

    #[test]
    fn renders_recent_requests_oldest_first() {
        let m: Metrics = serde_json::from_str(
            r#"{"requests":[
            {"prompt_tokens":50,"reused":50,"output_tokens":100},
            {"prompt_tokens":100,"reused":0,"output_tokens":0}
        ]}"#,
        )
        .unwrap();
        let mut terminal = Terminal::new(TestBackend::new(120, 12)).unwrap();
        terminal
            .draw(|f| draw(f, f.area(), Some(&m), Style::default(), Style::default()))
            .unwrap();
        let b = terminal.backend().buffer();
        let rows = (0..12)
            .map(|y| (0..120).map(|x| b[(x, y)].symbol()).collect::<String>())
            .collect::<Vec<_>>();
        let chart = |row: &str| row.chars().take(60).collect::<String>();
        let row1 = chart(&rows[1]);
        assert!(
            rows[1].trim().is_empty(),
            "missing gap under all stats titles: {row1:?}"
        );
        let row3 = chart(&rows[3]);
        assert!(row3.trim().is_empty(), "missing gap above bars: {row3:?}");
        let row = rows
            .iter()
            .skip(4)
            .map(|row| chart(row))
            .find(|row| row.contains('⢕') && row.contains('█'))
            .unwrap_or_else(|| panic!("missing bars: {rows:#?}"));
        let oldest = row
            .chars()
            .position(|symbol| symbol == '⢕')
            .unwrap_or_else(|| panic!("missing prompt bar: {row:?}"));
        let newest = row
            .chars()
            .position(|symbol| symbol == '█')
            .unwrap_or_else(|| panic!("missing generated bar: {row:?}"));
        assert_eq!(oldest, 1, "{row:?}");
        assert!(oldest < newest, "{row:?}");
    }
}
