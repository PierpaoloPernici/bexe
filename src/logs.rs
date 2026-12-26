use std::{
    collections::VecDeque,
    io::{ErrorKind, Read},
    sync::{Arc, Mutex},
    thread,
};

/// Lifecycle signals parsed from Basalt output, shared by the TUI log buffer
/// and the plain launcher's stream forwarders.
#[derive(Default)]
pub struct LogStatus {
    pub ready: bool,
    pub progress: Option<String>,
    pub generation: usize,
}

impl LogStatus {
    /// Observes one Basalt output line. Returns true when the line is a
    /// transient loading sample that should not be kept in scrollback.
    pub fn observe(&mut self, line: &str) -> bool {
        if line.starts_with("[server] ready ") {
            self.ready = true;
            self.progress = None;
        }
        // A pipe receives occasional samples, followed by a separate completion record.
        if line.starts_with("[server] loading model weights") {
            self.progress = Some(line.to_owned());
            return true;
        }
        if line.starts_with("[server] loaded ") {
            self.progress = None;
            self.generation += 1;
        } else if line.starts_with("[server] planning weight allocation") {
            self.progress = None;
        }
        false
    }
}

#[derive(Default)]
pub struct Logs {
    pub lines: VecDeque<String>,
    pub count: usize,
    pub status: LogStatus,
}

impl Logs {
    pub fn push(&mut self, line: String) {
        if line.is_empty() {
            return;
        }
        if self.status.observe(&line) {
            return;
        }
        let line = if let Some(summary) = line.strip_prefix("[server] loaded ") {
            format!("[server] loaded   100%   {}", summary.trim_start())
        } else {
            line
        };
        self.count += 1;
        if self.lines.len() >= 2000 {
            self.lines.pop_front();
        }
        self.lines.push_back(line);
    }
}

pub fn drain(input: impl Read + Send + 'static, logs: Arc<Mutex<Logs>>) -> thread::JoinHandle<()> {
    thread::spawn(move || read_stream(input, |_| {}, |line| logs.lock().unwrap().push(line)))
}

/// Forward raw chunks immediately and parse a bounded, cleaned copy for lifecycle events.
pub(crate) fn read_stream(
    mut input: impl Read,
    mut forward: impl FnMut(&[u8]),
    mut observe: impl FnMut(String),
) {
    let mut buffer = [0; 8192];
    let mut bytes = Vec::new();
    let mut escape = false;
    loop {
        let n = match input.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        forward(&buffer[..n]);
        for &byte in &buffer[..n] {
            match byte {
                b'\r' | b'\n' => {
                    escape = false;
                    if !bytes.is_empty() {
                        let line = String::from_utf8_lossy(&bytes).into_owned();
                        observe(line);
                        bytes.clear();
                    }
                }
                27 => escape = true,
                _ if escape => escape = !byte.is_ascii_alphabetic(),
                b'\t' => bytes.push(b' '),
                32..=255 if bytes.len() < 8192 => bytes.push(byte),
                _ => {}
            }
        }
    }
    if !bytes.is_empty() {
        observe(String::from_utf8_lossy(&bytes).into_owned());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ready_clears_progress_without_a_loaded_record() {
        let mut status = LogStatus::default();
        status.observe("[server] loading model weights 42%");
        assert!(status.progress.is_some());
        status.observe("[server] ready http://localhost");
        assert!(status.progress.is_none());
    }

    #[test]
    fn completion_replaces_partial_progress_even_after_placement_logs() {
        let mut logs = Logs::default();
        for line in [
            "[server] loading model weights [==> ] 30.1/47.2 GiB",
            "[server] placed   cuda0 19.1GiB",
            "[server] loaded   47.2GiB 45.3s",
        ] {
            logs.push(line.into());
        }
        assert!(logs.status.progress.is_none());
        assert_eq!(logs.lines.len(), 2);
        assert!(logs.lines[1].contains("100%   47.2GiB"));
    }

    #[test]
    fn bounded_and_drained() {
        let logs = Arc::new(Mutex::new(Logs::default()));
        let mut input = "line\n".repeat(2200);
        input.push_str("[server] ready http://localhost\n\x1b[31mred\x1b[0m\rfinal");
        drain(std::io::Cursor::new(input), logs.clone())
            .join()
            .unwrap();
        let logs = logs.lock().unwrap();
        assert_eq!(logs.lines.len(), 2000);
        assert!(logs.status.ready);
        assert_eq!(logs.lines[1998], "red");
        assert_eq!(logs.lines[1999], "final");
    }
}
