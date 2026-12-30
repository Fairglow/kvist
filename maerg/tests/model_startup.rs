use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    thread,
    time::{Duration, Instant},
};

use maerg::{
    agent::{AgentExecutionRequest, execute_agent},
    config::{AgentProfile, Role, SandboxConfig, VcsSelection},
};
use serde_json::{Value, json};

fn profile(endpoint: String, context_limit: Option<usize>) -> AgentProfile {
    let mut native = sav::registry::NativeModel::new(
        sav::LocalModelProvider::LlamaServer,
        endpoint,
        "fixture".into(),
    );
    native.context_limit = context_limit;
    native.max_attempts = 1;
    AgentProfile {
        role: Role::Developer,
        profile: "fixture".into(),
        resolved_profile: Some(sav::registry::ResolvedProfile {
            name: "fixture".into(),
            profile: sav::registry::Profile::new(sav::registry::Backend::Native(native)),
            source: "providers.toml".into(),
            digest: format!("sha256:{}", "0".repeat(64)),
        }),
        command_template: String::new(),
        models: vec![],
        default_model: "fixture".into(),
        model: None,
        thinking_effort: None,
        timeout_seconds: Some(5),
        token_limit: None,
        max_output_bytes: 64 * 1024,
        redaction_values: vec![],
    }
}

fn request(listener: &TcpListener) -> (TcpStream, String, Vec<u8>) {
    listener.set_nonblocking(true).unwrap();
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        assert!(Instant::now() < deadline, "expected provider request");
        let mut stream = match listener.accept() {
            Ok((stream, _)) => stream,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(1));
                continue;
            }
            Err(error) => panic!("accept: {error}"),
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut bytes = vec![];
        let mut chunk = [0; 8192];
        loop {
            let count = stream.read(&mut chunk).unwrap();
            if count == 0 {
                break;
            }
            bytes.extend_from_slice(&chunk[..count]);
            if let Some(split) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
                let header = String::from_utf8(bytes[..split].to_vec()).unwrap();
                let length: usize = header
                    .lines()
                    .find_map(|line| {
                        line.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .map(|value| value.trim().parse().unwrap())
                    })
                    .unwrap_or(0);
                if bytes.len() >= split + 4 + length {
                    return (stream, header, bytes[split + 4..].to_vec());
                }
            }
        }
        assert!(bytes.is_empty(), "incomplete provider request");
    }
}

