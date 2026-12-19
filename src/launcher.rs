//! Basalt process construction and direct local launches.

use crate::config::{BexeConfig, ConfigPreview};
use crate::{
    logs::{self, Logs},
    platform,
};
use std::ffi::OsString;
use std::{
    io,
    process::{Child, Command, ExitStatus, Stdio},
    sync::{Arc, Mutex},
    time::Instant,
};

/// Builds the Basalt command without reading the API key file. Forwarded
/// arguments are appended unchanged.
pub fn command(config: &BexeConfig, preview: &ConfigPreview, forwarded: &[OsString]) -> Command {
    let mut command = Command::new(&config.basalt_exe);
    command.current_dir(&config.basalt_root);
    command.arg("serve");
    if let Some(python) = &config.python {
        command.arg("--python").arg(python);
    }
    command
        .arg("--api-key-file")
        .arg(&config.api_key_file)
        .arg("--config")
        .arg(&preview.path)
        .args(forwarded);
    command
}

pub(crate) struct Server {
    child: Child,
    readers: Vec<std::thread::JoinHandle<()>>,
    stopping: Option<Instant>,
}

impl Server {
    pub(crate) fn start(
        config: &BexeConfig,
        preview: &ConfigPreview,
        logs: &Arc<Mutex<Logs>>,
    ) -> io::Result<Self> {
        let mut command = command(config, preview, &[]);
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
        let readers = vec![
            logs::drain(child.stdout.take().unwrap(), logs.clone()),
            logs::drain(child.stderr.take().unwrap(), logs.clone()),
        ];
        Ok(Self {
            child,
            readers,
            stopping: None,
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
        for reader in self.readers.drain(..) {
            let _ = reader.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::RexMode;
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
            rex: RexMode::Auto,
        }
    }

    fn preview() -> ConfigPreview {
        ConfigPreview {
            path: PathBuf::from("/tmp/basalt root/config with spaces.json"),
            host: None,
            port: None,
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

    #[test]
    fn command_preserves_paths_and_forwarded_arguments() {
        let forwarded = vec![
            OsString::from("--port"),
            OsString::from("9000"),
            OsString::from("--"),
            OsString::from("literal value"),
        ];
        let command = command(&config(), &preview(), &forwarded);
        assert_eq!(
            command.get_program(),
            Path::new("/tmp/basalt root/bin/basalt")
        );
        assert_eq!(
            command.get_current_dir(),
            Some(Path::new("/tmp/basalt root"))
        );
        let arguments: Vec<OsString> = command.get_args().map(OsString::from).collect();
        assert_eq!(
            arguments,
            vec![
                OsString::from("serve"),
                OsString::from("--python"),
                OsString::from("python3"),
                OsString::from("--api-key-file"),
                OsString::from("/tmp/basalt root/.api-key"),
                OsString::from("--config"),
                OsString::from("/tmp/basalt root/config with spaces.json"),
                OsString::from("--port"),
                OsString::from("9000"),
                OsString::from("--"),
                OsString::from("literal value"),
            ]
        );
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
}
