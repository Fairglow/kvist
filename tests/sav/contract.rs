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
    handle: Option<std::thread::JoinHandle<()>>,
}

impl ModelsFixture {
    fn serve(body: &'static str) -> Self {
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
                stream
                    .set_read_timeout(Some(Duration::from_secs(10)))
                    .expect("fixture read timeout");
                stream
                    .set_write_timeout(Some(Duration::from_secs(10)))
                    .expect("fixture write timeout");
                let mut buf = [0u8; 8192];
                // Drain at least the request head; the response does not
                // depend on its contents for this contract case.
                let _ = std::io::Read::read(&mut stream, &mut buf);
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
            handle: Some(handle),
        }
    }

    fn endpoint(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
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
    let mut first_occurrence: Vec<&str> = Vec::new();
    for id in &ids {
        if !first_occurrence.contains(id) {
            first_occurrence.push(id);
        }
    }
    assert_eq!(
        first_occurrence,
        vec!["z", "a"],
        "valid models must keep their first occurrence in provider order (ids: {ids:?})"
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
}
