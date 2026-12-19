use super::*;
use crate::{
    config::BexeConfig,
    integration::rex::RexReporter,
    launcher::{self, Server},
    logs::Logs,
    platform,
    telemetry::{Monitor, Snapshot},
};
use crossterm::event::{KeyCode, KeyEventKind, KeyModifiers};
use std::{
    ffi::OsString,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Panel {
    #[default]
    Logs,
    Stats,
}

struct View {
    background: contours::Background,
    snapshot: Snapshot,
    elapsed: u64,
    status: Option<String>,
    offset: usize,
    panel: Panel,
    count: usize,
    stopping: bool,
    generation: usize,
    completed_at: Option<Instant>,
    effective_port: Option<String>,
    return_to_picker: bool,
}

impl Default for View {
    fn default() -> Self {
        Self {
            background: contours::Background::default(),
            snapshot: Snapshot::default(),
            elapsed: 0,
            status: None,
            offset: 0,
            panel: Panel::default(),
            count: 0,
            stopping: false,
            generation: 0,
            completed_at: None,
            effective_port: None,
            return_to_picker: true,
        }
    }
}

pub(super) fn run(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    config: &BexeConfig,
    preview: &ConfigPreview,
    forwarded: &[OsString],
    shutdown: &platform::Shutdown,
    rex: &mut RexReporter,
    return_to_picker: bool,
) -> io::Result<i32> {
    let logs = Arc::new(Mutex::new(Logs::default()));
    let (effective_host, effective_port) = launcher::effective_endpoint(preview, forwarded);
    let mut view = View {
        effective_port: Some(effective_port.to_string()),
        return_to_picker,
        ..Default::default()
    };
    rex.start_serving(effective_host.as_deref(), effective_port);
    let mut exit_code = 1;
    let mut server = match Server::start(config, preview, forwarded, &logs) {
        Ok(server) => Some(server),
        Err(e) => {
            logs.lock()
                .unwrap()
                .push(format!("basalt launch: error: {e}"));
            view.status = Some("Failed to start".into());
            rex.report_start_failure(&e);
            None
        }
    };
    let start = Instant::now();
    let mut monitor = None;

    loop {
        if let Some(process) = server.as_mut() {
            view.elapsed = start.elapsed().as_secs();
            if let Some(exit) = process.finished()? {
                let code = platform::exit_code(exit);
                exit_code = code;
                view.status = Some(if view.stopping || exit.success() {
                    "Stopped".into()
                } else {
                    format!("Failed ({exit})")
                });
                view.panel = Panel::Logs;
                server = None;
                monitor = None;
                view.snapshot = Snapshot::default();
                rex.report_exit(code);
            } else if process.timed_out() || (shutdown.requested() && !view.stopping) {
                process.stop()?;
                view.stopping = true;
            }
        }
        if shutdown.requested() && server.is_none() {
            return Ok(exit_code);
        }
        let log_ready = {
            let log = logs.lock().unwrap();
            if server.is_some() && monitor.is_none() && log.ready {
                monitor = Some(Monitor::start(
                    effective_host.as_deref(),
                    effective_port,
                    config.api_key_file.clone(),
                ));
            }
            log.ready
        };
        if let Some(sample) = monitor.as_ref().and_then(Monitor::latest) {
            view.snapshot = sample;
        }
        if log_ready || view.snapshot.health.as_ref().is_some_and(|h| h.loaded) {
            rex.mark_ready();
        }
        terminal.draw(|frame| draw(frame, preview, &mut view, &logs.lock().unwrap()))?;
        if !event::poll(Duration::from_millis(100))? {
            continue;
        }
        let Event::Key(key) = event::read()? else {
            continue;
        };
        if key.kind == KeyEventKind::Release {
            continue;
        }
        match key.code {
            KeyCode::Enter | KeyCode::Esc | KeyCode::Char('q') if server.is_none() => {
                return Ok(exit_code);
            }
            KeyCode::Char('c')
                if key.modifiers.contains(KeyModifiers::CONTROL)
                    && key.kind == KeyEventKind::Press =>
            {
                let Some(process) = server.as_mut() else {
                    return Ok(exit_code);
                };
                process.stop()?;
                view.stopping = true;
            }
            _ => view.navigate(key),
        }
    }
}

impl View {
    fn navigate(&mut self, key: event::KeyEvent) {
        match key.code {
            KeyCode::Tab | KeyCode::BackTab | KeyCode::Char('l' | 'L')
                if key.kind == KeyEventKind::Press && self.status.is_none() =>
            {
                self.panel = match self.panel {
                    Panel::Logs => Panel::Stats,
                    Panel::Stats => Panel::Logs,
                };
            }
            _ if self.panel == Panel::Stats => {}
            KeyCode::Up => self.offset += 1,
            KeyCode::Down => self.offset = self.offset.saturating_sub(1),
            KeyCode::PageUp => self.offset += 10,
            KeyCode::PageDown => self.offset = self.offset.saturating_sub(10),
            KeyCode::End => self.offset = 0,
            _ => {}
        }
    }
}

fn number(n: Option<u64>) -> String {
    n.map_or("—".into(), |n| n.to_string())
}

fn draw(frame: &mut Frame, preview: &ConfigPreview, view: &mut View, logs: &Logs) {
    let screen = frame.area();
    let color = std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty());
    let bold = Style::default().add_modifier(Modifier::BOLD);
    let tint = |c| {
        if color {
            Style::default().fg(c)
        } else {
            Style::default()
        }
    };
    let accent = tint(Color::Rgb(255, 122, 61)).add_modifier(Modifier::BOLD);
    let muted = tint(Color::Rgb(154, 164, 173));
    if color {
        frame.render_widget(
            Block::default().style(
                Style::default()
                    .bg(Color::Rgb(9, 11, 13))
                    .fg(Color::Rgb(233, 236, 238)),
            ),
            screen,
        );
    }
    let framed = screen.width >= 62 && screen.height >= 17;
    let area = if framed {
        let panel = screen.inner(ratatui::layout::Margin {
            horizontal: (screen.width.saturating_sub(88) / 8).min(16),
            vertical: (screen.height.saturating_sub(26) / 6).min(6),
        });
        if color {
            view.background.draw(frame, panel);
        }
        let border = Block::bordered()
            .border_type(ratatui::widgets::BorderType::Rounded)
            .border_style(tint(Color::Rgb(67, 80, 92)))
            .padding(ratatui::widgets::Padding::symmetric(
                2,
                u16::from(panel.height >= 23),
            ));
        let inner = border.inner(panel);
        frame.render_widget(border, panel);
        inner
    } else {
        screen
    };
    if view.generation != logs.generation {
        view.generation = logs.generation;
        view.completed_at = Some(Instant::now());
    }
    let completed = view
        .completed_at
        .is_some_and(|t| t.elapsed() < Duration::from_secs(2))
        && logs.progress.is_none()
        && view.status.is_none();
    let snapshot = &view.snapshot;
    let state = view.status.clone().unwrap_or_else(|| {
        if view.stopping {
            "Stopping".into()
        } else if completed {
            "Loaded".into()
        } else if !logs.ready {
            "Starting".into()
        } else {
            snapshot.state()
        }
    });
    let model = snapshot
        .health
        .as_ref()
        .and_then(|h| h.model.clone())
        .or_else(|| preview.models.first().map(model_name))
        .unwrap_or_else(|| file_name(&preview.path));
    let sec = view.elapsed;
    let port = view
        .effective_port
        .as_deref()
        .or(preview.port.as_deref())
        .unwrap_or("8080");
    let status_style = if matches!(state.as_str(), "Loaded" | "Ready") {
        tint(Color::Rgb(163, 184, 75)).add_modifier(Modifier::BOLD)
    } else {
        accent
    };
    let room = area
        .width
        .saturating_sub((port.len() + state.len() + 7) as u16)
        .max(1);
    let model = if unicode_width::UnicodeWidthStr::width(model.as_str()) > usize::from(room) {
        format!("{}…", wrap(&model, room.saturating_sub(1))[0])
    } else {
        model
    };
    let title = Line::from(vec![
        Span::styled(format!(" {model}"), bold),
        Span::styled(format!("  :{port}   "), muted),
        Span::styled(state, status_style),
    ]);
    let large = area.height >= 21 && area.width >= 66;
    let speed_height = if large && area.height >= 32 {
        11
    } else if large && area.height >= 27 {
        9
    } else if large {
        6
    } else if area.height >= 14 {
        2
    } else {
        1
    };
    let [title_area, speed_area, area] = Layout::vertical([
        Constraint::Length(if large { 2 } else { 1 }),
        Constraint::Length(speed_height),
        Constraint::Min(0),
    ])
    .areas(area);
    frame.render_widget(branded(title, title_area.width, accent, muted), title_area);
    speeds::draw(frame, speed_area, snapshot.metrics.as_ref(), accent, muted);
    let mut header = vec![];
    if let Some(m) = &snapshot.metrics {
        header.push(Line::from(vec![
            Span::styled(" REQUESTS   ", muted),
            Span::raw(format!(
                "Active {}   Queued {}   Total {}",
                number(m.live.slots.as_ref().and_then(|s| s.active)),
                number(m.live.queued),
                number(m.totals.requests)
            )),
        ]));
    } else if view.status.is_none() {
        header.push(Line::styled(
            if snapshot.unauthorized {
                " Metrics authorization failed"
            } else {
                " Metrics unavailable"
            },
            muted,
        ));
    }
    if view.status.is_none() && !view.stopping {
        let percent = if completed {
            Some(100.)
        } else {
            snapshot
                .health
                .as_ref()
                .filter(|h| h.loading)
                .and_then(|h| h.percent)
                .map(|p| p.clamp(0., 99.))
        };
        if let Some(p) = percent {
            let width = usize::from(area.width.saturating_sub(10));
            let filled = (p * width as f64 / 100.) as usize;
            header.push(Line::from(vec![
                Span::raw(" "),
                Span::styled("━".repeat(filled), accent),
                Span::styled("─".repeat(width - filled), tint(Color::Rgb(67, 80, 92))),
                Span::styled(format!("  {p:3.0}%"), bold),
            ]));
        } else if let Some(progress) = &logs.progress {
            header.push(Line::styled(progress.as_str(), accent));
        }
    }
    if area.height >= 10 {
        header.push(Line::from(vec![
            Span::styled(" UPTIME     ", muted),
            Span::raw(format!(
                "{:02}:{:02}:{:02}",
                sec / 3600,
                sec / 60 % 60,
                sec % 60
            )),
        ]));
        header.push(Line::styled(
            format!(" {}", file_name(&preview.path)),
            muted,
        ));
    }
    let split = area.width >= 110
        && area.height >= 12
        && !completed
        && logs.progress.is_none()
        && !snapshot.health.as_ref().is_some_and(|h| h.loading);
    let mut hardware = Vec::new();
    if let Some(gpus) = snapshot
        .metrics
        .as_ref()
        .and_then(|m| m.hardware.as_ref())
        .and_then(|h| h.gpus.as_ref())
    {
        for (i, g) in gpus.iter().enumerate() {
            let gib = |bytes: Option<u64>| {
                bytes.map_or("—".into(), |n| format!("{:.1}", n as f64 / 1073741824.))
            };
            let util = reading(g.util, "%");
            let temp = reading(g.temp, "°C");
            let power = reading(g.power, " W");
            let memory = format!("{} / {} GiB", gib(g.mem_used), gib(g.mem_total));
            if split {
                let limit = g
                    .power_limit
                    .map_or(String::new(), |n| format!(" / {n:.0} W"));
                hardware.push(Line::from(vec![
                    Span::styled(format!(" GPU {i}    "), bold),
                    Span::raw(format!("{temp}    {power}{limit}    ")),
                    Span::styled(g.name.as_deref().unwrap_or(""), muted),
                ]));
                let width = usize::from(area.width / 2).saturating_sub(32).min(32);
                hardware.push(meter(
                    "LOAD",
                    g.util.map(|n| n / 100.),
                    util,
                    width,
                    accent,
                    muted,
                ));
                let ratio = g
                    .mem_used
                    .zip(g.mem_total)
                    .filter(|(_, t)| *t > 0)
                    .map(|(u, t)| u as f64 / t as f64);
                hardware.push(meter("VRAM", ratio, memory, width, accent, muted));
            } else {
                header.push(Line::styled(
                    format!(" GPU {i}  {util}   VRAM {memory}   {temp}   {power}"),
                    muted,
                ));
            }
        }
    }
    let info_height = header.len().max(hardware.len());
    let spacing = u16::from(framed && area.height >= 14);
    let [top, body, footer] = Layout::vertical([
        Constraint::Length((info_height as u16 + spacing).min(area.height.saturating_sub(4))),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .areas(area);
    let [top, side] = Layout::horizontal([
        Constraint::Percentage(if hardware.is_empty() { 100 } else { 50 }),
        Constraint::Min(0),
    ])
    .areas(top);
    frame.render_widget(Paragraph::new(header), top);
    frame.render_widget(Paragraph::new(hardware), side);
    let [body, divider] = Layout::vertical([
        Constraint::Min(0),
        Constraint::Length(u16::from(body.height >= 6)),
    ])
    .areas(body);
    frame.render_widget(
        Block::default()
            .borders(Borders::TOP)
            .border_style(tint(Color::Rgb(56, 67, 78))),
        divider,
    );
    let tab = |panel| {
        if view.panel == panel {
            accent.add_modifier(Modifier::UNDERLINED)
        } else {
            muted
        }
    };
    let mut tabs = vec![Span::styled(" Logs ", tab(Panel::Logs))];
    if view.status.is_none() {
        tabs.push(Span::styled(" Stats ", tab(Panel::Stats)));
    }
    if view.panel == Panel::Logs && view.offset > 0 {
        tabs.push(Span::styled(" paused ", muted));
    }
    let block = Block::default()
        .borders(Borders::TOP)
        .border_style(tint(Color::Rgb(56, 67, 78)))
        .title(Line::from(tabs));
    let content = block.inner(body);
    frame.render_widget(block, body);
    let body = content;
    if view.panel == Panel::Stats {
        stats::draw(frame, body, snapshot.metrics.as_ref(), accent, muted);
    } else {
        let height = body.height as usize;
        if view.offset > 0 {
            let added = logs.count.saturating_sub(view.count);
            view.offset += logs
                .lines
                .iter()
                .rev()
                .take(added)
                .map(|s| wrap(s, body.width).len())
                .sum::<usize>();
        }
        view.count = logs.count;
        let mut rows = Vec::new();
        let mut seen = 0;
        for s in logs.lines.iter().rev() {
            if rows.len() >= height {
                break;
            }
            let parts = wrap(s, body.width);
            if seen + parts.len() <= view.offset {
                seen += parts.len();
                continue;
            }
            let message = s
                .strip_prefix("[server]")
                .map(str::trim_start)
                .or_else(|| {
                    s.strip_prefix("basalt ")
                        .and_then(|s| s.split_once(": ").map(|(_, m)| m))
                })
                .unwrap_or("");
            let style = if message.starts_with("error:") || message.starts_with("error ") {
                tint(Color::LightRed)
            } else if message.starts_with("warning:") || message.starts_with("warn ") {
                tint(Color::Yellow)
            } else if message.starts_with("ready ") || message.starts_with("loaded ") {
                tint(Color::Rgb(163, 184, 75))
            } else if s.starts_with("[server]") {
                muted
            } else {
                Style::default()
            };
            for part in parts.into_iter().rev() {
                if seen >= view.offset && rows.len() < height {
                    let line = if s.starts_with("[server]") && style == muted {
                        log_line(part, muted, accent, tint(Color::Rgb(163, 184, 75)))
                    } else {
                        Line::styled(part, style)
                    };
                    rows.push(ListItem::new(line));
                }
                seen += 1;
            }
        }
        if rows.len() < height && view.offset > 0 {
            view.offset = seen.saturating_sub(height);
            return draw(frame, preview, view, logs);
        }
        rows.reverse();
        frame.render_widget(List::new(rows), body);
    }
    let keys = if view.status.is_some() {
        if view.return_to_picker {
            " Enter  Back to configurations"
        } else {
            " Enter  Exit"
        }
    } else if view.stopping {
        " Ctrl+C  Force stop"
    } else {
        " Ctrl+C  Stop"
    };
    frame.render_widget(
        Line::from(vec![
            Span::styled(
                format!("{keys} "),
                if color {
                    bold.fg(Color::Rgb(9, 11, 13)).bg(Color::Rgb(255, 122, 61))
                } else {
                    bold.add_modifier(Modifier::REVERSED)
                },
            ),
            Span::styled(
                if view.status.is_some() {
                    "   ↑↓ Scroll   End Follow"
                } else if view.panel == Panel::Stats {
                    "   Tab Logs"
                } else if area.width < 76 {
                    "   Tab Stats   ↑↓ Scroll   End Follow"
                } else {
                    "    Tab Stats    ↑↓ Scroll    PgUp/PgDn    End Follow"
                },
                muted,
            ),
        ]),
        footer,
    );
}

fn reading(value: Option<f64>, unit: &str) -> String {
    value.map_or("—".into(), |n| format!("{n:.0}{unit}"))
}

fn meter(
    label: &str,
    ratio: Option<f64>,
    value: String,
    width: usize,
    accent: Style,
    muted: Style,
) -> Line<'static> {
    let fill = ratio.map(|r| (r.clamp(0., 1.) * width as f64).round() as usize);
    Line::from(vec![
        Span::styled(format!(" {label:<8}"), muted),
        Span::styled("━".repeat(fill.unwrap_or(0)), accent),
        Span::styled(
            if let Some(n) = fill {
                "─".repeat(width - n)
            } else {
                " ".repeat(width)
            },
            muted,
        ),
        Span::raw(format!("  {value}")),
    ])
}

fn log_line<'a>(part: &'a str, muted: Style, accent: Style, ok: Style) -> Line<'a> {
    let mut spans = Vec::new();
    for token in part.split_inclusive(' ') {
        let key = token.split_once('=').map(|(key, _)| key);
        let style = match key {
            Some("tg") => accent,
            Some("pp" | "ttft") => Style::default().add_modifier(Modifier::BOLD),
            Some("acc") => ok,
            _ if token.trim_end().ends_with("t/s") || token.trim_end().ends_with("tok/s") => accent,
            _ => muted,
        };
        spans.push(Span::styled(token, style));
    }
    Line::from(spans)
}

