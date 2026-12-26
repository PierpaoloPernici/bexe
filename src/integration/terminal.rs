//! Terminal integration: OSC 2 titles and OSC 7501 Program Status Protocol
//! reports in the current terminal.
//!
//! Supported hosts are detected from `TERM_PROGRAM`. Rex and Orca parse the
//! same wire format, so one reporter serves both.

use crate::config::{ConfigPreview, TerminalMode};
use crate::models::{Action, PendingCommand};
use crate::status::{self, Phase, PhaseInput, PhaseTracker};
use crate::telemetry::{Metrics, Snapshot};
use crate::validate::ValidationStatus;
use std::io::{self, IsTerminal, Write};
use std::time::{Duration, Instant};

pub const NAME: &str = "basalt";
pub const APP_ID: &str = "log";
pub const TITLE_MAX_BYTES: usize = 120;
pub const MSG_MAX_DECODED: usize = 2048;
pub const MSG_MAX_ENCODED: usize = 2732;
pub const OSC_MAX_BYTES: usize = 4096;

/// Terminal hosts Bexe recognizes and reports into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalHost {
    Rex,
    Orca,
}

impl TerminalHost {
    /// Recognizes hosts from `TERM_PROGRAM`, case-insensitively.
    pub fn from_term_program(value: &str) -> Option<Self> {
        if value.eq_ignore_ascii_case("rex") {
            Some(Self::Rex)
        } else if value.eq_ignore_ascii_case("orca") {
            Some(Self::Orca)
        } else {
            None
        }
    }
}

/// Captured terminal-related environment state. Passing this explicitly keeps
/// detection and tests free of process-wide environment mutations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalEnv {
    pub term_program: Option<String>,
    pub stdout_is_terminal: bool,
}

impl TerminalEnv {
    pub fn from_process() -> Self {
        Self {
            term_program: std::env::var("TERM_PROGRAM").ok(),
            stdout_is_terminal: io::stdout().is_terminal(),
        }
    }

    /// The recognized terminal host, when `TERM_PROGRAM` names one.
    pub fn host(&self) -> Option<TerminalHost> {
        self.term_program
            .as_deref()
            .and_then(TerminalHost::from_term_program)
    }

    /// A redirected stream can inherit TERM_PROGRAM from its parent shell.
    pub fn emit_sequences(&self, mode: TerminalMode) -> bool {
        self.stdout_is_terminal && mode != TerminalMode::Never && self.host().is_some()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReportStatus {
    Working,
    Done,
    Idle,
    Error,
}

impl ReportStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Working => "working",
            Self::Done => "done",
            Self::Idle => "idle",
            Self::Error => "error",
        }
    }
}

pub fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut output = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(*chunk.get(1).unwrap_or(&0));
        let b2 = u32::from(*chunk.get(2).unwrap_or(&0));
        let triple = (b0 << 16) | (b1 << 8) | b2;
        output.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        output.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            output.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            output.push('=');
        }
        if chunk.len() > 2 {
            output.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            output.push('=');
        }
    }
    output
}

fn strip_controls(input: &str) -> String {
    input
        .chars()
        .filter(|c| !matches!(*c as u32, 0x00..=0x1F | 0x7F..=0x9F))
        .collect()
}

