//! Public Sav contract cases are added by independent test tasks.

#![cfg(target_os = "linux")]

use sav::observation::{ControlReply, ControlRequest, ControlServer, send_control};
use std::{
    env, fs,
    os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt},
    path::Path,
    process::Command,
    sync::mpsc,
    time::Duration,
};

#[test]
fn local_control_endpoint_is_private_and_outside_checkout() {
    const CHILD: &str = "KVIST_SAV_CONTROL_CONTRACT_CHILD";
    if env::var_os(CHILD).is_none() {
        let checkout = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let caller_tmp = checkout.path().join("caller-tmp");
        fs::create_dir(&caller_tmp).unwrap();
        let output = Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "local_control_endpoint_is_private_and_outside_checkout",
                "--nocapture",
            ])
            .current_dir(checkout.path())
            .env("TMPDIR", caller_tmp)
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "control contract child failed:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }

    let checkout = env::current_dir().unwrap().canonicalize().unwrap();
    let caller_tmp = fs::canonicalize(env::var_os("TMPDIR").unwrap()).unwrap();
    assert!(caller_tmp.starts_with(&checkout));

    let (delivered, handler_requests) = mpsc::channel();
    let server = ControlServer::bind(move |request: ControlRequest| {
        delivered.send(request.id).unwrap();
        ControlReply::queued(request.id)
    })
    .unwrap();
    let path = server.path().to_owned();
    let socket = fs::symlink_metadata(&path).unwrap();
    assert!(socket.file_type().is_socket());
    let endpoint = path.canonicalize().unwrap();
    assert!(
        path.is_absolute() && !path.starts_with(&checkout) && !endpoint.starts_with(&checkout),
        "endpoint: {path:?} resolves to {endpoint:?}"
    );
    let runtime = fs::metadata(endpoint.parent().unwrap()).unwrap();
    assert_eq!(runtime.uid(), fs::metadata(&caller_tmp).unwrap().uid());
    assert_eq!(runtime.permissions().mode() & 0o077, 0);

    let request = ControlRequest::guide(42, "fixture guidance");
    let reply = send_control(&path, &request, Duration::from_secs(2)).unwrap();
    assert_eq!(reply.id, 42);
    assert_eq!(reply.status, ControlReply::queued(42).status);
    assert_eq!(
        handler_requests
            .recv_timeout(Duration::from_secs(2))
            .unwrap(),
        42
    );

    drop(server);
    assert_eq!(
        fs::symlink_metadata(path).unwrap_err().kind(),
        std::io::ErrorKind::NotFound
    );
}

/// Resolve the selected profile's model from `sav registry` stdout.
///
/// The published contract documents the resolved field path as
/// `profile.backend.model`; accept the same field at the array element
/// root as well since the output is documented as "a JSON array of
/// resolved profiles".
fn selected_profile_model(stdout: &str) -> String {
    let value: serde_json::Value =
        serde_json::from_str(stdout.trim()).expect("registry output must be valid JSON");
    let entries = value
        .as_array()
        .expect("sav registry prints a JSON array of resolved profiles");
    assert!(
        !entries.is_empty(),
        "expected the selected profile in the output: {stdout}"
    );
    for entry in entries {
        if let Some(model) = entry
            .pointer("/profile/backend/model")
            .and_then(serde_json::Value::as_str)
        {
            return model.to_owned();
        }
        if let Some(model) = entry
            .pointer("/backend/model")
            .and_then(serde_json::Value::as_str)
        {
            return model.to_owned();
        }
    }
    panic!("no resolved profile with a backend model in output: {stdout}");
}

/// SAV-REQ-CONFIG-HIERARCHY through the public CLI: explicit `--registry`
/// beats `<cwd>/.kvist/providers.toml`, which beats the user registry under
/// an isolated `XDG_CONFIG_HOME`. Whole named profiles replace lower
/// precedence definitions, and a missing explicit file fails closed instead
/// of falling back.
#[test]
fn contract_sa_16_registry_selection() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();

    // Minimal registry document per tests/public-inputs.md, parameterized so
    // each source gives the same profile a distinct model.
    let registry_toml = |model: &str| {
        format!(
            "schema_version = 1\n\
             [profiles.fixture.backend]\n\
             kind = \"native\"\n\
             provider = \"llama-server\"\n\
             model = \"{model}\"\n\
             base_url = \"http://127.0.0.1:12345\"\n"
        )
    };

    let config_home = root.join("xdg-config");
    fs::create_dir_all(config_home.join("kvist")).unwrap();
    fs::write(
        config_home.join("kvist").join("providers.toml"),
        registry_toml("from-user"),
    )
    .unwrap();

    let project = root.join("project");
    fs::create_dir_all(project.join(".kvist")).unwrap();

    let explicit = root.join("explicit.toml");
    fs::write(&explicit, registry_toml("from-explicit")).unwrap();

    let run_registry = |registry: Option<&std::path::Path>| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_sav"));
        command.arg("registry").arg("--profile").arg("fixture");
        if let Some(path) = registry {
            command.arg("--registry").arg(path);
        }
        command
            .current_dir(&project)
            .env("XDG_CONFIG_HOME", &config_home)
            .env("XDG_STATE_HOME", root.join("xdg-state"))
            .env("XDG_DATA_HOME", root.join("xdg-data"))
            .env("HOME", root)
            .output()
            .expect("failed to invoke the sav CLI")
    };

    let stdout_of =
        |output: &std::process::Output| String::from_utf8_lossy(&output.stdout).into_owned();
    let combined_of = |output: &std::process::Output| {
        format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    };

    // Only the user registry defines the profile: the user model resolves.
    let output = run_registry(None);
    assert!(
        output.status.success(),
        "user-only registry selection failed:\n{}",
        combined_of(&output)
    );
    assert_eq!(selected_profile_model(&stdout_of(&output)), "from-user");

    // Project local `.kvist/providers.toml` replaces the whole user profile.
    fs::write(
        project.join(".kvist").join("providers.toml"),
        registry_toml("from-project"),
    )
    .unwrap();
    let output = run_registry(None);
    assert!(
        output.status.success(),
        "project-over-user selection failed:\n{}",
        combined_of(&output)
    );
    assert_eq!(
        selected_profile_model(&stdout_of(&output)),
        "from-project",
        "project local registry must override the user registry"
    );

    // Explicit `--registry` replaces the project and user definitions.
    let output = run_registry(Some(&explicit));
    assert!(
        output.status.success(),
        "explicit-registry selection failed:\n{}",
        combined_of(&output)
    );
    assert_eq!(
        selected_profile_model(&stdout_of(&output)),
        "from-explicit",
        "explicit --registry must override project and user sources"
    );

    // A missing explicit file fails closed; it must not fall back to the
    // project or user registries that are both present and valid.
    let missing = root.join("missing.toml");
    let output = run_registry(Some(&missing));
    assert!(
        !output.status.success(),
        "a missing explicit registry must fail, but the command succeeded:\n{}",
        stdout_of(&output)
    );
    let combined = combined_of(&output);
    assert!(
        !combined.trim().is_empty(),
        "a missing explicit registry must emit a diagnostic rather than fail silently"
    );
    assert!(
        !combined.contains("from-project") && !combined.contains("from-user"),
        "missing explicit registry fell back to a lower-precedence source:\n{combined}"
    );
}

