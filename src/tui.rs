//! Ratatui rendering and the interactive picker event loop.
mod contours;
mod crystal;
mod hardware;
mod history;
mod home;
mod log_style;
mod models;
mod session;
mod shortcuts;
mod speeds;
mod stats;
mod theme;

use crate::app::{Picker, PickerAction};
use crate::config::{BexeConfig, ConfigPreview, DiscoveredConfig};
use crate::integration::terminal::{TerminalReport, TerminalReporter};
use crate::validate::ValidationStatus;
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

fn grouped(n: u64) -> String {
    let mut digits = n.to_string();
    for i in (1..digits.len()).rev().skip(2).step_by(3) {
        digits.insert(i, ',');
    }
    digits
}

/// Rendering mode for the Home Crystallization matrix.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CrystalMode {
    #[default]
    Auto,
    Large,
    Compact,
    Glyph,
}

/// Session display settings local to Bexe.
#[derive(Clone, Copy)]
pub struct DisplayOptions {
    pub ascii: bool,
    pub no_animations: bool,
    pub crystal_mode: CrystalMode,
    /// Background update check disabled via `--no-update-check`.
    pub no_update_check: bool,
}

impl Default for DisplayOptions {
    fn default() -> Self {
        Self {
            ascii: false,
            no_animations: false,
            crystal_mode: CrystalMode::Auto,
            no_update_check: false,
        }
    }
}

/// Runs a single supervised Basalt dashboard session and returns its exit code.
pub fn run_session(
    config: &BexeConfig,
    preview: &ConfigPreview,
    forwarded: &[OsString],
    reports: &mut TerminalReporter,
) -> io::Result<i32> {
    run_session_with_display(
        config,
        preview,
        forwarded,
        reports,
        DisplayOptions::default(),
    )
}

pub fn run_session_with_display(
    config: &BexeConfig,
    preview: &ConfigPreview,
    forwarded: &[OsString],
    reports: &mut TerminalReporter,
    display: DisplayOptions,
) -> io::Result<i32> {
    let shutdown = crate::platform::Shutdown::new()?;
    let _session = TerminalSession::new()?;
    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(backend)?;
    terminal.clear()?;
    let mut update = None;
    session::run(
        &mut terminal,
        config,
        preview,
        forwarded,
        &shutdown,
        reports,
        false,
        display,
        &mut update,
    )
}

/// Runs the picker only when both input and output are terminals. The caller
/// can use the plain list for noninteractive invocations.
pub fn run(
    config: &BexeConfig,
    entries: Vec<DiscoveredConfig>,
    reports: &mut TerminalReporter,
) -> io::Result<()> {
    run_with_display(config, entries, reports, DisplayOptions::default())
}

