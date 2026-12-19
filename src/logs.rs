use std::{
    collections::VecDeque,
    io::{BufReader, Read},
    sync::{Arc, Mutex},
    thread,
};

#[derive(Default)]
pub struct Logs {
    pub lines: VecDeque<String>,
    pub count: usize,
    pub ready: bool,
    pub progress: Option<String>,
    pub generation: usize,
}

impl Logs {
    pub fn push(&mut self, line: String) {
        if line.is_empty() {
            return;
        }
        self.ready |= line.starts_with("[server] ready ");
        // A pipe receives occasional samples, followed by a separate completion record.
        if line.starts_with("[server] loading model weights") {
            self.progress = Some(line);
            return;
        }
        let line = if let Some(summary) = line.strip_prefix("[server] loaded ") {
            self.progress = None;
            self.generation += 1;
            format!("[server] loaded   100%   {}", summary.trim_start())
        } else {
            if line.starts_with("[server] planning weight allocation") {
                self.progress = None;
            }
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
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let mut escape = false;
        for byte in BufReader::new(input)
            .bytes()
            .map_while(Result::ok)
            .chain(std::iter::once(b'\n'))
        {
            match byte {
                b'\r' | b'\n' => {
                    escape = false;
                    if !bytes.is_empty() {
                        let line = String::from_utf8_lossy(&bytes).into_owned();
                        logs.lock().unwrap().push(line);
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
    })
}

#[cfg(test)]
mod tests {
    use super::*;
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
        assert!(logs.progress.is_none());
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
        assert!(logs.ready);
        assert_eq!(logs.lines[1998], "red");
        assert_eq!(logs.lines[1999], "final");
    }
}
