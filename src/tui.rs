//! Ratatui rendering and the interactive picker event loop.

use crate::app::{Picker, PickerAction};
use crate::config::{ConfigPreview, DiscoveredConfig};
use crossterm::cursor::Show;
use crossterm::event::{self, Event};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::{Frame, Terminal};
use std::io::{self, IsTerminal};

/// Runs the picker only when both input and output are terminals. The caller
/// can use the plain list for noninteractive invocations.
pub fn run(entries: Vec<DiscoveredConfig>) -> io::Result<Option<ConfigPreview>> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Ok(None);
    }
    let _session = TerminalSession::new()?;
    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(backend)?;
    terminal.clear()?;
    let mut picker = Picker::new(entries);
    loop {
        terminal.draw(|frame| render(frame, &picker))?;
        if let Event::Key(key) = event::read()? {
            match picker.handle_key(key) {
                PickerAction::Continue => {}
                PickerAction::Cancel => {
                    terminal.show_cursor()?;
                    return Ok(None);
                }
                PickerAction::Launch(preview) => {
                    terminal.show_cursor()?;
                    return Ok(Some(preview));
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

fn render(frame: &mut Frame, picker: &Picker) {
    let chunks = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(5),
        Constraint::Length(12),
        Constraint::Length(2),
    ])
    .split(frame.area());

    let header_text = if picker.searching() {
        format!("Search: {}", picker.query())
    } else if picker.query().is_empty() {
        String::from("Select a Basalt configuration")
    } else {
        format!("Filter: {}", picker.query())
    };
    let header =
        Paragraph::new(header_text).block(Block::default().borders(Borders::ALL).title("Bexe"));
    frame.render_widget(header, chunks[0]);

    let visible = picker.visible_indices();
    let items: Vec<ListItem> = visible
        .iter()
        .map(|index| list_item(&picker.entries()[*index]))
        .collect();
    let list_height = chunks[1].height as usize;
    let offset = picker
        .selected()
        .saturating_sub(list_height.saturating_sub(1));
    let mut state = ListState::default()
        .with_selected((!visible.is_empty()).then_some(picker.selected()))
        .with_offset(offset);
    let list = List::new(items)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title("Configurations"),
        )
        .highlight_style(
            Style::default()
                .bg(Color::DarkGray)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("> ");
    frame.render_stateful_widget(list, chunks[1], &mut state);

    let preview_text = match picker.selected_entry() {
        Some(DiscoveredConfig::Valid(preview)) => preview_text(preview),
        Some(DiscoveredConfig::Invalid { error, .. }) => {
            format!("Invalid configuration\n{error}")
        }
        None => String::from("No matching configurations"),
    };
    let preview = Paragraph::new(preview_text)
        .block(Block::default().borders(Borders::ALL).title("Preview"))
        .wrap(Wrap { trim: false });
    frame.render_widget(preview, chunks[2]);

    let footer_text = if let Some(message) = picker.message() {
        message.to_owned()
    } else if picker.searching() {
        String::from("Type to filter | Enter accept | Esc close search")
    } else {
        String::from("/ search | Up/Down navigate | Enter launch | q quit")
    };
    frame.render_widget(Paragraph::new(footer_text), chunks[3]);
}

fn list_item(entry: &DiscoveredConfig) -> ListItem<'_> {
    match entry {
        DiscoveredConfig::Valid(preview) => {
            let name = file_name(&preview.path);
            let models = preview
                .models
                .iter()
                .map(|model| model.alias.clone().unwrap_or_else(|| model.model.clone()))
                .collect::<Vec<_>>()
                .join(", ");
            ListItem::new(format!("{name} | {models}"))
        }
        DiscoveredConfig::Invalid { path, .. } => {
            ListItem::new(format!("[invalid] {}", file_name(path)))
        }
    }
}

fn preview_text(preview: &ConfigPreview) -> String {
    let mut text = format!(
        "Path: {}\nHost: {}  Port: {}",
        preview.path.display(),
        available(&preview.host),
        available(&preview.port)
    );
    for model in &preview.models {
        text.push_str(&format!(
            "\n\nModel: {}\n  path: {}\n  context: {} | kv: {} | gpu: {}",
            model.alias.as_deref().unwrap_or(&model.model),
            model.model,
            available(&model.context),
            available(&model.quantization),
            available(&model.devices)
        ));
    }
    text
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
        assert!(text.contains("Bexe"));
        assert!(text.contains("Test model"));
        assert!(text.contains("model.basalt"));
    }

    #[test]
    fn narrow_terminal_still_renders() {
        let picker = Picker::new(vec![valid_entry()]);
        let backend = TestBackend::new(40, 12);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| render(frame, &picker)).unwrap();
    }
}
