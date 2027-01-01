//! Basalt process construction and direct local launches.

use crate::config::{BexeConfig, ConfigPreview};
use crate::integration::terminal::{
    SessionReportState, TerminalReport, TerminalReporter, start_serving_inherited_report,
    start_serving_report,
};
use crate::models::{api_key_configured, read_api_key};
use crate::telemetry::{Monitor, Snapshot};
use crate::{
    logs::{self, LogStatus, Logs},
    platform,
};
use std::ffi::OsString;
use std::{
    io::{self, Write},
    process::{Child, Command, ExitStatus, Stdio},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

/// Effective server listener resolved from forwarded CLI arguments,
/// configuration values and Basalt's default port (8080).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Listener {
    Address { host: Option<String>, port: u16 },
    InheritedFd(String),
}

fn parse_listener(
    preview: &ConfigPreview,
    forwarded: &[OsString],
) -> (Option<String>, u16, Option<String>) {
    let mut host = preview.host.clone();
    let mut port = preview
        .port
        .as_deref()
        .and_then(|value| value.trim().parse::<u16>().ok())
        .unwrap_or(8080);
    let mut listen_fd = preview
        .listen_fd
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);

    let mut index = 0;
    while index < forwarded.len() {
        let arg = forwarded[index].to_string_lossy();
        if arg == "--" {
            break;
        }
        if arg == "--host" {
            if let Some(value) = forwarded.get(index + 1) {
                host = Some(value.to_string_lossy().into_owned());
                index += 2;
                continue;
            }
        } else if let Some(value) = arg.strip_prefix("--host=") {
            host = Some(value.to_owned());
        } else if arg == "--port" {
            if let Some(value) = forwarded.get(index + 1) {
                if let Ok(parsed) = value.to_string_lossy().trim().parse::<u16>() {
                    port = parsed;
                }
                index += 2;
                continue;
            }
        } else if let Some(value) = arg.strip_prefix("--port=")
            && let Ok(parsed) = value.trim().parse::<u16>()
        {
            port = parsed;
        } else if arg == "--listen-fd" {
            if let Some(value) = forwarded.get(index + 1) {
                let trimmed = value.to_string_lossy().trim().to_owned();
                if !trimmed.is_empty() {
                    listen_fd = Some(trimmed);
                }
                index += 2;
                continue;
            }
        } else if let Some(value) = arg.strip_prefix("--listen-fd=") {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                listen_fd = Some(trimmed.to_owned());
            }
        }
        index += 1;
    }

    (host, port, listen_fd)
}

/// Resolves the effective API host and port using forwarded CLI arguments,
/// configuration values and Basalt's default port (8080).
pub fn effective_endpoint(
    preview: &ConfigPreview,
    forwarded: &[OsString],
) -> (Option<String>, u16) {
    let (host, port, _) = parse_listener(preview, forwarded);
    (host, port)
}

/// Resolves the effective listener, preferring an inherited socket when
/// configured or passed via `--listen-fd` (matching Basalt's precedence).
pub fn effective_listener(preview: &ConfigPreview, forwarded: &[OsString]) -> Listener {
    let (host, port, listen_fd) = parse_listener(preview, forwarded);
    match listen_fd {
        Some(fd) => Listener::InheritedFd(fd),
        None => Listener::Address { host, port },
    }
}

/// Builds the Basalt command. Forwarded arguments are appended unchanged.
///
/// Authentication is optional: `--api-key-file` is passed only when the
/// configured key file holds a key (see `api_key_configured`), and never
/// when forwarded arguments supply `--api-key` or `--api-key-file`
/// themselves, so a no-key setup starts Basalt without authentication
/// instead of failing on a missing file.
pub fn command(config: &BexeConfig, preview: &ConfigPreview, forwarded: &[OsString]) -> Command {
    let mut command = Command::new(&config.basalt_exe);
    command.current_dir(&config.basalt_root);
    command.arg("serve");
    if let Some(python) = &config.python {
        command.arg("--python").arg(python);
    }
    if forwarded_auth(forwarded).is_none() && api_key_configured(&config.api_key_file) {
        command.arg("--api-key-file").arg(&config.api_key_file);
    }
    command.arg("--config").arg(&preview.path).args(forwarded);
    command
}

