use reqwest::blocking::{Client, RequestBuilder};
use serde::Deserialize;
use std::{path::Path, sync::mpsc, thread, time::Duration};
use thiserror::Error;

pub const LOAD_TIMEOUT: Duration = Duration::from_secs(30 * 60);
pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Default, Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ModelStatus {
    pub value: String,
    pub error: Option<String>,
}

#[derive(Default, Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Meta {
    pub n_ctx: Option<u64>,
}

#[derive(Default, Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Model {
    pub id: String,
    pub parent: Option<String>,
    pub status: ModelStatus,
    pub asleep: bool,
    pub parked_mib: Option<u64>,
    pub running: Option<u64>,
    pub queued: Option<u64>,
    pub context_length: Option<u64>,
    pub meta: Meta,
}

#[derive(Default, Debug, Clone, Deserialize, PartialEq)]
#[serde(default)]
pub struct ModelRun {
    pub model: String,
    pub state: Option<String>,
    pub tok_s: Option<f64>,
}

#[derive(Default, Debug, Clone, PartialEq)]
pub struct ModelActivity {
    pub engine_model: Option<String>,
    pub state: Option<String>,
    pub queued: Option<u64>,
    pub running: Option<u64>,
    pub runs: Vec<ModelRun>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelState {
    Starting,
    Loading,
    Loaded,
    Reading,
    Generating,
    Asleep,
    ParkedInRam,
    Unloaded,
    Failed,
    Unavailable,
    Unknown,
}

impl ModelState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Starting => "Starting",
            Self::Loading => "Loading",
            Self::Loaded => "Loaded",
            Self::Reading => "Reading",
            Self::Generating => "Generating",
            Self::Asleep => "Asleep",
            Self::ParkedInRam => "Parked in RAM",
            Self::Unloaded => "Unloaded",
            Self::Failed => "Failed",
            Self::Unavailable | Self::Unknown => "Unavailable",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Load,
    Unload,
    Sleep,
    Wake,
}

