//! Ratatui rendering and the interactive picker event loop.
mod contours;
mod session;
mod speeds;
mod stats;

use crate::app::{Picker, PickerAction};
use crate::config::{BexeConfig, ConfigPreview, DiscoveredConfig};
use crate::integration::rex::RexReporter;
use crossterm::cursor::Show;
use crossterm::event::{self, Event};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::{Frame, Terminal};
use std::ffi::OsString;
use std::io::{self, IsTerminal};

/// Runs a single supervised Basalt dashboard session and returns its exit code.
pub fn run_session(
    config: &BexeConfig,
    preview: &ConfigPreview,
    forwarded: &[OsString],
    rex: &mut RexReporter,
) -> io::Result<i32> {
    let shutdown = crate::platform::Shutdown::new()?;
    let _session = TerminalSession::new()?;
    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(backend)?;
    terminal.clear()?;
    session::run(
        &mut terminal,
        config,
        preview,
        forwarded,
        &shutdown,
        rex,
        false,
    )
}

/// Runs the picker only when both input and output are terminals. The caller
/// can use the plain list for noninteractive invocations.
pub fn run(
    config: &BexeConfig,
    entries: Vec<DiscoveredConfig>,
    rex: &mut RexReporter,
) -> io::Result<()> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Ok(());
    }
    let shutdown = crate::platform::Shutdown::new()?;
    let _session = TerminalSession::new()?;
    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(backend)?;
    terminal.clear()?;
    let mut picker = Picker::new(entries);
    loop {
        terminal.draw(|frame| render(frame, &picker))?;
        while !event::poll(std::time::Duration::from_millis(250))? {
            if shutdown.requested() {
                return Ok(());
            }
        }
        if let Event::Key(key) = event::read()? {
            match picker.handle_key(key) {
                PickerAction::Continue => {}
                PickerAction::Cancel => {
                    terminal.show_cursor()?;
                    return Ok(());
                }
                PickerAction::Launch(preview) => {
                    session::run(&mut terminal, config, &preview, &[], &shutdown, rex, true)?;
                    if shutdown.requested() {
                        return Ok(());
                    }
                }
            }
        }
    }
}

/// Restores raw mode, the alternate screen and the cursor on every exit path.
struct TerminalSession;

impl TerminalSession {
    fn new() -> io::Result<Self> {
        enable_raw_mode()?;
        let session = Self;
        if let Err(error) = execute!(io::stdout(), EnterAlternateScreen) {
            drop(session);
            return Err(error);
        }
        Ok(session)
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen, Show);
    }
}

fn branded<'a>(mut line: Line<'a>, width: u16, accent: Style, muted: Style) -> Line<'a> {
    let version = concat!("  v", env!("CARGO_PKG_VERSION"));
    let quote = "Local models. Your rules.    ";
    let available = usize::from(width).saturating_sub(line.width());
    if available < 9 {
        return line;
    }
    let version = if available >= version.len() + 9 {
        version
    } else {
        ""
    };
    let quote = if available >= quote.len() + version.len() + 12 {
        quote
    } else {
        ""
    };
    let gap = available - 6 - version.len() - quote.len();
    line.spans.extend([
        Span::raw(" ".repeat(gap)),
        Span::styled(quote, muted.add_modifier(Modifier::ITALIC)),
        Span::styled("⬢ ", accent.remove_modifier(Modifier::BOLD)),
        Span::styled("BEXE", Style::default().add_modifier(Modifier::BOLD)),
        Span::styled(version, muted),
    ]);
    line
}

