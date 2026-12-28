use super::theme;
use super::*;
use crate::{
    config::BexeConfig,
    integration::terminal::{self, TerminalReporter},
    launcher::{self, Server},
    logs::Logs,
    models as model_api, platform, status,
    telemetry::{Monitor, Snapshot},
};
use crossterm::event::{KeyCode, KeyEventKind, KeyModifiers};
use ratatui::layout::Rect;
use std::{
    ffi::OsString,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Panel {
    #[default]
    Home,
    Logs,
    Stats,
    Hardware,
    Models,
}

struct View {
    display: DisplayOptions,
    background: contours::Background,
    snapshot: Snapshot,
    home_state: home::State,
    hardware_state: history::State,
    elapsed: u64,
    status: Option<String>,
    offset: usize,
    panel: Panel,
    log_rows: LogRows,
    stopping: bool,
    generation: usize,
    completed_at: Option<Instant>,
    effective_port: Option<String>,
    inherited_socket: Option<String>,
    return_to_picker: bool,
    model_state: models::State,
    model_notice: Option<models::Notice>,
    model_detail_overflow: bool,
    pending_model: Option<model_api::PendingCommand>,
    model_command_accepted: bool,
    model_command_started: Option<Instant>,
    gpu_count: Option<usize>,
}

impl Default for View {
    fn default() -> Self {
        Self {
            display: DisplayOptions::default(),
            background: contours::Background::default(),
            snapshot: Snapshot::default(),
            home_state: home::State::default(),
            hardware_state: history::State::default(),
            elapsed: 0,
            status: None,
            offset: 0,
            panel: Panel::default(),
            log_rows: LogRows::default(),
            stopping: false,
            generation: 0,
            completed_at: None,
            effective_port: None,
            inherited_socket: None,
            return_to_picker: true,
            model_state: models::State::default(),
            model_notice: None,
            model_detail_overflow: false,
            pending_model: None,
            model_command_accepted: false,
            model_command_started: None,
            gpu_count: None,
        }
    }
}

// Keep checking shutdown and worker channels independently of visible frame deadlines.
const WORKER_POLL: Duration = Duration::from_millis(100);

#[derive(Default)]
struct Redraw {
    last_frame: Option<Instant>,
    log_count: usize,
    progress: Option<String>,
}

impl Redraw {
    fn due(&self, view: &View, logs: &Logs, now: Instant) -> bool {
        self.last_frame.is_none()
            || self.progress != logs.status.progress
            || (self.log_count != logs.count
                && (view.panel == Panel::Logs
                    || view.status.is_some()
                    || logs.status.generation != view.generation))
            || self.wait(view, now).is_zero()
    }

    fn wait(&self, view: &View, now: Instant) -> Duration {
        if view.panel == Panel::Home
            && view.status.is_none()
            && !view.display.no_animations
            && let Some(last) = self.last_frame
            && let Some(interval) = view.home_state.frame_interval()
        {
            return interval
                .saturating_sub(now.saturating_duration_since(last))
                .min(WORKER_POLL);
        }
        WORKER_POLL
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn run(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    config: &BexeConfig,
    preview: &ConfigPreview,
    forwarded: &[OsString],
    shutdown: &platform::Shutdown,
    reports: &mut TerminalReporter,
    return_to_picker: bool,
    display: DisplayOptions,
    update: &mut Option<crate::update_check::UpdateCheck>,
) -> io::Result<i32> {
    let logs = Arc::new(Mutex::new(Logs::default()));
    let listener = launcher::effective_listener(preview, forwarded);
    reports.begin_session();
    let (mut view, startup) = match &listener {
        launcher::Listener::Address { host, port } => {
            let startup = terminal::start_serving_report(host.as_deref(), *port);
            reports.write_session_report_stdout(&startup);
            (
                View {
                    display,
                    effective_port: Some(port.to_string()),
                    inherited_socket: None,
                    return_to_picker,
                    ..Default::default()
                },
                startup,
            )
        }
        launcher::Listener::InheritedFd(fd) => {
            let startup = terminal::start_serving_inherited_report(fd);
            reports.write_session_report_stdout(&startup);
            (
                View {
                    display,
                    effective_port: None,
                    inherited_socket: Some(fd.clone()),
                    return_to_picker,
                    ..Default::default()
                },
                startup,
            )
        }
    };
    let mut report_state = terminal::SessionReportState::new(startup);
    let mut exit_code = 1;
    let mut server = match Server::start(config, preview, forwarded, &logs) {
        Ok(server) => Some(server),
        Err(e) => {
            logs.lock()
                .unwrap()
                .push(format!("basalt launch: error: {e}"));
            view.status = Some("Failed to start".into());
            reports.write_final_report_stdout(&terminal::TerminalReport::start_failure());
            None
        }
    };
    let start = Instant::now();
    // Direct launches get their own background check; picker sessions reuse
    // the already-running handle. Spawn is gated after the first frame.
    let mut first_frame = true;
    let mut update_latest: Option<String> = None;
    let mut monitor = None;
    let (key, mut model_control) = match &listener {
        launcher::Listener::Address { host, port } => {
            let key = launcher::effective_api_key(config, forwarded);
            let controller = model_api::Controller::start(host.as_deref(), *port, key.clone());
            (Some(key), Some(controller))
        }
        launcher::Listener::InheritedFd(_) => (None, None),
    };

    let mut redraw = Redraw::default();
    let mut dirty = true;
    loop {
        if let Some(process) = server.as_mut() {
            let elapsed = start.elapsed().as_secs();
            dirty |= view.elapsed != elapsed;
            view.elapsed = elapsed;
            if let Some(exit) = process.finished()? {
                dirty = true;
                let code = platform::exit_code(exit);
                exit_code = code;
                view.status = Some(if view.stopping || exit.success() {
                    "Stopped".into()
                } else {
                    format!("Failed ({exit})")
                });
                view.panel = Panel::Logs;
                view.clear_model_command();
                if let Some(controller) = model_control.as_mut() {
                    controller.stop();
                }
                server = None;
                monitor = None;
                view.snapshot = Snapshot::default();
                reports.write_final_report_stdout(&terminal::TerminalReport::exit(code));
            } else if process.timed_out() || (shutdown.requested() && !view.stopping) {
                dirty = true;
                process.stop()?;
                view.stopping = true;
                if let Some(controller) = model_control.as_mut() {
                    controller.stop();
                }
            }
        }
        if shutdown.requested() && server.is_none() {
            return Ok(exit_code);
        }
        if server.is_some() && monitor.is_none() && logs.lock().unwrap().status.ready {
            dirty = true;
            if let launcher::Listener::Address { host, port } = &listener
                && let Some(key) = key.as_ref()
            {
                monitor = Some(Monitor::start(host.as_deref(), *port, key.clone()));
            }
        }
        if let Some(sample) = monitor.as_ref().and_then(Monitor::latest) {
            dirty = true;
            view.hardware_state
                .record(sample.metrics.as_ref(), Instant::now());
            view.snapshot = sample;
            view.confirm_model_command();
        }
        let before = (view.pending_model.is_some(), view.model_notice.is_some());
        view.expire_model_command();
        view.expire_model_notice();
        dirty |= before != (view.pending_model.is_some(), view.model_notice.is_some());
        if let Some(result) = model_control.as_mut().and_then(model_api::Controller::poll)
            && view
                .pending_model
                .as_ref()
                .is_some_and(|pending| pending.request_id == result.request_id)
        {
            dirty = true;
            let action = view.pending_model.as_ref().map(|pending| pending.action);
            let model_id = view
                .pending_model
                .as_ref()
                .map(|pending| pending.model_id.clone())
                .unwrap_or_default();
            match result.result {
                Ok(()) => {
                    view.model_command_accepted = true;
                    view.model_notice = Some(models::Notice::success(
                        model_id.clone(),
                        format!(
                            "{} {} accepted; waiting for Basalt status",
                            action.map_or("Command", |action| action.verb()),
                            model_id
                        ),
                    ));
                }
                Err(error) => {
                    view.clear_model_command();
                    view.model_notice = Some(models::Notice::error(
                        model_id.clone(),
                        format!("{model_id}: {error}"),
                    ));
                }
            }
        }
        if server.is_some() {
            let (ready, progress) = {
                let logs = logs.lock().unwrap();
                (logs.status.ready, logs.status.progress.clone())
            };
            if let Some(report) = report_state.next(
                &view.snapshot,
                preview,
                progress.as_deref(),
                ready,
                view.pending_model.as_ref(),
            ) {
                reports.write_session_report_stdout(&report);
            }
        }
        let now = Instant::now();
        if dirty || redraw.due(&view, &logs.lock().unwrap(), now) {
            let ascii = view.display.ascii;
            terminal.draw(|frame| {
                {
                    let logs = logs.lock().unwrap();
                    redraw.log_count = logs.count;
                    if redraw.progress != logs.status.progress {
                        redraw.progress.clone_from(&logs.status.progress);
                    }
                    let notice = update_latest.as_deref().and_then(|latest| {
                        super::update_notice(Some(latest), frame.area().width, ascii)
                    });
                    draw(frame, preview, &mut view, &logs, notice);
                }
                theme::adapt(frame);
            })?;
            redraw.last_frame = Some(now);
            dirty = false;
        }
        if first_frame {
            first_frame = false;
            if update.is_none() {
                *update = crate::update_check::spawn(config.update_check, display.no_update_check);
            }
        }
        // The shared handle keeps returning the latest known update; only a
        // change needs a redraw.
        if let Some(latest) = update
            .as_mut()
            .and_then(crate::update_check::UpdateCheck::poll)
            && update_latest.as_deref() != Some(latest.as_str())
        {
            update_latest = Some(latest);
            dirty = true;
        }
        if !event::poll(redraw.wait(&view, Instant::now()))? {
            continue;
        }
        let key = match event::read()? {
            Event::Resize(..) => {
                dirty = true;
                continue;
            }
            Event::Key(key) => key,
            _ => continue,
        };
        if key.kind == KeyEventKind::Release {
            continue;
        }
        dirty = true;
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
                view.clear_model_command();
                if let Some(controller) = model_control.as_mut() {
                    controller.stop();
                }
            }
            _ => {
                if let Some(command) = view.navigate(key)
                    && let Some(controller) = model_control.as_mut()
                {
                    match controller.request(&command.model_id, command.action) {
                        Ok(request_id) => {
                            view.pending_model = Some(model_api::PendingCommand {
                                request_id,
                                model_id: command.model_id,
                                action: command.action,
                            });
                            view.model_command_accepted = false;
                            view.model_command_started = Some(Instant::now());
                            view.model_notice = None;
                        }
                        Err(error) => {
                            view.clear_model_command();
                            view.model_notice = Some(models::Notice::error(
                                command.model_id.clone(),
                                format!("{}: {error}", command.model_id),
                            ));
                        }
                    }
                }
            }
        }
    }
}

impl View {
    fn clear_model_command(&mut self) {
        self.pending_model = None;
        self.model_command_accepted = false;
        self.model_command_started = None;
    }

    fn confirm_model_command(&mut self) {
        if !self.model_command_accepted {
            return;
        }
        let Some(pending) = self.pending_model.clone() else {
            self.model_command_accepted = false;
            return;
        };
        let Some(models) = self.snapshot.models.as_deref() else {
            return;
        };
        let Some(model) = models.iter().find(|model| model.id == pending.model_id) else {
            return;
        };
        let confirmed = match pending.action {
            model_api::Action::Load => {
                model.status.value == "loading"
                    || (model.raw_loaded() && !model.asleep && model.parked_mib.is_none())
            }
            model_api::Action::Unload => model.status.value != "loaded",
            model_api::Action::Sleep => {
                model.raw_loaded() && model.asleep && model.parked_mib.is_none()
            }
            model_api::Action::Wake => {
                model.raw_loaded() && !model.asleep && model.parked_mib.is_none()
            }
        };
        if confirmed {
            let model_id = pending.model_id.clone();
            self.clear_model_command();
            self.model_notice = Some(models::Notice::success(
                model_id.clone(),
                format!("{} {} confirmed by Basalt", pending.action.verb(), model_id),
            ));
        }
    }

    fn expire_model_notice(&mut self) {
        if self
            .model_notice
            .as_ref()
            .is_some_and(models::Notice::expired)
        {
            self.model_notice = None;
        }
    }

    fn clear_success_notice(&mut self) {
        if self
            .model_notice
            .as_ref()
            .is_some_and(|notice| !notice.error)
        {
            self.model_notice = None;
        }
    }

    fn observe_gpu_count(&mut self) {
        if let Some(gpus) = self
            .snapshot
            .metrics
            .as_ref()
            .and_then(|metrics| metrics.hardware.as_ref())
            .and_then(|hardware| hardware.gpus.as_ref())
        {
            self.gpu_count = Some(gpus.len());
        }
    }

    fn expire_model_command(&mut self) {
        if !self.model_command_accepted {
            return;
        }
        let Some(pending) = self.pending_model.as_ref() else {
            return;
        };
        let timeout = if pending.action == model_api::Action::Load {
            model_api::LOAD_TIMEOUT
        } else {
            model_api::COMMAND_TIMEOUT
        };
        if self
            .model_command_started
            .is_some_and(|started| started.elapsed() >= timeout)
        {
            let model_id = pending.model_id.clone();
            self.clear_model_command();
            self.model_notice = Some(models::Notice::error(
                model_id,
                "Command confirmation timed out; check Basalt status",
            ));
        }
    }

    fn navigate(&mut self, key: event::KeyEvent) -> Option<model_api::ModelCommand> {
        let press = key.kind == KeyEventKind::Press;
        let plain = !key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        match key.code {
            KeyCode::Tab | KeyCode::BackTab if press && self.status.is_none() => {
                let reverse = key.code == KeyCode::BackTab;
                self.panel = match (self.panel, reverse) {
                    (Panel::Home, false) => Panel::Logs,
                    (Panel::Logs, false) => Panel::Stats,
                    (Panel::Stats, false) => Panel::Hardware,
                    (Panel::Hardware, false) => Panel::Models,
                    (Panel::Models, false) => Panel::Home,
                    (Panel::Home, true) => Panel::Models,
                    (Panel::Models, true) => Panel::Hardware,
                    (Panel::Hardware, true) => Panel::Stats,
                    (Panel::Stats, true) => Panel::Logs,
                    (Panel::Logs, true) => Panel::Home,
                };
                None
            }
            KeyCode::Char('m' | 'M') if press && plain && self.status.is_none() => {
                self.panel = Panel::Models;
                None
            }
            KeyCode::Char(c @ '1'..='5') if press && plain && self.status.is_none() => {
                self.panel = match c {
                    '1' => Panel::Home,
                    '2' => Panel::Logs,
                    '3' => Panel::Stats,
                    '4' => Panel::Hardware,
                    _ => Panel::Models,
                };
                None
            }
            KeyCode::Char('l' | 'L') if press && plain && self.status.is_none() => {
                self.panel = match self.panel {
                    Panel::Home | Panel::Hardware | Panel::Models | Panel::Stats => Panel::Logs,
                    Panel::Logs => Panel::Stats,
                };
                None
            }
            _ if self.panel == Panel::Models => self.navigate_models(key),
            _ if self.panel == Panel::Hardware => {
                if press
                    && plain
                    && matches!(
                        key.code,
                        KeyCode::Up | KeyCode::Down | KeyCode::Left | KeyCode::Right
                    )
                {
                    self.hardware_state.step(
                        self.snapshot.metrics.as_ref(),
                        matches!(key.code, KeyCode::Right | KeyCode::Down),
                    );
                }
                None
            }
            _ if self.panel == Panel::Home || self.panel == Panel::Stats => None,
            KeyCode::Up if press || key.kind == KeyEventKind::Repeat => {
                self.offset = self.offset.saturating_add(1);
                None
            }
            KeyCode::Down if press || key.kind == KeyEventKind::Repeat => {
                self.offset = self.offset.saturating_sub(1);
                None
            }
            KeyCode::PageUp if press || key.kind == KeyEventKind::Repeat => {
                self.offset = self.offset.saturating_add(10);
                None
            }
            KeyCode::PageDown if press || key.kind == KeyEventKind::Repeat => {
                self.offset = self.offset.saturating_sub(10);
                None
            }
            KeyCode::Home if press => {
                self.offset = usize::MAX;
                None
            }
            KeyCode::End if press => {
                self.offset = 0;
                None
            }
            _ => None,
        }
    }

    fn navigate_models(&mut self, key: event::KeyEvent) -> Option<model_api::ModelCommand> {
        if self.status.is_some() || self.stopping || self.inherited_socket.is_some() {
            return None;
        }
        let press = key.kind == KeyEventKind::Press;
        let plain = !key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        let models = self.snapshot.models.as_deref().unwrap_or(&[]);
        let activity = self
            .snapshot
            .metrics
            .as_ref()
            .map(model_api::ModelActivity::from_metrics);
        let activity = activity.as_ref();
        match key.code {
            KeyCode::Up if press || key.kind == KeyEventKind::Repeat => {
                self.model_state.move_selection(models, -1);
                self.clear_success_notice();
                return None;
            }
            KeyCode::Down if press || key.kind == KeyEventKind::Repeat => {
                self.model_state.move_selection(models, 1);
                self.clear_success_notice();
                return None;
            }
            KeyCode::PageUp if press || key.kind == KeyEventKind::Repeat => {
                self.model_state.page_detail(-1);
                return None;
            }
            KeyCode::PageDown if press || key.kind == KeyEventKind::Repeat => {
                self.model_state.page_detail(1);
                return None;
            }
            KeyCode::Home if press => {
                self.model_state.home_detail();
                return None;
            }
            _ => {}
        }
        let selected = self.model_state.selected(models).cloned();
        let initializing = self
            .snapshot
            .health
            .as_ref()
            .is_some_and(|health| health.loading || health.status == "starting");
        let blocked = model_api::controls_blocked_with_initialization(
            models,
            activity,
            self.pending_model.is_some(),
            initializing,
        );
        let action = match key.code {
            KeyCode::Enter if press => selected
                .as_ref()
                .and_then(|model| model.primary_action(activity, blocked)),
            KeyCode::Char('u' | 'U') if press && plain => selected.as_ref().and_then(|model| {
                model
                    .actions(activity, blocked)
                    .contains(&model_api::Action::Unload)
                    .then_some(model_api::Action::Unload)
            }),
            KeyCode::Char('s' | 'S') if press && plain => selected.as_ref().and_then(|model| {
                model
                    .actions(activity, blocked)
                    .contains(&model_api::Action::Sleep)
                    .then_some(model_api::Action::Sleep)
            }),
            _ => None,
        }?;
        Some(model_api::ModelCommand {
            model_id: selected?.id,
            action,
        })
    }
}

fn number(n: Option<u64>) -> String {
    n.map_or("—".into(), grouped)
}

fn dashboard_model(snapshot: &Snapshot) -> String {
    let models = snapshot.models.as_deref();
    if let Some(models) = models
        && let Some(model) = models.iter().find(|model| model.status.value == "loading")
    {
        return model.id.clone();
    }
    if let Some(model) = snapshot
        .health
        .as_ref()
        .filter(|health| health.loading)
        .and_then(|health| health.model.clone())
    {
        return model;
    }
    if let Some(models) = models {
        let loaded: Vec<_> = models
            .iter()
            .filter(|model| model.raw_loaded() && model.parked_mib.is_none())
            .collect();
        if loaded.is_empty() {
            return "No model loaded".into();
        }
        if let Some(engine) = snapshot
            .metrics
            .as_ref()
            .and_then(|metrics| metrics.engine.model.as_deref())
            .filter(|id| !id.is_empty())
            && loaded.iter().any(|model| model.id == engine)
        {
            return engine.to_owned();
        }
        let loaded_bases: Vec<_> = loaded
            .iter()
            .copied()
            .filter(|model| model.parent_model().is_none())
            .collect();
        let display_loaded = if loaded_bases.is_empty() {
            &loaded
        } else {
            &loaded_bases
        };
        if display_loaded.len() == 1 {
            return display_loaded[0].id.clone();
        }
        return format!("{} models loaded", display_loaded.len());
    }
    if let Some(engine) = snapshot
        .metrics
        .as_ref()
        .and_then(|metrics| metrics.engine.model.as_deref())
        .filter(|id| !id.is_empty())
        && snapshot.health.as_ref().is_none_or(|health| health.loaded)
    {
        return engine.to_owned();
    }
    if let Some(health) = snapshot.health.as_ref() {
        if health.loaded {
            return health
                .model
                .clone()
                .unwrap_or_else(|| "Model unavailable".into());
        }
        return "No model loaded".into();
    }
    "Model unavailable".into()
}

fn home_context<'a>(
    snapshot: &'a Snapshot,
    preview: &'a ConfigPreview,
    logs: &'a Logs,
    pending: Option<&model_api::PendingCommand>,
    display: DisplayOptions,
) -> home::Context<'a> {
    let resolved = status::resolve(
        snapshot,
        preview,
        logs.status.progress.as_deref(),
        logs.status.ready,
        pending,
    );
    home::Context {
        health: resolved.health,
        progress: resolved.progress,
        ready: resolved.ready,
        unauthorized: snapshot.unauthorized,
        ascii: display.ascii,
        animate: !display.no_animations,
        crystal_mode: display.crystal_mode,
        unloading: resolved.unloading,
        failed: resolved.failed,
        asleep: resolved.asleep,
        loading: resolved.loading,
        model_id: resolved.model_id,
        kv_format: resolved.kv_format,
    }
}

