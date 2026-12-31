//! Terminal integration: OSC 2 titles and OSC 7501 Program Status Protocol
//! reports in the current terminal.
//!
//! Supported hosts are detected from `TERM_PROGRAM`. Rex and Orca parse the
//! same wire format, so one reporter serves both.

use crate::config::{ConfigPreview, TerminalMode};
use crate::models::PendingCommand;
use crate::status::PhaseTracker;
use crate::telemetry::Snapshot;
use crate::validate::ValidationStatus;
mod summary;
use std::io::{self, IsTerminal, Write};
use std::time::{Duration, Instant};
use summary::summarize_session;

pub const NAME: &str = "basalt";
pub const APP_ID: &str = "basalt";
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveWorkKind {
    Generating,
    Prefill,
    Working,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransitionKind {
    Loading,
    Unloading,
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

fn append_queued(base: String, queued: Option<u64>) -> String {
    match queued.filter(|&q| q > 0) {
        Some(q) => format!("{base} \u{00b7} {q} queued"),
        None => base,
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
        queued: Option<u64>,
    },
    MultiLoading {
        count: usize,
        queued: Option<u64>,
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
    MultiActive {
        count: usize,
    },
    Mixed {
        work: ActiveWorkKind,
        active_count: usize,
        transition: TransitionKind,
        target: Option<String>,
        transition_count: usize,
        percent: Option<u8>,
    },
    Idle {
        model: Option<String>,
        kind: IdleKind,
    },
    MultiReady {
        count: usize,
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
            | Self::Idle { .. }
            | Self::MultiReady { .. } => ReportStatus::Idle,
            Self::ValidationWorking
            | Self::Starting { .. }
            | Self::Loading { .. }
            | Self::MultiLoading { .. }
            | Self::Unloading { .. }
            | Self::Queue { .. }
            | Self::Prefill { .. }
            | Self::Generating { .. }
            | Self::MultiActive { .. }
            | Self::Mixed { .. }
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
            Self::Mixed {
                transition: TransitionKind::Loading,
                transition_count,
                percent,
                ..
            } if *transition_count <= 1 => *percent,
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
            Self::Loading { model, percent, .. } => {
                let phase = match percent {
                    Some(percent) => format!("Loading {percent}%"),
                    None => "Loading".to_owned(),
                };
                session_title(model.as_deref(), &phase)
            }
            Self::MultiLoading { count, .. } => format!("basalt \u{00b7} {count} models loading"),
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
            Self::MultiActive { count } => format!("basalt \u{00b7} {count} models active"),
            Self::Mixed {
                work, transition, ..
            } => {
                let left = match work {
                    ActiveWorkKind::Generating => "Generating",
                    ActiveWorkKind::Prefill => "Prefill",
                    ActiveWorkKind::Working => "Working",
                };
                let right = match transition {
                    TransitionKind::Loading => "Loading",
                    TransitionKind::Unloading => "Unloading",
                };
                format!("basalt \u{00b7} {left} + {right}")
            }
            Self::Idle { model, kind } => {
                let phase = match kind {
                    IdleKind::Ready => "Ready",
                    IdleKind::Sleeping => "Sleeping",
                    IdleKind::Waiting => "Waiting",
                };
                session_title(model.as_deref(), phase)
            }
            Self::MultiReady { count } => format!("basalt \u{00b7} {count} models \u{00b7} Ready"),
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
            Self::Loading {
                model,
                percent,
                queued,
            } => {
                let base = match (visible_model(model.as_deref()), percent) {
                    (Some(model), Some(percent)) => format!("Loading {model} \u{00b7} {percent}%"),
                    (Some(model), None) => format!("Loading {model}"),
                    (None, Some(percent)) => format!("Loading \u{00b7} {percent}%"),
                    (None, None) => "Loading".to_owned(),
                };
                append_queued(base, *queued)
            }
            Self::MultiLoading { count, queued } => {
                append_queued(format!("{count} models loading"), *queued)
            }
            Self::Unloading { .. } => "Unloading model".to_owned(),
            Self::Queue { active, queued, .. } => queue_summary(*active, *queued),
            Self::Prefill { .. } => "Processing prompt".to_owned(),
            Self::Generating { speed, .. } => match speed {
                Some(speed) => format!("Generating \u{00b7} {speed} tok/s"),
                None => "Generating".to_owned(),
            },
            Self::MultiActive { count } => format!("{count} models active"),
            Self::Mixed {
                work,
                active_count,
                transition,
                target,
                transition_count,
                percent,
            } => {
                let left = if *active_count > 1 {
                    format!("{active_count} models active")
                } else {
                    match work {
                        ActiveWorkKind::Generating => "Generating".to_owned(),
                        ActiveWorkKind::Prefill => "Processing prompt".to_owned(),
                        ActiveWorkKind::Working => "Working".to_owned(),
                    }
                };
                let right = match transition {
                    TransitionKind::Loading => {
                        if *transition_count > 1 {
                            format!("{transition_count} models loading")
                        } else {
                            match (visible_model(target.as_deref()), percent) {
                                (Some(model), Some(percent)) => {
                                    format!("Loading {model} {percent}%")
                                }
                                (Some(model), None) => format!("Loading {model}"),
                                (None, Some(percent)) => format!("Loading {percent}%"),
                                (None, None) => "Loading".to_owned(),
                            }
                        }
                    }
                    TransitionKind::Unloading => {
                        if *transition_count > 1 {
                            format!("{transition_count} models unloading")
                        } else {
                            match visible_model(target.as_deref()) {
                                Some(model) => format!("Unloading {model}"),
                                None => "Unloading model".to_owned(),
                            }
                        }
                    }
                };
                format!("{left} \u{00b7} {right}")
            }
            Self::Idle { model, kind } => match kind {
                IdleKind::Ready => match visible_model(model.as_deref()) {
                    Some(model) => format!("{model} ready"),
                    None => "Waiting for requests".to_owned(),
                },
                IdleKind::Sleeping => "Model sleeping".to_owned(),
                IdleKind::Waiting => "Waiting for requests".to_owned(),
            },
            Self::MultiReady { count } => format!("{count} models ready"),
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
    summarize_session(
        snapshot,
        preview,
        log_progress,
        ready,
        pending,
        tracker.observe_health(snapshot.health.is_some()),
        startup,
    )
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
mod tests;

#[cfg(test)]
mod counts_tests;
#[cfg(test)]
mod health_tests;
#[cfg(test)]
mod queue_tests;
