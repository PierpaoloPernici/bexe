//! Official Basalt validation of a configuration file.
//!
//! Runs `bin/basalt config check <config> --json` (with `--python` when one is
//! configured) and interprets its structured JSON. This module never writes
//! the file and never probes hardware: the validator is Basalt's own reader.
//!
//! Exit codes follow Basalt: 0 valid, 1 errors, 2 the validator could not run
//! (unknown subcommand, missing interpreter, ...). Anything else, a spawn
//! failure, a timeout or unparseable output is `Unavailable`, which the picker
//! treats as "no verdict" rather than as a failure of the configuration.

use crate::config::BexeConfig;
use crate::platform;
use serde::Deserialize;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

/// How long a validation may run before it is abandoned as unavailable.
pub const VALIDATION_TIMEOUT: Duration = Duration::from_secs(30);

/// A fingerprint of a file as read on disk. A validation result is only
/// applied to the revision it was started for, so a result computed from an
/// older version of the file can never overwrite a newer verdict.
///
/// The content hash is the discriminator: modification time and length are
/// kept for information only, because a filesystem with coarse timestamp
/// granularity cannot tell two same-size edits apart, and a rewritten file
/// with identical bytes needs no new verdict.
#[derive(Debug, Clone)]
pub struct FileRevision {
    pub modified: Option<SystemTime>,
    pub len: u64,
    pub content_hash: u64,
}

// Equality is by content only: a rewrite with identical bytes is the same
// revision (a previous verdict still applies), however much the timestamp
// moved.
impl PartialEq for FileRevision {
    fn eq(&self, other: &Self) -> bool {
        self.content_hash == other.content_hash
    }
}

impl Eq for FileRevision {}

impl FileRevision {
    /// Captures the revision of `path`, or `None` when it cannot be read
    /// (missing, deleted, permission error).
    pub fn of(path: &Path) -> Option<Self> {
        let bytes = std::fs::read(path).ok()?;
        let metadata = std::fs::metadata(path).ok()?;
        Some(Self {
            modified: metadata.modified().ok(),
            len: metadata.len(),
            content_hash: hash_bytes(&bytes),
        })
    }
}

/// FNV-1a 64-bit hash of the file bytes. Only equality within a picker
/// session matters, so a fast non-cryptographic hash is sufficient.
fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationError {
    pub path: Option<String>,
    pub message: String,
}

/// The verdict of `basalt config check` for one file revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ValidationStatus {
    Pending,
    Valid,
    Invalid(Vec<ValidationError>),
    Unavailable,
}

impl ValidationStatus {
    /// Whether launching is blocked by this verdict. Pending waits for the
    /// validator; Invalid refuses the file; Valid and Unavailable (no verdict)
    /// leave the decision to the local parse.
    pub fn blocks_launch(&self) -> bool {
        matches!(self, Self::Pending | Self::Invalid(_))
    }
}

#[derive(Debug, Deserialize)]
struct CheckResponse {
    #[serde(default)]
    ok: bool,
    #[serde(default)]
    errors: Vec<RawError>,
}

#[derive(Debug, Deserialize)]
struct RawError {
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    message: String,
}

/// Builds the validator command from the configured Basalt executable and
/// Python interpreter, running from the Basalt root like `serve`.
pub fn command(config: &BexeConfig, path: &Path) -> Command {
    let mut command = Command::new(&config.basalt_exe);
    command.current_dir(&config.basalt_root);
    command.arg("config").arg("check").arg(path).arg("--json");
    if let Some(python) = &config.python {
        command.arg("--python").arg(python);
    }
    command
}

/// Runs the validator for `path`, blocking until it exits or `timeout`
/// elapses. A timed-out child is killed and reported as `Unavailable`.
pub fn run_validation(config: &BexeConfig, path: &Path, timeout: Duration) -> ValidationStatus {
    let cancel = std::sync::atomic::AtomicBool::new(false);
    run_validation_with_cancel(config, path, timeout, &cancel)
}