pub fn run_with_display(
    config: &BexeConfig,
    entries: Vec<DiscoveredConfig>,
    reports: &mut TerminalReporter,
    display: DisplayOptions,
) -> io::Result<()> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Ok(());
    }
    let shutdown = crate::platform::Shutdown::new()?;
    let mut session = TerminalSession::new()?;
    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(backend)?;
    terminal.clear()?;
    let mut picker = Picker::new(entries);
    let (validation_tx, validation_rx) = std::sync::mpsc::channel::<(
        u64,
        std::path::PathBuf,
        crate::validate::FileRevision,
        ValidationStatus,
    )>();
    let mut jobs = ValidationJobs::new();
    // The update check spawns only after the first frame; the TTY gate and
    // disable-wins precedence live in one place (update_check::spawn).
    let mut update = None;
    let mut update_latest: Option<String> = None;
    let mut first_frame = true;
    let mut dirty = true;
    let mut session_epoch: u64 = 0;
    reports.write_picker_report_stdout(&TerminalReport::picker_idle());
    loop {
        jobs.prune();
        while let Ok((epoch, path, revision, status)) = validation_rx.try_recv() {
            dirty = true;
            let selected = picker
                .selected_entry()
                .map(|entry| entry.path().to_path_buf())
                == Some(path.clone());
            let applied = picker.complete_validation(path, revision, status.clone());
            if applied && epoch == session_epoch && selected {
                reports.write_picker_report_stdout(&TerminalReport::validation_verdict(&status));
            }
        }
        if dirty {
            terminal.draw(|frame| {
                render(
                    frame,
                    &picker,
                    update_notice_state(update_latest.as_deref(), frame.area().width, display),
                );
                theme::adapt(frame);
            })?;
            dirty = false;
        }
        if first_frame {
            first_frame = false;
            update = crate::update_check::spawn(config.update_check, display.no_update_check);
        }
        // The handle keeps returning the latest known update; only a change
        // needs a redraw.
        if let Some(latest) = update
            .as_mut()
            .and_then(crate::update_check::UpdateCheck::poll)
            && update_latest.as_deref() != Some(latest.as_str())
        {
            update_latest = Some(latest);
            dirty = true;
        }
        if !event::poll(std::time::Duration::from_millis(250))? {
            if shutdown.requested() {
                reports.write_picker_report_stdout(&TerminalReport::picker_idle());
                return Ok(());
            }
            continue;
        }
        dirty = true;
        if let Event::Key(key) = event::read()? {
            match picker.handle_key(key) {
                PickerAction::Continue => publish_picker_selection(&picker, reports),
                PickerAction::Cancel => {
                    reports.write_picker_report_stdout(&TerminalReport::picker_idle());
                    terminal.show_cursor()?;
                    return Ok(());
                }
                PickerAction::Launch(preview) => {
                    session_epoch = session_epoch.wrapping_add(1);
                    session::run(
                        &mut terminal,
                        config,
                        &preview,
                        &[],
                        &shutdown,
                        reports,
                        true,
                        display,
                        &mut update,
                    )?;
                    if shutdown.requested() {
                        return Ok(());
                    }
                    reports.write_picker_report_stdout(&TerminalReport::picker_idle());
                }
                PickerAction::Edit(path) => {
                    edit_and_validate(
                        &mut terminal,
                        &mut session,
                        &mut picker,
                        config,
                        path,
                        &mut jobs,
                        &validation_tx,
                        reports,
                        session_epoch,
                    );
                }
            }
        }
    }
}

fn picker_report(picker: &Picker) -> TerminalReport {
    match picker.selected_validation() {
        Some(status) => TerminalReport::validation_verdict(status),
        None => TerminalReport::picker_idle(),
    }
}

fn publish_picker_selection(picker: &Picker, reports: &mut TerminalReporter) {
    reports.write_picker_report_stdout(&picker_report(picker));
}

/// Suspends the TUI, runs the system editor for `path`, restores the TUI and
/// then re-discovers the configurations and starts a background validation
/// of the edited file. The editor closing without saving still validates;
/// only a spawn or suspension failure skips validation.
/// Tracks background validation threads so exiting the picker (for example
/// with `q` mid-validation) cancels and joins them instead of leaving the
/// validator process behind. Dropping the tracker kills every still-running
/// validator child, on every exit path of `run`.
struct ValidationJobs {
    jobs: Vec<(
        std::sync::Arc<std::sync::atomic::AtomicBool>,
        std::thread::JoinHandle<()>,
    )>,
}

impl ValidationJobs {
    fn new() -> Self {
        Self { jobs: Vec::new() }
    }

    fn spawn(
        &mut self,
        config: &BexeConfig,
        path: std::path::PathBuf,
        revision: crate::validate::FileRevision,
        epoch: u64,
        validation_tx: &std::sync::mpsc::Sender<(
            u64,
            std::path::PathBuf,
            crate::validate::FileRevision,
            ValidationStatus,
        )>,
    ) {
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let cancel_thread = cancel.clone();
        let config = config.clone();
        let tx = validation_tx.clone();
        let handle = std::thread::spawn(move || {
            let status = crate::validate::run_validation_with_cancel(
                &config,
                &path,
                crate::validate::VALIDATION_TIMEOUT,
                &cancel_thread,
            );
            let _ = tx.send((epoch, path, revision, status));
        });
        self.jobs.push((cancel, handle));
    }

    fn prune(&mut self) {
        self.jobs.retain(|(_, handle)| !handle.is_finished());
    }
}