fn wrap(text: &str, width: u16) -> Vec<&str> {
    use unicode_width::UnicodeWidthChar;
    let mut parts = Vec::new();
    let mut start = 0;
    let mut used = 0;
    for (i, c) in text.char_indices() {
        let size = c.width().unwrap_or(0);
        if used > 0 && used + size > usize::from(width.max(1)) {
            parts.push(&text[start..i]);
            start = i;
            used = 0;
        }
        used += size;
    }
    parts.push(&text[start..]);
    parts
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn switching_preserves_paused_logs() {
        let mut view = View::default();
        view.navigate(KeyCode::PageUp.into());
        view.navigate(KeyCode::Char('l').into());
        view.navigate(KeyCode::End.into());
        assert_eq!(view.offset, 10);
        view.navigate(KeyCode::BackTab.into());
        assert!(view.panel == Panel::Logs);
        view.navigate(KeyCode::End.into());
        assert_eq!(view.offset, 0);
    }

    #[test]
    fn framed_dashboard_completes_bar_before_next_health_sample() {
        let mut t = Terminal::new(ratatui::backend::TestBackend::new(168, 50)).unwrap();
        let preview = ConfigPreview {
            path: "test.json".into(),
            host: None,
            port: None,
            models: vec![],
        };
        let mut view = View::default();
        view.snapshot.health = Some(crate::telemetry::Health {
            loading: true,
            percent: Some(64.),
            ..Default::default()
        });
        let mut logs = Logs::default();
        logs.push("[server] ready http://localhost".into());
        logs.push("[server] loading model weights [==> ] 30.1/47.2 GiB".into());
        for (line, pct) in [
            ("[server] placed   ram", "64%"),
            ("[server] loaded   47.2GiB", "100%"),
        ] {
            logs.push(line.into());
            t.draw(|f| draw(f, &preview, &mut view, &logs)).unwrap();
            let text = t
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect::<String>();
            assert!(text.contains('╭') && text.contains('╯'));
            assert!(text.contains(pct) && !text.contains("30.1/47.2"));
            if pct == "100%" {
                assert!(!text.contains("64%"));
                assert!(text.contains("━".repeat(100).as_str()));
            }
        }
    }

    #[test]
    fn large_dashboard_displays_both_rates_and_brand() {
        let mut t = Terminal::new(ratatui::backend::TestBackend::new(168, 50)).unwrap();
        let preview = ConfigPreview {
            path: "test.json".into(),
            host: None,
            port: Some("9000".into()),
            models: vec![],
        };
        let mut view = View::default();
        view.snapshot.metrics = Some(
            serde_json::from_str(
                r#"{
            "live":{"state":"generating","tok_s":566.0},
            "requests":[{"prompt_tokens":3500,"reused":8,"prompt_ms":100}],
            "history":{"tok_s":[0,3,null,5,0]},
            "hardware":{"gpus":[{"util":0,"temp":31,"power":12,"power_limit":475,
                "mem_used":1073741824,"mem_total":2147483648},{}]}
        }"#,
            )
            .unwrap(),
        );
        let mut logs = Logs::default();
        logs.push("example log".into());
        for panel in [Panel::Logs, Panel::Stats] {
            assert!(view.panel == panel);
            t.draw(|f| draw(f, &preview, &mut view, &logs)).unwrap();
            let text = t
                .backend()
                .buffer()
                .content()
                .chunks(168)
                .map(|row| row.iter().map(|c| c.symbol()).collect::<String>())
                .collect::<Vec<_>>()
                .join("\n");
            for label in [
                "DECODE",
                "PREFILL",
                "last 2 s",
                "last request",
                "Local models. Your rules.",
                ":9000",
                "⬢ BEXE",
            ] {
                assert!(text.contains(label), "{label}");
            }
            for label in [
                "GPU 0",
                "31°C",
                "12 W / 475 W",
                "1.0 / 2.0 GiB",
                "GPU 1",
                "— / — GiB",
                "0%",
            ] {
                assert!(text.contains(label), "{label}");
            }
            assert!(text.matches("tok/s").count() >= 2);
            assert!(text.contains('█'));
            assert_eq!(text.contains("example log"), panel == Panel::Logs);
            assert!(text.contains(if panel == Panel::Logs {
                "Tab Stats"
            } else {
                "Tab Logs"
            }));
            view.navigate(KeyCode::Tab.into());
        }
    }

    #[test]
    fn highlights_fields_without_changing_log_text() {
        let text = "[server] s1 done   pp=100 tg=20 10.1t/s acc=61% ttft=0.2s";
        let accent = Style::default().fg(Color::Red);
        let ok = Style::default().fg(Color::Green);
        let line = log_line(text, Style::default(), accent, ok);
        assert_eq!(line.to_string(), text);
        for span in line.spans {
            match span.content.trim() {
                "tg=20" | "10.1t/s" => assert_eq!(span.style, accent),
                "acc=61%" => assert_eq!(span.style, ok),
                "pp=100" | "ttft=0.2s" => assert!(span.style.add_modifier.contains(Modifier::BOLD)),
                _ => {}
            }
        }
    }

    #[test]
    fn wraps_at_display_columns() {
        assert_eq!(wrap("abc界de", 4), ["abc", "界de"]);
    }

    #[test]
    fn scroll_clamps_and_returns_to_latest() {
        let mut t = Terminal::new(ratatui::backend::TestBackend::new(40, 12)).unwrap();
        let mut logs = Logs::default();
        for n in 0..30 {
            logs.push(format!("record-{n:02}"));
        }
        let mut view = View {
            offset: 100,
            count: logs.count,
            ..Default::default()
        };
        let preview = ConfigPreview {
            path: "config.json".into(),
            port: None,
            host: None,
            models: vec![],
        };
        for (offset, expected) in [(100, "record-00"), (0, "record-29")] {
            view.offset = offset;
            t.draw(|f| draw(f, &preview, &mut view, &logs)).unwrap();
            let text = t
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect::<String>();
            assert!(text.contains(expected));
        }
    }
}
