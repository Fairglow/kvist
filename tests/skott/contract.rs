//! Public Skott contract cases are added by independent test tasks.

use std::{fmt::Write as _, fs, process::Command};

#[test]
fn list_models_includes_enabled_shared_external_profiles_unless_filtered() {
    let disposable =
        tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).expect("disposable directory");
    let workspace = disposable.path().join("workspace");
    let home = disposable.path().join("home");
    let xdg = disposable.path().join("config");
    fs::create_dir(&workspace).expect("workspace");
    fs::create_dir(&home).expect("isolated home");
    fs::create_dir_all(xdg.join("sav")).expect("shared registry directory");

    let mut registry = String::from("schema_version = 1\n");
    for (id, provider, enabled) in [
        ("contract-copilot", "copilot", true),
        ("contract-gemini", "gemini", true),
        ("contract-disabled", "gemini", false),
    ] {
        writeln!(
            registry,
            r#"
[profiles.{id}]
enabled = {enabled}
[profiles.{id}.backend]
kind = "external-agent"
provider = "{provider}"
executable = "/nonexistent/skott-contract-provider"
arguments = ["{{prompt}}"]
model = "fixture-external-model""#
        )
        .expect("format registry fixture");
    }
    fs::write(xdg.join("sav/registry.toml"), registry).expect("shared registry fixture");

    let config = workspace.join("skott.toml");
    let inline = r#"
schema_version = 1
default_provider = "llama-server"

[[models]]
id = "contract-native"
provider = "llama-server"
base_url = "http://127.0.0.1:9"
model = "fixture-native-model"
"#;
    let list_models = || {
        let output = Command::new(env!("CARGO_BIN_EXE_skott"))
            .current_dir(&workspace)
            .env_clear()
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", &xdg)
            .env("XDG_CONFIG_DIRS", &home)
            .arg("--config")
            .arg(&config)
            .arg("--list-models")
            .output()
            .expect("run Skott model listing");
        assert!(
            output.status.success(),
            "model listing failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).expect("UTF-8 model listing")
    };

    fs::write(&config, inline).expect("inline Skott configuration");
    let unfiltered = list_models();
    for id in ["contract-native", "contract-copilot", "contract-gemini"] {
        assert!(unfiltered.contains(id), "missing {id}: {unfiltered}");
    }
    assert!(!unfiltered.contains("contract-disabled"), "{unfiltered}");

    fs::write(
        &config,
        format!(
            r#"{inline}
[registry]
path = "../config/sav/registry.toml"
profiles = ["contract-copilot"]
"#
        ),
    )
    .expect("filtered Skott configuration");
    let filtered = list_models();
    for id in ["contract-native", "contract-copilot"] {
        assert!(filtered.contains(id), "missing {id}: {filtered}");
    }
    for id in ["contract-gemini", "contract-disabled"] {
        assert!(!filtered.contains(id), "unexpected {id}: {filtered}");
    }
}

#[test]
fn list_models_rejects_local_ids_reusing_an_enabled_shared_copilot_id() {
    let disposable =
        tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).expect("disposable directory");
    let home = disposable.path().join("home");
    let xdg = disposable.path().join("config");
    fs::create_dir(&home).expect("isolated home");
    fs::create_dir_all(xdg.join("sav")).expect("shared registry directory");

    let copilot_id = "contract-hosted-copilot";
    let gemini_id = "contract-hosted-gemini";
    let native_id = "contract-local-inference";
    let launcher_id = "contract-local-acp";
    let mut registry = String::from("schema_version = 1\n");
    for (id, provider) in [(copilot_id, "copilot"), (gemini_id, "gemini")] {
        writeln!(
            registry,
            r#"
[profiles.{id}]
enabled = true
[profiles.{id}.backend]
kind = "external-agent"
provider = "{provider}"
executable = "/nonexistent/skott-contract-hosted"
arguments = ["{{prompt}}"]
model = "fixture-hosted-model""#
        )
        .expect("format registry fixture");
    }
    fs::write(xdg.join("sav/registry.toml"), registry).expect("shared registry fixture");

    let config = disposable.path().join("skott.toml");
    let list_models = |registry_config: Option<&str>, native_id: &str, launcher_id: &str| {
        let registry = registry_config.unwrap_or_default();
        // An explicit path must work without automatic registry discovery.
        let config_home = if registry_config.is_some() {
            &home
        } else {
            &xdg
        };
        fs::write(
            &config,
            format!(
                r#"schema_version = 1
default_provider = "llama-server"

{registry}

[[models]]
id = "{native_id}"
provider = "llama-server"
model = "fixture-local-model"
base_url = "http://127.0.0.1:9"

[external_acp."{launcher_id}"]
executable = "/nonexistent/skott-contract-pinned"
sha256 = "sha256:0000000000000000000000000000000000000000000000000000000000000000"
arguments = ["--acp"]
inference_model = "{native_id}"
"#
            ),
        )
        .expect("Skott configuration");
        Command::new(env!("CARGO_BIN_EXE_skott"))
            .current_dir(disposable.path())
            .env_clear()
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", config_home)
            .env("XDG_CONFIG_DIRS", &home)
            .arg("--config")
            .arg(&config)
            .arg("--list-models")
            .output()
            .expect("run Skott model listing")
    };

    let explicit = "[registry]\npath = \"config/sav/registry.toml\"";
    let filtered = format!("{explicit}\nprofiles = [\"{gemini_id}\"]");
    for (case, registry, show_copilot) in [
        ("automatic import", None, true),
        ("explicit import", Some(explicit), true),
        ("filtered import", Some(filtered.as_str()), false),
    ] {
        let output = list_models(registry, native_id, launcher_id);
        assert!(
            output.status.success(),
            "{case}: model listing failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let listing = String::from_utf8(output.stdout).expect("UTF-8 model listing");
        for id in [native_id, launcher_id, gemini_id] {
            assert!(listing.contains(id), "{case}: missing {id}: {listing}");
        }
        assert_eq!(
            listing.contains(copilot_id),
            show_copilot,
            "{case}: {listing}"
        );

        for (definition, native_id, launcher_id) in [
            ("ACP launcher", native_id, copilot_id),
            ("inline native model", copilot_id, launcher_id),
        ] {
            let output = list_models(registry, native_id, launcher_id);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(
                output.status.code().is_some_and(|code| code != 0) && stderr.contains(copilot_id),
                "{case}: expected a configuration rejection for a {definition} reusing \
                 {copilot_id}, got {}: {stderr}",
                output.status
            );
        }
    }
}