fn draw(
    frame: &mut Frame,
    preview: &ConfigPreview,
    view: &mut View,
    logs: &Logs,
    notice: Option<String>,
) {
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
    let accent = tint(theme::ACCENT).add_modifier(Modifier::BOLD);
    let muted = tint(theme::FG_2);
    if color {
        frame.render_widget(
            Block::default().style(Style::default().bg(theme::BG).fg(theme::FG)),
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
            .border_style(tint(theme::BORDER))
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
    if view.generation != logs.status.generation {
        view.generation = logs.status.generation;
        view.completed_at = Some(Instant::now());
    }
    let completed = view
        .completed_at
        .is_some_and(|t| t.elapsed() < Duration::from_secs(2))
        && logs.status.progress.is_none()
        && view.status.is_none();
    view.observe_gpu_count();
    let snapshot = &view.snapshot;
    let ctx = home_context(
        snapshot,
        preview,
        logs,
        view.pending_model.as_ref(),
        view.display,
    );
    let state = view.status.clone().unwrap_or_else(|| {
        if view.stopping {
            "Stopping".into()
        } else if ctx.failed {
            "Failed".into()
        } else if ctx.unloading {
            "Unloading".into()
        } else if ctx.loading {
            ctx.health
                .filter(|h| h.loading)
                .and_then(|h| h.percent)
                .filter(|p| (0.0..=100.0).contains(p))
                .map_or_else(|| "Loading".to_owned(), |p| format!("Loading {p:.0}%"))
        } else if ctx.asleep {
            "Asleep".into()
        } else if completed && snapshot.health.is_none() {
            "Loaded".into()
        } else if !logs.status.ready {
            "Starting".into()
        } else if ctx.health.is_none() && snapshot.health.is_some() {
            "Status unavailable".into()
        } else {
            snapshot.state()
        }
    });
    let model = if ctx.failed || ctx.asleep || ctx.unloading {
        ctx.model_id
            .map(str::to_owned)
            .unwrap_or_else(|| dashboard_model(snapshot))
    } else {
        dashboard_model(snapshot)
    };
    let sec = view.elapsed;
    let endpoint = if let Some(fd) = view.inherited_socket.as_deref() {
        format!("listen-fd {fd}")
    } else {
        let port = view
            .effective_port
            .as_deref()
            .or(preview.port.as_deref())
            .unwrap_or("8080");
        format!(":{port}")
    };
    let (state, status_color) = dashboard_status(state);
    let status_style = tint(status_color).add_modifier(Modifier::BOLD);
    let room = area
        .width
        .saturating_sub(
            (endpoint.len() + unicode_width::UnicodeWidthStr::width(state.as_str()) + 6) as u16,
        )
        .max(1);
    let model = if unicode_width::UnicodeWidthStr::width(model.as_str()) > usize::from(room) {
        format!("{}…", wrap(&model, room.saturating_sub(1))[0])
    } else {
        model
    };
    let title = Line::from(vec![
        Span::styled(format!(" {model}"), bold),
        Span::styled(format!("  {endpoint}   "), muted),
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
    frame.render_widget(
        branded(title, title_area.width, accent, muted, notice.as_deref()),
        title_area,
    );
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
            if view.inherited_socket.is_some() {
                " HTTP unavailable (listen-fd)"
            } else if snapshot.unauthorized {
                " Metrics authorization failed"
            } else {
                " Metrics unavailable"
            },
            muted,
        ));
    } else {
        header.push(Line::default());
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
    // The GPU panel is stable: its height depends only on the terminal and on
    // the number of devices Basalt has reported, not on loading or telemetry gaps.
    let split = area.width >= 110 && area.height >= 12;
    let gpu_slots = view.gpu_count.unwrap_or(0);
    let current_gpus = snapshot
        .metrics
        .as_ref()
        .and_then(|metrics| metrics.hardware.as_ref())
        .and_then(|hardware| hardware.gpus.as_ref())
        .map(Vec::as_slice);
    let mut hardware = Vec::new();
    let gib = |bytes: Option<u64>| {
        bytes.map_or("—".into(), |n| format!("{:.1}", n as f64 / 1073741824.))
    };
    if split {
        let width = usize::from(area.width / 2).saturating_sub(32).min(32);
        if gpu_slots == 0 {
            hardware.push(Line::styled(" GPU unavailable", muted));
        } else {
            for i in 0..gpu_slots {
                match current_gpus.and_then(|gpus| gpus.get(i)) {
                    Some(gpu) => {
                        let util = reading(gpu.util, "%");
                        let temp = reading(gpu.temp, "°C");
                        let power = reading(gpu.power, " W");
                        let memory = format!("{} / {} GiB", gib(gpu.mem_used), gib(gpu.mem_total));
                        let limit = gpu
                            .power_limit
                            .map_or(String::new(), |n| format!(" / {n:.0} W"));
                        hardware.push(Line::from(vec![
                            Span::styled(format!(" GPU {i}    "), bold),
                            Span::raw(format!("{temp}    {power}{limit}    ")),
                            Span::styled(gpu.name.as_deref().unwrap_or(""), muted),
                        ]));
                        hardware.push(meter(
                            "LOAD",
                            gpu.util.map(|n| n / 100.),
                            util,
                            width,
                            accent,
                            muted,
                        ));
                        let ratio = gpu
                            .mem_used
                            .zip(gpu.mem_total)
                            .filter(|(_, t)| *t > 0)
                            .map(|(u, t)| u as f64 / t as f64);
                        hardware.push(meter("VRAM", ratio, memory, width, accent, muted));
                    }
                    None => {
                        hardware.push(Line::styled(format!(" GPU {i}     —"), muted));
                        hardware.push(meter("LOAD", None, "—".into(), width, accent, muted));
                        hardware.push(meter(
                            "VRAM",
                            None,
                            "— / — GiB".into(),
                            width,
                            accent,
                            muted,
                        ));
                    }
                }
            }
        }
    } else if gpu_slots == 0 {
        hardware.push(Line::styled(" GPU unavailable", muted));
    } else {
        for i in 0..gpu_slots {
            let line = match current_gpus.and_then(|gpus| gpus.get(i)) {
                Some(gpu) => {
                    let util = reading(gpu.util, "%");
                    let temp = reading(gpu.temp, "°C");
                    let power = reading(gpu.power, " W");
                    let memory = format!("{} / {} GiB", gib(gpu.mem_used), gib(gpu.mem_total));
                    format!(" GPU {i}  {util}   VRAM {memory}   {temp}   {power}")
                }
                None => format!(" GPU {i}  —   VRAM — / — GiB   —   —"),
            };
            hardware.push(Line::styled(line, muted));
        }
    }
    let info_height = if split {
        header.len().max(hardware.len())
    } else {
        header.len() + hardware.len()
    };
    let spacing = u16::from(framed && area.height >= 14);
    let [top, body, footer] = Layout::vertical([
        Constraint::Length((info_height as u16 + spacing).min(area.height.saturating_sub(4))),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .areas(area);
    if split {
        let [left, right] =
            Layout::horizontal([Constraint::Percentage(50), Constraint::Min(0)]).areas(top);
        frame.render_widget(Paragraph::new(header), left);
        frame.render_widget(Paragraph::new(hardware), right);
    } else {
        let head_height = (header.len() as u16).min(top.height);
        let [head, gpu_area] =
            Layout::vertical([Constraint::Length(head_height), Constraint::Min(0)]).areas(top);
        frame.render_widget(Paragraph::new(header), head);
        frame.render_widget(Paragraph::new(hardware), gpu_area);
    }
    let [body, divider] = Layout::vertical([
        Constraint::Min(0),
        Constraint::Length(u16::from(body.height >= 6)),
    ])
    .areas(body);
    frame.render_widget(
        Block::default()
            .borders(Borders::TOP)
            .border_style(tint(theme::DIVIDER)),
        divider,
    );
    let tab = |panel| {
        if view.panel == panel {
            accent.add_modifier(Modifier::UNDERLINED)
        } else {
            muted
        }
    };
    let tabs = if view.status.is_none() {
        let count = snapshot.models.as_ref().map_or(0, Vec::len);
        vec![
            Span::styled(" Home ", tab(Panel::Home)),
            Span::styled(" Logs ", tab(Panel::Logs)),
            Span::styled(" Stats ", tab(Panel::Stats)),
            Span::styled(" Hardware ", tab(Panel::Hardware)),
            Span::styled(
                if count > 0 {
                    format!(" Models ({count}) ")
                } else {
                    " Models ".into()
                },
                tab(Panel::Models),
            ),
        ]
    } else {
        vec![Span::styled(" Logs ", tab(Panel::Logs))]
    };
    let tabs = Line::from(tabs);
    let label_room = usize::from(body.width).saturating_sub(tabs.width());
    let tab_area = body;
    let block = Block::default()
        .borders(Borders::TOP)
        .border_style(tint(theme::DIVIDER))
        .title(tabs);
    let content = block.inner(body);
    frame.render_widget(block, body);
    // Leave one blank row under the tab bar in every tab, then keep symmetric
    // horizontal margins inside the content area.
    let body = if content.height > 2 {
        Rect {
            x: content.x,
            y: content.y + 1,
            width: content.width,
            height: content.height - 1,
        }
    } else {
        content
    };
    let selected_style = if color {
        Style::default().bg(theme::RAISED)
    } else {
        bold.add_modifier(Modifier::REVERSED)
    };
    if view.panel == Panel::Home && view.status.is_none() {
        home::draw(
            frame,
            body,
            snapshot.metrics.as_ref(),
            ctx,
            &mut view.home_state,
            muted,
            color,
            Instant::now(),
        );
    } else if view.panel == Panel::Models && view.status.is_none() {
        let activity = snapshot
            .metrics
            .as_ref()
            .map(model_api::ModelActivity::from_metrics);
        view.model_detail_overflow = models::draw(
            frame,
            body,
            snapshot.models.as_deref(),
            activity.as_ref(),
            &mut view.model_state,
            view.pending_model.as_ref(),
            view.model_notice.as_ref(),
            snapshot.unauthorized,
            view.inherited_socket.is_some(),
            snapshot.health.as_ref(),
            ctx.progress,
            accent,
            muted,
            selected_style,
            color,
        );
    } else if view.panel == Panel::Hardware {
        hardware::draw(
            frame,
            body,
            snapshot.metrics.as_ref(),
            &view.hardware_state,
            accent,
            muted,
        );
    } else if view.panel == Panel::Stats {
        stats::draw(frame, body, snapshot.metrics.as_ref(), accent, muted);
    } else {
        let log_area = horizontal_margin(body);
        let height = log_area.height as usize;
        let max_offset = view.log_rows.update(logs, log_area, &mut view.offset);
        let position = max_offset - view.offset;
        let (label, style) = if view.offset == 0 {
            if view.status.is_some() {
                ("↓ END".to_owned(), muted)
            } else {
                ("● LIVE".to_owned(), tint(theme::ONLINE))
            }
        } else if position == 0 {
            ("↑ TOP".to_owned(), accent)
        } else {
            let percent = (position * 100 / max_offset).clamp(1, 99);
            (format!("{percent}%"), accent)
        };
        if tab_area.height > 0 && label_room >= label.chars().count() + 2 {
            frame.render_widget(
                Line::styled(format!(" {label} "), style).right_aligned(),
                Rect {
                    height: 1,
                    ..tab_area
                },
            );
        }
        if max_offset > 0 && height > 0 && log_area.right() < body.right() {
            let thumb = ((height * height + view.log_rows.total / 2) / view.log_rows.total)
                .clamp(1, height.saturating_sub(1).max(1));
            let travel = height - thumb;
            let start = (position * travel + max_offset / 2) / max_offset;
            let thumb_style = if view.offset > 0 {
                accent
            } else {
                tint(theme::BORDER)
            };
            for i in 0..height {
                let (glyph, style) = if (start..start + thumb).contains(&i) {
                    ("┃", thumb_style)
                } else {
                    ("⠂", tint(theme::DIVIDER))
                };
                frame.buffer_mut()[(log_area.right(), log_area.y + i as u16)]
                    .set_symbol(glyph)
                    .set_style(style);
            }
        }
        let mut rows = Vec::new();
        let mut seen = 0;
        for (s, &n) in logs.lines.iter().zip(&view.log_rows.heights).rev() {
            if rows.len() >= height {
                break;
            }
            if seen + n <= view.offset {
                seen += n;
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
                tint(theme::ERR)
            } else if message.starts_with("warning:") || message.starts_with("warn ") {
                tint(theme::WARN)
            } else if message.starts_with("ready ") || message.starts_with("loaded ") {
                tint(theme::OK)
            } else if s.starts_with("[server]") {
                muted
            } else {
                Style::default()
            };
            for part in wrap(s, log_area.width).into_iter().rev() {
                if seen >= view.offset && rows.len() < height {
                    let line = if s.starts_with("[server]") && style == muted {
                        log_line(part, muted, accent, tint(theme::OK))
                    } else {
                        Line::styled(part, style)
                    };
                    rows.push(ListItem::new(line));
                }
                seen += 1;
            }
        }
        rows.reverse();
        frame.render_widget(List::new(rows), log_area);
    }
    let primary = if view.status.is_some() {
        (
            "Enter",
            if view.return_to_picker {
                "Back to configurations"
            } else {
                "Exit"
            },
        )
    } else if view.stopping {
        ("Ctrl+C", "Force stop")
    } else {
        ("Ctrl+C", "Stop")
    };
    let hints = if view.status.is_some() {
        vec![("↑↓", "Scroll"), ("Home", "Top"), ("End", "Bottom")]
    } else if view.stopping {
        vec![]
    } else {
        match view.panel {
            Panel::Models => {
                let activity = snapshot
                    .metrics
                    .as_ref()
                    .map(model_api::ModelActivity::from_metrics);
                let model_rows = snapshot.models.as_deref().unwrap_or(&[]);
                let mut hint = models::footer(
                    model_rows,
                    activity.as_ref(),
                    &view.model_state,
                    view.pending_model.as_ref(),
                    snapshot
                        .health
                        .as_ref()
                        .is_some_and(|health| health.loading || health.status == "starting"),
                );
                if view.model_detail_overflow {
                    hint.push(("PgUp/PgDn", "Details"));
                }
                hint
            }
            Panel::Home => vec![("Tab", "Logs"), ("Shift+Tab", "Models")],
            Panel::Stats => vec![("Tab", "Hardware"), ("Shift+Tab", "Logs")],
            Panel::Hardware => {
                let mut hints = vec![("Tab", "Models"), ("Shift+Tab", "Stats")];
                if current_gpus.is_some_and(|gpus| gpus.len() > 1) {
                    hints.insert(0, ("←→", "GPU"));
                }
                hints
            }
            Panel::Logs => vec![
                ("Tab", "Stats"),
                ("Shift+Tab", "Home"),
                ("↑↓", "Scroll"),
                ("End", "Follow"),
                ("Home", "Top"),
                ("PgUp/PgDn", "Page"),
            ],
        }
    };
    frame.render_widget(
        super::shortcuts::line(footer.width, color, primary, &hints),
        footer,
    );
}

fn reading(value: Option<f64>, unit: &str) -> String {
    value.map_or("—".into(), |n| format!("{n:.0}{unit}"))
}

fn dashboard_status(mut state: String) -> (String, Color) {
    if let Some(first) = state.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    let (icon, color) = match state.split_whitespace().next().unwrap_or("") {
        "Loaded" | "Ready" => ("●", theme::ONLINE),
        "Asleep" => ("◌", theme::GLASS),
        "Loading" | "Starting" | "Connecting" | "Unloading" => ("⬡", theme::WARN),
        "Generating" | "Reading" => ("●", theme::ACCENT),
        "Stopping" | "Warning" => ("◐", theme::WARN),
        "Failed" | "Error" => ("×", theme::ERR),
        _ => ("○", theme::FG_3),
    };
    (format!("{icon} {state}"), color)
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
    let mut line = Line::from(Span::styled(format!(" {label:<8}"), muted));
    if let Some(n) = fill {
        // Use the ember band only, scaled to the full meter, so low usage stays dim.
        for cell in 0..n {
            let style = if accent.fg.is_some() {
                let fraction = (cell + 1) as f64 / width as f64;
                accent.fg(theme::heat(0.38 + 0.34 * fraction))
            } else {
                accent
            };
            line.push_span(Span::styled("━", style));
        }
        line.push_span(Span::styled("─".repeat(width - n), muted));
    } else {
        line.push_span(" ".repeat(width));
    }
    line.push_span(format!("  {value}"));
    line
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

/// One wrapped height per retained record. Only a width change needs a full reflow.
#[derive(Default)]
struct LogRows {
    width: u16,
    count: usize,
    heights: std::collections::VecDeque<usize>,
    total: usize,
}

impl LogRows {
    fn update(&mut self, logs: &Logs, area: Rect, offset: &mut usize) -> usize {
        let added = logs.count.saturating_sub(self.count).min(logs.lines.len());
        self.count = logs.count;
        let retained = logs.lines.len() - added;
        if self.width != area.width {
            self.width = area.width;
            self.heights.clear();
            self.total = 0;
        }
        while self.heights.len() > retained {
            self.total -= self.heights.pop_front().unwrap();
        }
        for (index, line) in logs.lines.iter().enumerate().skip(self.heights.len()) {
            let n = wrap(line, area.width).len();
            self.heights.push_back(n);
            self.total += n;
            if *offset > 0 && index >= retained {
                *offset = offset.saturating_add(n);
            }
        }
        let max = self.total.saturating_sub(usize::from(area.height));
        *offset = (*offset).min(max);
        max
    }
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
    fn redraw_waits_for_visible_changes_when_idle() {
        let now = Instant::now();
        let mut view = View::default();
        let mut logs = Logs::default();
        let mut redraw = Redraw::default();
        assert!(redraw.due(&view, &logs, now));
        redraw.last_frame = Some(now);
        logs.push("background".into());
        assert!(!redraw.due(&view, &logs, now + Duration::from_secs(2)));
        view.panel = Panel::Logs;
        assert!(redraw.due(&view, &logs, now));
        redraw.log_count = logs.count;
        assert!(!redraw.due(&view, &logs, now));
        logs.push("[server] loading model weights 15%".into());
        assert!(redraw.due(&view, &logs, now));
    }

    #[test]
    fn home_tracks_only_the_shown_model_during_switches() {
        let mut preview = preview();
        preview.models[0].quantization = Some("int8".into());
        let mut logs = Logs::default();
        logs.push("[server] loading model weights 99%".into());
        let pending = model_api::PendingCommand {
            request_id: 1,
            model_id: "old".into(),
            action: model_api::Action::Unload,
        };
        let mut snapshot = Snapshot {
            health: Some(crate::telemetry::Health {
                loaded: true,
                model: Some("old".into()),
                ..Default::default()
            }),
            models: Some(vec![
                live_model("old", "loaded"),
                live_model("First configured", "loading"),
            ]),
            ..Default::default()
        };
        let ctx = home_context(
            &snapshot,
            &preview,
            &logs,
            Some(&pending),
            DisplayOptions::default(),
        );
        assert_eq!(ctx.model_id, Some("First configured"));
        assert!(ctx.loading && !ctx.unloading && ctx.health.is_none());
        assert_eq!(ctx.kv_format, Some("int8"));
        assert!(ctx.progress.is_none());
        snapshot.models.as_mut().unwrap()[1].status.value = "failed".into();
        let ctx = home_context(
            &snapshot,
            &preview,
            &logs,
            Some(&pending),
            DisplayOptions::default(),
        );
        assert!(ctx.unloading && !ctx.failed);
        assert!(ctx.kv_format.is_none());
        snapshot.models.as_mut().unwrap().pop();
        snapshot.models.as_mut().unwrap()[0].parked_mib = Some(0);
        let ctx = home_context(&snapshot, &preview, &logs, None, DisplayOptions::default());
        assert!(ctx.asleep && ctx.progress.is_none());
    }

    #[test]
    fn dashboard_icons_distinguish_states_without_color() {
        assert_eq!(dashboard_status("Ready".into()).1, theme::ONLINE);
        assert_eq!(dashboard_status("Loading 42%".into()).1, theme::WARN);
        assert_eq!(dashboard_status("Failed".into()).1, theme::ERR);
        for (state, expected) in [
            ("Ready", "● Ready"),
            ("generating", "● Generating"),
            ("Loading 67%", "⬡ Loading 67%"),
            ("asleep", "◌ Asleep"),
            ("Unloaded", "○ Unloaded"),
            ("Failed (1)", "× Failed (1)"),
        ] {
            assert_eq!(dashboard_status(state.into()).0, expected);
        }
    }

    #[test]
    fn meter_colors_only_the_filled_segment() {
        let plain = Style::default();
        let bar = |style| meter("LOAD", Some(0.5), "50%".into(), 8, style, plain);
        let colored = bar(plain.fg(Color::Red));
        assert_ne!(colored.spans[1].style.fg, colored.spans[4].style.fg);
        assert_eq!(colored.spans[5].style, plain);
        assert_eq!(bar(plain).to_string(), " LOAD    ━━━━────  50%");
        assert!(bar(plain).spans.iter().all(|span| span.style.fg.is_none()));
    }

    fn live_model(id: &str, status: &str) -> model_api::Model {
        model_api::Model {
            id: id.into(),
            status: model_api::ModelStatus {
                value: status.into(),
                error: None,
            },
            ..Default::default()
        }
    }

    fn preview() -> ConfigPreview {
        ConfigPreview {
            path: "test.json".into(),
            host: None,
            port: None,
            listen_fd: None,
            models: vec![crate::config::ModelPreview {
                model: "first.basalt".into(),
                base: None,
                adapters: Vec::new(),
                alias: Some("First configured".into()),
                context: None,
                quantization: None,
                devices: None,
            }],
        }
    }

    #[test]
    fn three_panels_cycle_in_both_directions_and_direct_keys() {
        let mut view = View::default();
        assert_eq!(view.panel, Panel::Home);
        assert!(view.navigate(KeyCode::Up.into()).is_none());
        assert_eq!(view.offset, 0);
        for (key, expected) in [
            (KeyCode::Tab, Panel::Logs),
            (KeyCode::Tab, Panel::Stats),
            (KeyCode::Tab, Panel::Hardware),
            (KeyCode::Tab, Panel::Models),
            (KeyCode::Tab, Panel::Home),
            (KeyCode::BackTab, Panel::Models),
            (KeyCode::BackTab, Panel::Hardware),
            (KeyCode::BackTab, Panel::Stats),
            (KeyCode::BackTab, Panel::Logs),
            (KeyCode::BackTab, Panel::Home),
            (KeyCode::Char('l'), Panel::Logs),
            (KeyCode::Char('m'), Panel::Models),
            (KeyCode::Char('l'), Panel::Logs),
            (KeyCode::Char('l'), Panel::Stats),
            (KeyCode::Char('l'), Panel::Logs),
            (KeyCode::Char('1'), Panel::Home),
            (KeyCode::Char('2'), Panel::Logs),
            (KeyCode::Char('3'), Panel::Stats),
            (KeyCode::Char('4'), Panel::Hardware),
            (KeyCode::Char('5'), Panel::Models),
        ] {
            assert!(view.navigate(key.into()).is_none());
            assert!(view.panel == expected);
        }
    }

    #[test]
    fn footer_hints_are_uniform_across_all_tabs() {
        let mut t = Terminal::new(ratatui::backend::TestBackend::new(144, 30)).unwrap();
        let preview = preview();
        let logs = Logs::default();
        let mut view = View::default();
        for (panel, next, prev) in [
            (Panel::Home, "Tab Logs", "Shift+Tab Models"),
            (Panel::Logs, "Tab Stats", "Shift+Tab Home"),
            (Panel::Stats, "Tab Hardware", "Shift+Tab Logs"),
            (Panel::Hardware, "Tab Models", "Shift+Tab Stats"),
            (Panel::Models, "Tab Home", "Shift+Tab Hardware"),
        ] {
            view.panel = panel;
            t.draw(|f| draw(f, &preview, &mut view, &logs, None))
                .unwrap();
            let text: String = t
                .backend()
                .buffer()
                .content()
                .chunks(144)
                .map(|row| row.iter().map(|c| c.symbol()).collect::<String>())
                .collect::<Vec<_>>()
                .join("\n");
            let footer_row = text
                .lines()
                .rev()
                .find(|line| line.contains("Ctrl+C Stop"))
                .expect("footer row");
            assert!(footer_row.contains(next), "{panel:?}: {footer_row}");
            assert!(footer_row.contains(prev), "{panel:?}: {footer_row}");
            assert!(
                !footer_row.contains("M Models"),
                "{panel:?}: unexpected M Models in {footer_row}"
            );
            if panel == Panel::Home {
                assert_eq!(
                    footer_row.matches("Models").count(),
                    1,
                    "duplicate Models hint on Home: {footer_row}"
                );
            }
        }
    }

    #[test]
    fn model_navigation_is_inert_but_enter_and_letter_keys_map_to_actions() {
        let mut view = View {
            panel: Panel::Models,
            ..Default::default()
        };
        let models = vec![
            live_model("loaded", "loaded"),
            live_model("unloaded", "unloaded"),
            live_model("asleep", "loaded"),
            live_model("parked", "loaded"),
        ];
        view.snapshot.models = Some(models.clone());
        view.model_state.sync(&models);
        assert!(view.navigate(KeyCode::Down.into()).is_none());
        let command = view.navigate(KeyCode::Enter.into()).unwrap();
        assert_eq!(command.model_id, "unloaded");
        assert_eq!(command.action, model_api::Action::Load);
        assert!(view.navigate(KeyCode::Char('u').into()).is_none());

        view.model_state.move_selection(&models, -1);
        let command = view.navigate(KeyCode::Char('u').into()).unwrap();
        assert_eq!(command.action, model_api::Action::Unload);
        let command = view.navigate(KeyCode::Char('s').into()).unwrap();
        assert_eq!(command.action, model_api::Action::Sleep);

        let mut asleep = models[2].clone();
        asleep.asleep = true;
        view.snapshot.models = Some(vec![asleep]);
        view.model_state
            .sync(&view.snapshot.models.clone().unwrap());
        let command = view.navigate(KeyCode::Enter.into()).unwrap();
        assert_eq!(command.action, model_api::Action::Wake);

        let mut parked = models[3].clone();
        parked.parked_mib = Some(2048);
        view.snapshot.models = Some(vec![parked]);
        view.model_state
            .sync(&view.snapshot.models.clone().unwrap());
        let command = view.navigate(KeyCode::Enter.into()).unwrap();
        assert_eq!(command.action, model_api::Action::Load);
    }

    #[test]
    fn busy_and_loading_models_cannot_be_controlled() {
        let mut view = View {
            panel: Panel::Models,
            ..Default::default()
        };
        let models = vec![live_model("a", "loaded"), live_model("b", "unloaded")];
        view.snapshot.models = Some(models.clone());
        view.snapshot.metrics = Some(
            serde_json::from_str(
                r#"{"engine":{"model":"a"},"live":{"state":"generating","queued":1,"slots":{"active":1}}}"#,
            )
            .unwrap(),
        );
        view.model_state.sync(&models);
        assert!(view.navigate(KeyCode::Char('u').into()).is_none());
        assert!(view.navigate(KeyCode::Char('s').into()).is_none());
        assert!(view.navigate(KeyCode::Enter.into()).is_none());

        view.snapshot.metrics = None;
        view.snapshot.models = Some(vec![live_model("loading", "loading"), models[1].clone()]);
        view.model_state
            .sync(&view.snapshot.models.clone().unwrap());
        view.model_state
            .move_selection(&view.snapshot.models.clone().unwrap(), 1);
        assert!(view.navigate(KeyCode::Enter.into()).is_none());

        view.snapshot.models = Some(vec![models[1].clone()]);
        view.snapshot.health = Some(crate::telemetry::Health {
            status: "starting".into(),
            ..Default::default()
        });
        view.model_state
            .sync(&view.snapshot.models.clone().unwrap());
        assert!(view.navigate(KeyCode::Enter.into()).is_none());
    }

    #[test]
    fn accepted_commands_wait_for_status_confirmation_and_expire() {
        let mut view = View {
            panel: Panel::Models,
            pending_model: Some(model_api::PendingCommand {
                request_id: 1,
                model_id: "a".into(),
                action: model_api::Action::Unload,
            }),
            model_command_accepted: true,
            model_command_started: Some(Instant::now()),
            ..Default::default()
        };
        view.snapshot.models = Some(vec![live_model("a", "loaded")]);
        view.confirm_model_command();
        assert!(view.pending_model.is_some());
        assert!(view.navigate(KeyCode::Enter.into()).is_none());
        view.snapshot.models = Some(vec![live_model("a", "unloaded")]);
        view.confirm_model_command();
        assert!(view.pending_model.is_none());
        assert!(!view.model_command_accepted);
        assert!(
            view.model_notice
                .as_ref()
                .is_some_and(|notice| { notice.message.contains("confirmed by Basalt") })
        );

        view.pending_model = Some(model_api::PendingCommand {
            request_id: 2,
            model_id: "a".into(),
            action: model_api::Action::Sleep,
        });
        view.model_command_accepted = true;
        view.model_command_started =
            Some(Instant::now() - model_api::COMMAND_TIMEOUT - Duration::from_secs(1));
        view.expire_model_command();
        assert!(view.pending_model.is_none());
        assert!(
            view.model_notice
                .as_ref()
                .is_some_and(|notice| notice.error)
        );
    }

    #[test]
    fn dashboard_header_prefers_loading_and_never_invents_active_model() {
        let mut snapshot = Snapshot {
            models: Some(vec![
                live_model("first", "unloaded"),
                live_model("second", "loaded"),
            ]),
            metrics: Some(serde_json::from_str(r#"{"engine":{"model":"second"}}"#).unwrap()),
            ..Default::default()
        };
        assert_eq!(dashboard_model(&snapshot), "second");

        snapshot
            .models
            .as_mut()
            .unwrap()
            .push(live_model("third", "loading"));
        assert_eq!(dashboard_model(&snapshot), "third");

        snapshot.models = Some(vec![live_model("first", "unloaded")]);
        snapshot.metrics = None;
        assert_eq!(dashboard_model(&snapshot), "No model loaded");
        snapshot.models = None;
        snapshot.metrics = Some(serde_json::from_str(r#"{"engine":{"model":"second"}}"#).unwrap());
        snapshot.health = Some(crate::telemetry::Health {
            loaded: true,
            ..Default::default()
        });
        assert_eq!(dashboard_model(&snapshot), "second");
        snapshot.metrics = None;
        snapshot.health = Some(crate::telemetry::Health::default());
        assert_eq!(dashboard_model(&snapshot), "No model loaded");
        snapshot.health = None;
        assert_eq!(dashboard_model(&snapshot), "Model unavailable");
    }

    #[test]
    fn models_panel_renders_live_rows_and_preserves_log_scroll() {
        let mut view = View {
            panel: Panel::Models,
            ..Default::default()
        };
        view.snapshot.models = Some(vec![live_model("a", "loaded"), live_model("b", "unloaded")]);
        view.snapshot.health = Some(crate::telemetry::Health {
            loaded: true,
            model: Some("a".into()),
            ..Default::default()
        });
        let preview = preview();
        let mut logs = Logs::default();
        logs.push("example log".into());
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap();
        terminal
            .draw(|frame| draw(frame, &preview, &mut view, &logs, None))
            .unwrap();
        let text = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(text.contains("Models (2)"), "{text}");
        assert!(text.contains("Loaded"), "{text}");
        assert!(text.contains("Unloaded"), "{text}");
        assert!(text.contains("SELECTED MODEL"), "{text}");
        assert!(!text.contains("First configured"), "{text}");

        view.panel = Panel::Logs;
        view.offset = 7;
        view.navigate(KeyCode::Tab.into());
        assert_eq!(view.panel, Panel::Stats);
        view.navigate(KeyCode::Tab.into());
        assert_eq!(view.panel, Panel::Hardware);
        view.navigate(KeyCode::Tab.into());
        assert!(view.panel == Panel::Models);
        view.navigate(KeyCode::Tab.into());
        assert_eq!(view.panel, Panel::Home);
        view.navigate(KeyCode::Tab.into());
        assert!(view.panel == Panel::Logs);
        assert_eq!(view.offset, 7);

        let mut narrow = Terminal::new(ratatui::backend::TestBackend::new(40, 12)).unwrap();
        view.panel = Panel::Models;
        narrow
            .draw(|frame| draw(frame, &preview, &mut view, &logs, None))
            .unwrap();
    }

    #[test]
    fn switching_preserves_paused_logs() {
        let mut view = View {
            panel: Panel::Logs,
            ..Default::default()
        };
        view.navigate(KeyCode::PageUp.into());
        view.navigate(KeyCode::Char('l').into());
        view.navigate(KeyCode::End.into());
        assert_eq!(view.offset, 10);
        view.navigate(KeyCode::BackTab.into());
        assert!(view.panel == Panel::Logs);
        view.navigate(KeyCode::End.into());
        assert_eq!(view.offset, 0);
    }

    fn render_rows(
        terminal: &mut Terminal<ratatui::backend::TestBackend>,
        preview: &ConfigPreview,
        view: &mut View,
        logs: &Logs,
    ) -> Vec<String> {
        terminal
            .draw(|frame| draw(frame, preview, view, logs, None))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let width = buffer.area.width;
        let height = buffer.area.height;
        (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect()
    }

    fn positions(rows: &[String], anchors: &[&str]) -> Vec<Option<(usize, usize)>> {
        anchors
            .iter()
            .map(|anchor| {
                rows.iter().enumerate().find_map(|(y, row)| {
                    row.find(anchor)
                        .map(|byte| (y, row[..byte].chars().count()))
                })
            })
            .collect()
    }

    #[test]
    fn layout_stays_stable_across_tabs_states_and_metrics_outages() {
        let preview = preview();
        let mut logs = Logs::default();
        logs.push("[server] ready http://localhost".into());
        let mut view = View {
            panel: Panel::Logs,
            ..Default::default()
        };
        view.snapshot.health = Some(crate::telemetry::Health {
            loaded: true,
            model: Some("Inkling 2 Mini".into()),
            ..Default::default()
        });
        view.snapshot.models = Some(vec![
            live_model("Qwen 3.8 FN", "unloaded"),
            live_model("Muse-Glimmer-1.5-30B-NVFP4-long-name", "unloaded"),
            live_model("Inkling 2 Mini", "loaded"),
        ]);
        view.snapshot.metrics = Some(
            serde_json::from_str(
                r#"{
                    "engine":{"model":"Inkling 2 Mini"},
                    "experts_map":{"kind":"weights","tier":[0,0,0,0]},
                    "live":{"state":"idle","slots":{"active":0}},
                    "hardware":{"gpus":[
                        {"util":0,"temp":31,"power":12,"power_limit":475,
                         "mem_used":1073741824,"mem_total":2147483648},
                        {"util":50,"temp":40,"power":100,"power_limit":300,
                         "mem_used":2147483648,"mem_total":4294967296}
                    ]},
                    "history":{},
                    "totals":{"requests":0}
                }"#,
            )
            .unwrap(),
        );
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(168, 50)).unwrap();
        let anchors = [
            "DECODE",
            "PREFILL",
            "REQUESTS",
            "GPU 0",
            "GPU 1",
            " Home ",
            " Logs ",
            " Stats ",
            " Models (3) ",
            "Ctrl+C",
        ];
        let mut baseline = None;
        for panel in [
            Panel::Home,
            Panel::Logs,
            Panel::Stats,
            Panel::Hardware,
            Panel::Models,
        ] {
            view.panel = panel;
            let rows = render_rows(&mut terminal, &preview, &mut view, &logs);
            let current = positions(&rows, &anchors);
            assert!(
                current.iter().all(Option::is_some),
                "missing anchors for {panel:?}: {current:?}\n{}",
                rows.join("\n")
            );
            let tab_y = rows
                .iter()
                .position(|row| row.contains(" Models (3) "))
                .unwrap();
            match panel {
                Panel::Home => {
                    assert!(
                        rows[tab_y + 2].contains("TOPOLOGY"),
                        "expected TOPOLOGY header on Home: {:?}",
                        rows[tab_y + 2]
                    );
                    assert!(
                        rows[tab_y + 3..].iter().any(|row| {
                            row.contains('⬢')
                                || row.contains('⬡')
                                || row.contains('▀')
                                || row.contains('▄')
                                || row.contains('█')
                        }),
                        "expected hex map or half-block crystal glyphs on Home"
                    );
                }
                Panel::Logs => {
                    let aligned = positions(&rows, &["DECODE", "[server]"]);
                    assert!(aligned.iter().all(Option::is_some), "{aligned:?}");
                    assert_eq!(aligned[0].unwrap().1, aligned[1].unwrap().1);
                    let content_y = rows
                        .iter()
                        .position(|row| row.contains("[server]"))
                        .unwrap();
                    assert_eq!(content_y, tab_y + 2, "missing blank row above logs");
                }
                Panel::Hardware => assert!(rows[tab_y + 2].contains("GPU")),
                Panel::Stats => {
                    let left = positions(&rows, &["DECODE", "TOKENS PER REQUEST"]);
                    assert!(left.iter().all(Option::is_some), "{left:?}");
                    assert_eq!(left[0].unwrap().1, left[1].unwrap().1);
                    let right = positions(&rows, &["PREFILL", "GPU 0", "LAST REQUEST"]);
                    assert!(right.iter().all(Option::is_some), "{right:?}");
                    assert_eq!(right[0].unwrap().1, right[1].unwrap().1);
                    assert_eq!(right[0].unwrap().1, right[2].unwrap().1);
                    let content_y = rows
                        .iter()
                        .position(|row| row.contains("TOKENS PER REQUEST"))
                        .unwrap();
                    assert_eq!(content_y, tab_y + 2, "missing blank row above stats");
                }
                Panel::Models => {
                    let left = positions(&rows, &["DECODE", "MODELS"]);
                    assert!(left.iter().all(Option::is_some), "{left:?}");
                    assert_eq!(left[0].unwrap().1, left[1].unwrap().1);
                    let right = positions(&rows, &["PREFILL", "GPU 0", "SELECTED MODEL"]);
                    assert!(right.iter().all(Option::is_some), "{right:?}");
                    assert_eq!(right[0].unwrap().1, right[1].unwrap().1);
                    assert_eq!(right[0].unwrap().1, right[2].unwrap().1);
                    let content_y = rows
                        .iter()
                        .position(|row| row.contains("MODELS") && row.contains("SELECTED"))
                        .unwrap();
                    assert_eq!(content_y, tab_y + 2, "missing blank row above models");
                }
            }
            if let Some(expected) = &baseline {
                assert_eq!(expected, &current, "layout changed for {panel:?}");
            } else {
                baseline = Some(current);
            }
        }

        // Loading, ready, asleep and telemetry outages must not move the fixed boxes.
        let stable_anchors = [
            "DECODE",
            "PREFILL",
            "GPU 0",
            "GPU 1",
            " Home ",
            " Logs ",
            " Stats ",
            " Models (3) ",
            "Ctrl+C",
        ];
        let baseline = positions(
            &render_rows(&mut terminal, &preview, &mut view, &logs),
            &stable_anchors,
        );
        view.panel = Panel::Models;
        view.snapshot.models.as_mut().unwrap()[2].status.value = "loading".into();
        view.snapshot.health = Some(crate::telemetry::Health {
            loading: true,
            percent: Some(30.),
            model: Some("Inkling 2 Mini".into()),
            ..Default::default()
        });
        logs.push("[server] loading model weights [==> ] 30.1/47.2 GiB".into());
        let loading_rows = render_rows(&mut terminal, &preview, &mut view, &logs);
        assert!(loading_rows.join("\n").contains("Loading 30%"));
        assert_eq!(
            positions(&loading_rows, &stable_anchors),
            baseline,
            "layout changed while loading"
        );

        view.snapshot.models.as_mut().unwrap()[2].status.value = "loaded".into();
        view.snapshot.models.as_mut().unwrap()[2].asleep = false;
        view.snapshot.health = Some(crate::telemetry::Health {
            loaded: true,
            model: Some("Inkling 2 Mini".into()),
            ..Default::default()
        });
        logs.push("[server] loaded   47.2GiB 1.0s".into());
        let loaded_rows = render_rows(&mut terminal, &preview, &mut view, &logs);
        assert_eq!(
            positions(&loaded_rows, &stable_anchors),
            baseline,
            "layout changed when loaded"
        );

        view.snapshot.models.as_mut().unwrap()[2].asleep = true;
        let asleep_rows = render_rows(&mut terminal, &preview, &mut view, &logs);
        assert_eq!(
            positions(&asleep_rows, &stable_anchors),
            baseline,
            "layout changed when asleep"
        );

        view.snapshot.models.as_mut().unwrap()[2].status.value = "unloaded".into();
        view.snapshot.models.as_mut().unwrap()[2].asleep = false;
        view.snapshot.health = Some(crate::telemetry::Health {
            loaded: false,
            ..Default::default()
        });
        let unloaded_rows = render_rows(&mut terminal, &preview, &mut view, &logs);
        assert_eq!(
            positions(&unloaded_rows, &stable_anchors),
            baseline,
            "layout changed when unloaded"
        );

        view.snapshot.metrics = None;
        let outage_rows = render_rows(&mut terminal, &preview, &mut view, &logs);
        assert!(outage_rows.join("\n").contains("Metrics unavailable"));
        assert_eq!(
            positions(&outage_rows, &stable_anchors),
            baseline,
            "layout changed during telemetry outage\n{}",
            outage_rows.join("\n")
        );
    }

    #[test]
    fn large_dashboard_displays_both_rates_and_brand() {
        let mut t = Terminal::new(ratatui::backend::TestBackend::new(168, 50)).unwrap();
        let preview = ConfigPreview {
            path: "test.json".into(),
            host: None,
            port: Some("9000".into()),
            listen_fd: None,
            models: vec![],
        };
        let mut view = View {
            panel: Panel::Logs,
            ..Default::default()
        };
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
            t.draw(|f| draw(f, &preview, &mut view, &logs, None))
                .unwrap();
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
                "Pick. Launch. Monitor.",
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
    fn log_scrollbar_tracks_position_follow_and_exit() {
        let mut term = Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap();
        let mut view = View {
            panel: Panel::Logs,
            ..Default::default()
        };
        let mut logs = Logs::default();
        let preview = preview();
        let rows = render_rows(&mut term, &preview, &mut view, &logs);
        assert!(
            rows.iter()
                .any(|r| r.contains(" Logs ") && r.contains("● LIVE"))
        );
        for n in 0..100 {
            logs.push(format!("record-{n:03}"));
        }
        let rows = render_rows(&mut term, &preview, &mut view, &logs);
        assert!(
            rows.iter()
                .any(|r| r.contains("record-099") && r.contains('┃'))
        );
        view.navigate(KeyCode::Home.into());
        let rows = render_rows(&mut term, &preview, &mut view, &logs);
        assert!(rows.iter().any(|r| r.contains("↑ TOP")));
        assert!(
            rows.iter()
                .any(|r| r.contains("record-000") && r.contains('┃'))
        );
        view.navigate(KeyCode::PageDown.into());
        logs.push("x".repeat(300));
        let rows = render_rows(&mut term, &preview, &mut view, &logs);
        assert!(rows.iter().any(|r| r.contains(" Logs ") && r.contains('%')));
        assert!(
            rows.iter()
                .any(|r| r.contains("record-010") && r.contains('⠂'))
        );
        view.navigate(KeyCode::End.into());
        view.status = Some("Stopped".into());
        let rows = render_rows(&mut term, &preview, &mut view, &logs);
        assert!(rows.iter().any(|r| r.contains("↓ END")));
    }

    #[test]
    fn log_rows_track_reflow_and_buffer_eviction() {
        let mut logs = Logs::default();
        let mut cache = LogRows::default();
        let mut offset = 0;
        for _ in 0..2000 {
            logs.push("ab界cd".into());
        }
        let area = Rect::new(0, 0, 4, 10);
        assert_eq!(cache.update(&logs, area, &mut offset), 3990);
        offset = 50;
        logs.push("x".into());
        assert_eq!(cache.update(&logs, area, &mut offset), 3989);
        assert_eq!(offset, 51);
        assert_eq!(
            cache.update(&logs, Rect::new(0, 0, 6, 10), &mut offset),
            1990
        );
        offset = usize::MAX;
        assert_eq!(cache.update(&logs, area, &mut offset), 3989);
        assert_eq!(offset, 3989);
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
            panel: Panel::Logs,
            ..Default::default()
        };
        let preview = ConfigPreview {
            path: "config.json".into(),
            port: None,
            host: None,
            listen_fd: None,
            models: vec![],
        };
        for (offset, expected) in [(100, "record-00"), (0, "record-29")] {
            view.offset = offset;
            t.draw(|f| draw(f, &preview, &mut view, &logs, None))
                .unwrap();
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

    #[test]
    fn home_context_resolves_kv_format_for_base_and_aliased_adapter() {
        let preview = ConfigPreview {
            path: "config.json".into(),
            host: None,
            port: None,
            listen_fd: None,
            models: vec![
                crate::config::ModelPreview {
                    model: "Qwen4".into(),
                    base: None,
                    adapters: Vec::new(),
                    alias: None,
                    context: None,
                    quantization: Some("q8_0".into()),
                    devices: None,
                },
                crate::config::ModelPreview {
                    model: "Qwen4".into(),
                    base: Some("Qwen4".into()),
                    adapters: vec!["loras/unaliased.safetensors".into()],
                    alias: None,
                    context: None,
                    quantization: Some("q4_0".into()),
                    devices: None,
                },
                crate::config::ModelPreview {
                    model: "Qwen4".into(),
                    base: Some("Qwen4".into()),
                    adapters: vec!["loras/pi.safetensors".into()],
                    alias: Some("Qwen4-pi".into()),
                    context: None,
                    quantization: Some("fp8".into()),
                    devices: None,
                },
            ],
        };
        let logs = Logs::default();
        let display = DisplayOptions::default();

        let base_snapshot = Snapshot {
            models: Some(vec![live_model("Qwen4", "ready")]),
            ..Default::default()
        };
        let base_ctx = home_context(&base_snapshot, &preview, &logs, None, display);
        assert_eq!(base_ctx.kv_format, Some("q8_0"));

        let adapter_snapshot = Snapshot {
            models: Some(vec![live_model("Qwen4-pi", "ready")]),
            ..Default::default()
        };
        let adapter_ctx = home_context(&adapter_snapshot, &preview, &logs, None, display);
        assert_eq!(adapter_ctx.kv_format, Some("fp8"));
    }

    #[test]
    fn dashboard_model_counts_base_models_excluding_adapters() {
        let mut pi = live_model("Qwen4-pi", "loaded");
        pi.parent = Some("Qwen4".into());
        let mut hermes = live_model("Qwen4-hermes", "loaded");
        hermes.parent = Some("Qwen4".into());

        let snapshot = Snapshot {
            models: Some(vec![live_model("Qwen4", "loaded"), pi, hermes]),
            ..Default::default()
        };
        assert_eq!(dashboard_model(&snapshot), "Qwen4");

        let two_bases = Snapshot {
            models: Some(vec![
                live_model("Qwen4", "loaded"),
                live_model("Llama4", "loaded"),
            ]),
            ..Default::default()
        };
        assert_eq!(dashboard_model(&two_bases), "2 models loaded");
    }

    #[test]
    fn home_context_treats_single_base_with_adapters_as_single_engine() {
        let preview = ConfigPreview {
            path: "config.json".into(),
            host: None,
            port: None,
            listen_fd: None,
            models: vec![
                crate::config::ModelPreview {
                    model: "Qwen4".into(),
                    base: None,
                    adapters: Vec::new(),
                    alias: None,
                    context: None,
                    quantization: Some("q8_0".into()),
                    devices: None,
                },
                crate::config::ModelPreview {
                    model: "Qwen4".into(),
                    base: Some("Qwen4".into()),
                    adapters: vec!["loras/pi.safetensors".into()],
                    alias: Some("Qwen4-pi".into()),
                    context: None,
                    quantization: None,
                    devices: None,
                },
                crate::config::ModelPreview {
                    model: "Qwen4".into(),
                    base: Some("Qwen4".into()),
                    adapters: vec!["loras/hermes.safetensors".into()],
                    alias: Some("Qwen4-hermes".into()),
                    context: None,
                    quantization: None,
                    devices: None,
                },
            ],
        };
        let mut logs = Logs::default();
        logs.push("[server] loading model weights 42%".into());
        let mut pi = live_model("Qwen4-pi", "loading");
        pi.parent = Some("Qwen4".into());
        let mut hermes = live_model("Qwen4-hermes", "unloaded");
        hermes.parent = Some("Qwen4".into());

        let loading_snapshot = Snapshot {
            health: Some(crate::telemetry::Health {
                loading: true,
                percent: Some(42.0),
                ..Default::default()
            }),
            models: Some(vec![
                live_model("Qwen4", "loading"),
                pi.clone(),
                hermes.clone(),
            ]),
            ..Default::default()
        };
        let ctx = home_context(
            &loading_snapshot,
            &preview,
            &logs,
            None,
            DisplayOptions::default(),
        );
        assert_eq!(ctx.model_id, Some("Qwen4"));
        assert!(ctx.health.is_some());
        assert_eq!(ctx.progress, Some("[server] loading model weights 42%"));

        pi.status.value = "loaded".into();
        hermes.status.value = "loaded".into();
        let ready_snapshot = Snapshot {
            health: Some(crate::telemetry::Health {
                loaded: true,
                ..Default::default()
            }),
            models: Some(vec![live_model("Qwen4", "loaded"), pi, hermes]),
            ..Default::default()
        };
        let ctx = home_context(
            &ready_snapshot,
            &preview,
            &logs,
            None,
            DisplayOptions::default(),
        );
        assert_eq!(ctx.model_id, Some("Qwen4"));
        assert!(ctx.health.is_some());
        assert!(ctx.progress.is_none());
    }

    #[test]
    fn inherited_socket_renders_listen_fd_and_blocks_model_commands() {
        let mut preview = preview();
        preview.port = Some("9000".into());
        preview.listen_fd = Some("3".into());
        let logs = Logs::default();
        let mut view = View {
            panel: Panel::Models,
            inherited_socket: Some("3".to_owned()),
            ..Default::default()
        };
        view.snapshot.models = Some(vec![live_model("a", "unloaded")]);
        view.model_state
            .sync(view.snapshot.models.as_deref().unwrap());

        assert!(view.navigate(KeyCode::Enter.into()).is_none());
        assert!(view.navigate(KeyCode::Char('u').into()).is_none());
        assert!(view.navigate(KeyCode::Char('s').into()).is_none());

        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
        let rows = render_rows(&mut terminal, &preview, &mut view, &logs);
        let text = rows.join("\n");
        assert!(text.contains("listen-fd 3"), "{text}");
        assert!(!text.contains(":8080"), "{text}");
        assert!(!text.contains(":9000"), "{text}");
        assert!(text.contains("HTTP unavailable (listen-fd)"), "{text}");
        assert!(text.contains("Models unavailable (listen-fd)"), "{text}");
    }
}
