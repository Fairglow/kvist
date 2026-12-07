//! Public Sav contract cases are added by independent test tasks.

#![cfg(target_os = "linux")]

use sav::observation::{ControlReply, ControlRequest, ControlServer, send_control};
use std::{
    env, fs,
    os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt},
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
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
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