fn reply(stream: &mut TcpStream, status: u16, body: &str) {
    write!(
        stream,
        "HTTP/1.1 {status} Fixture\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
}

fn answer(stream: &mut TcpStream) {
    reply(
        stream,
        200,
        r#"{"model":"fixture","choices":[{"message":{"role":"assistant","content":"done"},"finish_reason":"stop"}]}"#,
    );
}

fn tool(stream: &mut TcpStream, id: &str, name: &str, args: Value) {
    reply(
        stream,
        200,
        &json!({"model":"fixture","choices":[{
            "message":{"role":"assistant","tool_calls":[{
                "id":id,"type":"function",
                "function":{"name":name,"arguments":args.to_string()}
            }]},
            "finish_reason":"tool_calls"
        }]})
        .to_string(),
    );
}

fn execute(
    directory: &Path,
    profile: &AgentProfile,
    paths: &[std::path::PathBuf],
) -> maerg::Result<maerg::agent::AgentRunResult> {
    execute_agent(
        profile,
        &SandboxConfig {
            runner: "/usr/bin/true".into(),
            backend: "/usr/bin/true".into(),
            environment_allowlist: vec![],
            max_stack_bytes: None,
            acquisition: Default::default(),
        },
        None,
        None,
        AgentExecutionRequest {
            project_root: directory,
            vcs_selection: VcsSelection::Git,
            prompt: "original task",
            context_paths: paths,
            read_only_mounts: &[],
            target_dir: directory,
            task_id: "fixture",
            stream_output: false,
            role: Role::Developer,
            policy_identity: "fixture",
        },
    )
}

fn events(directory: &Path) -> Vec<Value> {
    let path = fs::read_dir(directory.join(".kvist/runs"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.to_string_lossy().ends_with(".events.jsonl"))
        .unwrap();
    fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap()["event"].clone())
        .collect()
}

#[test]
fn missing_unsupported_or_transient_capacity_does_not_prevent_inference() {
    for (status, body, effort, expected_effort) in [
        (200, r#"{"n_ctx_train":1048576}"#, None, "xhigh"),
        (404, "{}", Some(sav::ReasoningEffort::Low), "low"),
        (405, "{}", Some(sav::ReasoningEffort::None), "none"),
        (501, "{}", None, "xhigh"),
        (503, "{}", None, "xhigh"),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut selected = profile(format!("http://{}", listener.local_addr().unwrap()), None);
        selected.thinking_effort = effort;
        let provider = thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, header, _) = request(&listener);
                assert!(header.starts_with("GET /models "));
                if status == 200 {
                    reply(
                        &mut stream,
                        200,
                        r#"{"data":[{"id":"fixture","context_length":1048576,"meta":{"n_ctx_train":1048576}}]}"#,
                    );
                } else {
                    reply(&mut stream, 404, "{}");
                }
                drop(stream);
                let (mut stream, header, _) = request(&listener);
                assert!(header.starts_with("GET /props?model=fixture "));
                reply(&mut stream, status, body);
            }
            let (mut stream, header, body) = request(&listener);
            assert!(header.starts_with("POST /v1/chat/completions "));
            let payload: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(payload["reasoning_effort"], expected_effort);
            answer(&mut stream);
        });
        let result = execute(directory.path(), &selected, &[]);
        assert!(result.unwrap().success);
        provider.join().unwrap();
        let records = events(directory.path());
        let displayed = records
            .iter()
            .find(|event| event["type"] == "model_request")
            .expect("observed model request");
        assert_eq!(displayed["data"]["reasoning_effort"], expected_effort);
        assert_eq!(
            records
                .iter()
                .filter(|event| event["type"] == "capacity_unavailable")
                .count(),
            2
        );
        let budget = records
            .iter()
            .find(|event| event["type"] == "model_budget")
            .unwrap();
        assert_eq!(budget["data"]["source"], "provisional");
        assert_eq!(budget["data"]["serving_capacity_known"], false);
        assert_eq!(budget["data"]["context_limit"], 65_536);
    }
}

#[test]
fn quiet_capacity_probe_cannot_consume_the_whole_task_budget() {
    for wall_seconds in [5, 30] {
        let directory = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut selected = profile(format!("http://{}", listener.local_addr().unwrap()), None);
        selected.timeout_seconds = Some(wall_seconds);
        let provider = thread::spawn(move || {
            let started = Instant::now();
            let mut quiet_probes = Vec::new();
            for _ in 0..2 {
                let (quiet, header, _) = request(&listener);
                assert!(header.starts_with("GET "));
                quiet_probes.push(quiet);
            }
            let (mut stream, header, _) = request(&listener);
            assert!(started.elapsed() < Duration::from_secs(3));
            assert!(header.starts_with("POST "));
            answer(&mut stream);
            drop(quiet_probes);
        });
        assert!(execute(directory.path(), &selected, &[]).unwrap().success);
        provider.join().unwrap();
        let records = events(directory.path());
        let probe = records
            .iter()
            .find(|event| event["type"] == "capacity_probe")
            .unwrap();
        let deadline = probe["data"]["deadline_ms"].as_u64().unwrap();
        assert!(deadline > 0);
        assert!(
            deadline <= 1000.min(wall_seconds * 100),
            "{deadline}ms for {wall_seconds}s task"
        );
    }
}

