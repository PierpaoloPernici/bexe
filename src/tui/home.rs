//! Translate the displayed model's snapshot into a stable Home layout.
use super::crystal::{Architecture, Phase};
use super::*;
use crate::telemetry::{ExpertsMap, Health, Metrics};
use ratatui::layout::Rect;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Default)]
pub(super) struct Context<'a> {
    pub health: Option<&'a Health>,
    pub progress: Option<&'a str>,
    pub ready: bool,
    pub unauthorized: bool,
    pub ascii: bool,
    pub animate: bool,
    pub crystal_mode: CrystalMode,
    pub loading: bool,
    pub unloading: bool,
    pub asleep: bool,
    pub failed: bool,
    pub model_id: Option<&'a str>,
    pub kv_format: Option<&'a str>,
}

#[derive(Default)]
pub(super) struct State {
    crystal: crystal::State,
    model: Option<String>,
    seen_health: bool,
    previous: Option<Phase>,
}

impl State {
    pub(super) fn frame_interval(&self) -> Option<Duration> {
        self.crystal.frame_interval()
    }
}

fn architecture(metrics: &Metrics) -> Architecture {
    let eng = &metrics.engine;
    match metrics.experts_map.as_ref().and_then(|m| m.kind.as_deref()) {
        Some("weights") => Architecture::Dense,
        Some("experts") => Architecture::Moe,
        Some(_) => Architecture::Unknown,
        None if eng.expert_total > Some(0) || eng.expert_slots > Some(0) => Architecture::Moe,
        None if eng.host_weight_bytes.is_some() => Architecture::Dense,
        _ => Architecture::Unknown,
    }
}

fn valid_percent(p: f64) -> bool {
    (0.0..=100.0).contains(&p)
}

fn log_percent(line: &str) -> Option<f64> {
    let before = line.split_once('%')?.0.trim_end();
    let value = before
        .rsplit(|c: char| !c.is_ascii_digit() && c != '.' && c != '-')
        .next()?;
    value.parse().ok().filter(|v| valid_percent(*v))
}

// Aggregate rates may include other loaded models. Only animate the displayed model.
fn run_state(metrics: &Metrics) -> Option<&str> {
    let live = &metrics.live;
    if live.models.is_empty() {
        return live.state.as_deref();
    }
    let id = metrics.engine.model.as_deref()?;
    live.models.iter().find(|r| r.model == id)?.state.as_deref()
}

fn phase(ctx: Context<'_>, metrics: Option<&Metrics>, state: &State) -> Phase {
    if ctx.failed {
        return Phase::Error;
    }
    if ctx.unauthorized {
        return Phase::Unavailable;
    }
    if ctx.unloading {
        return Phase::Unloading;
    }
    let health = ctx.health;
    let live = metrics.and_then(run_state);
    let load = metrics.and_then(|m| m.live.load.as_ref());
    let confirmed = health.is_some_and(|h| h.loaded && !h.loading);
    if ctx.loading
        || health.is_some_and(|h| h.loading)
        || live == Some("loading")
        || (!confirmed && (load.is_some() || ctx.progress.is_some() && !state.seen_health))
    {
        let percent = health
            .filter(|h| h.loading)
            .and_then(|h| h.percent)
            .filter(|v| valid_percent(*v))
            .or_else(|| load.and_then(|l| l.percent).filter(|v| valid_percent(*v)))
            .or_else(|| ctx.progress.and_then(log_percent));
        return Phase::Loading(percent);
    }
    if health.is_some_and(|h| h.status == "starting") {
        return Phase::Starting;
    }
    if ctx.asleep || matches!(live, Some("asleep" | "unloaded")) {
        return Phase::Empty;
    }
    if health.is_none() && metrics.is_none() {
        return if ctx.ready || state.seen_health {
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
                state.previous,
                Some(Phase::Starting | Phase::Loading(_) | Phase::Ready | Phase::Empty)
            ) =>
        {
            Phase::Ready
        }
        _ if metrics.is_none() => Phase::Unavailable,
        _ => Phase::Idle,
    }
}

fn routing(map: Option<&ExpertsMap>) -> bool {
    map.is_some_and(|m| {
        m.kind.as_deref() == Some("experts")
            && !m.tier.is_empty()
            && m.routed.len() == m.tier.len()
            && m.routed.iter().all(|n| n.is_finite() && *n >= 0.0)
    })
}

