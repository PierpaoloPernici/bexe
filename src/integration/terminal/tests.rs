use super::*;
use crate::config::TerminalMode;
use crate::models::Action;
use crate::telemetry::{Health, Metrics};
use std::path::PathBuf;

fn env(term_program: Option<&str>) -> TerminalEnv {
    TerminalEnv {
        term_program: term_program.map(str::to_owned),
        stdout_is_terminal: true,
    }
}

pub(super) fn preview() -> ConfigPreview {
    ConfigPreview {
        path: PathBuf::from("basalt_config.test.json"),
        host: None,
        port: None,
        listen_fd: None,
        models: vec![crate::config::ModelPreview {
            model: "model.basalt".to_owned(),
            base: None,
            adapters: Vec::new(),
            alias: Some("Test model".to_owned()),
            context: None,
            quantization: None,
            devices: None,
        }],
    }
}

#[test]
fn redirected_stdout_suppresses_titles_and_status_reports() {
    for host in ["rex", "Orca"] {
        for mode in [TerminalMode::Auto, TerminalMode::Always] {
            let mut redirected = env(Some(host));
            redirected.stdout_is_terminal = false;
            let mut reporter = TerminalReporter::new(mode, redirected);
            let mut out = Vec::new();
            let now = Instant::now();
            reporter.begin_session();
            reporter.write_session_report(&mut out, &start_serving_report(None, 8080), now);
            reporter.write_session_report(&mut out, &TerminalReport::PickerIdle, now);
            reporter.write_final_report(&mut out, &TerminalReport::exit(0), now);
            assert!(out.is_empty());
        }
    }
}

#[test]
fn detects_supported_hosts_case_insensitively() {
    assert_eq!(
        TerminalHost::from_term_program("rex"),
        Some(TerminalHost::Rex)
    );
    assert_eq!(
        TerminalHost::from_term_program("Orca"),
        Some(TerminalHost::Orca)
    );
    assert_eq!(
        TerminalHost::from_term_program("ORCA"),
        Some(TerminalHost::Orca)
    );
    assert_eq!(TerminalHost::from_term_program("xterm-256color"), None);
    assert_eq!(TerminalHost::from_term_program(""), None);
    assert_eq!(env(Some("rex")).host(), Some(TerminalHost::Rex));
    assert_eq!(env(Some("Orca")).host(), Some(TerminalHost::Orca));
    assert_eq!(env(None).host(), None);
}

#[test]
fn base64_encodes_rfc4648_and_utf8() {
    assert_eq!(encode_base64(b""), "");
    assert_eq!(encode_base64(b"f"), "Zg==");
    assert_eq!(encode_base64(b"fo"), "Zm8=");
    assert_eq!(encode_base64(b"foo"), "Zm9v");
    assert_eq!(encode_base64(b"foob"), "Zm9vYg==");
    assert_eq!(encode_base64(b"fooba"), "Zm9vYmE=");
    assert_eq!(encode_base64(b"foobar"), "Zm9vYmFy");
    assert_eq!(
        encode_base64(b"serving on http://localhost:8080"),
        "c2VydmluZyBvbiBodHRwOi8vbG9jYWxob3N0OjgwODA="
    );
    assert_eq!(encode_base64("café".as_bytes()), "Y2Fmw6k=");
}

#[test]
fn report_formatting_sanitizes_controls_and_bounds_utf8() {
    assert_eq!(
        format_title("basalt \u{00b7} ready"),
        "\x1b]2;basalt \u{00b7} ready\x07"
    );
    assert_eq!(
        format_status(ReportStatus::Working, "Loading"),
        "\x1b]7501;state=working:app=basalt:msg=TG9hZGluZw==\x1b\\"
    );
    assert_eq!(
        format_status_progress(ReportStatus::Working, Some(42), "Loading"),
        "\x1b]7501;state=working:app=basalt:progress=42:msg=TG9hZGluZw==\x1b\\"
    );
    assert_eq!(
        format_status_progress(ReportStatus::Working, Some(101), "Loading"),
        "\x1b]7501;state=working:app=basalt:msg=TG9hZGluZw==\x1b\\"
    );

    let injected = "A\x1b]2;bad\x07B\u{0085}C\u{007f}D";
    assert_eq!(strip_controls(injected), "A]2;badBCD");
    assert_eq!(sanitize_title(injected), "A]2;badBCD");
    assert_eq!(format_title(injected), "\x1b]2;A]2;badBCD\x07");
    let status = format_status(ReportStatus::Working, injected);
    assert!(!status.contains('\x1b') || status.matches('\x1b').count() == 2);
    assert!(!status.contains('\u{0007}'));
    let body = status
        .strip_prefix("\x1b]7501;")
        .and_then(|s| s.strip_suffix("\x1b\\"))
        .unwrap();
    let msg = body.split(":msg=").nth(1).unwrap();
    assert_eq!(decode_base64(msg).as_deref(), Some("A]2;badBCD"));

    // Long Unicode stays valid UTF-8 and within the protocol limits.
    let long = "é".repeat(3000);
    let message = sanitize_message(&long);
    assert!(message.len() <= MSG_MAX_DECODED);
    assert!(message.is_char_boundary(message.len()));
    let encoded = encode_base64(message.as_bytes());
    assert!(encoded.len() <= MSG_MAX_ENCODED);
    let sequence = format_status(ReportStatus::Working, &long);
    assert!(sequence.len() <= OSC_MAX_BYTES);

    let long_title = "é".repeat(1000);
    let title = sanitize_title(&long_title);
    assert!(title.len() <= TITLE_MAX_BYTES);
    assert!(title.len().is_multiple_of(2));
}

fn decode_base64(input: &str) -> Option<String> {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes = input.as_bytes();
    if !bytes.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::new();
    for chunk in bytes.chunks(4) {
        let mut values = [0u32; 4];
        for (i, byte) in chunk.iter().enumerate() {
            values[i] = match byte {
                b'=' => 0,
                _ => table_index(TABLE, *byte)? as u32,
            };
        }
        let triple = (values[0] << 18) | (values[1] << 12) | (values[2] << 6) | values[3];
        out.push((triple >> 16) as u8);
        if chunk[2] != b'=' {
            out.push((triple >> 8) as u8);
        }
        if chunk[3] != b'=' {
            out.push(triple as u8);
        }
    }
    String::from_utf8(out).ok()
}

fn table_index(table: &[u8; 64], byte: u8) -> Option<usize> {
    table.iter().position(|candidate| *candidate == byte)
}

#[test]
fn osc_formatting_and_deduplication() {
    let mut reporter = TerminalReporter::new(TerminalMode::Auto, env(Some("rex")));
    let mut out = Vec::new();
    let now = Instant::now();
    reporter.write_picker_report(&mut out, &TerminalReport::PickerIdle, now);
    reporter.write_picker_report(&mut out, &TerminalReport::PickerIdle, now);
    let expected = format!(
        "{}{}",
        format_title("bexe \u{00b7} Choose a configuration"),
        format_status(ReportStatus::Idle, "Choose a configuration")
    );
    assert_eq!(String::from_utf8(out.clone()).unwrap(), expected);

    // Invalidating the title cache restores only the title after an editor.
    out.clear();
    reporter.invalidate_title_cache();
    reporter.write_picker_report(&mut out, &TerminalReport::PickerIdle, now);
    assert_eq!(
        String::from_utf8(out).unwrap(),
        format_title("bexe \u{00b7} Choose a configuration")
    );
}