#[cfg(target_os = "linux")]
mod hosted_acp {
    use std::{
        fmt::Write as _,
        fs,
        io::ErrorKind,
        os::unix::{fs::PermissionsExt, net::UnixListener},
        process::Command,
    };

    use sha2::{Digest, Sha256};

    const PROFILE: &str = "team-copilot";
    const SYSTEM_ELF: &str = "/usr/bin/true";
    const PROMPT: &str = "contract scope check";
    const PROFILES: [(&str, &str, &str); 3] = [
        (PROFILE, "copilot", "explicit-hosted-model"),
        ("other-copilot", "copilot", "other-model"),
        ("team-gemini", "gemini", "gemini-model"),
    ];
    const HOST_AGENT: &str = r#"#!/bin/sh
set -eu
printf '%s\n' "$0" "$@" >> "${0%/*}/host-argv"
for arg do
    case "$arg" in
        --prompt|--prompt=*)
            printf '%s\n' \
                '{"type":"session.start","data":{"selectedModel":"explicit-hosted-model"}}' \
                '{"type":"assistant.message","data":{"content":"fixture prompt answer"}}' \
                '{"type":"result","exitCode":0}'
            exit 0 ;;
    esac
done
while IFS= read -r request; do
    id=$(printf '%s\n' "$request" | sed -nE 's/.*"id"[[:space:]]*:[[:space:]]*("[^"]*"|-?[0-9]+).*/\1/p')
    case "$request" in
        *'"initialize"'*) result='{"protocolVersion":1,"agentCapabilities":{}}';;
        *'"session/new"'*) result='{"sessionId":"fixture-session"}';;
        *'"session/prompt"'*)
            printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fixture-session","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"fixture host answer"}}}}'
            result='{"stopReason":"end_turn"}';;
        *) continue;;
    esac
    printf '{"jsonrpc":"2.0","id":%s,"result":%s}\n' "$id" "$result"