impl Action {
    pub fn path(self) -> &'static str {
        match self {
            Self::Load => "/v1/load",
            Self::Unload => "/v1/unload",
            Self::Sleep => "/sleep",
            Self::Wake => "/wake",
        }
    }

    pub fn verb(self) -> &'static str {
        match self {
            Self::Load => "Load",
            Self::Unload => "Unload",
            Self::Sleep => "Sleep",
            Self::Wake => "Wake",
        }
    }

    pub fn pending_label(self) -> &'static str {
        match self {
            Self::Load => "Loading…",
            Self::Unload => "Unloading…",
            Self::Sleep => "Sleeping…",
            Self::Wake => "Waking…",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelCommand {
    pub model_id: String,
    pub action: Action,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingCommand {
    pub request_id: u64,
    pub model_id: String,
    pub action: Action,
}

impl Model {
    pub fn raw_loaded(&self) -> bool {
        self.status.value == "loaded"
    }

    pub fn parent_model(&self) -> Option<&str> {
        self.parent.as_deref().filter(|parent| !parent.is_empty())
    }

    pub fn context(&self) -> Option<u64> {
        self.context_length.or(self.meta.n_ctx)
    }

    fn run<'a>(&self, activity: Option<&'a ModelActivity>) -> Option<&'a ModelRun> {
        activity?
            .runs
            .iter()
            .find(|run| run.model == self.id && !run.model.is_empty())
    }

    fn current(&self, activity: Option<&ModelActivity>) -> bool {
        activity.is_some_and(|activity| {
            activity
                .engine_model
                .as_deref()
                .is_some_and(|id| id == self.id)
        })
    }

    pub fn state(&self, activity: Option<&ModelActivity>) -> ModelState {
        match self.status.value.as_str() {
            "loading" => return ModelState::Loading,
            "starting" => return ModelState::Starting,
            "failed" => return ModelState::Failed,
            "unavailable" => return ModelState::Unavailable,
            _ => {}
        }
        // Basalt's console treats a numeric parked_mib as the RAM-resident
        // state, independently of the loaded/asleep flag. A parked row can
        // still say unloaded, so this check precedes that state.
        if self.parked_mib.is_some() {
            return ModelState::ParkedInRam;
        }
        if self.status.value == "unloaded" {
            return ModelState::Unloaded;
        }
        if !self.raw_loaded() {
            return ModelState::Unknown;
        }
        if self.asleep {
            return ModelState::Asleep;
        }
        let live = self
            .run(activity)
            .and_then(|run| run.state.as_deref())
            .or_else(|| {
                self.current(activity)
                    .then(|| activity?.state.as_deref())
                    .flatten()
            });
        match live {
            Some("generating") => ModelState::Generating,
            Some("reading") => ModelState::Reading,
            _ => ModelState::Loaded,
        }
    }

    /// Match the web console's per-model counters first, then its current-model
    /// live fallback. An observed generating/reading state is always busy.
    pub fn busy(&self, activity: Option<&ModelActivity>) -> bool {
        if matches!(
            self.state(activity),
            ModelState::Reading | ModelState::Generating
        ) {
            return true;
        }
        if let Some(running) = self.running {
            let queued = self.queued.is_some_and(|queued| queued > 0)
                || (self.queued.is_none()
                    && self.current(activity)
                    && activity
                        .is_some_and(|activity| activity.queued.is_some_and(|queued| queued > 0)));
            return running > 0 || queued;
        }
        self.current(activity)
            && activity.is_some_and(|activity| {
                matches!(activity.state.as_deref(), Some("reading" | "generating"))
                    || activity.queued.is_some_and(|queued| queued > 0)
            })
    }

    pub fn counts(&self, activity: Option<&ModelActivity>) -> (Option<u64>, Option<u64>) {
        if self.running.is_some() {
            let queued = self.queued.or_else(|| {
                if self.current(activity) {
                    activity?.queued
                } else {
                    None
                }
            });
            return (self.running, queued);
        }
        if self.raw_loaded()
            && self.current(activity)
            && let Some(activity) = activity
        {
            return (activity.running, activity.queued);
        }
        (None, None)
    }

    pub fn actions(&self, activity: Option<&ModelActivity>, controls_blocked: bool) -> Vec<Action> {
        if controls_blocked || self.busy(activity) || self.parent_model().is_some() {
            return Vec::new();
        }
        match self.state(activity) {
            ModelState::Loaded => vec![Action::Unload, Action::Sleep],
            ModelState::Asleep => vec![Action::Wake, Action::Unload],
            ModelState::ParkedInRam => vec![Action::Load, Action::Unload],
            ModelState::Unloaded => vec![Action::Load],
            ModelState::Failed if self.status.error.as_deref().is_none_or(str::is_empty) => {
                vec![Action::Load]
            }
            _ => Vec::new(),
        }
    }

    pub fn primary_action(
        &self,
        activity: Option<&ModelActivity>,
        controls_blocked: bool,
    ) -> Option<Action> {
        let actions = self.actions(activity, controls_blocked);
        if actions.contains(&Action::Wake) {
            Some(Action::Wake)
        } else if actions.contains(&Action::Load) {
            Some(Action::Load)
        } else {
            None
        }
    }
}

pub fn controls_blocked(models: &[Model], activity: Option<&ModelActivity>, pending: bool) -> bool {
    pending
        || models.iter().any(|model| {
            matches!(
                model.state(activity),
                ModelState::Starting | ModelState::Loading
            )
        })
}

pub fn controls_blocked_with_initialization(
    models: &[Model],
    activity: Option<&ModelActivity>,
    pending: bool,
    initializing: bool,
) -> bool {
    initializing || controls_blocked(models, activity, pending)
}

pub fn api_url(host: Option<&str>, port: u16) -> Option<String> {
    let host = match host.unwrap_or_default() {
        "" | "0.0.0.0" | "localhost" => "127.0.0.1",
        "::" => "::1",
        value => value,
    };
    let address = host
        .parse::<std::net::IpAddr>()
        .ok()
        .map(|ip| std::net::SocketAddr::new(ip, port))?;
    Some(format!("http://{address}"))
}

pub fn read_api_key(path: &Path) -> String {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .trim_start_matches('\u{feff}')
        .lines()
        .next()
        .unwrap_or("")
        .trim()
        .to_owned()
}

