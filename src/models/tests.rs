use super::*;
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::mpsc::Receiver,
    time::Instant,
};

fn model(id: &str, status: &str) -> Model {
    Model {
        id: id.into(),
        status: ModelStatus {
            value: status.into(),
            error: None,
        },
        ..Default::default()
    }
}

fn response(status: u16, body: &str) -> String {
    let reason = match status {
        200 => "OK",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        501 => "Not Implemented",
        503 => "Service Unavailable",
        _ => "Response",
    };
    format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn find_header_end(bytes: &[u8]) -> Option<usize> {
    bytes
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|position| position + 4)
}

fn read_request(stream: &mut TcpStream) -> String {
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut bytes = Vec::new();
    let mut buffer = [0; 2048];
    loop {
        let read = stream.read(&mut buffer).unwrap();
        if read == 0 {
            break;
        }
        bytes.extend_from_slice(&buffer[..read]);
        if let Some(end) = find_header_end(&bytes) {
            let headers = String::from_utf8_lossy(&bytes[..end]);
            let length = headers
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())?
                })
                .unwrap_or(0);
            if bytes.len() >= end + length {
                break;
            }
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn server(reply: String, delay: Duration) -> (u16, Receiver<String>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (send, receive) = mpsc::channel();
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let request = read_request(&mut stream);
        let _ = send.send(request);
        thread::sleep(delay);
        if !reply.is_empty() {
            let _ = stream.write_all(reply.as_bytes());
        }
    });
    (port, receive, handle)
}

fn client() -> Client {
    Client::builder().no_proxy().build().unwrap()
}

fn command(action: Action) -> Command {
    Command {
        request_id: 1,
        model_id: "Qwen 3.8 FN".into(),
        action,
    }
}

fn assert_command_request(request: &str, path: &str) {
    let (headers, body) = request.split_once("\r\n\r\n").unwrap();
    assert!(headers.starts_with(&format!("POST {path} ")), "{request}");
    assert!(
        headers
            .lines()
            .any(|line| line.eq_ignore_ascii_case("authorization: Bearer secret")),
        "{request}"
    );
    let body: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(body, serde_json::json!({ "model": "Qwen 3.8 FN" }));
}

#[test]
fn deserializes_model_fields_and_context_fallback() {
    let model: Model = serde_json::from_str(
        r#"{
            "id":"Qwen 3.8 FN","status":{"value":"loaded"},"asleep":false,
            "parked_mib":3000,"running":1,"queued":2,"meta":{"n_ctx":131072}
        }"#,
    )
    .unwrap();
    assert_eq!(model.id, "Qwen 3.8 FN");
    assert_eq!(model.parked_mib, Some(3000));
    assert_eq!(model.running, Some(1));
    assert_eq!(model.queued, Some(2));
    assert_eq!(model.context(), Some(131072));
    assert_eq!(model.state(None), ModelState::ParkedInRam);
}

#[test]
fn actions_follow_state_and_block_busy_or_loading_models() {
    let loaded = model("loaded", "loaded");
    assert_eq!(loaded.actions(None, false), [Action::Unload, Action::Sleep]);
    assert_eq!(loaded.primary_action(None, false), None);

    let mut asleep = model("asleep", "loaded");
    asleep.asleep = true;
    assert_eq!(asleep.actions(None, false), [Action::Wake, Action::Unload]);
    assert_eq!(asleep.primary_action(None, false), Some(Action::Wake));

    let mut parked = model("parked", "loaded");
    parked.parked_mib = Some(1024);
    assert_eq!(parked.actions(None, false), [Action::Load, Action::Unload]);
    assert_eq!(parked.primary_action(None, false), Some(Action::Load));

    let unloaded = model("unloaded", "unloaded");
    assert_eq!(unloaded.actions(None, false), [Action::Load]);
    assert_eq!(unloaded.primary_action(None, false), Some(Action::Load));

    let mut failed = model("failed", "failed");
    failed.status.error = Some("weights missing".into());
    assert!(failed.actions(None, false).is_empty());
    failed.status.error = None;
    assert_eq!(failed.actions(None, false), [Action::Load]);
    failed.status.error = Some("weights missing".into());
    failed.parked_mib = Some(1024);
    assert_eq!(failed.state(None), ModelState::Failed);
    assert!(failed.actions(None, false).is_empty());

    for status in ["starting", "loading", "unavailable"] {
        assert!(model(status, status).actions(None, false).is_empty());
    }

    let generating = model("generating", "loaded");
    let activity = ModelActivity {
        engine_model: Some("generating".into()),
        state: Some("generating".into()),
        ..Default::default()
    };
    assert_eq!(generating.state(Some(&activity)), ModelState::Generating);
    assert!(generating.busy(Some(&activity)));
    assert!(generating.actions(Some(&activity), false).is_empty());

    let loading = model("loading", "loading");
    assert!(controls_blocked(&[loading, unloaded.clone()], None, false));
    assert!(controls_blocked(
        std::slice::from_ref(&unloaded),
        None,
        true
    ));
    assert!(controls_blocked_with_initialization(
        std::slice::from_ref(&unloaded),
        None,
        false,
        true
    ));
}