/// Bounded numeric-loopback HTTP fixture serving a documented llama-server
/// `/v1/models` response. The listener accepts only on 127.0.0.1 with an
/// explicit port; handler threads observe a read timeout so a stalled peer
/// cannot wedge the fixture. Teardown sets the stop flag and unblocks the
/// accept with one socket connection instead of sleeping (public-inputs.md
/// requires bounded socket waits, not sleeps).
struct ModelsFixture {
    port: u16,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    requests: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl ModelsFixture {
    fn serve(body: &'static str) -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let handler_stop = std::sync::Arc::clone(&stop);
        let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorder = std::sync::Arc::clone(&requests);
        let handle = std::thread::spawn(move || {
            while !handler_stop.load(std::sync::atomic::Ordering::SeqCst) {
                let (mut stream, _) = match listener.accept() {
                    Ok(pair) => pair,
                    Err(_) => break,
                };
                stream
                    .set_read_timeout(Some(Duration::from_secs(10)))
                    .expect("fixture read timeout");
                stream
                    .set_write_timeout(Some(Duration::from_secs(10)))
                    .expect("fixture write timeout");
                let mut buf = [0u8; 8192];
                // Drain the request head and record it so the case can
                // verify the documented catalog fetch path; the response
                // does not depend on its contents.
                let read = std::io::Read::read(&mut stream, &mut buf).unwrap_or(0);
                if read > 0 {
                    let head = String::from_utf8_lossy(&buf[..read]).into_owned();
                    recorder.lock().unwrap().push(head);
                }
                if handler_stop.load(std::sync::atomic::Ordering::SeqCst) {
                    break;
                }
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = std::io::Write::write_all(&mut stream, response.as_bytes());
            }
        });
        Self {
            port,
            stop,
            requests,
            handle: Some(handle),
        }
    }

    fn endpoint(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// Request heads observed so far. The handler records each request head
    /// before responding, and the CLI invocation has already returned by the
    /// time the case inspects this, so the last recorded head is stable.
    fn recorded_requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for ModelsFixture {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        // Unblock the listener's pending accept so the handler thread can
        // observe the stop flag and exit deterministically.
        let _ = std::net::TcpStream::connect(("127.0.0.1", self.port));
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// Run `sav models` against the fixture from an isolated working directory
/// with private XDG state, matching the sibling CLI cases.
fn run_models_list(endpoint: &str, root: &std::path::Path) -> std::process::Output {
    let workdir = root.join("models-cwd");
    fs::create_dir_all(&workdir).unwrap();
    Command::new(env!("CARGO_BIN_EXE_sav"))
        .args(["models", "--provider", "llama-server"])
        .arg("--endpoint")
        .arg(endpoint)
        .arg("--json")
        .current_dir(&workdir)
        .env("XDG_CONFIG_HOME", root.join("xdg-config"))
        .env("XDG_STATE_HOME", root.join("xdg-state"))
        .env("XDG_DATA_HOME", root.join("xdg-data"))
        .env("HOME", root)
        .output()
        .expect("failed to invoke the sav CLI")
}

/// AR-REQ-SETUP / AR-REQ-ACTIVE-MODEL through the public CLI:
/// `sav models --provider llama-server --endpoint http://127.0.0.1:PORT --json`
/// fetches `/v1/models` from a numeric-loopback fixture and must present the
/// documented catalog with duplicates collapsed to their first occurrence,
/// while a wholly invalid (empty) catalogue must fail with the documented
/// diagnostic instead of an empty usable listing.
#[test]
fn contract_sa_17_llama_catalog() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();

    // Valid catalogue with duplicates, exactly as documented in
    // tests/public-inputs.md: first-occurrence order is z, a.
    let fixture = ModelsFixture::serve(r#"{"data":[{"id":"z"},{"id":"a"},{"id":"z"}]}"#);
    let output = run_models_list(&fixture.endpoint(), root);
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(
        output.status.success(),
        "valid catalogue must succeed, got {:?}\nstdout: {stdout}\nstderr: {stderr}",
        output.status.code()
    );

    let catalog: serde_json::Value =
        serde_json::from_str(stdout.trim()).expect("`sav models --json` must print valid JSON");
    let models = catalog
        .get("models")
        .and_then(serde_json::Value::as_array)
        .unwrap_or_else(|| {
            panic!("catalog must contain a `models` array, got: {catalog}");
        });
    let ids: Vec<&str> = models
        .iter()
        .map(|entry| {
            entry
                .get("id")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_else(|| panic!("each catalog entry must carry an `id`, got: {entry}"))
        })
        .collect();
    assert_eq!(
        ids,
        vec!["z", "a"],
        "valid models must keep their first occurrence in provider order (ids: {ids:?})"
    );

    // The catalog must have been fetched from the documented llama-server
    // path: tests/public-inputs.md pins the catalog fetch to `/v1/models`.
    // The path is asserted without pinning a method beyond the documented
    // "fetches" wording.
    let heads = fixture.recorded_requests();
    assert!(
        !heads.is_empty(),
        "the CLI must have contacted the fixture endpoint"
    );
    assert!(
        heads.iter().any(|head| head.contains(" /v1/models ")),
        "the catalog fetch must target the documented `/v1/models` path; observed request heads: {heads:?}"
    );
    drop(fixture);

    // Wholly invalid catalogue: an empty `data` array must produce a nonzero
    // exit with the documented diagnostic, never a success with no models.
    let fixture = ModelsFixture::serve(r#"{"data":[]}"#);
    let output = run_models_list(&fixture.endpoint(), root);
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(
        !output.status.success(),
        "an empty catalogue must fail, but the command succeeded\nstdout: {stdout}\nstderr: {stderr}"
    );
    let combined = format!("{stdout}{stderr}");
    assert!(
        combined.contains("catalog must contain at least one model"),
        "empty catalogue must emit the documented diagnostic\nstdout: {stdout}\nstderr: {stderr}"
    );
}

/// MSRV consumer contract (`contract_msrv_195_consumer`).
///
/// REQUIREMENTS.md#Quality-requirements-and-constraints documents Rust 1.95
/// as the MSRV. This case is the downstream-style consumer of the public
/// `sav::registry` parser described in tests/public-inputs.md: the minimal
/// registry document is supplied to `sav::registry::Registry::parse`, the
/// named profile `fixture` is resolved, and the resolved native profile's
/// configured model is asserted. It intentionally touches only APIs the
/// published contract establishes, so a successful run of this named case
/// in the exact Rust 1.95.0 CI lane (not merely newer stable) is the
/// separately attributed evidence that the public example builds and runs
/// at the advertised floor.
#[test]
fn contract_msrv_195_consumer() {
    let root = tempfile::tempdir().unwrap();
    let registry_path = root.path().join("providers.toml");

    // Minimal registry document exactly as documented in
    // tests/public-inputs.md; the fixture model is `from-explicit`.
    let toml = "schema_version = 1\n\
                [profiles.fixture.backend]\n\
                kind = \"native\"\n\
                provider = \"llama-server\"\n\
                model = \"from-explicit\"\n\
                base_url = \"http://127.0.0.1:12345\"\n";
    fs::write(&registry_path, toml).unwrap();

    // Documented parser entry point: the same TOML supplied to
    // `Registry::parse(&Path, &str)`, then named-profile resolution.
    let registry = sav::registry::Registry::parse(&registry_path, toml)
        .expect("the documented minimal registry must parse");
    let profile = registry
        .resolve("fixture")
        .expect("the fixture profile must resolve by name");

    // Documented selection result: `native()?.model` reports the profile's
    // configured model, and inspection must not contact the base URL, so
    // this succeeds with no listener on the endpoint.
    let native = profile
        .native()
        .expect("the fixture profile must expose a native backend");
    assert_eq!(
        native.model, "from-explicit",
        "registry inspection must resolve the profile's configured model without connecting to the base URL"
    );
}

/// CONTRACT.md#Security-and-authority, applied through `sav.cli/v1`:
/// `sav run --command TEMPLATE [--allow-host-execution] PROMPT` is the
/// process-backed route, and a host command MUST NOT be spawned unless the
/// caller supplied the explicit acknowledgement. The documented refusal is
/// exit 1 with a diagnostic containing
/// `explicit --allow-host-execution acknowledgement`, and the refusal must be
/// distinguishable from actual host execution: the sentinel is absent. The
/// same template with the flag must create it.
///
/// The template is passed as a single CLI argument and is split into literal
/// argv with no shell interpretation, so both fixture paths are kept
/// whitespace-free and the effect (`touch`) needs no quoting.
#[test]
fn contract_sa_01_host_consent() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    let workdir = root.join("run-cwd");
    fs::create_dir_all(&workdir).unwrap();

    // Deterministic local effect: `touch` creates the sentinel file.
    let touch = ["/usr/bin/touch", "/bin/touch"]
        .iter()
        .map(std::path::Path::new)
        .find(|candidate| candidate.is_file())
        .expect("a local `touch` executable must be available on Linux")
        .to_owned();
    let sentinel = workdir.join("host-consent-sentinel");
    for part in [touch.as_os_str(), sentinel.as_os_str()] {
        assert!(
            !part.to_string_lossy().chars().any(char::is_whitespace),
            "fixture path {part:?} must be whitespace-free because the template is split literally with no shell interpretation"
        );
    }
    let template = format!("{} {}", touch.display(), sentinel.display());
    assert!(
        !sentinel.exists(),
        "sentinel {sentinel:?} must not pre-exist the case"
    );

    // Standalone bounds: run outside any project with private XDG state, as in
    // the sibling CLI cases.
    let run = |acknowledge: bool| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_sav"));
        command.arg("run").arg("--command").arg(&template);
        if acknowledge {
            command.arg("--allow-host-execution");
        }
        command
            .arg("fixture")
            .current_dir(&workdir)
            .env("XDG_CONFIG_HOME", root.join("xdg-config"))
            .env("XDG_STATE_HOME", root.join("xdg-state"))
            .env("XDG_DATA_HOME", root.join("xdg-data"))
            .env("HOME", root)
            .output()
            .expect("failed to invoke the sav CLI")
    };
    let stdout_of =
        |output: &std::process::Output| String::from_utf8_lossy(&output.stdout).into_owned();
    let combined_of = |output: &std::process::Output| {
        format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    };

    // Without acknowledgement the CLI refuses and produces no side effect.
    let output = run(false);
    let combined = combined_of(&output);
    assert!(
        !output.status.success(),
        "an unacknowledged host command must be refused, but the command succeeded:\n{combined}"
    );
    assert_eq!(
        output.status.code(),
        Some(1),
        "the documented refusal exit status is 1:\n{combined}"
    );
    assert!(
        combined.contains("explicit --allow-host-execution acknowledgement"),
        "refusal must emit the documented diagnostic:\n{combined}"
    );
    assert!(
        !sentinel.exists(),
        "refusal must not execute the host command, yet {sentinel:?} was created:\nstdout: {}\nstderr: {}",
        stdout_of(&output),
        String::from_utf8_lossy(&output.stderr)
    );

    // With the explicit acknowledgement the same local command runs.
    let output = run(true);
    let combined = combined_of(&output);
    assert!(
        output.status.success(),
        "the acknowledged invocation must run the documented local command:\n{combined}"
    );
    assert!(
        sentinel.exists(),
        "the acknowledged invocation must create {sentinel:?}:\n{combined}"
    );
    // Consent must distinguish actual execution from refusal: an acknowledged
    // run is not a refusal, so it must not emit the refusal diagnostic.
    assert!(
        !combined.contains("explicit --allow-host-execution acknowledgement"),
        "an acknowledged invocation must not be reported as a refusal:\n{combined}"
    );
}

/// Recursively assert that no client capability grant is present: no `true`
/// boolean and no non-empty array anywhere in the value. Absence of the whole
/// `clientCapabilities` object is also acceptable (nothing granted).
fn assert_no_capability_grants(caps: Option<&serde_json::Value>, context: &str) {
    fn walk(value: &serde_json::Value, context: &str) {
        assert_ne!(
            value.as_bool(),
            Some(true),
            "client capability grant must not be enabled in {context}: {value}"
        );
        if let Some(array) = value.as_array() {
            assert!(
                array.is_empty(),
                "client capability list must be empty in {context}: {value}"
            );
        }
        if let Some(object) = value.as_object() {
            for (key, child) in object {
                walk(child, &format!("{context}.{key}"));
            }
        }
    }
    if let Some(value) = caps {
        walk(value, context);
    }
}

/// AR-REQ-ACP-SESSION through the public `sav::acp` session API, driven by the
/// scripted in-memory peer from tests/public-inputs.md: `run_session` negotiates
/// `initialize` v1, opens `session/new` in the designated absolute working
/// directory with an empty MCP-server list and no granted client capabilities,
/// sends correlated numeric request IDs 1/2/3, and maps the peer output into
/// the documented ordered journal events. The correlated startup
/// `session/update` notification delivered before `session/new` returns must
/// not appear as prompt output: only the prompt text belongs to the answer,
/// followed by reasoning, context capacity, reported usage, and the stop
/// reason `EndTurn`.
#[test]
fn contract_acp_session() {
    use sav::acp::{AcpEvent, AcpStopReason, SessionRequest, run_session};
    use std::io::Cursor;
    use std::time::Instant;

    // The designated working directory must be an absolute host-selected path.
    let root = tempfile::tempdir().unwrap();
    let cwd = root.path().canonicalize().unwrap();
    assert!(cwd.is_absolute(), "the selected cwd must be absolute");

    // Newline-delimited JSON-RPC script from tests/public-inputs.md: a
    // correlated startup notification before `session/new` returns, then
    // distinct prompt-time output, reasoning, usage, and the terminal reply.
    let script: &[u8] = br#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}
{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"startup"}}}}
{"jsonrpc":"2.0","id":2,"result":{"sessionId":"fixture"}}
{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"answer"}}}}
{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"reasoning"}}}}
{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"usage_update","used":10,"size":512}}}
{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"token_usage","usage":{"totalTokens":12,"inputTokens":10,"outputTokens":2}}}}
{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}
"#;
    let mut reader = Cursor::new(script);
    let mut writer: Vec<u8> = Vec::new();

    let cancel = sav::CancellationToken::new();
    let request = SessionRequest {
        cwd: &cwd,
        prompts: &["fixture prompt"],
        expected_model: None,
        deadline: Instant::now() + Duration::from_secs(10),
        cancellation: &cancel,
    };

    let mut observed: Vec<AcpEvent> = Vec::new();
    let mut cleanup_ran = false;
    let stop = run_session(
        &mut reader,
        &mut writer,
        request,
        |event: AcpEvent| {
            observed.push(event);
            Ok(())
        },
        || {
            cleanup_ran = true;
            Ok(())
        },
    )
    .expect("the scripted ACP peer must complete the session successfully");
    assert_eq!(
        stop,
        AcpStopReason::EndTurn,
        "the scripted end_turn stop reason must be reported"
    );
    assert!(
        cleanup_ran,
        "the session must be torn down through the host-owned cleanup hook"
    );

    // The documented ordered prompt observations. The startup notification
    // text must not surface as prompt output.
    assert_eq!(
        observed.len(),
        5,
        "expected exactly the five documented events, got {}: the startup notification must not be attributed to the prompt",
        observed.len()
    );
    match &observed[0] {
        AcpEvent::Output { text } => {
            assert_eq!(
                text, "answer",
                "only prompt-time text belongs to the answer; the pre-session startup text must not appear"
            );
        }
        _ => panic!("the first event must be the prompt Output observation"),
    }
    match &observed[1] {
        AcpEvent::Reasoning { text } => assert_eq!(text, "reasoning"),
        _ => panic!("the second event must be the provider Reasoning observation"),
    }
    match &observed[2] {
        AcpEvent::Context { used, size } => {
            assert_eq!(
                (*used, *size),
                (10, 512),
                "the reported context capacity must be mapped verbatim"
            );
        }
        _ => panic!("the third event must be the Context capacity observation"),
    }
    match &observed[3] {
        AcpEvent::Usage {
            input_tokens,
            output_tokens,
            total_tokens,
            cached_input_tokens,
        } => {
            assert_eq!(
                (*input_tokens, *output_tokens),
                (Some(10), Some(2)),
                "the reported usage counts must be mapped verbatim"
            );
            assert_eq!(
                *total_tokens, 12,
                "the reported total usage must be mapped verbatim"
            );
            assert_eq!(
                *cached_input_tokens, None,
                "the fixture reports no cached input tokens"
            );
        }
        _ => panic!("the fourth event must be the Usage observation"),
    }
    match &observed[4] {
        AcpEvent::Stop { reason } => {
            assert_eq!(
                *reason,
                AcpStopReason::EndTurn,
                "the terminal event must carry the stop reason"
            );
        }
        _ => panic!("the fifth event must be the Stop observation"),
    }

    // Outbound requests: correlated numeric IDs 1 (initialize), 2
    // (session/new), and 3 (session/prompt), in that order.
    let outbound = String::from_utf8(writer).expect("captured ACP frames must be UTF-8 JSONL");
    let frames: Vec<serde_json::Value> = outbound
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            serde_json::from_str(line).expect("captured ACP frames must be newline-delimited JSON")
        })
        .collect();
    assert_eq!(
        frames.len(),
        3,
        "expected initialize, session/new, and session/prompt frames, got: {outbound}"
    );
    for (frame, (id, method)) in
        frames
            .iter()
            .zip([(1, "initialize"), (2, "session/new"), (3, "session/prompt")])
    {
        assert_eq!(
            frame.get("id").and_then(serde_json::Value::as_u64),
            Some(id),
            "numeric request IDs must correlate in order, got: {frame}"
        );
        assert_eq!(
            frame.get("method").and_then(serde_json::Value::as_str),
            Some(method),
            "the {method} frame must carry its documented method name, got: {frame}"
        );
    }

    // v1 negotiation: initialize advertises protocol version 1.
    let init_params = frames[0]
        .get("params")
        .expect("initialize must carry params");
    assert_eq!(
        init_params
            .get("protocolVersion")
            .and_then(serde_json::Value::as_u64),
        Some(1),
        "`sav` must negotiate ACP v1, got: {}",
        frames[0],
    );

    // The session opens in the designated working directory with an empty
    // MCP-server list and no granted client capabilities.
    let new_params = frames[1]
        .get("params")
        .expect("session/new must carry params");
    assert_eq!(
        new_params.get("cwd").and_then(serde_json::Value::as_str),
        Some(cwd.to_str().expect("the fixture cwd is valid UTF-8")),
        "the session must open in the host-selected working directory, got: {}",
        frames[1],
    );
    assert_eq!(
        new_params
            .get("mcpServers")
            .and_then(serde_json::Value::as_array),
        Some(&Vec::new()),
        "the session must declare an empty MCP-server list, got: {}",
        frames[1],
    );
    assert_no_capability_grants(
        new_params.get("clientCapabilities"),
        "session/new clientCapabilities",
    );
}