enum Auth<'a> {
    Key(&'a str),
    File(&'a std::ffi::OsStr),
}

fn forwarded_auth(args: &[OsString]) -> Option<Auth<'_>> {
    let mut auth = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--") => break,
            Some("--api-key") => {
                auth = Some(Auth::Key(
                    args.next().and_then(|v| v.to_str()).unwrap_or_default(),
                ))
            }
            Some("--api-key-file") => {
                auth = Some(Auth::File(
                    args.next().map(|v| v.as_os_str()).unwrap_or_default(),
                ))
            }
            Some(value) => {
                if let Some(key) = value.strip_prefix("--api-key=") {
                    auth = Some(Auth::Key(key));
                } else if let Some(file) = value.strip_prefix("--api-key-file=") {
                    auth = Some(Auth::File(file.as_ref()));
                }
            }
            None => (),
        }
    }
    auth
}

/// Resolve relative CLI paths in the server's working directory.
pub fn effective_api_key(config: &BexeConfig, forwarded: &[OsString]) -> String {
    match forwarded_auth(forwarded) {
        Some(Auth::Key(key)) => key.trim().to_owned(),
        Some(Auth::File(file)) => read_api_key(&config.basalt_root.join(file)),
        None => read_api_key(&config.api_key_file),
    }
}

/// Runs Basalt directly without the TUI, forwarding both output streams and
/// reporting terminal lifecycle updates when enabled.
pub fn run_plain(
    config: &BexeConfig,
    preview: &ConfigPreview,
    forwarded: &[OsString],
    shutdown: &platform::Shutdown,
    reports: &mut TerminalReporter,
) -> io::Result<i32> {
    let listener = effective_listener(preview, forwarded);
    let mut cmd = command(config, preview, forwarded);
    let stdout = Arc::new(Mutex::new(io::stdout()));
    let stderr = Arc::new(Mutex::new(io::stderr()));
    let mut osc = io::stdout();
    let monitor_key = (reports.is_enabled() && matches!(listener, Listener::Address { .. }))
        .then(|| effective_api_key(config, forwarded));
    run_plain_command(
        &mut cmd,
        preview,
        &listener,
        shutdown,
        monitor_key,
        reports,
        stdout,
        stderr,
        &mut osc,
    )
}

