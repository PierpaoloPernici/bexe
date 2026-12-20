use super::*;
use crate::telemetry::Metrics;
use ratatui::layout::Rect;

fn gib(n: Option<u64>) -> String {
    n.map_or_else(
        || "—".into(),
        |v| format!("{:.1} GiB", v as f64 / 1073741824.),
    )
}

fn meter(
    width: u16,
    label: &str,
    used: Option<u64>,
    total: Option<u64>,
    accent: Style,
    muted: Style,
) -> Line<'static> {
    let text = format!("{} / {}", gib(used), gib(total));
    let len = (width as usize).saturating_sub(8 + text.len());
    let mut line = Line::styled(format!("{label:<6}"), muted);
    if let Some((u, t)) = used.zip(total.filter(|&t| t > 0)) {
        let filled = (len as f64 * (u as f64 / t as f64).min(1.)).round() as usize;
        line.push_span(Span::styled("━".repeat(filled), accent));
        line.push_span(Span::styled("─".repeat(len - filled), muted));
    } else {
        line.push_span(" ".repeat(len));
    }
    line.push_span(format!("  {text}"));
    line
}

fn reading(v: Option<f64>, unit: &str) -> String {
    v.map_or_else(|| "—".into(), |n| format!("{n:.0}{unit}"))
}

