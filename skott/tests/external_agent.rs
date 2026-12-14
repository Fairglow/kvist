use sav::observation::JournalFollower;
use sav::registry::{Backend, ExternalAgent, ExternalProvider, Profile, ResolvedProfile};
use skott::external::{ExternalRequest, start};
use skott::config::SandboxLimits;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

fn profile() -> ResolvedProfile {
    ResolvedProfile {
        name: "fixture".into(),
        source: "fixture.toml".into(),
        digest: format!("sha256:{}", "0".repeat(64)),
        profile: Profile::new(Backend::ExternalAgent(ExternalAgent {
            provider: ExternalProvider::CustomScript,
            executable: "/bin/sh".into(),
            arguments: vec![
                "-c".into(),
                "printf '%s' \"$1\"; printf diagnostic >&2".into(),
                "fixture".into(),
                "{prompt}".into(),
            ],
            model: None,
        })),
    }
}

#[test]
fn external_profile_runs_opaquely_once_with_explicit_authority_and_live_diagnostics() {
    let workdir = tempfile::tempdir().expect("workspace");
    let logs = tempfile::tempdir().expect("logs");
    fs::set_permissions(logs.path(), fs::Permissions::from_mode(0o700)).expect("private logs");
    let profile = profile();
    let prompt = "literal $(touch should-not-exist) ; {\"tool_calls\":[]}";
    let run = start(ExternalRequest {
        profile: &profile,
        prompt,
        working_directory: workdir.path(),
        log_directory: logs.path(),
        wall_time: Duration::from_secs(3),
        effort: None,
        acknowledged_host: true,
    })
    .expect("acknowledged opaque execution");
    let path = run.journal_path().to_owned();
    let mut viewer = JournalFollower::open(&path).expect("live reader");
    let result = run.wait().expect("external completion");
    assert_eq!(result.attempts, 1);
    assert_eq!(result.stdout, prompt.as_bytes());
    assert_eq!(result.stderr, b"diagnostic");
    viewer.poll().expect("records");
    assert!(viewer.is_finished());
    assert!(!workdir.path().join("should-not-exist").exists());
    let text = fs::read_to_string(path).expect("journal");
    assert!(text.contains("host_unconfined"));
    assert!(!text.contains("\"type\":\"tool_dispatch\""));
    assert!(text.contains("\"type\":\"external_output\""));
}

#[test]
fn phase4_external_discloses_unsupported_capabilities_before_dispatch() {
    let workdir = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
    let logs = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
    let profile = profile();
    let run = start(ExternalRequest {
        profile: &profile,
        prompt: "one opaque invocation",
        working_directory: workdir.path(),
        log_directory: &logs.path().join("private"),
        wall_time: Duration::from_secs(3),
        effort: None,
        acknowledged_host: true,
    })
    .unwrap();
    let path = run.journal_path().to_owned();
    assert_eq!(run.wait().unwrap().attempts, 1);
    let text = fs::read_to_string(path).unwrap();
    let disclosure = text
        .find("native generation loop detection")
        .expect("pre-dispatch capability notice");
    assert!(disclosure < text.find("external_dispatch").unwrap());
    for fragment in ["unsupported", "steering", "not rolled back", "not replayed"] {
        assert!(text.contains(fragment), "{text}");
    }
}

#[test]
fn phase4_opaque_effectful_failure_is_never_automatically_restarted() {
    let workdir = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
    let logs = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
    let mut profile = profile();
    if let Backend::ExternalAgent(backend) = &mut profile.profile.backend {
        backend.arguments = vec![
            "-c".into(),
            "printf 'one-dispatch\\n' >> effects; printf effectful-failure >&2; exit 7".into(),
        ];
    }
    let run = start(ExternalRequest {
        profile: &profile,
        prompt: "one effectful invocation",
        working_directory: workdir.path(),
        log_directory: &logs.path().join("private"),
        wall_time: Duration::from_secs(3),
        effort: None,
        acknowledged_host: true,
    })
    .unwrap();
    let journal = run.journal_path().to_owned();
    assert!(run.wait().is_err());
    assert_eq!(
        fs::read_to_string(workdir.path().join("effects")).unwrap(),
        "one-dispatch\n"
    );
    let journal = fs::read_to_string(journal).unwrap();
    assert!(journal.contains("effectful-failure"));
    assert_eq!(journal.matches("\"type\":\"external_dispatch\"").count(), 1);
    assert!(journal.contains("\"automatic_retries\":false"));
}

