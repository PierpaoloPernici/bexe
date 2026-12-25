use super::*;
use crate::{
    models::{
        Action, Model, ModelActivity, ModelState, PendingCommand,
        controls_blocked_with_initialization,
    },
    telemetry::Health,
};
use ratatui::{
    layout::Rect,
    widgets::{Cell, Row, Table, TableState},
};
use std::time::{Duration, Instant};

const SUCCESS_NOTICE_TTL: Duration = Duration::from_secs(5);

fn display_order(models: &[Model]) -> Vec<usize> {
    let base_indices: Vec<usize> = models
        .iter()
        .enumerate()
        .filter_map(|(i, model)| model.parent_model().is_none().then_some(i))
        .collect();
    let mut order = Vec::with_capacity(models.len());
    let mut placed = vec![false; models.len()];
    for &base_idx in &base_indices {
        order.push(base_idx);
        placed[base_idx] = true;
        let base_id = models[base_idx].id.as_str();
        for (i, model) in models.iter().enumerate() {
            if !placed[i] && model.parent_model() == Some(base_id) {
                order.push(i);
                placed[i] = true;
            }
        }
    }
    for (i, is_placed) in placed.iter().enumerate() {
        if !is_placed {
            order.push(i);
        }
    }
    order
}

#[derive(Default)]
pub(super) struct State {
    selected_id: Option<String>,
    list_offset: usize,
    detail_offset: usize,
}

impl State {
    pub fn sync(&mut self, models: &[Model]) {
        if self
            .selected_id
            .as_ref()
            .is_some_and(|id| models.iter().any(|model| &model.id == id))
        {
            return;
        }
        let order = display_order(models);
        let old_index = self.selected_index(models).unwrap_or(0);
        self.selected_id = order
            .get(old_index.min(order.len().saturating_sub(1)))
            .or_else(|| order.first())
            .map(|&raw_idx| models[raw_idx].id.clone());
        self.list_offset = 0;
        self.detail_offset = 0;
    }

    fn selected_index(&self, models: &[Model]) -> Option<usize> {
        let id = self.selected_id.as_ref()?;
        display_order(models)
            .into_iter()
            .position(|raw_idx| &models[raw_idx].id == id)
    }

    pub fn selected<'a>(&self, models: &'a [Model]) -> Option<&'a Model> {
        let visual_index = self.selected_index(models)?;
        let raw_index = *display_order(models).get(visual_index)?;
        models.get(raw_index)
    }

    pub fn move_selection(&mut self, models: &[Model], delta: isize) {
        if models.is_empty() {
            self.selected_id = None;
            self.detail_offset = 0;
            return;
        }
        let order = display_order(models);
        let index = self.selected_index(models).unwrap_or(0);
        let next = if delta < 0 {
            index.saturating_sub(1)
        } else {
            (index + 1).min(order.len() - 1)
        };
        self.selected_id = Some(models[order[next]].id.clone());
        self.detail_offset = 0;
    }

    pub fn page_detail(&mut self, delta: isize) {
        self.detail_offset = if delta < 0 {
            self.detail_offset.saturating_sub(5)
        } else {
            self.detail_offset.saturating_add(5)
        };
    }

    pub fn home_detail(&mut self) {
        self.detail_offset = 0;
    }
}

pub(super) struct Notice {
    pub message: String,
    pub error: bool,
    pub model_id: Option<String>,
    expires: Option<Instant>,
}

impl Notice {
    pub fn success(model_id: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            error: false,
            model_id: Some(model_id.into()),
            expires: Some(Instant::now() + SUCCESS_NOTICE_TTL),
        }
    }

    pub fn error(model_id: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            error: true,
            model_id: Some(model_id.into()),
            expires: None,
        }
    }

    pub fn expired(&self) -> bool {
        self.expires
            .is_some_and(|expires| Instant::now() >= expires)
    }
}

fn status_style(state: ModelState, color: bool) -> Style {
    if !color {
        return Style::default().add_modifier(Modifier::BOLD);
    }
    let color = match state {
        ModelState::Loaded => theme::OK,
        ModelState::Loading => theme::WARN,
        ModelState::Reading | ModelState::Generating => theme::ACCENT,
        ModelState::Asleep => theme::GLASS,
        ModelState::ParkedInRam => theme::FG_2,
        ModelState::Failed => theme::ERR,
        ModelState::Starting
        | ModelState::Unloaded
        | ModelState::Unavailable
        | ModelState::Unknown => theme::FG_3,
    };
    Style::default().fg(color).add_modifier(Modifier::BOLD)
}

