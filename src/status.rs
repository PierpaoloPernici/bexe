//! Shared session-status rules for Home and terminal reports.
//!
//! These helpers are pure: they turn the latest telemetry snapshot, log
//! progress and pending model commands into the phase, model and loading
//! percentage shown both on the Home matrix and in the terminal status.

use crate::config::ConfigPreview;
use crate::models::{Action, PendingCommand};
use crate::telemetry::{Health, Metrics, Snapshot};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Phase {
    Starting,
    Loading(Option<f64>),
    Ready,
    Idle,
    Prefill,
    Decode,
    Unloading,
    Empty,
    Error,
    Unavailable,
}

/// A percentage accepted from Basalt telemetry or logs.
pub fn valid_percent(p: f64) -> bool {
    p.is_finite() && (0.0..=100.0).contains(&p)
}

/// Whole-digit percentage for a progress field, truncated so a value below
/// 100 never rounds up to 100.
pub fn whole_percent(p: f64) -> Option<u8> {
    valid_percent(p).then(|| p.trunc().clamp(0.0, 100.0) as u8)
}

/// Reads the percentage from a Basalt loading progress line.
pub fn log_percent(line: &str) -> Option<f64> {
    let before = line.split_once('%')?.0.trim_end();
    let value = before
        .rsplit(|c: char| !c.is_ascii_digit() && c != '.' && c != '-')
        .next()?;
    value.parse().ok().filter(|v| valid_percent(*v))
}

// Aggregate rates may include other loaded models. Only use the displayed model.
pub fn run_state(metrics: &Metrics) -> Option<&str> {
    let live = &metrics.live;
    if live.models.is_empty() {
        return live.state.as_deref();
    }
    let id = metrics.engine.model.as_deref()?;
    live.models.iter().find(|r| r.model == id)?.state.as_deref()
}

/// Metrics belonging to the displayed model, unless telemetry was unauthorized.
pub fn active_metrics<'a>(
    metrics: Option<&'a Metrics>,
    model_id: Option<&str>,
    unauthorized: bool,
) -> Option<&'a Metrics> {
    metrics.filter(|m| {
        !unauthorized
            && !matches!(
                (model_id, m.engine.model.as_deref()),
                (Some(a), Some(b)) if !b.is_empty() && a != b
            )
    })
}

#[derive(Clone, Copy, Default)]
pub struct PhaseInput<'a> {
    pub health: Option<&'a Health>,
    pub metrics: Option<&'a Metrics>,
    pub progress: Option<&'a str>,
    pub ready: bool,
    pub unauthorized: bool,
    pub loading: bool,
    pub unloading: bool,
    pub asleep: bool,
    pub failed: bool,
}

pub fn phase(input: PhaseInput<'_>, seen_health: bool, previous: Option<Phase>) -> Phase {
    if input.unauthorized {
        return Phase::Unavailable;
    }
    if input.unloading {
        return Phase::Unloading;
    }
    let health = input.health;
    let live = input.metrics.and_then(run_state);
    let load = input.metrics.and_then(|m| m.live.load.as_ref());
    let confirmed = health.is_some_and(|h| h.loaded && !h.loading);
    if input.loading
        || health.is_some_and(|h| h.loading)
        || live == Some("loading")
        || (!confirmed && (load.is_some() || input.progress.is_some() && !seen_health))
    {
        let percent = health
            .filter(|h| h.loading)
            .and_then(|h| h.percent)
            .filter(|v| valid_percent(*v))
            .or_else(|| load.and_then(|l| l.percent).filter(|v| valid_percent(*v)))
            .or_else(|| input.progress.and_then(log_percent));
        return Phase::Loading(percent);
    }
    if input.failed {
        return Phase::Error;
    }
    if health.is_some_and(|h| h.status == "starting") {
        return Phase::Starting;
    }
    if input.asleep || matches!(live, Some("asleep" | "unloaded")) {
        return Phase::Empty;
    }
    if health.is_none() && input.metrics.is_none() {
        return if input.ready || seen_health {
            Phase::Unavailable
        } else {
            Phase::Starting
        };
    }
    if health.is_some_and(|h| !h.loaded) {
        return Phase::Empty;
    }
    match live {
        Some("reading") => Phase::Prefill,
        Some("generating") => Phase::Decode,
        _ if confirmed
            && matches!(
                previous,
                Some(Phase::Starting | Phase::Loading(_) | Phase::Ready | Phase::Empty)
            ) =>
        {
            Phase::Ready
        }
        _ if input.metrics.is_none() => Phase::Unavailable,
        _ => Phase::Idle,
    }
}