#[test]
fn unconfirmed_capacity_is_reprobed_once_after_inference_without_losing_history() {
    for (hint, loaded_capacity, expected_limit, _reserve, source) in [
        // The reserve is a quarter of the effective window,
        // clamped to at most 32768 (32768 when the window is
        // unknown and no hint is configured).
        (None, None, 65_536, 16_384, "provisional"),
        (None, Some(65_536), 65_536, 16_384, "provider"),
        (Some(163_840), Some(262_144), 262_144, 32_768, "provider"),
        (Some(163_840), None, 163_840, 32_768, "configuration"),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let selected = profile(format!("http://{}", listener.local_addr().unwrap()), hint);
        let provider = thread::spawn(move || {
            for _ in 0..2 {
                let (mut startup_probe, header, _) = request(&listener);
                assert!(header.starts_with("GET /models "));
                reply(&mut startup_probe, 503, "{}");
            }

            let (mut stream, header, body) = request(&listener);
            assert!(header.starts_with("POST "));
            let first: Value = serde_json::from_slice(&body).unwrap();
            // The first request uses the startup reserve, before the
            // reprobe: 32768 when no hint is configured, else a
            // quarter of the hint.
            assert_eq!(
                first["max_tokens"],
                hint.map_or(32_768, |hint| (hint / 4).clamp(1, 32_768))
            );
            tool(&mut stream, "first-list", "list_files", json!({}));

            let (mut stream, header, _) = request(&listener);
            assert!(header.starts_with("GET /models "));
            if let Some(limit) = loaded_capacity {
                reply(
                    &mut stream,
                    200,
                    &json!({"data":[{"id":"fixture","meta":{"n_ctx":limit}}]}).to_string(),
                );
            } else {
                reply(&mut stream, 503, "{}");
            }

            // The reprobe runs after the first tool call. When it
            // discovers a window the reserve becomes a quarter of
            // that window; when it discovers nothing the startup
            // reserve is kept (32768 with no hint, hint/4 with one).
            let startup_reserve = hint.map_or(32_768, |hint| (hint / 4).clamp(1, 32_768));
            let expected_reserve = loaded_capacity
                .map(|limit| (limit / 4).clamp(1, 32_768))
                .unwrap_or(startup_reserve);
            for id in ["first-list", "second-list"] {
                let (mut stream, header, body) = request(&listener);
                assert!(header.starts_with("POST "));
                let next: Value = serde_json::from_slice(&body).unwrap();
                assert_eq!(next["max_tokens"], expected_reserve);
                let messages = next["messages"].as_array().unwrap();
                assert!(
                    messages
                        .iter()
                        .any(|message| message["content"] == "original task")
                );
                assert!(messages.iter().any(|message| message["tool_call_id"] == id));
                if id == "first-list" {
                    tool(&mut stream, "second-list", "list_files", json!({}));
                } else {
                    answer(&mut stream);
                }
            }
        });
        assert!(execute(directory.path(), &selected, &[]).unwrap().success);
        provider.join().unwrap();
        let records = events(directory.path());
        let refreshes = records
            .iter()
            .filter(|event| event["type"] == "capacity_refresh")
            .collect::<Vec<_>>();
        assert_eq!(refreshes.len(), 1);
        let refreshed = &refreshes[0]["data"];
        assert_eq!(refreshed["previous_context_limit"], hint.unwrap_or(65_536));
        assert_eq!(refreshed["context_limit"], expected_limit);
        assert_eq!(refreshed["source"], source);
    }
}