fn heading(
    phase: Phase,
    arch: Architecture,
    metrics: Option<&Metrics>,
    ctx: Context<'_>,
    map: Option<&ExpertsMap>,
    compact: bool,
) -> String {
    match phase {
        Phase::Starting => return "STARTING  Waiting for Basalt".into(),
        Phase::Loading(percent) => {
            let load = metrics.and_then(|m| m.live.load.as_ref());
            let mut title = match load.and_then(|l| l.kind.as_deref()) {
                Some("wake") => "WAKING MODEL",
                Some("ngram") => "LOADING N-GRAM TABLE",
                _ => "LOADING WEIGHTS",
            }
            .to_owned();
            if let Some(p) = percent
                && ctx
                    .health
                    .and_then(|h| h.percent)
                    .filter(|v| valid_percent(*v))
                    .is_none()
            {
                title.push_str(&format!("  {p:.0}%"));
            }
            if let Some(gib) = load
                .and_then(|l| l.gib)
                .filter(|v| v.is_finite() && *v >= 0.)
            {
                title.push_str(&format!("  {gib:.1} GiB loaded"));
            }
            return title;
        }
        Phase::Error => return "MODEL ERROR  L View logs".into(),
        Phase::Unavailable if ctx.unauthorized => return "Metrics authorization failed".into(),
        Phase::Unavailable => return "Metrics unavailable".into(),
        Phase::Unloading => return "UNLOADING".into(),
        Phase::Empty if ctx.asleep => return "MODEL ASLEEP".into(),
        Phase::Empty => return "MODEL UNLOADED".into(),
        _ => {}
    }
    if metrics.is_none() {
        return "MODEL READY  Metrics unavailable".into();
    }
    let label = match arch {
        Architecture::Dense if compact => "TOPOLOGY / DENSE",
        Architecture::Dense => "MODEL TOPOLOGY / DENSE",
        Architecture::Moe if compact => "TOPOLOGY / MoE",
        Architecture::Moe => "MODEL TOPOLOGY / MoE",
        Architecture::Unknown if compact => "TOPOLOGY",
        Architecture::Unknown => "MODEL TOPOLOGY",
    };
    let activity = match phase {
        Phase::Prefill if ctx.animate => "Illustrative prefill",
        Phase::Decode if routing(map) => "Routing aggregated",
        Phase::Decode if ctx.animate => "Illustrative activation",
        _ if arch == Architecture::Unknown => "Architecture unavailable",
        _ if arch == Architecture::Moe && !routing(map) => "Routing unavailable",
        _ => "",
    };
    let placement = if map.is_some() {
        "Live weight placement"
    } else {
        "Placement unavailable"
    };
    if activity.is_empty() {
        format!("{label}  {placement}")
    } else {
        format!("{label}  {activity}  {placement}")
    }
}

fn gib(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / 1073741824.)
}

fn details(metrics: &Metrics, arch: Architecture, ctx: Context<'_>) -> String {
    let mut fields = Vec::new();
    let eng = &metrics.engine;
    if arch == Architecture::Moe {
        if let Some(n) = eng
            .expert_total
            .or_else(|| metrics.experts_map.as_ref()?.total)
        {
            fields.push(format!("Expert pairs {}", grouped(n)));
        }
        if let Some(n) = eng.expert_slots {
            fields.push(format!("Slots {}", grouped(n)));
        }
    }
    if let Some(kv) = &metrics.live.kv {
        let used = kv.used_tokens.map_or_else(|| "—".into(), grouped);
        let capacity = kv
            .capacity_tokens
            .map(|n| format!(" / {}", grouped(n)))
            .unwrap_or_default();
        fields.push(format!("KV {used}{capacity} tokens"));
    }
    if let Some(format) = ctx.kv_format {
        fields.push(format!("KV config {format}"));
    }
    if let Some(hw) = metrics.hardware.as_ref() {
        let value = |n: Option<u64>| n.map_or_else(|| "—".into(), gib);
        fields.push(format!(
            "RAM {} / {} GiB",
            value(hw.ram_used),
            value(hw.ram_total)
        ));
    }
    if let Some(bytes) = eng.gpu_weight_bytes {
        fields.push(format!("GPU weights {} GiB", gib(bytes)));
    }
    if let Some(bytes) = eng.host_weight_bytes {
        fields.push(format!("Host weights {} GiB", gib(bytes)));
    }
    if let Some(spill) = &eng.spill {
        fields.push(format!(
            "SSD spill {} GiB",
            spill.bytes.map_or_else(|| "—".into(), gib)
        ));
    }
    fields.join("   ")
}