fn render(frame: &mut Frame, picker: &Picker) {
    let mut area = frame.area();
    let wide = area.width >= 90;
    let width = area.width.min(116);
    let rows = picker.entries().len().min(12) as u16;
    let height = area
        .height
        .min(if wide { (2 * rows + 7).max(20) } else { 31 });
    area.x += (area.width - width) / 2;
    area.y += (area.height - height) / 2;
    area.width = width;
    area.height = height;
    let compact = height < 18;
    let [top, body, bottom] = Layout::vertical([
        Constraint::Length(if compact { 1 } else { 3 }),
        Constraint::Min(0),
        Constraint::Length(if compact { 1 } else { 3 }),
    ])
    .areas(area);
    let [left, right] = if wide {
        Layout::horizontal([Constraint::Percentage(41), Constraint::Percentage(59)]).areas(body)
    } else {
        Layout::vertical([Constraint::Percentage(44), Constraint::Percentage(56)]).areas(body)
    };
    let bold = Style::default().add_modifier(Modifier::BOLD);
    let color = std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty());
    let (accent, muted, selected, error) = if color {
        (
            bold.fg(Color::Rgb(255, 122, 61)),
            Style::default().fg(Color::Rgb(154, 164, 173)),
            Style::default().bg(Color::Rgb(30, 37, 43)),
            bold.fg(Color::LightRed),
        )
    } else {
        (
            bold,
            Style::default().add_modifier(Modifier::DIM),
            bold.add_modifier(Modifier::REVERSED),
            bold,
        )
    };
    let mut rule = muted;
    let mut launch = bold.add_modifier(Modifier::REVERSED);
    if color {
        let bg = Color::Rgb(9, 11, 13);
        frame.render_widget(
            Block::default().style(Style::default().bg(bg).fg(Color::Rgb(233, 236, 238))),
            frame.area(),
        );
        contours::draw(frame, area);
        rule = Style::default().fg(Color::Rgb(42, 51, 60));
        launch = bold.bg(Color::Rgb(255, 122, 61)).fg(bg);
    }
    if !compact {
        for y in [top.bottom() - 2, bottom.y] {
            frame.render_widget(
                Line::styled("─".repeat(width.into()), rule),
                ratatui::layout::Rect::new(area.x, y, width, 1),
            );
        }
    }
    let visible = picker.visible_indices();
    let title = if picker.searching() {
        format!("/ {}▏", picker.query())
    } else if !picker.query().is_empty() {
        format!("Filter  {}", picker.query())
    } else if width < 50 {
        format!("Configs ({})", visible.len())
    } else {
        format!("Basalt configurations ({})", visible.len())
    };
    frame.render_widget(
        branded(
            Line::styled(format!(" {title}"), bold),
            width,
            accent,
            muted,
        ),
        top,
    );
    let detail_rows = !compact && wide && left.height >= 8;
    let items = visible.iter().enumerate().map(|(position, &index)| {
        let (name, path, style) = match &picker.entries()[index] {
            DiscoveredConfig::Valid(c) => {
                let title = match c.models.as_slice() {
                    [m] => model_name(m),
                    [first, rest @ ..] => format!("{} + {} more", model_name(first), rest.len()),
                    [] => file_name(&c.path),
                };
                (
                    title,
                    &c.path,
                    if position == picker.selected() {
                        accent
                    } else {
                        bold
                    },
                )
            }
            DiscoveredConfig::Invalid { path, .. } => {
                (format!("! {}", file_name(path)), path, error)
            }
        };
        let mut lines = vec![Line::styled(name, style)];
        if detail_rows {
            lines.push(Line::styled(file_name(path), muted));
        }
        ListItem::new(lines)
    });
    let mut state =
        ListState::default().with_selected((!visible.is_empty()).then_some(picker.selected()));
    let list = List::new(items)
        .highlight_symbol(" › ")
        .highlight_style(selected);
    frame.render_stateful_widget(list, left, &mut state);

    let mut lines = Vec::new();
    match picker.selected_entry() {
        Some(DiscoveredConfig::Valid(c)) => {
            lines.push(Line::from(vec![
                Span::styled("SERVER      ", muted),
                Span::raw(format!("{}:{}", available(&c.host), available(&c.port))),
            ]));
            for m in &c.models {
                if !compact {
                    lines.push(Line::default());
                }
                if wide && !compact && c.models.len() == 1 {
                    lines.extend([
                        Line::styled("MODEL", muted),
                        Line::styled(model_name(m), bold),
                        Line::styled(m.model.as_str(), muted),
                        Line::default(),
                        Line::styled("CONTEXT           KV CACHE        GPU", muted),
                        Line::from(vec![
                            Span::styled(format!("{:<18}", available(&m.context)), accent),
                            Span::styled(format!("{:<16}", available(&m.quantization)), bold),
                            Span::styled(available(&m.devices), bold),
                        ]),
                    ]);
                    continue;
                }
                lines.push(Line::styled(model_name(m), accent));
                lines.push(Line::from(vec![
                    Span::styled("Context ", muted),
                    Span::raw(available(&m.context)),
                    Span::styled("   KV ", muted),
                    Span::raw(available(&m.quantization)),
                    Span::styled("   GPU ", muted),
                    Span::raw(available(&m.devices)),
                ]));
                lines.push(Line::styled(m.model.as_str(), muted));
            }
            if !compact {
                lines.push(Line::default());
            }
            lines.push(Line::styled("CONFIGURATION", muted));
            lines.push(Line::styled(c.path.display().to_string(), Style::default()));
        }
        Some(DiscoveredConfig::Invalid { error: reason, .. }) => {
            lines.push(Line::styled("Invalid configuration", error));
            lines.push(Line::raw(reason.as_str()));
        }
        None => lines.push(Line::raw("No matching configurations")),
    }
    let block = Block::default()
        .borders(if wide { Borders::NONE } else { Borders::TOP })
        .border_style(rule)
        .padding(ratatui::widgets::Padding::left(if wide { 3 } else { 1 }));
    frame.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false }),
        right,
    );
    let footer = if let Some(msg) = picker.message() {
        Line::styled(msg, error)
    } else if picker.searching() {
        Line::from(" Enter  Apply    Esc  Close search")
    } else if width < 54 {
        Line::from(" ↑↓ Move  / Find  Enter Run  q Quit")
    } else {
        Line::from(vec![
            Span::styled(" Enter  Launch ", launch),
            Span::raw("    "),
            Span::styled("↑↓ ", accent),
            Span::raw("Navigate    "),
            Span::styled("/ ", accent),
            Span::raw("Search    "),
            Span::styled("q ", accent),
            Span::raw("Quit"),
        ])
    };
    frame.render_widget(
        footer,
        ratatui::layout::Rect::new(
            bottom.x,
            bottom.bottom().saturating_sub(1),
            bottom.width,
            bottom.height.min(1),
        ),
    );
}