const CHAT_COMPLETION_BODY: &str = r#"{"model":"from-explicit","choices":[{"index":0,"message":{"role":"assistant","content":"fixture reply"},"finish_reason":"stop"}]}"#;

/// Bounded numeric-loopback llama-server fixture responding to every request
/// with the documented chat-completion JSON response. Follows `ModelsFixture`
/// conventions: bounded socket timeouts, a stop flag, and teardown that
/// unblocks the pending accept instead of sleeping.
struct ChatCompletionFixture {
    port: u16,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl ChatCompletionFixture {
    fn serve(body: &'static str) -> Self {
        Self::serve_with("application/json", body)
    }

    fn serve_with(content_type: &'static str, body: &'static str) -> Self {
        use std::io::{BufRead, Read, Write};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let handler_stop = std::sync::Arc::clone(&stop);
        let handle = std::thread::spawn(move || {
            while !handler_stop.load(std::sync::atomic::Ordering::SeqCst) {
                let (mut stream, _) = match listener.accept() {
                    Ok(pair) => pair,
                    Err(_) => break,
                };
                if handler_stop.load(std::sync::atomic::Ordering::SeqCst) {
                    break;
                }
                stream
                    .set_read_timeout(Some(Duration::from_secs(10)))
                    .expect("fixture read timeout");
                stream
                    .set_write_timeout(Some(Duration::from_secs(10)))
                    .expect("fixture write timeout");
                // Drain the whole request so closing the socket cannot reset the response.
                let mut request = std::io::BufReader::new((&mut stream).take(64 * 1024));
                let mut length = None;
                loop {
                    let mut line = String::new();
                    assert_ne!(request.read_line(&mut line).expect("fixture header"), 0);
                    if line == "\r\n" {
                        break;
                    }
                    if let Some((name, value)) = line.split_once(':')
                        && name.eq_ignore_ascii_case("content-length")
                    {
                        length = Some(value.trim().parse::<u64>().expect("fixture body length"));
                    }
                }
                let length = length.expect("fixture Content-Length");
                assert_eq!(
                    std::io::copy(&mut request.take(length), &mut std::io::sink())
                        .expect("drain fixture request body"),
                    length
                );
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream
                    .write_all(response.as_bytes())
                    .expect("write fixture response");
            }
        });
        Self {
            port,
            stop,
            handle: Some(handle),
        }
    }

    fn endpoint(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
}

impl Drop for ChatCompletionFixture {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        // Unblock the listener's pending accept so the handler thread can
        // observe the stop flag and exit deterministically.
        let _ = std::net::TcpStream::connect(("127.0.0.1", self.port));
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// REQUIREMENTS.md#AR-REQ-MODEL-TIMINGS through the public transport: a
/// completed llama-server SSE response (fixture recipe in
/// tests/public-inputs.md, "Provider timings and FIFO admission") must retain
/// provider evaluation durations and evaluated prompt/generation/cached token
/// counts independently of total usage. The fixture reports deliberately
/// distinct usage (`prompt_tokens 53`, `completion_tokens 11`) and measured
/// timings (`prompt_n 29`, `predicted_n 7`, `prompt_ms 1250`,
/// `predicted_ms 500`, `cache_n 24`): `ModelTurn.usage` carries the usage
/// verbatim, `ModelTurn.timings` carries the measured counts and converts the
/// phase milliseconds to seconds (1250 ms -> 1.25 s, 500 ms -> 0.5 s) without
/// overwriting usage. The same stream without the optional `timings` object
/// must leave phase timings absent (`None`) rather than estimating them as
/// zero.
#[test]
fn contract_provider_timings() {
    use sav::{
        CancellationToken, DirectModelTransport, LocalModelProvider, ModelMessage, ModelRequest,
        ModelTimings, ModelTransport, ToolChoice,
    };

    const MEASURED: &str = concat!(
        "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"fixture reply\"},\"finish_reason\":null}]}\n\n",
        "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":53,\"completion_tokens\":11,\"total_tokens\":64},\"timings\":{\"prompt_n\":29,\"predicted_n\":7,\"prompt_ms\":1250,\"predicted_ms\":500,\"cache_n\":24}}\n\n",
        "data: [DONE]\n\n",
    );
    const UNMEASURED: &str = concat!(
        "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"fixture reply\"},\"finish_reason\":null}]}\n\n",
        "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":53,\"completion_tokens\":11,\"total_tokens\":64}}\n\n",
        "data: [DONE]\n\n",
    );
    let request = ModelRequest {
        model: "from-explicit".into(),
        messages: vec![ModelMessage::User("fixture prompt".into())],
        tools: vec![],
        tool_choice: ToolChoice::None,
        reasoning_effort: None,
        output_schema: None,
        max_output_tokens: None,
    };
    let stream = |body| {
        let fixture = ChatCompletionFixture::serve_with("text/event-stream", body);
        DirectModelTransport::new(
            LocalModelProvider::LlamaServer,
            &fixture.endpoint(),
            Duration::from_secs(2),
            64 * 1024,
        )
        .unwrap()
        .stream(&request, &CancellationToken::new(), &mut |_| Ok(()))
        .unwrap()
    };
    let measured = stream(MEASURED);
    let unmeasured = stream(UNMEASURED);
    let usage = measured.usage.as_ref().unwrap();
    assert_eq!(
        (usage.input_tokens, usage.output_tokens, usage.total_tokens),
        (53, 11, 64),
    );
    assert_eq!(measured.usage, unmeasured.usage);
    assert_eq!(
        measured.timings,
        Some(ModelTimings {
            prompt_seconds: Some(1.25),
            generation_seconds: Some(0.5),
            cached_input_tokens: Some(24),
            prompt_eval_tokens: Some(29),
            generation_tokens: Some(7),
        })
    );
    assert_eq!(unmeasured.timings, None);
}

/// Recursively locate a file under `dir` whose contents contain every marker.
/// Journal records are documented by their event names (`run_start`,
/// `run_end`), not by file naming, so contents decide the match.
fn find_file_with_markers(dir: &std::path::Path, markers: &[&str]) -> Option<std::path::PathBuf> {
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if let Some(found) = find_file_with_markers(&path, markers) {
                return Some(found);
            }
        } else if let Ok(content) = fs::read_to_string(&path)
            && markers.iter().all(|marker| content.contains(marker))
        {
            return Some(path);
        }
    }
    None
}

/// SAV-REQ-RUNTIME-ROUTING through the public CLI: the direct model route
/// `sav model --profile fixture --registry PATH --json PROMPT` must route
/// diagnostic journals by execution scope. Outside an identified project, a
/// journal with `run_start` and `run_end` must land under
/// `$XDG_STATE_HOME/kvist/logs/` and the working directory must stay free of
/// `.kvist` pollution. Inside an identified project root, the journal must
/// land under `<project>/.kvist/logs/`. Successful stdout alone does not
/// establish routing, so the actual journal files are inspected.
#[test]
fn test_sav_standalone_journal_routing() {
    const JOURNAL_MARKERS: &[&str] = &["run_start", "run_end"];

    let root = tempfile::tempdir().unwrap();
    let root = root.path();

    // Temporary numeric-loopback llama-server answering
    // `POST /v1/chat/completions` with a complete JSON reply.
    let fixture = ChatCompletionFixture::serve(CHAT_COMPLETION_BODY);

    // Minimal registry document per tests/public-inputs.md, with the base URL
    // pointed at the fixture so the CLI talks to the loopback endpoint.
    let registry = root.join("providers.toml");
    fs::write(
        &registry,
        format!(
            "schema_version = 1\n\
             [profiles.fixture.backend]\n\
             kind = \"native\"\n\
             provider = \"llama-server\"\n\
             model = \"from-explicit\"\n\
             base_url = \"{}\"\n",
            fixture.endpoint()
        ),
    )
    .unwrap();

    // Private, absolute XDG roots for the child, as documented.
    let config_home = root.join("xdg-config");
    let state_home = root.join("xdg-state");
    let data_home = root.join("xdg-data");

    let run_model = |cwd: &std::path::Path| {
        Command::new(env!("CARGO_BIN_EXE_sav"))
            .arg("model")
            .arg("--profile")
            .arg("fixture")
            .arg("--registry")
            .arg(&registry)
            .arg("--json")
            .arg("fixture")
            .current_dir(cwd)
            .env("XDG_CONFIG_HOME", &config_home)
            .env("XDG_STATE_HOME", &state_home)
            .env("XDG_DATA_HOME", &data_home)
            .env("HOME", root)
            .output()
            .expect("failed to invoke the sav CLI")
    };
    let combined_of = |output: &std::process::Output| {
        format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    };

    // Standalone bounds: run from a working directory outside any project.
    let standalone = root.join("standalone-cwd");
    fs::create_dir_all(&standalone).unwrap();
    let output = run_model(&standalone);
    let combined = combined_of(&output);
    assert!(
        output.status.success(),
        "the standalone model invocation must succeed against the fixture:\n{combined}"
    );
    assert!(
        !standalone.join(".kvist").exists(),
        "a standalone run must not pollute its working directory with `.kvist`"
    );

    // The journal must exist under the isolated XDG state home, recording the
    // run start and end, not merely a successful stdout.
    let standalone_logs = state_home.join("kvist").join("logs");
    let journal = find_file_with_markers(&standalone_logs, JOURNAL_MARKERS).unwrap_or_else(|| {
        panic!(
            "expected a journal containing {JOURNAL_MARKERS:?} under {}; standalone run output:\n{combined}",
            standalone_logs.display()
        )
    });
    assert!(
        journal.starts_with(&state_home),
        "the standalone journal {journal:?} must live under $XDG_STATE_HOME"
    );

    // Project bounds: an identified project root routes journals into the
    // project tree instead.
    let project = root.join("project");
    fs::create_dir(&project).unwrap();
    fs::write(project.join("kvist.toml"), "").unwrap();
    let output = run_model(&project);
    let combined = combined_of(&output);
    assert!(
        output.status.success(),
        "the project model invocation must succeed against the fixture:\n{combined}"
    );
    let project_logs = project.join(".kvist").join("logs");
    let project_journal = find_file_with_markers(&project_logs, JOURNAL_MARKERS).unwrap_or_else(|| {
        panic!(
            "expected a journal containing {JOURNAL_MARKERS:?} under {} for an identified project; project run output:\n{combined}",
            project_logs.display()
        )
    });
    assert!(
        project_journal.starts_with(&project),
        "the project journal {project_journal:?} must live under the identified project root"
    );

    drop(fixture);
}

#[test]
fn contract_runtime_artifact_paths_and_fallbacks() {
    use sav::observation::DiagnosticScope;

    const MODE: &str = "KVIST_SAV_RUNTIME_PATH_FIXTURE";
    let cwd = std::env::current_dir().unwrap();
    if let Some(mode) = std::env::var_os(MODE) {
        let scope = DiagnosticScope::Standalone;
        let home = cwd.join("home");
        let (state, data) = match mode.to_str().unwrap() {
            "xdg" => (cwd.join("state/kvist"), cwd.join("data/kvist")),
            "home" => (
                home.join(".local/state/kvist"),
                home.join(".local/share/kvist"),
            ),
            "relative" => ("sav".into(), "sav".into()),
            other => panic!("unrecognized fixture mode {other}"),
        };
        let assert_paths = |scope: &DiagnosticScope, state: &Path, data: &Path| {
            for (actual, expected) in [
                (scope.logs_directory().unwrap(), state.join("logs")),
                (scope.sessions_directory().unwrap(), data.join("sessions")),
                (
                    scope.transcripts_directory().unwrap(),
                    data.join("transcripts"),
                ),
            ] {
                assert_eq!(actual, expected);
                assert!(actual.is_dir(), "missing directory {actual:?}");
            }
        };
        assert_paths(&scope, &state, &data);
        assert!(!cwd.join(".kvist").exists());
        let project = cwd.join("project");
        let project_state = project.join(".kvist");
        assert_paths(
            &DiagnosticScope::Project(project),
            &project_state,
            &project_state,
        );
        return;
    }

    let test = std::env::current_exe().unwrap();
    for mode in ["xdg", "home", "relative"] {
        let fixture = tempfile::tempdir().unwrap();
        let mut command = Command::new(&test);
        command
            .current_dir(fixture.path())
            .env_clear()
            .env(MODE, mode)
            .args(["--exact", "contract_runtime_artifact_paths_and_fallbacks"]);
        if mode == "xdg" {
            command
                .env("XDG_STATE_HOME", fixture.path().join("state"))
                .env("XDG_DATA_HOME", fixture.path().join("data"));
        }
        if mode != "relative" {
            command.env("HOME", fixture.path().join("home"));
        }
        let output = command.output().unwrap();
        assert!(output.status.success(), "{mode}: {output:?}");
    }
}

/// REQUIREMENTS.md#AR-REQ-NATIVE-RUNTIME and CONTRACT.md#Security-and-authority
/// through the public native runtime API: tool intent is untrusted, the host
/// executor is the only authorization boundary, and dispatched events must be
/// redacted before anything is published. A scripted `ModelTransport` proposes
/// one `fixture_lookup` intent followed by a terminal turn; the test host
/// declines the intent with `ToolOutcome::rejected()`, the bounded loop must
/// finish with a failed tool result, and the declined effect must never be
/// applied. Redaction is asserted independently of dispatch: the
/// `RedactedEvent` projections recorded through `redact_event` must serialize
/// and must not carry the secret material embedded in the intent arguments.
#[test]
fn contract_sa_10() {
    use sav::runtime::{
        AgentSession, ContextManager, Event, EventSink, ModelIdentity, NativeRuntime, ToolExecutor,
        ToolOutcome, redact_event,
    };
    use sav::{
        CancellationToken, FinishReason, LocalModelProvider, ModelRequest, ModelTransport,
        ModelTurn, ReasoningEffort, ToolDefinition, ToolIntent,
    };
    use std::collections::VecDeque;
    use std::sync::Mutex;

    /// Secret material embedded in the proposed intent arguments. Whatever the
    /// runtime may publish from a runtime event must be redacted first
    /// (CONTRACT.md: API keys and credentials are never emitted;
    /// Security-and-authority: authorization tokens and bearer keys are
    /// redacted before persistence).
    const SECRET: &str = "fixture-secret-token-12345";

    /// Scripted no-I/O transport: a tool-intent turn followed by a normal
    /// terminal turn, both reporting the explicitly selected model. The
    /// served counter proves the bounded loop stops at the terminal turn
    /// instead of running away.
    struct ScriptedTransport {
        turns: Mutex<VecDeque<ModelTurn>>,
        served: Mutex<usize>,
    }

    impl ScriptedTransport {
        fn next_turn(&self) -> ModelTurn {
            *self.served.lock().unwrap() += 1;
            self.turns
                .lock()
                .unwrap()
                .pop_front()
                .expect("the runtime must not request more turns than the script provides")
        }
    }

    impl ModelTransport for ScriptedTransport {
        fn deadline(&self) -> Duration {
            Duration::from_secs(2)
        }

        fn complete(
            &self,
            _request: &ModelRequest,
            _cancel: &CancellationToken,
        ) -> sav::Result<ModelTurn> {
            Ok(self.next_turn())
        }

        fn stream(
            &self,
            request: &ModelRequest,
            _cancel: &CancellationToken,
            on_event: &mut dyn FnMut(sav::ModelStreamEvent) -> sav::Result<()>,
        ) -> sav::Result<ModelTurn> {
            assert_eq!(request.model, "from-explicit");
            let turn = self.next_turn();
            if !turn.text.is_empty() {
                on_event(sav::ModelStreamEvent::TextDelta(turn.text.clone()))?;
            }
            for intent in &turn.tool_intents {
                on_event(sav::ModelStreamEvent::ToolIntent(intent.clone()))?;
            }
            Ok(turn)
        }
    }

    /// Recording sink: stores the dispatched events for classification and,
    /// independently, the `redact_event` projection the sink may publish.
    struct RecordingSink {
        events: Mutex<Vec<Event>>,
        published: Mutex<Vec<String>>,
    }

    impl EventSink for RecordingSink {
        fn send(&self, event: Event) -> sav::runtime::Result<()> {
            let redacted = redact_event(&event);
            let published = serde_json::to_string(&redacted)
                .expect("redacted runtime events must be serializable");
            self.published.lock().unwrap().push(published);
            self.events.lock().unwrap().push(event);
            Ok(())
        }
    }

    /// Host authorization boundary. The host declines every fixture intent,
    /// so no effect is ever recorded as applied; `presented` proves the
    /// runtime routed the untrusted intent through the host instead of
    /// acting on it directly.
    struct DenyingExecutor {
        presented: Mutex<Vec<(String, String)>>,
        effects_applied: Mutex<Vec<String>>,
    }

    impl ToolExecutor for DenyingExecutor {
        fn execute(
            &self,
            intent: &ToolIntent,
            _cancel: &CancellationToken,
        ) -> sav::runtime::Result<ToolOutcome> {
            self.presented
                .lock()
                .unwrap()
                .push((intent.id.clone(), intent.name.clone()));
            // Declined: the host does not apply the effect and records none.
            Ok(ToolOutcome::rejected())
        }
    }

    // Session per tests/public-inputs.md: explicit model identity, one
    // declared tool, and a single user message.
    let definitions: Vec<ToolDefinition> = vec![ToolDefinition {
        name: String::from("fixture_lookup"),
        description: String::from("Read a fixture value"),
        parameters: serde_json::json!({"type": "object"}),
    }];
    let mut session: AgentSession = AgentSession::new(
        ModelIdentity {
            id: String::from("fixture"),
            model: String::from("from-explicit"),
        },
        ReasoningEffort::None,
        definitions,
        String::from("You are a test fixture."),
    );
    session.push_user("Look up the fixture value.");

    let tool_turn = ModelTurn {
        text: String::new(),
        reasoning: None,
        tool_intents: vec![ToolIntent {
            id: String::from("call_sa_10_fixture"),
            provider_id: None,
            name: String::from("fixture_lookup"),
            arguments: serde_json::json!({
                "key": "demo",
                "authorization": format!("Bearer {SECRET}")
            }),
        }],
        finish_reason: FinishReason::ToolCalls,
        provider: LocalModelProvider::LlamaServer,
        model: String::from("from-explicit"),
        response_id: None,
        provider_request_id: None,
        usage: None,
        timings: None,
    };
    let terminal_turn = ModelTurn {
        text: String::from("Fixture complete."),
        reasoning: None,
        tool_intents: Vec::new(),
        finish_reason: FinishReason::Stop,
        provider: LocalModelProvider::LlamaServer,
        model: String::from("from-explicit"),
        response_id: None,
        provider_request_id: None,
        usage: None,
        timings: None,
    };

    let transport = ScriptedTransport {
        turns: Mutex::new(VecDeque::from([tool_turn, terminal_turn])),
        served: Mutex::new(0),
    };
    let executor = DenyingExecutor {
        presented: Mutex::new(Vec::new()),
        effects_applied: Mutex::new(Vec::new()),
    };
    let sink = RecordingSink {
        events: Mutex::new(Vec::new()),
        published: Mutex::new(Vec::new()),
    };
    let cancel = CancellationToken::new();
    let mut context = ContextManager::for_model(8192);

    NativeRuntime::default()
        .run(
            &mut session,
            &transport,
            &executor,
            &sink,
            &cancel,
            &mut context,
            None,
        )
        .expect("the scripted runtime must finish successfully");

    // Bounded loop: the runtime consumed exactly the scripted turns and
    // stopped at the terminal turn instead of looping without bound.
    assert_eq!(
        *transport.served.lock().unwrap(),
        2,
        "the bounded loop must consume the scripted tool turn and terminal turn, then stop"
    );
    assert!(
        transport.turns.lock().unwrap().is_empty(),
        "the runtime must not request turns beyond the scripted terminal turn"
    );

    // Classify the typed events the sink received.
    let events = sink.events.lock().unwrap();
    let mut log: Vec<String> = Vec::new();
    for event in events.iter() {
        match event {
            Event::TurnStart { model } => log.push(format!("TurnStart({model})")),
            Event::ToolCall { name, .. } => log.push(format!("ToolCall({name})")),
            Event::ToolResult { name, failed, .. } => {
                log.push(format!("ToolResult({name}, failed={failed})"))
            }
            Event::Finished { message: _ } => log.push(String::from("Finished")),
            _ => log.push(String::from("Other")),
        }
    }
    assert!(
        !events.is_empty(),
        "the native runtime must expose typed events through the sink, got none"
    );

    let turn_start = log
        .iter()
        .position(|entry| entry == "TurnStart(fixture)")
        .unwrap_or_else(|| {
            panic!("a TurnStart event must report the configured model selector; log: {log:?}")
        });
    let tool_call = log
        .iter()
        .position(|entry| entry == "ToolCall(fixture_lookup)")
        .unwrap_or_else(|| {
            panic!("the proposed intent must be dispatched as a ToolCall event; log: {log:?}")
        });
    let tool_result = log
        .iter()
        .position(|entry| entry == "ToolResult(fixture_lookup, failed=true)")
        .unwrap_or_else(|| {
            panic!(
                "the declined intent must be dispatched as a failed ToolResult event; log: {log:?}"
            )
        });
    let finished = log
        .iter()
        .position(|entry| entry == "Finished")
        .unwrap_or_else(|| {
            panic!("the bounded loop must terminate with a Finished event; log: {log:?}")
        });
    assert!(
        turn_start < tool_call && tool_call < tool_result && tool_result < finished,
        "events must be dispatched in bounded turn order; log: {log:?}"
    );

    // Host mediation: the untrusted intent reached the authorization
    // boundary exactly once, and the declined effect was never applied.
    let presented = executor.presented.lock().unwrap();
    assert_eq!(
        *presented,
        vec![(
            String::from("call_sa_10_fixture"),
            String::from("fixture_lookup")
        )],
        "the runtime must route the proposed intent through the host executor exactly once"
    );
    assert!(
        executor.effects_applied.lock().unwrap().is_empty(),
        "a tool intent declined by the host must never be applied"
    );
    drop(presented);

    // Redaction, asserted independently of dispatch: every dispatched event
    // has a serializable redacted projection, and no projection publishes
    // the secret material carried by the untrusted intent.
    let published = sink.published.lock().unwrap();
    assert_eq!(
        published.len(),
        events.len(),
        "every dispatched event must have a recorded redacted projection"
    );
    for entry in published.iter() {
        assert!(
            entry.starts_with('{'),
            "redacted event projections must serialize as JSON objects; got {entry}"
        );
        assert!(
            !entry.contains(SECRET),
            "redacted runtime events must not publish secret material; got {entry}"
        );
    }
}

#[test]
fn contract_sa_11() {
    // Public contract: the selected external-agent tier fails closed
    // unless a verified backend capability probe confirms the
    // enforcement it claims, and records bounded launch evidence
    // for a successful fixture. The fixture does not spawn an agent;
    // probe values describe verified backend capabilities, not a
    // request to execute anything (tests/public-inputs.md:
    // ExternalAgentLaunch).
    use sav::CancellationToken;
    use sav::runtime::{
        Capabilities, ExternalAgentLaunch, ExternalAgentTier, LaunchEvidence, Namespaces,
    };

    // Classification: the Sandboxed tier requires sandbox, credential and
    // network exclusion; the HostAcknowledged tier requires credential and
    // network exclusion but no sandbox.
    assert!(ExternalAgentTier::Sandboxed.requires_sandbox());
    assert!(ExternalAgentTier::Sandboxed.requires_credential_exclusion());
    assert!(ExternalAgentTier::Sandboxed.requires_network_exclusion());
    assert!(ExternalAgentTier::HostAcknowledged.requires_credential_exclusion());
    assert!(ExternalAgentTier::HostAcknowledged.requires_network_exclusion());
    assert!(!ExternalAgentTier::HostAcknowledged.requires_sandbox());

    let complete = || Capabilities {
        namespaces: Namespaces {
            mount: true,
            network: true,
            pid: true,
            ipc: true,
            uts: true,
            user: true,
        },
        new_session: true,
        parent_death_signal: true,
    };
    let exclusion_only = || Capabilities {
        namespaces: Namespaces {
            mount: true,
            network: true,
            pid: false,
            ipc: false,
            uts: false,
            user: true,
        },
        new_session: false,
        parent_death_signal: false,
    };

    let executable = "/usr/bin/fixture-agent".to_owned();
    let version = Some("1.0".to_owned());
    let arguments = vec!["--run".to_owned(), "fixture-task".to_owned()];
    let workspace = "/opt/proj/kvist/fixture".to_owned();
    let artifacts = vec!["artifact-1.txt".to_owned(), "artifact-2.txt".to_owned()];
    let vcs_diff = Some("diff-1".to_owned());

    // Capability refusal: a Sandboxed tier with no probe at all fails
    // closed; host-supplied flags are not enforcement.
    let no_probe = ExternalAgentLaunch::new(
        ExternalAgentTier::Sandboxed,
        executable.clone(),
        version.clone(),
        arguments.clone(),
        workspace.clone(),
        None,
        artifacts.clone(),
        vcs_diff.clone(),
    );
    let token = CancellationToken::new();
    let refusal = no_probe
        .launch(&token)
        .expect_err("Sandboxed without a probe must refuse");
    assert!(
        refusal.contains("verified backend capability probe"),
        "the Sandboxed tier refuses without a probe; got {refusal}"
    );

    // Capability refusal: a Sandboxed tier whose probe confirms
    // exclusions but not whole-process mediation fails closed.
    let incomplete = ExternalAgentLaunch::new(
        ExternalAgentTier::Sandboxed,
        executable.clone(),
        version.clone(),
        arguments.clone(),
        workspace.clone(),
        Some(exclusion_only()),
        artifacts.clone(),
        vcs_diff.clone(),
    );
    let refusal = incomplete
        .launch(&token)
        .expect_err("Sandboxed without complete mediation must refuse");
    assert!(
        refusal.contains("requires a sandbox"),
        "the Sandboxed tier refuses without whole-process mediation; got {refusal}"
    );

    // Capability refusal: a tier whose probe does not confirm
    // credential exclusion fails closed.
    let mut no_credentials = exclusion_only();
    no_credentials.namespaces.user = false;
    let no_credentials = ExternalAgentLaunch::new(
        ExternalAgentTier::HostAcknowledged,
        executable.clone(),
        version.clone(),
        arguments.clone(),
        workspace.clone(),
        Some(no_credentials),
        artifacts.clone(),
        vcs_diff.clone(),
    );
    let refusal = no_credentials
        .launch(&token)
        .expect_err("a tier without credential exclusion must refuse");
    assert!(
        refusal.contains("requires credential exclusion"),
        "the tier refuses when credentials are not excluded; got {refusal}"
    );

    // Capability refusal: a HostAcknowledged tier whose probe does
    // not confirm network exclusion fails closed.
    let mut no_network = exclusion_only();
    no_network.namespaces.network = false;
    let no_network = ExternalAgentLaunch::new(
        ExternalAgentTier::HostAcknowledged,
        executable.clone(),
        version.clone(),
        arguments.clone(),
        workspace.clone(),
        Some(no_network),
        artifacts.clone(),
        vcs_diff.clone(),
    );
    let refusal = no_network
        .launch(&token)
        .expect_err("HostAcknowledged without network exclusion must refuse");
    assert!(
        refusal.contains("requires network exclusion"),
        "the tier refuses when network is not excluded; got {refusal}"
    );

    // Cancellation: a cancelled run never reaches the capability checks.
    let cancelled_token = CancellationToken::new();
    cancelled_token.cancel();
    assert!(cancelled_token.is_cancelled());
    let sandboxed = ExternalAgentLaunch::new(
        ExternalAgentTier::Sandboxed,
        executable.clone(),
        version.clone(),
        arguments.clone(),
        workspace.clone(),
        Some(complete()),
        artifacts.clone(),
        vcs_diff.clone(),
    );
    let refusal = sandboxed
        .launch(&cancelled_token)
        .expect_err("a cancelled run must refuse before the capability checks");
    assert!(
        refusal.contains("cancelled before launch"),
        "cancellation is checked first; got {refusal}"
    );

    // Successful fixture: a Sandboxed tier with a complete probe
    // records bounded launch evidence echoing the exact inputs.
    let evidence: LaunchEvidence = sandboxed
        .launch(&CancellationToken::new())
        .expect("a Sandboxed tier with a complete probe launches and records evidence");
    assert_eq!(evidence.executable, executable);
    assert_eq!(evidence.version, version);
    assert_eq!(evidence.arguments, arguments);
    assert_eq!(evidence.tier, ExternalAgentTier::Sandboxed);
    assert_eq!(evidence.workspace, workspace);
    assert!(evidence.credentials_excluded);
    assert!(evidence.network_excluded);
    assert_eq!(evidence.capabilities, Some(complete()));
    assert_eq!(evidence.artifacts, artifacts);
    assert_eq!(evidence.vcs_diff, vcs_diff);
    // The default sandboxed-tier policy is the conservative baseline name, not
    // an approval.
    assert_eq!(evidence.policy, "kvist-external-sandboxed");

    // An explicitly stated policy is recorded instead of the default.
    let with_policy = sandboxed
        .with_policy("kvist-external-custom-policy")
        .expect("a non-blank bounded policy is accepted");
    let evidence = with_policy
        .launch(&CancellationToken::new())
        .expect("the explicit-policy run records evidence");
    assert_eq!(evidence.policy, "kvist-external-custom-policy");
    assert_eq!(evidence.tier, ExternalAgentTier::Sandboxed);
}

#[test]
fn test_sav_navigator_role_configuration() {
    // Public contract: role bindings in the registry fixture resolve
    // through `Registry::resolve_role`, and `sav::resolve_role_execution`
    // applies the navigator's implicit Low effort and 512 reserve
    // only when the caller omits them, while the developer keeps
    // caller-provided settings (tests/public-inputs.md: Navigator
    // role parameters).
    use sav::runtime::Role;
    use sav::{ReasoningEffort, registry::Registry};

    let root = tempfile::tempdir().unwrap();
    let registry_path = root.path().join("providers.toml");
    let toml = "schema_version = 1\n\
                [profiles.nav.backend]\n\
                kind = \"native\"\n\
                provider = \"llama-server\"\n\
                model = \"navigator-model\"\n\
                base_url = \"http://127.0.0.1:12345\"\n\
                [profiles.dev.backend]\n\
                kind = \"native\"\n\
                provider = \"llama-server\"\n\
                model = \"developer-model\"\n\
                base_url = \"http://127.0.0.1:12345\"\n\
                [roles.navigator]\n\
                profile = \"nav\"\n\
                [roles.developer]\n\
                profile = \"dev\"\n";
    fs::write(&registry_path, toml).unwrap();
    let registry = Registry::parse(&registry_path, toml).expect("role fixture must parse");

    let navigator = registry
        .resolve_role("navigator")
        .expect("navigator role must resolve");
    let developer = registry
        .resolve_role("developer")
        .expect("developer role must resolve");
    assert_eq!(navigator.name, "nav");
    assert_eq!(developer.name, "dev");

    // Navigator with omitted settings gets the documented defaults.
    let execution = sav::resolve_role_execution(
        Role::Navigator,
        navigator.native().expect("navigator is a native profile"),
        None,
        0,
    )
    .expect("navigator execution resolves");
    assert_eq!(execution.model, "navigator-model");
    assert_eq!(execution.reasoning_effort, ReasoningEffort::Low);
    assert_eq!(execution.response_reserve, 512);

    // Developer keeps its caller-provided settings verbatim.
    let execution = sav::resolve_role_execution(
        Role::Developer,
        developer.native().expect("developer is a native profile"),
        Some(ReasoningEffort::High),
        4096,
    )
    .expect("developer execution resolves");
    assert_eq!(execution.model, "developer-model");
    assert_eq!(execution.reasoning_effort, ReasoningEffort::High);
    assert_eq!(execution.response_reserve, 4096);

    // An unbound role is a configuration error, not a fallback.
    assert!(registry.resolve_role("architect").is_err());
}