#[test]
fn an_external_profile_is_not_a_grant_and_cancellation_is_not_rollback() {
    let workdir = tempfile::tempdir().expect("workspace");
    let logs = tempfile::tempdir().expect("logs");
    fs::set_permissions(logs.path(), fs::Permissions::from_mode(0o700)).expect("private logs");
    let mut profile = profile();
    assert!(
        start(ExternalRequest {
            profile: &profile,
            prompt: "do not execute",
            working_directory: workdir.path(),
            log_directory: logs.path(),
            wall_time: Duration::from_secs(3),
            effort: None,
            acknowledged_host: false,
        })
        .is_err()
    );
    assert_eq!(fs::read_dir(logs.path()).expect("logs").count(), 0);
    if let Backend::ExternalAgent(backend) = &mut profile.profile.backend {
        backend.arguments = vec!["-c".into(), "printf started; exec sleep 30".into()];
    }
    let run = start(ExternalRequest {
        profile: &profile,
        prompt: "cancel this opaque run",
        working_directory: workdir.path(),
        log_directory: logs.path(),
        wall_time: Duration::from_secs(3),
        effort: None,
        acknowledged_host: true,
    })
    .expect("run");
    let path = run.journal_path().to_owned();
    run.cancellation().cancel();
    assert!(matches!(
        run.wait(),
        Err(skott::Error::ExternalAgent {
            source: sav::Error::Cancelled
        })
    ));
    let text = fs::read_to_string(path).expect("journal");
    assert!(text.contains("cancelled"));
}

#[test]
fn cli_lists_external_profiles_but_refuses_unconfined_batch_execution() {
    let dir = tempfile::tempdir().expect("config");
    fs::write(dir.path().join("providers.toml"),
        "schema_version = 1\n[profiles.opaque.backend]\nkind = \"external-agent\"\nprovider = \"custom-script\"\nexecutable = \"/not/to-be-executed\"\narguments = [\"--prompt\", \"{prompt}\"]\n").expect("registry");
    let config = dir.path().join("skott.toml");
    fs::write(&config,"schema_version = 1\ndefault_provider = \"ollama\"\n[registry]\npath = \"providers.toml\"\n").expect("config");
    let list = std::process::Command::new(env!("CARGO_BIN_EXE_skott"))
        .args(["--config", config.to_str().expect("path"), "--list-models"])
        .current_dir(dir.path())
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join("user-config"))
        .output()
        .expect("listing");
    assert!(
        list.status.success(),
        "{}",
        String::from_utf8_lossy(&list.stderr)
    );
    assert!(String::from_utf8_lossy(&list.stdout).contains("external-agent custom-script"));
    assert!(String::from_utf8_lossy(&list.stdout).contains("\n  (none)\n"));
    assert_eq!(
        String::from_utf8_lossy(&list.stdout)
            .matches("external-agent ")
            .count(),
        1
    );
    for flags in [vec!["--headless"], vec!["--allow-host-execution"]] {
        let result = std::process::Command::new(env!("CARGO_BIN_EXE_skott"))
            .args([
                "--config",
                config.to_str().expect("path"),
                "--model",
                "opaque",
                "do not run",
            ])
            .args(flags)
            .current_dir(dir.path())
            .env("HOME", dir.path())
            .env("XDG_CONFIG_HOME", dir.path().join("user-config"))
            .output()
            .expect("refusal");
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains("interactive terminal"));
        assert!(!dir.path().join(".skott").exists());
    }
}