#[allow(clippy::too_many_arguments)]
fn run_plain_command<O, E, R>(
    cmd: &mut Command,
    preview: &ConfigPreview,
    listener: &Listener,
    shutdown: &platform::Shutdown,
    mut monitor_key: Option<String>,
    reports: &mut TerminalReporter,
    stdout_out: Arc<Mutex<O>>,
    stderr_out: Arc<Mutex<E>>,
    osc_out: &mut R,
) -> io::Result<i32>
where
    O: Write + Send + 'static,
    E: Write + Send + 'static,
    R: Write,
{
    reports.begin_session();
    let startup = match listener {
        Listener::Address { host, port } => start_serving_report(host.as_deref(), *port),
        Listener::InheritedFd(fd) => start_serving_inherited_report(fd),
    };
    reports.write_session_report(osc_out, &startup, Instant::now());
    platform::isolate(cmd);
    let mut child = match cmd
        .env("PYTHONUNBUFFERED", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(error) => {
            reports.write_final_report(osc_out, &TerminalReport::start_failure(), Instant::now());
            return Err(error);
        }
    };

    let mut tree_guard = platform::ProcessTreeGuard::new_for(&child);
    let log_status = Arc::new(Mutex::new(LogStatus::default()));
    let out_reader = forward_stream(child.stdout.take().unwrap(), stdout_out, log_status.clone());
    let err_reader = forward_stream(child.stderr.take().unwrap(), stderr_out, log_status.clone());
    let mut snapshot = Snapshot::default();
    let mut report_state = SessionReportState::new(startup);

    let mut stopping: Option<Instant> = None;
    let mut monitor = None;
    let status = loop {
        let (ready, progress) = {
            let status = log_status.lock().unwrap();
            (status.ready, status.progress.clone())
        };
        if ready
            && monitor.is_none()
            && let Listener::Address { host, port } = listener
            && let Some(key) = monitor_key.take()
        {
            monitor = Some(Monitor::start(host.as_deref(), *port, key));
        }
        if let Some(sample) = monitor.as_ref().and_then(Monitor::latest) {
            snapshot = sample;
        }
        if let Some(report) =
            report_state.next(&snapshot, preview, progress.as_deref(), ready, None)
        {
            reports.write_session_report(osc_out, &report, Instant::now());
        }
        if let Some(status) = child.try_wait()? {
            break status;
        }
        let timed_out = stopping.is_some_and(|t| t.elapsed() > Duration::from_secs(10));
        if timed_out || (shutdown.requested() && stopping.is_none()) {
            let _ = platform::stop(&mut child, stopping.is_some());
            stopping = Some(Instant::now());
        }
        thread::sleep(Duration::from_millis(50));
    };

    // The loop only breaks after try_wait reaped the child: close the
    // process tree before joining the readers, which a descendant holding
    // a pipe open would otherwise block indefinitely.
    tree_guard.close();
    let _ = out_reader.join();
    let _ = err_reader.join();

    let code = platform::exit_code(status);
    reports.write_final_report(osc_out, &TerminalReport::exit(code), Instant::now());
    Ok(code)
}

fn forward_stream<R, W>(
    input: R,
    output: Arc<Mutex<W>>,
    log_status: Arc<Mutex<LogStatus>>,
) -> thread::JoinHandle<()>
where
    R: io::Read + Send + 'static,
    W: Write + Send + 'static,
{
    thread::spawn(move || {
        logs::read_stream(
            input,
            |raw| {
                if let Ok(mut out) = output.lock() {
                    let _ = out.write_all(raw);
                    let _ = out.flush();
                }
            },
            |line| {
                if let Ok(mut status) = log_status.lock() {
                    status.observe(&line);
                }
            },
        );
    })
}

pub(crate) struct Server {
    child: Child,
    readers: Vec<std::thread::JoinHandle<()>>,
    stopping: Option<Instant>,
    // Closed explicitly in `Drop`, after the child is reaped and before
    // the reader threads are joined (see `ProcessTreeGuard::close`).
    tree_guard: platform::ProcessTreeGuard,
}

impl Server {
    pub(crate) fn start(
        config: &BexeConfig,
        preview: &ConfigPreview,
        forwarded: &[OsString],
        logs: &Arc<Mutex<Logs>>,
    ) -> io::Result<Self> {
        let mut command = command(config, preview, forwarded);
        Self::spawn(&mut command, logs)
    }