#[test]
fn both_hosts_receive_identical_reports_and_gating() {
    let sequence_for = |term: &str| {
        let mut reporter = TerminalReporter::new(TerminalMode::Auto, env(Some(term)));
        let mut out = Vec::new();
        let now = Instant::now();
        reporter.begin_session();
        reporter.write_session_report(&mut out, &start_serving_report(None, 8080), now);
        reporter.write_final_report(&mut out, &TerminalReport::exit(0), now);
        out
    };
    let rex = sequence_for("rex");
    assert_eq!(rex, sequence_for("Orca"));
    let text = String::from_utf8(rex).unwrap();
    assert!(text.contains("\x1b]7501;state=working:app=basalt:msg="));
    assert!(text.contains("\x1b]7501;state=done:app=basalt:msg="));
    assert!(text.contains(&format_status(
        ReportStatus::Working,
        "Starting Basalt \u{00b7} serving on http://localhost:8080"
    )));
}

#[test]
fn gating_never_emits_outside_supported_hosts_or_when_disabled() {
    for (mode, env) in [
        (TerminalMode::Auto, env(None)),
        (TerminalMode::Auto, env(Some("xterm-256color"))),
        (TerminalMode::Always, env(None)),
        (TerminalMode::Never, env(Some("rex"))),
        (TerminalMode::Never, env(Some("Orca"))),
    ] {
        let mut reporter = TerminalReporter::new(mode, env);
        assert!(!reporter.is_enabled());
        let mut out = Vec::new();
        let now = Instant::now();
        reporter.begin_session();
        reporter.write_session_report(&mut out, &start_serving_report(None, 8080), now);
        reporter.write_picker_report(&mut out, &TerminalReport::PickerIdle, now);
        reporter.write_final_report(&mut out, &TerminalReport::exit(0), now);
        assert!(out.is_empty());
    }
    assert!(TerminalReporter::new(TerminalMode::Auto, env(Some("rex"))).is_enabled());
    assert!(TerminalReporter::new(TerminalMode::Auto, env(Some("Orca"))).is_enabled());
    assert!(TerminalReporter::new(TerminalMode::Always, env(Some("rex"))).is_enabled());
    assert!(TerminalReporter::new(TerminalMode::Always, env(Some("Orca"))).is_enabled());
}

fn snapshot(health: Option<Health>, metrics: Option<Metrics>) -> Snapshot {
    Snapshot {
        health,
        metrics,
        models: None,
        unauthorized: false,
    }
}

fn decode_and_assert_reports(out: &[u8]) -> Vec<(ReportStatus, Option<u8>, String)> {
    let text = String::from_utf8_lossy(out);
    let mut reports = Vec::new();
    for chunk in text.split("\x1b]7501;").skip(1) {
        let body = chunk
            .strip_suffix("\x1b\\")
            .unwrap_or_else(|| chunk.split('\x1b').next().unwrap());
        let mut state = None;
        let mut progress = None;
        let mut msg = None;
        for pair in body.split(':') {
            let (key, value) = pair.split_once('=').unwrap();
            match key {
                "state" => {
                    state = Some(match value {
                        "working" => ReportStatus::Working,
                        "done" => ReportStatus::Done,
                        "idle" => ReportStatus::Idle,
                        "error" => ReportStatus::Error,
                        other => panic!("unexpected state {other}"),
                    });
                }
                "progress" => progress = Some(value.parse::<u8>().unwrap()),
                "msg" => msg = decode_base64(value),
                _ => {}
            }
        }
        assert!(body.contains("app=basalt"));
        reports.push((state.unwrap(), progress, msg.unwrap()));
    }
    reports
}