#[test]
fn host_prompt_mode_uses_acknowledged_copilot_permissions_and_reports_metrics() {
    let root = tempfile::tempdir().unwrap();
    let work = root.path().join("workspace with spaces (and [brackets])");
    let logs = root.path().join("logs");
    let executable = root.path().join("fake-provider");
    fs::create_dir(&work).unwrap();
    fs::write(&executable, include_bytes!("fixtures/external_prompt.sh")).unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(
        root.path().join("providers.toml"),
        format!(
            "schema_version = 1\n\
             [profiles.copilot.backend]\nkind='external-agent'\nprovider='copilot'\n\
             executable={executable:?}\nmodel='gpt-6.2-sol'\n\
             arguments=['--allow-all-tools','--allow-all-paths','--acp','{{prompt}}']\n\
             [profiles.gemini.backend]\nkind='external-agent'\nprovider='gemini'\n\
             executable={executable:?}\nmodel='gemini-test'\n\
             arguments=['--yolo','--skip-trust','{{prompt}}']\n"
        ),
    )
    .unwrap();
    let config = root.path().join("skott.toml");
    fs::write(
        &config,
        "schema_version=1\ndefault_provider='ollama'\n[registry]\npath='providers.toml'\n\
         [sandbox]\nrunner='/invalid-galla'\nbackend='/invalid-bwrap'\n",
    )
    .unwrap();
    let run = |model: &str, host: bool, prompt: &str, json: bool| {
        std::process::Command::new(env!("CARGO_BIN_EXE_skott"))
            .args(["--headless", "--config"])
            .arg(&config)
            .arg("--log-dir")
            .arg(&logs)
            .args(["--model", model, "--effort", "high"])
            .args(host.then_some("--allow-host-execution"))
            .args(json.then_some("--json"))
            .args(["--", prompt])
            .current_dir(&work)
            .env("HOME", root.path())
            .env("XDG_CONFIG_HOME", root.path().join("xdg"))
            .env("COPILOT_ALLOW_ALL", "true")
            .env("COPILOT_ASSISTED_APPROVAL", "true")
            .env("COPILOT_MODEL", "wrong-model")
            .env("COPILOT_OFFLINE", "true")
            .env("COPILOT_PROVIDER_BASE_URL", "http://127.0.0.1:1")
            .output()
            .unwrap()
    };
    let confined = run("copilot", false, "do not run", false);
    assert!(!confined.status.success(), "{confined:?}");
    assert!(!work.join("launches").exists());
    let success = run(
        "copilot",
        true,
        "--fixture literal $(touch should-not-exist)",
        true,
    );
    assert!(success.status.success(), "{success:?}");
    let output = String::from_utf8(success.stdout).unwrap();
    let events: Vec<serde_json::Value> = output
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap()["event"].clone())
        .collect();
    let event = |kind: &str| &events.iter().find(|event| event["type"] == kind).unwrap()["data"];
    assert_eq!(event("finished")["message"], "Copilot fixture answer");
    assert_eq!(event("reasoning"), "Fixture reasoning summary");
    assert_eq!(event("progress")["token_accounting"], "provider");
    assert_eq!(event("progress")["total_tokens"], 40);
    assert_eq!(event("progress")["telemetry"]["cached_input_tokens"], 10);
    assert!(event("progress")["elapsed_secs"].as_f64().unwrap() >= 0.0);
    assert_eq!(event("run_summary")["turns"], 1);
    assert_eq!(event("run_summary")["tools_executed"], 2);
    for visible in ["--yolo", "bash: cargo", "edit: src/lib.rs"] {
        assert!(output.contains(visible), "{output}");
    }
    for private in [
        "private-shell-argument",
        "private file content",
        "private tool output",
    ] {
        assert!(!output.contains(private), "{output}");
    }
    assert!(!work.join("should-not-exist").exists());
    let gemini = run("gemini", true, "fixture Gemini", false);
    assert!(gemini.status.success(), "{gemini:?}");
    assert_eq!(gemini.stdout, b"Gemini fixture answer\n");
    let stderr = String::from_utf8_lossy(&gemini.stderr);
    assert!(
        stderr.contains("3 reported tool calls; 25 reported tokens"),
        "{stderr}"
    );
    assert!(!stderr.contains("--yolo"), "{stderr}");
    for (prompt, error) in [
        (
            "fixture permission denied",
            "Copilot denied a tool permission",
        ),
        ("fixture model mismatch", "selected a different model"),
        ("fixture missing result", "did not report a successful run"),
        ("fixture process exit", "exit status"),
    ] {
        let output = run("copilot", true, prompt, true);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.contains(error), "{output:?}");
        assert!(!stdout.contains("\"type\":\"finished\""), "{stdout}");
        assert!(stdout.contains("\"disposition\":\"failed\""), "{stdout}");
        assert!(
            stdout.contains("\"token_accounting\":\"unavailable\""),
            "{stdout}"
        );
    }
    assert_eq!(
        fs::read_to_string(work.join("launches")).unwrap(),
        "copilot\ngemini\ncopilot\ncopilot\ncopilot\ncopilot\n"
    );
    let journals: Vec<_> = fs::read_dir(&logs)
        .unwrap()
        .map(|entry| fs::read_to_string(entry.unwrap().path()).unwrap())
        .collect();
    assert_eq!(journals.len(), 6);
    assert!(journals.iter().any(|log| {
        log.contains("\"permission_mode\":\"yolo\"")
            && log.contains("\"type\":\"prompt_metrics\"")
            && log.contains("\"total_tokens\":40")
    }));
    assert_eq!(
        journals
            .iter()
            .filter(|log| log.contains("\"disposition\":\"permission_blocked\""))
            .count(),
        1
    );
    for forbidden in [
        "private ",
        "private-shell-argument",
        "Fixture reasoning summary",
        "src/lib.rs",
        "Copilot fixture answer",
        "Gemini fixture answer",
        "should-not-exist",
    ] {
        assert!(journals.iter().all(|log| !log.contains(forbidden)));
    }
}

