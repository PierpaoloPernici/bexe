use crate::telemetry::{Gpu, Metrics};
use std::{collections::VecDeque, time::Instant};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Device {
    Index(u64),
    Position(usize),
}

fn id(pos: usize, gpu: &Gpu) -> Device {
    gpu.index.map_or(Device::Position(pos), Device::Index)
}

fn devices(metrics: Option<&Metrics>) -> &[Gpu] {
    metrics
        .and_then(|m| m.hardware.as_ref())
        .and_then(|h| h.gpus.as_deref())
        .unwrap_or_default()
}

struct Sample {
    time: Instant,
    values: Vec<(Device, [Option<f64>; 3])>,
}

#[derive(Default)]
pub(super) struct State {
    selection: Option<Device>,
    samples: VecDeque<Sample>,
}

impl State {
    pub(super) fn selected(&self, gpus: &[Gpu]) -> usize {
        gpus.iter()
            .enumerate()
            .position(|(i, g)| Some(id(i, g)) == self.selection)
            .unwrap_or(0)
    }

    pub(super) fn step(&mut self, metrics: Option<&Metrics>, forward: bool) {
        let gpus = devices(metrics);
        if gpus.is_empty() {
            return;
        }
        let next = (self.selected(gpus) + if forward { 1 } else { gpus.len() - 1 }) % gpus.len();
        self.selection = Some(id(next, &gpus[next]));
    }

    pub(super) fn record(&mut self, metrics: Option<&Metrics>, time: Instant) {
        let gpus = devices(metrics);
        if !gpus.is_empty() {
            let i = self.selected(gpus);
            self.selection = Some(id(i, &gpus[i]));
        }
        while self.samples.len() >= 60
            || self
                .samples
                .front()
                .is_some_and(|s| time.duration_since(s.time).as_secs() >= 60)
        {
            self.samples.pop_front();
        }
        self.samples.push_back(Sample {
            time,
            values: gpus
                .iter()
                .enumerate()
                .map(|(i, g)| (id(i, g), [g.util, g.power, g.temp]))
                .collect(),
        });
    }

    pub(super) fn series(&self, gpu: &Gpu, position: usize) -> [Vec<Option<f64>>; 3] {
        let mut result = std::array::from_fn(|_| vec![None; 60]);
        let key = id(position, gpu);
        if let Some(last) = self.samples.back() {
            for sample in &self.samples {
                let x = 59 - last.time.duration_since(sample.time).as_secs() as usize;
                if let Some((_, values)) = sample.values.iter().find(|(k, _)| *k == key) {
                    for (line, value) in result.iter_mut().zip(values) {
                        line[x] = *value;
                    }
                }
            }
        }
        result
    }
}

#[test]
fn history_follows_device_across_reordering_and_gaps() {
    use std::time::Duration;
    let a: Metrics =
        serde_json::from_str(r#"{"hardware":{"gpus":[{"index":3},{"index":7,"util":42}]}}"#)
            .unwrap();
    let b: Metrics =
        serde_json::from_str(r#"{"hardware":{"gpus":[{"index":7,"util":0},{"index":3}]}}"#)
            .unwrap();
    let mut state = State::default();
    let now = Instant::now();
    state.record(Some(&a), now);
    state.step(Some(&a), true);
    state.record(None, now + Duration::from_secs(1));
    state.record(Some(&b), now + Duration::from_secs(2));
    let gpus = devices(Some(&b));
    assert_eq!(state.selected(gpus), 0);
    assert_eq!(
        state.series(&gpus[0], 0)[0][57..],
        [Some(42.), None, Some(0.)]
    );
    state.record(Some(&b), now + Duration::from_secs(60));
    assert_eq!(state.samples.len(), 3);
}