#[test]
fn loading_progress_precedence_truncation_and_removal() {
    let preview = preview();
    let startup = start_serving_report(None, 8080);
    let mut state = SessionReportState::new(startup.clone());
    let mut reporter = TerminalReporter::new(TerminalMode::Auto, env(Some("rex")));
    reporter.begin_session();
    let mut out = Vec::new();
    let t0 = Instant::now();
    // Log progress before the ready signal.
    let report = state
        .next(
            &snapshot(None, None),
            &preview,
            Some("[server] loading model weights 0.0%"),
            false,
            None,
        )
        .unwrap();
    assert_eq!(report.progress(), Some(0));
    reporter.write_session_report(&mut out, &report, t0);

    // Health percent wins over metrics and logs.
    let report = state
        .next(
            &snapshot(
                Some(Health {
                    loading: true,
                    percent: Some(42.9),
                    ..Default::default()
                }),
                Some(serde_json::from_str(r#"{"live":{"load":{"percent":10}}}"#).unwrap()),
            ),
            &preview,
            Some("[server] loading model weights 30%"),
            true,
            None,
        )
        .unwrap();
    assert_eq!(report.progress(), Some(42));
    reporter.write_session_report(&mut out, &report, t0);

    // Metrics replaces a missing health percent.
    let report = state
        .next(
            &snapshot(
                Some(Health {
                    loading: true,
                    percent: None,
                    ..Default::default()
                }),
                Some(serde_json::from_str(r#"{"live":{"load":{"percent":55.9}}}"#).unwrap()),
            ),
            &preview,
            Some("[server] loading model weights 30%"),
            true,
            None,
        )
        .unwrap();
    assert_eq!(report.progress(), Some(55));

    // Invalid percent falls back to the current log line.
    let report = state
        .next(
            &snapshot(
                Some(Health {
                    loading: true,
                    percent: Some(f64::NAN),
                    ..Default::default()
                }),
                Some(serde_json::from_str(r#"{"live":{"load":{"percent":101}}}"#).unwrap()),
            ),
            &preview,
            Some("[server] loading model weights 30%"),
            true,
            None,
        )
        .unwrap();
    assert_eq!(report.progress(), Some(30));

    // New loading sample without any valid percent removes progress.
    let report = state
        .next(
            &snapshot(
                Some(Health {
                    loading: true,
                    percent: None,
                    ..Default::default()
                }),
                Some(serde_json::from_str(r#"{"live":{"load":{}}}"#).unwrap()),
            ),
            &preview,
            None,
            true,
            None,
        )
        .unwrap();
    assert_eq!(report.progress(), None);
    reporter.write_session_report(&mut out, &report, t0);

    // A new load and a switch straight to generation both clear progress.
    let report = state
        .next(
            &snapshot(
                Some(Health {
                    loading: true,
                    percent: Some(12.0),
                    ..Default::default()
                }),
                None,
            ),
            &preview,
            None,
            true,
            None,
        )
        .unwrap();
    assert_eq!(report.progress(), Some(12));
    reporter.write_session_report(&mut out, &report, t0);
    let report = state
        .next(
            &snapshot(
                Some(Health {
                    loaded: true,
                    model: Some("Qwen4-35B".to_owned()),
                    ..Default::default()
                }),
                Some(
                    serde_json::from_str(
                        r#"{"engine":{"model":"Qwen4-35B"},"live":{"state":"generating","tok_s":125}}"#,
                    )
                    .unwrap(),
                ),
            ),
            &preview,
            None,
            true,
            None,
        )
        .unwrap();
    assert_eq!(report.progress(), None);
    assert!(report.message().contains("125 tok/s"));
    reporter.write_session_report(&mut out, &report, t0);

    let reports = decode_and_assert_reports(&out);
    assert!(reports.iter().any(|(_, p, _)| *p == Some(42)));
    let last = reports.last().unwrap();
    assert_eq!(last.1, None);
    assert_eq!(last.0, ReportStatus::Working);
    assert!(last.2.contains("125 tok/s"));
}

#[test]
fn loading_reaches_100_restarts_and_clears_progress_on_generation() {
    let preview = preview();
    let startup = start_serving_report(None, 8080);
    let mut state = SessionReportState::new(startup);
    let mut reporter = TerminalReporter::new(TerminalMode::Auto, env(Some("rex")));
    reporter.begin_session();
    let t0 = Instant::now();
    let mut out = Vec::new();
    for (percent, expected) in [(100.0, Some(100)), (100.0, Some(100)), (5.0, Some(5))] {
        let report = state
            .next(
                &snapshot(
                    Some(Health {
                        loading: true,
                        percent: Some(percent),
                        ..Default::default()
                    }),
                    None,
                ),
                &preview,
                None,
                true,
                None,
            )
            .unwrap();
        assert_eq!(report.progress(), expected);
        reporter.write_session_report(&mut out, &report, t0);
    }
    let report = state
        .next(
            &snapshot(
                Some(Health {
                    loaded: true,
                    model: Some("Qwen4-35B".to_owned()),
                    ..Default::default()
                }),
                Some(
                    serde_json::from_str(
                        r#"{"engine":{"model":"Qwen4-35B"},"live":{"state":"generating"}}"#,
                    )
                    .unwrap(),
                ),
            ),
            &preview,
            None,
            true,
            None,
        )
        .unwrap();
    assert_eq!(report.progress(), None);
    reporter.write_session_report(&mut out, &report, t0);
    let reports = decode_and_assert_reports(&out);
    assert!(
        reports
            .iter()
            .any(|(_, progress, _)| *progress == Some(100))
    );
    let last = reports.last().unwrap();
    assert_eq!(last.1, None);
    assert_eq!(last.0, ReportStatus::Working);
    assert!(last.2.starts_with("Generating"));
}

#[test]
fn ambiguous_active_model_uses_a_generic_title() {
    let mut preview = preview();
    preview.models.push(crate::config::ModelPreview {
        model: "other.basalt".to_owned(),
        base: None,
        adapters: Vec::new(),
        alias: Some("Other model".to_owned()),
        context: None,
        quantization: None,
        devices: None,
    });
    let metrics: Metrics = serde_json::from_str(
        r#"{"engine":{"model":"Test model"},"live":{"state":"generating","slots":{"active":1},"models":[{"model":"Test model","state":"generating"},{"model":"Other model","state":"reading"}]}}"#,
    )
    .unwrap();
    let health = Health {
        loaded: true,
        model: Some("Test model".to_owned()),
        ..Default::default()
    };
    let mut state = SessionReportState::new(start_serving_report(None, 8080));
    let report = state
        .next(
            &snapshot(Some(health), Some(metrics)),
            &preview,
            None,
            true,
            None,
        )
        .unwrap();
    assert_eq!(report.title(), "basalt \u{00b7} 2 models active");
    assert_eq!(report.message(), "2 models active");
    assert_eq!(report.speed(), None);
}

#[test]
fn phases_prefer_queue_and_drop_previous_speed() {
    let preview = preview();
    let startup = start_serving_report(None, 8080);
    let mut state = SessionReportState::new(startup);
    let health = Health {
        loaded: true,
        model: Some("Qwen4-35B".to_owned()),
        ..Default::default()
    };
    let reading: Metrics = serde_json::from_str(
        r#"{"engine":{"model":"Qwen4-35B"},"live":{"state":"reading","prefill_tok_s_mean":500,"tok_s":10}}"#,
    )
    .unwrap();
    let report = state
        .next(
            &snapshot(Some(health.clone()), Some(reading)),
            &preview,
            None,
            true,
            None,
        )
        .unwrap();
    assert_eq!(report.message(), "Processing prompt");
    assert_eq!(report.state(), ReportStatus::Working);

    let generating: Metrics = serde_json::from_str(
        r#"{"engine":{"model":"Qwen4-35B"},"live":{"state":"generating","tok_s":125},"requests":[{"decode_tok_s":500}]}"#,
    )
    .unwrap();
    let report = state
        .next(
            &snapshot(Some(health.clone()), Some(generating)),
            &preview,
            None,
            true,
            None,
        )
        .unwrap();
    assert_eq!(report.message(), "Generating \u{00b7} 125 tok/s");
    assert_eq!(
        report.title(),
        "basalt \u{00b7} Qwen4-35B \u{00b7} 125 tok/s"
    );

    // Queue/concurrency takes precedence over generation.
    let queued: Metrics = serde_json::from_str(
        r#"{"engine":{"model":"Qwen4-35B"},"live":{"state":"generating","tok_s":125,"slots":{"active":2},"queued":3}}"#,
    )
    .unwrap();
    let report = state
        .next(
            &snapshot(Some(health.clone()), Some(queued)),
            &preview,
            None,
            true,
            None,
        )
        .unwrap();
    assert_eq!(report.message(), "2 active \u{00b7} 3 queued");
    assert_eq!(report.progress(), None);

    // Idle with a previous request rate still shows inactivity and no speed.
    let idle: Metrics = serde_json::from_str(
        r#"{"engine":{"model":"Qwen4-35B"},"live":{"state":"idle"},"requests":[{"decode_tok_s":500}]}"#,
    )
    .unwrap();
    let report = state
        .next(
            &snapshot(Some(health.clone()), Some(idle)),
            &preview,
            None,
            true,
            None,
        )
        .unwrap();
    assert_eq!(report.message(), "Qwen4-35B ready");
    assert_eq!(report.speed(), None);

    // Any pending unload command reports unloading, even for another model.
    let pending = PendingCommand {
        request_id: 1,
        model_id: "Other model".to_owned(),
        action: Action::Unload,
    };
    let idle_unloading: Metrics =
        serde_json::from_str(r#"{"engine":{"model":"Qwen4-35B"},"live":{"state":"idle"}}"#)
            .unwrap();
    let report = state
        .next(
            &snapshot(Some(health.clone()), Some(idle_unloading)),
            &preview,
            None,
            true,
            Some(&pending),
        )
        .unwrap();
    assert_eq!(report.message(), "Unloading model");
    assert_eq!(
        report.title(),
        "basalt \u{00b7} Other model \u{00b7} Unloading"
    );

    // Generating without a live counter neither invents nor reuses a speed.
    let generating_missing: Metrics = serde_json::from_str(
        r#"{"engine":{"model":"Qwen4-35B"},"live":{"state":"generating"},"requests":[{"decode_tok_s":500}]}"#,
    )
    .unwrap();
    let report = state
        .next(
            &snapshot(Some(health.clone()), Some(generating_missing)),
            &preview,
            None,
            true,
            None,
        )
        .unwrap();
    assert_eq!(report.message(), "Generating");
    assert_eq!(report.speed(), None);
}

#[test]
fn model_activity_overrides_idle_when_metrics_drop() {
    let preview = preview();
    let mut state = SessionReportState::new(start_serving_report(None, 8080));
    let health = Health {
        loaded: true,
        model: Some("A".into()),
        ..Default::default()
    };
    let idle = serde_json::from_str(r#"{"live":{"state":"idle"}}"#).unwrap();
    let mut sample = snapshot(Some(health), Some(idle));
    let report = state.next(&sample, &preview, None, true, None).unwrap();
    assert_eq!(report.state(), ReportStatus::Idle);

    sample.metrics = None;
    for counters in [r#"[{"id":"B","running":1}]"#, r#"[{"id":"B","queued":1}]"#] {
        sample.models = Some(serde_json::from_str(counters).unwrap());
        let report = state.next(&sample, &preview, None, true, None).unwrap();
        assert_eq!(report.state(), ReportStatus::Working);
        assert!(!report.title().contains(" · A · "));
    }
    sample.unauthorized = true;
    assert!(state.next(&sample, &preview, None, true, None).is_none());
}

#[test]
fn sleeping_partial_and_lost_telemetry_keep_or_restore_state() {
    let preview = preview();
    let startup = start_serving_report(None, 8080);
    let mut state = SessionReportState::new(startup);
    let health = Health {
        loaded: true,
        model: Some("Qwen4-35B".to_owned()),
        ..Default::default()
    };
    let generating: Metrics = serde_json::from_str(
        r#"{"engine":{"model":"Qwen4-35B"},"live":{"state":"generating","tok_s":125}}"#,
    )
    .unwrap();
    let report = state
        .next(
            &snapshot(Some(health.clone()), Some(generating)),
            &preview,
            None,
            true,
            None,
        )
        .unwrap();
    assert!(report.message().contains("125 tok/s"));

    // Metrics loss is unknown activity: keep the previous report.
    assert!(
        state
            .next(
                &snapshot(Some(health.clone()), None),
                &preview,
                None,
                true,
                None
            )
            .is_none()
    );
    // Partial live data with no state and no counters is also unknown.
    let partial: Metrics =
        serde_json::from_str(r#"{"engine":{"model":"Qwen4-35B"},"live":{}}"#).unwrap();
    assert!(
        state
            .next(
                &snapshot(Some(health.clone()), Some(partial)),
                &preview,
                None,
                true,
                None
            )
            .is_none()
    );
    // Unauthorized metrics do not become idle or an auth error.
    let mut unauthorized = snapshot(Some(health.clone()), None);
    unauthorized.unauthorized = true;
    assert!(
        state
            .next(&unauthorized, &preview, None, true, None)
            .is_none()
    );

    let sleeping: Metrics =
        serde_json::from_str(r#"{"engine":{"model":"Qwen4-35B"},"live":{"state":"asleep"}}"#)
            .unwrap();
    let report = state
        .next(
            &snapshot(Some(health.clone()), Some(sleeping)),
            &preview,
            None,
            true,
            None,
        )
        .unwrap();
    assert_eq!(report.message(), "Model sleeping");
    assert_eq!(report.state(), ReportStatus::Idle);

    let unloaded = Health {
        loaded: false,
        model: Some("Qwen4-35B".to_owned()),
        ..Default::default()
    };
    let unloaded_metrics: Metrics =
        serde_json::from_str(r#"{"engine":{"model":"Qwen4-35B"},"live":{"state":"unloaded"}}"#)
            .unwrap();
    let report = state
        .next(
            &snapshot(Some(unloaded), Some(unloaded_metrics)),
            &preview,
            None,
            true,
            None,
        )
        .unwrap();
    assert_eq!(report.message(), "Waiting for requests");
    assert_eq!(report.title(), "basalt · Waiting");

    // Recovery after telemetry loss emits the fresh state.
    let idle: Metrics =
        serde_json::from_str(r#"{"engine":{"model":"Qwen4-35B"},"live":{"state":"idle"}}"#)
            .unwrap();
    let report = state
        .next(
            &snapshot(Some(health), Some(idle)),
            &preview,
            None,
            true,
            None,
        )
        .unwrap();
    assert_eq!(report.message(), "Qwen4-35B ready");
}

#[test]
fn speed_changes_are_rate_limited_and_final_reports_lock() {
    let mut reporter = TerminalReporter::new(TerminalMode::Auto, env(Some("rex")));
    let t0 = Instant::now();
    let mut out = Vec::new();
    reporter.begin_session();
    let report = |speed| TerminalReport::Generating {
        model: Some("Qwen4-35B".to_owned()),
        speed: Some(speed),
    };
    reporter.write_session_report(&mut out, &report(100), t0);
    let first = out.len();
    assert!(first > 0);
    reporter.write_session_report(&mut out, &report(120), t0 + Duration::from_millis(500));
    assert_eq!(
        out.len(),
        first,
        "speed-only change within one second is held"
    );
    reporter.write_session_report(&mut out, &report(120), t0 + Duration::from_secs(1));
    assert!(out.len() > first);
    let second = out.len();
    // Phase change is immediate, even inside the speed window.
    reporter.write_session_report(
        &mut out,
        &TerminalReport::Prefill {
            model: Some("Qwen4-35B".to_owned()),
        },
        t0 + Duration::from_millis(1100),
    );
    assert!(out.len() > second);

    let before_final = out.len();
    reporter.write_final_report(
        &mut out,
        &TerminalReport::exit(0),
        t0 + Duration::from_millis(1200),
    );
    assert!(out.len() > before_final);
    let final_len = out.len();
    // Late samples after the final outcome are ignored.
    reporter.write_session_report(
        &mut out,
        &TerminalReport::Loading {
            model: Some("Qwen4-35B".to_owned()),
            percent: Some(42),
            queued: None,
        },
        t0 + Duration::from_millis(1300),
    );
    reporter.write_final_report(
        &mut out,
        &TerminalReport::exit(1),
        t0 + Duration::from_millis(1400),
    );
    assert_eq!(out.len(), final_len);
    // A picker report unlocks and replaces the final result.
    reporter.write_picker_report(
        &mut out,
        &TerminalReport::PickerIdle,
        t0 + Duration::from_millis(1500),
    );
    assert!(out.len() > final_len);
}

#[test]
fn exit_maps_codes_and_start_failure_has_no_raw_error() {
    for (code, state, msg) in [
        (0, ReportStatus::Done, "The server stopped"),
        (130, ReportStatus::Idle, "Stopped (Ctrl+C)"),
        (143, ReportStatus::Idle, "Stopped (SIGTERM)"),
        (7, ReportStatus::Error, "Server exited with code 7"),
    ] {
        let report = TerminalReport::exit(code);
        assert_eq!(report.state(), state);
        assert_eq!(report.message(), msg);
    }
    let failure = TerminalReport::start_failure();
    assert_eq!(failure.state(), ReportStatus::Error);
    assert_eq!(failure.message(), "Failed to start server");
    assert!(!failure.title().contains("boom"));
}

#[test]
fn serving_message_formats_hosts() {
    assert_eq!(
        serving_message(None, 8080),
        "serving on http://localhost:8080"
    );
    assert_eq!(
        serving_message(Some("0.0.0.0"), 9000),
        "serving on http://localhost:9000"
    );
    assert_eq!(
        serving_message(Some("10.0.0.5"), 8080),
        "serving on http://10.0.0.5:8080"
    );
    assert_eq!(
        serving_message(Some("::1"), 8080),
        "serving on http://[::1]:8080"
    );
    assert_eq!(
        serving_message(Some("[::1]"), 8080),
        "serving on http://[::1]:8080"
    );
}

#[test]
fn control_only_model_is_omitted() {
    let model = Some("\x1b\x07\u{009b}".to_owned());
    let ready = TerminalReport::Idle {
        model: model.clone(),
        kind: IdleKind::Ready,
    };
    assert_eq!(ready.title(), "basalt · Ready");
    assert_eq!(ready.message(), "Waiting for requests");
    let load = TerminalReport::Loading {
        model,
        percent: Some(42),
        queued: None,
    };
    assert_eq!(load.message(), "Loading · 42%");
}

#[test]
fn ready_without_metrics_does_not_identify_the_busy_model() {
    let mut state = SessionReportState::new(start_serving_report(None, 8080));
    let p = preview();
    state.next(&Snapshot::default(), &p, None, false, None);
    let mut sample = snapshot(
        Some(Health {
            loaded: true,
            model: Some("A".into()),
            ..Default::default()
        }),
        None,
    );
    sample.models = Some(serde_json::from_str(r#"[{"id":"B","running":1}]"#).unwrap());
    for _ in 0..2 {
        assert_eq!(
            state.next(&sample, &p, None, true, None).unwrap().title(),
            "basalt · B · Working"
        );
    }
}

#[test]
fn model_operations_override_stale_failure() {
    let mut state = SessionReportState::new(start_serving_report(None, 8080));
    let mut sample = snapshot(
        Some(Health {
            model: Some("A".into()),
            ..Default::default()
        }),
        None,
    );
    sample.models =
        Some(serde_json::from_str(r#"[{"id":"A","status":{"value":"failed"}}]"#).unwrap());
    let pending = PendingCommand {
        request_id: 1,
        model_id: "B".into(),
        action: Action::Unload,
    };
    let p = preview();
    assert_eq!(
        state.next(&sample, &p, None, true, Some(&pending)),
        Some(TerminalReport::Unloading {
            model: Some("B".into())
        })
    );
    let health = sample.health.as_mut().unwrap();
    health.loading = true;
    health.percent = Some(42.5);
    assert_eq!(
        state.next(&sample, &p, None, true, None),
        Some(TerminalReport::Loading {
            model: Some("A".into()),
            percent: Some(42),
            queued: None,
        })
    );
    sample.unauthorized = true;
    assert!(state.next(&sample, &p, None, true, None).is_none());
}

#[test]
fn failed_model_does_not_mask_another_models_activity() {
    let mut sample = snapshot(
        Some(Health {
            model: Some("A".into()),
            ..Default::default()
        }),
        None,
    );
    sample.models = Some(
        serde_json::from_str(r#"[{"id":"A","status":{"value":"failed"}},{"id":"B","running":1}]"#)
            .unwrap(),
    );
    let mut state = SessionReportState::new(start_serving_report(None, 8080));
    let report = state.next(&sample, &preview(), None, true, None).unwrap();
    assert_eq!(report.state(), ReportStatus::Working);
    assert_eq!(report.title(), "basalt · B · Working");

    sample.models.as_mut().unwrap()[1].running = Some(0);
    let report = state.next(&sample, &preview(), None, true, None).unwrap();
    assert_eq!(report.state(), ReportStatus::Error);
}

pub(super) fn models_from(json: &str) -> Vec<crate::models::Model> {
    serde_json::from_str(json).unwrap()
}

pub(super) fn metrics_from(json: &str) -> Metrics {
    serde_json::from_str(json).unwrap()
}

pub(super) fn snapshot_full(
    health: Option<Health>,
    metrics: Option<Metrics>,
    models: Option<Vec<crate::models::Model>>,
) -> Snapshot {
    Snapshot {
        health,
        metrics,
        models,
        unauthorized: false,
    }
}

#[test]
fn fase2a_example_table_on_rex_and_orca() {
    type Case = (
        &'static str,
        Snapshot,
        &'static str,
        ReportStatus,
        &'static str,
        Option<u8>,
    );
    let cases: Vec<Case> = vec![
        (
            "A generating + B loading 42%",
            snapshot_full(
                Some(Health {
                    loaded: false,
                    loading: true,
                    model: Some("B".into()),
                    percent: Some(42.9),
                    ..Default::default()
                }),
                Some(metrics_from(
                    r#"{"engine":{"model":"B"},"live":{"state":"loading","models":[{"model":"A","state":"generating","tok_s":90},{"model":"B","state":"loading"}]}}"#,
                )),
                Some(models_from(
                    r#"[{"id":"A","status":{"value":"loaded"},"running":1},{"id":"B","status":{"value":"loading"}}]"#,
                )),
            ),
            "basalt · Generating + Loading",
            ReportStatus::Working,
            "Generating · Loading B 42%",
            Some(42),
        ),
        (
            "A prefill + B loading without percent",
            snapshot_full(
                Some(Health {
                    loading: true,
                    model: Some("B".into()),
                    ..Default::default()
                }),
                Some(metrics_from(
                    r#"{"engine":{"model":"B"},"live":{"state":"loading","models":[{"model":"A","state":"reading"},{"model":"B","state":"loading"}]}}"#,
                )),
                Some(models_from(
                    r#"[{"id":"A","status":{"value":"loaded"},"running":1},{"id":"B","status":{"value":"loading"}}]"#,
                )),
            ),
            "basalt · Prefill + Loading",
            ReportStatus::Working,
            "Processing prompt · Loading B",
            None,
        ),
        (
            "A and B generating",
            snapshot_full(
                Some(Health {
                    loaded: true,
                    model: Some("A".into()),
                    ..Default::default()
                }),
                Some(metrics_from(
                    r#"{"engine":{"model":"A"},"live":{"state":"generating","tok_s":200,"models":[{"model":"A","state":"generating","tok_s":100},{"model":"B","state":"generating","tok_s":100}]}}"#,
                )),
                Some(models_from(
                    r#"[{"id":"A","status":{"value":"loaded"},"running":1},{"id":"B","status":{"value":"loaded"},"running":1}]"#,
                )),
            ),
            "basalt · 2 models active",
            ReportStatus::Working,
            "2 models active",
            None,
        ),
        (
            "A reading and B generating",
            snapshot_full(
                Some(Health {
                    loaded: true,
                    model: Some("A".into()),
                    ..Default::default()
                }),
                Some(metrics_from(
                    r#"{"engine":{"model":"A"},"live":{"state":"generating","models":[{"model":"A","state":"reading"},{"model":"B","state":"generating","tok_s":80}]}}"#,
                )),
                Some(models_from(
                    r#"[{"id":"A","status":{"value":"loaded"},"running":1},{"id":"B","status":{"value":"loaded"},"running":1}]"#,
                )),
            ),
            "basalt · 2 models active",
            ReportStatus::Working,
            "2 models active",
            None,
        ),
        (
            "A and B loading together",
            snapshot_full(
                Some(Health {
                    loading: true,
                    model: Some("A".into()),
                    percent: Some(50.0),
                    ..Default::default()
                }),
                None,
                Some(models_from(
                    r#"[{"id":"A","status":{"value":"loading"}},{"id":"B","status":{"value":"loading"}}]"#,
                )),
            ),
            "basalt · 2 models loading",
            ReportStatus::Working,
            "2 models loading",
            None,
        ),
        (
            "only B generating with attributable speed while A ready",
            snapshot_full(
                Some(Health {
                    loaded: true,
                    model: Some("A".into()),
                    ..Default::default()
                }),
                Some(metrics_from(
                    r#"{"engine":{"model":"A"},"live":{"state":"generating","tok_s":125,"models":[{"model":"A","state":"idle"},{"model":"B","state":"generating","tok_s":125}]}}"#,
                )),
                Some(models_from(
                    r#"[{"id":"A","status":{"value":"loaded"},"running":0},{"id":"B","status":{"value":"loaded"},"running":1}]"#,
                )),
            ),
            "basalt · B · 125 tok/s",
            ReportStatus::Working,
            "Generating · 125 tok/s",
            None,
        ),
        (
            "only B generating without attributable speed",
            snapshot_full(
                Some(Health {
                    loaded: true,
                    model: Some("A".into()),
                    ..Default::default()
                }),
                Some(metrics_from(
                    r#"{"engine":{"model":"A"},"live":{"state":"generating","tok_s":125,"models":[{"model":"A","state":"idle"},{"model":"B","state":"generating"}]}}"#,
                )),
                Some(models_from(
                    r#"[{"id":"A","status":{"value":"loaded"},"running":0},{"id":"B","status":{"value":"loaded"},"running":1}]"#,
                )),
            ),
            "basalt · B · Generating",
            ReportStatus::Working,
            "Generating",
            None,
        ),
        (
            "two active requests on A, one queued",
            snapshot_full(
                Some(Health {
                    loaded: true,
                    model: Some("A".into()),
                    ..Default::default()
                }),
                Some(metrics_from(
                    r#"{"engine":{"model":"A"},"live":{"state":"generating","tok_s":90,"slots":{"active":2},"queued":1}}"#,
                )),
                Some(models_from(
                    r#"[{"id":"A","status":{"value":"loaded"},"running":2,"queued":1}]"#,
                )),
            ),
            "basalt · A · 2 active · 1 queued",
            ReportStatus::Working,
            "2 active · 1 queued",
            None,
        ),
        (
            "three bases ready and idle",
            snapshot_full(
                Some(Health {
                    loaded: true,
                    model: Some("A".into()),
                    ..Default::default()
                }),
                Some(metrics_from(
                    r#"{"engine":{"model":"A"},"live":{"state":"idle"}}"#,
                )),
                Some(models_from(
                    r#"[{"id":"A","status":{"value":"loaded"},"running":0},{"id":"B","status":{"value":"loaded"},"running":0},{"id":"C","status":{"value":"loaded"},"running":0}]"#,
                )),
            ),
            "basalt · 3 models · Ready",
            ReportStatus::Idle,
            "3 models ready",
            None,
        ),
        (
            "one base ready with two adapters",
            snapshot_full(
                Some(Health {
                    loaded: true,
                    model: Some("A".into()),
                    ..Default::default()
                }),
                Some(metrics_from(
                    r#"{"engine":{"model":"A"},"live":{"state":"idle"}}"#,
                )),
                Some(models_from(
                    r#"[{"id":"A","status":{"value":"loaded"},"running":0},{"id":"A-pi","parent":"A","status":{"value":"loaded"},"running":0},{"id":"A-en","parent":"A","status":{"value":"loaded"},"running":0}]"#,
                )),
            ),
            "basalt · A · Ready",
            ReportStatus::Idle,
            "A ready",
            None,
        ),
        (
            "no base loaded even when health keeps last ID",
            snapshot_full(
                Some(Health {
                    loaded: false,
                    model: Some("A".into()),
                    ..Default::default()
                }),
                Some(metrics_from(
                    r#"{"engine":{"model":"A"},"live":{"state":"unloaded"}}"#,
                )),
                Some(models_from(r#"[{"id":"A","status":{"value":"unloaded"}}]"#)),
            ),
            "basalt · Waiting",
            ReportStatus::Idle,
            "Waiting for requests",
            None,
        ),
    ];

    for host in ["rex", "Orca"] {
        for (label, sample, exp_title, exp_state, exp_msg, exp_progress) in &cases {
            let mut state = SessionReportState::new(start_serving_report(None, 8080));
            let report = state
                .next(sample, &preview(), None, true, None)
                .unwrap_or_else(|| panic!("{host} / {label}: expected report"));
            assert_eq!(report.title(), *exp_title, "{host} / {label}");
            assert_eq!(report.state(), *exp_state, "{host} / {label}");
            assert_eq!(report.message(), *exp_msg, "{host} / {label}");
            assert_eq!(report.progress(), *exp_progress, "{host} / {label}");

            let mut reporter = TerminalReporter::new(TerminalMode::Auto, env(Some(host)));
            let mut out = Vec::new();
            reporter.begin_session();
            reporter.write_session_report(&mut out, &report, Instant::now());
            let text = String::from_utf8(out).unwrap();
            assert!(
                text.contains(&format_title(exp_title)),
                "{host} / {label}: {text}"
            );
            let decoded = decode_and_assert_reports(text.as_bytes());
            assert_eq!(
                decoded,
                vec![(*exp_state, *exp_progress, (*exp_msg).to_owned())],
                "{host} / {label}"
            );
        }
    }
}

#[test]
fn fase2a_lifecycle_sequence_clears_stale_fields() {
    let p = preview();
    let mut state = SessionReportState::new(start_serving_report(None, 8080));
    let steps = vec![
        (
            snapshot_full(
                Some(Health {
                    loaded: false,
                    model: Some("A".into()),
                    ..Default::default()
                }),
                Some(metrics_from(
                    r#"{"engine":{"model":"A"},"live":{"state":"unloaded"}}"#,
                )),
                Some(models_from(r#"[{"id":"A","status":{"value":"unloaded"}}]"#)),
            ),
            "basalt · Waiting",
            "Waiting for requests",
            None,
        ),
        (
            snapshot_full(
                Some(Health {
                    loaded: true,
                    model: Some("A".into()),
                    ..Default::default()
                }),
                Some(metrics_from(
                    r#"{"engine":{"model":"A"},"live":{"state":"idle"}}"#,
                )),
                Some(models_from(
                    r#"[{"id":"A","status":{"value":"loaded"},"running":0}]"#,
                )),
            ),
            "basalt · A · Ready",
            "A ready",
            None,
        ),
        (
            snapshot_full(
                Some(Health {
                    loaded: true,
                    model: Some("A".into()),
                    ..Default::default()
                }),
                Some(metrics_from(
                    r#"{"engine":{"model":"A"},"live":{"state":"idle"},"models":[{"model":"A","state":"idle"},{"model":"B","state":"idle"}]}"#,
                )),
                Some(models_from(
                    r#"[{"id":"A","status":{"value":"loaded"},"running":0},{"id":"B","status":{"value":"loaded"},"running":0}]"#,
                )),
            ),
            "basalt · 2 models · Ready",
            "2 models ready",
            None,
        ),
        (
            snapshot_full(
                Some(Health {
                    loaded: true,
                    model: Some("A".into()),
                    ..Default::default()
                }),
                Some(metrics_from(
                    r#"{"engine":{"model":"A"},"live":{"state":"generating","tok_s":111,"models":[{"model":"A","state":"idle"},{"model":"B","state":"generating","tok_s":111}]}}"#,
                )),
                Some(models_from(
                    r#"[{"id":"A","status":{"value":"loaded"},"running":0},{"id":"B","status":{"value":"loaded"},"running":1}]"#,
                )),
            ),
            "basalt · B · 111 tok/s",
            "Generating · 111 tok/s",
            None,
        ),
        (
            snapshot_full(
                Some(Health {
                    loaded: true,
                    model: Some("A".into()),
                    ..Default::default()
                }),
                Some(metrics_from(
                    r#"{"engine":{"model":"A"},"live":{"state":"generating","tok_s":220,"models":[{"model":"A","state":"generating","tok_s":110},{"model":"B","state":"generating","tok_s":110}]}}"#,
                )),
                Some(models_from(
                    r#"[{"id":"A","status":{"value":"loaded"},"running":1},{"id":"B","status":{"value":"loaded"},"running":1}]"#,
                )),
            ),
            "basalt · 2 models active",
            "2 models active",
            None,
        ),
        (
            snapshot_full(
                Some(Health {
                    loaded: false,
                    loading: true,
                    model: Some("A".into()),
                    percent: Some(67.8),
                    ..Default::default()
                }),
                Some(metrics_from(
                    r#"{"engine":{"model":"A"},"live":{"state":"loading","models":[{"model":"A","state":"loading"},{"model":"B","state":"generating","tok_s":95}]}}"#,
                )),
                Some(models_from(
                    r#"[{"id":"A","status":{"value":"loading"}},{"id":"B","status":{"value":"loaded"},"running":1}]"#,
                )),
            ),
            "basalt · Generating + Loading",
            "Generating · Loading A 67%",
            Some(67),
        ),
        (
            snapshot_full(
                Some(Health {
                    loaded: true,
                    model: Some("B".into()),
                    ..Default::default()
                }),
                Some(metrics_from(
                    r#"{"engine":{"model":"B"},"live":{"state":"idle"}}"#,
                )),
                Some(models_from(
                    r#"[{"id":"A","status":{"value":"unloaded"}},{"id":"B","status":{"value":"loaded"},"running":0}]"#,
                )),
            ),
            "basalt · B · Ready",
            "B ready",
            None,
        ),
        (
            snapshot_full(
                Some(Health {
                    loaded: false,
                    model: Some("B".into()),
                    ..Default::default()
                }),
                Some(metrics_from(
                    r#"{"engine":{"model":"B"},"live":{"state":"unloaded"}}"#,
                )),
                Some(models_from(
                    r#"[{"id":"A","status":{"value":"unloaded"}},{"id":"B","status":{"value":"unloaded"}}]"#,
                )),
            ),
            "basalt · Waiting",
            "Waiting for requests",
            None,
        ),
    ];

    for (sample, exp_title, exp_msg, exp_progress) in steps {
        let report = state.next(&sample, &p, None, true, None).unwrap();
        assert_eq!(report.title(), exp_title);
        assert_eq!(report.message(), exp_msg);
        assert_eq!(report.progress(), exp_progress);
    }
}

#[test]
fn fase2a_order_independence_deduplication_and_mixed_precedence() {
    let p = preview();
    // Reversed order produces the exact same report.
    let forward = snapshot_full(
        Some(Health {
            loaded: true,
            model: Some("A".into()),
            ..Default::default()
        }),
        Some(metrics_from(
            r#"{"engine":{"model":"A"},"live":{"state":"generating","models":[{"model":"A","state":"generating","tok_s":60},{"model":"B","state":"reading"}]}}"#,
        )),
        Some(models_from(
            r#"[{"id":"A","status":{"value":"loaded"},"running":1},{"id":"B","status":{"value":"loaded"},"running":1}]"#,
        )),
    );
    let reversed = snapshot_full(
        Some(Health {
            loaded: true,
            model: Some("A".into()),
            ..Default::default()
        }),
        Some(metrics_from(
            r#"{"engine":{"model":"A"},"live":{"state":"generating","models":[{"model":"B","state":"reading"},{"model":"A","state":"generating","tok_s":60}]}}"#,
        )),
        Some(models_from(
            r#"[{"id":"B","status":{"value":"loaded"},"running":1},{"id":"A","status":{"value":"loaded"},"running":1}]"#,
        )),
    );
    let mut s1 = SessionReportState::new(start_serving_report(None, 8080));
    let mut s2 = SessionReportState::new(start_serving_report(None, 8080));
    assert_eq!(
        s1.next(&forward, &p, None, true, None),
        s2.next(&reversed, &p, None, true, None)
    );

    // Base + adapter both reporting running=1 count as one active base.
    let adapter_sample = snapshot_full(
        Some(Health {
            loaded: true,
            model: Some("A".into()),
            ..Default::default()
        }),
        Some(metrics_from(
            r#"{"engine":{"model":"A"},"live":{"state":"generating","tok_s":88}}"#,
        )),
        Some(models_from(
            r#"[{"id":"A","status":{"value":"loaded"},"running":1},{"id":"A-lora","parent":"A","status":{"value":"loaded"},"running":1}]"#,
        )),
    );
    let report = s1.next(&adapter_sample, &p, None, true, None).unwrap();
    assert_eq!(report.title(), "basalt · A · 88 tok/s");
    assert_eq!(report.message(), "Generating · 88 tok/s");

    // Queued-only + loading keeps loading title and reports queue in msg.
    let queued_loading = snapshot_full(
        Some(Health {
            loading: true,
            model: Some("B".into()),
            percent: Some(25.0),
            ..Default::default()
        }),
        Some(metrics_from(
            r#"{"engine":{"model":"B"},"live":{"state":"loading","queued":2}}"#,
        )),
        Some(models_from(
            r#"[{"id":"A","status":{"value":"loaded"},"running":0,"queued":2},{"id":"B","status":{"value":"loading"}}]"#,
        )),
    );
    let report = s1.next(&queued_loading, &p, None, true, None).unwrap();
    assert_eq!(report.title(), "basalt · B · Loading 25%");
    assert_eq!(report.message(), "Loading B · 25% · 2 queued");
    assert_eq!(report.progress(), Some(25));

    // Active + pending unload shows Generating + Unloading.
    let active_unload = snapshot_full(
        Some(Health {
            loaded: true,
            model: Some("A".into()),
            ..Default::default()
        }),
        Some(metrics_from(
            r#"{"engine":{"model":"A"},"live":{"state":"generating","models":[{"model":"A","state":"generating","tok_s":70},{"model":"B","state":"idle"}]}}"#,
        )),
        Some(models_from(
            r#"[{"id":"A","status":{"value":"loaded"},"running":1},{"id":"B","status":{"value":"loaded"},"running":0}]"#,
        )),
    );
    let pending_unload = PendingCommand {
        request_id: 7,
        model_id: "B".into(),
        action: Action::Unload,
    };
    let report = s1
        .next(&active_unload, &p, None, true, Some(&pending_unload))
        .unwrap();
    assert_eq!(report.title(), "basalt · Generating + Unloading");
    assert_eq!(report.message(), "Generating · Unloading B");
    assert_eq!(report.progress(), None);

    // Same ID with conflicting loading + generating signals MUST NOT report mixed.
    let same_id_conflict = snapshot_full(
        Some(Health {
            loading: true,
            model: Some("A".into()),
            percent: Some(50.0),
            ..Default::default()
        }),
        Some(metrics_from(
            r#"{"engine":{"model":"A"},"live":{"state":"generating","models":[{"model":"A","state":"generating","tok_s":70}]}}"#,
        )),
        Some(models_from(r#"[{"id":"A","status":{"value":"loading"}}]"#)),
    );
    let report = s1.next(&same_id_conflict, &p, None, true, None).unwrap();
    assert_eq!(report.title(), "basalt · A · Loading 50%");
    assert_eq!(report.progress(), Some(50));

    // Ready base + failed base shows the ready base.
    let ready_and_failed = snapshot_full(
        Some(Health {
            loaded: true,
            model: Some("A".into()),
            ..Default::default()
        }),
        Some(metrics_from(
            r#"{"engine":{"model":"A"},"live":{"state":"idle"}}"#,
        )),
        Some(models_from(
            r#"[{"id":"A","status":{"value":"loaded"},"running":0},{"id":"B","status":{"value":"failed"}}]"#,
        )),
    );
    let report = s1.next(&ready_and_failed, &p, None, true, None).unwrap();
    assert_eq!(report.title(), "basalt · A · Ready");
    assert_eq!(report.state(), ReportStatus::Idle);

    // Parked-in-RAM model is excluded from ready count.
    let parked_and_ready = snapshot_full(
        Some(Health {
            loaded: true,
            model: Some("A".into()),
            ..Default::default()
        }),
        Some(metrics_from(
            r#"{"engine":{"model":"A"},"live":{"state":"idle"}}"#,
        )),
        Some(models_from(
            r#"[{"id":"A","status":{"value":"loaded"},"running":0},{"id":"B","status":{"value":"loaded"},"asleep":true,"parked_mib":2048}]"#,
        )),
    );
    let report = s1.next(&parked_and_ready, &p, None, true, None).unwrap();
    assert_eq!(report.title(), "basalt · A · Ready");
}

#[test]
fn fase2a_edge_cases_ambiguity_and_unauthorized() {
    let p = preview();
    let mut state = SessionReportState::new(start_serving_report(None, 8080));

    // Aggregate live.state without live.models when 2 bases are loaded omits name and speed.
    let agg_no_runs = snapshot_full(
        Some(Health {
            loaded: true,
            model: Some("A".into()),
            ..Default::default()
        }),
        Some(metrics_from(
            r#"{"engine":{"model":"A"},"live":{"state":"generating","tok_s":300}}"#,
        )),
        Some(models_from(
            r#"[{"id":"A","status":{"value":"loaded"},"running":0},{"id":"B","status":{"value":"loaded"},"running":0}]"#,
        )),
    );
    let report = state.next(&agg_no_runs, &p, None, true, None).unwrap();
    assert_eq!(report.title(), "basalt · Generating");
    assert_eq!(report.message(), "Generating");
    assert_eq!(report.speed(), None);

    // Loading percent without ID when multiple bases exist is omitted.
    let pct_no_id = snapshot_full(
        Some(Health {
            loading: true,
            model: None,
            percent: Some(42.0),
            ..Default::default()
        }),
        None,
        Some(models_from(
            r#"[{"id":"A","status":{"value":"loaded"}},{"id":"B","status":{"value":"loaded"}}]"#,
        )),
    );
    let report = state.next(&pct_no_id, &p, None, true, None).unwrap();
    assert_eq!(report.title(), "basalt · Loading");
    assert_eq!(report.progress(), None);

    // Missing adapter parent marks identity uncertain and suppresses counts/names.
    let orphan_adapter = snapshot_full(
        Some(Health {
            loaded: true,
            model: Some("A".into()),
            ..Default::default()
        }),
        Some(metrics_from(
            r#"{"engine":{"model":"A"},"live":{"state":"idle"}}"#,
        )),
        Some(models_from(
            r#"[{"id":"A","status":{"value":"loaded"}},{"id":"Orphan","parent":"Missing","status":{"value":"loaded"}}]"#,
        )),
    );
    let report = state.next(&orphan_adapter, &p, None, true, None).unwrap();
    assert_eq!(report.title(), "basalt · Ready");
    assert_eq!(report.state(), ReportStatus::Idle);

    // Unauthorized preserves previous status until recovery.
    let mut unauth = orphan_adapter;
    unauth.unauthorized = true;
    assert!(state.next(&unauth, &p, None, true, None).is_none());

    // Recovery works immediately.
    let recovered = snapshot_full(
        Some(Health {
            loaded: true,
            model: Some("A".into()),
            ..Default::default()
        }),
        Some(metrics_from(
            r#"{"engine":{"model":"A"},"live":{"state":"idle"}}"#,
        )),
        Some(models_from(r#"[{"id":"A","status":{"value":"loaded"}}]"#)),
    );
    let report = state.next(&recovered, &p, None, true, None).unwrap();
    assert_eq!(report.title(), "basalt · A · Ready");
}