#[test]
fn named_acp_only_config_selects_the_same_profile_without_falling_back_to_host() {
    let root = tempfile::tempdir().unwrap();
    let work = root.path().join("workspace");
    let logs = root.path().join("logs");
    fs::create_dir(&work).unwrap();
    fs::set_permissions(&work, fs::Permissions::from_mode(0o700)).unwrap();
    let script = root.path().join("fixture.sh");
    fs::write(&script, r#"
IFS= read -r line && case "$line" in *'"initialize"'*) ;; *) exit 1 ;; esac
printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{},"authMethods":[]}}'
IFS= read -r line && case "$line" in *'"session/new"'*) ;; *) exit 1 ;; esac
printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"fixture"}}'
IFS= read -r line && case "$line" in *'"session/prompt"'*) ;; *) exit 1 ;; esac
printf 'host effect' > effect
printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"fixture done"}}}}'
printf '%s\n' '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}'
"#).unwrap();
    let executable = std::path::Path::new("/usr/bin/sh").canonicalize().unwrap();
    let digest = galla::probe::file_sha256(&executable).unwrap();
    let config = root.path().join("skott.toml");
    fs::write(&config, format!(
        "schema_version = 1\ndefault_provider = 'llama-server'\n\
         [sandbox]\nrunner = {runner:?}\nbackend = '/usr/bin/bwrap'\n\
         [external_acp.fixture]\nexecutable = {executable:?}\nsha256 = {digest:?}\narguments = [{script:?}]\n",
        runner = root.path().join("missing-galla")
    )).unwrap();
    let run = |flags: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_skott"))
            .args(["--headless", "--json", "--config"])
            .arg(&config)
            .arg("--cwd")
            .arg(&work)
            .arg("--log-dir")
            .arg(&logs)
            .args(["--max-results", "1", "--max-run-secs", "5"])
            .args(flags)
            .arg("fixture task")
            .current_dir(root.path())
            .env("HOME", root.path())
            .env("XDG_CONFIG_HOME", root.path().join("user-config"))
            .output()
            .unwrap()
    };
    let confined = run(&["--model", "fixture"]);
    assert!(!confined.status.success());
    assert!(
        !work.join("effect").exists(),
        "failed confinement ran the host payload"
    );

    for flags in [
        &["--allow-host-execution", "--model", "fixture"][..],
        &["--allow-host-execution"],
    ] {
        let host = run(flags);
        assert!(
            host.status.success(),
            "{}",
            String::from_utf8_lossy(&host.stderr)
        );
        let output = String::from_utf8(host.stdout).unwrap();
        assert!(
            output.contains("host_unconfined") && output.contains("fixture done"),
            "{output}"
        );
        assert!(output.contains("\"token_accounting\":\"unavailable\""));
        assert!(output.contains("\"context_limit\":0"));
        assert_eq!(
            fs::read_to_string(work.join("effect")).unwrap(),
            "host effect"
        );
    }
}