#[test]
fn provider_capacity_wins_over_the_configured_hint() {
    for configured in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let selected = profile(
            format!("http://{}", listener.local_addr().unwrap()),
            configured.then_some(32768),
        );
        let provider = thread::spawn(move || {
            if configured {
                let (mut stream, header, _) = request(&listener);
                assert!(header.starts_with("GET /models "));
                reply(&mut stream, 503, "{}");
            }
            let (mut stream, header, _) = request(&listener);
            assert!(header.starts_with("GET /models "));
            reply(
                &mut stream,
                200,
                if configured {
                    r#"{"data":[{"id":"other","meta":{"n_ctx":262144}},{"id":"fixture","status":{"value":"unloaded"},"context_length":1048576,"meta":{"n_ctx":8192,"n_ctx_train":1048576}}]}"#
                } else {
                    r#"{"data":[{"id":"other","meta":{"n_ctx":262144}},{"id":"fixture","status":{"value":"loaded"},"context_length":1048576,"meta":{"n_ctx":65536,"n_ctx_train":1048576}}]}"#
                },
            );
            drop(stream);
            if configured {
                let (mut stream, header, _) = request(&listener);
                assert!(header.starts_with("GET /props?model=fixture "));
                reply(
                    &mut stream,
                    200,
                    r#"{"default_generation_settings":{"n_ctx":65536}}"#,
                );
            }
            let (mut stream, header, body) = request(&listener);
            assert!(header.starts_with("POST "));
            let body: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(body["max_tokens"], 16_384);
            answer(&mut stream);
        });
        assert!(execute(directory.path(), &selected, &[]).unwrap().success);
        provider.join().unwrap();
        let records = events(directory.path());
        let budget = records
            .iter()
            .find(|event| event["type"] == "model_budget")
            .unwrap();
        assert_eq!(budget["data"]["context_limit"], 65_536);
        assert_eq!(budget["data"]["source"], "provider");
        assert_eq!(budget["data"]["serving_capacity_known"], true);
    }
}

#[test]
fn subminimum_capacity_stops_before_authoring_dispatch() {
    for (hint, startup, after_load, source) in [
        (163_840, Some(65_535), false, "provider"),
        (65_535, None, false, "configuration"),
        (163_840, None, true, "provider"),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut selected = profile(
            format!("http://{}", listener.local_addr().unwrap()),
            Some(hint),
        );
        if after_load {
            let resolved = selected.resolved_profile.as_mut().unwrap();
            if let sav::registry::Backend::Native(native) = &mut resolved.profile.backend {
                native.response_reserve = Some(8192);
            } else {
                panic!("expected native fixture");
            }
        }
        let provider = thread::spawn(move || {
            let capacity = |limit| {
                let (mut stream, header, _) = request(&listener);
                assert!(header.starts_with("GET /models "));
                if let Some(limit) = limit {
                    reply(
                        &mut stream,
                        200,
                        &json!({"data":[{"id":"fixture","meta":{"n_ctx":limit}}]}).to_string(),
                    );
                } else {
                    reply(&mut stream, 503, "{}");
                }
            };
            capacity(startup);
            if startup.is_none() {
                capacity(None);
            }
            if after_load {
                let (mut stream, header, _) = request(&listener);
                assert!(header.starts_with("POST "));
                tool(&mut stream, "not-dispatched", "list_files", json!({}));
                capacity(Some(8192));
            }
        });
        let error = execute(directory.path(), &selected, &[]).unwrap_err();
        provider.join().unwrap();
        let limit = if after_load { 8192 } else { 65_535 };
        assert!(
            matches!(error, maerg::KvistError::AgentContextTooSmall {
            limit: actual, provenance, ..
        } if actual == limit && provenance == source),
            "{error}"
        );
        let records = events(directory.path());
        assert_eq!(
            records
                .iter()
                .filter(|e| e["type"] == "model_request")
                .count(),
            usize::from(after_load)
        );
        assert!(!records.iter().any(|e| e["type"] == "tool_dispatch"));
    }
}