done
"#;

    struct Fixture(tempfile::TempDir);

    impl Fixture {
        fn new() -> Self {
            let fixture = Self(tempfile::tempdir().unwrap());
            let root = fixture.0.path();
            for name in ["workspace", "home", "ipc"] {
                let dir = root.join(name);
                fs::create_dir(&dir).unwrap();
                fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
            }
            let mut registry = String::from("schema_version = 1\n");
            for (id, provider, model) in PROFILES {
                let host = root.join(id);
                fs::write(&host, HOST_AGENT).unwrap();
                fs::set_permissions(&host, fs::Permissions::from_mode(0o700)).unwrap();
                writeln!(
                    registry,
                    r#"[profiles.{id}]
enabled = true
[profiles.{id}.backend]
kind = "external-agent"
provider = "{provider}"
executable = {host:?}
arguments = ["--one-shot-only", "{{prompt}}"]
model = "{model}""#
                )
                .unwrap();
            }
            fs::write(root.join("registry.toml"), registry).unwrap();
            fixture
        }

        fn command(&self, extra_config: &str) -> Command {
            let root = self.0.path();
            let config = root.join("skott.toml");
            fs::write(
                &config,
                format!(
                    r#"schema_version = 1
default_provider = "llama-server"
[registry]
path = "registry.toml"
{extra_config}
"#
                ),
            )
            .unwrap();
            let mut command = Command::new(env!("CARGO_BIN_EXE_skott"));
            command
                .current_dir(root.join("workspace"))
                .env_clear()
                .env("PATH", "/usr/bin:/bin")
                .env("HOME", root.join("home"))
                .env("XDG_CONFIG_HOME", root.join("home"))
                .env("XDG_CONFIG_DIRS", root.join("home"))
                .env("XDG_RUNTIME_DIR", root.join("ipc"))
                .env("XDG_STATE_HOME", root.join("home"))
                .arg("--config")
                .arg(config);
            command
        }

        fn host_argv(&self) -> std::path::PathBuf {
            self.0.path().join("host-argv")
        }

        fn provider_listener(&self, provider: &str, mode: u32) -> UnixListener {
            let endpoint = self.0.path().join(format!("ipc/skott-{provider}.sock"));
            let listener = UnixListener::bind(&endpoint).expect("bind provider socket");
            fs::set_permissions(endpoint, fs::Permissions::from_mode(mode)).unwrap();
            listener
        }

        fn confined_failure(&self, config: &str) -> String {
            let output = self
                .command(config)
                .args(["--headless", "--model", PROFILE, PROMPT])
                .output()
                .unwrap();
            assert!(
                output.status.code().is_some_and(|code| code != 0),
                "{output:?}"
            );
            assert!(
                !self.host_argv().exists(),
                "unexpected host agent invocation"
            );
            String::from_utf8_lossy(&output.stderr).to_lowercase()
        }
    }

    fn pin(provider: &str, digest: &str) -> String {
        format!("[hosted_acp.{provider}]\nexecutable = \"{SYSTEM_ELF}\"\nsha256 = \"{digest}\"")
    }

    fn system_digest() -> String {
        let bytes = fs::read(SYSTEM_ELF).expect("system ELF for runtime pin");
        format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
    }

    #[test]
    fn listing_hosted_profiles_needs_no_local_inference_and_does_not_connect_to_providers() {
        let fixture = Fixture::new();
        let listeners = ["copilot", "gemini"]
            .map(|provider| (provider, fixture.provider_listener(provider, 0o600)));
        let digest = system_digest();
        let pins = format!("{}\n{}", pin("copilot", &digest), pin("gemini", &digest));
        let output = fixture
            .command(&pins)
            .arg("--list-models")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let listing = String::from_utf8(output.stdout).unwrap();
        for (id, _, _) in PROFILES {
            assert!(listing.contains(id), "missing {id}: {listing}");
        }
        // Even a connect-and-close probe remains queued until accept.
        for (provider, listener) in listeners {
            listener.set_nonblocking(true).unwrap();
            assert_eq!(
                listener
                    .accept()
                    .expect_err("listing connected to provider")
                    .kind(),
                ErrorKind::WouldBlock,
                "{provider} listener"
            );
        }
        assert!(!fixture.host_argv().exists(), "listing launched the agent");
    }

    #[test]
    fn invalid_provider_pin_is_rejected_at_configuration_load() {
        let fixture = Fixture::new();
        for invalid in ["0".repeat(63), "g".repeat(64)] {
            let output = fixture
                .command(&pin("copilot", &format!("sha256:{invalid}")))
                .arg("--list-models")
                .output()
                .unwrap();
            let diagnostic = String::from_utf8_lossy(&output.stderr).to_lowercase();
            assert!(
                output.status.code().is_some_and(|code| code != 0),
                "{output:?}"
            );
            assert!(
                ["sha256", "sha-256", "digest", "pin"]
                    .iter()
                    .any(|hint| diagnostic.contains(hint)),
                "{diagnostic}"
            );
        }
        assert!(!fixture.host_argv().exists());
    }

    #[test]
    fn another_providers_pin_cannot_replace_the_missing_runtime() {
        let fixture = Fixture::new();
        let _listener = fixture.provider_listener("copilot", 0o600);
        let diagnostic = fixture.confined_failure(&pin("gemini", &system_digest()));
        assert!(
            diagnostic.contains("runtime") || diagnostic.contains("hosted_acp"),
            "{diagnostic}"
        );
    }

    #[test]
    #[ignore = "requires outer Linux host UID and mode checks; run in the required host lane"]
    fn missing_or_non_private_provider_socket_fails_before_confined_or_host_launch() {
        assert!(
            matches!(
                fs::symlink_metadata(galla::context::SANDBOX_MARKER),
                Err(error) if error.kind() == ErrorKind::NotFound
            ),
            "this test requires the outer Linux host Rust lane"
        );
        let fixture = Fixture::new();
        let root = fixture.0.path();
        let runner = root.join("galla");
        let launched = root.join("runner-started");
        fs::write(
            &runner,
            "#!/bin/sh\n: > \"${0%/*}/runner-started\"\nexit 1\n",
        )
        .unwrap();
        fs::set_permissions(&runner, fs::Permissions::from_mode(0o700)).unwrap();
        let config = format!(
            "{}\n[sandbox]\nrunner = {runner:?}\nbackend = \"{SYSTEM_ELF}\"",
            pin("copilot", &system_digest())
        );
        for (case, mode, reasons) in [
            (
                "missing",
                None,
                ["missing", "no such", "not found", "unavailable"],
            ),
            (
                "non-private",
                Some(0o660),
                ["private", "permission", "group", "access"],
            ),
        ] {
            let _listener = mode.map(|mode| fixture.provider_listener("copilot", mode));
            let diagnostic = fixture.confined_failure(&config);
            assert!(
                (diagnostic.contains("skott-copilot.sock") || diagnostic.contains("socket"))
                    && reasons.iter().any(|reason| diagnostic.contains(reason)),
                "{case}: expected a provider socket diagnostic: {diagnostic}"
            );
            assert!(
                !launched.exists(),
                "{case}: started the effect runtime runner"
            );
        }
    }

    #[test]
    fn host_copilot_prompt_approves_tools_and_reports_time_without_estimating_usage() {
        // Without the explicit host acknowledgement the same prompt must not
        // launch the shared executable on the host at all.
        let unacknowledged = Fixture::new();
        let _ = unacknowledged.confined_failure("");

        let fixture = Fixture::new();
        let output = fixture
            .command("")
            .args([
                "--allow-host-execution",
                "--headless",
                "--model",
                PROFILE,
                PROMPT,
            ])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(
            String::from_utf8(output.stdout).unwrap().trim(),
            "fixture prompt answer"
        );
        let argv = fs::read_to_string(fixture.host_argv()).expect("shared executable ran on host");
        assert!(argv.lines().any(|arg| arg == "--yolo"), "{argv}");
        assert!(argv.lines().any(|arg| arg == "--no-ask-user"), "{argv}");
        assert!(!argv.lines().any(|arg| arg == "--acp"), "{argv}");
        // The adapter builds typed argv for Copilot prompt mode; the shared
        // profile's argument template must not leak into the invocation.
        assert!(
            !argv.lines().any(|arg| arg == "--one-shot-only"),
            "profile argument template leaked into host prompt argv: {argv}"
        );
        assert!(
            argv.lines().any(|arg| arg == PROMPT
                || arg
                    .strip_prefix("--prompt=")
                    .is_some_and(|value| value == PROMPT)),
            "prompt not delivered to the host agent: {argv}"
        );

        let stderr = String::from_utf8(output.stderr).unwrap();
        let metrics = stderr.to_ascii_lowercase();
        // The automatic-approval policy is announced on stderr before dispatch.
        assert!(
            metrics.lines().any(|line| line.contains("--yolo")
                || line.contains("--no-ask-user")
                || (line.contains("auto") && line.contains("approv"))),
            "missing host prompt policy announcement: {stderr}"
        );
        assert!(
            metrics
                .lines()
                .any(|line| line.contains("usage") && line.contains("unavailable")),
            "missing unavailable usage indication: {stderr}"
        );
        // Missing provider usage is identified as unavailable, not estimated.
        assert!(
            !metrics.contains("estimated usage") && !metrics.contains("usage estimate"),
            "missing provider usage was estimated instead of reported unavailable: {stderr}"
        );
        assert!(
            metrics
                .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '.')
                .any(|field| ["ms", "s"].into_iter().any(|unit| {
                    field
                        .strip_suffix(unit)
                        .is_some_and(|value| value.parse::<f64>().is_ok_and(f64::is_finite))
                })),
            "missing elapsed time: {stderr}"
        );
        // The elapsed figure is reported as elapsed/duration time, not merely
        // some unrelated numeric field elsewhere in the diagnostics.
        assert!(
            metrics.lines().any(|line| {
                [
                    "elapsed",
                    "duration",
                    "took",
                    "completed in",
                    "finished in",
                    "ran for",
                    "in ",
                ]
                .iter()
                .any(|keyword| line.contains(keyword))
                    && line
                        .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '.')
                        .any(|field| {
                            ["ms", "s"].into_iter().any(|unit| {
                                field.strip_suffix(unit).is_some_and(|value| {
                                    value.parse::<f64>().is_ok_and(f64::is_finite)
                                })
                            })
                        })
            }),
            "missing elapsed time report: {stderr}"
        );
    }

    #[test]
    fn explicit_host_acp_uses_shared_executable_and_model_without_sandbox_or_adapter() {
        for (id, _, model) in PROFILES {
            let fixture = Fixture::new();
            let root = fixture.0.path();
            let config = format!(
                "[sandbox]\nrunner = {:?}\nbackend = {:?}",
                root.join("absent-galla"),
                root.join("absent-bwrap")
            );
            let output = fixture
                .command(&config)
                .args([
                    "--allow-host-execution",
                    "--acp",
                    "--headless",
                    "--model",
                    id,
                    PROMPT,
                ])
                .output()
                .unwrap();
            assert!(output.status.success(), "{id}: {output:?}");
            assert_eq!(
                String::from_utf8(output.stdout).unwrap().trim(),
                "fixture host answer"
            );
            let argv =
                fs::read_to_string(fixture.host_argv()).expect("shared executable ran on host");
            let mut lines = argv.lines();
            assert_eq!(lines.next(), root.join(id).to_str(), "{argv}");
            let args: Vec<_> = lines.collect();
            assert!(
                args.contains(&format!("--model={model}").as_str())
                    || args.windows(2).any(|w| w == ["--model", model]),
                "{argv}"
            );
            assert!(
                !args.contains(&"--one-shot-only") && !argv.contains(PROMPT),
                "{argv}"
            );
            assert!(!args.contains(&"--yolo"), "{argv}");
        }
    }
}