impl Drop for ValidationJobs {
    fn drop(&mut self) {
        for (cancel, _) in &self.jobs {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        for (_, handle) in self.jobs.drain(..) {
            let _ = handle.join();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn edit_and_validate(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    session: &mut TerminalSession,
    picker: &mut Picker,
    config: &BexeConfig,
    path: std::path::PathBuf,
    jobs: &mut ValidationJobs,
    validation_tx: &std::sync::mpsc::Sender<(
        u64,
        std::path::PathBuf,
        crate::validate::FileRevision,
        ValidationStatus,
    )>,
    reports: &mut TerminalReporter,
    epoch: u64,
) {
    let edited = match session.suspend() {
        Ok(()) => crate::editor::edit_file(&path),
        Err(error) => Err(error),
    };
    let resumed = session.resume();
    let _ = terminal.clear();
    // The external editor may have changed the terminal title even when the
    // configuration and its cached verdict are unchanged.
    reports.invalidate_title_cache();
    let status = match edited {
        Ok(status) => status,
        Err(error) => {
            picker.set_message(format!("editor failed: {error}"));
            reports.write_picker_report_stdout(&TerminalReport::picker_idle());
            return;
        }
    };
    if let Err(error) = resumed {
        picker.set_message(format!("could not restore the terminal: {error}"));
        reports.write_picker_report_stdout(&TerminalReport::picker_idle());
        return;
    }
    match crate::config::discover(config) {
        Ok(entries) => picker.replace_entries(entries),
        Err(error) => picker.set_message(format!("could not refresh configurations: {error}")),
    }
    if !status.success() {
        picker.set_message(format!("editor exited with {status}"));
    }
    match crate::validate::FileRevision::of(&path) {
        Some(revision) => {
            // Reuse a definitive verdict for unchanged content; only spawn
            // a background validation when one is actually needed.
            if picker.begin_validation(path.clone(), revision.clone()) {
                jobs.spawn(config, path, revision, epoch, validation_tx);
            }
        }
        None => picker.mark_validation_unavailable(path),
    }
    publish_picker_selection(picker, reports);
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

    /// Leaves the alternate screen and restores normal terminal mode so an
    /// external editor owns the screen.
    fn suspend(&mut self) -> io::Result<()> {
        disable_raw_mode()?;
        execute!(io::stdout(), LeaveAlternateScreen, Show)
    }

    /// Re-enters raw mode and the alternate screen after an external editor.
    fn resume(&mut self) -> io::Result<()> {
        enable_raw_mode()?;
        execute!(io::stdout(), EnterAlternateScreen, Show)
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen, Show);
    }
}

pub(super) fn horizontal_margin(area: ratatui::layout::Rect) -> ratatui::layout::Rect {
    if area.width > 2 {
        ratatui::layout::Rect {
            x: area.x + 1,
            width: area.width - 2,
            ..area
        }
    } else {
        area
    }
}

fn branded<'a>(
    mut line: Line<'a>,
    width: u16,
    accent: Style,
    muted: Style,
    notice: Option<&'a str>,
) -> Line<'a> {
    let version = concat!("  v", env!("CARGO_PKG_VERSION"));
    let quote = "Pick. Launch. Monitor.    ";
    let available = usize::from(width).saturating_sub(line.width());
    if available < 9 {
        return line;
    }
    // Drop order: quote -> notice -> version -> bare BEXE. The update notice
    // replaces the decorative quote slot; the slot is dropped before the
    // version when space runs out.
    let version = if available >= version.len() + 9 {
        version
    } else {
        ""
    };
    let (slot_text, slot_width) = match notice {
        Some(notice) => (notice, cell_width(notice)),
        None => (quote, quote.len()),
    };
    let slot_text = if available >= slot_width + version.len() + 12 {
        Some(slot_text)
    } else {
        None
    };
    let slot_len = match (slot_text, notice) {
        (Some(_), Some(notice)) => cell_width(notice),
        (Some(_), None) => quote.len(),
        (None, _) => 0,
    };
    let gap = available - 6 - version.len() - slot_len;
    let mut spans = vec![Span::raw(" ".repeat(gap))];
    if let Some(text) = slot_text {
        let style = if notice.is_some() {
            muted
        } else {
            muted.add_modifier(Modifier::ITALIC)
        };
        spans.push(Span::styled(text, style));
    }
    spans.push(Span::styled("⬢ ", accent.remove_modifier(Modifier::BOLD)));
    spans.push(Span::styled(
        "BEXE",
        Style::default().add_modifier(Modifier::BOLD),
    ));
    spans.push(Span::styled(version, muted));
    line.spans.extend(spans);
    line
}

fn cell_width(text: &str) -> usize {
    unicode_width::UnicodeWidthStr::width(text)
}

/// Pure update-notice text for the branded header's right slot. Returns
/// `None` unless an update is known and `width` leaves room for the notice
/// plus the bare brand minimum.
#[cfg(feature = "update-check")]
pub(crate) fn update_notice(state: Option<&str>, width: u16, ascii: bool) -> Option<String> {
    let latest = state?;
    let text = if ascii {
        format!("  Update {latest} available  ")
    } else {
        format!("  ⬆ Update {latest} available  ")
    };
    let needed = cell_width(&text) + 9;
    (usize::from(width) >= needed).then_some(text)
}

/// Feature-off builds never show an update notice.
#[cfg(not(feature = "update-check"))]
pub(crate) fn update_notice(_state: Option<&str>, _width: u16, _ascii: bool) -> Option<String> {
    None
}

// Keep the same three-cell gutter when the selection moves.
fn selection_marker(selected: bool, continuation: bool, accent: Style) -> Span<'static> {
    match (selected, continuation) {
        (false, _) => Span::raw("   "),
        (true, false) => Span::styled("▎⬢ ", accent),
        (true, true) => Span::styled("▎  ", accent),
    }
}