#[test]
fn command_profile_queries_the_provider_model_before_using_its_hint() {
    let directory = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut selected = profile(format!("http://{}", listener.local_addr().unwrap()), None);
    selected.resolved_profile = None;
    selected.models = vec![maerg::config::Model {
        name: "fixture".into(),
        command: format!(
            "curl --json '{{\"model\":\"gateway-fixture\"}}' http://{}/v1/chat/completions",
            listener.local_addr().unwrap()
        ),
        context_window: Some(163_840),
        system_prompt: None,
    }];
    let provider = thread::spawn(move || {
        for _ in 0..2 {
            let (mut stream, header, _) = request(&listener);
            assert!(header.starts_with("GET /models "));
            reply(&mut stream, 404, "{}");
            let (mut stream, header, _) = request(&listener);
            assert!(header.starts_with("GET /props?model=gateway-fixture "));
            reply(&mut stream, 503, "{}");
        }
        let (mut stream, header, bytes) = request(&listener);
        assert!(header.starts_with("POST "));
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["model"], "gateway-fixture");
        answer(&mut stream);
    });
    assert!(execute(directory.path(), &selected, &[]).unwrap().success);
    provider.join().unwrap();
    let records = events(directory.path());
    let model_budget = records
        .iter()
        .find(|e| e["type"] == "model_budget")
        .unwrap();
    assert_eq!(model_budget["data"]["context_limit"], 163_840);
    assert_eq!(model_budget["data"]["source"], "configuration");
}

#[test]
fn protected_context_overflow_continues_within_the_same_attempt() {
    protected_context_rollover(CapacityReply::Available(131_072), 131_072);
}

#[test]
fn protected_context_rollover_retains_confirmed_capacity_when_refresh_is_unavailable() {
    protected_context_rollover(CapacityReply::Missing, 65_536);
    protected_context_rollover(CapacityReply::Transient, 65_536);
}

enum CapacityReply {
    Available(usize),
    Missing,
    Transient,
}

