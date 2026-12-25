//! Terminal integration: OSC 2 titles and OSC 7501 Program Status Protocol
//! reports in the current terminal.
//!
//! Supported hosts are detected from `TERM_PROGRAM`. Rex and Orca parse the
//! same wire format, so one reporter serves both.

use crate::config::TerminalMode;
use std::io::{self, IsTerminal, Write};

pub const NAME: &str = "basalt";
pub const APP_ID: &str = "log";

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

pub fn format_title(state: &str) -> String {
    format!("\x1b]2;{NAME} \u{00b7} {state}\x07")
}

pub fn format_status(state: ReportStatus, msg: &str) -> String {
    format!(
        "\x1b]7501;state={}:app={APP_ID}:msg={}\x1b\\",
        state.as_str(),
        encode_base64(msg.as_bytes())
    )
}

pub fn exit_report(code: i32) -> (String, ReportStatus, String) {
    match code {
        0 => (
            "stopped".to_owned(),
            ReportStatus::Done,
            "the server stopped".to_owned(),
        ),
        130 => (
            "stopped".to_owned(),
            ReportStatus::Idle,
            "stopped (Ctrl+C)".to_owned(),
        ),
        143 => (
            "stopped".to_owned(),
            ReportStatus::Idle,
            "stopped (SIGTERM)".to_owned(),
        ),
        other => (
            format!("failed ({other})"),
            ReportStatus::Error,
            format!("the server exited with code {other}"),
        ),
    }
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

/// Emits OSC 2 titles and OSC 7501 status records when running inside a
/// recognized terminal host.
#[derive(Debug)]
pub struct TerminalReporter {
    enabled: bool,
    last_title: Option<String>,
    ready_reported: bool,
    // None outside a running session, so late samples cannot replace exit reports.
    busy: Option<bool>,
}

impl TerminalReporter {
    pub fn new(mode: TerminalMode, env: TerminalEnv) -> Self {
        let enabled = env.emit_sequences(mode);
        Self {
            enabled,
            last_title: None,
            ready_reported: false,
            busy: None,
        }
    }

    pub fn disabled() -> Self {
        Self {
            enabled: false,
            last_title: None,
            ready_reported: false,
            busy: None,
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn write_title(&mut self, writer: &mut impl Write, state: &str) {
        if !self.enabled {
            return;
        }
        if self.last_title.as_deref() == Some(state) {
            return;
        }
        self.last_title = Some(state.to_owned());
        let _ = writer.write_all(format_title(state).as_bytes());
        let _ = writer.flush();
    }

    pub fn write_status(&self, writer: &mut impl Write, state: ReportStatus, msg: &str) {
        if !self.enabled {
            return;
        }
        let _ = writer.write_all(format_status(state, msg).as_bytes());
        let _ = writer.flush();
    }

    pub fn write_start_serving(&mut self, writer: &mut impl Write, host: Option<&str>, port: u16) {
        self.ready_reported = false;
        self.busy = Some(true);
        self.last_title = None;
        self.write_title(writer, "starting");
        let msg = serving_message(host, port);
        self.write_status(writer, ReportStatus::Working, &msg);
    }

    pub fn write_start_serving_inherited(&mut self, writer: &mut impl Write, fd: &str) {
        self.ready_reported = false;
        self.busy = Some(true);
        self.last_title = None;
        self.write_title(writer, "starting");
        let msg = serving_inherited_message(fd);
        self.write_status(writer, ReportStatus::Working, &msg);
    }

    pub fn write_mark_ready(&mut self, writer: &mut impl Write) {
        if self.ready_reported {
            return;
        }
        self.ready_reported = true;
        self.write_title(writer, "ready");
    }

    pub fn write_mark_activity(&mut self, writer: &mut impl Write, busy: bool) {
        if self.busy.is_none_or(|previous| previous == busy) {
            return;
        }
        self.busy = Some(busy);
        if busy {
            self.write_status(writer, ReportStatus::Working, "server busy");
        } else {
            self.write_status(writer, ReportStatus::Idle, "waiting for requests");
        }
    }

    pub fn write_exit(&mut self, writer: &mut impl Write, code: i32) {
        self.busy = None;
        let (title, status, msg) = exit_report(code);
        self.write_title(writer, &title);
        self.write_status(writer, status, &msg);
    }

    pub fn write_start_failure(&mut self, writer: &mut impl Write, err: &io::Error) {
        self.busy = None;
        self.write_title(writer, "failed");
        let msg = format!("failed to start server: {err}");
        self.write_status(writer, ReportStatus::Error, &msg);
    }

    pub fn start_serving(&mut self, host: Option<&str>, port: u16) {
        let mut stdout = io::stdout();
        self.write_start_serving(&mut stdout, host, port);
    }

    pub fn start_serving_inherited(&mut self, fd: &str) {
        let mut stdout = io::stdout();
        self.write_start_serving_inherited(&mut stdout, fd);
    }

    pub fn mark_ready(&mut self) {
        let mut stdout = io::stdout();
        self.write_mark_ready(&mut stdout);
    }

    pub fn mark_activity(&mut self, busy: bool) {
        self.write_mark_activity(&mut io::stdout(), busy);
    }

    pub fn report_exit(&mut self, code: i32) {
        let mut stdout = io::stdout();
        self.write_exit(&mut stdout, code);
    }

    pub fn report_start_failure(&mut self, err: &io::Error) {
        let mut stdout = io::stdout();
        self.write_start_failure(&mut stdout, err);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(term_program: Option<&str>) -> TerminalEnv {
        TerminalEnv {
            term_program: term_program.map(str::to_owned),
            stdout_is_terminal: true,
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
                reporter.write_start_serving(&mut out, None, 8080);
                reporter.write_mark_ready(&mut out);
                reporter.write_mark_activity(&mut out, false);
                reporter.write_exit(&mut out, 0);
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
    fn osc_formatting_and_deduplication() {
        assert_eq!(format_title("ready"), "\x1b]2;basalt \u{00b7} ready\x07");
        assert_eq!(
            format_status(ReportStatus::Working, "serving on http://localhost:8080"),
            "\x1b]7501;state=working:app=log:msg=c2VydmluZyBvbiBodHRwOi8vbG9jYWxob3N0OjgwODA=\x1b\\"
        );

        let mut reporter = TerminalReporter::new(TerminalMode::Auto, env(Some("rex")));
        let mut out = Vec::new();
        reporter.write_title(&mut out, "starting");
        reporter.write_title(&mut out, "starting");
        reporter.write_title(&mut out, "ready");
        reporter.write_mark_ready(&mut out);
        reporter.write_mark_ready(&mut out);
        let text = String::from_utf8(out).unwrap();
        assert_eq!(
            text,
            "\x1b]2;basalt \u{00b7} starting\x07\x1b]2;basalt \u{00b7} ready\x07"
        );
    }

    #[test]
    fn activity_only_changes_on_transitions_in_a_running_session() {
        for host in ["rex", "Orca"] {
            let mut reporter = TerminalReporter::new(TerminalMode::Auto, env(Some(host)));
            let mut out = Vec::new();
            for _ in 0..2 {
                reporter.write_start_serving(&mut out, None, 8080);
                reporter.write_mark_ready(&mut out);
                out.clear();
                for busy in [true, false, false, true, true, false] {
                    reporter.write_mark_activity(&mut out, busy);
                }
                let idle = format_status(ReportStatus::Idle, "waiting for requests");
                let working = format_status(ReportStatus::Working, "server busy");
                assert_eq!(out, format!("{idle}{working}{idle}").as_bytes());
                reporter.write_exit(&mut out, 0);
                out.clear();
                reporter.write_mark_activity(&mut out, true);
                assert!(out.is_empty());
            }
        }
    }

    #[test]
    fn both_hosts_receive_identical_reports() {
        let sequence_for = |term: &str| {
            let mut reporter = TerminalReporter::new(TerminalMode::Auto, env(Some(term)));
            let mut out = Vec::new();
            reporter.write_start_serving(&mut out, None, 8080);
            reporter.write_mark_ready(&mut out);
            reporter.write_exit(&mut out, 0);
            out
        };
        let rex = sequence_for("rex");
        assert_eq!(rex, sequence_for("Orca"));
        let text = String::from_utf8(rex).unwrap();
        assert!(text.contains("\x1b]7501;state=working:app=log:msg="));
        assert!(text.contains("\x1b]7501;state=done:app=log:msg="));
    }

    #[test]
    fn exit_report_maps_codes() {
        assert_eq!(
            exit_report(0),
            (
                "stopped".to_owned(),
                ReportStatus::Done,
                "the server stopped".to_owned()
            )
        );
        assert_eq!(
            exit_report(130),
            (
                "stopped".to_owned(),
                ReportStatus::Idle,
                "stopped (Ctrl+C)".to_owned()
            )
        );
        assert_eq!(
            exit_report(143),
            (
                "stopped".to_owned(),
                ReportStatus::Idle,
                "stopped (SIGTERM)".to_owned()
            )
        );
        assert_eq!(
            exit_report(7),
            (
                "failed (7)".to_owned(),
                ReportStatus::Error,
                "the server exited with code 7".to_owned()
            )
        );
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
            serving_message(Some("127.0.0.1"), 8081),
            "serving on http://localhost:8081"
        );
        assert_eq!(
            serving_message(Some("localhost"), 8082),
            "serving on http://localhost:8082"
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
    fn write_start_serving_inherited_emits_starting_and_working_status() {
        let mut reporter = TerminalReporter::new(TerminalMode::Auto, env(Some("rex")));
        let mut out = Vec::new();
        reporter.write_start_serving_inherited(&mut out, "3");
        let text = String::from_utf8(out).unwrap();
        let expected_msg = encode_base64(b"serving on inherited socket (fd 3)");
        assert_eq!(
            text,
            format!(
                "\x1b]2;basalt \u{00b7} starting\x07\x1b]7501;state=working:app=log:msg={expected_msg}\x1b\\"
            )
        );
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
            reporter.write_start_serving(&mut out, None, 8080);
            reporter.write_mark_ready(&mut out);
            reporter.write_exit(&mut out, 0);
            reporter.write_start_failure(&mut out, &io::Error::other("boom"));
            assert!(out.is_empty());
        }
        assert!(TerminalReporter::new(TerminalMode::Auto, env(Some("rex"))).is_enabled());
        assert!(TerminalReporter::new(TerminalMode::Auto, env(Some("Orca"))).is_enabled());
    }
}