fn adapter_badge_style(state: ModelState, color: bool) -> Style {
    let active = matches!(
        state,
        ModelState::Loaded | ModelState::Reading | ModelState::Generating
    );
    if !color {
        if active {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            Style::default().add_modifier(Modifier::DIM)
        }
    } else if active {
        Style::default()
            .fg(theme::ACCENT)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(theme::FG_3)
    }
}

fn state_label(model: &Model, state: ModelState) -> String {
    if state == ModelState::Unknown && !model.status.value.is_empty() {
        model.status.value.clone()
    } else {
        state.label().to_owned()
    }
}

fn state_icon(state: ModelState) -> &'static str {
    match state {
        ModelState::Loaded => "●",
        ModelState::Loading => "⬡",
        ModelState::Reading | ModelState::Generating => "⬢",
        ModelState::Asleep => "◐",
        ModelState::ParkedInRam => "◆",
        ModelState::Failed => "✗",
        ModelState::Unavailable | ModelState::Unknown => "—",
        ModelState::Starting | ModelState::Unloaded => "○",
    }
}

fn number(value: Option<u64>) -> String {
    value.map_or("—".into(), |value| value.to_string())
}

fn visual_height(lines: &[Line<'_>], width: u16) -> usize {
    let pane_width = usize::from(width.max(1));
    lines
        .iter()
        .map(|line| {
            let line_width = line.width();
            if line_width == 0 {
                1
            } else {
                line_width.div_ceil(pane_width)
            }
        })
        .sum()
}

fn content_below_heading(area: Rect) -> Rect {
    let top = if area.height >= 3 {
        2
    } else if area.height == 2 {
        1
    } else {
        area.height
    };
    Rect {
        x: area.x,
        y: area.y.saturating_add(top),
        width: area.width,
        height: area.height.saturating_sub(top),
    }
}

fn detail_width_columns(width: u16) -> Option<usize> {
    (width >= 28).then(|| usize::from(width / 2))
}

/// Draws the model list and details side by side on wide terminals and stacked
/// on narrow ones. The return value says whether details overflow the viewport.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw(
    frame: &mut Frame,
    area: Rect,
    models: Option<&[Model]>,
    activity: Option<&ModelActivity>,
    state: &mut State,
    pending: Option<&PendingCommand>,
    notice: Option<&Notice>,
    unauthorized: bool,
    endpoint_unavailable: bool,
    health: Option<&Health>,
    log_progress: Option<&str>,
    accent: Style,
    muted: Style,
    selected: Style,
    color: bool,
) -> bool {
    if area.width == 0 || area.height == 0 {
        return false;
    }
    if endpoint_unavailable {
        frame.render_widget(Line::styled("Models unavailable (listen-fd)", muted), area);
        return false;
    }
    let Some(models) = models else {
        let message = if unauthorized {
            "Models authorization failed"
        } else {
            "Models unavailable"
        };
        frame.render_widget(Line::styled(message, muted), area);
        return false;
    };
    state.sync(models);
    if models.is_empty() {
        frame.render_widget(Line::styled("No models reported", muted), area);
        return false;
    }

    let wide = area.width >= 90;
    let [list_panel, detail_panel] = if wide {
        Layout::horizontal([Constraint::Percentage(50), Constraint::Min(0)]).areas(area)
    } else {
        Layout::vertical([Constraint::Percentage(45), Constraint::Percentage(55)]).areas(area)
    };
    let list_panel = horizontal_margin(list_panel);
    let detail_panel = horizontal_margin(detail_panel);
    let heading = |frame: &mut Frame, panel: Rect, label: &str| {
        if panel.height > 0 && panel.width > 0 {
            frame.render_widget(
                Line::styled(label, muted),
                Rect {
                    x: panel.x,
                    y: panel.y,
                    width: panel.width,
                    height: 1,
                },
            );
        }
    };
    let detail_heading = if state
        .selected(models)
        .is_some_and(|model| model.parent_model().is_some())
    {
        "SELECTED ADAPTER"
    } else {
        "SELECTED MODEL"
    };
    heading(frame, list_panel, "MODELS");
    heading(frame, detail_panel, detail_heading);

    let list_area = content_below_heading(list_panel);
    let initializing = health.is_some_and(|health| health.loading || health.status == "starting");
    let blocked =
        controls_blocked_with_initialization(models, activity, pending.is_some(), initializing);
    let order = display_order(models);
    let status_width = (models
        .iter()
        .map(|model| {
            if model.parent_model().is_some() {
                "adapter".len()
            } else {
                state_label(model, model.state(activity)).chars().count() + 2
            }
        })
        .max()
        .unwrap_or(10)
        .clamp(10, 22) as u16)
        .min(list_panel.width.saturating_sub(13).max(8));
    let selected_index = state.selected_index(models);
    let rows = order.iter().enumerate().map(|(visual_index, &raw_index)| {
        let model = &models[raw_index];
        let model_state = model.state(activity);
        let marker = selection_marker(selected_index == Some(visual_index), false, accent);
        if model.parent_model().is_some() {
            Row::new(vec![
                Cell::from(Line::from(vec![
                    marker,
                    Span::styled("│ ", muted),
                    Span::raw(model.id.as_str()),
                ])),
                Cell::from(Span::styled(
                    "adapter",
                    adapter_badge_style(model_state, color),
                )),
            ])
        } else {
            let is_pending = pending.is_some_and(|pending| pending.model_id == model.id);
            let label = if is_pending {
                pending.unwrap().action.pending_label().to_owned()
            } else {
                state_label(model, model_state)
            };
            let style = if is_pending {
                status_style(ModelState::Loading, color)
            } else {
                status_style(model_state, color)
            };
            Row::new(vec![
                Cell::from(Line::from(vec![marker, Span::raw(model.id.as_str())])),
                Cell::from(Span::styled(
                    format!("{} {}", state_icon(model_state), label),
                    style,
                )),
            ])
        }
    });
    let table = Table::new(
        rows,
        [Constraint::Min(11), Constraint::Length(status_width)],
    )
    .row_highlight_style(selected)
    .column_spacing(2);
    let mut table_state = TableState::default()
        .with_selected(selected_index)
        .with_offset(state.list_offset);
    if list_area.height > 0 {
        frame.render_stateful_widget(table, list_area, &mut table_state);
    }
    state.list_offset = table_state.offset();

    let Some(model) = state.selected(models) else {
        return false;
    };
    let detail_area = content_below_heading(detail_panel);
    if detail_area.height == 0 || detail_area.width == 0 {
        return false;
    }
    let model_state = model.state(activity);
    let is_pending = pending.filter(|pending| {
        pending.model_id == model.id || model.parent_model() == Some(pending.model_id.as_str())
    });
    let status_text = is_pending
        .map(|pending| pending.action.pending_label().to_owned())
        .unwrap_or_else(|| state_label(model, model_state));
    let status_value_style = if is_pending.is_some() {
        status_style(ModelState::Loading, color)
    } else {
        status_style(model_state, color)
    };
    let context = number(model.context().filter(|context| *context > 0));
    let (running, queued) = model.counts(activity);
    let mut lines = vec![
        Line::styled(
            model.id.clone(),
            Style::default().add_modifier(Modifier::BOLD),
        ),
        Line::default(),
    ];
    let columns = detail_width_columns(detail_area.width);
    if let Some(parent) = model.parent_model() {
        if let Some(half) = columns {
            lines.push(Line::from(vec![
                Span::styled(format!("{:<half$}", "BASE MODEL"), muted),
                Span::styled("TYPE", muted),
            ]));
            lines.push(Line::from(vec![
                Span::raw(format!("{parent:<half$}")),
                Span::styled("Adapter", adapter_badge_style(model_state, color)),
            ]));
        } else {
            lines.push(Line::from(vec![
                Span::styled("BASE    ", muted),
                Span::raw(parent),
            ]));
            lines.push(Line::from(vec![
                Span::styled("TYPE    ", muted),
                Span::styled("Adapter", adapter_badge_style(model_state, color)),
            ]));
        }
        lines.push(Line::default());
    }
    if let Some(half) = columns {
        lines.push(Line::from(vec![
            Span::styled(format!("{:<half$}", "STATUS"), muted),
            Span::styled("CONTEXT", muted),
        ]));
        lines.push(Line::from(vec![
            Span::styled(format!("{status_text:<half$}"), status_value_style),
            Span::raw(context),
        ]));
        lines.push(Line::default());
        lines.push(Line::from(vec![
            Span::styled(format!("{:<half$}", "RUNNING"), muted),
            Span::styled("QUEUED", muted),
        ]));
        lines.push(Line::from(vec![
            Span::raw(format!("{:<half$}", number(running))),
            Span::raw(number(queued)),
        ]));
    } else {
        lines.push(Line::from(vec![
            Span::styled("STATUS  ", muted),
            Span::styled(status_text, status_value_style),
        ]));
        lines.push(Line::from(vec![
            Span::styled("CONTEXT ", muted),
            Span::raw(context),
        ]));
        lines.push(Line::default());
        lines.push(Line::from(vec![
            Span::styled("RUNNING ", muted),
            Span::raw(number(running)),
        ]));
        lines.push(Line::from(vec![
            Span::styled("QUEUED  ", muted),
            Span::raw(number(queued)),
        ]));
    }
    if model.parent_model().is_none() {
        let adapters: Vec<&str> = models
            .iter()
            .filter(|m| m.parent_model() == Some(model.id.as_str()))
            .map(|m| m.id.as_str())
            .collect();
        if !adapters.is_empty() {
            lines.push(Line::default());
            lines.push(Line::styled("ADAPTERS", muted));
            lines.push(Line::raw(adapters.join(", ")));
        }
    }
    lines.push(Line::default());

    // Fixed slots: progress first, then one contextual message (notice, error or reason).
    lines.push(if model_state == ModelState::Loading {
        let percent = health
            .filter(|health| {
                health.loading
                    && health
                        .model
                        .as_deref()
                        .is_none_or(|id| id == model.id || model.parent_model() == Some(id))
            })
            .and_then(|health| health.percent)
            .filter(|v| (0.0..=100.0).contains(v));
        if let Some(percent) = percent {
            let width = usize::from(detail_area.width.saturating_sub(8)).max(1);
            let filled = (percent.clamp(0., 100.) * width as f64 / 100.).round() as usize;
            let filled = filled.min(width);
            Line::from(vec![
                Span::styled("━".repeat(filled), accent),
                Span::styled("─".repeat(width.saturating_sub(filled)), muted),
                Span::styled(format!("  {percent:3.0}%"), accent),
            ])
        } else if let Some(progress) = log_progress {
            Line::styled(
                progress
                    .chars()
                    .take(detail_area.width as usize)
                    .collect::<String>(),
                accent,
            )
        } else {
            Line::default()
        }
    } else {
        Line::default()
    });
    let matching_notice =
        notice.filter(|notice| notice.model_id.as_deref().is_none_or(|id| id == model.id));
    let (message, message_style) = if let Some(notice) = matching_notice {
        (
            notice.message.clone(),
            if notice.error {
                status_style(ModelState::Failed, color)
            } else {
                muted
            },
        )
    } else if let Some(error) = model
        .status
        .error
        .as_deref()
        .filter(|error| !error.is_empty())
    {
        (
            format!("Error: {error}"),
            status_style(ModelState::Failed, color),
        )
    } else if let Some(parent) = model.parent_model() {
        (
            format!("Adapter on {parent} — manage via base model"),
            muted,
        )
    } else if model_state == ModelState::ParkedInRam
        && let Some(mib) = model.parked_mib
    {
        (
            format!("Parked in RAM: {:.1} GiB", mib as f64 / 1024.),
            status_style(ModelState::ParkedInRam, color),
        )
    } else if pending.is_some() {
        ("Command pending".into(), muted)
    } else if model.busy(activity) {
        ("Requests active or queued".into(), muted)
    } else if blocked {
        if model_state == ModelState::Loading {
            (String::new(), muted)
        } else if initializing && !health.is_some_and(|health| health.loading) {
            ("Waiting for model initialization".into(), muted)
        } else {
            ("Another model is loading".into(), muted)
        }
    } else {
        (String::new(), muted)
    };
    lines.push(Line::styled(message, message_style));

    let visual = visual_height(&lines, detail_area.width);
    let max_scroll = visual.saturating_sub(detail_area.height as usize);
    state.detail_offset = state.detail_offset.min(max_scroll);
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((state.detail_offset as u16, 0)),
        detail_area,
    );
    max_scroll > 0
}