fn protected_context_rollover(refresh: CapacityReply, expected_limit: usize) {
    let directory = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let selected = profile(
        format!("http://{}", listener.local_addr().unwrap()),
        Some(4096),
    );
    let provider = thread::spawn(move || {
        let capacity = |capacity_reply| {
            let (mut stream, header, _) = request(&listener);
            assert!(header.starts_with("GET /models "));
            match capacity_reply {
                CapacityReply::Missing => {
                    reply(&mut stream, 200, r#"{"data":[{"id":"fixture"}]}"#);
                    drop(stream);
                    let (mut stream, header, _) = request(&listener);
                    assert!(header.starts_with("GET /props?model=fixture "));
                    reply(&mut stream, 200, "{}");
                }
                CapacityReply::Available(limit) => reply(
                    &mut stream,
                    200,
                    &json!({"data":[{"id":"fixture","meta":{"n_ctx":limit}}]}).to_string(),
                ),
                CapacityReply::Transient => reply(&mut stream, 503, "{}"),
            }
        };
        capacity(CapacityReply::Available(65_536));
        let (mut stream, header, _) = request(&listener);
        assert!(header.starts_with("POST "));
        reply(
            &mut stream,
            400,
            r#"{"error":{"code":400,"type":"exceed_context_size_error","message":"request (65537 tokens) exceeds the available context size (65536 tokens)","n_prompt_tokens":65537,"n_ctx":65536}}"#,
        );
        capacity(refresh);
        let (mut stream, header, body) = request(&listener);
        assert!(header.starts_with("POST "));
        let request: Value = serde_json::from_slice(&body).unwrap();
        // The rollover reserve is a quarter of the refreshed limit.
        assert_eq!(request["max_tokens"], (expected_limit / 4).clamp(1, 32_768));
        let messages = request["messages"].to_string();
        assert!(messages.contains("Continue the same task from a fresh context"));
        assert!(messages.contains("Original task:"));
        assert!(messages.contains("do not replay prior tool calls"));
        assert!(!messages.contains("Previous session index:"));
        answer(&mut stream);
    });
    assert!(execute(directory.path(), &selected, &[]).unwrap().success);
    provider.join().unwrap();
    let records = events(directory.path());
    let rollover = records
        .iter()
        .find(|event| event["type"] == "context_rollover")
        .unwrap();
    assert_eq!(rollover["data"]["previous_generation"], 1);
    assert_eq!(rollover["data"]["context_limit"], expected_limit);
    assert_eq!(rollover["data"]["source"], "provider");
    assert_eq!(rollover["data"]["proposals_replayed"], false);
}

#[test]
fn invalid_capacity_and_authorization_failures_do_not_become_fallbacks() {
    for standalone in [false, true] {
        for (status, body) in [
            (
                200,
                if standalone {
                    r#"{"default_generation_settings":{"n_ctx":0}}"#
                } else {
                    r#"{"data":[{"id":"fixture","meta":{"n_ctx":0},"context_length":1048576}]}"#
                },
            ),
            (200, "not JSON"),
            (401, "{}"),
            (403, "{}"),
        ] {
            let directory = tempfile::tempdir().unwrap();
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let selected = profile(format!("http://{}", listener.local_addr().unwrap()), None);
            let provider = thread::spawn(move || {
                if standalone {
                    let (mut stream, header, _) = request(&listener);
                    assert!(header.starts_with("GET /models "));
                    reply(&mut stream, 404, "{}");
                }
                let (mut stream, header, _) = request(&listener);
                assert!(header.starts_with(if standalone {
                    "GET /props?model=fixture "
                } else {
                    "GET /models "
                }));
                reply(&mut stream, status, body);
            });
            assert!(execute(directory.path(), &selected, &[]).is_err());
            provider.join().unwrap();
            assert!(
                !events(directory.path())
                    .iter()
                    .any(|event| event["type"] == "model_request")
            );
        }
    }
}

#[test]
fn provisional_budget_keeps_large_approved_artifacts_available_on_demand() {
    let directory = tempfile::tempdir().unwrap();
    let clause = "exact final clause";
    let contents = format!("{}{clause}\n", "approved intent stays exact\n".repeat(6000));
    fs::write(directory.path().join("REQUIREMENTS.md"), &contents).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let selected = profile(format!("http://{}", listener.local_addr().unwrap()), None);
    let provider = thread::spawn(move || {
        for _ in 0..2 {
            let (mut stream, header, _) = request(&listener);
            assert!(header.starts_with("GET "));
            reply(&mut stream, 503, "{}");
        }
        let (mut stream, header, bytes) = request(&listener);
        assert!(header.starts_with("POST "));
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        let system = body["messages"][0]["content"].as_str().unwrap();
        assert!(system.contains("REQUIREMENTS.md"));
        assert!(!system.contains(clause));
        tool(
            &mut stream,
            "read-clause",
            "read_file",
            json!({"path":"REQUIREMENTS.md","start_line":6001,"end_line":6001}),
        );

        let (mut stream, header, _) = request(&listener);
        assert!(header.starts_with("GET /models "));
        reply(&mut stream, 503, "{}");

        let (mut stream, header, bytes) = request(&listener);
        assert!(header.starts_with("POST "));
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert!(body["messages"].as_array().unwrap().iter().any(|message| {
            message["tool_call_id"] == "read-clause"
                && message["content"]
                    .as_str()
                    .is_some_and(|content| content.contains(clause))
        }));
        answer(&mut stream);
    });
    assert!(
        execute(
            directory.path(),
            &selected,
            &["/workspace/component/REQUIREMENTS.md".into()]
        )
        .unwrap()
        .success
    );
    provider.join().unwrap();
    let records = events(directory.path());
    let budget = records
        .iter()
        .find(|event| event["type"] == "model_budget")
        .unwrap();
    assert_eq!(budget["data"]["context_limit"], 65_536);
    assert_eq!(budget["data"]["serving_capacity_known"], false);
}

#[test]
fn large_read_preview_carries_a_cursor_without_shortening_the_trajectory() {
    let directory = tempfile::tempdir().unwrap();
    let text = (1..=400)
        .map(|line| format!("line {line}: {}\n", "\"\\".repeat(80)))
        .collect::<String>();
    fs::write(directory.path().join("REQUIREMENTS.md"), text).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let selected = profile(format!("http://{}", listener.local_addr().unwrap()), None);
    let provider = thread::spawn(move || {
        let (mut probe, header, _) = request(&listener);
        assert!(header.starts_with("GET /models "));
        reply(
            &mut probe,
            200,
            r#"{"data":[{"id":"fixture","meta":{"n_ctx":65536}}]}"#,
        );
        drop(probe);
        let (mut stream, header, _) = request(&listener);
        assert!(header.starts_with("POST "));
        tool(
            &mut stream,
            "first-page",
            "read_file",
            json!({"path":"REQUIREMENTS.md","start_line":1}),
        );
        drop(stream);
        let mut next = 1;
        for id in ["first-page", "second-page"] {
            let (mut stream, header, bytes) = request(&listener);
            assert!(header.starts_with("POST "));
            let body: Value = serde_json::from_slice(&bytes).unwrap();
            let preview = body["messages"]
                .as_array()
                .unwrap()
                .iter()
                .find(|message| message["tool_call_id"] == id)
                .and_then(|message| message["content"].as_str())
                .unwrap();
            assert!(!preview.contains("output truncated"));
            let numbers: Vec<usize> = preview
                .lines()
                .filter_map(|line| line.split_once('\t')?.0.trim().parse().ok())
                .collect();
            let last = *numbers.last().unwrap();
            assert!(last < 400);
            assert_eq!(numbers, (next..=last).collect::<Vec<_>>());
            assert!(preview.contains(&format!("showing lines {next}..={last} of 400")));
            next = last + 1;
            assert!(preview.contains(&format!("start_line={next}")));
            if id == "second-page" {
                answer(&mut stream);
            } else {
                tool(
                    &mut stream,
                    "second-page",
                    "read_file",
                    json!({"path":"REQUIREMENTS.md","start_line":next}),
                );
            }
        }
    });
    assert!(
        execute(
            directory.path(),
            &selected,
            &["/workspace/component/REQUIREMENTS.md".into()]
        )
        .unwrap()
        .success
    );
    provider.join().unwrap();
    let path = fs::read_dir(directory.path().join(".kvist/runs"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.to_string_lossy().ends_with(".trajectory.jsonl"))
        .unwrap();
    let trajectory = fs::read_to_string(path).unwrap();
    let first_observation = trajectory
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|event| event["event"] == "tool_result" && event["tool"] == "read_file")
        .unwrap();
    assert!(
        first_observation["stdout"]
            .as_str()
            .unwrap()
            .contains("line 200:")
    );
}

#[test]
fn unknown_capacity_does_not_hide_provider_context_rejection() {
    let directory = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let selected = profile(format!("http://{}", listener.local_addr().unwrap()), None);
    let provider = thread::spawn(move || {
        for _ in 0..2 {
            let (mut stream, header, _) = request(&listener);
            assert!(header.starts_with("GET /models "));
            reply(&mut stream, 404, "{}");
            let (mut stream, header, _) = request(&listener);
            assert!(header.starts_with("GET /props?model=fixture "));
            reply(&mut stream, 200, "{}");
        }
        let (mut stream, header, _) = request(&listener);
        assert!(header.starts_with("POST "));
        reply(&mut stream, 400, r#"{"error":"context window exceeded"}"#);
    });
    let result = execute(directory.path(), &selected, &[]).unwrap();
    assert!(!result.success);
    assert!(result.stderr.contains("HTTP status 400"));
    provider.join().unwrap();
    assert_eq!(
        events(directory.path())
            .iter()
            .filter(|event| event["type"] == "model_request")
            .count(),
        1,
        "provider context rejection must not be retried or treated as success"
    );
}