fn model_name(model: &crate::config::ModelPreview) -> String {
    model.alias.clone().unwrap_or_else(|| {
        let name = model.model.rsplit(['/', '\\']).next().unwrap_or_default();
        name.strip_suffix(".basalt").unwrap_or(name).to_owned()
    })
}

fn file_name(path: &std::path::Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn available(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or("unavailable")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ModelPreview;
    use ratatui::backend::TestBackend;
    use std::path::PathBuf;

    fn valid_entry() -> DiscoveredConfig {
        DiscoveredConfig::Valid(ConfigPreview {
            path: PathBuf::from("basalt_config.test.json"),
            host: Some("127.0.0.1".to_owned()),
            port: Some("8080".to_owned()),
            models: vec![ModelPreview {
                model: "model.basalt".to_owned(),
                alias: Some("Test model".to_owned()),
                context: Some("8192".to_owned()),
                quantization: Some("fp16".to_owned()),
                devices: Some("0".to_owned()),
            }],
        })
    }

    #[test]
    fn renders_picker_and_preview() {
        let picker = Picker::new(vec![valid_entry()]);
        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| render(frame, &picker)).unwrap();
        let buffer = terminal.backend().buffer();
        let text = buffer
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert_eq!(text.matches('⬢').count(), 1);
        assert!(text.contains("⬢ BEXE"));
        assert!(text.contains(concat!("BEXE  v", env!("CARGO_PKG_VERSION"))));
        assert!(text.contains("Basalt configurations (1)"));
        assert!(text.contains("Test model"));
        assert!(text.contains("model.basalt"));
    }

    #[test]
    fn label_without_alias_uses_only_the_pack_name() {
        let DiscoveredConfig::Valid(mut entry) = valid_entry() else {
            unreachable!()
        };
        let model = &mut entry.models[0];
        model.alias = None;
        for path in ["models/Test.v2.basalt", r"models\Test.v2.basalt"] {
            model.model = path.into();
            assert_eq!(model_name(model), "Test.v2");
        }
    }

    #[test]
    fn narrow_terminal_still_renders() {
        let picker = Picker::new(vec![valid_entry()]);
        let backend = TestBackend::new(40, 12);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| render(frame, &picker)).unwrap();
        let text = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect::<String>();
        for label in [
            "⬢ BEXE",
            "Test model",
            "127.0.0.1:8080",
            "8192",
            "Enter Run",
        ] {
            assert!(text.contains(label), "{text}");
        }
    }
}