pub(super) fn footer(
    models: &[Model],
    activity: Option<&ModelActivity>,
    state: &State,
    pending: Option<&PendingCommand>,
    initializing: bool,
) -> Vec<super::shortcuts::Hint> {
    let blocked =
        controls_blocked_with_initialization(models, activity, pending.is_some(), initializing);
    let mut actions = Vec::new();
    if let Some(model) = state.selected(models)
        && !blocked
        && !model.busy(activity)
    {
        let available = model.actions(activity, false);
        if let Some(action) = model.primary_action(activity, false) {
            actions.push(("Enter", action.verb()));
        }
        if available.contains(&Action::Unload) {
            actions.push(("U", "Unload"));
        }
        if available.contains(&Action::Sleep) {
            actions.push(("S", "Sleep"));
        }
    }
    actions.insert(0, ("↑↓", "Select"));
    actions.push(("Tab", "Home"));
    actions.push(("Shift+Tab", "Hardware"));
    actions
}
#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;

    fn model(id: &str, status: &str) -> Model {
        Model {
            id: id.into(),
            status: crate::models::ModelStatus {
                value: status.into(),
                error: None,
            },
            ..Default::default()
        }
    }

    #[test]
    fn success_notices_expire_but_errors_remain() {
        let mut success = Notice::success("a", "Load confirmed");
        assert!(!success.expired());
        success.expires = Some(Instant::now() - Duration::from_secs(1));
        assert!(success.expired());
        let error = Notice::error("a", "Load refused");
        assert!(!error.expired());
    }

    #[test]
    fn selection_follows_id_and_navigation_does_not_change_models() {
        let models = vec![model("a", "loaded"), model("b", "unloaded")];
        let mut state = State::default();
        state.sync(&models);
        state.move_selection(&models, 1);
        assert_eq!(state.selected(&models).unwrap().id, "b");
        let reordered = vec![models[1].clone(), models[0].clone()];
        state.sync(&reordered);
        assert_eq!(state.selected(&reordered).unwrap().id, "b");
        state.move_selection(&reordered, 1);
        assert_eq!(state.selected(&reordered).unwrap().id, "a");
    }

    #[test]
    fn details_render_beside_the_list_on_wide_terminals() {
        let models = vec![
            model("Qwen 3.8 FN", "unloaded"),
            model("Qwen4 35B A3B", "unloaded"),
            model("Inkling 2 Mini", "loaded"),
        ];
        let mut state = State::default();
        state.sync(&models);
        state.move_selection(&models, 1);
        state.move_selection(&models, 1);
        let backend = TestBackend::new(120, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                draw(
                    frame,
                    frame.area(),
                    Some(&models),
                    None,
                    &mut state,
                    None,
                    None,
                    false,
                    false,
                    None,
                    None,
                    Style::default(),
                    Style::default(),
                    Style::default(),
                    true,
                );
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let rows = (0..30)
            .map(|y| {
                (0..120)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect::<Vec<_>>();
        let heading = rows
            .iter()
            .find(|row| row.contains("MODELS") && row.contains("SELECTED MODEL"))
            .unwrap_or_else(|| panic!("{rows:#?}"));
        assert!(heading.find("MODELS").unwrap() < heading.find("SELECTED MODEL").unwrap());
        assert!(
            rows.iter()
                .any(|row| row.contains("STATUS") && row.contains("CONTEXT")),
            "{rows:#?}"
        );
        assert!(
            rows.iter().any(|row| row.contains("▎⬢ Inkling 2 Mini")),
            "{rows:#?}"
        );
        assert!(
            rows.iter()
                .any(|row| row.trim_start().starts_with("Loaded")),
            "{rows:#?}"
        );
    }

    #[test]
    fn details_render_below_the_list_on_narrow_terminals() {
        let models = vec![model("a", "loaded"), model("b", "unloaded")];
        let mut state = State::default();
        let backend = TestBackend::new(80, 18);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                draw(
                    frame,
                    frame.area(),
                    Some(&models),
                    None,
                    &mut state,
                    None,
                    None,
                    false,
                    false,
                    None,
                    None,
                    Style::default(),
                    Style::default(),
                    Style::default(),
                    true,
                );
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let rows = (0..18)
            .map(|y| {
                (0..80)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect::<Vec<_>>();
        let list_heading = rows.iter().position(|row| row.trim() == "MODELS").unwrap();
        let detail_heading = rows
            .iter()
            .position(|row| row.trim() == "SELECTED MODEL")
            .unwrap();
        assert!(detail_heading > list_heading, "{rows:#?}");
        assert!(rows.iter().any(|row| row.contains("STATUS")), "{rows:#?}");
    }

    #[test]
    fn loading_progress_and_contextual_reason_use_reserved_slots() {
        let loaded = model("a", "loaded");
        let states = vec![loaded.clone()];
        let mut state = State::default();
        let render = |models: &[Model],
                      activity: Option<&ModelActivity>,
                      health: Option<&Health>,
                      state: &mut State| {
            let backend = TestBackend::new(120, 30);
            let mut terminal = Terminal::new(backend).unwrap();
            terminal
                .draw(|frame| {
                    draw(
                        frame,
                        frame.area(),
                        Some(models),
                        activity,
                        state,
                        None,
                        None,
                        false,
                        false,
                        health,
                        None,
                        Style::default(),
                        Style::default(),
                        Style::default(),
                        true,
                    );
                })
                .unwrap();
            let buffer = terminal.backend().buffer();
            (0..30)
                .map(|y| {
                    (0..120)
                        .map(|x| buffer[(x, y)].symbol())
                        .collect::<String>()
                        .trim_end()
                        .to_owned()
                })
                .collect::<Vec<String>>()
        };

        let busy_rows = render(
            &states,
            Some(&ModelActivity {
                engine_model: Some("a".into()),
                state: Some("generating".into()),
                ..Default::default()
            }),
            None,
            &mut state,
        );
        let busy_text = busy_rows.join("\n");
        assert!(
            busy_text.contains("Requests active or queued"),
            "{busy_text}"
        );
        assert!(!busy_text.contains("destructive controls"), "{busy_text}");

        state.sync(&states);
        let idle_rows = render(&states, None, None, &mut state);
        let idle_status = idle_rows.iter().position(|row| row.contains("STATUS"));
        let idle_running = idle_rows.iter().position(|row| row.contains("RUNNING"));

        let loading = vec![model("a", "loading")];
        state.sync(&loading);
        let loading_rows = render(
            &loading,
            None,
            Some(&Health {
                loading: true,
                percent: Some(30.),
                model: Some("a".into()),
                ..Default::default()
            }),
            &mut state,
        );
        let loading_text = loading_rows.join("\n");
        assert!(loading_text.contains("30%"), "{loading_text}");
        assert!(
            !loading_text.contains("Waiting for model initialization or a pending command"),
            "{loading_text}"
        );
        assert_eq!(
            loading_rows.iter().position(|row| row.contains("STATUS")),
            idle_status
        );
        assert_eq!(
            loading_rows.iter().position(|row| row.contains("RUNNING")),
            idle_running
        );
    }

    #[test]
    fn renders_states_and_narrow_layout() {
        let mut models = vec![model("a", "loaded"), model("b", "unloaded")];
        models[1].parked_mib = Some(2048);
        let mut state = State::default();
        let backend = TestBackend::new(80, 18);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                draw(
                    frame,
                    frame.area(),
                    Some(&models),
                    None,
                    &mut state,
                    None,
                    None,
                    false,
                    false,
                    None,
                    None,
                    Style::default(),
                    Style::default(),
                    Style::default(),
                    true,
                );
            })
            .unwrap();
        let text = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(text.contains("Loaded"), "{text}");
        assert!(text.contains("Parked in RAM"), "{text}");
        assert!(text.contains("SELECTED MODEL"), "{text}");
    }

    #[test]
    fn no_color_and_authorization_are_explicit() {
        let plain = status_style(ModelState::Loaded, false);
        assert!(plain.fg.is_none());
        let colored = status_style(ModelState::Loaded, true);
        assert_eq!(colored.fg, Some(theme::OK));
        assert_eq!(
            status_style(ModelState::Loading, true).fg,
            Some(theme::WARN)
        );
        assert_eq!(
            status_style(ModelState::Generating, true).fg,
            Some(theme::ACCENT)
        );

        let mut state = State::default();
        let backend = TestBackend::new(60, 5);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                draw(
                    frame,
                    area,
                    None,
                    None,
                    &mut state,
                    None,
                    None,
                    true,
                    false,
                    None,
                    None,
                    Style::default(),
                    Style::default(),
                    Style::default(),
                    true,
                );
            })
            .unwrap();
        let text = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(text.contains("Models authorization failed"), "{text}");
    }

    #[test]
    fn tiny_areas_do_not_panic() {
        let models = vec![model("a", "loaded"), model("b", "unloaded")];
        for (width, height) in [(20, 1), (20, 2), (20, 5), (40, 12)] {
            let mut state = State::default();
            let backend = TestBackend::new(width, height);
            let mut terminal = Terminal::new(backend).unwrap();
            terminal
                .draw(|frame| {
                    let area = frame.area();
                    draw(
                        frame,
                        area,
                        Some(&models),
                        None,
                        &mut state,
                        None,
                        None,
                        false,
                        false,
                        None,
                        None,
                        Style::default(),
                        Style::default(),
                        Style::default(),
                        true,
                    );
                })
                .unwrap();
        }
    }

    #[test]
    fn adapter_shows_reason_and_omits_lifecycle_hints() {
        let mut adapter = model("Qwen4-pi", "loaded");
        adapter.parent = Some("Qwen4".into());
        let models = vec![model("Qwen4", "loaded"), adapter];

        let mut state = State::default();
        state.sync(&models);
        let base_hints = footer(&models, None, &state, None, false);
        assert!(base_hints.iter().any(|(key, _)| *key == "U"));
        assert!(base_hints.iter().any(|(key, _)| *key == "S"));

        state.move_selection(&models, 1);
        assert_eq!(state.selected(&models).unwrap().id, "Qwen4-pi");
        let adapter_hints = footer(&models, None, &state, None, false);
        assert!(
            !adapter_hints
                .iter()
                .any(|(key, _)| matches!(*key, "Enter" | "U" | "S")),
            "{adapter_hints:?}"
        );

        let backend = TestBackend::new(120, 20);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                draw(
                    frame,
                    area,
                    Some(&models),
                    None,
                    &mut state,
                    None,
                    None,
                    false,
                    false,
                    None,
                    None,
                    Style::default(),
                    Style::default(),
                    Style::default(),
                    true,
                );
            })
            .unwrap();
        let text = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(
            text.contains("Adapter on Qwen4 — manage via base model"),
            "{text}"
        );
    }

    #[test]
    fn adapters_group_under_base_model_and_navigate_in_display_order() {
        let mut adapter = model("AdapterA1", "loaded");
        adapter.parent = Some("BaseA".into());
        let mut orphan = model("OrphanAdapter", "unloaded");
        orphan.parent = Some("MissingBase".into());
        let models = vec![
            model("BaseA", "loaded"),
            model("BaseB", "unloaded"),
            adapter.clone(),
            orphan.clone(),
        ];

        let ordered_ids: Vec<&str> = display_order(&models)
            .into_iter()
            .map(|idx| models[idx].id.as_str())
            .collect();
        assert_eq!(
            ordered_ids,
            vec!["BaseA", "AdapterA1", "BaseB", "OrphanAdapter"]
        );

        let mut state = State::default();
        state.sync(&models);
        assert_eq!(state.selected(&models).unwrap().id, "BaseA");
        assert_eq!(state.selected_index(&models), Some(0));

        state.move_selection(&models, 1);
        assert_eq!(state.selected(&models).unwrap().id, "AdapterA1");
        assert_eq!(state.selected_index(&models), Some(1));

        state.move_selection(&models, 1);
        assert_eq!(state.selected(&models).unwrap().id, "BaseB");
        assert_eq!(state.selected_index(&models), Some(2));

        state.move_selection(&models, 1);
        assert_eq!(state.selected(&models).unwrap().id, "OrphanAdapter");
        assert_eq!(state.selected_index(&models), Some(3));

        state.move_selection(&models, -1);
        assert_eq!(state.selected(&models).unwrap().id, "BaseB");

        let reordered = vec![
            orphan,
            model("BaseB", "unloaded"),
            adapter,
            model("BaseA", "loaded"),
        ];
        state.sync(&reordered);
        assert_eq!(state.selected(&reordered).unwrap().id, "BaseB");
        assert_eq!(state.selected_index(&reordered), Some(0));
    }

    #[test]
    fn adapter_rows_render_indented_with_adapter_badge_and_detail_metadata() {
        let mut adapter_pi = model("Qwen4-pi", "loaded");
        adapter_pi.parent = Some("Qwen4".into());
        let mut adapter_hermes = model("Qwen4-hermes", "loaded");
        adapter_hermes.parent = Some("Qwen4".into());
        let models = vec![model("Qwen4", "loaded"), adapter_pi, adapter_hermes];

        let render_rows =
            |width: u16, height: u16, state: &mut State, pending: Option<&PendingCommand>| {
                let backend = TestBackend::new(width, height);
                let mut terminal = Terminal::new(backend).unwrap();
                terminal
                    .draw(|frame| {
                        draw(
                            frame,
                            frame.area(),
                            Some(&models),
                            None,
                            state,
                            pending,
                            None,
                            false,
                            false,
                            None,
                            None,
                            Style::default(),
                            Style::default(),
                            Style::default(),
                            true,
                        );
                    })
                    .unwrap();
                let buffer = terminal.backend().buffer();
                (0..height)
                    .map(|y| {
                        (0..width)
                            .map(|x| buffer[(x, y)].symbol())
                            .collect::<String>()
                            .trim_end()
                            .to_owned()
                    })
                    .collect::<Vec<String>>()
            };

        for (width, height) in [(120, 30), (80, 22)] {
            let mut state = State::default();
            state.sync(&models);

            let base_rows = render_rows(width, height, &mut state, None);
            let base_text = base_rows.join("\n");
            assert!(
                base_rows.iter().any(|row| row.contains("│ Qwen4-pi")),
                "{width}x{height}:\n{base_text}"
            );
            assert!(
                base_rows.iter().any(|row| row.contains("adapter")),
                "{width}x{height}:\n{base_text}"
            );
            assert!(
                base_rows
                    .iter()
                    .any(|row| row.contains("Qwen4") && row.contains("Loaded")),
                "{width}x{height}:\n{base_text}"
            );
            assert!(
                base_text.contains("SELECTED MODEL"),
                "{width}x{height}:\n{base_text}"
            );
            assert!(
                base_text.contains("ADAPTERS") && base_text.contains("Qwen4-pi, Qwen4-hermes"),
                "{width}x{height}:\n{base_text}"
            );

            state.move_selection(&models, 1);
            assert_eq!(state.selected(&models).unwrap().id, "Qwen4-pi");

            let adapter_rows = render_rows(width, height, &mut state, None);
            let adapter_text = adapter_rows.join("\n");
            assert!(
                adapter_text.contains("SELECTED ADAPTER"),
                "{width}x{height}:\n{adapter_text}"
            );
            assert!(
                adapter_rows
                    .iter()
                    .any(|row| row.contains("BASE MODEL") && row.contains("TYPE")),
                "{width}x{height}:\n{adapter_text}"
            );
            assert!(
                adapter_rows
                    .iter()
                    .any(|row| row.contains("Qwen4") && row.contains("Adapter")),
                "{width}x{height}:\n{adapter_text}"
            );
            if width >= 90 {
                assert!(
                    adapter_text.contains("Adapter on Qwen4 — manage via base model"),
                    "{width}x{height}:\n{adapter_text}"
                );
            } else {
                state.page_detail(1);
                let scrolled_text = render_rows(width, height, &mut state, None).join("\n");
                assert!(
                    scrolled_text.contains("Adapter on Qwen4 — manage via base model"),
                    "{width}x{height}:\n{scrolled_text}"
                );
                state.home_detail();
            }

            let pending = PendingCommand {
                request_id: 1,
                model_id: "Qwen4".into(),
                action: Action::Sleep,
            };
            let pending_rows = render_rows(width, height, &mut state, Some(&pending));
            let pending_text = pending_rows.join("\n");
            assert!(
                pending_text.contains("Sleeping…"),
                "{width}x{height}:\n{pending_text}"
            );
        }
    }

    #[test]
    fn adapter_badge_style_respects_loaded_state_and_no_color() {
        let active_colored = adapter_badge_style(ModelState::Loaded, true);
        assert_eq!(active_colored.fg, Some(theme::ACCENT));
        assert!(active_colored.add_modifier.contains(Modifier::BOLD));

        let unloaded_colored = adapter_badge_style(ModelState::Unloaded, true);
        assert_eq!(unloaded_colored.fg, Some(theme::FG_3));

        let active_plain = adapter_badge_style(ModelState::Loaded, false);
        assert!(active_plain.fg.is_none());
        assert!(active_plain.add_modifier.contains(Modifier::BOLD));

        let unloaded_plain = adapter_badge_style(ModelState::Unloaded, false);
        assert!(unloaded_plain.fg.is_none());
        assert!(unloaded_plain.add_modifier.contains(Modifier::DIM));
    }
}
