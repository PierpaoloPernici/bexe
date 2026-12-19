use reqwest::blocking::Client;
use serde::Deserialize;
use std::{path::PathBuf, sync::mpsc, thread, time::Duration};

#[derive(Default, Deserialize)]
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
    pub requests: Vec<Request>,
    pub history: History,
    pub totals: Totals,
    pub best: Best,
    pub hardware: Option<Hardware>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Live {
    pub state: Option<String>,
    pub tok_s: Option<f64>,
    pub prefill_tok_s_mean: Option<f64>,
    pub queued: Option<u64>,
    pub slots: Option<Slots>,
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
}

impl Request {
    fn read_rate(&self) -> Option<f64> {
        let read = self.prompt_tokens?.checked_sub(self.reused?)?;
        let ms = self.prompt_ms?;
        (read >= 512 && ms > 0.).then(|| read as f64 * 1000. / ms)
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

#[derive(Deserialize)]
pub struct Hardware {
    pub gpus: Option<Vec<Gpu>>,
}

#[derive(Deserialize)]
pub struct Gpu {
    pub name: Option<String>,
    pub util: Option<f64>,
    pub temp: Option<f64>,
    pub power: Option<f64>,
    pub power_limit: Option<f64>,
    pub mem_used: Option<u64>,
    pub mem_total: Option<u64>,
}

#[derive(Default)]
pub struct Snapshot {
    pub health: Option<Health>,
    pub metrics: Option<Metrics>,
    pub unauthorized: bool,
}

impl Snapshot {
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

fn sample(client: &Client, url: &str, key: &str) -> Snapshot {
    let mut snapshot = Snapshot::default();
    let Ok(response) = client.get(format!("{url}/health")).send() else {
        return snapshot;
    };
    if !matches!(response.status().as_u16(), 200 | 503) {
        return snapshot;
    }
    snapshot.health = response.json().ok();
    if snapshot.health.is_none() {
        return snapshot;
    }
    if let Ok(response) = client.get(format!("{url}/metrics")).bearer_auth(key).send() {
        snapshot.unauthorized = matches!(response.status().as_u16(), 401 | 403);
        if response.status().is_success() {
            snapshot.metrics = response.json().ok()
        }
    }
    snapshot
}

pub struct Monitor {
    samples: mpsc::Receiver<Snapshot>,
    stop: mpsc::Sender<()>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Monitor {
    pub fn start(host: Option<&str>, port: u16, key_file: PathBuf) -> Self {
        let host = match host.unwrap_or_default() {
            "" | "0.0.0.0" | "localhost" => "127.0.0.1",
            "::" => "::1",
            value => value,
        };
        let address = host
            .parse::<std::net::IpAddr>()
            .map(|ip| std::net::SocketAddr::new(ip, port));
        let (send, samples) = mpsc::sync_channel(1);
        let (stop, shutdown) = mpsc::channel();
        let worker = thread::spawn(move || {
            let Ok(client) = Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_millis(750))
                .build()
            else {
                return;
            };
            let key = std::fs::read_to_string(key_file).unwrap_or_default();
            let key = key
                .trim_start_matches('\u{feff}')
                .lines()
                .next()
                .unwrap_or("")
                .trim();
            let Ok(address) = address else { return };
            let url = format!("http://{address}");
            loop {
                let _ = send.try_send(sample(&client, &url, key));
                if shutdown.recv_timeout(Duration::from_secs(1)).is_ok() {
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
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
}