fn legend(
    map: &ExpertsMap,
    show_unmapped: bool,
    color: bool,
    ascii: bool,
    muted: Style,
) -> Line<'static> {
    let symbols = if ascii {
        ["V", "P", "R", "S", "#"]
    } else if color {
        ["⬢"; 5]
    } else {
        ["⬢", "◇", "⬡", "·", "◆"]
    };
    let mut spans = Vec::new();
    for (i, label) in [" VRAM   ", " Peer GPU   ", " RAM   ", " SSD   ", " Active"]
        .into_iter()
        .enumerate()
    {
        if i < 4 && !map.tier.contains(&(i as u8)) {
            continue;
        }
        let fg = if i == 4 {
            theme::ACCENT
        } else {
            crystal::tier_color(i as u8)
        };
        spans.push(Span::styled(
            symbols[i],
            if color {
                Style::default().fg(fg)
            } else {
                Style::default()
            },
        ));
        spans.push(Span::styled(label, muted));
    }
    if show_unmapped {
        let neutral = if ascii {
            "o"
        } else if color {
            "⬢"
        } else {
            "○"
        };
        spans.push(Span::styled(
            format!("   {neutral}"),
            if color {
                Style::default().fg(theme::UNMAPPED)
            } else {
                Style::default()
            },
        ));
        spans.push(Span::styled(" Mixed / Unmapped", muted));
    }
    Line::from(spans)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw(
    frame: &mut Frame,
    area: Rect,
    metrics: Option<&Metrics>,
    ctx: Context<'_>,
    state: &mut State,
    muted: Style,
    color: bool,
    now: Instant,
) {
    let area = horizontal_margin(area);
    if area.height < 2 || area.width == 0 {
        state.crystal.new_model();
        if area.is_empty() {
            return;
        }
    }
    let id = ctx
        .model_id
        .or_else(|| ctx.health?.model.as_deref())
        .or_else(|| metrics?.engine.model.as_deref());
    if let Some(id) = id
        && state.model.as_deref() != Some(id)
    {
        if state.model.is_some() {
            state.crystal.new_model();
            state.previous = None;
        }
        state.model = Some(id.to_owned());
    }
    let metrics = metrics.filter(|m| {
        !ctx.unauthorized && !matches!((id, m.engine.model.as_deref()), (Some(a), Some(b)) if !b.is_empty() && a != b)
    });
    let phase = phase(ctx, metrics, state);
    state.previous = Some(phase);
    state.seen_health |= ctx.health.is_some();
    let resident = metrics.filter(|_| {
        matches!(
            phase,
            Phase::Ready | Phase::Idle | Phase::Decode | Phase::Prefill
        )
    });
    let arch = resident.map_or(Architecture::Unknown, architecture);
    let map = resident
        .and_then(|m| m.experts_map.as_ref())
        .filter(|m| matches!(m.kind.as_deref(), Some("experts" | "weights")) && !m.tier.is_empty());
    let compact = area.width < 70;
    let title = heading(phase, arch, metrics, ctx, map, compact);
    let style = if color && phase == Phase::Error {
        Style::default().fg(theme::ERR)
    } else {
        muted
    };
    frame.render_widget(
        Line::styled(title, style),
        Rect::new(area.x, area.y, area.width, 1),
    );
    if area.height < 2 {
        return;
    }
    // Reserve identical rows across lifecycle changes, including when telemetry is absent.
    let inset = if area.height >= 10 { 2 } else { 1 };
    let bottom = if area.height >= 5 {
        2
    } else if area.height >= 4 {
        1
    } else {
        0
    };
    let grid = Rect::new(
        area.x,
        area.y + inset,
        area.width,
        area.height - inset - bottom,
    );
    state.crystal.draw(
        frame,
        grid,
        phase,
        arch,
        map,
        color,
        ctx.ascii,
        ctx.animate,
        ctx.crystal_mode,
        now,
    );
    if phase == Phase::Ready && state.frame_interval().is_none() {
        state.previous = Some(Phase::Idle);
    }
    if bottom > 0 {
        let footer = Rect::new(area.x, area.bottom() - bottom, area.width, 1);
        if let Some(map) = map {
            frame.render_widget(
                legend(map, state.crystal.has_unmapped(), color, ctx.ascii, muted),
                footer,
            );
        } else if matches!(phase, Phase::Loading(_))
            && let Some(line) = ctx.progress
        {
            frame.render_widget(
                Line::styled(line.trim_start_matches("[server] ").trim(), muted),
                footer,
            );
        }
        if bottom > 1
            && let Some(m) = resident
        {
            frame.render_widget(
                Line::styled(details(m, arch, ctx), muted),
                Rect::new(area.x, area.bottom() - 1, area.width, 1),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;

    fn metrics(json: &str) -> Metrics {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn load_sources_are_ordered_and_progress_requires_confirmation() {
        let state = State::default();
        let m = metrics(r#"{"live":{"load":{"percent":37,"gib":4.5}}}"#);
        let health = Health {
            loading: true,
            percent: Some(100.),
            ..Default::default()
        };
        let ctx = Context {
            progress: Some("[server] loading model weights  18.5%"),
            health: Some(&health),
            ..Default::default()
        };
        assert_eq!(phase(ctx, Some(&m), &state), Phase::Loading(Some(100.)));
        let logs = Context {
            health: None,
            ..ctx
        };
        assert_eq!(phase(logs, Some(&m), &state), Phase::Loading(Some(37.)));
        assert_eq!(phase(logs, None, &state), Phase::Loading(Some(18.5)));
        for text in ["20 GiB", "-3%", "101%"] {
            assert_eq!(
                phase(
                    Context {
                        progress: Some(text),
                        ..logs
                    },
                    None,
                    &state
                ),
                Phase::Loading(None)
            );
        }
    }

    #[test]
    fn architecture_and_activity_belong_to_the_displayed_model() {
        let m = metrics(
            r#"{"engine":{"model":"a","host_weight_bytes":0},
            "live":{"state":"generating","models":[{"model":"a","state":"idle"},{"model":"b","state":"generating"}]},
            "experts_map":{"kind":"experts","tier":[0,1],"routed":[2.0]}}"#,
        );
        assert_eq!(architecture(&m), Architecture::Moe);
        assert!(!routing(m.experts_map.as_ref()));
        assert_eq!(
            phase(Context::default(), Some(&m), &State::default()),
            Phase::Idle
        );
        assert_eq!(architecture(&metrics("{}")), Architecture::Unknown);
        assert_eq!(
            architecture(&metrics(r#"{"engine":{"host_weight_bytes":0}}"#)),
            Architecture::Dense
        );
        assert_eq!(
            architecture(&metrics(r#"{"experts_map":{"kind":"other"}}"#)),
            Architecture::Unknown
        );
    }

    #[test]
    fn missing_metrics_do_not_restart_the_model_or_invent_capacity() {
        let mut state = State::default();
        assert_eq!(phase(Context::default(), None, &state), Phase::Starting);
        state.seen_health = true;
        assert_eq!(phase(Context::default(), None, &state), Phase::Unavailable);
        assert_eq!(
            phase(
                Context {
                    failed: true,
                    ..Default::default()
                },
                None,
                &state
            ),
            Phase::Error
        );
        let m =
            metrics(r#"{"live":{"kv":{"used_tokens":8192}},"hardware":{"ram_total":1073741824}}"#);
        assert_eq!(
            details(&m, Architecture::Unknown, Context::default()),
            "KV 8,192 tokens   RAM — / 1.0 GiB"
        );
    }

    #[test]
    fn home_keeps_geometry_and_drops_stale_data_across_models() {
        let m = metrics(
            r#"{"engine":{"model":"a"},"live":{"state":"generating"},"experts_map":{"kind":"experts","tier":[0,1],"routed":[0,5]}}"#,
        );
        let mut state = State::default();
        for (w, h) in [
            (1, 1),
            (3, 2),
            (40, 12),
            (60, 20),
            (80, 24),
            (100, 30),
            (120, 40),
            (150, 50),
            (200, 60),
        ] {
            let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
            let mut render = |id: &str| {
                let ctx = Context {
                    model_id: Some(id),
                    ready: true,
                    ascii: true,
                    ..Default::default()
                };
                term.draw(|f| {
                    draw(
                        f,
                        f.area(),
                        Some(&m),
                        ctx,
                        &mut state,
                        Style::default(),
                        false,
                        Instant::now(),
                    )
                })
                .unwrap();
                let buf = term.backend().buffer();
                assert!(
                    buf.content()
                        .iter()
                        .all(|c| c.fg == Color::Reset && c.bg == Color::Reset)
                );
                buf.content().iter().map(|c| c.symbol()).collect::<String>()
            };
            let current = render("a");
            let switched = render("b");
            if w >= 40 {
                assert!(current.contains("Routing aggregated"));
                assert!(switched.contains("Metrics unavailable"));
                assert!(!switched.contains("VRAM"));
            }
            assert!(state.frame_interval().is_none());
        }
    }

    #[test]
    fn heading_and_legend_use_refined_topology_terminology() {
        let dense = metrics(
            r#"{"engine":{"model":"d"},"live":{"state":"generating"},"experts_map":{"kind":"weights","tier":[0,1,2]}}"#,
        );
        let moe = metrics(
            r#"{"engine":{"model":"m"},"live":{"state":"generating"},"experts_map":{"kind":"experts","tier":[0,1,2,3],"routed":[0,1,0,0]}}"#,
        );
        let anim_ctx = Context {
            animate: true,
            ..Default::default()
        };
        assert_eq!(
            heading(
                Phase::Decode,
                Architecture::Dense,
                Some(&dense),
                anim_ctx,
                dense.experts_map.as_ref(),
                false
            ),
            "MODEL TOPOLOGY / DENSE  Illustrative activation  Live weight placement"
        );
        assert_eq!(
            heading(
                Phase::Prefill,
                Architecture::Dense,
                Some(&dense),
                anim_ctx,
                dense.experts_map.as_ref(),
                true
            ),
            "TOPOLOGY / DENSE  Illustrative prefill  Live weight placement"
        );
        assert_eq!(
            heading(
                Phase::Decode,
                Architecture::Moe,
                Some(&moe),
                anim_ctx,
                moe.experts_map.as_ref(),
                false
            ),
            "MODEL TOPOLOGY / MoE  Routing aggregated  Live weight placement"
        );
        assert_eq!(
            heading(
                Phase::Decode,
                Architecture::Moe,
                Some(&moe),
                anim_ctx,
                moe.experts_map.as_ref(),
                true
            ),
            "TOPOLOGY / MoE  Routing aggregated  Live weight placement"
        );
        assert_eq!(
            heading(
                Phase::Idle,
                Architecture::Unknown,
                Some(&dense),
                anim_ctx,
                None,
                false
            ),
            "MODEL TOPOLOGY  Architecture unavailable  Placement unavailable"
        );
        assert_eq!(
            heading(
                Phase::Idle,
                Architecture::Unknown,
                Some(&dense),
                anim_ctx,
                None,
                true
            ),
            "TOPOLOGY  Architecture unavailable  Placement unavailable"
        );
        let uniform_vram = ExpertsMap {
            kind: Some("weights".into()),
            tier: vec![0; 4],
            ..Default::default()
        };
        let uniform_line = legend(&uniform_vram, false, true, false, Style::default());
        let uniform_rendered: String = uniform_line
            .spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect();
        assert!(uniform_rendered.contains("VRAM"));
        assert!(uniform_rendered.contains("Active"));
        assert!(!uniform_rendered.contains("Mixed / Unmapped"));

        let mixed_map = ExpertsMap {
            kind: Some("experts".into()),
            tier: vec![0, 9],
            ..Default::default()
        };
        let line = legend(&mixed_map, true, true, false, Style::default());
        let rendered: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(rendered.contains("Mixed / Unmapped"));
        assert!(
            line.spans
                .iter()
                .any(|s| s.style.fg == Some(theme::UNMAPPED))
        );

        // Compact terminal renders cleanly without clipping/panicking.
        let mut state = State::default();
        let mut term = Terminal::new(TestBackend::new(60, 8)).unwrap();
        term.draw(|f| {
            draw(
                f,
                f.area(),
                Some(&moe),
                Context {
                    model_id: Some("m"),
                    ready: true,
                    animate: true,
                    ..Default::default()
                },
                &mut state,
                Style::default(),
                true,
                Instant::now(),
            )
        })
        .unwrap();
        let top_row: String = (0..60)
            .map(|x| term.backend().buffer()[(x, 0)].symbol())
            .collect();
        assert!(top_row.contains("TOPOLOGY / MoE"));
    }
}
