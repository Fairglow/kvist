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
        assert!(!argv.lines().any(|arg| arg == "--acp"), "{argv}");

        let stderr = String::from_utf8(output.stderr).unwrap();
        let metrics = stderr.to_ascii_lowercase();
        assert!(
            metrics
                .lines()
                .any(|line| line.contains("usage") && line.contains("unavailable")),
            "missing unavailable usage indication: {stderr}"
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