fn truncate_utf8(input: &str, max_bytes: usize) -> &str {
    if input.len() <= max_bytes {
        return input;
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    &input[..end]
}

/// Effective title text: control characters removed and bounded at a UTF-8
/// boundary so the OSC 2 title stays short.
pub fn sanitize_title(input: &str) -> String {
    truncate_utf8(&strip_controls(input), TITLE_MAX_BYTES).to_owned()
}

/// Effective report message: control characters removed and bounded to the
/// protocol's decoded `msg` limit.
pub fn sanitize_message(input: &str) -> String {
    truncate_utf8(&strip_controls(input), MSG_MAX_DECODED).to_owned()
}

pub fn format_title(title_text: &str) -> String {
    format!("\x1b]2;{}\x07", sanitize_title(title_text))
}

fn format_title_effective(title: &str) -> String {
    format!("\x1b]2;{title}\x07")
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct EffectiveStatus {
    state: ReportStatus,
    progress: Option<u8>,
    msg: String,
}

fn format_status_effective(status: &EffectiveStatus) -> String {
    let progress = status
        .progress
        .map(|p| format!(":progress={p}"))
        .unwrap_or_default();
    format!(
        "\x1b]7501;state={}:app={APP_ID}{progress}:msg={}\x1b\\",
        status.state.as_str(),
        encode_base64(status.msg.as_bytes())
    )
}

pub fn format_status(state: ReportStatus, msg: &str) -> String {
    format_status_effective(&EffectiveStatus {
        state,
        progress: None,
        msg: sanitize_message(msg),
    })
}

pub fn format_status_progress(state: ReportStatus, progress: Option<u8>, msg: &str) -> String {
    format_status_effective(&EffectiveStatus {
        state,
        progress: progress.filter(|p| *p <= 100),
        msg: sanitize_message(msg),
    })
}

pub fn serving_inherited_message(fd: &str) -> String {
    format!("serving on inherited socket (fd {fd})")
}

pub fn serving_message(host: Option<&str>, port: u16) -> String {
    match host.map(str::trim) {
        None | Some("" | "0.0.0.0" | "127.0.0.1" | "localhost") => {
            format!("serving on http://localhost:{port}")
        }
        Some(h) if h.contains(':') && !h.starts_with('[') => {
            format!("serving on http://[{h}]:{port}")
        }
        Some(h) => format!("serving on http://{h}:{port}"),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdleKind {
    Ready,
    Sleeping,
    Waiting,
}

fn visible_model(model: Option<&str>) -> Option<&str> {
    model.filter(|name| name.chars().any(|c| !c.is_control() && !c.is_whitespace()))
}

fn session_title(model: Option<&str>, phase: &str) -> String {
    match visible_model(model) {
        Some(model) => format!("basalt \u{00b7} {model} \u{00b7} {phase}"),
        None => format!("basalt \u{00b7} {phase}"),
    }
}

fn queue_summary(active: Option<u64>, queued: Option<u64>) -> String {
    match (active, queued) {
        (Some(active), Some(queued)) => format!("{active} active \u{00b7} {queued} queued"),
        (Some(active), None) => format!("{active} active"),
        (None, Some(queued)) => format!("{queued} queued"),
        (None, None) => "Working".to_owned(),
    }
}

/// The presentation state one pure function maps to a title and report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalReport {
    PickerIdle,
    ValidationWorking,
    ValidationValid,
    ValidationInvalid,
    ValidationUnavailable,
    Starting {
        serving: String,
    },
    Loading {
        model: Option<String>,
        percent: Option<u8>,
    },
    Unloading {
        model: Option<String>,
    },
    Queue {
        model: Option<String>,
        active: Option<u64>,
        queued: Option<u64>,
    },
    Prefill {
        model: Option<String>,
    },
    Generating {
        model: Option<String>,
        speed: Option<u64>,
    },
    Idle {
        model: Option<String>,
        kind: IdleKind,
    },
    Working {
        model: Option<String>,
    },
    Failed {
        model: Option<String>,
    },
    Exit {
        code: i32,
    },
    StartFailure,
}

impl TerminalReport {
    pub fn picker_idle() -> Self {
        Self::PickerIdle
    }

    pub fn validation_verdict(status: &ValidationStatus) -> Self {
        match status {
            ValidationStatus::Pending => Self::ValidationWorking,
            ValidationStatus::Valid => Self::ValidationValid,
            ValidationStatus::Invalid(_) => Self::ValidationInvalid,
            ValidationStatus::Unavailable => Self::ValidationUnavailable,
        }
    }

    pub fn starting(serving: String) -> Self {
        Self::Starting { serving }
    }

    pub fn exit(code: i32) -> Self {
        Self::Exit { code }
    }

    pub fn start_failure() -> Self {
        Self::StartFailure
    }

    pub fn is_final(&self) -> bool {
        matches!(self, Self::Exit { .. } | Self::StartFailure)
    }

    pub fn state(&self) -> ReportStatus {
        match self {
            Self::PickerIdle
            | Self::ValidationValid
            | Self::ValidationInvalid
            | Self::ValidationUnavailable
            | Self::Idle { .. } => ReportStatus::Idle,
            Self::ValidationWorking
            | Self::Starting { .. }
            | Self::Loading { .. }
            | Self::Unloading { .. }
            | Self::Queue { .. }
            | Self::Prefill { .. }
            | Self::Generating { .. }
            | Self::Working { .. } => ReportStatus::Working,
            Self::Failed { .. } | Self::StartFailure => ReportStatus::Error,
            Self::Exit { code } => match code {
                0 => ReportStatus::Done,
                130 | 143 => ReportStatus::Idle,
                _ => ReportStatus::Error,
            },
        }
    }

    pub fn progress(&self) -> Option<u8> {
        match self {
            Self::Loading { percent, .. } => *percent,
            _ => None,
        }
    }

    pub fn speed(&self) -> Option<u64> {
        match self {
            Self::Generating { speed, .. } => *speed,
            _ => None,
        }
    }

    fn speed_only_change_from(&self, previous: &Self) -> bool {
        match (self, previous) {
            (
                Self::Generating {
                    model: left,
                    speed: left_speed,
                },
                Self::Generating {
                    model: right,
                    speed: right_speed,
                },
            ) => left == right && left_speed != right_speed,
            _ => false,
        }
    }

    pub fn title(&self) -> String {
        match self {
            Self::PickerIdle => "bexe \u{00b7} Choose a configuration".to_owned(),
            Self::ValidationWorking => "bexe \u{00b7} Validating configuration".to_owned(),
            Self::ValidationValid => "bexe \u{00b7} Configuration valid".to_owned(),
            Self::ValidationInvalid => "bexe \u{00b7} Configuration invalid".to_owned(),
            Self::ValidationUnavailable => "bexe \u{00b7} Validation unavailable".to_owned(),
            Self::Starting { .. } => "basalt \u{00b7} Starting".to_owned(),
            Self::Loading { model, percent } => {
                let phase = match percent {
                    Some(percent) => format!("Loading {percent}%"),
                    None => "Loading".to_owned(),
                };
                session_title(model.as_deref(), &phase)
            }
            Self::Unloading { model } => session_title(model.as_deref(), "Unloading"),
            Self::Queue {
                model,
                active,
                queued,
            } => session_title(model.as_deref(), &queue_summary(*active, *queued)),
            Self::Prefill { model } => session_title(model.as_deref(), "Processing prompt"),
            Self::Generating { model, speed } => {
                let phase = speed
                    .map(|speed| format!("{speed} tok/s"))
                    .unwrap_or_else(|| "Generating".to_owned());
                session_title(model.as_deref(), &phase)
            }
            Self::Idle { model, kind } => {
                let phase = match kind {
                    IdleKind::Ready => "Ready",
                    IdleKind::Sleeping => "Sleeping",
                    IdleKind::Waiting => "Waiting",
                };
                session_title(model.as_deref(), phase)
            }
            Self::Working { model } => session_title(model.as_deref(), "Working"),
            Self::Failed { model } => session_title(model.as_deref(), "Failed"),
            Self::Exit { code } => match code {
                0 | 130 | 143 => "basalt \u{00b7} Stopped".to_owned(),
                _ => "basalt \u{00b7} Failed".to_owned(),
            },
            Self::StartFailure => "basalt \u{00b7} Failed".to_owned(),
        }
    }

    pub fn message(&self) -> String {
        match self {
            Self::PickerIdle => "Choose a configuration".to_owned(),
            Self::ValidationWorking => "Validating configuration".to_owned(),
            Self::ValidationValid => "Configuration valid".to_owned(),
            Self::ValidationInvalid => "Configuration invalid".to_owned(),
            Self::ValidationUnavailable => "Validation unavailable".to_owned(),
            Self::Starting { serving } => format!("Starting Basalt \u{00b7} {serving}"),
            Self::Loading { model, percent } => match (visible_model(model.as_deref()), percent) {
                (Some(model), Some(percent)) => format!("Loading {model} \u{00b7} {percent}%"),
                (Some(model), None) => format!("Loading {model}"),
                (None, Some(percent)) => format!("Loading \u{00b7} {percent}%"),
                (None, None) => "Loading".to_owned(),
            },
            Self::Unloading { .. } => "Unloading model".to_owned(),
            Self::Queue { active, queued, .. } => queue_summary(*active, *queued),
            Self::Prefill { .. } => "Processing prompt".to_owned(),
            Self::Generating { speed, .. } => match speed {
                Some(speed) => format!("Generating \u{00b7} {speed} tok/s"),
                None => "Generating".to_owned(),
            },
            Self::Idle { model, kind } => match kind {
                IdleKind::Ready => match visible_model(model.as_deref()) {
                    Some(model) => format!("{model} ready"),
                    None => "Waiting for requests".to_owned(),
                },
                IdleKind::Sleeping => "Model sleeping".to_owned(),
                IdleKind::Waiting => "Waiting for requests".to_owned(),
            },
            Self::Working { .. } => "Working".to_owned(),
            Self::Failed { .. } => "Model failed".to_owned(),
            Self::Exit { code } => match code {
                0 => "The server stopped".to_owned(),
                130 => "Stopped (Ctrl+C)".to_owned(),
                143 => "Stopped (SIGTERM)".to_owned(),
                other => format!("Server exited with code {other}"),
            },
            Self::StartFailure => "Failed to start server".to_owned(),
        }
    }
}

pub fn start_serving_report(host: Option<&str>, port: u16) -> TerminalReport {
    TerminalReport::starting(serving_message(host, port))
}

pub fn start_serving_inherited_report(fd: &str) -> TerminalReport {
    TerminalReport::starting(serving_inherited_message(fd))
}

fn concurrency_report(metrics: Option<&Metrics>, model: &Option<String>) -> Option<TerminalReport> {
    let live = &metrics?.live;
    let active = live.slots.as_ref().and_then(|slots| slots.active);
    let queued = live.queued;
    let concurrent =
        active.is_some_and(|active| active > 1) || queued.is_some_and(|queued| queued > 0);
    if !concurrent {
        return None;
    }
    Some(TerminalReport::Queue {
        model: model.clone(),
        active,
        queued,
    })
}

fn live_decode_speed(metrics: Option<&Metrics>) -> Option<u64> {
    let metrics = metrics?;
    let [decode, _] = metrics.rates();
    if !decode.live {
        return None;
    }
    let value = decode.value?;
    (value.is_finite() && value >= 0.0).then(|| value.round().clamp(0.0, u64::MAX as f64) as u64)
}

fn report_model(
    snapshot: &Snapshot,
    resolved: &status::Resolved<'_>,
    phase: Phase,
    metrics: Option<&Metrics>,
) -> Option<String> {
    if !matches!(
        phase,
        Phase::Prefill | Phase::Decode | Phase::Ready | Phase::Idle | Phase::Empty
    ) {
        return resolved.model_id.map(str::to_owned);
    }
    if let Some(metrics) = metrics
        && !metrics.live.models.is_empty()
    {
        let active: Vec<&str> = metrics
            .live
            .models
            .iter()
            .filter(|run| {
                matches!(
                    run.state.as_deref(),
                    Some("reading" | "generating" | "loading")
                )
            })
            .map(|run| run.model.as_str())
            .filter(|model| !model.is_empty())
            .collect();
        if active.len() == 1 {
            return Some(active[0].to_owned());
        }
        if active.len() > 1 {
            return None;
        }
        if metrics.live.models.len() > 1 {
            return None;
        }
        if let Some(run) = metrics.live.models.first()
            && !run.model.is_empty()
        {
            return Some(run.model.clone());
        }
    }
    if matches!(phase, Phase::Ready | Phase::Idle | Phase::Empty) {
        let loaded_bases = snapshot
            .models
            .as_deref()
            .unwrap_or_default()
            .iter()
            .filter(|model| model.parent_model().is_none() && model.raw_loaded())
            .count();
        if loaded_bases > 1 {
            return None;
        }
    }
    resolved.model_id.map(str::to_owned)
}

/// Computes the terminal presentation for one session sample. `None` means the
/// activity is unknown: keep the previous report unchanged.
pub fn session_report(
    snapshot: &Snapshot,
    preview: &ConfigPreview,
    log_progress: Option<&str>,
    ready: bool,
    pending: Option<&PendingCommand>,
    tracker: &mut PhaseTracker,
    startup: &TerminalReport,
) -> Option<TerminalReport> {
    let resolved = status::resolve(snapshot, preview, log_progress, ready, pending);
    let metrics = status::active_metrics(
        snapshot.metrics.as_ref(),
        resolved.model_id,
        snapshot.unauthorized,
    );
    let unloading_pending = pending.filter(|pending| pending.action == Action::Unload);
    let phase = tracker.next(PhaseInput {
        health: resolved.health,
        metrics,
        progress: resolved.progress,
        ready: resolved.ready,
        unauthorized: snapshot.unauthorized,
        loading: resolved.loading,
        unloading: resolved.unloading || unloading_pending.is_some(),
        asleep: resolved.asleep,
        failed: resolved.failed,
    });
    let model = report_model(snapshot, &resolved, phase, metrics);
    match phase {
        Phase::Starting => Some(startup.clone()),
        Phase::Loading(percent) => Some(TerminalReport::Loading {
            model,
            percent: percent.and_then(status::whole_percent),
        }),
        Phase::Unloading => Some(TerminalReport::Unloading {
            model: unloading_pending
                .map(|pending| pending.model_id.clone())
                .filter(|id| !id.is_empty())
                .or(model),
        }),
        // Session activity can outlive a metrics outage or one model failure.
        Phase::Unavailable if snapshot.unauthorized => None,
        Phase::Unavailable | Phase::Error if snapshot.busy() == Some(true) => {
            Some(TerminalReport::Working { model: None })
        }
        Phase::Unavailable => None,
        Phase::Error => Some(TerminalReport::Failed { model }),
        Phase::Prefill | Phase::Decode => {
            if let Some(report) = concurrency_report(metrics, &model) {
                return Some(report);
            }
            Some(match phase {
                Phase::Prefill => TerminalReport::Prefill { model },
                _ => TerminalReport::Generating {
                    model,
                    speed: live_decode_speed(metrics),
                },
            })
        }
        Phase::Ready | Phase::Idle | Phase::Empty => {
            if let Some(report) = concurrency_report(metrics, &model) {
                return Some(report);
            }
            match snapshot.busy() {
                Some(true) => Some(TerminalReport::Working {
                    model: model.filter(|_| metrics.is_some()),
                }),
                Some(false) => {
                    let kind = if phase == Phase::Empty {
                        if resolved.asleep || metrics.and_then(status::run_state) == Some("asleep")
                        {
                            IdleKind::Sleeping
                        } else {
                            IdleKind::Waiting
                        }
                    } else if model.is_some() {
                        IdleKind::Ready
                    } else {
                        IdleKind::Waiting
                    };
                    let model = model.filter(|_| kind != IdleKind::Waiting);
                    Some(TerminalReport::Idle { model, kind })
                }
                None => None,
            }
        }
    }
}

/// Per-session terminal-report state, reset for every new Basalt session.
pub struct SessionReportState {
    tracker: PhaseTracker,
    startup: TerminalReport,
}

impl SessionReportState {
    pub fn new(startup: TerminalReport) -> Self {
        Self {
            tracker: PhaseTracker::default(),
            startup,
        }
    }

    pub fn next(
        &mut self,
        snapshot: &Snapshot,
        preview: &ConfigPreview,
        log_progress: Option<&str>,
        ready: bool,
        pending: Option<&PendingCommand>,
    ) -> Option<TerminalReport> {
        session_report(
            snapshot,
            preview,
            log_progress,
            ready,
            pending,
            &mut self.tracker,
            &self.startup,
        )
    }
}

/// Emits OSC 2 titles and OSC 7501 status records when running inside a
/// recognized terminal host.
#[derive(Debug)]
pub struct TerminalReporter {
    enabled: bool,
    last_title: Option<String>,
    last_status: Option<EffectiveStatus>,
    last_report: Option<TerminalReport>,
    last_speed_at: Option<Instant>,
    // Set by a final report so late samples cannot replace the outcome. A
    // picker report or a new session unlocks and resets the cache.
    locked: bool,
}

impl TerminalReporter {
    pub fn new(mode: TerminalMode, env: TerminalEnv) -> Self {
        let enabled = env.emit_sequences(mode);
        Self {
            enabled,
            last_title: None,
            last_status: None,
            last_report: None,
            last_speed_at: None,
            locked: false,
        }
    }

    pub fn disabled() -> Self {
        Self {
            enabled: false,
            last_title: None,
            last_status: None,
            last_report: None,
            last_speed_at: None,
            locked: false,
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Clears the deduplication cache and final-result lock for a new session.
    pub fn begin_session(&mut self) {
        self.last_title = None;
        self.last_status = None;
        self.last_report = None;
        self.last_speed_at = None;
        self.locked = false;
    }

    /// Forces the next report to rewrite the title, for example after an
    /// external editor may have changed it.
    pub fn invalidate_title_cache(&mut self) {
        self.last_title = None;
    }

    fn emit(
        &mut self,
        writer: &mut impl Write,
        report: &TerminalReport,
        now: Instant,
        final_report: bool,
    ) {
        if !self.enabled || self.locked {
            return;
        }
        let title = sanitize_title(&report.title());
        let status = EffectiveStatus {
            state: report.state(),
            progress: report.progress().filter(|p| *p <= 100),
            msg: sanitize_message(&report.message()),
        };
        let title_changed = self.last_title.as_deref() != Some(title.as_str());
        let status_changed = self.last_status.as_ref() != Some(&status);
        if !title_changed && !status_changed {
            if final_report {
                self.locked = true;
            }
            return;
        }
        let speed_only = self
            .last_report
            .as_ref()
            .is_some_and(|previous| report.speed_only_change_from(previous));
        if speed_only {
            let due = self
                .last_speed_at
                .is_none_or(|at| now.saturating_duration_since(at) >= Duration::from_secs(1));
            if !due {
                return;
            }
        }
        if title_changed {
            let _ = writer.write_all(format_title_effective(&title).as_bytes());
        }
        if status_changed {
            let _ = writer.write_all(format_status_effective(&status).as_bytes());
        }
        let _ = writer.flush();
        self.last_title = Some(title);
        self.last_status = Some(status);
        self.last_report = Some(report.clone());
        if report.speed().is_some() {
            self.last_speed_at = Some(now);
        }
        if final_report {
            self.locked = true;
        }
    }

    pub fn write_session_report(
        &mut self,
        writer: &mut impl Write,
        report: &TerminalReport,
        now: Instant,
    ) {
        self.emit(writer, report, now, false);
    }

    pub fn write_final_report(
        &mut self,
        writer: &mut impl Write,
        report: &TerminalReport,
        now: Instant,
    ) {
        self.emit(writer, report, now, true);
    }

    /// A picker report unlocks the final outcome and replaces it with the
    /// picker's current idle or working state.
    pub fn write_picker_report(
        &mut self,
        writer: &mut impl Write,
        report: &TerminalReport,
        now: Instant,
    ) {
        self.locked = false;
        self.emit(writer, report, now, false);
    }

    pub fn write_session_report_stdout(&mut self, report: &TerminalReport) {
        let mut stdout = io::stdout();
        self.write_session_report(&mut stdout, report, Instant::now());
    }

    pub fn write_final_report_stdout(&mut self, report: &TerminalReport) {
        let mut stdout = io::stdout();
        self.write_final_report(&mut stdout, report, Instant::now());
    }

    pub fn write_picker_report_stdout(&mut self, report: &TerminalReport) {
        let mut stdout = io::stdout();
        self.write_picker_report(&mut stdout, report, Instant::now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::TerminalMode;
    use crate::telemetry::{Health, Metrics};
    use std::path::PathBuf;

    fn env(term_program: Option<&str>) -> TerminalEnv {
        TerminalEnv {
            term_program: term_program.map(str::to_owned),
            stdout_is_terminal: true,
        }
    }

    fn preview() -> ConfigPreview {
        ConfigPreview {
            path: PathBuf::from("basalt_config.test.json"),
            host: None,
            port: None,
            listen_fd: None,
            models: vec![crate::config::ModelPreview {
                model: "model.basalt".to_owned(),
                base: None,
                adapters: Vec::new(),
                alias: Some("Test model".to_owned()),
                context: None,
                quantization: None,
                devices: None,
            }],
        }
    }

    #[test]
    fn redirected_stdout_suppresses_titles_and_status_reports() {
        for host in ["rex", "Orca"] {
            for mode in [TerminalMode::Auto, TerminalMode::Always] {
                let mut redirected = env(Some(host));
                redirected.stdout_is_terminal = false;
                let mut reporter = TerminalReporter::new(mode, redirected);
                let mut out = Vec::new();
                let now = Instant::now();
                reporter.begin_session();
                reporter.write_session_report(&mut out, &start_serving_report(None, 8080), now);
                reporter.write_session_report(&mut out, &TerminalReport::PickerIdle, now);
                reporter.write_final_report(&mut out, &TerminalReport::exit(0), now);
                assert!(out.is_empty());
            }
        }
    }

    #[test]
    fn detects_supported_hosts_case_insensitively() {
        assert_eq!(
            TerminalHost::from_term_program("rex"),
            Some(TerminalHost::Rex)
        );
        assert_eq!(
            TerminalHost::from_term_program("Orca"),
            Some(TerminalHost::Orca)
        );
        assert_eq!(
            TerminalHost::from_term_program("ORCA"),
            Some(TerminalHost::Orca)
        );
        assert_eq!(TerminalHost::from_term_program("xterm-256color"), None);
        assert_eq!(TerminalHost::from_term_program(""), None);
        assert_eq!(env(Some("rex")).host(), Some(TerminalHost::Rex));
        assert_eq!(env(Some("Orca")).host(), Some(TerminalHost::Orca));
        assert_eq!(env(None).host(), None);
    }

    #[test]
    fn base64_encodes_rfc4648_and_utf8() {
        assert_eq!(encode_base64(b""), "");
        assert_eq!(encode_base64(b"f"), "Zg==");
        assert_eq!(encode_base64(b"fo"), "Zm8=");
        assert_eq!(encode_base64(b"foo"), "Zm9v");
        assert_eq!(encode_base64(b"foob"), "Zm9vYg==");
        assert_eq!(encode_base64(b"fooba"), "Zm9vYmE=");
        assert_eq!(encode_base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(
            encode_base64(b"serving on http://localhost:8080"),
            "c2VydmluZyBvbiBodHRwOi8vbG9jYWxob3N0OjgwODA="
        );
        assert_eq!(encode_base64("café".as_bytes()), "Y2Fmw6k=");
    }

    #[test]
    fn report_formatting_sanitizes_controls_and_bounds_utf8() {
        assert_eq!(
            format_title("basalt \u{00b7} ready"),
            "\x1b]2;basalt \u{00b7} ready\x07"
        );
        assert_eq!(
            format_status(ReportStatus::Working, "Loading"),
            "\x1b]7501;state=working:app=log:msg=TG9hZGluZw==\x1b\\"
        );
        assert_eq!(
            format_status_progress(ReportStatus::Working, Some(42), "Loading"),
            "\x1b]7501;state=working:app=log:progress=42:msg=TG9hZGluZw==\x1b\\"
        );
        assert_eq!(
            format_status_progress(ReportStatus::Working, Some(101), "Loading"),
            "\x1b]7501;state=working:app=log:msg=TG9hZGluZw==\x1b\\"
        );

        let injected = "A\x1b]2;bad\x07B\u{0085}C\u{007f}D";
        assert_eq!(strip_controls(injected), "A]2;badBCD");
        assert_eq!(sanitize_title(injected), "A]2;badBCD");
        assert_eq!(format_title(injected), "\x1b]2;A]2;badBCD\x07");
        let status = format_status(ReportStatus::Working, injected);
        assert!(!status.contains('\x1b') || status.matches('\x1b').count() == 2);
        assert!(!status.contains('\u{0007}'));
        let body = status
            .strip_prefix("\x1b]7501;")
            .and_then(|s| s.strip_suffix("\x1b\\"))
            .unwrap();
        let msg = body.split(":msg=").nth(1).unwrap();
        assert_eq!(decode_base64(msg).as_deref(), Some("A]2;badBCD"));

        // Long Unicode stays valid UTF-8 and within the protocol limits.
        let long = "é".repeat(3000);
        let message = sanitize_message(&long);
        assert!(message.len() <= MSG_MAX_DECODED);
        assert!(message.is_char_boundary(message.len()));
        let encoded = encode_base64(message.as_bytes());
        assert!(encoded.len() <= MSG_MAX_ENCODED);
        let sequence = format_status(ReportStatus::Working, &long);
        assert!(sequence.len() <= OSC_MAX_BYTES);

        let long_title = "é".repeat(1000);
        let title = sanitize_title(&long_title);
        assert!(title.len() <= TITLE_MAX_BYTES);
        assert!(title.len().is_multiple_of(2));
    }

    fn decode_base64(input: &str) -> Option<String> {
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let bytes = input.as_bytes();
        if !bytes.len().is_multiple_of(4) {
            return None;
        }
        let mut out = Vec::new();
        for chunk in bytes.chunks(4) {
            let mut values = [0u32; 4];
            for (i, byte) in chunk.iter().enumerate() {
                values[i] = match byte {
                    b'=' => 0,
                    _ => table_index(TABLE, *byte)? as u32,
                };
            }
            let triple = (values[0] << 18) | (values[1] << 12) | (values[2] << 6) | values[3];
            out.push((triple >> 16) as u8);
            if chunk[2] != b'=' {
                out.push((triple >> 8) as u8);
            }
            if chunk[3] != b'=' {
                out.push(triple as u8);
            }
        }
        String::from_utf8(out).ok()
    }

    fn table_index(table: &[u8; 64], byte: u8) -> Option<usize> {
        table.iter().position(|candidate| *candidate == byte)
    }

    #[test]
    fn osc_formatting_and_deduplication() {
        let mut reporter = TerminalReporter::new(TerminalMode::Auto, env(Some("rex")));
        let mut out = Vec::new();
        let now = Instant::now();
        reporter.write_picker_report(&mut out, &TerminalReport::PickerIdle, now);
        reporter.write_picker_report(&mut out, &TerminalReport::PickerIdle, now);
        let expected = format!(
            "{}{}",
            format_title("bexe \u{00b7} Choose a configuration"),
            format_status(ReportStatus::Idle, "Choose a configuration")
        );
        assert_eq!(String::from_utf8(out.clone()).unwrap(), expected);

        // Invalidating the title cache restores only the title after an editor.
        out.clear();
        reporter.invalidate_title_cache();
        reporter.write_picker_report(&mut out, &TerminalReport::PickerIdle, now);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            format_title("bexe \u{00b7} Choose a configuration")
        );
    }

    #[test]
    fn both_hosts_receive_identical_reports_and_gating() {
        let sequence_for = |term: &str| {
            let mut reporter = TerminalReporter::new(TerminalMode::Auto, env(Some(term)));
            let mut out = Vec::new();
            let now = Instant::now();
            reporter.begin_session();
            reporter.write_session_report(&mut out, &start_serving_report(None, 8080), now);
            reporter.write_final_report(&mut out, &TerminalReport::exit(0), now);
            out
        };
        let rex = sequence_for("rex");
        assert_eq!(rex, sequence_for("Orca"));
        let text = String::from_utf8(rex).unwrap();
        assert!(text.contains("\x1b]7501;state=working:app=log:msg="));
        assert!(text.contains("\x1b]7501;state=done:app=log:msg="));
        assert!(text.contains(&format_status(
            ReportStatus::Working,
            "Starting Basalt \u{00b7} serving on http://localhost:8080"
        )));
    }

    #[test]
    fn gating_never_emits_outside_supported_hosts_or_when_disabled() {
        for (mode, env) in [
            (TerminalMode::Auto, env(None)),
            (TerminalMode::Auto, env(Some("xterm-256color"))),
            (TerminalMode::Always, env(None)),
            (TerminalMode::Never, env(Some("rex"))),
            (TerminalMode::Never, env(Some("Orca"))),
        ] {
            let mut reporter = TerminalReporter::new(mode, env);
            assert!(!reporter.is_enabled());
            let mut out = Vec::new();
            let now = Instant::now();
            reporter.begin_session();
            reporter.write_session_report(&mut out, &start_serving_report(None, 8080), now);
            reporter.write_picker_report(&mut out, &TerminalReport::PickerIdle, now);
            reporter.write_final_report(&mut out, &TerminalReport::exit(0), now);
            assert!(out.is_empty());
        }
        assert!(TerminalReporter::new(TerminalMode::Auto, env(Some("rex"))).is_enabled());
        assert!(TerminalReporter::new(TerminalMode::Auto, env(Some("Orca"))).is_enabled());
        assert!(TerminalReporter::new(TerminalMode::Always, env(Some("rex"))).is_enabled());
        assert!(TerminalReporter::new(TerminalMode::Always, env(Some("Orca"))).is_enabled());
    }

    fn snapshot(health: Option<Health>, metrics: Option<Metrics>) -> Snapshot {
        Snapshot {
            health,
            metrics,
            models: None,
            unauthorized: false,
        }
    }

    fn decode_and_assert_reports(out: &[u8]) -> Vec<(ReportStatus, Option<u8>, String)> {
        let text = String::from_utf8_lossy(out);
        let mut reports = Vec::new();
        for chunk in text.split("\x1b]7501;").skip(1) {
            let body = chunk
                .strip_suffix("\x1b\\")
                .unwrap_or_else(|| chunk.split('\x1b').next().unwrap());
            let mut state = None;
            let mut progress = None;
            let mut msg = None;
            for pair in body.split(':') {
                let (key, value) = pair.split_once('=').unwrap();
                match key {
                    "state" => {
                        state = Some(match value {
                            "working" => ReportStatus::Working,
                            "done" => ReportStatus::Done,
                            "idle" => ReportStatus::Idle,
                            "error" => ReportStatus::Error,
                            other => panic!("unexpected state {other}"),
                        });
                    }
                    "progress" => progress = Some(value.parse::<u8>().unwrap()),
                    "msg" => msg = decode_base64(value),
                    _ => {}
                }
            }
            assert!(body.contains("app=log"));
            reports.push((state.unwrap(), progress, msg.unwrap()));
        }
        reports
    }

    #[test]
    fn loading_progress_precedence_truncation_and_removal() {
        let preview = preview();
        let startup = start_serving_report(None, 8080);
        let mut state = SessionReportState::new(startup.clone());
        let mut reporter = TerminalReporter::new(TerminalMode::Auto, env(Some("rex")));
        reporter.begin_session();
        let mut out = Vec::new();
        let t0 = Instant::now();
        // Log progress before the ready signal.
        let report = state
            .next(
                &snapshot(None, None),
                &preview,
                Some("[server] loading model weights 0.0%"),
                false,
                None,
            )
            .unwrap();
        assert_eq!(report.progress(), Some(0));
        reporter.write_session_report(&mut out, &report, t0);

        // Health percent wins over metrics and logs.
        let report = state
            .next(
                &snapshot(
                    Some(Health {
                        loading: true,
                        percent: Some(42.9),
                        ..Default::default()
                    }),
                    Some(serde_json::from_str(r#"{"live":{"load":{"percent":10}}}"#).unwrap()),
                ),
                &preview,
                Some("[server] loading model weights 30%"),
                true,
                None,
            )
            .unwrap();
        assert_eq!(report.progress(), Some(42));
        reporter.write_session_report(&mut out, &report, t0);

        // Metrics replaces a missing health percent.
        let report = state
            .next(
                &snapshot(
                    Some(Health {
                        loading: true,
                        percent: None,
                        ..Default::default()
                    }),
                    Some(serde_json::from_str(r#"{"live":{"load":{"percent":55.9}}}"#).unwrap()),
                ),
                &preview,
                Some("[server] loading model weights 30%"),
                true,
                None,
            )
            .unwrap();
        assert_eq!(report.progress(), Some(55));

        // Invalid percent falls back to the current log line.
        let report = state
            .next(
                &snapshot(
                    Some(Health {
                        loading: true,
                        percent: Some(f64::NAN),
                        ..Default::default()
                    }),
                    Some(serde_json::from_str(r#"{"live":{"load":{"percent":101}}}"#).unwrap()),
                ),
                &preview,
                Some("[server] loading model weights 30%"),
                true,
                None,
            )
            .unwrap();
        assert_eq!(report.progress(), Some(30));

        // New loading sample without any valid percent removes progress.
        let report = state
            .next(
                &snapshot(
                    Some(Health {
                        loading: true,
                        percent: None,
                        ..Default::default()
                    }),
                    Some(serde_json::from_str(r#"{"live":{"load":{}}}"#).unwrap()),
                ),
                &preview,
                None,
                true,
                None,
            )
            .unwrap();
        assert_eq!(report.progress(), None);
        reporter.write_session_report(&mut out, &report, t0);

        // A new load and a switch straight to generation both clear progress.
        let report = state
            .next(
                &snapshot(
                    Some(Health {
                        loading: true,
                        percent: Some(12.0),
                        ..Default::default()
                    }),
                    None,
                ),
                &preview,
                None,
                true,
                None,
            )
            .unwrap();
        assert_eq!(report.progress(), Some(12));
        reporter.write_session_report(&mut out, &report, t0);
        let report = state
            .next(
                &snapshot(
                    Some(Health {
                        loaded: true,
                        model: Some("Qwen4-35B".to_owned()),
                        ..Default::default()
                    }),
                    Some(
                        serde_json::from_str(
                            r#"{"engine":{"model":"Qwen4-35B"},"live":{"state":"generating","tok_s":125}}"#,
                        )
                        .unwrap(),
                    ),
                ),
                &preview,
                None,
                true,
                None,
            )
            .unwrap();
        assert_eq!(report.progress(), None);
        assert!(report.message().contains("125 tok/s"));
        reporter.write_session_report(&mut out, &report, t0);

        let reports = decode_and_assert_reports(&out);
        assert!(reports.iter().any(|(_, p, _)| *p == Some(42)));
        let last = reports.last().unwrap();
        assert_eq!(last.1, None);
        assert_eq!(last.0, ReportStatus::Working);
        assert!(last.2.contains("125 tok/s"));
    }

    #[test]
    fn loading_reaches_100_restarts_and_clears_progress_on_generation() {
        let preview = preview();
        let startup = start_serving_report(None, 8080);
        let mut state = SessionReportState::new(startup);
        let mut reporter = TerminalReporter::new(TerminalMode::Auto, env(Some("rex")));
        reporter.begin_session();
        let t0 = Instant::now();
        let mut out = Vec::new();
        for (percent, expected) in [(100.0, Some(100)), (100.0, Some(100)), (5.0, Some(5))] {
            let report = state
                .next(
                    &snapshot(
                        Some(Health {
                            loading: true,
                            percent: Some(percent),
                            ..Default::default()
                        }),
                        None,
                    ),
                    &preview,
                    None,
                    true,
                    None,
                )
                .unwrap();
            assert_eq!(report.progress(), expected);
            reporter.write_session_report(&mut out, &report, t0);
        }
        let report = state
            .next(
                &snapshot(
                    Some(Health {
                        loaded: true,
                        model: Some("Qwen4-35B".to_owned()),
                        ..Default::default()
                    }),
                    Some(
                        serde_json::from_str(
                            r#"{"engine":{"model":"Qwen4-35B"},"live":{"state":"generating"}}"#,
                        )
                        .unwrap(),
                    ),
                ),
                &preview,
                None,
                true,
                None,
            )
            .unwrap();
        assert_eq!(report.progress(), None);
        reporter.write_session_report(&mut out, &report, t0);
        let reports = decode_and_assert_reports(&out);
        assert!(
            reports
                .iter()
                .any(|(_, progress, _)| *progress == Some(100))
        );
        let last = reports.last().unwrap();
        assert_eq!(last.1, None);
        assert_eq!(last.0, ReportStatus::Working);
        assert!(last.2.starts_with("Generating"));
    }

    #[test]
    fn ambiguous_active_model_uses_a_generic_title() {
        let mut preview = preview();
        preview.models.push(crate::config::ModelPreview {
            model: "other.basalt".to_owned(),
            base: None,
            adapters: Vec::new(),
            alias: Some("Other model".to_owned()),
            context: None,
            quantization: None,
            devices: None,
        });
        let metrics: Metrics = serde_json::from_str(
            r#"{"engine":{"model":"Test model"},"live":{"state":"generating","slots":{"active":1},"models":[{"model":"Test model","state":"generating"},{"model":"Other model","state":"reading"}]}}"#,
        )
        .unwrap();
        let health = Health {
            loaded: true,
            model: Some("Test model".to_owned()),
            ..Default::default()
        };
        let mut state = SessionReportState::new(start_serving_report(None, 8080));
        let report = state
            .next(
                &snapshot(Some(health), Some(metrics)),
                &preview,
                None,
                true,
                None,
            )
            .unwrap();
        assert_eq!(report.title(), "basalt \u{00b7} Generating");
        assert_eq!(report.message(), "Generating");
        assert_eq!(report.speed(), None);
    }

    #[test]
    fn phases_prefer_queue_and_drop_previous_speed() {
        let preview = preview();
        let startup = start_serving_report(None, 8080);
        let mut state = SessionReportState::new(startup);
        let health = Health {
            loaded: true,
            model: Some("Qwen4-35B".to_owned()),
            ..Default::default()
        };
        let reading: Metrics = serde_json::from_str(
            r#"{"engine":{"model":"Qwen4-35B"},"live":{"state":"reading","prefill_tok_s_mean":500,"tok_s":10}}"#,
        )
        .unwrap();
        let report = state
            .next(
                &snapshot(Some(health.clone()), Some(reading)),
                &preview,
                None,
                true,
                None,
            )
            .unwrap();
        assert_eq!(report.message(), "Processing prompt");
        assert_eq!(report.state(), ReportStatus::Working);

        let generating: Metrics = serde_json::from_str(
            r#"{"engine":{"model":"Qwen4-35B"},"live":{"state":"generating","tok_s":125},"requests":[{"decode_tok_s":500}]}"#,
        )
        .unwrap();
        let report = state
            .next(
                &snapshot(Some(health.clone()), Some(generating)),
                &preview,
                None,
                true,
                None,
            )
            .unwrap();
        assert_eq!(report.message(), "Generating \u{00b7} 125 tok/s");
        assert_eq!(
            report.title(),
            "basalt \u{00b7} Qwen4-35B \u{00b7} 125 tok/s"
        );

        // Queue/concurrency takes precedence over generation.
        let queued: Metrics = serde_json::from_str(
            r#"{"engine":{"model":"Qwen4-35B"},"live":{"state":"generating","tok_s":125,"slots":{"active":2},"queued":3}}"#,
        )
        .unwrap();
        let report = state
            .next(
                &snapshot(Some(health.clone()), Some(queued)),
                &preview,
                None,
                true,
                None,
            )
            .unwrap();
        assert_eq!(report.message(), "2 active \u{00b7} 3 queued");
        assert_eq!(report.progress(), None);

        // Idle with a previous request rate still shows inactivity and no speed.
        let idle: Metrics = serde_json::from_str(
            r#"{"engine":{"model":"Qwen4-35B"},"live":{"state":"idle"},"requests":[{"decode_tok_s":500}]}"#,
        )
        .unwrap();
        let report = state
            .next(
                &snapshot(Some(health.clone()), Some(idle)),
                &preview,
                None,
                true,
                None,
            )
            .unwrap();
        assert_eq!(report.message(), "Qwen4-35B ready");
        assert_eq!(report.speed(), None);

        // Any pending unload command reports unloading, even for another model.
        let pending = PendingCommand {
            request_id: 1,
            model_id: "Other model".to_owned(),
            action: Action::Unload,
        };
        let idle_unloading: Metrics =
            serde_json::from_str(r#"{"engine":{"model":"Qwen4-35B"},"live":{"state":"idle"}}"#)
                .unwrap();
        let report = state
            .next(
                &snapshot(Some(health.clone()), Some(idle_unloading)),
                &preview,
                None,
                true,
                Some(&pending),
            )
            .unwrap();
        assert_eq!(report.message(), "Unloading model");
        assert_eq!(
            report.title(),
            "basalt \u{00b7} Other model \u{00b7} Unloading"
        );

        // Generating without a live counter neither invents nor reuses a speed.
        let generating_missing: Metrics = serde_json::from_str(
            r#"{"engine":{"model":"Qwen4-35B"},"live":{"state":"generating"},"requests":[{"decode_tok_s":500}]}"#,
        )
        .unwrap();
        let report = state
            .next(
                &snapshot(Some(health.clone()), Some(generating_missing)),
                &preview,
                None,
                true,
                None,
            )
            .unwrap();
        assert_eq!(report.message(), "Generating");
        assert_eq!(report.speed(), None);
    }

    #[test]
    fn model_activity_overrides_idle_when_metrics_drop() {
        let preview = preview();
        let mut state = SessionReportState::new(start_serving_report(None, 8080));
        let health = Health {
            loaded: true,
            model: Some("A".into()),
            ..Default::default()
        };
        let idle = serde_json::from_str(r#"{"live":{"state":"idle"}}"#).unwrap();
        let mut sample = snapshot(Some(health), Some(idle));
        let report = state.next(&sample, &preview, None, true, None).unwrap();
        assert_eq!(report.state(), ReportStatus::Idle);

        sample.metrics = None;
        for counters in [r#"[{"id":"B","running":1}]"#, r#"[{"id":"B","queued":1}]"#] {
            sample.models = Some(serde_json::from_str(counters).unwrap());
            let report = state.next(&sample, &preview, None, true, None).unwrap();
            assert_eq!(report.state(), ReportStatus::Working);
            assert!(!report.title().contains(" · A · "));
        }
        sample.unauthorized = true;
        assert!(state.next(&sample, &preview, None, true, None).is_none());
    }

    #[test]
    fn sleeping_partial_and_lost_telemetry_keep_or_restore_state() {
        let preview = preview();
        let startup = start_serving_report(None, 8080);
        let mut state = SessionReportState::new(startup);
        let health = Health {
            loaded: true,
            model: Some("Qwen4-35B".to_owned()),
            ..Default::default()
        };
        let generating: Metrics = serde_json::from_str(
            r#"{"engine":{"model":"Qwen4-35B"},"live":{"state":"generating","tok_s":125}}"#,
        )
        .unwrap();
        let report = state
            .next(
                &snapshot(Some(health.clone()), Some(generating)),
                &preview,
                None,
                true,
                None,
            )
            .unwrap();
        assert!(report.message().contains("125 tok/s"));

        // Metrics loss is unknown activity: keep the previous report.
        assert!(
            state
                .next(
                    &snapshot(Some(health.clone()), None),
                    &preview,
                    None,
                    true,
                    None
                )
                .is_none()
        );
        // Partial live data with no state and no counters is also unknown.
        let partial: Metrics =
            serde_json::from_str(r#"{"engine":{"model":"Qwen4-35B"},"live":{}}"#).unwrap();
        assert!(
            state
                .next(
                    &snapshot(Some(health.clone()), Some(partial)),
                    &preview,
                    None,
                    true,
                    None
                )
                .is_none()
        );
        // Unauthorized metrics do not become idle or an auth error.
        let mut unauthorized = snapshot(Some(health.clone()), None);
        unauthorized.unauthorized = true;
        assert!(
            state
                .next(&unauthorized, &preview, None, true, None)
                .is_none()
        );

        let sleeping: Metrics =
            serde_json::from_str(r#"{"engine":{"model":"Qwen4-35B"},"live":{"state":"asleep"}}"#)
                .unwrap();
        let report = state
            .next(
                &snapshot(Some(health.clone()), Some(sleeping)),
                &preview,
                None,
                true,
                None,
            )
            .unwrap();
        assert_eq!(report.message(), "Model sleeping");
        assert_eq!(report.state(), ReportStatus::Idle);

        let unloaded = Health {
            loaded: false,
            model: Some("Qwen4-35B".to_owned()),
            ..Default::default()
        };
        let unloaded_metrics: Metrics =
            serde_json::from_str(r#"{"engine":{"model":"Qwen4-35B"},"live":{"state":"unloaded"}}"#)
                .unwrap();
        let report = state
            .next(
                &snapshot(Some(unloaded), Some(unloaded_metrics)),
                &preview,
                None,
                true,
                None,
            )
            .unwrap();
        assert_eq!(report.message(), "Waiting for requests");
        assert_eq!(report.title(), "basalt · Waiting");

        // Recovery after telemetry loss emits the fresh state.
        let idle: Metrics =
            serde_json::from_str(r#"{"engine":{"model":"Qwen4-35B"},"live":{"state":"idle"}}"#)
                .unwrap();
        let report = state
            .next(
                &snapshot(Some(health), Some(idle)),
                &preview,
                None,
                true,
                None,
            )
            .unwrap();
        assert_eq!(report.message(), "Qwen4-35B ready");
    }

    #[test]
    fn speed_changes_are_rate_limited_and_final_reports_lock() {
        let mut reporter = TerminalReporter::new(TerminalMode::Auto, env(Some("rex")));
        let t0 = Instant::now();
        let mut out = Vec::new();
        reporter.begin_session();
        let report = |speed| TerminalReport::Generating {
            model: Some("Qwen4-35B".to_owned()),
            speed: Some(speed),
        };
        reporter.write_session_report(&mut out, &report(100), t0);
        let first = out.len();
        assert!(first > 0);
        reporter.write_session_report(&mut out, &report(120), t0 + Duration::from_millis(500));
        assert_eq!(
            out.len(),
            first,
            "speed-only change within one second is held"
        );
        reporter.write_session_report(&mut out, &report(120), t0 + Duration::from_secs(1));
        assert!(out.len() > first);
        let second = out.len();
        // Phase change is immediate, even inside the speed window.
        reporter.write_session_report(
            &mut out,
            &TerminalReport::Prefill {
                model: Some("Qwen4-35B".to_owned()),
            },
            t0 + Duration::from_millis(1100),
        );
        assert!(out.len() > second);

        let before_final = out.len();
        reporter.write_final_report(
            &mut out,
            &TerminalReport::exit(0),
            t0 + Duration::from_millis(1200),
        );
        assert!(out.len() > before_final);
        let final_len = out.len();
        // Late samples after the final outcome are ignored.
        reporter.write_session_report(
            &mut out,
            &TerminalReport::Loading {
                model: Some("Qwen4-35B".to_owned()),
                percent: Some(42),
            },
            t0 + Duration::from_millis(1300),
        );
        reporter.write_final_report(
            &mut out,
            &TerminalReport::exit(1),
            t0 + Duration::from_millis(1400),
        );
        assert_eq!(out.len(), final_len);
        // A picker report unlocks and replaces the final result.
        reporter.write_picker_report(
            &mut out,
            &TerminalReport::PickerIdle,
            t0 + Duration::from_millis(1500),
        );
        assert!(out.len() > final_len);
    }

    #[test]
    fn exit_maps_codes_and_start_failure_has_no_raw_error() {
        for (code, state, msg) in [
            (0, ReportStatus::Done, "The server stopped"),
            (130, ReportStatus::Idle, "Stopped (Ctrl+C)"),
            (143, ReportStatus::Idle, "Stopped (SIGTERM)"),
            (7, ReportStatus::Error, "Server exited with code 7"),
        ] {
            let report = TerminalReport::exit(code);
            assert_eq!(report.state(), state);
            assert_eq!(report.message(), msg);
        }
        let failure = TerminalReport::start_failure();
        assert_eq!(failure.state(), ReportStatus::Error);
        assert_eq!(failure.message(), "Failed to start server");
        assert!(!failure.title().contains("boom"));
    }

    #[test]
    fn serving_message_formats_hosts() {
        assert_eq!(
            serving_message(None, 8080),
            "serving on http://localhost:8080"
        );
        assert_eq!(
            serving_message(Some("0.0.0.0"), 9000),
            "serving on http://localhost:9000"
        );
        assert_eq!(
            serving_message(Some("10.0.0.5"), 8080),
            "serving on http://10.0.0.5:8080"
        );
        assert_eq!(
            serving_message(Some("::1"), 8080),
            "serving on http://[::1]:8080"
        );
        assert_eq!(
            serving_message(Some("[::1]"), 8080),
            "serving on http://[::1]:8080"
        );
    }

    #[test]
    fn control_only_model_is_omitted() {
        let model = Some("\x1b\x07\u{009b}".to_owned());
        let ready = TerminalReport::Idle {
            model: model.clone(),
            kind: IdleKind::Ready,
        };
        assert_eq!(ready.title(), "basalt · Ready");
        assert_eq!(ready.message(), "Waiting for requests");
        let load = TerminalReport::Loading {
            model,
            percent: Some(42),
        };
        assert_eq!(load.message(), "Loading · 42%");
    }

    #[test]
    fn ready_without_metrics_does_not_identify_the_busy_model() {
        let mut state = SessionReportState::new(start_serving_report(None, 8080));
        let p = preview();
        state.next(&Snapshot::default(), &p, None, false, None);
        let mut sample = snapshot(
            Some(Health {
                loaded: true,
                model: Some("A".into()),
                ..Default::default()
            }),
            None,
        );
        sample.models = Some(serde_json::from_str(r#"[{"id":"B","running":1}]"#).unwrap());
        for _ in 0..2 {
            assert_eq!(
                state.next(&sample, &p, None, true, None).unwrap().title(),
                "basalt · Working"
            );
        }
    }

    #[test]
    fn model_operations_override_stale_failure() {
        let mut state = SessionReportState::new(start_serving_report(None, 8080));
        let mut sample = snapshot(
            Some(Health {
                model: Some("A".into()),
                ..Default::default()
            }),
            None,
        );
        sample.models =
            Some(serde_json::from_str(r#"[{"id":"A","status":{"value":"failed"}}]"#).unwrap());
        let pending = PendingCommand {
            request_id: 1,
            model_id: "B".into(),
            action: Action::Unload,
        };
        let p = preview();
        assert_eq!(
            state.next(&sample, &p, None, true, Some(&pending)),
            Some(TerminalReport::Unloading {
                model: Some("B".into())
            })
        );
        let health = sample.health.as_mut().unwrap();
        health.loading = true;
        health.percent = Some(42.5);
        assert_eq!(
            state.next(&sample, &p, None, true, None),
            Some(TerminalReport::Loading {
                model: Some("A".into()),
                percent: Some(42)
            })
        );
        sample.unauthorized = true;
        assert!(state.next(&sample, &p, None, true, None).is_none());
    }

    #[test]
    fn failed_model_does_not_mask_another_models_activity() {
        let mut sample = snapshot(
            Some(Health {
                model: Some("A".into()),
                ..Default::default()
            }),
            None,
        );
        sample.models = Some(
            serde_json::from_str(
                r#"[{"id":"A","status":{"value":"failed"}},{"id":"B","running":1}]"#,
            )
            .unwrap(),
        );
        let mut state = SessionReportState::new(start_serving_report(None, 8080));
        let report = state.next(&sample, &preview(), None, true, None).unwrap();
        assert_eq!(report.state(), ReportStatus::Working);
        assert_eq!(report.title(), "basalt · Working");

        sample.models.as_mut().unwrap()[1].running = Some(0);
        let report = state.next(&sample, &preview(), None, true, None).unwrap();
        assert_eq!(report.state(), ReportStatus::Error);
    }
}
