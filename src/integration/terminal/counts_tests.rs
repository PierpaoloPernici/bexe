use super::tests::{metrics_from, models_from, preview, snapshot_full};
use super::{SessionReportState, TerminalReport, start_serving_report};

fn report(health: &str, metrics: &str, models: &str) -> TerminalReport {
    let snapshot = snapshot_full(
        Some(serde_json::from_str(health).unwrap()),
        Some(metrics_from(metrics)),
        Some(models_from(models)),
    );
    SessionReportState::new(start_serving_report(None, 8080))
        .next(&snapshot, &preview(), None, true, None)
        .unwrap()
}

#[test]
fn anonymous_health_load_matches_single_named_loading_base() {
    let r = report(
        r#"{"loading":true,"percent":42}"#,
        r#"{"engine":{"model":"A"},"live":{"state":"loading"}}"#,
        r#"[{"id":"A","status":{"value":"loading"}}]"#,
    );
    assert_eq!(r.title(), "basalt · A · Loading 42%");
    assert_eq!(r.progress(), Some(42));
}

#[test]
fn aggregate_generation_does_not_add_a_second_worker() {
    let r = report(
        r#"{"loaded":true,"model":"A"}"#,
        r#"{"engine":{"model":"A"},"live":{"state":"generating","tok_s":125}}"#,
        r#"[{"id":"A","status":{"value":"loaded"},"running":1},{"id":"B","status":{"value":"loading"}}]"#,
    );
    assert_eq!(r.message(), "Generating · Loading B");
}

#[test]
fn stale_engine_does_not_reactivate_an_unloaded_base() {
    let r = report(
        r#"{"loaded":true,"model":"B"}"#,
        r#"{"engine":{"model":"A"},"live":{"state":"generating","tok_s":125}}"#,
        r#"[{"id":"A","status":{"value":"unloaded"}},{"id":"B","status":{"value":"loaded"},"running":1}]"#,
    );
    assert_eq!(r.title(), "basalt · B · Working");
    assert_eq!(r.speed(), None);
}

#[test]
fn duplicate_base_runs_with_conflicting_speeds_do_not_report_speed() {
    for (first, second) in [(90, 100), (100, 90)] {
        let snapshot = snapshot_full(
            Some(serde_json::from_str(r#"{"loaded":true,"model":"A"}"#).unwrap()),
            Some(metrics_from(&format!(
                r#"{{"engine":{{"model":"A"}},"live":{{"state":"generating","tok_s":190,"models":[{{"model":"A","state":"generating","tok_s":{first}}},{{"model":"adapter/A","state":"generating","tok_s":{second}}}]}}}}"#
            ))),
            Some(models_from(
                r#"[{"id":"A","status":{"value":"loaded"}},{"id":"adapter/A","parent":"A","status":{"value":"loaded"}}]"#,
            )),
        );
        let report = SessionReportState::new(start_serving_report(None, 8080))
            .next(&snapshot, &preview(), None, true, None)
            .unwrap();
        assert_eq!(report.title(), "basalt · A · Generating");
        assert_eq!(report.speed(), None);
    }
}