#[test]
fn live_fallback_identifies_only_the_current_model() {
    let metrics: crate::telemetry::Metrics = serde_json::from_str(
        r#"{
            "engine":{"model":"a"},
            "live":{"state":"generating","queued":2,"slots":{"active":1}},
            "models":[{"id":"ignored"}]
        }"#,
    )
    .unwrap();
    let activity = ModelActivity::from_metrics(&metrics);
    let mut a = model("a", "loaded");
    let b = model("b", "loaded");
    assert_eq!(a.state(Some(&activity)), ModelState::Generating);
    assert!(a.busy(Some(&activity)));
    assert_eq!(a.counts(Some(&activity)), (Some(1), Some(2)));
    assert!(!b.busy(Some(&activity)));
    assert_eq!(b.counts(Some(&activity)), (None, None));

    a.running = Some(0);
    a.queued = Some(0);
    // An explicitly observed generating state is still unsafe to unload.
    assert!(a.busy(Some(&activity)));
    a.queued = None;
    let queued_only = ModelActivity {
        engine_model: Some("a".into()),
        state: Some("idle".into()),
        queued: Some(2),
        ..Default::default()
    };
    assert!(a.busy(Some(&queued_only)));
    assert_eq!(a.counts(Some(&queued_only)), (Some(0), Some(2)));

    let runs = ModelActivity {
        runs: vec![ModelRun {
            model: "b".into(),
            state: Some("reading".into()),
            tok_s: None,
        }],
        ..Default::default()
    };
    assert_eq!(b.state(Some(&runs)), ModelState::Reading);
    assert!(b.busy(Some(&runs)));
}

#[test]
fn every_control_posts_the_named_model_with_authentication() {
    for (action, path) in [
        (Action::Load, "/v1/load"),
        (Action::Unload, "/v1/unload"),
        (Action::Sleep, "/sleep"),
        (Action::Wake, "/wake"),
    ] {
        let (port, request, handle) = server(response(200, "{}"), Duration::ZERO);
        perform(
            &client(),
            &format!("http://127.0.0.1:{port}"),
            "secret",
            &command(action),
            Duration::from_secs(1),
        )
        .unwrap();
        assert_command_request(&request.recv().unwrap(), path);
        handle.join().unwrap();
    }
}

