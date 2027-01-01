use crate::models::{Model, ModelActivity, ModelRun, api_url, authenticate};
use reqwest::blocking::Client;
use serde::Deserialize;
use std::{sync::mpsc, thread, time::Duration};

#[derive(Default, Clone, Deserialize)]
#[serde(default)]
pub struct Health {
    pub model: Option<String>,
    pub loaded: bool,
    pub loading: bool,
    pub percent: Option<f64>,
    pub status: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Metrics {
    pub live: Live,
    pub engine: Engine,
    pub requests: Vec<Request>,
    pub history: History,
    pub totals: Totals,
    pub best: Best,
    pub hardware: Option<Hardware>,
    pub hardware_static: Option<HardwareStatic>,
    pub experts_map: Option<ExpertsMap>,
}

#[derive(Clone, Default, Deserialize)]
#[serde(default)]
pub struct ExpertsMap {
    pub kind: Option<String>, // "weights" for dense, "experts" for MoE
    pub total: Option<u64>,   // layer-expert pairs for MoE, bytes for dense
    pub window_s: Option<f64>,
    #[serde(deserialize_with = "map_samples")]
    pub tier: Vec<u8>, // 0 = VRAM, 1 = Peer PCIe, 2 = CPU/RAM, 3 = SSD
    #[serde(deserialize_with = "map_samples")]
    pub routed: Vec<f64>, // lookups/sec per cell (MoE)
    #[serde(deserialize_with = "map_samples")]
    pub recent: Vec<f64>, // decayed recent lookups per cell (MoE)
}

// A null series means no samples, distinct from a series of measured zeros.
fn map_samples<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<T>, D::Error> {
    Ok(Option::<Vec<T>>::deserialize(deserializer)?.unwrap_or_default())
}

#[derive(Clone, Default, Deserialize)]
#[serde(default)]
pub struct Spill {
    pub experts: Option<u64>,
    pub bytes: Option<u64>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Live {
    pub state: Option<String>,
    pub load: Option<Load>,
    pub kv: Option<Kv>,
    pub models: Vec<ModelRun>,
    pub tok_s: Option<f64>,
    pub prefill_tok_s_mean: Option<f64>,
    pub queued: Option<u64>,
    pub slots: Option<Slots>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Load {
    pub kind: Option<String>,
    pub percent: Option<f64>,
    pub gib: Option<f64>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Kv {
    pub used_tokens: Option<u64>,
    pub capacity_tokens: Option<u64>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Engine {
    pub model: Option<String>,
    pub version: Option<String>,
    pub commit: Option<String>,
    pub gpu_weight_bytes: Option<u64>,
    pub host_weight_bytes: Option<u64>,
    pub host_embedding_bytes: Option<u64>,
    pub host_vision_bytes: Option<u64>,
    pub expert_slots: Option<u64>,
    pub expert_total: Option<u64>,
    pub spill: Option<Spill>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct History {
    pub tok_s: Vec<Option<f64>>,
    pub prefill_tok_s_mean: Vec<Option<f64>>,
}

#[derive(Deserialize)]
pub struct Request {
    pub decode_tok_s: Option<f64>,
    pub prompt_tokens: Option<u64>,
    pub reused: Option<u64>,
    pub prompt_ms: Option<f64>,
    pub output_tokens: Option<u64>,
    pub hit_rate: Option<f64>,
    pub pcie_share: Option<f64>,
    pub ssd_share: Option<f64>,
}

impl Request {
    fn read_rate(&self) -> Option<f64> {
        let read = self.prompt_tokens?.checked_sub(self.reused?)?;
        let ms = self.prompt_ms?;
        (read >= 512 && ms > 0.).then_some(read as f64 * 1000. / ms)
    }
}

#[derive(Default, Deserialize)]
pub struct Best {
    pub decode: Option<BestRate>,
    pub prefill: Option<BestRate>,
}

#[derive(Clone, Copy, Deserialize)]
pub struct BestRate {
    pub tok_s: Option<f64>,
}

#[derive(Default, Debug, PartialEq)]
pub struct Rate {
    pub value: Option<f64>,
    pub source: &'static str,
    pub live: bool,
}

impl Metrics {
    pub fn recent_prefill(&self) -> Option<f64> {
        self.requests
            .iter()
            .filter_map(Request::read_rate)
            .reduce(f64::max)
    }

    // Match the web console's drawHero and realRead rules. Requests are newest first.
    pub fn rates(&self) -> [Rate; 2] {
        let decode = match (self.live.state.as_deref(), self.live.tok_s) {
            (Some("generating"), Some(v)) => Rate {
                value: Some(v),
                source: "last 2 s",
                live: true,
            },
            _ => Rate {
                value: self.requests.iter().find_map(|r| r.decode_tok_s),
                source: "last request",
                live: false,
            },
        };
        let prefill = match (self.live.state.as_deref(), self.live.prefill_tok_s_mean) {
            (Some("reading"), Some(v)) if v > 0. => Rate {
                value: Some(v),
                source: "live mean",
                live: true,
            },
            _ => self
                .requests
                .iter()
                .enumerate()
                .find_map(|(i, r)| {
                    r.read_rate().map(|value| Rate {
                        value: Some(value),
                        source: if i == 0 { "last request" } else { "last read" },
                        live: false,
                    })
                })
                .unwrap_or_default(),
        };
        [decode, prefill]
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Slots {
    pub active: Option<u64>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Totals {
    pub requests: Option<u64>,
    pub prompt: Option<u64>,
    pub reused: Option<u64>,
    pub written: Option<u64>,
    pub prompt_ms: Option<f64>,
    pub decode_ms: Option<f64>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Hardware {
    pub gpus: Option<Vec<Gpu>>,
    pub cpu: Option<f64>,
    pub ram_used: Option<u64>,
    pub ram_total: Option<u64>,
    pub disk_read_mb: Option<f64>,
    pub ram_parts: Option<RamParts>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct RamParts {
    pub experts: Option<u64>,
    pub page_cache: Option<u64>,
    pub other: Option<u64>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct HardwareStatic {
    pub gpus: Option<Vec<StaticGpu>>,
    pub cpu_name: Option<String>,
    pub cores: Option<u64>,
    pub threads: Option<u64>,
    pub driver: Option<String>,
    pub cuda: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct StaticGpu {
    pub index: Option<u64>,
    pub name: Option<String>,
    pub bus: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Gpu {
    pub index: Option<u64>,
    pub name: Option<String>,
    pub util: Option<f64>,
    pub temp: Option<f64>,
    pub power: Option<f64>,
    pub power_limit: Option<f64>,
    pub mem_used: Option<u64>,
    pub mem_total: Option<u64>,
    pub pcie_gen: Option<u64>,
    pub pcie_gen_max: Option<u64>,
    pub pcie_width: Option<u64>,
    pub pcie_rx_mb: Option<f64>,
    pub pcie_tx_mb: Option<f64>,
    pub sm_clock: Option<u64>,
    pub mem_clock: Option<u64>,
    pub throttle: Option<String>,
}

#[derive(Default)]
pub struct Snapshot {
    pub health: Option<Health>,
    pub metrics: Option<Metrics>,
    pub models: Option<Vec<Model>>,
    pub unauthorized: bool,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ModelsResponse {
    data: Option<Vec<Model>>,
    models: Option<Vec<Model>>,
}

impl ModelsResponse {
    fn into_models(self) -> Vec<Model> {
        self.data
            .filter(|models| !models.is_empty())
            .or(self.models)
            .unwrap_or_default()
            .into_iter()
            .filter(|model| !model.id.is_empty())
            .collect()
    }
}

impl ModelActivity {
    pub fn from_metrics(metrics: &Metrics) -> Self {
        Self {
            engine_model: metrics.engine.model.clone(),
            state: metrics.live.state.clone(),
            queued: metrics.live.queued,
            running: metrics.live.slots.as_ref().and_then(|slots| slots.active),
            runs: metrics.live.models.clone(),
        }
    }
}

impl Snapshot {
    /// Missing activity data leaves the terminal's previous state intact.
    pub fn busy(&self) -> Option<bool> {
        let active = |state: Option<&str>| {
            matches!(
                state,
                Some("starting" | "loading" | "reading" | "generating")
            )
        };
        if self
            .health
            .as_ref()
            .is_some_and(|h| h.loading || h.status == "starting")
            || self
                .models
                .iter()
                .flatten()
                .any(|m| active(Some(&m.status.value)) || m.running > Some(0) || m.queued > Some(0))
        {
            return Some(true);
        }
        let live = &self.metrics.as_ref()?.live;
        let running = live.slots.as_ref().and_then(|s| s.active);
        if active(live.state.as_deref())
            || live.models.iter().any(|m| active(m.state.as_deref()))
            || running > Some(0)
            || live.queued > Some(0)
        {
            return Some(true);
        }
        match live.state.as_deref() {
            Some("idle" | "asleep" | "unloaded") => Some(false),
            None if running == Some(0) && live.queued == Some(0) => Some(false),
            _ => None,
        }
    }

    pub fn state(&self) -> String {
        let Some(h) = &self.health else {
            return "Connecting".into();
        };
        if h.loading {
            return h
                .percent
                .map_or("Loading".into(), |n| format!("Loading {n:.0}%"));
        }
        if h.status == "starting" {
            return "Starting".into();
        }
        if !h.loaded {
            return "Unloaded".into();
        }
        match self.metrics.as_ref().and_then(|m| m.live.state.as_deref()) {
            Some("idle") | None => "Ready".into(),
            Some(state) => state.to_owned(),
        }
    }
}

fn should_stop(shutdown: &mpsc::Receiver<()>) -> bool {
    !matches!(shutdown.try_recv(), Err(mpsc::TryRecvError::Empty))
}

fn sample_until_stopped(
    client: &Client,
    url: &str,
    key: &str,
    shutdown: &mpsc::Receiver<()>,
) -> Option<Snapshot> {
    if should_stop(shutdown) {
        return None;
    }
    let mut snapshot = Snapshot::default();
    let Ok(response) = client.get(format!("{url}/health")).send() else {
        return (!should_stop(shutdown)).then_some(snapshot);
    };
    if !matches!(response.status().as_u16(), 200 | 503) {
        return (!should_stop(shutdown)).then_some(snapshot);
    }
    snapshot.health = response.json().ok();
    if snapshot.health.is_none() {
        return (!should_stop(shutdown)).then_some(snapshot);
    }
    if should_stop(shutdown) {
        return None;
    }
    if let Ok(response) = authenticate(client.get(format!("{url}/metrics")), key).send() {
        snapshot.unauthorized |= matches!(response.status().as_u16(), 401 | 403);
        if response.status().is_success() {
            snapshot.metrics = response.json().ok()
        }
    }
    if should_stop(shutdown) {
        return None;
    }
    if let Ok(response) = authenticate(client.get(format!("{url}/v1/models")), key).send() {
        snapshot.unauthorized |= matches!(response.status().as_u16(), 401 | 403);
        if response.status().is_success() {
            snapshot.models = response
                .json::<ModelsResponse>()
                .ok()
                .map(ModelsResponse::into_models);
        }
    }
    (!should_stop(shutdown)).then_some(snapshot)
}

#[cfg(test)]
fn sample(client: &Client, url: &str, key: &str) -> Snapshot {
    let (_stop, shutdown) = mpsc::channel();
    sample_until_stopped(client, url, key, &shutdown).unwrap()
}

pub struct Monitor {
    samples: mpsc::Receiver<Snapshot>,
    stop: mpsc::Sender<()>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Monitor {
    pub fn start(host: Option<&str>, port: u16, key: String) -> Self {
        let url = api_url(host, port);
        let (send, samples) = mpsc::sync_channel(1);
        let (stop, shutdown) = mpsc::channel();
        let worker = thread::spawn(move || {
            let Ok(client) = crate::update_check::local_client_builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_millis(750))
                .build()
            else {
                return;
            };
            let Some(url) = url else { return };
            while let Some(snapshot) = sample_until_stopped(&client, &url, &key, &shutdown) {
                let _ = send.try_send(snapshot);
                if !matches!(
                    shutdown.recv_timeout(Duration::from_secs(1)),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    break;
                }
            }
        });
        Self {
            samples,
            stop,
            worker: Some(worker),
        }
    }
    pub fn latest(&self) -> Option<Snapshot> {
        self.samples.try_recv().ok()
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        // Dropping a JoinHandle detaches it. An in-flight HTTP request must not
        // delay shutdown or terminal restoration.
        self.worker.take();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn activity_tracks_all_models_and_preserves_unknown_samples() {
        let mut sample = Snapshot::default();
        assert_eq!(sample.busy(), None);
        for (live, expected) in [
            (r#"{}"#, None),
            (r#"{"queued":0}"#, None),
            (r#"{"state":"idle"}"#, Some(false)),
            (r#"{"state":"unloaded"}"#, Some(false)),
            (r#"{"state":"reading"}"#, Some(true)),
            (r#"{"state":"generating"}"#, Some(true)),
            (r#"{"state":"idle","queued":1}"#, Some(true)),
            (r#"{"slots":{"active":1}}"#, Some(true)),
            (
                r#"{"state":"idle","models":[{"state":"reading"}]}"#,
                Some(true),
            ),
            (r#"{"slots":{"active":0},"queued":0}"#, Some(false)),
        ] {
            sample.metrics = Some(Metrics {
                live: serde_json::from_str(live).unwrap(),
                ..Default::default()
            });
            assert_eq!(sample.busy(), expected, "{live}");
        }
        sample.health = Some(Health {
            loading: true,
            ..Default::default()
        });
        assert_eq!(sample.busy(), Some(true));
        sample.health = None;
        sample.models = Some(serde_json::from_str(r#"[{"id":"b","running":1}]"#).unwrap());
        assert_eq!(sample.busy(), Some(true));
    }

    #[test]
    fn loading_is_distinct_from_ready() {
        let mut s = Snapshot {
            health: Some(
                serde_json::from_str(r#"{"status":"ok","loading":true,"percent":42}"#).unwrap(),
            ),
            ..Default::default()
        };
        assert_eq!(s.state(), "Loading 42%");
        s.health = Some(serde_json::from_str(r#"{"status":"ok","loaded":true}"#).unwrap());
        assert_eq!(s.state(), "Ready");
        s.metrics=Some(serde_json::from_str(r#"{"live":{"state":"generating","tok_s":1.5},"hardware":{"gpus":[{"util":0},{}]}}"#).unwrap());
        assert_eq!(s.state(), "generating");
        let g = s.metrics.unwrap().hardware.unwrap().gpus.unwrap();
        assert_eq!(g[0].util, Some(0.));
        assert_eq!(g[1].util, None);
    }

    #[test]
    fn rates_follow_live_phases_and_skip_small_cached_reads() {
        let mut m: Metrics = serde_json::from_str(
            r#"{
            "live":{"state":"reading","tok_s":30,"prefill_tok_s_mean":41000},
            "requests":[{"decode_tok_s":566,"prompt_tokens":1500,"reused":989,"prompt_ms":1},
                        {"prompt_tokens":1024,"reused":512,"prompt_ms":20}]
        }"#,
        )
        .unwrap();
        let [decode, prefill] = m.rates();
        assert_eq!(decode.value, Some(566.));
        assert!(!decode.live);
        assert!(prefill.live);
        assert_eq!(prefill.value, Some(41000.));
        m.live.state = Some("generating".into());
        let [decode, prefill] = m.rates();
        assert_eq!(decode.value, Some(30.));
        assert!(decode.live);
        assert_eq!(prefill.source, "last read");
        assert_eq!(prefill.value, Some(25600.));
        assert_eq!(Metrics::default().rates()[0].value, None);
    }

    #[test]
    fn stats_distinguish_server_records_from_fastest_recent_read() {
        let m: Metrics = serde_json::from_str(
            r#"{
            "best":{"decode":{"tok_s":120},"prefill":{"tok_s":4000}},
            "totals":{"requests":4,"prompt":2400,"written":98,"decode_ms":90.5},
            "requests":[{"output_tokens":32,"prompt_tokens":512,"prompt_ms":200},
                        {"prompt_tokens":1024,"reused":512,"prompt_ms":160},
                        {"prompt_tokens":512,"reused":1,"prompt_ms":1},
                        {"prompt_tokens":1024,"prompt_ms":0}]
        }"#,
        )
        .unwrap();
        assert_eq!(m.best.decode.unwrap().tok_s, Some(120.));
        assert_eq!(m.best.prefill.unwrap().tok_s, Some(4000.));
        assert_eq!(m.requests[0].read_rate(), None);
        assert_eq!(m.recent_prefill(), Some(3200.));
        assert_eq!(m.requests[0].output_tokens, Some(32));
        assert_eq!(m.totals.decode_ms, Some(90.5));
        assert_eq!(m.totals.reused, None);
        assert_eq!(Metrics::default().recent_prefill(), None);
    }

    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::mpsc::Receiver,
    };

    fn reply(status: u16, body: &str) -> String {
        format!(
            "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    fn sequence(replies: Vec<String>) -> (String, Receiver<Vec<String>>, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (send, receive) = mpsc::channel();
        let handle = thread::spawn(move || {
            let mut requests = Vec::new();
            for reply in replies {
                let (mut stream, _) = listener.accept().unwrap();
                let mut bytes = Vec::new();
                let mut buffer = [0; 1024];
                while !bytes.windows(4).any(|window| window == b"\r\n\r\n") {
                    let read = stream.read(&mut buffer).unwrap();
                    if read == 0 {
                        break;
                    }
                    bytes.extend_from_slice(&buffer[..read]);
                }
                requests.push(String::from_utf8_lossy(&bytes).into_owned());
                let _ = stream.write_all(reply.as_bytes());
            }
            let _ = send.send(requests);
        });
        (url, receive, handle)
    }

    #[test]
    fn drop_detaches_in_flight_request() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (arrived_tx, arrived_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let handle = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let _ = arrived_tx.send(());
            let _ = release_rx.recv_timeout(Duration::from_secs(5));
            drop(stream);
        });
        let monitor = Monitor::start(Some("127.0.0.1"), port, String::new());
        arrived_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("monitor request did not reach listener");
        let started = std::time::Instant::now();
        drop(monitor);
        assert!(
            started.elapsed() < Duration::from_millis(200),
            "Monitor::drop waited for in-flight HTTP request: {:?}",
            started.elapsed()
        );
        let _ = release_tx.send(());
        handle.join().unwrap();
    }

    #[test]
    fn sample_stops_after_shutdown_without_follow_up_requests() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (stop, shutdown) = mpsc::channel();
        let (arrived_tx, arrived_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let handle = thread::spawn(move || {
            let mut count = 0usize;
            let (mut stream, _) = listener.accept().unwrap();
            count += 1;
            let mut bytes = Vec::new();
            let mut buffer = [0; 1024];
            while !bytes.windows(4).any(|window| window == b"\r\n\r\n") {
                let read = stream.read(&mut buffer).unwrap();
                if read == 0 {
                    break;
                }
                bytes.extend_from_slice(&buffer[..read]);
            }
            let _ = arrived_tx.send(());
            let _ = release_rx.recv_timeout(Duration::from_secs(5));
            let _ = stream.write_all(reply(200, r#"{"status":"ok","loaded":true}"#).as_bytes());
            drop(stream);
            let _ = done_rx.recv_timeout(Duration::from_secs(5));
            listener.set_nonblocking(true).unwrap();
            while let Ok((stream, _)) = listener.accept() {
                count += 1;
                drop(stream);
            }
            count
        });
        let worker = thread::spawn(move || {
            let client = crate::update_check::local_client_builder()
                .timeout(Duration::from_millis(750))
                .build()
                .unwrap();
            let result = sample_until_stopped(&client, &url, "", &shutdown);
            let _ = done_tx.send(());
            result
        });
        arrived_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        stop.send(()).unwrap();
        release_tx.send(()).unwrap();
        assert!(worker.join().unwrap().is_none());
        assert_eq!(handle.join().unwrap(), 1);
    }

    #[test]
    fn sample_without_key_omits_authorization() {
        let (url, requests, handle) = sequence(vec![
            reply(200, r#"{"status":"ok","loaded":true}"#),
            reply(200, "{}"),
            reply(200, r#"{"data":[]}"#),
        ]);
        let client = crate::update_check::local_client_builder().build().unwrap();
        assert!(sample(&client, &url, "").models.is_some());
        for request in requests.recv().unwrap() {
            assert!(!request.to_ascii_lowercase().contains("authorization:"));
        }
        handle.join().unwrap();
    }

    #[test]
    fn sample_reads_models_and_live_activity_with_authentication() {
        let (url, requests, handle) = sequence(vec![
            reply(200, r#"{"status":"ok","loaded":true,"model":"a"}"#),
            reply(
                200,
                r#"{"engine":{"model":"a"},"live":{"state":"generating","queued":1,"slots":{"active":1},"models":[{"model":"a","state":"generating"}]}}"#,
            ),
            reply(
                200,
                r#"{"data":[{"id":"a","status":{"value":"loaded"},"context_length":8192,"running":1,"queued":1}]}"#,
            ),
        ]);
        let client = crate::update_check::local_client_builder()
            .timeout(Duration::from_millis(750))
            .build()
            .unwrap();
        let snapshot = sample(&client, &url, "secret");
        let models = snapshot.models.as_ref().unwrap();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "a");
        assert_eq!(models[0].context(), Some(8192));
        let activity = ModelActivity::from_metrics(snapshot.metrics.as_ref().unwrap());
        assert_eq!(activity.engine_model.as_deref(), Some("a"));
        assert_eq!(activity.running, Some(1));
        assert!(!snapshot.unauthorized);
        let requests = requests.recv().unwrap();
        assert!(requests[0].starts_with("GET /health "));
        assert!(requests[1].starts_with("GET /metrics "));
        assert!(requests[2].starts_with("GET /v1/models "));
        for request in &requests[1..] {
            assert!(
                request
                    .lines()
                    .any(|line| line.eq_ignore_ascii_case("authorization: Bearer secret"))
            );
        }
        handle.join().unwrap();
    }

    #[test]
    fn models_response_accepts_basalt_data_and_models_fields() {
        let response: ModelsResponse = serde_json::from_str(
            r#"{"object":"list","data":[{"id":"a","status":{"value":"unloaded"}}],"models":[{"id":"a","status":{"value":"unloaded"}}]}"#,
        )
        .unwrap();
        let models = response.into_models();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "a");

        let fallback: ModelsResponse =
            serde_json::from_str(r#"{"models":[{"id":"b","status":{"value":"unloaded"}}]}"#)
                .unwrap();
        let models = fallback.into_models();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "b");
    }

    #[test]
    fn sample_marks_models_authorization_failure() {
        let (url, requests, handle) = sequence(vec![
            reply(200, r#"{"status":"ok","loaded":true}"#),
            reply(200, "{}"),
            reply(401, r#"{"error":{"message":"missing or wrong API key"}}"#),
        ]);
        let client = crate::update_check::local_client_builder().build().unwrap();
        let snapshot = sample(&client, &url, "wrong");
        assert!(snapshot.unauthorized);
        assert!(snapshot.models.is_none());
        let _ = requests.recv().unwrap();
        handle.join().unwrap();
    }

    #[test]
    fn deserializes_live_load_and_kv() {
        let metrics: Metrics = serde_json::from_str(
            r#"{"live":{
                "load":{"kind":"weights","percent":42,"gib":12.3},
                "kv":{"used_tokens":8192,"capacity_tokens":32768}
            }}"#,
        )
        .unwrap();
        let load = metrics.live.load.unwrap();
        assert_eq!(load.kind.as_deref(), Some("weights"));
        assert_eq!(load.percent, Some(42.0));
        assert_eq!(load.gib, Some(12.3));
        let kv = metrics.live.kv.unwrap();
        assert_eq!(kv.used_tokens, Some(8192));
        assert_eq!(kv.capacity_tokens, Some(32768));
    }

    #[test]
    fn deserializes_optional_live_metrics_without_inventing_zeros() {
        let metrics: Metrics = serde_json::from_str(
            r#"{"live":{"load":{"kind":"wake"},"kv":{"used_tokens":0,"capacity_tokens":null}},
                "experts_map":{"kind":"experts","tier":[1],"routed":null,"recent":[0]}}"#,
        )
        .unwrap();
        let load = metrics.live.load.unwrap();
        assert_eq!(load.kind.as_deref(), Some("wake"));
        assert!(load.percent.is_none() && load.gib.is_none());
        let kv = metrics.live.kv.unwrap();
        assert_eq!(kv.used_tokens, Some(0));
        assert!(kv.capacity_tokens.is_none());
        let map = metrics.experts_map.unwrap();
        assert!(map.routed.is_empty());
        assert_eq!(map.recent, [0.0]);

        let live: Live = serde_json::from_str(r#"{"load":null}"#).unwrap();
        assert!(live.load.is_none() && live.kv.is_none());
    }

    #[test]
    fn deserializes_dense_moe_and_empty_experts_metrics() {
        let dense: Metrics = serde_json::from_str(
            r#"{
                "engine": {
                    "gpu_weight_bytes": 17537523712,
                    "host_weight_bytes": 2147483648,
                    "host_embedding_bytes": 536870912,
                    "host_vision_bytes": 268435456
                },
                "experts_map": {
                    "kind": "weights",
                    "total": 64,
                    "window_s": 1.0,
                    "tier": [0, 0, 2, 3],
                    "routed": [],
                    "recent": []
                }
            }"#,
        )
        .unwrap();
        assert_eq!(dense.engine.gpu_weight_bytes, Some(17_537_523_712));
        assert_eq!(dense.engine.host_weight_bytes, Some(2_147_483_648));
        assert_eq!(dense.engine.host_embedding_bytes, Some(536_870_912));
        assert_eq!(dense.engine.host_vision_bytes, Some(268_435_456));
        let map = dense.experts_map.unwrap();
        assert_eq!(map.kind.as_deref(), Some("weights"));
        assert_eq!(map.total, Some(64));
        assert_eq!(map.tier, vec![0, 0, 2, 3]);
        assert!(map.routed.is_empty());
        assert!(map.recent.is_empty());

        let moe: Metrics = serde_json::from_str(
            r#"{
                "engine": {
                    "expert_slots": 256,
                    "expert_total": 512,
                    "spill": { "experts": 12, "bytes": 1073741824 }
                },
                "requests": [
                    { "hit_rate": 0.72, "pcie_share": 0.15, "ssd_share": 0.05 }
                ],
                "experts_map": {
                    "kind": "experts",
                    "total": 512,
                    "window_s": 2.0,
                    "tier": [0, 1, 2, 3],
                    "routed": [4.5, 1.0, 0.0, 2.5],
                    "recent": [8.0, 2.0, 0.5, 1.5]
                }
            }"#,
        )
        .unwrap();
        assert_eq!(moe.engine.expert_slots, Some(256));
        assert_eq!(moe.engine.expert_total, Some(512));
        let spill = moe.engine.spill.unwrap();
        assert_eq!(spill.experts, Some(12));
        assert_eq!(spill.bytes, Some(1_073_741_824));
        assert_eq!(moe.requests[0].hit_rate, Some(0.72));
        assert_eq!(moe.requests[0].pcie_share, Some(0.15));
        assert_eq!(moe.requests[0].ssd_share, Some(0.05));
        let map = moe.experts_map.unwrap();
        assert_eq!(map.kind.as_deref(), Some("experts"));
        assert_eq!(map.window_s, Some(2.0));
        assert_eq!(map.tier, vec![0, 1, 2, 3]);
        assert_eq!(map.routed, vec![4.5, 1.0, 0.0, 2.5]);
        assert_eq!(map.recent, vec![8.0, 2.0, 0.5, 1.5]);

        let empty: Metrics = serde_json::from_str("{}").unwrap();
        assert!(empty.experts_map.is_none());
        assert!(empty.engine.host_embedding_bytes.is_none());
        assert!(empty.engine.host_vision_bytes.is_none());
        assert!(empty.engine.expert_slots.is_none());
        assert!(empty.engine.expert_total.is_none());
        assert!(empty.engine.spill.is_none());
        assert!(empty.requests.is_empty());
    }
}