/// Whether `path` holds a usable API key: the file opens and its first line
/// is non-empty after stripping a BOM and surrounding whitespace. A missing
/// file or an empty first line means "no key configured": callers must not
/// pass `--api-key-file`, which Basalt rejects in both cases. A file that
/// exists but cannot be opened or read is reported as configured so Basalt
/// fails fast with the real OS error instead of silently starting
/// without authentication.
pub fn api_key_configured(path: &Path) -> bool {
    use std::io::{BufRead, BufReader, ErrorKind};
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return false,
        Err(_) => return true,
    };
    let mut first_line = String::new();
    match BufReader::new(file).read_line(&mut first_line) {
        Ok(_) => !first_line.trim_start_matches('\u{feff}').trim().is_empty(),
        Err(_) => true,
    }
}

#[derive(Debug, Error)]
pub enum ModelError {
    #[error("HTTP {status}: {message}")]
    Http { status: u16, message: String },
    #[error("request timed out")]
    Timeout,
    #[error("operation unsupported")]
    Unsupported,
    #[error("command refused: {0}")]
    Refused(String),
    #[error("connection failed: {0}")]
    Connection(String),
    #[error("model control is already pending")]
    AlreadyPending,
    #[error("model control is stopped")]
    Stopped,
}

#[derive(Debug)]
pub struct CommandResult {
    pub request_id: u64,
    pub result: Result<(), ModelError>,
}

struct Command {
    request_id: u64,
    model_id: String,
    action: Action,
}

fn error_message(status: reqwest::StatusCode, body: &str) -> String {
    let json = serde_json::from_str::<serde_json::Value>(body).ok();
    json.as_ref()
        .and_then(|value| {
            value
                .get("error")
                .and_then(|error| {
                    error
                        .get("message")
                        .and_then(serde_json::Value::as_str)
                        .or_else(|| error.as_str())
                })
                .or_else(|| value.get("message").and_then(serde_json::Value::as_str))
                .or_else(|| value.get("reason").and_then(serde_json::Value::as_str))
                .or_else(|| value.get("status").and_then(serde_json::Value::as_str))
        })
        .map(str::to_owned)
        .or_else(|| {
            let body = body.trim();
            (!body.is_empty()).then(|| body.chars().take(512).collect())
        })
        .unwrap_or_else(|| status.canonical_reason().unwrap_or("request failed").into())
}

pub(crate) fn authenticate(request: RequestBuilder, key: &str) -> RequestBuilder {
    if key.is_empty() {
        request
    } else {
        request.bearer_auth(key)
    }
}

fn perform(
    client: &Client,
    url: &str,
    key: &str,
    command: &Command,
    timeout: Duration,
) -> Result<(), ModelError> {
    let response = authenticate(client.post(format!("{url}{}", command.action.path())), key)
        .json(&serde_json::json!({ "model": command.model_id }))
        .timeout(timeout)
        .send()
        .map_err(|error| {
            if error.is_timeout() {
                ModelError::Timeout
            } else {
                ModelError::Connection(error.to_string())
            }
        })?;
    let status = response.status();
    let body = response
        .text()
        .map_err(|error| ModelError::Connection(error.to_string()))?;
    if !status.is_success() {
        return Err(ModelError::Http {
            status: status.as_u16(),
            message: error_message(status, &body),
        });
    }
    let payload = serde_json::from_str::<serde_json::Value>(&body).ok();
    let command_status = payload
        .as_ref()
        .and_then(|value| value.get("status"))
        .and_then(serde_json::Value::as_str);
    match command_status {
        Some("unsupported") => Err(ModelError::Unsupported),
        Some("busy" | "failed") => Err(ModelError::Refused(
            command_status.unwrap_or("refused").into(),
        )),
        _ => Ok(()),
    }
}

pub struct Controller {
    commands: mpsc::SyncSender<Command>,
    results: mpsc::Receiver<CommandResult>,
    stop: mpsc::Sender<()>,
    worker: Option<thread::JoinHandle<()>>,
    pending: Option<PendingCommand>,
    next_id: u64,
    stopping: bool,
}