#[test]
fn http_errors_keep_status_and_server_detail() {
    for status in [401, 403, 404, 409, 501, 503] {
        let (port, request, handle) = server(
            response(status, r#"{"error":{"message":"server says no"}}"#),
            Duration::ZERO,
        );
        let error = perform(
            &client(),
            &format!("http://127.0.0.1:{port}"),
            "secret",
            &command(Action::Unload),
            Duration::from_secs(1),
        )
        .unwrap_err();
        assert!(matches!(
            error,
            ModelError::Http {
                status: actual,
                ref message,
            } if actual == status && message.contains("server says no")
        ));
        let _ = request.recv().unwrap();
        handle.join().unwrap();
    }
}

#[test]
fn logical_refusals_in_success_responses_are_not_successes() {
    for (command_status, unsupported) in [("unsupported", true), ("busy", false)] {
        let (port, request, handle) = server(
            response(200, &format!(r#"{{"status":"{command_status}"}}"#)),
            Duration::ZERO,
        );
        let error = perform(
            &client(),
            &format!("http://127.0.0.1:{port}"),
            "secret",
            &command(Action::Unload),
            Duration::from_secs(1),
        )
        .unwrap_err();
        if unsupported {
            assert!(matches!(error, ModelError::Unsupported));
        } else {
            assert!(matches!(error, ModelError::Refused(_)));
        }
        let _ = request.recv().unwrap();
        handle.join().unwrap();
    }
}

#[test]
fn timeout_and_connection_loss_are_reported_without_retry() {
    let (port, request, handle) = server(response(200, "{}"), Duration::from_millis(150));
    let error = perform(
        &client(),
        &format!("http://127.0.0.1:{port}"),
        "secret",
        &command(Action::Load),
        Duration::from_millis(20),
    )
    .unwrap_err();
    assert!(matches!(error, ModelError::Timeout));
    let _ = request.recv().unwrap();
    handle.join().unwrap();

    let (port, request, handle) = server(String::new(), Duration::ZERO);
    let error = perform(
        &client(),
        &format!("http://127.0.0.1:{port}"),
        "secret",
        &command(Action::Sleep),
        Duration::from_secs(1),
    )
    .unwrap_err();
    assert!(matches!(error, ModelError::Connection(_)));
    let _ = request.recv().unwrap();
    handle.join().unwrap();
}

#[test]
fn controller_serializes_requests_and_does_not_wait_on_drop() {
    let (port, request, handle) = server(response(200, "{}"), Duration::ZERO);
    let key = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(key.path(), "\u{feff}secret\nsecond line").unwrap();
    let mut controller = Controller::start_with_timeouts(
        Some("127.0.0.1"),
        port,
        read_api_key(key.path()),
        Duration::from_secs(1),
        Duration::from_secs(1),
    );
    let request_id = controller.request("Qwen 3.8 FN", Action::Load).unwrap();
    assert!(matches!(
        controller.request("b", Action::Unload),
        Err(ModelError::AlreadyPending)
    ));
    let deadline = Instant::now() + Duration::from_secs(2);
    let result = loop {
        if let Some(result) = controller.poll() {
            break result;
        }
        assert!(Instant::now() < deadline, "controller did not answer");
        thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(result.request_id, request_id);
    assert!(result.result.is_ok());
    assert!(controller.pending().is_none());
    assert_command_request(&request.recv().unwrap(), "/v1/load");
    handle.join().unwrap();

    let (port, request, handle) = server(response(200, "{}"), Duration::from_millis(200));
    let mut controller = Controller::start_with_timeouts(
        Some("127.0.0.1"),
        port,
        String::new(),
        Duration::from_secs(1),
        Duration::from_secs(1),
    );
    controller.request("a", Action::Load).unwrap();
    assert!(
        !request
            .recv()
            .unwrap()
            .to_ascii_lowercase()
            .contains("authorization:")
    );
    let started = Instant::now();
    drop(controller);
    assert!(started.elapsed() < Duration::from_millis(100));
    handle.join().unwrap();
}

#[test]
fn api_key_configured_distinguishes_missing_empty_and_present() {
    let temp = tempfile::tempdir().unwrap();
    assert!(!api_key_configured(&temp.path().join("missing")));

    let key = temp.path().join("key");
    std::fs::write(&key, "").unwrap();
    assert!(!api_key_configured(&key));
    std::fs::write(&key, "  \nsecond line").unwrap();
    assert!(!api_key_configured(&key));
    std::fs::write(&key, "\u{feff}  ").unwrap();
    assert!(!api_key_configured(&key));
    std::fs::write(&key, "  secret  \nignored").unwrap();
    assert!(api_key_configured(&key));
    assert_eq!(read_api_key(&key), "secret");
}

#[test]
fn api_addresses_and_key_file_are_portable() {
    assert_eq!(
        api_url(None, 8080).as_deref(),
        Some("http://127.0.0.1:8080")
    );
    assert_eq!(
        api_url(Some("::"), 9000).as_deref(),
        Some("http://[::1]:9000")
    );
    assert_eq!(api_url(Some("example.invalid"), 8080), None);
    let key = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(key.path(), "\u{feff}  secret  \nignored").unwrap();
    assert_eq!(read_api_key(key.path()), "secret");
}

#[test]
fn adapter_parent_disables_all_lifecycle_actions() {
    let parsed: Model = serde_json::from_str(
        r#"{
            "id": "Qwen4-pi",
            "parent": "Qwen4",
            "status": { "value": "loaded" }
        }"#,
    )
    .unwrap();
    assert_eq!(parsed.parent_model(), Some("Qwen4"));

    let loaded = model("Qwen4-pi", "loaded");
    let mut asleep = model("Qwen4-pi", "loaded");
    asleep.asleep = true;
    let mut parked = model("Qwen4-pi", "unloaded");
    parked.parked_mib = Some(128);
    let unloaded = model("Qwen4-pi", "unloaded");
    let failed = model("Qwen4-pi", "failed");

    for mut adapter in [loaded, asleep, parked, unloaded, failed] {
        adapter.parent = Some("Qwen4".into());
        assert!(adapter.actions(None, false).is_empty(), "{adapter:?}");
        assert_eq!(adapter.primary_action(None, false), None, "{adapter:?}");
    }
}