    fn spawn(command: &mut Command, logs: &Arc<Mutex<Logs>>) -> io::Result<Self> {
        platform::isolate(command);
        let mut child = command
            .env("PYTHONUNBUFFERED", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let tree_guard = platform::ProcessTreeGuard::new_for(&child);
        let readers = vec![
            logs::drain(child.stdout.take().unwrap(), logs.clone()),
            logs::drain(child.stderr.take().unwrap(), logs.clone()),
        ];
        Ok(Self {
            child,
            readers,
            stopping: None,
            tree_guard,
        })
    }
    pub(crate) fn finished(&mut self) -> io::Result<Option<ExitStatus>> {
        self.child.try_wait()
    }
    pub(crate) fn timed_out(&self) -> bool {
        self.stopping
            .is_some_and(|t| t.elapsed() > std::time::Duration::from_secs(10))
    }
    pub(crate) fn stop(&mut self) -> io::Result<()> {
        if self.child.try_wait()?.is_none() {
            platform::stop(&mut self.child, self.stopping.is_some())?;
            self.stopping = Some(Instant::now());
        }
        Ok(())
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = platform::stop(&mut self.child, true);
        }
        let _ = self.child.wait();
        // Terminate descendants before joining the readers: one holding a
        // pipe open would otherwise block the join and the job close.
        self.tree_guard.close();
        for reader in self.readers.drain(..) {
            let _ = reader.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_forwarder_preserves_raw_output_and_tracks_colored_cr_records() {
        let raw = b"\x1b[32m[server] loading model weights 42%\x1b[0m\r\x1b[1m[server] ready http://localhost\x1b[0m\rpartial";
        let out = Arc::new(Mutex::new(Vec::new()));
        let status = Arc::new(Mutex::new(LogStatus::default()));
        forward_stream(&raw[..], out.clone(), status.clone())
            .join()
            .unwrap();
        assert_eq!(*out.lock().unwrap(), raw);
        let status = status.lock().unwrap();
        assert!(status.ready);
        assert!(status.progress.is_none());
    }

    use crate::config::TerminalMode;
    use std::path::{Path, PathBuf};

    fn config() -> BexeConfig {
        BexeConfig {
            basalt_root: PathBuf::from("/tmp/basalt root"),
            basalt_exe: PathBuf::from("/tmp/basalt root/bin/basalt"),
            default_config: PathBuf::from("basalt_config.json"),
            config_dir: PathBuf::from("."),
            config_pattern: String::from("basalt_config*.json"),
            api_key_file: PathBuf::from("/tmp/basalt root/.api-key"),
            python: Some("python3".to_owned()),
            terminal: TerminalMode::Auto,
            update_check: crate::config::UpdateCheckMode::Auto,
        }
    }

    fn preview() -> ConfigPreview {
        ConfigPreview {
            path: PathBuf::from("/tmp/basalt root/config with spaces.json"),
            host: None,
            port: None,
            listen_fd: None,
            models: Vec::new(),
        }
    }

    #[test]
    fn example_leaves_python_selection_to_basalt() {
        let config: BexeConfig = toml::from_str(include_str!("../bexe.example.toml")).unwrap();
        assert!(
            !command(&config, &preview(), &[])
                .get_args()
                .any(|arg| arg == "--python")
        );
    }

    fn arguments(command: &Command) -> Vec<OsString> {
        command.get_args().map(OsString::from).collect()
    }

    #[test]
    fn command_preserves_paths_and_forwarded_arguments() {
        let temp = tempfile::tempdir().unwrap();
        let key_file = temp.path().join(".api-key");
        std::fs::write(&key_file, "secret\n").unwrap();
        let mut config = config();
        config.api_key_file = key_file.clone();
        let forwarded = vec![
            OsString::from("--port"),
            OsString::from("9000"),
            OsString::from("--"),
            OsString::from("literal value"),
        ];
        let command = command(&config, &preview(), &forwarded);
        assert_eq!(
            command.get_program(),
            Path::new("/tmp/basalt root/bin/basalt")
        );
        assert_eq!(
            command.get_current_dir(),
            Some(Path::new("/tmp/basalt root"))
        );
        assert_eq!(
            arguments(&command),
            vec![
                OsString::from("serve"),
                OsString::from("--python"),
                OsString::from("python3"),
                OsString::from("--api-key-file"),
                OsString::from(key_file),
                OsString::from("--config"),
                OsString::from("/tmp/basalt root/config with spaces.json"),
                OsString::from("--port"),
                OsString::from("9000"),
                OsString::from("--"),
                OsString::from("literal value"),
            ]
        );
    }

    #[test]
    fn command_omits_api_key_file_without_a_configured_key() {
        let temp = tempfile::tempdir().unwrap();
        let mut config = config();
        config.api_key_file = temp.path().join(".api-key");
        let args = arguments(&command(&config, &preview(), &[]));
        assert!(!args.iter().any(|arg| arg.as_os_str() == "--api-key-file"));
        assert!(args.iter().any(|arg| arg.as_os_str() == "--config"));

        std::fs::write(&config.api_key_file, "  \n").unwrap();
        let args = arguments(&command(&config, &preview(), &[]));
        assert!(!args.iter().any(|arg| arg.as_os_str() == "--api-key-file"));
    }

    #[test]
    fn dashboard_uses_server_credentials() {
        let temp = tempfile::tempdir().unwrap();
        let mut config = config();
        config.basalt_root = temp.path().to_owned();
        config.api_key_file = temp.path().join(".api-key");
        assert!(effective_api_key(&config, &[]).is_empty());
        std::fs::write(&config.api_key_file, "default").unwrap();
        std::fs::write(temp.path().join("other key"), "override\nignored").unwrap();
        assert_eq!(effective_api_key(&config, &[]), "default");
        for args in [
            vec!["--api-key", " override "],
            vec!["--api-key=override"],
            vec!["--api-key-file", "other key"],
            vec!["--api-key-file=other key"],
        ] {
            let args: Vec<_> = args.into_iter().map(OsString::from).collect();
            assert_eq!(effective_api_key(&config, &args), "override");
        }
    }

    #[test]
    fn command_omits_api_key_file_when_forwarded_supplies_auth() {
        let temp = tempfile::tempdir().unwrap();
        let key_file = temp.path().join(".api-key");
        std::fs::write(&key_file, "secret\n").unwrap();
        let mut config = config();
        config.api_key_file = key_file;
        for forwarded in [
            vec![OsString::from("--api-key"), OsString::from("override")],
            vec![OsString::from("--api-key=override")],
            vec![
                OsString::from("--api-key-file"),
                OsString::from("other.key"),
            ],
            vec![OsString::from("--api-key-file=other.key")],
        ] {
            let args = arguments(&command(&config, &preview(), &forwarded));
            assert_eq!(
                args.iter()
                    .filter(|arg| arg.as_os_str() == "--api-key-file")
                    .count(),
                forwarded
                    .iter()
                    .filter(|arg| arg.as_os_str() == "--api-key-file")
                    .count(),
                "bexe must not add its own key file: {forwarded:?}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn captures_both_pipes_and_failure() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "echo output; echo diagnostic >&2; exit 7"]);
        let logs = Arc::new(Mutex::new(Logs::default()));
        let mut server = Server::spawn(&mut cmd, &logs).unwrap();
        assert_eq!(server.child.wait().unwrap().code(), Some(7));
        drop(server);
        let logs = logs.lock().unwrap();
        assert!(logs.lines.iter().any(|s| s == "output"));
        assert!(logs.lines.iter().any(|s| s == "diagnostic"));
    }

    #[cfg(unix)]
    fn write_orphan_pipe_script(dir: &Path, name: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let script = dir.join(name);
        std::fs::write(&script, "#!/bin/sh\nsleep 30 &\nexit 0\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        script
    }

    #[cfg(unix)]
    #[test]
    fn server_drop_terminates_descendant_holding_pipes() {
        let temp = tempfile::tempdir().unwrap();
        let script = write_orphan_pipe_script(temp.path(), "orphan-server");
        let (tx, rx) = std::sync::mpsc::channel();
        let started = Instant::now();
        thread::spawn(move || {
            let mut cmd = Command::new(script);
            let logs = Arc::new(Mutex::new(Logs::default()));
            let mut server = Server::spawn(&mut cmd, &logs).unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            let status = loop {
                if let Some(status) = server.finished().unwrap() {
                    break status;
                }
                assert!(Instant::now() < deadline, "server did not exit promptly");
                thread::sleep(Duration::from_millis(10));
            };
            drop(server);
            let _ = tx.send(status.code());
        });
        let code = rx
            .recv_timeout(Duration::from_secs(3))
            .expect("dropping server hung on descendant holding pipes open");
        assert_eq!(code, Some(0));
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[cfg(unix)]
    #[test]
    fn run_plain_terminates_descendant_holding_pipes() {
        use crate::integration::terminal::TerminalEnv;
        let temp = tempfile::tempdir().unwrap();
        let script = write_orphan_pipe_script(temp.path(), "orphan-plain");
        let (tx, rx) = std::sync::mpsc::channel();
        let started = Instant::now();
        thread::spawn(move || {
            let shutdown = platform::Shutdown::new().unwrap();
            let mut cmd = Command::new(script);
            let mut osc = Vec::new();
            let mut reports = TerminalReporter::new(
                TerminalMode::Auto,
                TerminalEnv {
                    term_program: None,
                    stdout_is_terminal: false,
                },
            );
            let result = run_plain_command(
                &mut cmd,
                &preview(),
                &Listener::Address {
                    host: None,
                    port: 8080,
                },
                &shutdown,
                None,
                &mut reports,
                Arc::new(Mutex::new(Vec::<u8>::new())),
                Arc::new(Mutex::new(Vec::<u8>::new())),
                &mut osc,
            );
            let _ = tx.send(result.unwrap());
        });
        let code = rx
            .recv_timeout(Duration::from_secs(3))
            .expect("run_plain hung on descendant holding pipes open");
        assert_eq!(code, 0);
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn effective_endpoint_respects_precedence_and_separator() {
        let preview = ConfigPreview {
            path: PathBuf::from("basalt_config.json"),
            host: Some("127.0.0.1".to_owned()),
            port: Some("8100".to_owned()),
            listen_fd: None,
            models: Vec::new(),
        };
        assert_eq!(
            effective_endpoint(&preview, &[]),
            (Some("127.0.0.1".to_owned()), 8100)
        );
        let default_preview = ConfigPreview {
            path: PathBuf::from("basalt_config.json"),
            host: None,
            port: None,
            listen_fd: None,
            models: Vec::new(),
        };
        assert_eq!(effective_endpoint(&default_preview, &[]), (None, 8080));

        let forwarded = vec![
            OsString::from("--host"),
            OsString::from("0.0.0.0"),
            OsString::from("--port"),
            OsString::from("9000"),
            OsString::from("--port=9100"),
            OsString::from("--host=10.0.0.2"),
            OsString::from("--"),
            OsString::from("--port"),
            OsString::from("9999"),
            OsString::from("--host=ignored"),
        ];
        assert_eq!(
            effective_endpoint(&preview, &forwarded),
            (Some("10.0.0.2".to_owned()), 9100)
        );
    }

    #[test]
    fn effective_endpoint_and_listener_trim_ports_and_handle_listen_fd() {
        let spaced_port = ConfigPreview {
            path: PathBuf::from("basalt_config.json"),
            host: None,
            port: Some(" 9000 ".to_owned()),
            listen_fd: None,
            models: Vec::new(),
        };
        assert_eq!(effective_endpoint(&spaced_port, &[]), (None, 9000));
        assert_eq!(
            effective_listener(&spaced_port, &[]),
            Listener::Address {
                host: None,
                port: 9000
            }
        );

        let override_spaced = vec![
            OsString::from("--port"),
            OsString::from(" 9100 "),
            OsString::from("--"),
            OsString::from("--port"),
            OsString::from("9999"),
        ];
        assert_eq!(
            effective_endpoint(&spaced_port, &override_spaced),
            (None, 9100)
        );

        let override_eq = vec![
            OsString::from("--port= 9200 "),
            OsString::from("--"),
            OsString::from("--port=9999"),
        ];
        assert_eq!(effective_endpoint(&spaced_port, &override_eq), (None, 9200));

        let fd_preview = ConfigPreview {
            path: PathBuf::from("basalt_config.json"),
            host: Some("127.0.0.1".to_owned()),
            port: Some("9000".to_owned()),
            listen_fd: Some(" 3 ".to_owned()),
            models: Vec::new(),
        };
        let host_port_args = vec![
            OsString::from("--host"),
            OsString::from("0.0.0.0"),
            OsString::from("--port"),
            OsString::from("9100"),
        ];
        assert_eq!(
            effective_listener(&fd_preview, &host_port_args),
            Listener::InheritedFd("3".to_owned())
        );

        let base = preview();
        assert_eq!(
            effective_listener(&base, &[OsString::from("--listen-fd"), OsString::from("4")]),
            Listener::InheritedFd("4".to_owned())
        );
        assert_eq!(
            effective_listener(&base, &[OsString::from("--listen-fd= 5 ")]),
            Listener::InheritedFd("5".to_owned())
        );
        assert_eq!(
            effective_listener(
                &base,
                &[
                    OsString::from("--port"),
                    OsString::from("9100"),
                    OsString::from("--"),
                    OsString::from("--listen-fd"),
                    OsString::from("6"),
                ]
            ),
            Listener::Address {
                host: None,
                port: 9100
            }
        );
    }

    #[cfg(unix)]
    #[test]
    fn run_plain_drains_streams_propagates_codes_and_emits_osc_only_in_supported_terminals() {
        use crate::integration::terminal::{ReportStatus, TerminalEnv, format_status};

        let shutdown = platform::Shutdown::new().unwrap();
        let make_env = |term: Option<&str>| TerminalEnv {
            term_program: term.map(str::to_owned),
            stdout_is_terminal: true,
        };

        // Inside a supported terminal: emits starting, loading progress before
        // the ready signal, and stopped/done on exit 0.

        let mut cmd = Command::new("sh");
        cmd.args([
            "-c",
            "echo '[server] loading model weights 42%'; sleep 0.2; echo '[server] ready http://localhost:9000'; sleep 0.2; echo errline >&2; exit 0",
        ]);
        let stdout = Arc::new(Mutex::new(Vec::<u8>::new()));
        let stderr = Arc::new(Mutex::new(Vec::<u8>::new()));
        let mut osc = Vec::new();
        let mut reports = TerminalReporter::new(TerminalMode::Auto, make_env(Some("rex")));
        let code = run_plain_command(
            &mut cmd,
            &preview(),
            &Listener::Address {
                host: Some("0.0.0.0".to_owned()),
                port: 9000,
            },
            &shutdown,
            None,
            &mut reports,
            stdout.clone(),
            stderr.clone(),
            &mut osc,
        )
        .unwrap();
        assert_eq!(code, 0);
        assert!(String::from_utf8_lossy(&stdout.lock().unwrap()).contains("[server] ready "));
        assert!(String::from_utf8_lossy(&stderr.lock().unwrap()).contains("errline"));
        let osc_text = String::from_utf8(osc).unwrap();
        assert!(osc_text.contains("\x1b]2;basalt \u{00b7} Starting\x07"));
        assert!(osc_text.contains(&format_status(
            ReportStatus::Working,
            "Starting Basalt \u{00b7} serving on http://localhost:9000"
        )));
        assert!(osc_text.contains("\x1b]7501;state=working:app=basalt:progress=42:msg="));
        assert!(!osc_text.contains("basalt \u{00b7} ready"));
        assert!(osc_text.contains("\x1b]2;basalt \u{00b7} Stopped\x07"));
        assert!(osc_text.contains(&format_status(ReportStatus::Done, "The server stopped")));

        // Inherited socket: reports fd, marks ready, drains streams, propagates code, no monitor.
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "echo '[server] ready fd=3'; echo fderr >&2; exit 0"]);
        let stdout = Arc::new(Mutex::new(Vec::<u8>::new()));
        let stderr = Arc::new(Mutex::new(Vec::<u8>::new()));
        let mut osc = Vec::new();
        let mut reports = TerminalReporter::new(TerminalMode::Auto, make_env(Some("rex")));
        let code = run_plain_command(
            &mut cmd,
            &preview(),
            &Listener::InheritedFd("3".to_owned()),
            &shutdown,
            Some("unused-secret".to_owned()),
            &mut reports,
            stdout.clone(),
            stderr.clone(),
            &mut osc,
        )
        .unwrap();
        assert_eq!(code, 0);
        assert!(String::from_utf8_lossy(&stdout.lock().unwrap()).contains("[server] ready fd=3"));
        assert!(String::from_utf8_lossy(&stderr.lock().unwrap()).contains("fderr"));
        let osc_text = String::from_utf8(osc).unwrap();
        assert!(osc_text.contains("\x1b]2;basalt \u{00b7} Starting\x07"));
        assert!(osc_text.contains(&format_status(
            ReportStatus::Working,
            "Starting Basalt \u{00b7} serving on inherited socket (fd 3)"
        )));
        assert!(osc_text.contains(&format_status(ReportStatus::Done, "The server stopped")));

        // Outside a supported terminal: no OSC sequences, exit code 7 propagated.
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "echo out; exit 7"]);
        let stdout = Arc::new(Mutex::new(Vec::<u8>::new()));
        let stderr = Arc::new(Mutex::new(Vec::<u8>::new()));
        let mut osc = Vec::new();
        let mut reports = TerminalReporter::new(TerminalMode::Auto, make_env(None));
        let code = run_plain_command(
            &mut cmd,
            &preview(),
            &Listener::Address {
                host: None,
                port: 8080,
            },
            &shutdown,
            None,
            &mut reports,
            stdout,
            stderr,
            &mut osc,
        )
        .unwrap();
        assert_eq!(code, 7);
        assert!(osc.is_empty());

        // Exit code 130 maps to idle.
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "exit 130"]);
        let mut osc = Vec::new();
        let mut reports = TerminalReporter::new(TerminalMode::Auto, make_env(Some("Orca")));
        let code = run_plain_command(
            &mut cmd,
            &preview(),
            &Listener::Address {
                host: None,
                port: 8080,
            },
            &shutdown,
            None,
            &mut reports,
            Arc::new(Mutex::new(Vec::new())),
            Arc::new(Mutex::new(Vec::new())),
            &mut osc,
        )
        .unwrap();
        assert_eq!(code, 130);
        assert!(
            String::from_utf8(osc)
                .unwrap()
                .contains(&format_status(ReportStatus::Idle, "Stopped (Ctrl+C)"))
        );

        // Signal termination (SIGTERM -> 143) maps to idle.
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "kill -TERM $$"]);
        let mut osc = Vec::new();
        let mut reports = TerminalReporter::new(TerminalMode::Auto, make_env(Some("rex")));
        let code = run_plain_command(
            &mut cmd,
            &preview(),
            &Listener::Address {
                host: None,
                port: 8080,
            },
            &shutdown,
            None,
            &mut reports,
            Arc::new(Mutex::new(Vec::new())),
            Arc::new(Mutex::new(Vec::new())),
            &mut osc,
        )
        .unwrap();
        assert_eq!(code, 143);
        assert!(
            String::from_utf8(osc)
                .unwrap()
                .contains(&format_status(ReportStatus::Idle, "Stopped (SIGTERM)"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn run_plain_spawn_failure_reports_error_without_raw_os_text() {
        use crate::integration::terminal::{ReportStatus, TerminalEnv, format_status};
        let shutdown = platform::Shutdown::new().unwrap();
        let mut cmd = Command::new("/nonexistent/bexe-test-basalt");
        let mut osc = Vec::new();
        let mut reports = TerminalReporter::new(
            TerminalMode::Auto,
            TerminalEnv {
                term_program: Some("Orca".to_owned()),
                stdout_is_terminal: true,
            },
        );
        let result = run_plain_command(
            &mut cmd,
            &preview(),
            &Listener::Address {
                host: None,
                port: 8080,
            },
            &shutdown,
            None,
            &mut reports,
            Arc::new(Mutex::new(Vec::<u8>::new())),
            Arc::new(Mutex::new(Vec::<u8>::new())),
            &mut osc,
        );
        assert!(result.is_err());
        let text = String::from_utf8(osc).unwrap();
        assert!(text.contains(&format_status(
            ReportStatus::Error,
            "Failed to start server"
        )));
        assert!(!text.contains("No such file"));
        assert!(!text.contains("/nonexistent"));
    }
}
