use super::tests::{metrics_from, models_from, preview, snapshot_full};
use super::{SessionReportState, start_serving_report};
use crate::telemetry::Health;

#[test]
fn loaded_health_does_not_hide_another_models_load_progress() {
    let sample = snapshot_full(
        Some(Health {
            model: Some("A".into()),
            loaded: true,
            ..Default::default()
        }),
        Some(metrics_from(
            r#"{"engine":{"model":"B"},"live":{"state":"loading","load":{"percent":42.8},"models":[{"model":"A","state":"generating"},{"model":"B","state":"loading"}]}}"#,
        )),
        Some(models_from(
            r#"[{"id":"A","status":{"value":"loaded"}},{"id":"B","status":{"value":"loading"}}]"#,
        )),
    );
    let mut state = SessionReportState::new(start_serving_report(None, 8080));
    let report = state.next(&sample, &preview(), None, true, None).unwrap();
    assert_eq!(report.title(), "basalt · Generating + Loading");
    assert_eq!(report.progress(), Some(42));
    assert_eq!(report.message(), "Generating · Loading B 42%");
}

#[test]
fn anonymous_loaded_health_does_not_hide_another_models_load_progress() {
    let sample = snapshot_full(
        Some(Health {
            loaded: true,
            ..Default::default()
        }),
        Some(metrics_from(
            r#"{"engine":{"model":"B"},"live":{"state":"loading","load":{"percent":42.8},"models":[{"model":"A","state":"idle"},{"model":"B","state":"loading"}]}}"#,
        )),
        Some(models_from(
            r#"[{"id":"A","status":{"value":"loaded"}},{"id":"B","status":{"value":"loading"}}]"#,
        )),
    );
    let mut state = SessionReportState::new(start_serving_report(None, 8080));
    let report = state.next(&sample, &preview(), None, true, None).unwrap();
    assert_eq!(report.progress(), Some(42));
    assert_eq!(report.message(), "Loading B · 42%");
}

#[test]
fn idle_metrics_do_not_restore_an_unloaded_model_without_model_list() {
    let sample = snapshot_full(
        Some(Health {
            model: Some("A".into()),
            loaded: false,
            ..Default::default()
        }),
        Some(metrics_from(
            r#"{"engine":{"model":"A"},"live":{"state":"idle"}}"#,
        )),
        None,
    );
    let mut state = SessionReportState::new(start_serving_report(None, 8080));
    let report = state.next(&sample, &preview(), None, true, None).unwrap();
    assert_eq!(report.title(), "basalt · Waiting");
}

#[test]
fn idle_engine_model_is_not_ready_when_other_health_model_is_unloaded() {
    let sample = snapshot_full(
        Some(Health {
            model: Some("B".into()),
            loaded: false,
            ..Default::default()
        }),
        Some(metrics_from(
            r#"{"engine":{"model":"A"},"live":{"state":"idle"}}"#,
        )),
        None,
    );
    let mut state = SessionReportState::new(start_serving_report(None, 8080));
    let report = state.next(&sample, &preview(), None, true, None).unwrap();
    assert_eq!(report.title(), "basalt · Waiting");
}

#[test]
fn explicit_live_model_idle_survives_other_health_model_unloaded() {
    let sample = snapshot_full(
        Some(Health {
            model: Some("B".into()),
            loaded: false,
            ..Default::default()
        }),
        Some(metrics_from(
            r#"{"engine":{"model":"A"},"live":{"state":"idle","models":[{"model":"A","state":"idle"}]}}"#,
        )),
        None,
    );
    let mut state = SessionReportState::new(start_serving_report(None, 8080));
    let report = state.next(&sample, &preview(), None, true, None).unwrap();
    assert_eq!(report.title(), "basalt · A · Ready");
}
