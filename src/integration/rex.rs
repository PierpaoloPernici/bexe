//! Rex terminal integration: OSC 2 titles and OSC 7501 Program Status Protocol
//! reports in the current terminal.

use crate::config::RexMode;
use std::io::{self, Write};

pub const NAME: &str = "basalt";
pub const APP_ID: &str = "log";

/// Captured Rex-related environment state. Passing this explicitly keeps
/// detection and tests free of process-wide environment mutations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RexEnv {
    pub term_program: Option<String>,
}

impl RexEnv {
    pub fn from_process() -> Self {
        Self {
            term_program: std::env::var("TERM_PROGRAM").ok(),
        }
    }

    pub fn in_rex(&self) -> bool {
        self.term_program.as_deref() == Some("rex")
    }

    /// Never emit Rex control sequences outside Rex or when Rex is disabled.
    pub fn emit_sequences(&self, mode: RexMode) -> bool {
        mode != RexMode::Never && self.in_rex()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RexStatus {
    Working,
    Done,
    Idle,
    Error,
}

impl RexStatus {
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

pub fn format_status(state: RexStatus, msg: &str) -> String {
    format!(
        "\x1b]7501;state={}:app={APP_ID}:msg={}\x1b\\",
        state.as_str(),
        encode_base64(msg.as_bytes())
    )
}

pub fn exit_report(code: i32) -> (String, RexStatus, String) {
    match code {
        0 => (
            "stopped".to_owned(),
            RexStatus::Done,
            "the server stopped".to_owned(),
        ),
        130 => (
            "stopped".to_owned(),
            RexStatus::Idle,
            "stopped (Ctrl+C)".to_owned(),
        ),
        143 => (
            "stopped".to_owned(),
            RexStatus::Idle,
            "stopped (SIGTERM)".to_owned(),
        ),
        other => (
            format!("failed ({other})"),
            RexStatus::Error,
            format!("the server exited with code {other}"),
        ),
    }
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

/// Emits Rex OSC 2 titles and OSC 7501 status records when running inside Rex.
#[derive(Debug)]
pub struct RexReporter {
    enabled: bool,
    last_title: Option<String>,
    ready_reported: bool,
}

impl RexReporter {
    pub fn new(mode: RexMode, env: RexEnv) -> Self {
        let enabled = env.emit_sequences(mode);
        Self {
            enabled,
            last_title: None,
            ready_reported: false,
        }
    }

    pub fn disabled() -> Self {
        Self {
            enabled: false,
            last_title: None,
            ready_reported: false,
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

    pub fn write_status(&self, writer: &mut impl Write, state: RexStatus, msg: &str) {
        if !self.enabled {
            return;
        }
        let _ = writer.write_all(format_status(state, msg).as_bytes());
        let _ = writer.flush();
    }

    pub fn write_start_serving(&mut self, writer: &mut impl Write, host: Option<&str>, port: u16) {
        self.ready_reported = false;
        self.last_title = None;
        self.write_title(writer, "starting");
        let msg = serving_message(host, port);
        self.write_status(writer, RexStatus::Working, &msg);
    }

    pub fn write_mark_ready(&mut self, writer: &mut impl Write) {
        if self.ready_reported {
            return;
        }
        self.ready_reported = true;
        self.write_title(writer, "ready");
    }

    pub fn write_exit(&mut self, writer: &mut impl Write, code: i32) {
        let (title, status, msg) = exit_report(code);
        self.write_title(writer, &title);
        self.write_status(writer, status, &msg);
    }

    pub fn write_start_failure(&mut self, writer: &mut impl Write, err: &io::Error) {
        self.write_title(writer, "failed");
        let msg = format!("failed to start server: {err}");
        self.write_status(writer, RexStatus::Error, &msg);
    }

    pub fn start_serving(&mut self, host: Option<&str>, port: u16) {
        let mut stdout = io::stdout();
        self.write_start_serving(&mut stdout, host, port);
    }

    pub fn mark_ready(&mut self) {
        let mut stdout = io::stdout();
        self.write_mark_ready(&mut stdout);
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

    fn rex_env(term_program: Option<&str>) -> RexEnv {
        RexEnv {
            term_program: term_program.map(str::to_owned),
        }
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
            format_status(RexStatus::Working, "serving on http://localhost:8080"),
            "\x1b]7501;state=working:app=log:msg=c2VydmluZyBvbiBodHRwOi8vbG9jYWxob3N0OjgwODA=\x1b\\"
        );

        let mut reporter = RexReporter::new(RexMode::Auto, rex_env(Some("rex")));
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
    fn exit_report_maps_codes() {
        assert_eq!(
            exit_report(0),
            (
                "stopped".to_owned(),
                RexStatus::Done,
                "the server stopped".to_owned()
            )
        );
        assert_eq!(
            exit_report(130),
            (
                "stopped".to_owned(),
                RexStatus::Idle,
                "stopped (Ctrl+C)".to_owned()
            )
        );
        assert_eq!(
            exit_report(143),
            (
                "stopped".to_owned(),
                RexStatus::Idle,
                "stopped (SIGTERM)".to_owned()
            )
        );
        assert_eq!(
            exit_report(7),
            (
                "failed (7)".to_owned(),
                RexStatus::Error,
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
    fn gating_never_emits_outside_rex_or_when_disabled() {
        for (mode, env) in [
            (RexMode::Auto, rex_env(None)),
            (RexMode::Auto, rex_env(Some("xterm-256color"))),
            (RexMode::Always, rex_env(None)),
            (RexMode::Never, rex_env(Some("rex"))),
        ] {
            let mut reporter = RexReporter::new(mode, env);
            assert!(!reporter.is_enabled());
            let mut out = Vec::new();
            reporter.write_start_serving(&mut out, None, 8080);
            reporter.write_mark_ready(&mut out);
            reporter.write_exit(&mut out, 0);
            reporter.write_start_failure(&mut out, &io::Error::other("boom"));
            assert!(out.is_empty());
        }
        assert!(RexReporter::new(RexMode::Always, rex_env(Some("rex"))).is_enabled());
    }
}
