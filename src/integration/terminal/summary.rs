//! Resolve Basalt snapshots into a single session-wide terminal report.
use super::{ActiveWorkKind, IdleKind, TerminalReport, TransitionKind, visible_model};
use crate::config::ConfigPreview;
use crate::models::{Action, Model, ModelState, PendingCommand};
use crate::status;
use crate::telemetry::{Metrics, Snapshot};
use std::collections::{BTreeMap, HashMap};

fn valid_rounded_speed(value: f64) -> Option<u64> {
    (value.is_finite() && value >= 0.0).then(|| value.round().clamp(0.0, u64::MAX as f64) as u64)
}

fn live_decode_speed(metrics: Option<&Metrics>) -> Option<u64> {
    let metrics = metrics?;
    let [decode, _] = metrics.rates();
    if !decode.live {
        return None;
    }
    valid_rounded_speed(decode.value?)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BaseRole {
    Unloading,
    Loading,
    Generating,
    Prefill,
    Working,
    QueuedOnly,
    Starting,
    Ready,
    Sleeping,
    Failed,
    Unloaded,
    Unknown,
}

#[derive(Debug, Default)]
struct BaseInfo {
    model_state: Option<ModelState>,
    loading: bool,
    unloading: bool,
    generating: bool,
    reading: bool,
    starting: bool,
    ready: bool,
    asleep: bool,
    failed: bool,
    unloaded: bool,
    running: Option<u64>,
    queued: Option<u64>,
    decode_tok_s: Option<u64>,
    conflicting_decode_speeds: bool,
    health_percent: Option<u8>,
    metrics_percent: Option<u8>,
    log_percent: Option<u8>,
}

impl BaseInfo {
    fn role(&self) -> BaseRole {
        if self.unloading {
            BaseRole::Unloading
        } else if self.loading {
            BaseRole::Loading
        } else if self.generating {
            BaseRole::Generating
        } else if self.reading {
            BaseRole::Prefill
        } else if self.running.is_some_and(|n| n > 0) {
            BaseRole::Working
        } else if self.queued.is_some_and(|n| n > 0) {
            BaseRole::QueuedOnly
        } else if self.starting {
            BaseRole::Starting
        } else if self.ready {
            BaseRole::Ready
        } else if self.asleep {
            BaseRole::Sleeping
        } else if self.failed {
            BaseRole::Failed
        } else if self.unloaded {
            BaseRole::Unloaded
        } else {
            BaseRole::Unknown
        }
    }

    fn loading_percent(&self) -> Option<u8> {
        self.health_percent
            .or(self.metrics_percent)
            .or(self.log_percent)
    }

    fn merge_running(&mut self, value: Option<u64>) {
        if let Some(value) = value {
            self.running = Some(self.running.map_or(value, |cur| cur.max(value)));
        }
    }

    fn merge_queued(&mut self, value: Option<u64>) {
        if let Some(value) = value {
            self.queued = Some(self.queued.map_or(value, |cur| cur.max(value)));
        }
    }
}

struct BaseInventory {
    bases: BTreeMap<String, BaseInfo>,
    parent_of: HashMap<String, String>,
    uncertain_identities: bool,
}

fn collect_bases(models: Option<&[Model]>) -> BaseInventory {
    let mut bases: BTreeMap<String, BaseInfo> = BTreeMap::new();
    let mut parent_of: HashMap<String, String> = HashMap::new();
    let mut uncertain_identities = false;

    // 1. Collect base rows and adapter mappings from /v1/models.
    if let Some(rows) = models {
        for row in rows {
            if row.parent_model().is_some() {
                continue;
            }
            let Some(id) = visible_model(Some(row.id.as_str())) else {
                uncertain_identities = true;
                continue;
            };
            let state = row.state(None);
            let info = bases.entry(id.to_owned()).or_default();
            if let Some(prev_state) = info.model_state
                && prev_state != state
            {
                uncertain_identities = true;
            } else {
                info.model_state = Some(state);
            }
            match state {
                ModelState::Loading => info.loading = true,
                ModelState::Starting => info.starting = true,
                ModelState::Failed => info.failed = true,
                ModelState::ParkedInRam | ModelState::Asleep => info.asleep = true,
                ModelState::Unloaded => info.unloaded = true,
                ModelState::Loaded | ModelState::Reading | ModelState::Generating => {
                    info.ready = true;
                }
                ModelState::Unavailable | ModelState::Unknown => {}
            }
            info.merge_running(row.running);
            info.merge_queued(row.queued);
        }

        for row in rows {
            let Some(parent) = row.parent_model() else {
                continue;
            };
            let (Some(adapter_id), Some(parent_id)) = (
                visible_model(Some(row.id.as_str())),
                visible_model(Some(parent)),
            ) else {
                uncertain_identities = true;
                continue;
            };
            if !bases.contains_key(parent_id) {
                uncertain_identities = true;
                continue;
            }
            parent_of.insert(adapter_id.to_owned(), parent_id.to_owned());
            if let Some(info) = bases.get_mut(parent_id) {
                // Adapters mirror their base's counters: take max, never sum.
                info.merge_running(row.running);
                info.merge_queued(row.queued);
            }
        }
    }

    BaseInventory {
        bases,
        parent_of,
        uncertain_identities,
    }
}

pub(super) fn summarize_session(
    snapshot: &Snapshot,
    preview: &ConfigPreview,
    log_progress: Option<&str>,
    ready: bool,
    pending: Option<&PendingCommand>,
    seen_health: bool,
    startup: &TerminalReport,
) -> Option<TerminalReport> {
    if snapshot.unauthorized {
        return None;
    }

    let single_preview_base = preview.models.iter().filter(|m| m.base.is_none()).count() <= 1;
    let health = snapshot.health.as_ref();
    let metrics = snapshot.metrics.as_ref();
    let models = snapshot.models.as_deref();

    if health.is_none() && metrics.is_none() && models.is_none() {
        if !seen_health
            && single_preview_base
            && let Some(line) = log_progress
        {
            return Some(TerminalReport::Loading {
                model: None,
                percent: status::log_percent(line).and_then(status::whole_percent),
                queued: None,
            });
        }
        return (!ready && !seen_health).then(|| startup.clone());
    }

    let BaseInventory {
        mut bases,
        parent_of,
        mut uncertain_identities,
    } = collect_bases(models);
    let canonical_base = |raw: &str| -> Option<String> {
        let visible = visible_model(Some(raw))?;
        Some(
            parent_of
                .get(visible)
                .cloned()
                .unwrap_or_else(|| visible.to_owned()),
        )
    };

    let loaded_or_active_bases_from_models = bases
        .values()
        .filter(|info| info.ready || info.loading || info.running.is_some_and(|n| n > 0))
        .count();

    let health_model = health
        .and_then(|h| h.model.as_deref())
        .and_then(canonical_base);
    // An explicit run belongs to its base. Aggregate idle can carry a stale engine ID.
    let idle_is_ready = |id: &str, explicit: bool| {
        models.is_none()
            && health.is_none_or(|h| match health_model.as_deref() {
                Some(other) if other != id => explicit,
                _ => h.loaded,
            })
    };
    let mut unattributed_loading = false;
    let mut unattributed_unloading = false;
    let mut unattributed_generating = false;
    let mut unattributed_reading = false;
    let mut unattributed_health_percent: Option<u8> = None;
    let mut unattributed_metrics_percent: Option<u8> = None;
    let mut unattributed_log_percent: Option<u8> = None;

    // 2. Apply /metrics (full snapshot, before any single-model filtering).
    let engine_model = metrics
        .and_then(|m| m.engine.model.as_deref())
        .and_then(|id| visible_model(Some(id)))
        .and_then(canonical_base);

    if let Some(metrics) = metrics {
        let live = &metrics.live;
        if !live.models.is_empty() {
            for run in &live.models {
                let Some(id) = canonical_base(&run.model) else {
                    uncertain_identities = true;
                    continue;
                };
                let ready_from_idle = idle_is_ready(&id, true);
                let info = bases.entry(id).or_default();
                match run.state.as_deref() {
                    Some("generating") => {
                        info.generating = true;
                        if let Some(speed) = run.tok_s.and_then(valid_rounded_speed) {
                            match info.decode_tok_s {
                                Some(previous) if previous != speed => {
                                    info.decode_tok_s = None;
                                    info.conflicting_decode_speeds = true;
                                }
                                None if !info.conflicting_decode_speeds => {
                                    info.decode_tok_s = Some(speed);
                                }
                                _ => {}
                            }
                        }
                    }
                    Some("reading") => info.reading = true,
                    Some("loading") => info.loading = true,
                    Some("asleep") => {
                        info.asleep = true;
                        info.ready = false;
                    }
                    Some("unloaded") => {
                        info.unloaded = true;
                        info.ready = false;
                    }
                    // A named per-base idle sample is authoritative for that base.
                    Some("idle") if ready_from_idle => info.ready = true,
                    _ => {}
                }
            }
        } else {
            // Without live.models[], only attribute live.state to engine.model when
            // no second base could be contributing to an aggregated live state.
            let single_possible = models.is_none() || loaded_or_active_bases_from_models <= 1;
            // A switch can leave engine.model pointing at an already unloaded base.
            let work_target = engine_model.as_ref().filter(|id| {
                !bases
                    .get(*id)
                    .is_some_and(|info| info.unloaded || info.asleep || info.failed)
            });
            match live.state.as_deref() {
                Some("generating") => {
                    if single_possible && let Some(id) = work_target {
                        bases.entry(id.clone()).or_default().generating = true;
                    } else {
                        unattributed_generating = true;
                    }
                }
                Some("reading") => {
                    if let Some(id) = work_target {
                        bases.entry(id.clone()).or_default().reading = true;
                    } else {
                        unattributed_reading = true;
                    }
                }
                Some("loading") => {
                    if let Some(id) = engine_model.as_ref() {
                        bases.entry(id.clone()).or_default().loading = true;
                    } else if !bases.values().any(|b| b.loading) {
                        unattributed_loading = true;
                    }
                }
                Some("asleep") => {
                    if single_possible && let Some(id) = engine_model.as_ref() {
                        let info = bases.entry(id.clone()).or_default();
                        info.asleep = true;
                        info.ready = false;
                    }
                }
                Some("unloaded") => {
                    if single_possible && let Some(id) = engine_model.as_ref() {
                        let info = bases.entry(id.clone()).or_default();
                        info.unloaded = true;
                        info.ready = false;
                    }
                }
                Some("idle") => {
                    if let Some(id) = engine_model.as_ref()
                        && idle_is_ready(id, false)
                    {
                        bases.entry(id.clone()).or_default().ready = true;
                    }
                }
                _ => {}
            }
        }

        let engine_loaded = health.is_some_and(|h| h.loaded && !h.loading)
            && match (health_model.as_deref(), engine_model.as_deref()) {
                (Some(loaded), Some(engine)) => loaded == engine,
                (None, Some(engine)) => !bases.get(engine).is_some_and(|info| info.loading),
                (_, None) => true,
            };
        if !engine_loaded && let Some(load) = live.load.as_ref() {
            let pct = load.percent.and_then(status::whole_percent);
            if let Some(id) = engine_model.as_ref() {
                let info = bases.entry(id.clone()).or_default();
                info.loading = true;
                if pct.is_some() {
                    info.metrics_percent = pct;
                }
            } else {
                unattributed_loading = true;
                if pct.is_some() {
                    unattributed_metrics_percent = pct;
                }
            }
        }
    }

    // 3. Apply /health.
    if let Some(h) = health.filter(|h| h.loading) {
        let pct = h.percent.and_then(status::whole_percent);
        if let Some(id) = health_model {
            let info = bases.entry(id).or_default();
            info.loading = true;
            if pct.is_some() {
                info.health_percent = pct;
            }
        } else {
            unattributed_loading = true;
            if pct.is_some() {
                unattributed_health_percent = pct;
            }
        }
    }

    // 4. Apply pending unload command.
    if let Some(pending) = pending.filter(|p| p.action == Action::Unload) {
        if let Some(id) = canonical_base(&pending.model_id) {
            bases.entry(id).or_default().unloading = true;
        } else {
            unattributed_unloading = true;
        }
    }

    // 5. Apply log progress only when unambiguous (single base, pre-health or health loading).
    let single_reported_base = bases.len() <= 1;
    if let Some(line) = log_progress
        && single_reported_base
        && single_preview_base
        && health.is_none_or(|h| h.loading)
        && let Some(pct) = status::log_percent(line).and_then(status::whole_percent)
        && (!seen_health || health.is_some_and(|h| h.loading))
    {
        if let Some(info) = bases.values_mut().next()
            && info.loading
        {
            info.log_percent = Some(pct);
        } else if unattributed_loading || !seen_health {
            unattributed_loading = true;
            unattributed_log_percent = Some(pct);
        }
    }

    // 6. Partition bases by mutually-exclusive resolved role.
    let mut unloading_bases: Vec<String> = Vec::new();
    let mut loading_bases: Vec<(String, Option<u8>)> = Vec::new();
    let mut generating_bases: Vec<String> = Vec::new();
    let mut prefill_bases: Vec<String> = Vec::new();
    let mut working_bases: Vec<String> = Vec::new();
    let mut queued_only_bases: Vec<String> = Vec::new();
    let mut starting_bases: Vec<String> = Vec::new();
    let mut ready_bases: Vec<String> = Vec::new();
    let mut sleeping_bases: Vec<String> = Vec::new();
    let mut failed_bases: Vec<String> = Vec::new();
    let mut unknown_bases: Vec<String> = Vec::new();

    for (id, info) in &bases {
        match info.role() {
            BaseRole::Unloading => unloading_bases.push(id.clone()),
            BaseRole::Loading => loading_bases.push((id.clone(), info.loading_percent())),
            BaseRole::Generating => generating_bases.push(id.clone()),
            BaseRole::Prefill => prefill_bases.push(id.clone()),
            BaseRole::Working => working_bases.push(id.clone()),
            BaseRole::QueuedOnly => queued_only_bases.push(id.clone()),
            BaseRole::Starting => starting_bases.push(id.clone()),
            BaseRole::Ready => ready_bases.push(id.clone()),
            BaseRole::Sleeping => sleeping_bases.push(id.clone()),
            BaseRole::Failed => failed_bases.push(id.clone()),
            BaseRole::Unloaded => {}
            BaseRole::Unknown => unknown_bases.push(id.clone()),
        }
    }

    let queued_sum: u64 = bases.values().filter_map(|b| b.queued).sum();
    let any_base_queued = bases.values().any(|b| b.queued.is_some());
    let total_queued = match (metrics.and_then(|m| m.live.queued), any_base_queued) {
        (Some(live_q), true) => Some(live_q.max(queued_sum)),
        (Some(live_q), false) => Some(live_q),
        (None, true) => Some(queued_sum),
        (None, false) => None,
    };

    let active_base_count = generating_bases.len() + prefill_bases.len() + working_bases.len();
    // An aggregate signal confirms activity, never an additional distinct base.
    let total_active_work =
        active_base_count.max(usize::from(unattributed_generating || unattributed_reading));
    let total_loading_count = loading_bases.len().max(usize::from(unattributed_loading));
    let total_unloading_count = unloading_bases
        .len()
        .max(usize::from(unattributed_unloading));

    // Avoid guessing a percent without an ID when multiple bases exist.
    let single_unattributed_percent = (bases.len() <= 1 && !uncertain_identities)
        .then(|| {
            unattributed_health_percent
                .or(unattributed_metrics_percent)
                .or(unattributed_log_percent)
        })
        .flatten();

    let single_loading_target = || -> (Option<String>, Option<u8>) {
        if total_loading_count != 1 || uncertain_identities {
            return (None, None);
        }
        if let Some((id, pct)) = loading_bases.first() {
            let pct = (*pct).or_else(|| {
                (bases.len() <= 1)
                    .then_some(single_unattributed_percent)
                    .flatten()
            });
            (Some(id.clone()), pct)
        } else {
            (None, single_unattributed_percent)
        }
    };

    let single_unloading_target = || -> Option<String> {
        (total_unloading_count == 1 && !uncertain_identities)
            .then(|| unloading_bases.first().cloned())
            .flatten()
    };

    let mixed_work = || -> ActiveWorkKind {
        if !generating_bases.is_empty() || unattributed_generating {
            ActiveWorkKind::Generating
        } else if !prefill_bases.is_empty() || unattributed_reading {
            ActiveWorkKind::Prefill
        } else {
            ActiveWorkKind::Working
        }
    };

    // Precedence 1: Active work + Loading.
    if total_active_work > 0 && total_loading_count > 0 {
        let (target, percent) = single_loading_target();
        return Some(TerminalReport::Mixed {
            work: mixed_work(),
            active_count: total_active_work,
            transition: TransitionKind::Loading,
            target,
            transition_count: total_loading_count,
            percent,
        });
    }

    // Precedence 2: Active work + Unloading.
    if total_active_work > 0 && total_unloading_count > 0 {
        return Some(TerminalReport::Mixed {
            work: mixed_work(),
            active_count: total_active_work,
            transition: TransitionKind::Unloading,
            target: single_unloading_target(),
            transition_count: total_unloading_count,
            percent: None,
        });
    }

    // Precedence 3: Loading only (queued-only stays under loading title with queue in msg).
    if total_loading_count > 0 {
        if total_loading_count > 1 && !uncertain_identities {
            return Some(TerminalReport::MultiLoading {
                count: total_loading_count,
                queued: total_queued,
            });
        }
        let (model, percent) = single_loading_target();
        return Some(TerminalReport::Loading {
            model,
            percent,
            queued: total_queued,
        });
    }

    // Precedence 4: Unloading only.
    if total_unloading_count > 0 {
        return Some(TerminalReport::Unloading {
            model: single_unloading_target(),
        });
    }

    // Precedence 5: Multiple active bases.
    if active_base_count > 1 {
        return Some(if uncertain_identities {
            TerminalReport::Working { model: None }
        } else {
            TerminalReport::MultiActive {
                count: active_base_count,
            }
        });
    }

    // Precedence 6: Single active base.
    if active_base_count == 1 {
        let (id, work) = if let Some(id) = generating_bases.first() {
            (id, ActiveWorkKind::Generating)
        } else if let Some(id) = prefill_bases.first() {
            (id, ActiveWorkKind::Prefill)
        } else {
            (&working_bases[0], ActiveWorkKind::Working)
        };
        let info = &bases[id];
        let engine_matches = engine_model.as_deref() == Some(id.as_str());
        let single_loaded_base = loaded_or_active_bases_from_models <= 1;
        let active_reqs = if engine_matches || (engine_model.is_none() && single_loaded_base) {
            metrics
                .and_then(|m| m.live.slots.as_ref())
                .and_then(|s| s.active)
                .or(info.running)
        } else {
            info.running
        };
        let concurrent = active_reqs.is_some_and(|a| a > 1) || total_queued.is_some_and(|q| q > 0);
        if concurrent {
            // Router-wide queues may belong to a different base than the active slots.
            let same_base = total_queued.is_none_or(|q| q == 0)
                || info.queued == total_queued
                || (info.queued.is_none() && bases.len() == 1 && single_preview_base);
            return Some(TerminalReport::Queue {
                model: (same_base && !uncertain_identities).then(|| id.clone()),
                active: active_reqs,
                queued: total_queued,
            });
        }
        return Some(match work {
            ActiveWorkKind::Generating => {
                let other_runs_non_generating = metrics.is_some_and(|m| {
                    m.live.models.iter().all(|r| {
                        canonical_base(&r.model).as_deref() == Some(id.as_str())
                            || matches!(
                                r.state.as_deref(),
                                Some("idle" | "asleep" | "unloaded" | "loading")
                            )
                    })
                });
                let speed = info.decode_tok_s.or_else(|| {
                    if !info.conflicting_decode_speeds
                        && engine_matches
                        && other_runs_non_generating
                    {
                        let live_models_empty = metrics.is_some_and(|m| m.live.models.is_empty());
                        if !live_models_empty || single_loaded_base {
                            return live_decode_speed(metrics);
                        }
                    }
                    None
                });
                TerminalReport::Generating {
                    model: (!uncertain_identities).then(|| id.clone()),
                    speed,
                }
            }
            ActiveWorkKind::Prefill => TerminalReport::Prefill {
                model: (!uncertain_identities).then(|| id.clone()),
            },
            ActiveWorkKind::Working => TerminalReport::Working {
                model: (!uncertain_identities).then(|| id.clone()),
            },
        });
    }

    // Precedence 7: Unattributed active work or Snapshot::busy() == Some(true).
    if unattributed_generating || unattributed_reading {
        if models.is_none() && engine_model.is_none() {
            return Some(if unattributed_reading {
                TerminalReport::Prefill { model: None }
            } else {
                TerminalReport::Generating {
                    model: None,
                    speed: live_decode_speed(metrics),
                }
            });
        }
        return Some(if unattributed_generating {
            TerminalReport::Generating {
                model: None,
                speed: None,
            }
        } else {
            TerminalReport::Prefill { model: None }
        });
    }

    if total_queued.is_some_and(|q| q > 0) {
        let active = metrics
            .and_then(|m| m.live.slots.as_ref())
            .and_then(|s| s.active)
            .filter(|&a| a > 0);
        let model = queued_only_bases
            .first()
            .filter(|id| {
                !uncertain_identities
                    && bases[*id].queued == total_queued
                    && (active.is_none() || engine_model.as_ref() == Some(*id))
            })
            .cloned();
        return Some(TerminalReport::Queue {
            model,
            active,
            queued: total_queued,
        });
    }

    let busy = snapshot.busy();
    if busy == Some(true) {
        return Some(TerminalReport::Working { model: None });
    }

    // Precedence 8: Starting.
    if health.is_some_and(|h| h.status == "starting")
        || (!starting_bases.is_empty() && ready_bases.is_empty() && sleeping_bases.is_empty())
    {
        return Some(startup.clone());
    }

    // Precedence 9: Confirmed idle.
    if busy == Some(false) {
        if !ready_bases.is_empty() {
            if uncertain_identities {
                return Some(TerminalReport::Idle {
                    model: None,
                    kind: IdleKind::Ready,
                });
            }
            if ready_bases.len() == 1 {
                return Some(TerminalReport::Idle {
                    model: Some(ready_bases[0].clone()),
                    kind: IdleKind::Ready,
                });
            }
            return Some(TerminalReport::MultiReady {
                count: ready_bases.len(),
            });
        }
        if !sleeping_bases.is_empty() {
            let model = (sleeping_bases.len() == 1 && !uncertain_identities)
                .then(|| sleeping_bases[0].clone());
            return Some(TerminalReport::Idle {
                model,
                kind: IdleKind::Sleeping,
            });
        }
        if !failed_bases.is_empty() && unknown_bases.is_empty() {
            let unloaded_present = bases.values().any(|b| b.role() == BaseRole::Unloaded);
            if !unloaded_present {
                let model = (failed_bases.len() == 1 && !uncertain_identities)
                    .then(|| failed_bases[0].clone());
                return Some(TerminalReport::Failed { model });
            }
        }
        if models.is_some()
            || health.is_some_and(|h| !h.loaded)
            || metrics.and_then(|m| m.live.state.as_deref()) == Some("unloaded")
        {
            return Some(TerminalReport::Idle {
                model: None,
                kind: IdleKind::Waiting,
            });
        }
        if health.is_some_and(|h| h.loaded) {
            let model = health
                .and_then(|h| h.model.as_deref())
                .and_then(|id| visible_model(Some(id)))
                .or(engine_model.as_deref())
                .map(str::to_owned);
            return Some(TerminalReport::Idle {
                model,
                kind: IdleKind::Ready,
            });
        }
        return None;
    }

    // Precedence 10: Unknown activity — preserve failure only if it is the sole outcome.
    if !failed_bases.is_empty()
        && ready_bases.is_empty()
        && sleeping_bases.is_empty()
        && !bases.values().any(|b| b.role() == BaseRole::Unloaded)
    {
        let model =
            (failed_bases.len() == 1 && !uncertain_identities).then(|| failed_bases[0].clone());
        return Some(TerminalReport::Failed { model });
    }

    None
}