pub(super) fn draw(
    frame: &mut Frame,
    area: Rect,
    metrics: Option<&Metrics>,
    state: &history::State,
    accent: Style,
    muted: Style,
) {
    let area = horizontal_margin(area);
    if area.is_empty() {
        return;
    }
    let Some(m) = metrics else {
        frame.render_widget(Line::styled("Hardware unavailable", muted), area);
        return;
    };
    let hw = m.hardware.as_ref();
    let info = m.hardware_static.as_ref();
    let gpus = hw.and_then(|h| h.gpus.as_deref()).unwrap_or_default();
    let pos = state.selected(gpus);
    let wide = area.width >= 90;
    let [gpu_area, lower] = Layout::vertical([
        Constraint::Fill(1),
        Constraint::Length(if gpus.is_empty() {
            area.height.saturating_sub(2)
        } else if area.height >= 15 {
            if wide { 8 } else { 9 }
        } else {
            area.height / 3
        }),
    ])
    .areas(area);
    if let Some(g) = gpus.get(pos) {
        let name = g
            .name
            .as_deref()
            .or_else(|| {
                let list = info?.gpus.as_ref()?;
                match g.index {
                    Some(index) => list.iter().find(|s| s.index == Some(index)),
                    None => list.get(pos),
                }?
                .name
                .as_deref()
            })
            .unwrap_or("—");
        let index = g.index.map_or_else(|| "—".into(), |i| i.to_string());
        let mut title = Line::from(vec![
            Span::styled(format!("GPU {index}  "), accent),
            Span::raw(name),
        ]);
        if gpus.len() > 1 {
            title.push_span(Span::styled(
                format!("   ‹ {} / {} ›", pos + 1, gpus.len()),
                muted,
            ));
        }
        let [head, plots, vram, details] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(1),
            Constraint::Length(if gpu_area.height >= 9 {
                if wide { 4 } else { 5 }
            } else {
                0
            }),
        ])
        .areas(gpu_area);
        frame.render_widget(title, head);
        let columns = Layout::horizontal([Constraint::Fill(1); 3])
            .spacing(2)
            .areas::<3>(plots);
        let history = state.series(g, pos);
        for (i, (label, unit, current)) in [
            ("LOAD", "%", g.util),
            ("POWER", " W", g.power),
            ("TEMP", "°C", g.temp),
        ]
        .into_iter()
        .enumerate()
        {
            let col = columns[i];
            if col.is_empty() {
                continue;
            }
            let [header, summary, plot] = Layout::vertical([
                Constraint::Length(1),
                Constraint::Length(u16::from(col.height >= 4)),
                Constraint::Fill(1),
            ])
            .areas(col);
            let mut now = reading(current, unit);
            if i == 1
                && col.width >= 22
                && let Some(limit) = g.power_limit
            {
                now = format!("{} / {limit:.0} W", reading(current, ""));
            }
            frame.render_widget(
                Line::from(vec![
                    Span::styled(format!("{label}  "), muted),
                    Span::raw(now),
                ]),
                header,
            );
            let samples = &history[i];
            let mut values = samples.iter().flatten().copied();
            let Some(first) = values.next() else { continue };
            let (min, max, sum, n) = values
                .fold((first, first, first, 1), |(lo, hi, sum, n), v| {
                    (lo.min(v), hi.max(v), sum + v, n + 1)
                });
            let avg = sum / n as f64;
            frame.render_widget(
                Line::styled(
                    format!("Min {min:.0}  Avg {avg:.0}  Max {max:.0}{unit}"),
                    muted,
                ),
                summary,
            );
            let top = match i {
                0 => 100.,
                1 => g.power_limit.unwrap_or(max).max(max),
                _ => max * 1.1,
            };
            if plot.height > 0 {
                speeds::chart(frame, plot, samples, top, accent);
            }
        }
        frame.render_widget(
            meter(area.width, "VRAM", g.mem_used, g.mem_total, accent, muted),
            vram,
        );
        let clock = |n: Option<u64>| n.map_or_else(|| "—".into(), |v| format!("{v} MHz"));
        let traffic = |n: Option<f64>| n.map_or_else(|| "—".into(), |v| format!("{v:.1} MB/s"));
        let link = match (g.pcie_gen, g.pcie_width) {
            (Some(v), Some(w)) => format!("Gen{v} x{w}"),
            (Some(v), _) => format!("Gen{v}"),
            (_, Some(w)) => format!("x{w}"),
            _ => "—".into(),
        };
        let fields = [
            ("SM clock", clock(g.sm_clock)),
            ("Memory clock", clock(g.mem_clock)),
            ("PCIe link", link),
            ("Traffic in", traffic(g.pcie_rx_mb)),
            ("Traffic out", traffic(g.pcie_tx_mb)),
            (
                "Throttle",
                g.throttle
                    .as_deref()
                    .filter(|v| !v.is_empty())
                    .unwrap_or("—")
                    .into(),
            ),
        ];
        let count = if wide { 6 } else { 3 };
        for (i, (label, v)) in fields.into_iter().enumerate() {
            let x = area.width / count * (i as u16 % count);
            let y = 1 + 2 * (i as u16 / count);
            if y < details.height {
                let cell = Rect::new(
                    area.x + x,
                    details.y + y,
                    area.width / count,
                    2.min(details.height - y),
                );
                frame.render_widget(
                    Paragraph::new(vec![Line::styled(label, muted), Line::raw(v)]),
                    cell,
                );
            }
        }
    } else {
        frame.render_widget(
            Line::styled(
                if hw.is_none() {
                    "Hardware unavailable"
                } else {
                    "GPU data unavailable"
                },
                muted,
            ),
            gpu_area,
        );
    }
    if lower.is_empty() {
        return;
    }
    let [body, versions] = Layout::vertical([
        Constraint::Fill(1),
        Constraint::Length(u16::from(lower.height >= 6)),
    ])
    .areas(lower);
    let [system, weights] = if wide {
        Layout::horizontal([Constraint::Percentage(50), Constraint::Fill(1)])
            .spacing(3)
            .areas(body)
    } else {
        Layout::vertical([Constraint::Length(5), Constraint::Fill(1)]).areas(body)
    };
    let cpu = info.and_then(|s| s.cpu_name.as_deref()).unwrap_or("—");
    let cores = info
        .and_then(|s| s.cores.zip(s.threads))
        .map_or_else(String::new, |(c, t)| format!(" ({c}C/{t}T)"));
    let parts = hw.and_then(|h| h.ram_parts.as_ref());
    let disk = hw
        .and_then(|h| h.disk_read_mb)
        .map_or_else(|| "—".into(), |v| format!("{v:.1} MB/s"));
    let lines = vec![
        Line::styled("SYSTEM", muted),
        Line::raw(format!(
            "CPU  {}  {cpu}{cores}",
            reading(hw.and_then(|h| h.cpu), "%")
        )),
        meter(
            system.width,
            "RAM",
            hw.and_then(|h| h.ram_used),
            hw.and_then(|h| h.ram_total),
            accent,
            muted,
        ),
        Line::from(vec![
            Span::styled("Experts  ", muted),
            Span::raw(gib(parts.and_then(|p| p.experts))),
            Span::styled("    Page cache  ", muted),
            Span::raw(gib(parts.and_then(|p| p.page_cache))),
        ]),
        Line::from(vec![Span::styled("Disk read  ", muted), Span::raw(disk)]),
    ];
    frame.render_widget(Paragraph::new(lines), system);
    let gpu = m.engine.gpu_weight_bytes;
    let host = m.engine.host_weight_bytes;
    let total = gpu
        .zip(host)
        .map(|(a, b)| a as f64 + b as f64)
        .filter(|v| *v > 0.);
    let mut lines = vec![Line::styled("MODEL WEIGHTS", muted)];
    for (label, v) in [("VRAM", gpu), ("RAM", host)] {
        let mut line = Line::styled(format!("{label:<6}"), muted);
        let len = usize::from(weights.width.saturating_sub(22)).min(32);
        if let Some((bytes, sum)) = v.zip(total) {
            let on = (bytes as f64 / sum * len as f64).round() as usize;
            line.push_span(Span::styled("⬢".repeat(on), accent));
            line.push_span(Span::styled("⬡".repeat(len - on), muted));
        }
        line.push_span(format!("  {}", gib(v)));
        lines.push(line);
    }
    frame.render_widget(Paragraph::new(lines), weights);
    let driver = info.and_then(|s| s.driver.as_deref()).unwrap_or("—");
    let cuda = info.and_then(|s| s.cuda.as_deref()).unwrap_or("—");
    let version = m.engine.version.as_deref().unwrap_or("—");
    let commit = m
        .engine
        .commit
        .as_ref()
        .map_or_else(String::new, |v| format!(" ({v})"));
    frame.render_widget(
        Line::styled(
            format!("Driver {driver}    CUDA {cuda}    Basalt {version}{commit}"),
            muted,
        ),
        versions,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    #[test]
    fn partial_hardware_fits_compact_screens_without_color() {
        let m: Metrics =
            serde_json::from_str(r#"{"hardware":{"gpus":[{"index":4,"power":12}]}}"#).unwrap();
        let mut state = history::State::default();
        state.record(Some(&m), std::time::Instant::now());
        for (w, h) in [(1, 1), (24, 6), (52, 12), (80, 22), (144, 22)] {
            let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
            t.draw(|f| {
                draw(
                    f,
                    f.area(),
                    Some(&m),
                    &state,
                    Style::default(),
                    Style::default(),
                )
            })
            .unwrap();
            let cells = t.backend().buffer().content();
            assert!(cells.iter().all(|c| c.fg == Color::Reset));
            if w >= 80 {
                let text: String = cells.iter().map(|c| c.symbol()).collect();
                for label in [
                    "GPU 4",
                    "LOAD  —",
                    "POWER  12 W",
                    "TEMP  —",
                    "MODEL WEIGHTS",
                ] {
                    assert!(text.contains(label), "{label}");
                }
            }
        }
    }

    #[test]
    fn hardware_panel_shows_basalt_reported_values() {
        let m: Metrics = serde_json::from_str(r#"{
            "engine":{"version":"0.10.0","commit":"245cb95191","gpu_weight_bytes":17537523712,"host_weight_bytes":0},
            "hardware":{"gpus":[{"index":0,"util":100,"temp":57,"power":465.5,"power_limit":475,"mem_used":21476212736,"mem_total":34190917632,"pcie_gen":5,"pcie_width":16,"pcie_rx_mb":22.0,"pcie_tx_mb":5.7,"sm_clock":2662,"mem_clock":13801,"throttle":"power cap"}],"cpu":6.7,"ram_used":11089354752,"ram_total":66789175296,"disk_read_mb":0.0,"ram_parts":{"experts":0,"page_cache":18803535872,"other":11089354752}},
            "hardware_static":{"gpus":[{"index":0,"name":"NVIDIA GeForce RTX 5090"}],"cpu_name":"AMD Ryzen 7 9800X3D","cores":8,"threads":16,"driver":"620.85.02","cuda":"13.5"}
        }"#).unwrap();
        let mut state = history::State::default();
        state.record(Some(&m), std::time::Instant::now());
        let mut terminal = Terminal::new(TestBackend::new(144, 22)).unwrap();
        terminal
            .draw(|f| {
                draw(
                    f,
                    f.area(),
                    Some(&m),
                    &state,
                    Style::default(),
                    Style::default(),
                )
            })
            .unwrap();
        let text: String = (0..22)
            .map(|y| {
                (0..144)
                    .map(|x| terminal.backend().buffer()[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        for expected in [
            "Min 100  Avg 100  Max 100%",
            "MODEL WEIGHTS",
            "SYSTEM",
            "LOAD",
            "TEMP",
            "POWER",
            "NVIDIA GeForce RTX 5090",
            "2662 MHz",
            "Gen5 x16",
            "power cap",
            "AMD Ryzen 7 9800X3D",
            "620.85.02",
            "0.10.0 (245cb95191)",
            "16.3 GiB",
        ] {
            assert!(text.contains(expected), "missing {expected} in:\n{text}");
        }
    }

    #[test]
    fn hardware_panel_reports_unavailable_without_hardware() {
        let m: Metrics = serde_json::from_str(r#"{}"#).unwrap();
        let mut terminal = Terminal::new(TestBackend::new(160, 30)).unwrap();
        terminal
            .draw(|f| {
                draw(
                    f,
                    f.area(),
                    Some(&m),
                    &history::State::default(),
                    Style::default(),
                    Style::default(),
                )
            })
            .unwrap();
        let text: String = (0..30)
            .map(|y| {
                (0..160)
                    .map(|x| terminal.backend().buffer()[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("Hardware unavailable"), "{text}");
    }
}