#[test]
#[ignore = "requires installed Copilot and Galla executables on an outer Linux host"]
fn copilot_sdk_v4_connects_in_galla_without_inference() {
    use skott::sandbox::{BuildRequest, build_request, execute};

    let runtime = std::env::var("KVIST_TEST_COPILOT_ELF").expect("absolute Copilot ELF path");
    let paths = skott::SandboxPaths {
        runner: std::env::var("KVIST_TEST_GALLA")
            .expect("Galla path")
            .into(),
        backend: "/usr/bin/bwrap".into(),
        limits: SandboxLimits::default(),
    };
    let work = tempfile::tempdir().unwrap();
    let connect = r#"{"jsonrpc":"2.0","id":1,"method":"connect","params":{"supportedTaskKinds":["agent","client","shell"]}}"#;
    fs::write(
        work.path().join("connect.rpc"),
        format!("Content-Length: {}\r\n\r\n{connect}", connect.len()),
    )
    .unwrap();
    // Galla's one-shot mode reserves stdin. Pipe just the SDK handshake into
    // the provider runtime, with private HOME, no inference grant and no login.
    let argv = [
        "/usr/bin/sh".into(),
        "-c".into(),
        r#"cat connect.rpc | "$1" --server --stdio --no-auto-update"#.into(),
        "sdk-connect".into(),
        runtime,
    ];
    let request = build_request(
        &paths,
        &BuildRequest {
            argv: &argv,
            working_directory: work.path(),
            environment: [
                ("COPILOT_OFFLINE".into(), "true".into()),
                (
                    "COPILOT_PROVIDER_BASE_URL".into(),
                    "http://127.0.0.1:9/v1".into(),
                ),
                ("COPILOT_MODEL".into(), "fixture".into()),
            ]
            .into(),
            resources: galla::protocol::Resources {
                wall_time_ms: 10_000,
                max_output_bytes: 16 * 1024,
                ..skott::sandbox::default_resources()
            },
            ..BuildRequest::default()
        },
    )
    .unwrap();
    let result = execute(&paths, &request, &sav::CancellationToken::new()).unwrap();
    assert!(
        !result.failed(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let wire = std::str::from_utf8(&result.stdout).unwrap();
    let (header, body) = wire.split_once("\r\n\r\n").expect("SDK response frame");
    assert_eq!(header, format!("Content-Length: {}", body.len()));
    let reply: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(reply["id"], 1);
    assert_eq!(reply["result"]["ok"], true);
    assert_eq!(reply["result"]["protocolVersion"], 4);
    eprintln!(
        "Offline SDK connect: runtime {}, protocol 4",
        reply["result"]["version"]
    );
}

#[test]
#[ignore = "requires installed Copilot and Galla executables on an outer Linux host"]
fn confined_copilot_edits_and_cancels_with_local_inference() {
    confined_copilot_fixture(false);
}

#[test]
#[ignore = "requires installed Copilot and Galla executables on an outer Linux host"]
fn hosted_copilot_uses_provider_socket_and_keeps_effects_in_galla() {
    confined_copilot_fixture(true);
}

fn confined_copilot_fixture(hosted: bool) {
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
        os::unix::net::UnixListener,
        process::{Command, Stdio},
        time::Instant,
    };

    use serde_json::{Value, json};

    let runtime = std::env::var("KVIST_TEST_COPILOT_ELF").expect("absolute Copilot ELF path");
    let runner = std::env::var("KVIST_TEST_GALLA").expect("absolute Galla executable path");
    let digest = galla::probe::file_sha256(runtime.as_ref()).unwrap();
    let root = tempfile::tempdir().unwrap();
    let work = root.path().join("workspace");
    let logs = root.path().join("logs");
    for path in [&work, &logs] {
        fs::create_dir(path).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    trait Peer: Read + Write {}
    impl<T: Read + Write> Peer for T {}
    enum Listener {
        Local(TcpListener),
        Hosted(UnixListener),
    }
    let runtime_dir = root.path().join("provider-runtime");
    fs::create_dir(&runtime_dir).unwrap();
    fs::set_permissions(&runtime_dir, fs::Permissions::from_mode(0o700)).unwrap();
    let socket_path = runtime_dir.join("skott-copilot.sock");
    let (listener, id, model, route) = if hosted {
        let listener = UnixListener::bind(&socket_path).unwrap();
        fs::set_permissions(&socket_path, fs::Permissions::from_mode(0o600)).unwrap();
        listener.set_nonblocking(true).unwrap();
        fs::write(root.path().join("providers.toml"),
            "schema_version = 1\n[profiles.\"gpt-6.2-sol\".backend]\nkind='external-agent'\nprovider='copilot'\nexecutable='/missing-host-agent'\narguments=['--allow-tool=write']\nmodel='gpt-6.2-sol'\n").unwrap();
        (
            Listener::Hosted(listener),
            "gpt-6.2-sol",
            "gpt-6.2-sol",
            format!(
                "[registry]\npath='providers.toml'\n[hosted_acp.copilot]\nexecutable={runtime:?}\nsha256={digest:?}"
            ),
        )
    } else {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        (
            Listener::Local(listener),
            "copilot-local",
            "fixture",
            format!(
                "[[models]]\nid='local'\nprovider='llama-server'\nmodel='fixture'\nbase_url='http://{address}'\n\
             [external_acp.copilot-local]\nexecutable={runtime:?}\nsha256={digest:?}\ninference_model='local'\n\
             arguments=['--acp','--disable-builtin-mcps','--disable-client-telemetry','--allow-tool=write']"
            ),
        )
    };
    let config = root.path().join("skott.toml");
    fs::write(
        &config,
        format!("schema_version=1\ndefault_provider='llama-server'\n[sandbox]\nrunner={runner:?}\nbackend='/usr/bin/bwrap'\n{route}\n")
    ).unwrap();
    let start = || {
        Command::new(env!("CARGO_BIN_EXE_skott"))
            .current_dir(root.path())
            .env("HOME", root.path())
            .env("XDG_CONFIG_HOME", root.path().join("user-config"))
            .env("XDG_RUNTIME_DIR", &runtime_dir)
            .args(["--headless", "--json", "--config"])
            .arg(&config)
            .args([
                "--model",
                id,
                "--max-results",
                "1",
                "--max-run-secs",
                "20",
                "--cwd",
            ])
            .arg(&work)
            .arg("--log-dir")
            .arg(&logs)
            .arg("Private fixture prompt")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    };
    let receive = |child: &mut std::process::Child| {
        let until = Instant::now() + Duration::from_secs(22);
        let mut socket = loop {
            let socket = match &listener {
                Listener::Local(listener) => listener.accept().and_then(|(socket, _)| {
                    socket.set_read_timeout(Some(Duration::from_secs(3)))?;
                    Ok(Box::new(socket) as Box<dyn Peer>)
                }),
                Listener::Hosted(listener) => listener.accept().and_then(|(socket, _)| {
                    socket.set_read_timeout(Some(Duration::from_secs(3)))?;
                    Ok(Box::new(socket) as Box<dyn Peer>)
                }),
            };
            if let Ok(socket) = socket {
                break socket;
            }
            if child.try_wait().unwrap().is_some() || Instant::now() >= until {
                let mut diagnostic = String::new();
                child
                    .stderr
                    .take()
                    .unwrap()
                    .read_to_string(&mut diagnostic)
                    .unwrap();
                child
                    .stdout
                    .take()
                    .unwrap()
                    .read_to_string(&mut diagnostic)
                    .unwrap();
                panic!("inference adapter never reached: {diagnostic}");
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let mut reader = BufReader::new(&mut socket);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line, "POST /v1/chat/completions HTTP/1.1\r\n");
        let mut length = None;
        loop {
            line.clear();
            assert_ne!(reader.read_line(&mut line).unwrap(), 0);
            if line == "\r\n" {
                break;
            }
            assert!(!line.to_ascii_lowercase().starts_with("authorization:"));
            if let Some(size) = line.strip_prefix("Content-Length: ") {
                length = Some(size.trim().parse::<usize>().unwrap());
            }
        }
        let mut payload = vec![0; length.unwrap()];
        reader.read_exact(&mut payload).unwrap();
        let payload: Value = serde_json::from_slice(&payload).unwrap();
        assert_eq!(payload["model"], model);
        assert!(payload["max_tokens"].as_u64().unwrap() <= 4096);
        assert!(payload.to_string().contains("Private fixture prompt"));
        (socket, payload)
    };
    let respond = |mut socket: Box<dyn Peer>, delta: Value, finish: &str, model: &str| {
        let mut response = String::new();
        for (delta, reason) in [(delta, Value::Null), (json!({}), json!(finish))] {
            let chunk = json!({
                "id":"chatcmpl-fixture","object":"chat.completion.chunk","created":1,"model":model,
                "choices":[{"index":0,"delta":delta,"finish_reason":reason}]
            });
            response.push_str(&format!("data: {chunk}\n\n"));
        }
        response.push_str("data: [DONE]\n\n");
        write!(
            socket,
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
            response.len()
        )
        .unwrap();
    };
    let mut child = start();
    let (socket, payload) = receive(&mut child);
    let tools = payload["tools"].as_array().unwrap();
    let edit = if hosted {
        assert!(
            tools
                .iter()
                .any(|tool| tool["custom"]["name"] == "apply_patch")
        );
        json!({"index":0,"id":"fixture-edit","type":"custom","custom":{
            "name":"apply_patch","input":"*** Begin Patch\n*** Add File: result.txt\n+Private fixture edit\n*** End Patch"
        }})
    } else {
        assert!(
            tools
                .iter()
                .any(|tool| tool["function"]["name"] == "create")
        );
        json!({"index":0,"id":"fixture-edit","type":"function",
            "function":{"name":"create","arguments":json!({
                "path":"/workspace/result.txt","file_text":"Private fixture edit\n"
            }).to_string()}})
    };
    respond(
        socket,
        json!({"role":"assistant","tool_calls":[edit]}),
        "tool_calls",
        model,
    );
    let (socket, payload) = receive(&mut child);
    assert!(
        payload["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|message| {
                message["role"] == "tool" && message["tool_call_id"] == "fixture-edit"
            })
    );
    respond(
        socket,
        json!({"role":"assistant","content":"Private fixture reply"}),
        "stop",
        model,
    );
    let result = child.wait_with_output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let events = String::from_utf8(result.stdout).unwrap();
    assert!(events.contains("run_summary"));
    assert!(events.contains("sandboxed_workspace"));
    assert!(events.contains(if hosted {
        "Hosted copilot model (provider relay): gpt-6.2-sol"
    } else {
        "Local inference model: fixture"
    }));
    assert!(events.contains("Private fixture reply"));
    assert_eq!(
        fs::read_to_string(work.join("result.txt")).unwrap(),
        "Private fixture edit\n"
    );
    let journal =
        fs::read_to_string(fs::read_dir(&logs).unwrap().next().unwrap().unwrap().path()).unwrap();
    assert!(!journal.contains("Private fixture"));
    assert!(journal.contains("acp_tool_call"));
    assert!(journal.contains(if hosted {
        "\"hosted_model\":\"gpt-6.2-sol\""
    } else {
        "\"local_inference_model\":\"fixture\""
    }));
    let mut child = start();
    let (socket, _) = receive(&mut child);
    nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(i32::try_from(child.id()).unwrap()),
        nix::sys::signal::Signal::SIGINT,
    )
    .unwrap();
    let result = child.wait_with_output().unwrap();
    assert_eq!(
        result.status.code(),
        Some(130),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    drop(socket);
    assert!(fs::read_dir(&logs).unwrap().any(|entry| {
        fs::read_to_string(entry.unwrap().path())
            .unwrap()
            .contains("\"cancelled\"")
    }));

    if hosted {
        let mut child = start();
        let (socket, _) = receive(&mut child);
        respond(
            socket,
            json!({"role":"assistant","content":"wrong model answer"}),
            "stop",
            "wrong-model",
        );
        let result = child.wait_with_output().unwrap();
        assert!(!result.status.success());
        assert!(
            String::from_utf8_lossy(&result.stderr)
                .contains("does not identify the selected model")
        );
        assert!(!String::from_utf8_lossy(&result.stdout).contains("wrong model answer"));
    }
    let endpoint = match &listener {
        Listener::Local(listener) => format!(
            "connect to local inference server `{}` failed",
            listener.local_addr().unwrap()
        ),
        Listener::Hosted(_) => {
            "copilot inference adapter ($XDG_RUNTIME_DIR/skott-copilot.sock)".into()
        }
    };
    drop(listener);
    let started = Instant::now();
    let result = start().wait_with_output().unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "waited for ACP retries after the relay closed"
    );
    let error = String::from_utf8_lossy(&result.stderr);
    let events = String::from_utf8_lossy(&result.stdout);
    assert!(!result.status.success(), "{events}");
    assert!(
        error.contains(&endpoint) && error.contains("Connection refused"),
        "{error}"
    );
    assert!(events.contains("sandboxed_workspace"), "{events}");
    assert!(!events.contains("host_unconfined"), "{events}");
}