#[derive(Default)]
pub struct PhaseTracker {
    seen_health: bool,
    previous: Option<Phase>,
}

impl PhaseTracker {
    pub fn next(&mut self, input: PhaseInput<'_>) -> Phase {
        let phase = phase(input, self.seen_health, self.previous);
        self.previous = Some(phase);
        self.seen_health |= input.health.is_some();
        phase
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// The resolved Home/terminal view of one telemetry snapshot.
pub struct Resolved<'a> {
    pub model_id: Option<&'a str>,
    pub health: Option<&'a Health>,
    pub progress: Option<&'a str>,
    pub ready: bool,
    pub loading: bool,
    pub unloading: bool,
    pub asleep: bool,
    pub failed: bool,
    pub kv_format: Option<&'a str>,
}

/// Resolves the active model, filtered health and log progress using the same
/// rules for the Home matrix and terminal status reports.
pub fn resolve<'a>(
    snapshot: &'a Snapshot,
    preview: &'a ConfigPreview,
    progress_line: Option<&'a str>,
    ready: bool,
    pending: Option<&PendingCommand>,
) -> Resolved<'a> {
    let models = snapshot.models.as_deref().unwrap_or_default();
    let health_raw = snapshot.health.as_ref();
    let loading = models
        .iter()
        .find(|m| m.parent_model().is_none() && m.status.value == "loading")
        .or_else(|| models.iter().find(|m| m.status.value == "loading"));
    let base_models: Vec<_> = models
        .iter()
        .filter(|m| m.parent_model().is_none())
        .collect();
    let single_reported_base =
        base_models.len() <= 1 && (base_models.len() == 1 || models.len() <= 1);
    let single_preview_base = preview.models.iter().filter(|m| m.base.is_none()).count() <= 1;
    let health_id = health_raw
        .and_then(|h| h.model.as_deref())
        .filter(|id| !id.is_empty());
    let engine_id = snapshot
        .metrics
        .as_ref()
        .and_then(|m| m.engine.model.as_deref())
        .filter(|id| !id.is_empty());
    let model_id = loading
        .map(|m| m.id.as_str())
        .or(health_id.filter(|_| health_raw.is_some_and(|h| h.loading)))
        .or(engine_id)
        .or(health_id)
        .or(match base_models.as_slice() {
            [base] => Some(base.id.as_str()),
            _ => match models {
                [model] => Some(model.id.as_str()),
                _ => None,
            },
        });
    let current = models.iter().find(|m| Some(m.id.as_str()) == model_id);
    let mut matches = preview.models.iter().filter(|m| {
        model_id.is_some_and(|id| match (&m.alias, &m.base) {
            (Some(alias), _) => alias == id,
            (None, Some(_)) => false,
            (None, None) => m.model == id,
        })
    });
    let kv_format = matches
        .next()
        .filter(|_| matches.next().is_none())
        .and_then(|m| m.quantization.as_deref());
    // The snapshots come from sequential HTTP calls. A model switch can
    // straddle the calls, and pipe progress lines carry no model identifier.
    let health = health_raw
        .filter(|_| health_id == model_id || (health_id.is_none() && single_reported_base));
    let progress = progress_line.filter(|_| {
        single_reported_base && single_preview_base && health.is_none_or(|h| h.loading)
    });
    Resolved {
        model_id,
        health,
        progress,
        ready,
        loading: loading.is_some() || health.is_some_and(|h| h.loading),
        unloading: pending
            .is_some_and(|p| p.action == Action::Unload && Some(p.model_id.as_str()) == model_id),
        asleep: current.is_some_and(|m| m.asleep || m.parked_mib.is_some()),
        failed: current.is_some_and(|m| m.status.value == "failed"),
        kv_format,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_rules_reject_non_finite_and_out_of_range() {
        for p in [0.0, 42.9, 99.9, 100.0] {
            assert!(valid_percent(p), "{p}");
        }
        for p in [-0.1, 100.1, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(!valid_percent(p), "{p}");
        }
        assert_eq!(whole_percent(42.9), Some(42));
        assert_eq!(whole_percent(99.9), Some(99));
        assert_eq!(whole_percent(100.0), Some(100));
        assert_eq!(whole_percent(100.1), None);
        assert_eq!(whole_percent(f64::NAN), None);
        assert_eq!(
            log_percent("[server] loading model weights 18.5%"),
            Some(18.5)
        );
        for text in ["20 GiB", "-3%", "101%", "NaN%"] {
            assert_eq!(log_percent(text), None, "{text}");
        }
    }
}