/// Like [`run_validation`], but also abandons (killing the validator child)
/// as soon as `cancel` is set, so a picker exit never leaves a validator
/// process behind.
pub fn run_validation_with_cancel(
    config: &BexeConfig,
    path: &Path,
    timeout: Duration,
    cancel: &std::sync::atomic::AtomicBool,
) -> ValidationStatus {
    let mut command = command(config, path);
    platform::isolate(&mut command);
    let mut child = match command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(_) => return ValidationStatus::Unavailable,
    };
    // Keep the validator's descendants (the Python checker) in the same
    // fate as the direct process, including when Bexe exits mid-validation.
    let mut tree_guard = platform::ProcessTreeGuard::new_for(&child);
    let stdout = Arc::new(Mutex::new(Vec::<u8>::new()));
    let stderr = Arc::new(Mutex::new(Vec::<u8>::new()));
    let stdout_reader = drain(child.stdout.take(), stdout.clone());
    let stderr_reader = drain(child.stderr.take(), stderr.clone());

    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {}
            Err(_) => break None,
        }
        if cancel.load(std::sync::atomic::Ordering::Relaxed) || started.elapsed() >= timeout {
            let _ = platform::stop(&mut child, true);
            let _ = child.wait();
            // Kill descendants before joining the readers: one holding a
            // pipe open would otherwise block the join and the job close.
            tree_guard.close();
            join_reader(stdout_reader);
            join_reader(stderr_reader);
            return ValidationStatus::Unavailable;
        }
        thread::sleep(Duration::from_millis(10));
    };
    if status.is_none() {
        // try_wait errored: reap the main process before closing the tree.
        let _ = child.wait();
    }
    tree_guard.close();
    join_reader(stdout_reader);
    join_reader(stderr_reader);
    let code = status.and_then(|status| status.code());
    // The validator writes the verdict to stdout only; stderr is drained so a
    // noisy validator cannot block on a full pipe, but it carries no verdict.
    let _ = stderr;
    let output = stdout.lock().map(|bytes| bytes.clone()).unwrap_or_default();
    interpret(code, &output)
}

fn join_reader(reader: Option<thread::JoinHandle<()>>) {
    if let Some(reader) = reader {
        let _ = reader.join();
    }
}

fn drain<R: std::io::Read + Send + 'static>(
    reader: Option<R>,
    sink: Arc<Mutex<Vec<u8>>>,
) -> Option<thread::JoinHandle<()>> {
    let mut reader = reader?;
    Some(thread::spawn(move || {
        let mut buffer = [0u8; 8192];
        loop {
            match std::io::Read::read(&mut reader, &mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(read) => {
                    if let Ok(mut sink) = sink.lock() {
                        sink.extend_from_slice(&buffer[..read]);
                    }
                }
            }
        }
    }))
}