fn update_notice_state(
    latest: Option<&str>,
    width: u16,
    display: DisplayOptions,
) -> Option<String> {
    update_notice(latest, width, display.ascii)
}

fn render(frame: &mut Frame, picker: &Picker, notice: Option<String>) {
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
            bold.fg(theme::ACCENT),
            Style::default().fg(theme::FG_2),
            Style::default().bg(theme::RAISED),
            bold.fg(theme::ERR),
        )
    } else {
        (
            bold,
            Style::default().add_modifier(Modifier::DIM),
            bold.add_modifier(Modifier::REVERSED),
            bold,
        )
    };
    let valid_style = if color { bold.fg(theme::OK) } else { bold };
    let warn_style = if color { bold.fg(theme::WARN) } else { bold };
    let mut rule = muted;
    if color {
        let bg = theme::BG;
        frame.render_widget(
            Block::default().style(Style::default().bg(bg).fg(theme::FG)),
            frame.area(),
        );
        contours::draw(frame, area);
        rule = Style::default().fg(theme::RULE);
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
            notice.as_deref(),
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
        let marked = position == picker.selected();
        let mut lines = vec![Line::from(vec![
            selection_marker(marked, false, accent),
            Span::styled(name, style),
        ])];
        if detail_rows {
            lines.push(Line::from(vec![
                selection_marker(marked, true, accent),
                Span::styled(file_name(path), muted),
            ]));
        }
        ListItem::new(lines)
    });
    let mut state =
        ListState::default().with_selected((!visible.is_empty()).then_some(picker.selected()));
    let list = List::new(items).highlight_style(selected);
    frame.render_stateful_widget(list, left, &mut state);

    let mut lines = Vec::new();
    match picker.selected_entry() {
        Some(DiscoveredConfig::Valid(c)) => {
            let server_label = match &c.listen_fd {
                Some(fd) => format!("listen-fd {fd}"),
                None => format!("{}:{}", available(&c.host), available(&c.port)),
            };
            lines.push(Line::from(vec![
                Span::styled("SERVER      ", muted),
                Span::raw(server_label),
            ]));
            for m in &c.models {
                if !compact {
                    lines.push(Line::default());
                }
                if wide && !compact && c.models.len() == 1 {
                    lines.extend([
                        Line::styled("MODEL", muted),
                        Line::styled(model_name(m), bold),
                        Line::styled(model_target(m), muted),
                    ]);
                    if !m.adapters.is_empty() {
                        lines.push(Line::styled(
                            format!("Adapter {}", m.adapters.join(", ")),
                            muted,
                        ));
                    }
                    lines.extend([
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
                lines.push(Line::styled(model_target(m), muted));
                if !m.adapters.is_empty() {
                    lines.push(Line::styled(
                        format!("Adapter {}", m.adapters.join(", ")),
                        muted,
                    ));
                }
            }
            if !compact {
                lines.push(Line::default());
            }
            lines.push(Line::styled("CONFIGURATION", muted));
            lines.push(Line::styled(c.path.display().to_string(), Style::default()));
        }
        Some(DiscoveredConfig::Invalid {
            path,
            error: reason,
            ..
        }) => {
            lines.push(Line::styled("Invalid configuration", error));
            lines.push(Line::raw(reason.as_str()));
            if !compact {
                lines.push(Line::default());
            }
            lines.push(Line::styled("CONFIGURATION", muted));
            lines.push(Line::styled(path.display().to_string(), Style::default()));
        }
        None => lines.push(Line::raw("No matching configurations")),
    }
    if picker.selected_entry().is_some() {
        lines.push(Line::default());
        lines.extend(validation_lines(
            picker,
            valid_style,
            warn_style,
            muted,
            error,
        ));
    }
    let block = Block::default()
        .borders(if wide { Borders::NONE } else { Borders::TOP })
        .border_style(rule)
        .padding(ratatui::widgets::Padding::left(if wide { 3 } else { 1 }));
    // Scroll the preview (PgUp/PgDn) so every validation error stays
    // reachable when the pane is shorter than the preview. Count wrapped
    // visual lines, not just logical ones: a long error detail wraps and
    // would otherwise be clipped without any overflow hint.
    let inner_width = right.width.saturating_sub(if wide { 3 } else { 1 }).max(1);
    let visual_height: usize = lines
        .iter()
        .map(|line| {
            let width = line.width();
            if width == 0 {
                1
            } else {
                width.div_ceil(inner_width as usize)
            }
        })
        .sum();
    // A non-wide pane also spends one row on its top border.
    let usable = right.height.saturating_sub(if wide { 0 } else { 1 });
    let preview_height = if visual_height > usable as usize {
        usable.saturating_sub(1)
    } else {
        usable
    };
    let max_scroll = visual_height.saturating_sub(preview_height as usize);
    let offset = picker.preview_scroll().min(max_scroll);
    let overflow = max_scroll > 0;
    let [preview_area, hint_area] = if overflow {
        Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(right)
    } else {
        [right, ratatui::layout::Rect::new(right.x, right.y, 0, 0)]
    };
    frame.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false })
            .scroll((offset as u16, 0)),
        preview_area,
    );
    if overflow {
        let (key, action) = if offset == 0 {
            ("PgDn", "More below")
        } else if offset >= max_scroll {
            ("PgUp", "More above")
        } else {
            ("PgUp/PgDn", "Scroll preview")
        };
        frame.render_widget(
            Line::from(vec![
                Span::styled(format!("  {key} "), accent),
                Span::styled(action, muted),
            ]),
            hint_area,
        );
    }
    let footer = if let Some(msg) = picker.message() {
        Line::styled(msg, error)
    } else if picker.searching() {
        shortcuts::line(width, color, ("Enter", "Apply"), &[("Esc", "Close search")])
    } else if width < 50 {
        shortcuts::line(
            width,
            color,
            ("Enter", "Launch"),
            &[
                ("↑↓", "Select"),
                ("e", "Edit"),
                ("q", "Quit"),
                ("/", "Search"),
            ],
        )
    } else {
        shortcuts::line(
            width,
            color,
            ("Enter", "Launch"),
            &[
                ("↑↓", "Select"),
                ("e", "Edit"),
                ("/", "Search"),
                ("q", "Quit"),
            ],
        )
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

/// The validation verdict for the selected configuration, shown under its
/// path. No line is drawn when the file has not been validated (no automatic
/// validation on picker open). Error details keep Basalt's `path` column
/// aligned; the preview scrolls so every error can be read.
fn validation_lines(
    picker: &Picker,
    valid: Style,
    warn: Style,
    pending: Style,
    error: Style,
) -> Vec<Line<'static>> {
    let Some(status) = picker.selected_validation() else {
        return Vec::new();
    };
    match status {
        ValidationStatus::Pending => vec![Line::styled("◌ Validating…", pending)],
        ValidationStatus::Valid => vec![Line::styled("✓ Configuration valid", valid)],
        ValidationStatus::Unavailable => {
            vec![Line::styled("⚠ Validation unavailable", warn)]
        }
        ValidationStatus::Invalid(errors) => {
            let mut lines = vec![Line::styled(
                format!(
                    "✗ {} validation error{}",
                    errors.len(),
                    if errors.len() == 1 { "" } else { "s" }
                ),
                error,
            )];
            let width = errors
                .iter()
                .filter_map(|entry| entry.path.as_deref())
                .map(|path| path.chars().count())
                .max()
                .unwrap_or(0);
            for entry in errors {
                lines.push(match &entry.path {
                    Some(path) => Line::styled(
                        format!("  {path:<width$} {}", entry.message),
                        Style::default(),
                    ),
                    None => Line::styled(format!("  {}", entry.message), Style::default()),
                });
            }
            lines
        }
    }
}