impl Controller {
    pub fn start(host: Option<&str>, port: u16, key: String) -> Self {
        Self::start_with_timeouts(host, port, key, LOAD_TIMEOUT, COMMAND_TIMEOUT)
    }

    fn start_with_timeouts(
        host: Option<&str>,
        port: u16,
        key: String,
        load_timeout: Duration,
        command_timeout: Duration,
    ) -> Self {
        let (commands, command_rx) = mpsc::sync_channel(1);
        let (result_tx, results) = mpsc::channel();
        let (stop, shutdown) = mpsc::channel();
        let url = api_url(host, port);
        // The client is built inside the worker thread so no synchronous
        // construction ever runs on the calling (TUI) thread.
        let worker = thread::spawn(move || {
            let setup: Result<(Client, String), String> = (|| {
                let url = url.ok_or_else(|| "invalid API address".to_owned())?;
                let client =
                    crate::update_check::local_client().map_err(|error| error.to_string())?;
                Ok((client, url))
            })();
            loop {
                if shutdown.try_recv().is_ok() {
                    break;
                }
                let command = match command_rx.recv_timeout(Duration::from_millis(100)) {
                    Ok(command) => command,
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                };
                if shutdown.try_recv().is_ok() {
                    break;
                }
                let result = match &setup {
                    Ok((client, url)) => perform(
                        client,
                        url,
                        &key,
                        &command,
                        if command.action == Action::Load {
                            load_timeout
                        } else {
                            command_timeout
                        },
                    ),
                    Err(message) => Err(ModelError::Connection(message.clone())),
                };
                if result_tx
                    .send(CommandResult {
                        request_id: command.request_id,
                        result,
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            commands,
            results,
            stop,
            worker: Some(worker),
            pending: None,
            next_id: 1,
            stopping: false,
        }
    }

    pub fn request(&mut self, model_id: &str, action: Action) -> Result<u64, ModelError> {
        if self.stopping {
            return Err(ModelError::Stopped);
        }
        if self.pending.is_some() {
            return Err(ModelError::AlreadyPending);
        }
        let request_id = self.next_id;
        self.next_id += 1;
        let pending = PendingCommand {
            request_id,
            model_id: model_id.to_owned(),
            action,
        };
        self.pending = Some(pending);
        if self
            .commands
            .try_send(Command {
                request_id,
                model_id: model_id.to_owned(),
                action,
            })
            .is_err()
        {
            self.pending = None;
            return Err(ModelError::Stopped);
        }
        Ok(request_id)
    }

    pub fn pending(&self) -> Option<&PendingCommand> {
        self.pending.as_ref()
    }

    pub fn poll(&mut self) -> Option<CommandResult> {
        if self.stopping {
            return None;
        }
        loop {
            match self.results.try_recv() {
                Ok(result) => {
                    if self
                        .pending
                        .as_ref()
                        .is_some_and(|pending| pending.request_id == result.request_id)
                    {
                        self.pending = None;
                        return Some(result);
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {
                    if self
                        .worker
                        .as_ref()
                        .is_some_and(thread::JoinHandle::is_finished)
                        && self.pending.is_some()
                    {
                        let pending = self.pending.take()?;
                        return Some(CommandResult {
                            request_id: pending.request_id,
                            result: Err(ModelError::Connection(
                                "model control worker stopped".into(),
                            )),
                        });
                    }
                    return None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    let pending = self.pending.take()?;
                    return Some(CommandResult {
                        request_id: pending.request_id,
                        result: Err(ModelError::Connection(
                            "model control worker stopped".into(),
                        )),
                    });
                }
            }
        }
    }

    /// Stops accepting work without waiting for an in-flight HTTP request.
    pub fn stop(&mut self) {
        if !self.stopping {
            self.stopping = true;
            let _ = self.stop.send(());
        }
        self.pending = None;
    }
}

impl Drop for Controller {
    fn drop(&mut self) {
        self.stop();
        // Dropping a JoinHandle detaches it. An in-flight request must not
        // delay server shutdown or terminal restoration.
        self.worker.take();
    }
}

#[cfg(test)]
mod tests;