/// Interprets a validator exit code together with its JSON output. Exit 2 is
/// always unavailable (old Basalt without `config check`, bad interpreter,
/// usage error); 0 and 1 are decided by the JSON, falling back to unavailable
/// when the output cannot be parsed.
pub fn interpret(code: Option<i32>, stdout: &[u8]) -> ValidationStatus {
    match code {
        Some(0) | Some(1) => match serde_json::from_slice::<CheckResponse>(stdout) {
            Ok(response) => {
                if response.ok && response.errors.is_empty() {
                    ValidationStatus::Valid
                } else if response.errors.is_empty() {
                    ValidationStatus::Unavailable
                } else {
                    ValidationStatus::Invalid(
                        response
                            .errors
                            .into_iter()
                            .map(|error| ValidationError {
                                path: error.path,
                                message: error.message,
                            })
                            .collect(),
                    )
                }
            }
            Err(_) => ValidationStatus::Unavailable,
        },
        _ => ValidationStatus::Unavailable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::TerminalMode;
    use std::ffi::OsString;
    use std::path::PathBuf;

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

    fn path() -> PathBuf {
        PathBuf::from("/tmp/basalt root/my config.json")
    }

    #[test]
    fn command_uses_configured_exe_root_and_python() {
        let built = command(&config(), &path());
        assert_eq!(
            built.get_program(),
            Path::new("/tmp/basalt root/bin/basalt")
        );
        assert_eq!(built.get_current_dir(), Some(Path::new("/tmp/basalt root")));
        assert_eq!(
            built.get_args().collect::<Vec<_>>(),
            vec![
                OsString::from("config"),
                OsString::from("check"),
                OsString::from("/tmp/basalt root/my config.json"),
                OsString::from("--json"),
                OsString::from("--python"),
                OsString::from("python3"),
            ]
        );
        let mut no_python = config();
        no_python.python = None;
        assert!(
            !super::command(&no_python, &path())
                .get_args()
                .any(|arg| arg == "--python")
        );
    }

    #[test]
    fn interpret_maps_exit_codes_and_json() {
        assert_eq!(
            interpret(Some(0), br#"{"file":"x","ok":true,"errors":[]}"#),
            ValidationStatus::Valid
        );
        assert_eq!(
            interpret(
                Some(1),
                br#"{"file":"x","ok":false,"errors":[{"path":"server.bogus","message":"not a server option"},{"path":"engine","message":"--nonesuch is not an engine flag"}]}"#
            ),
            ValidationStatus::Invalid(vec![
                ValidationError {
                    path: Some("server.bogus".to_owned()),
                    message: "not a server option".to_owned(),
                },
                ValidationError {
                    path: Some("engine".to_owned()),
                    message: "--nonesuch is not an engine flag".to_owned(),
                },
            ])
        );
        // A null path (file-level error) is preserved as None.
        assert_eq!(
            interpret(
                Some(1),
                br#"{"ok":false,"errors":[{"path":null,"message":"not valid JSON"}]}"#
            ),
            ValidationStatus::Invalid(vec![ValidationError {
                path: None,
                message: "not valid JSON".to_owned(),
            }])
        );
        // Exit 2: validator unavailable, whatever it printed.
        assert_eq!(
            interpret(Some(2), br#"{"ok":true,"errors":[]}"#),
            ValidationStatus::Unavailable
        );
        assert_eq!(
            interpret(Some(2), b"usage: basalt config check ..."),
            ValidationStatus::Unavailable
        );
        // Unparseable output on 0/1 and other codes are unavailable.
        assert_eq!(
            interpret(Some(0), b"not json"),
            ValidationStatus::Unavailable
        );
        assert_eq!(interpret(Some(1), b""), ValidationStatus::Unavailable);
        assert_eq!(
            interpret(Some(127), br#"{"ok":true,"errors":[]}"#),
            ValidationStatus::Unavailable
        );
        assert_eq!(interpret(None, b""), ValidationStatus::Unavailable);
        // ok=false without errors carries no detail: unavailable, not invalid.
        assert_eq!(
            interpret(Some(1), br#"{"ok":false,"errors":[]}"#),
            ValidationStatus::Unavailable
        );
    }

    #[test]
    fn blocks_launch_only_for_pending_and_invalid() {
        assert!(ValidationStatus::Pending.blocks_launch());
        assert!(ValidationStatus::Invalid(vec![]).blocks_launch());
        assert!(!ValidationStatus::Valid.blocks_launch());
        assert!(!ValidationStatus::Unavailable.blocks_launch());
    }

    #[test]
    fn revision_is_none_for_missing_files() {
        assert!(FileRevision::of(Path::new("/nonexistent/nope.json")).is_none());
    }

    #[test]
    fn revision_distinguishes_same_size_edits() {
        let temporary = tempfile::tempdir().unwrap();
        let first = temporary.path().join("a.json");
        let second = temporary.path().join("b.json");
        std::fs::write(&first, "aaaa").unwrap();
        std::fs::write(&second, "aaab").unwrap();
        let first_revision = FileRevision::of(&first).unwrap();
        let second_revision = FileRevision::of(&second).unwrap();
        assert_eq!(first_revision.len, second_revision.len);
        assert_ne!(first_revision, second_revision);
        assert_ne!(first_revision.content_hash, second_revision.content_hash);
        // Identical content is the same revision, so an unchanged edit does
        // not discard a verdict already computed for it.
        std::fs::write(&second, "aaaa").unwrap();
        assert_eq!(FileRevision::of(&second).unwrap(), first_revision);
    }

    #[cfg(unix)]
    fn write_script(dir: &Path, name: &str, body: &str) -> PathBuf {
        use std::io::Write;
        let script = dir.join(name);
        // Write and chmod the script in a short-lived child process so the
        // multi-threaded test binary never holds a writable fd to the inode,
        // preventing concurrent `fork()` calls from triggering Linux ETXTBSY.
        let mut child = Command::new("sh")
            .arg("-c")
            .arg("cat > \"$1\" && chmod 0755 \"$1\"")
            .arg("_")
            .arg(&script)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(body.as_bytes())
            .unwrap();
        let status = child.wait().unwrap();
        assert!(status.success());
        script
    }

    #[cfg(unix)]
    fn config_with_exe(exe: PathBuf) -> BexeConfig {
        BexeConfig {
            basalt_exe: exe,
            python: None,
            ..BexeConfig::default()
        }
    }

    #[cfg(unix)]
    #[test]
    fn run_validation_reports_valid_invalid_and_unavailable() {
        let temporary = tempfile::tempdir().unwrap();
        let target = temporary.path().join("basalt_config.json");
        std::fs::write(&target, "{}").unwrap();

        let valid = write_script(
            temporary.path(),
            "fake-valid",
            "#!/bin/sh\necho '{\"file\":\"x\",\"ok\":true,\"errors\":[]}'\nexit 0\n",
        );
        assert_eq!(
            run_validation(&config_with_exe(valid), &target, Duration::from_secs(5)),
            ValidationStatus::Valid
        );

        let invalid = write_script(
            temporary.path(),
            "fake-invalid",
            "#!/bin/sh\necho '{\"file\":\"x\",\"ok\":false,\"errors\":[{\"path\":\"server.bogus\",\"message\":\"not a server option\"}]}'\nexit 1\n",
        );
        assert_eq!(
            run_validation(&config_with_exe(invalid), &target, Duration::from_secs(5)),
            ValidationStatus::Invalid(vec![ValidationError {
                path: Some("server.bogus".to_owned()),
                message: "not a server option".to_owned(),
            }])
        );

        // Old Basalt without `config check`: exit 2.
        let old = write_script(
            temporary.path(),
            "fake-old",
            "#!/bin/sh\necho 'unknown subcommand' >&2\nexit 2\n",
        );
        assert_eq!(
            run_validation(&config_with_exe(old), &target, Duration::from_secs(5)),
            ValidationStatus::Unavailable
        );
        assert_eq!(
            run_validation(
                &config_with_exe(temporary.path().join("missing")),
                &target,
                Duration::from_secs(5)
            ),
            ValidationStatus::Unavailable
        );
    }

    #[cfg(unix)]
    #[test]
    fn cancellation_kills_the_validator_promptly() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let temporary = tempfile::tempdir().unwrap();
        let target = temporary.path().join("basalt_config.json");
        std::fs::write(&target, "{}").unwrap();
        let slow = write_script(
            temporary.path(),
            "fake-slow",
            "#!/bin/sh\nsleep 5\nexit 0\n",
        );
        let config = config_with_exe(slow);
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_thread = cancel.clone();
        let started = Instant::now();
        let worker = thread::spawn(move || {
            run_validation_with_cancel(&config, &target, Duration::from_secs(30), &cancel_thread)
        });
        thread::sleep(Duration::from_millis(100));
        cancel.store(true, Ordering::Relaxed);
        assert_eq!(worker.join().unwrap(), ValidationStatus::Unavailable);
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[cfg(unix)]
    #[test]
    fn run_validation_times_out_instead_of_waiting() {
        let temporary = tempfile::tempdir().unwrap();
        let target = temporary.path().join("basalt_config.json");
        std::fs::write(&target, "{}").unwrap();
        let slow = write_script(
            temporary.path(),
            "fake-slow",
            "#!/bin/sh\nsleep 5\nexit 0\n",
        );
        let started = Instant::now();
        assert_eq!(
            run_validation(&config_with_exe(slow), &target, Duration::from_millis(100)),
            ValidationStatus::Unavailable
        );
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[cfg(unix)]
    #[test]
    fn run_validation_terminates_descendant_holding_pipes() {
        let temporary = tempfile::tempdir().unwrap();
        let target = temporary.path().join("basalt_config.json");
        std::fs::write(&target, "{}").unwrap();
        let script = write_script(
            temporary.path(),
            "fake-orphan",
            "#!/bin/sh\necho '{\"file\":\"x\",\"ok\":true,\"errors\":[]}'\nsleep 30 &\nexit 0\n",
        );
        let config = config_with_exe(script);
        let (tx, rx) = std::sync::mpsc::channel();
        let started = Instant::now();
        thread::spawn(move || {
            let status = run_validation(&config, &target, Duration::from_secs(5));
            let _ = tx.send(status);
        });
        let status = rx
            .recv_timeout(Duration::from_secs(3))
            .expect("run_validation hung on descendant holding pipes open");
        assert_eq!(status, ValidationStatus::Valid);
        assert!(started.elapsed() < Duration::from_secs(3));
    }
}