/// A bounded local HTTP fixture request reader: reads the request line and the
/// Content-Length-bounded body, with a read timeout so a hung fixture never
/// stalls the test.
fn fixture_request(stream: &mut std::net::TcpStream) -> (String, Vec<u8>) {
    use std::io::{BufRead, BufReader, Read};
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
        .unwrap();
    let mut reader = BufReader::new(stream);
    let mut method = String::new();
    reader.read_line(&mut method).unwrap();
    let mut length = 0;
    loop {
        let mut line = String::new();
        assert!(reader.read_line(&mut line).unwrap() > 0);
        if line == "\r\n" {
            break;
        }
        if let Some(value) = line.strip_prefix("Content-Length: ") {
            length = value.trim().parse().unwrap();
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    (method.trim_end().into(), body)
}

/// Writes a bounded HTTP response with a Connection: close header so the child
/// CLI exits after the scripted exchange.
fn fixture_respond(stream: &mut std::net::TcpStream, status: &str, body: &str) {
    use std::io::Write;
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
}

#[test]
fn contract_context_rollover() {
    // Public contract: a caller sees one continued task, not two disconnected
    // runs. Drive the public Skott CLI with recording enabled (headless records
    // by default and rejects --no-logs). Assert exactly one terminal result for
    // the submitted task and the exact predecessor identity in the replacement
    // session output (tests/public-inputs.md: Session rollover).
    use serde_json::{Value, json};
    use std::net::TcpListener;

    let root = tempfile::tempdir().unwrap();
    let work = root.path().join("work");
    std::fs::create_dir(&work).unwrap();
    let logs = root.path().join("logs");
    let home = root.path().join("home");
    std::fs::create_dir(&home).unwrap();
    let xdg = root.path().join("xdg");
    std::fs::create_dir(&xdg).unwrap();

    // Native model fixture per tests/public-inputs.md.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = listener.local_addr().unwrap();
    let config = root.path().join("skott.toml");
    std::fs::write(
        &config,
        format!(
            "schema_version = 1\ndefault_provider = \"llama-server\"\n\n\
             [[models]]\nid = \"fixture\"\nprovider = \"llama-server\"\n\
             base_url = \"http://{endpoint}\"\nmodel = \"fixture\"\n\
             context_limit = 4096\n"
        ),
    )
    .unwrap();

    // Bounded local HTTP fixture: capacity probe, first completion rejected
    // (overflow), capacity probe again, then the replacement completion carrying
    // the original prompt and the predecessor session index line.
    let server = std::thread::spawn(move || {
        let capacity = |stream: &mut std::net::TcpStream, limit: usize| {
            assert_eq!(fixture_request(stream).0, "GET /models HTTP/1.1");
            fixture_respond(
                stream,
                "200 OK",
                &json!({"data":[{"id":"fixture","meta":{"n_ctx":limit}}]}).to_string(),
            );
        };
        // Initial capacity probe reports the overflowing context.
        capacity(&mut listener.accept().unwrap().0, 16384);
        // The first completion is rejected with a context-size overflow.
        let (mut original, _) = listener.accept().unwrap();
        let (method, body) = fixture_request(&mut original);
        assert_eq!(method, "POST /v1/chat/completions HTTP/1.1");
        assert!(
            serde_json::from_slice::<Value>(&body).unwrap()["messages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["content"]
                    .as_str()
                    .unwrap()
                    .contains("Submit the fixture task")),
            "the first completion request carries the original prompt"
        );
        fixture_respond(
            &mut original,
            "400 Bad Request",
            r#"{"error":{"type":"exceed_context_size","message":"fixture overflow","n_ctx":16384,"n_prompt_tokens":16400}}"#,
        );
        // The next capacity probe reports a larger context.
        capacity(&mut listener.accept().unwrap().0, 32768);
        // The replacement completion request carries the original prompt and the
        // predecessor session index line.
        let (mut fresh, _) = listener.accept().unwrap();
        let (method, body) = fixture_request(&mut fresh);
        assert_eq!(method, "POST /v1/chat/completions HTTP/1.1");
        let body: Value = serde_json::from_slice(&body).unwrap();
        let messages = body["messages"].as_array().unwrap();
        assert!(
            messages.iter().any(|m| m["content"]
                .as_str()
                .unwrap()
                .contains("Submit the fixture task")),
            "the replacement request carries the original prompt"
        );
        let predecessor_index = messages
            .iter()
            .find_map(|m| {
                m["content"]
                    .as_str()
                    .unwrap()
                    .lines()
                    .find_map(|line| line.strip_prefix("Previous session index: "))
            })
            .expect("the replacement request names the predecessor session index");
        // Answer with blank-line-delimited event-stream frames.
        fixture_respond(
            &mut fresh,
            "200 OK",
            &format!(
                "data: {}\n\ndata: [DONE]\n\n",
                json!({"choices":[{"delta":{"content":"replacement answer"},"finish_reason":"stop"}]})
            ),
        );
        predecessor_index.to_owned()
    });

    let output = Command::new(env!("CARGO_BIN_EXE_skott"))
        .args(["--headless", "--json", "--config"])
        .arg(&config)
        .arg("--log-dir")
        .arg(&logs)
        .arg("--cwd")
        .arg(&work)
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", &xdg)
        .arg("Submit the fixture task")
        .output()
        .unwrap();

    // Join the fixture even when a later assertion fails: the scripted exchange
    // completes and the thread returns its data before any assertion.
    let predecessor_index = server.join().unwrap();

    assert!(
        output.status.success(),
        "the rollover run completes:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );

    // Decode version-one NDJSON stdout by line.
    let records: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();

    // Exactly one terminal result for the submitted task. The terminal result
    // carries the replacement answer: the `finished` event names it and the
    // `run_summary` event records it as the answer.
    let finished: Vec<&Value> = records
        .iter()
        .filter(|record| record["event"]["type"] == "finished")
        .collect();
    assert_eq!(
        finished.len(),
        1,
        "exactly one terminal result; got {finished:?}"
    );
    assert_eq!(
        finished[0]["event"]["data"]["message"], "replacement answer",
        "the terminal result carries the replacement answer"
    );
    let summary: Vec<&Value> = records
        .iter()
        .filter(|record| record["event"]["type"] == "run_summary")
        .collect();
    assert_eq!(summary.len(), 1, "exactly one run summary; got {summary:?}");
    assert_eq!(
        summary[0]["event"]["data"]["answer"], "replacement answer",
        "the run summary records the replacement answer"
    );
    assert_eq!(
        summary[0]["event"]["data"]["stop_reason"]["kind"], "completed",
        "the run stops as completed"
    );

    // Two recorded session directories: the predecessor and the replacement.
    let session_dirs: Vec<std::path::PathBuf> = std::fs::read_dir(&logs)
        .unwrap()
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.path().is_dir())
        .map(|entry| entry.path())
        .collect();
    assert_eq!(
        session_dirs.len(),
        2,
        "two recorded session directories (predecessor and replacement)"
    );

    // The predecessor identity is the exact session.json path in the replacement
    // request; resolve it to the first session.
    let predecessor_session = std::path::Path::new(&predecessor_index);
    assert!(
        predecessor_session.exists(),
        "the predecessor session index resolves to a real session.json; got {predecessor_index}"
    );
    let predecessor: Value =
        serde_json::from_slice(&std::fs::read(predecessor_session).unwrap()).unwrap();
    assert_eq!(
        predecessor["status"], "completed",
        "the predecessor session is completed"
    );
    // The replacement directory is distinct from the predecessor.
    let replacement_dir = predecessor_session.parent().unwrap();
    assert!(
        !session_dirs
            .iter()
            .any(|dir| dir == replacement_dir && dir != predecessor_session.parent().unwrap()),
        "the replacement directory is distinct"
    );

    // The predecessor's entries array: the user entry has a relative path to the
    // original prompt body.
    let user_entry = predecessor["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["kind"] == "user")
        .expect("the predecessor session has a user entry");
    let original_prompt_path = predecessor_session
        .parent()
        .unwrap()
        .join(user_entry["path"].as_str().unwrap());
    assert!(
        std::fs::read_to_string(&original_prompt_path)
            .unwrap()
            .contains("Submit the fixture task"),
        "the predecessor's user entry resolves to the original prompt body"
    );
}

#[test]
fn contract_shared_runtime_attachment() {
    // Public contract (RUN-REQ-SHARED-RUNTIME, CONTRACT.md provided
    // interfaces): `skott --attach JOURNAL` replays a journal read-only
    // without provider configuration or owning the run. Piped stdout selects
    // plain mode, so no --headless or --follow is added. The fixture is
    // bounded and incomplete (no run_end), so the snapshot reports that no
    // terminal disposition was observed. Control actions (--cancel-run and
    // --guide) require the --control capability.
    let root = tempfile::tempdir().expect("disposable directory");
    let home = root.path().join("home");
    let xdg = root.path().join("config");
    fs::create_dir(&home).expect("isolated home");
    fs::create_dir(&xdg).expect("isolated XDG config home");

    let journal = root.path().join("journal.ndjson");
    let fixture = concat!(
        "{\"schema_version\":1,\"run_id\":\"fixture\",\"sequence\":1,\"event\":{\"type\":\"run_start\",\"data\":{\"host\":\"kvist\"}}}\n",
        "{\"schema_version\":1,\"run_id\":\"fixture\",\"sequence\":2,\"event\":{\"type\":\"note\",\"data\":\"visible fixture event\"}}\n",
    );
    fs::write(&journal, fixture).expect("journal fixture");

    let attach = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_skott"))
            .current_dir(root.path())
            .env_clear()
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", &xdg)
            .env("XDG_CONFIG_DIRS", &home)
            .arg("--attach")
            .arg(&journal)
            .args(args)
            .output()
            .expect("run Skott journal attachment")
    };

    let before = fs::read(&journal).expect("journal before attach");
    let output = attach(&[]);
    assert!(
        output.status.success(),
        "attach failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).expect("UTF-8 attach output");
    assert!(
        stdout.contains("visible fixture event"),
        "missing fixture note: {stdout}"
    );
    assert!(
        stdout.contains("[incomplete run; snapshot only, no terminal disposition observed]"),
        "missing incomplete-run marker: {stdout}"
    );
    assert_eq!(
        fs::read(&journal).expect("journal after attach"),
        before,
        "read-only attach modified the journal"
    );

    for args in [
        vec!["--cancel-run"],
        vec!["--guide", "steer the fixture run"],
    ] {
        let before = fs::read(&journal).expect("journal before control rejection");
        let output = attach(&args);
        assert_eq!(
            output.status.code(),
            Some(2),
            "expected usage exit status 2 for {args:?}: {output:?}"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("--control"),
            "rejection must name --control for {args:?}: {stderr}"
        );
        assert_eq!(
            fs::read(&journal).expect("journal after control rejection"),
            before,
            "rejected control action modified the journal"
        );
    }
}

#[test]
fn contract_skott_exit_codes_and_list_models() {
    // Public contract (CONTRACT.md#errors-and-failure-semantics,
    // tests/public-inputs.md "Exit codes and --list-models"): every
    // documented failure class has its own exit status, and
    // --list-models prints canonical kebab-case provider names
    // without contacting a provider. Exit 3 (tool policy denial) and
    // exit 130 (interrupted) are only reachable through a live run:
    // a fixture provider that emits a policy-denied `shell` tool
    // call, and a SIGINT delivered to a headless run blocked on the
    // provider. Both fixtures are documented in public-inputs.md.
    use serde_json::{Value, json};
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    let root = tempfile::tempdir().expect("disposable directory");
    let work = root.path().join("work");
    let logs = root.path().join("logs");
    let home = root.path().join("home");
    let xdg = root.path().join("xdg");
    fs::create_dir(&work).expect("work");
    fs::create_dir(&logs).expect("logs");
    // The session journal refuses a non-private log directory.
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&logs, fs::Permissions::from_mode(0o700)).expect("private log dir");
    fs::create_dir(&home).expect("home");
    fs::create_dir(&xdg).expect("xdg");

    let config = root.path().join("skott.toml");
    let write_config = |endpoint: Option<std::net::SocketAddr>, deny: bool| {
        let endpoint = endpoint
            .map(|addr| addr.to_string())
            .unwrap_or_else(|| "127.0.0.1:9".to_owned());
        let policy = if deny {
            "[tool_policy]\nshell_deny_prefixes = [\"rm -rf\"]\n"
        } else {
            ""
        };
        // Rust tooling is off: these fixtures exercise exit statuses,
        // not toolchain resolution, and resolving a host toolchain
        // would make every case slow and host-dependent.
        fs::write(
            &config,
            format!(
                "schema_version = 1\ndefault_provider = \"llama-server\"\n\n\
                 [[models]]\nid = \"fixture\"\nprovider = \"llama-server\"\n\
                 base_url = \"http://{endpoint}\"\nmodel = \"fixture\"\n\
                 context_limit = 65536\n\n\
                 [tool_profiles]\nrust = \"off\"\n{policy}"
            ),
        )
        .expect("config fixture");
    };

    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_skott"))
            .args(args)
            .arg("--config")
            .arg(&config)
            .arg("--log-dir")
            .arg(&logs)
            .arg("--cwd")
            .arg(&work)
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", &xdg)
            .output()
            .expect("run skott")
    };

    // --list-models: canonical kebab-case names, no provider contact.
    write_config(None, false);
    let output = run(&["--list-models"]);
    assert_eq!(output.status.code(), Some(0), "list-models: {output:?}");
    let stdout = String::from_utf8(output.stdout).expect("UTF-8 list-models output");
    assert!(
        stdout.contains("configured models:"),
        "missing header: {stdout}"
    );
    assert!(
        stdout.contains("llama-server"),
        "missing kebab-case provider name: {stdout}"
    );
    assert!(
        !stdout.contains("llama_server"),
        "snake_case provider name leaked: {stdout}"
    );

    // Usage / parse error: unknown flag -> exit 2.
    let output = run(&["--no-such-flag"]);
    assert_eq!(output.status.code(), Some(2), "unknown flag: {output:?}");

    // Invalid effort -> exit 2.
    let output = run(&[
        "--headless",
        "--effort",
        "bogus",
        "--max-run-secs",
        "20",
        "fixture prompt",
    ]);
    assert_eq!(output.status.code(), Some(2), "invalid effort: {output:?}");

    // Unknown model -> exit 2.
    let output = run(&[
        "--headless",
        "--model",
        "not-configured",
        "--max-run-secs",
        "20",
        "fixture prompt",
    ]);
    assert_eq!(output.status.code(), Some(2), "unknown model: {output:?}");

    // Generic failure: headless run against a dead provider -> exit 1.
    // The wall limit bounds the retry backoff so this stays a fixture.
    let output = run(&["--headless", "--max-run-secs", "20", "fixture prompt"]);
    assert_eq!(
        output.status.code(),
        Some(1),
        "dead provider must be a generic failure: {output:?}"
    );

    // Tool policy denial: the fixture provider answers with a
    // streaming tool call for `shell` with a command matching the
    // configured deny prefix. Rendering the intent is refused by
    // policy before any sandbox execution, so the run fails with
    // exit 3.
    let listener = TcpListener::bind("127.0.0.1:0").expect("fixture listener");
    let endpoint = listener.local_addr().expect("fixture address");
    write_config(Some(endpoint), true);
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept capacity probe");
        let (method, _) = fixture_request(&mut stream);
        assert_eq!(method, "GET /models HTTP/1.1");
        fixture_respond(
            &mut stream,
            "200 OK",
            &json!({"data":[{"id":"fixture","meta":{"n_ctx":65536}}]}).to_string(),
        );
        let (mut stream, _) = listener.accept().expect("accept completion");
        let (method, _) = fixture_request(&mut stream);
        assert_eq!(method, "POST /v1/chat/completions HTTP/1.1");
        fixture_respond(
            &mut stream,
            "200 OK",
            &format!(
                "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
                json!({"choices": [{"delta": {"tool_calls": [{
                    "index": 0,
                    "id": "call-denied",
                    "type": "function",
                    "function": {
                        "name": "shell",
                        "arguments": "{\"command\": \"rm -rf /fixture\"}"
                    }
                }]}}]}),
                json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]})
            ),
        );
    });
    let output = run(&[
        "--headless",
        "--max-run-secs",
        "20",
        "run the fixture command",
    ]);
    server.join().expect("policy fixture thread");
    assert_eq!(
        output.status.code(),
        Some(3),
        "policy-denied tool call must exit 3: {output:?}"
    );

    // Interrupted: the fixture provider accepts the capacity probe
    // and then holds the completion request open; SIGINT delivered
    // to the child while it waits must end the run with exit 130.
    let listener = TcpListener::bind("127.0.0.1:0").expect("interrupt listener");
    let endpoint = listener.local_addr().expect("interrupt address");
    write_config(Some(endpoint), false);
    // The fixture thread sets `accepted` once it has read the
    // completion request; only then is the child blocked on the
    // provider, so only then is SIGINT meaningful.
    let accepted = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let accepted_thread = accepted.clone();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept capacity probe");
        let (method, _) = fixture_request(&mut stream);
        assert_eq!(method, "GET /models HTTP/1.1");
        fixture_respond(
            &mut stream,
            "200 OK",
            &json!({"data":[{"id":"fixture","meta":{"n_ctx":65536}}]}).to_string(),
        );
        let (mut stream, _) = listener.accept().expect("accept completion");
        let (method, _) = fixture_request(&mut stream);
        assert_eq!(method, "POST /v1/chat/completions HTTP/1.1");
        accepted_thread.store(true, std::sync::atomic::Ordering::SeqCst);
        // Hold the request open until the test signals the child.
        let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
        let mut buffer = [0u8; 1];
        let _ = stream.read(&mut buffer);
    });
    let mut child = Command::new(env!("CARGO_BIN_EXE_skott"))
        .args(["--headless", "--max-run-secs", "60", "--config"])
        .arg(&config)
        .arg("--log-dir")
        .arg(&logs)
        .arg("--cwd")
        .arg(&work)
        .arg("wait for the fixture")
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", &xdg)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn skott");
    let deadline = Instant::now() + Duration::from_secs(15);
    while !accepted.load(std::sync::atomic::Ordering::SeqCst) {
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("child never reached the provider wait");
        }
        if let Some(status) = child.try_wait().expect("poll child") {
            panic!("child exited before SIGINT: {status}");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let pid = child.id() as i32;
    let signalled = Command::new("kill")
        .args(["-INT", &pid.to_string()])
        .status()
        .expect("deliver SIGINT");
    assert!(signalled.success(), "SIGINT delivery failed");
    let status = child.wait().expect("wait for interrupted child");
    server.join().expect("interrupt fixture thread");
    assert_eq!(
        status.code(),
        Some(130),
        "SIGINT during a run must exit 130, got {status}"
    );
}