fn model_name(model: &crate::config::ModelPreview) -> String {
    model.alias.clone().unwrap_or_else(|| {
        if let Some(base) = &model.base {
            return format!("{base} (adapter)");
        }
        let name = model.model.rsplit(['/', '\\']).next().unwrap_or_default();
        name.strip_suffix(".basalt").unwrap_or(name).to_owned()
    })
}

fn model_target(model: &crate::config::ModelPreview) -> String {
    if let Some(base) = &model.base {
        format!("adapter on {base}")
    } else {
        model.model.clone()
    }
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
            listen_fd: None,
            models: vec![ModelPreview {
                model: "model.basalt".to_owned(),
                base: None,
                adapters: Vec::new(),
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
        terminal.draw(|frame| render(frame, &picker, None)).unwrap();
        let buffer = terminal.backend().buffer();
        let text = buffer
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert_eq!(text.matches('⬢').count(), 2);
        assert!(text.contains("⬢ BEXE"));
        assert!(text.contains(concat!("BEXE  v", env!("CARGO_PKG_VERSION"))));
        assert!(text.contains("Basalt configurations (1)"));
        assert!(text.contains("▎⬢ Test model"));
        assert!(text.contains("▎  basalt_config.test.json"));
        assert!(text.contains("model.basalt"));
    }

    fn buffer_text(picker: &Picker, width: u16, height: u16) -> String {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| render(frame, picker, None)).unwrap();
        terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect()
    }

    #[test]
    fn validation_verdicts_render_under_the_path() {
        use crate::validate::{FileRevision, ValidationError, ValidationStatus};
        let path = PathBuf::from("basalt_config.test.json");
        let revision = FileRevision {
            modified: None,
            len: 1,
            content_hash: 1,
        };
        let mut picker = Picker::new(vec![valid_entry()]);
        // No validation on open.
        assert!(!buffer_text(&picker, 100, 30).contains("Validation"));

        picker.begin_validation(path.clone(), revision.clone());
        assert!(buffer_text(&picker, 100, 30).contains("Validating"));

        picker.complete_validation(
            path.clone(),
            revision.clone(),
            ValidationStatus::Invalid(vec![
                ValidationError {
                    path: Some("server.bogus".to_owned()),
                    message: "not a server option".to_owned(),
                },
                ValidationError {
                    path: Some("engine".to_owned()),
                    message: "--nonesuch is not an engine flag".to_owned(),
                },
            ]),
        );
        let text = buffer_text(&picker, 100, 30);
        assert!(text.contains("2 validation errors"), "{text}");
        // The pane is shorter than the preview: PgDn scrolls to the details.
        picker.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::PageDown,
            crossterm::event::KeyModifiers::NONE,
        ));
        let text = buffer_text(&picker, 100, 30);
        assert!(text.contains("server.bogus"), "{text}");
        assert!(text.contains("--nonesuch is not an engine flag"), "{text}");
        // A narrower pane wraps the first detail: the second error is still
        // reachable by scrolling.
        picker.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Home,
            crossterm::event::KeyModifiers::NONE,
        ));
        let narrow = buffer_text(&picker, 60, 24);
        assert!(narrow.contains("PgDn"), "{narrow}");
        picker.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::PageDown,
            crossterm::event::KeyModifiers::NONE,
        ));
        let narrow = buffer_text(&picker, 60, 24);
        assert!(narrow.contains("--nonesuch"), "{narrow}");

        picker.begin_validation(
            path.clone(),
            FileRevision {
                modified: None,
                len: 2,
                content_hash: 2,
            },
        );
        picker.complete_validation(
            path.clone(),
            FileRevision {
                modified: None,
                len: 2,
                content_hash: 2,
            },
            ValidationStatus::Valid,
        );
        assert!(buffer_text(&picker, 100, 30).contains("Configuration valid"));

        picker.begin_validation(
            path.clone(),
            FileRevision {
                modified: None,
                len: 3,
                content_hash: 3,
            },
        );
        picker.complete_validation(
            path,
            FileRevision {
                modified: None,
                len: 3,
                content_hash: 3,
            },
            ValidationStatus::Unavailable,
        );
        assert!(buffer_text(&picker, 100, 30).contains("Validation unavailable"));
    }

    fn brand_line(width: u16, notice: Option<&str>) -> String {
        let line = Line::raw("");
        let bold = Style::default();
        let muted = Style::default();
        let branded = branded(line, width, bold, muted, notice);
        branded
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect()
    }

    #[test]
    fn branded_width_matrix_drops_quote_notice_version_in_order() {
        // Wide: quote, brand and version all render.
        let wide = brand_line(100, None);
        assert!(wide.contains("Pick. Launch. Monitor."), "{wide}");
        assert!(wide.contains("⬢ BEXE"), "{wide}");
        assert!(
            wide.contains(concat!("  v", env!("CARGO_PKG_VERSION"))),
            "{wide}"
        );

        // Narrow: quote drops first, then version; bare BEXE stays.
        let narrow = brand_line(20, None);
        assert!(!narrow.contains("Pick."), "{narrow}");
        assert!(narrow.contains("⬢ BEXE"), "{narrow}");

        // The update notice replaces the quote slot at wide widths and is
        // dropped before the version when space runs out.
        let notice = "  Update 9.9.9 available  ";
        let with_notice = brand_line(100, Some(notice));
        assert!(
            with_notice.contains("Update 9.9.9 available"),
            "{with_notice}"
        );
        assert!(!with_notice.contains("Pick."), "{with_notice}");
        assert!(with_notice.contains("⬢ BEXE"), "{with_notice}");
        let tight = brand_line(20, Some(notice));
        assert!(!tight.contains("Update"), "{tight}");
        assert!(tight.contains("⬢ BEXE"), "{tight}");

        // Every width keeps the layout within bounds (no panic, no overflow).
        for width in 0..=120u16 {
            let rendered = brand_line(width, Some(notice));
            let cells = unicode_width::UnicodeWidthStr::width(rendered.as_str());
            assert!(cells <= usize::from(width), "width {width}: {rendered}");
        }
    }

    #[test]
    #[cfg(feature = "update-check")]
    fn update_notice_requires_width_and_state() {
        // No known update means no notice at any width.
        assert_eq!(update_notice(None, 100, false), None);
        // A known update needs room for the notice plus the brand minimum.
        let ascii = update_notice(Some("9.9.9"), 40, true).unwrap();
        assert!(ascii.contains("9.9.9"));
        assert!(!ascii.contains('⬆'));
        let decorated = update_notice(Some("9.9.9"), 100, false).unwrap();
        assert!(decorated.contains('⬆'));
        assert_eq!(update_notice(Some("9.9.9"), 30, true), None);
    }

    #[test]
    fn narrow_terminal_shows_edit_in_footer() {
        let picker = Picker::new(vec![valid_entry()]);
        let text = buffer_text(&picker, 40, 12);
        assert!(text.contains("e Edit"), "{text}");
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
    fn adapter_label_and_target_use_base() {
        let DiscoveredConfig::Valid(mut entry) = valid_entry() else {
            unreachable!()
        };
        let model = &mut entry.models[0];
        model.model = "other".into();
        model.base = Some("Qwen4".into());
        model.alias = Some("Qwen4-pi".into());
        assert_eq!(model_name(model), "Qwen4-pi");
        assert_eq!(model_target(model), "adapter on Qwen4");

        model.alias = None;
        assert_eq!(model_name(model), "Qwen4 (adapter)");
        assert_eq!(model_target(model), "adapter on Qwen4");
    }

    #[test]
    fn narrow_terminal_still_renders() {
        let picker = Picker::new(vec![valid_entry()]);
        let backend = TestBackend::new(40, 12);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| render(frame, &picker, None)).unwrap();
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
            "Enter Launch",
        ] {
            assert!(text.contains(label), "{text}");
        }
    }

    fn second_entry() -> DiscoveredConfig {
        let DiscoveredConfig::Valid(mut entry) = valid_entry() else {
            unreachable!()
        };
        entry.path = PathBuf::from("basalt_config.second.json");
        DiscoveredConfig::Valid(entry)
    }

    #[test]
    fn edited_entry_outside_filter_does_not_report_pending() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut picker = Picker::new(vec![valid_entry(), second_entry()]);
        for code in "/8080".chars().map(KeyCode::Char).chain([KeyCode::Enter]) {
            picker.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
        }
        let DiscoveredConfig::Valid(mut entry) = valid_entry() else {
            unreachable!()
        };
        let path = entry.path.clone();
        entry.port = Some("9000".into());
        picker.replace_entries(vec![DiscoveredConfig::Valid(entry), second_entry()]);
        assert!(picker.begin_validation(
            path,
            crate::validate::FileRevision {
                modified: None,
                len: 1,
                content_hash: 1
            }
        ));
        assert_eq!(
            picker.selected_entry().unwrap().path(),
            second_entry().path()
        );
        assert_eq!(picker_report(&picker), TerminalReport::PickerIdle);
    }

    #[test]
    fn picker_reports_only_the_selected_current_verdict() {
        use crate::validate::{FileRevision, ValidationError, ValidationStatus};
        let path_a = PathBuf::from("basalt_config.test.json");
        let path_b = PathBuf::from("basalt_config.second.json");
        let rev = |n| FileRevision {
            modified: None,
            len: n,
            content_hash: n,
        };
        let mut picker = Picker::new(vec![valid_entry(), second_entry()]);
        assert_eq!(picker_report(&picker), TerminalReport::PickerIdle);

        picker.begin_validation(path_a.clone(), rev(1));
        assert_eq!(picker_report(&picker), TerminalReport::ValidationWorking);
        assert!(picker.complete_validation(
            path_a.clone(),
            rev(1),
            ValidationStatus::Invalid(vec![ValidationError {
                path: None,
                message: "bad".to_owned(),
            }]),
        ));
        assert_eq!(picker_report(&picker), TerminalReport::ValidationInvalid);

        // Selecting another configuration never shows the previous one's verdict.
        picker.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Down,
            crossterm::event::KeyModifiers::NONE,
        ));
        assert_eq!(picker.selected_entry().unwrap().path(), path_b);
        assert_eq!(picker_report(&picker), TerminalReport::PickerIdle);

        // A result for an unselected configuration is stored, not published.
        picker.begin_validation(path_b.clone(), rev(2));
        picker.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Up,
            crossterm::event::KeyModifiers::NONE,
        ));
        assert_eq!(picker.selected_entry().unwrap().path(), path_a);
        assert!(picker.complete_validation(path_b.clone(), rev(2), ValidationStatus::Valid));
        assert_eq!(picker_report(&picker), TerminalReport::ValidationInvalid);
        picker.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Down,
            crossterm::event::KeyModifiers::NONE,
        ));
        assert_eq!(picker_report(&picker), TerminalReport::ValidationValid);

        // A stale revision is discarded; the current one still reports pending.
        picker.begin_validation(path_b.clone(), rev(3));
        assert_eq!(picker_report(&picker), TerminalReport::ValidationWorking);
        assert!(!picker.complete_validation(
            path_b.clone(),
            rev(2),
            ValidationStatus::Invalid(vec![])
        ));
        assert_eq!(picker_report(&picker), TerminalReport::ValidationWorking);
        assert!(picker.complete_validation(path_b.clone(), rev(3), ValidationStatus::Unavailable));
        assert_eq!(
            picker_report(&picker),
            TerminalReport::ValidationUnavailable
        );
    }

    #[test]
    fn picker_launch_return_and_cancel_leave_picker_idle() {
        use crate::config::TerminalMode;
        use crate::integration::terminal::TerminalEnv;
        let env = TerminalEnv {
            term_program: Some("rex".to_owned()),
            stdout_is_terminal: true,
        };
        let mut reports = TerminalReporter::new(TerminalMode::Auto, env);
        let mut out = Vec::new();
        let now = std::time::Instant::now();
        reports.write_picker_report(&mut out, &TerminalReport::picker_idle(), now);
        let start = out.len();
        reports.begin_session();
        reports.write_session_report(
            &mut out,
            &TerminalReport::starting("serving on http://localhost:8080".to_owned()),
            now,
        );
        reports.write_final_report(&mut out, &TerminalReport::exit(0), now);
        let final_len = out.len();
        // Returning to the picker replaces the final outcome with picker idle.
        reports.write_picker_report(&mut out, &TerminalReport::picker_idle(), now);
        assert!(out.len() > final_len);
        assert!(out.len() > start);
        // Cancelling while idle leaves an idle record and writes no new sequences.
        let before_cancel = out.len();
        reports.write_picker_report(&mut out, &TerminalReport::picker_idle(), now);
        assert_eq!(out.len(), before_cancel);
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains(&crate::integration::terminal::format_status(
            crate::integration::terminal::ReportStatus::Idle,
            "Choose a configuration"
        )));
    }
}
