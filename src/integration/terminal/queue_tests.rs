use super::tests::{metrics_from, models_from, preview, snapshot_full};
use super::{SessionReportState, start_serving_report};

#[test]
fn queue_title_names_only_the_owner_of_all_requests() {
    for (models, expected) in [
        (
            r#"[{"id":"A","running":1,"queued":0},{"id":"B","queued":2}]"#,
            "basalt · 1 active · 2 queued",
        ),
        (
            r#"[{"id":"A","running":1,"queued":1},{"id":"B","queued":1}]"#,
            "basalt · 1 active · 2 queued",
        ),
        (
            r#"[{"id":"A","running":1},{"id":"B"}]"#,
            "basalt · 1 active · 2 queued",
        ),
        (
            r#"[{"id":"A","running":1,"queued":2},{"id":"B","queued":0}]"#,
            "basalt · A · 1 active · 2 queued",
        ),
        (r#"[{"id":"B","queued":2}]"#, "basalt · 1 active · 2 queued"),
    ] {
        let sample = snapshot_full(
            None,
            Some(metrics_from(
                r#"{"engine":{"model":"A"},"live":{"slots":{"active":1},"queued":2}}"#,
            )),
            Some(models_from(models)),
        );
        let mut state = SessionReportState::new(start_serving_report(None, 8080));
        let report = state.next(&sample, &preview(), None, true, None).unwrap();
        assert_eq!(report.title(), expected, "{models}");
        assert_eq!(report.message(), "1 active · 2 queued");
    }
}
