use sav::observation::JournalFollower;
use sav::registry::{Backend, ExternalAgent, ExternalProvider, Profile, ResolvedProfile};
use skott::external::{ExternalRequest, start};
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
fn shared_copilot_edits_and_cancels_in_galla_with_local_inference() {
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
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
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let config = root.path().join("skott.toml");
    fs::write(
        root.path().join("providers.toml"),
        "schema_version = 1\n[profiles.\"gpt-6.2-sol\".backend]\n\
         kind = 'external-agent'\nprovider = 'copilot'\n\
         executable = '/missing-host-launcher'\nmodel = 'gpt-6.2-sol'\n",
    )
    .unwrap();
    fs::write(
            &config,
            format!(
                "schema_version = 1\ndefault_provider = \"llama-server\"\n\
                 [[models]]\nid = \"local\"\nprovider = \"llama-server\"\nmodel = \"fixture\"\n\
                 base_url = \"http://{}\"\n[registry]\npath = 'providers.toml'\nprofiles = ['gpt-6.2-sol']\n\
                 [sandbox]\nrunner = {runner:?}\nbackend = \"/usr/bin/bwrap\"\n\
                 [external_acp.\"gpt-6.2-sol\"]\nexecutable = {runtime:?}\nsha256 = {digest:?}\ninference_model = \"local\"\n\
                 arguments = [\"--acp\", \"--disable-builtin-mcps\", \"--disable-client-telemetry\", \"--allow-tool=write\"]\n",
                listener.local_addr().unwrap()
            ),
        )
        .unwrap();
    let start = || {
        Command::new(env!("CARGO_BIN_EXE_skott"))
            .current_dir(root.path())
            .env("HOME", root.path())
            .env("XDG_CONFIG_HOME", root.path().join("user-config"))
            .args(["--headless", "--json", "--config"])
            .arg(&config)
            .args([
                "--model",
                "gpt-6.2-sol",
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
            if let Ok((socket, _)) = listener.accept() {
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
                panic!("local inference never reached: {diagnostic}");
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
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
        assert_eq!(payload["model"], "fixture");
        assert!(payload["max_tokens"].as_u64().unwrap() <= 4096);
        assert!(payload.to_string().contains("Private fixture prompt"));
        (socket, payload)
    };
    let respond = |mut socket: std::net::TcpStream, delta: Value, finish: &str| {
        let mut response = String::new();
        for (delta, reason) in [(delta, Value::Null), (json!({}), json!(finish))] {
            let chunk = json!({
                "id":"chatcmpl-fixture","object":"chat.completion.chunk","created":1,"model":"fixture",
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
    assert!(
        tools
            .iter()
            .any(|tool| tool["function"]["name"] == "create"),
        "Copilot did not advertise create; advertised names: {:?}",
        tools
            .iter()
            .map(|tool| &tool["function"]["name"])
            .collect::<Vec<_>>()
    );
    respond(
        socket,
        json!({
            "role":"assistant","tool_calls":[{
                "index":0,"id":"fixture-edit","type":"function",
                "function":{"name":"create","arguments":json!({
                    "path":"/workspace/result.txt","file_text":"Private fixture edit\n"
                }).to_string()}
            }]
        }),
        "tool_calls",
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
    assert!(events.contains("Local inference model: fixture"));
    assert!(events.contains("Private fixture reply"));
    assert_eq!(
        fs::read_to_string(work.join("result.txt")).unwrap(),
        "Private fixture edit\n"
    );
    let journal =
        fs::read_to_string(fs::read_dir(&logs).unwrap().next().unwrap().unwrap().path()).unwrap();
    assert!(!journal.contains("Private fixture"));
    assert!(journal.contains("acp_tool_call"));
    assert!(journal.contains("\"local_inference_model\":\"fixture\""));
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

    let address = listener.local_addr().unwrap();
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
        error.contains(&format!(
            "connect to local inference server `{address}` failed"
        )) && error.contains("Connection refused"),
        "{error}"
    );
    assert!(events.contains("sandboxed_workspace"), "{events}");
    assert!(!events.contains("host_unconfined"), "{events}");
}
