// Component tests for the skott building blocks: configuration loading
// and validation, the tool registry and command policy, sandbox request
// construction, the error surface, and the CLI helpers. These exercise the
// public library API directly, so they document and guard the exact contract
// the terminal UI and the loop depend on.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use galla::protocol::{NetworkMode, Phase};
use sav::{CancellationToken, ToolIntent};
use serde_json::json;
use tempfile::tempdir;

use skott::config::SandboxLimits;
use skott::sandbox;
use skott::{
    Config, DEFAULT_WRITE_ROOT, Error, ExecContext, Model, ModelProvider, SandboxExecutor,
    SandboxPaths, ToolExecutor, ToolPolicy, ToolProfile, ToolRegistry, describe_tool_call,
    parse_effort, resolve_config_path,
};

const VALID_CONFIG: &str = r#"
schema_version = 1
working_directory = "%WD%"
default_provider = "llama-server"
default_thinking_effort = "medium"
[[models]]
id = "local"
provider = "llama-server"
base_url = "http://127.0.0.1:9931"
model = "qwen2.5-14b"
is_default = true
deadline_secs = 120
[[models]]
id = "ollama"
provider = "ollama"
base_url = "http://127.0.0.1:11434"
model = "qwen2.5"
deadline_secs = 120
[sandbox]
# The runner is operator-selected (KVIST_GALLA, $HOME/.kvist/bin/galla, or the
# local build); no system-wide path is hardcoded in the fixture.
backend = "/usr/bin/bwrap"
[tool_policy]
shell_deny_substrings = []
shell_deny_prefixes = []
"#;

fn write_config(dir: &tempfile::TempDir, contents: &str) -> PathBuf {
    let path = dir.path().join("config.toml");
    std::fs::write(&path, contents).expect("write config");
    path
}

fn valid_dir(workdir: Option<&Path>) -> (tempfile::TempDir, PathBuf) {
    let dir = tempdir().expect("temp dir");
    let default_wd = match workdir {
        Some(wd) => wd.to_path_buf(),
        None => dir.path().to_path_buf(),
    };
    let contents = VALID_CONFIG.replace("%WD%", default_wd.to_str().unwrap());
    let path = write_config(&dir, &contents);
    (dir, path)
}

#[test]
fn loads_a_valid_configuration() {
    let (_dir, path) = valid_dir(None);
    let cfg = Config::load(&path).expect("config loads");
    assert_eq!(cfg.schema_version, 1);
    assert_eq!(cfg.models.len(), 2);
    assert_eq!(cfg.default_provider, ModelProvider::LlamaServer);
    assert_eq!(cfg.default_model().map(|m| m.id.as_str()), Some("local"));
    assert!(cfg.model("local").is_some());
    assert!(cfg.model("nope").is_none());
}

#[test]
fn embedded_configuration_defaults_to_the_workspace_without_overriding_explicit_directory() {
    let workspace = tempdir().unwrap();
    let (config_dir, _) = valid_dir(None);
    let default = VALID_CONFIG.replace("working_directory = \"%WD%\"\n", "");
    let path = write_config(&config_dir, &default);
    let config = Config::load_for_workspace(&path, workspace.path()).unwrap();
    assert_eq!(config.working_directory, workspace.path());

    let explicit = VALID_CONFIG.replace("%WD%", config_dir.path().to_str().unwrap());
    write_config(&config_dir, &explicit);
    let config = Config::load_for_workspace(&path, workspace.path()).unwrap();
    assert_eq!(config.working_directory, config_dir.path());
}

#[test]
fn rejects_wrong_schema_version() {
    let (dir, path) = valid_dir(None);
    let contents = std::fs::read_to_string(&path).unwrap();
    let contents = contents.replace("schema_version = 1", "schema_version = 2");
    write_config(&dir, &contents);
    let err = Config::load(&path).expect_err("wrong schema version");
    assert!(matches!(err, Error::Config { .. }));
    assert!(err.describe().to_lowercase().contains("schema_version"));
}

#[test]
fn rejects_default_provider_without_a_model() {
    let (dir, path) = valid_dir(None);
    // The valid config has one llama-server model and one ollama model. Remove
    // the ollama model and keep default_provider = "ollama": the default
    // provider must name at least one configured model.
    let contents = std::fs::read_to_string(&path).unwrap();
    let contents = contents
        .replace(
            "id = \"ollama\"\nprovider = \"ollama\"\nbase_url = \"http://127.0.0.1:11434\"\nmodel = \"qwen2.5\"\ndeadline_secs = 120\n",
            "",
        )
        .replace("default_provider = \"llama-server\"", "default_provider = \"ollama\"");
    write_config(&dir, &contents);
    let err = Config::load(&path).expect_err("default provider has no model");
    assert!(matches!(err, Error::Config { .. }));
}

#[test]
fn rejects_invalid_default_effort() {
    let (dir, path) = valid_dir(None);
    let contents = std::fs::read_to_string(&path).unwrap();
    let contents = contents.replace(
        "default_thinking_effort = \"medium\"",
        "default_thinking_effort = \"gigantic\"",
    );
    write_config(&dir, &contents);
    let err = Config::load(&path).expect_err("invalid effort");
    assert!(matches!(err, Error::Config { .. }));
}

#[test]
fn rejects_missing_working_directory() {
    let dir = tempdir().expect("temp dir");
    let path = write_config(
        &dir,
        &VALID_CONFIG.replace("%WD%", dir.path().join("does-not-exist").to_str().unwrap()),
    );
    let err = Config::load(&path).expect_err("missing working directory");
    assert!(matches!(err, Error::Config { .. }));
}

#[test]
fn rejects_duplicate_model_ids() {
    let (dir, path) = valid_dir(None);
    let contents = std::fs::read_to_string(&path).unwrap();
    let contents = contents.replace("id = \"ollama\"", "id = \"local\"");
    write_config(&dir, &contents);
    let err = Config::load(&path).expect_err("duplicate model id");
    assert!(matches!(err, Error::Config { .. }));
}

#[test]
fn rejects_out_of_bound_deadline() {
    let (dir, path) = valid_dir(None);
    let contents = std::fs::read_to_string(&path).unwrap();
    let contents = contents.replace("deadline_secs = 120", "deadline_secs = 99999");
    write_config(&dir, &contents);
    let err = Config::load(&path).expect_err("deadline too large");
    assert!(matches!(err, Error::Config { .. }));
}

#[test]
fn cadence_timeout_secs_defaults_when_omitted() {
    let (_dir, path) = valid_dir(None);
    let cfg = Config::load(&path).expect("config loads");
    // `cadence_timeout_secs` is optional and defaults to 30, keeping the
    // inter-token watchdog enabled without an explicit value.
    assert_eq!(cfg.model("local").expect("local").cadence_timeout_secs, 30);
}

#[test]
fn rejects_out_of_bound_cadence() {
    let (dir, path) = valid_dir(None);
    let contents = std::fs::read_to_string(&path).unwrap();
    // A cadence value above the deadline bound is meaningless and rejected.
    let contents = contents.replace("deadline_secs = 120", "cadence_timeout_secs = 99999");
    write_config(&dir, &contents);
    let err = Config::load(&path).expect_err("cadence too large");
    assert!(matches!(err, Error::Config { .. }));
}

#[test]
fn rejects_unknown_top_level_fields() {
    let dir = tempdir().expect("temp dir");
    let contents = VALID_CONFIG.replace("schema_version = 1", "schema_version = 1\nnope = 1");
    let path = write_config(&dir, &contents);
    let err = Config::load(&path).expect_err("unknown field");
    assert!(matches!(err, Error::Config { .. }));
}

#[test]
fn sandbox_limits_table_configures_bounded_limits() {
    let (_dir, path) = valid_dir(None);
    let contents = std::fs::read_to_string(&path).unwrap();
    let contents = contents.replace(
        "[sandbox]\n# The runner is operator-selected (KVIST_GALLA, $HOME/.kvist/bin/galla, or the\n# local build); no system-wide path is hardcoded in the fixture.\nbackend = \"/usr/bin/bwrap\"",
        "[sandbox]\nbackend = \"/usr/bin/bwrap\"\nwall_time_ms = 60000\nmax_output_bytes = 4194304\nmax_processes = 512\nmax_files = 256\nmax_file_bytes = 1073741824\nmax_scratch_bytes = 2147483648\nmax_cache_bytes = 4294967296",
    );
    write_config(&_dir, &contents);
    let config = Config::load(&path).expect("config loads");
    assert_eq!(config.sandbox.limits.wall_time_ms, 60000);
    assert_eq!(config.sandbox.limits.max_output_bytes, 4194304);
    assert_eq!(config.sandbox.limits.max_processes, 512);
    assert_eq!(config.sandbox.limits.max_files, 256);
    assert_eq!(config.sandbox.limits.max_file_bytes, Some(1073741824));
    assert_eq!(config.sandbox.limits.max_scratch_bytes, 2147483648);
    assert_eq!(config.sandbox.limits.max_cache_bytes, Some(4294967296));
    // Omitted optional fields remain disabled at the built-in default; TOML
    // has no `null` literal, so omission is the explicit-disable expression.
    let omitted = contents.replace(
        "max_file_bytes = 1073741824\nmax_scratch_bytes = 2147483648\nmax_cache_bytes = 4294967296",
        "",
    );
    write_config(&_dir, &omitted);
    let config = Config::load(&path).expect("config loads");
    assert_eq!(config.sandbox.limits.max_file_bytes, None);
    assert_eq!(config.sandbox.limits.max_cache_bytes, None);
    assert_eq!(config.sandbox.limits.max_scratch_bytes, 1 << 30);
    assert_eq!(config.sandbox.limits.wall_time_ms, 60000);
}

#[test]
fn oversized_or_zero_sandbox_limits_fail_closed_with_a_path_reason() {
    let (_dir, path) = valid_dir(None);
    let contents = std::fs::read_to_string(&path).unwrap();
    for limit in [
        "wall_time_ms = 0",
        "max_output_bytes = 536870913",
        "max_processes = 8193",
        "max_files = 1048577",
        "max_file_bytes = 17179869185",
        "max_cache_bytes = 0",
    ] {
        let contents = contents.replace(
            "backend = \"/usr/bin/bwrap\"",
            &format!("backend = \"/usr/bin/bwrap\"\n{limit}"),
        );
        write_config(&_dir, &contents);
        let err = Config::load(&path).expect_err("oversized or zero limit");
        assert!(matches!(err, Error::Config { .. }), "{err:?}");
        let described = err.describe();
        assert!(described.contains("must be nonzero"), "{described}");
        assert!(described.contains("safe maximum"), "{described}");
    }
}

#[test]
fn from_parts_rejects_default_provider_without_model() {
    let model = Model {
        id: "local".to_owned(),
        provider: ModelProvider::LlamaServer,
        base_url: "http://127.0.0.1:9931".to_owned(),
        model: "m".to_owned(),
        is_default: false,
        context_limit: None,
        response_reserve: None,
        deadline_secs: 120,
        max_attempts: 3,
        retry_base_delay_secs: 2,
        retry_max_delay_secs: 30,
        cadence_timeout_secs: 30,
    };
    // The only configured model is a llama-server one; defaulting to ollama
    // (no ollama model) must be rejected.
    let err = Config::from_parts(
        tempdir().unwrap().path().to_path_buf(),
        ModelProvider::Ollama,
        vec![model],
        ToolPolicy::minimum(),
    )
    .expect_err("default provider has no model");
    assert!(matches!(err, Error::Config { .. }));
}

#[test]
fn from_parts_accepts_matching_default_provider() {
    let model = Model {
        id: "local".to_owned(),
        provider: ModelProvider::LlamaServer,
        base_url: "http://127.0.0.1:9931".to_owned(),
        model: "m".to_owned(),
        is_default: true,
        context_limit: None,
        response_reserve: None,
        deadline_secs: 120,
        max_attempts: 3,
        retry_base_delay_secs: 2,
        retry_max_delay_secs: 30,
        cadence_timeout_secs: 30,
    };
    let cfg = Config::from_parts(
        tempdir().unwrap().path().to_path_buf(),
        ModelProvider::LlamaServer,
        vec![model],
        ToolPolicy::minimum(),
    )
    .expect("matching default provider is accepted");
    assert_eq!(cfg.default_model().map(|m| m.id.as_str()), Some("local"));
}

fn registry() -> ToolRegistry {
    ToolRegistry::new(ToolPolicy::minimum())
}

fn tool_intent(name: &str, arguments: serde_json::Value) -> ToolIntent {
    ToolIntent {
        id: "call-1".to_owned(),
        provider_id: None,
        name: name.to_owned(),
        arguments,
    }
}

#[test]
fn tool_definitions_have_stable_order_and_names() {
    let defs = registry().tool_definitions();
    let names: Vec<&str> = defs.iter().map(|d| d.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "shell",
            "read_file",
            "write_file",
            "list_dir",
            "find_files",
            "search_files",
            "edit_file",
            "append_file",
            "apply_patch"
        ]
    );
}

#[test]
fn shell_render_uses_absolute_bash_argv() {
    let reg = registry();
    let rendered = reg
        .render(
            &tool_intent("shell", json!({ "command": "echo hi" })),
            &ExecContext::new("/tmp/work", "call-1"),
        )
        .expect("shell renders");
    assert_eq!(rendered.argv[0], "/usr/bin/bash");
    assert!(rendered.argv.contains(&"-c".to_owned()));
    assert!(rendered.argv.contains(&"echo hi".to_owned()));
    assert!(!rendered.summary.is_empty());
}

#[test]
fn render_rejects_unknown_tool() {
    let reg = registry();
    let err = reg
        .render(
            &tool_intent("exec_file", json!({})),
            &ExecContext::new("/tmp/work", "c"),
        )
        .expect_err("unknown tool");
    assert!(matches!(err, Error::ToolRender { .. }));
}

#[test]
fn write_file_outside_write_root_is_rejected() {
    let reg = registry();
    let err = reg
        .render(
            &tool_intent(
                "write_file",
                json!({ "path": "/etc/passwd", "content": "x" }),
            ),
            &ExecContext::new("/tmp/work", "c"),
        )
        .expect_err("write outside root");
    assert!(matches!(err, Error::ToolPolicy { .. }));
}

#[test]
fn write_file_inside_write_root_is_allowed() {
    let reg = registry();
    let rendered = reg
        .render(
            &tool_intent(
                "write_file",
                json!({ "path": "/workspace/main.txt", "content": "x" }),
            ),
            &ExecContext::new("/tmp/work", "c"),
        )
        .expect("write inside root renders");
    assert!(rendered.file_request.is_some());
}

#[test]
fn write_file_rendering_does_not_allocate_model_named_staging_paths() {
    let reg = registry();
    let rendered = reg
        .render(
            &tool_intent(
                "write_file",
                json!({ "path": "/workspace/main.txt", "content": "x" }),
            ),
            &ExecContext::new("/tmp/work", "call-1"),
        )
        .expect("write inside root renders");
    assert!(
        rendered.file_request.is_some(),
        "content is a bounded native payload"
    );
    assert!(
        !rendered
            .argv
            .iter()
            .any(|arg| arg.contains(".agent-writes") || arg.contains("call-1"))
    );
}

#[test]
fn describe_tool_call_names_the_target_and_matches_the_rendered_summary() {
    // `describe_tool_call` is the single source for `RenderedTool.summary`, so
    // the live "tool proposed" line shows the same target as execution and names
    // the file, directory, or command rather than just the tool.
    let reg = registry();

    let read = reg
        .render(
            &tool_intent("read_file", json!({ "path": "/workspace/main.txt" })),
            &ExecContext::new("/tmp/work", "c"),
        )
        .expect("read renders");
    let list = reg
        .render(
            &tool_intent("list_dir", json!({ "path": "/workspace/src" })),
            &ExecContext::new("/tmp/work", "c"),
        )
        .expect("list renders");
    let write = reg
        .render(
            &tool_intent(
                "write_file",
                json!({ "path": "/workspace/new.txt", "content": "x" }),
            ),
            &ExecContext::new("/tmp/work", "c"),
        )
        .expect("write renders");
    let shell = reg
        .render(
            &tool_intent("shell", json!({ "command": "cargo build" })),
            &ExecContext::new("/tmp/work", "c"),
        )
        .expect("shell renders");

    assert_eq!(
        describe_tool_call(&tool_intent(
            "read_file",
            json!({ "path": "/workspace/main.txt" })
        )),
        read.summary
    );
    assert_eq!(
        describe_tool_call(&tool_intent(
            "list_dir",
            json!({ "path": "/workspace/src" })
        )),
        list.summary
    );
    assert_eq!(
        describe_tool_call(&tool_intent(
            "write_file",
            json!({ "path": "/workspace/new.txt", "content": "x" })
        )),
        write.summary
    );
    assert_eq!(
        describe_tool_call(&tool_intent("shell", json!({ "command": "cargo build" }))),
        shell.summary
    );

    // The descriptions name the target, not just the tool name.
    assert_eq!(
        describe_tool_call(&tool_intent(
            "read_file",
            json!({ "path": "/workspace/a.rs" })
        )),
        "read /workspace/a.rs"
    );
    assert_eq!(
        describe_tool_call(&tool_intent("shell", json!({ "command": "ls -la" }))),
        "ls -la"
    );
}

#[test]
fn write_file_to_a_sibling_prefix_outside_write_root_is_rejected() {
    // Regression: a bare `starts_with` on the write root accepted `/workspace-evil`,
    // a sibling of `/workspace`. The render gate must reject it before any sandbox
    // request is built.
    let reg = registry();
    let err = reg
        .render(
            &tool_intent(
                "write_file",
                json!({ "path": "/workspace-evil/passwd", "content": "x" }),
            ),
            &ExecContext::new("/tmp/work", "c"),
        )
        .expect_err("write to a sibling prefix must be rejected");
    assert!(matches!(err, Error::ToolPolicy { .. }));
}

#[test]
fn write_root_is_enforced_on_a_slash_boundary_for_custom_roots() {
    // With a configured root `/work`, `/works/x` must not be accepted.
    let policy = ToolPolicy {
        write_root: "/work".to_owned(),
        ..ToolPolicy::minimum()
    };
    let reg = ToolRegistry::new(policy);
    let rejected = reg
        .render(
            &tool_intent("write_file", json!({ "path": "/works/x", "content": "x" })),
            &ExecContext::new("/tmp/work", "c"),
        )
        .expect_err("/works must be outside root /work");
    assert!(matches!(rejected, Error::ToolPolicy { .. }));
    let accepted = reg
        .render(
            &tool_intent("write_file", json!({ "path": "/work/x", "content": "x" })),
            &ExecContext::new("/tmp/work", "c"),
        )
        .expect("/work/x is inside root /work");
    assert!(accepted.file_request.is_some());
}

#[test]
fn denylisted_shell_command_is_rejected() {
    let mut policy = ToolPolicy::default();
    policy.shell_deny_substrings.push("rm -rf /".into());
    let reg = ToolRegistry::new(policy);
    let err = reg
        .render(
            &tool_intent("shell", json!({ "command": "rm -rf /" })),
            &ExecContext::new("/tmp/work", "c"),
        )
        .expect_err("denylisted command");
    assert!(matches!(err, Error::ToolPolicy { .. }));
}

#[test]
fn shell_command_within_argv_bound_stays_inline_and_beyond_stages_script() {
    let reg = registry();
    let context = ExecContext::new("/tmp/work", "c");
    // Exactly at the 8192-byte protocol scalar bound the command still fits one
    // argv entry and stays inline.
    let at_bound = format!("echo {}", "a".repeat(8192 - 5));
    assert_eq!(at_bound.len(), 8192);
    let inline = reg
        .render(
            &tool_intent("shell", json!({ "command": at_bound.clone() })),
            &context,
        )
        .expect("a command at the argv bound renders");
    assert_eq!(
        inline.argv,
        vec![
            "/usr/bin/bash".to_owned(),
            "-c".to_owned(),
            at_bound.clone(),
            "skott".to_owned(),
        ]
    );
    assert!(inline.shell_script.is_none());
    // One byte over the bound the command must be staged as the /context/0
    // read-only script file, keeping every argv entry within the bound.
    let over = format!("echo {}", "a".repeat(8193 - 5));
    assert_eq!(over.len(), 8193);
    let staged = reg
        .render(
            &tool_intent("shell", json!({ "command": over.clone() })),
            &context,
        )
        .expect("a command above the argv bound renders");
    assert_eq!(
        staged.argv,
        vec![
            "/usr/bin/bash".to_owned(),
            "-c".to_owned(),
            "exec bash -c \"$(cat /context/0)\" skott".to_owned(),
        ]
    );
    assert_eq!(staged.shell_script.as_deref(), Some(over.as_str()));
}

#[test]
fn full_length_shell_command_is_executable_not_rejected() {
    let reg = registry();
    let context = ExecContext::new("/tmp/work", "c");
    let command = format!(
        "python3 - <<'PYEOF'\n{}\nPYEOF",
        "print('ok')\n".repeat(1000)
    );
    assert!(command.len() > 4096);
    let staged = reg
        .render(
            &tool_intent("shell", json!({ "command": command.clone() })),
            &context,
        )
        .expect("a heredoc-class command renders");
    assert_eq!(staged.shell_script.as_deref(), Some(command.as_str()));
    assert!(staged.argv.iter().all(|entry| entry.len() <= 4096));
    // The documented 16384-byte maximum is reachable and stays executable.
    let full = format!("printf %s {}\n", "x".repeat(16384 - 11));
    assert_eq!(full.len(), 16384);
    let full_staged = reg
        .render(
            &tool_intent("shell", json!({ "command": full.clone() })),
            &context,
        )
        .expect("the full 16384-byte command bound renders");
    assert_eq!(full_staged.shell_script.as_deref(), Some(full.as_str()));
    // One byte beyond the contract bound is still rejected.
    let too_long = "x".repeat(16385);
    assert!(
        reg.render(
            &tool_intent("shell", json!({ "command": too_long })),
            &context
        )
        .is_err()
    );
}

#[test]
fn denylisted_long_command_is_still_rejected() {
    let mut policy = ToolPolicy::default();
    policy.shell_deny_substrings.push("rm -rf /".into());
    let reg = ToolRegistry::new(policy);
    let context = ExecContext::new("/tmp/work", "c");
    let padding = "a".repeat(4097);
    let command = format!("{} && rm -rf /", padding);
    let err = reg
        .render(
            &tool_intent("shell", json!({ "command": command })),
            &context,
        )
        .expect_err("denylisted long command is rejected before staging");
    assert!(matches!(err, Error::ToolPolicy { .. }));
}

#[test]
fn staged_shell_command_request_has_bounded_argv_and_validates() {
    let scope = tempdir().expect("temp scope");
    let sb = fake_sandbox(&scope);
    let workdir = tempdir().expect("temp workdir");
    let command = format!(
        "python3 - <<'PYEOF'\n{}\nPYEOF",
        "print('ok')\n".repeat(1000)
    );
    assert!(command.len() > 4096);
    let reg = registry();
    let rendered = reg
        .render(
            &tool_intent("shell", json!({ "command": command.clone() })),
            &ExecContext::new("/tmp/work", "c"),
        )
        .expect("long shell command renders");
    // Stage the script the way the executor does: a private regular file
    // outside the writable workdir.
    let staging = tempdir().expect("staging dir");
    let script = staging.path().join("script.sh");
    std::fs::write(&script, command.as_bytes()).expect("write script");
    let argv = rendered.argv.clone();
    let read_roots: Vec<PathBuf> = vec![script];
    let environment: BTreeMap<String, String> = BTreeMap::new();
    let policy = ToolPolicy::minimum();
    let req = sandbox::build_request(
        &sb,
        &build(&argv, workdir.path(), &read_roots, environment, &policy),
    )
    .expect("a request for a multi-kilobyte command builds and validates");
    assert!(req.argv.iter().all(|entry| entry.len() <= 4096));
}

#[test]
fn profile_ids_are_sorted_and_unique() {
    let reg = registry().with_profiles(vec![
        ToolProfile::Python,
        ToolProfile::Rust,
        ToolProfile::Rust,
    ]);
    assert_eq!(reg.profiles(), ["python", "rust"]);
}

fn fake_sandbox(dir: &tempfile::TempDir) -> SandboxPaths {
    let runner = dir.path().join("runner");
    let backend = dir.path().join("backend");
    std::fs::write(&runner, b"runner-bytes").expect("write runner");
    std::fs::write(&backend, b"bwrap-bytes").expect("write backend");
    SandboxPaths {
        runner,
        backend,
        limits: SandboxLimits::default(),
    }
}

fn build<'a>(
    argv: &'a [String],
    workdir: &'a Path,
    read_roots: &'a [PathBuf],
    environment: BTreeMap<String, String>,
    policy: &'a ToolPolicy,
) -> sandbox::BuildRequest<'a> {
    sandbox::BuildRequest {
        argv,
        working_directory: workdir,
        read_roots,
        environment,
        policy,
        resources: sandbox::default_resources(),
        // Test scopes carry no user home: the closed-request assertions stay
        // exact. Production passes the resolved host home.
        user_home: None,
    }
}

/// A minimal, valid shell argv that passes the runner's own validator.
fn shell_argv() -> Vec<String> {
    vec![
        "/usr/bin/bash".to_owned(),
        "-c".to_owned(),
        "true".to_owned(),
        "skott".to_owned(),
    ]
}

/// Asserts the error is a sandbox-build failure whose reason mentions `needle`,
/// so a regression cannot substitute an unrelated construction failure.
fn assert_sandbox_build_reason(err: &Error, needle: &str) {
    match err {
        Error::SandboxBuild { reason } => {
            assert!(
                reason.contains(needle),
                "expected a SandboxBuild mentioning `{needle}`, got: {reason}"
            );
        }
        other => panic!("expected SandboxBuild, got {other:?}"),
    }
}

#[test]
fn build_request_produces_a_closed_authoring_request() {
    let scope = tempdir().expect("temp scope");
    let sb = fake_sandbox(&scope);
    let workdir = tempdir().expect("temp workdir");
    let argv: Vec<String> = vec![
        "/usr/bin/bash".to_owned(),
        "-c".to_owned(),
        "echo hi".to_owned(),
        "skott".to_owned(),
    ];
    let read_roots: Vec<PathBuf> = Vec::new();
    let environment: BTreeMap<String, String> = BTreeMap::new();
    let policy = ToolPolicy::minimum();
    let req = sandbox::build_request(
        &sb,
        &build(&argv, workdir.path(), &read_roots, environment, &policy),
    )
    .expect("request builds");
    assert_eq!(req.phase, Phase::Authoring);
    assert_eq!(req.network.mode, NetworkMode::Deny);
    assert_eq!(req.grants.len(), 1);
    assert!(req.identities.runner.starts_with("sha256:"));
    assert!(req.identities.toolchain.starts_with("sha256:"));
    assert_eq!(req.working_directory, DEFAULT_WRITE_ROOT);
    // HOME must point at the sandbox's guaranteed `/tmp` tmpfs, never at a
    // scratch path the request does not declare.
    assert_eq!(
        req.environment.get("HOME").map(String::as_str),
        Some("/tmp")
    );
}

#[test]
fn build_request_does_not_inventory_unrelated_workspace_symlinks() {
    let scope = tempdir().expect("temp scope");
    let sb = fake_sandbox(&scope);
    let workdir = tempdir().expect("temp workdir");
    let nested = workdir.path().join("sub");
    std::fs::create_dir_all(&nested).expect("nested dir");
    #[cfg(unix)]
    std::os::unix::fs::symlink(std::path::Path::new("/etc"), nested.join("escape"))
        .expect("create out-of-scope symlink");
    let argv = shell_argv();
    let read_roots: Vec<PathBuf> = Vec::new();
    let environment: BTreeMap<String, String> = BTreeMap::new();
    let policy = ToolPolicy::minimum();
    let request = sandbox::build_request(
        &sb,
        &build(&argv, workdir.path(), &read_roots, environment, &policy),
    )
    .expect("workspace links add no host mounts or authority");
    assert_eq!(request.grants.len(), 1);
    assert_eq!(request.network.mode, galla::protocol::NetworkMode::Deny);
}

#[test]
fn build_request_allows_symlinks_that_stay_in_writable_scope() {
    // In-project links (Node's `.bin`, aliases) are common and safe: a link that
    // resolves inside the scope cannot write through and leave it, so the build
    // succeeds whether the link is immediate or nested.
    let scope = tempdir().expect("temp scope");
    let sb = fake_sandbox(&scope);
    let workdir = tempdir().expect("temp workdir");
    let target = workdir.path().join("real.txt");
    std::fs::write(&target, b"data").expect("write target");
    let nested = workdir.path().join("sub");
    std::fs::create_dir_all(&nested).expect("nested dir");
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&target, workdir.path().join("link.txt"))
            .expect("create immediate in-scope symlink");
        std::os::unix::fs::symlink(&target, nested.join("nested-link"))
            .expect("create nested in-scope symlink");
    }
    let argv = shell_argv();
    let read_roots: Vec<PathBuf> = Vec::new();
    let environment: BTreeMap<String, String> = BTreeMap::new();
    let policy = ToolPolicy::minimum();
    sandbox::build_request(
        &sb,
        &build(&argv, workdir.path(), &read_roots, environment, &policy),
    )
    .expect("in-scope symlinks must be allowed");
}

#[test]
fn default_resources_are_bounded() {
    let r = sandbox::default_resources();
    assert!(r.wall_time_ms > 0);
    assert!(r.max_output_bytes > 0);
    assert!(r.max_processes > 0);
    assert!(r.max_scratch_bytes > 0);
}

#[test]
fn exit_codes_reflect_severity() {
    assert_eq!(
        Error::NotInteractive {
            reason: "no".to_owned()
        }
        .exit_code(),
        2
    );
    assert_eq!(
        Error::ToolPolicy {
            tool: "shell".to_owned(),
            reason: "no".to_owned()
        }
        .exit_code(),
        3
    );
    assert_eq!(
        Error::Config {
            path: None,
            reason: "no".to_owned()
        }
        .exit_code(),
        1
    );
}

#[test]
fn describe_messages_are_non_empty_and_no_panics() {
    let message = Error::ModelNotFound {
        requested: "x".to_owned(),
        available: vec!["a".to_owned(), "b".to_owned()],
    }
    .describe();
    assert!(message.contains("x"));
    assert!(message.contains("a"));
}

#[test]
fn parse_effort_accepts_known_levels_and_rejects_others() {
    assert!(parse_effort("medium").is_ok());
    assert!(parse_effort("max").is_ok());
    assert!(parse_effort("h").is_err());
}

#[test]
fn build_request_rejects_read_root_inside_write_root() {
    // A read root declared within the working directory overlaps the write
    // root, so the request must fail closed instead of mounting that path both
    // read-write and read-only.
    let scope = tempdir().expect("temp scope");
    let sb = fake_sandbox(&scope);
    let workdir = tempdir().expect("temp workdir");
    let read_root = workdir.path().join("context");
    std::fs::write(&read_root, "context").expect("read root file");
    let argv: Vec<String> = shell_argv();
    let read_roots: Vec<PathBuf> = vec![read_root];
    let environment: BTreeMap<String, String> = BTreeMap::new();
    let policy = ToolPolicy::minimum();
    let err = sandbox::build_request(
        &sb,
        &build(&argv, workdir.path(), &read_roots, environment, &policy),
    )
    .expect_err("overlapping read root must be rejected");
    assert_sandbox_build_reason(&err, "overlaps");
}

#[test]
fn build_request_rejects_read_root_equal_to_write_root() {
    let scope = tempdir().expect("temp scope");
    let sb = fake_sandbox(&scope);
    let workdir = tempdir().expect("temp workdir");
    let argv: Vec<String> = shell_argv();
    let read_roots: Vec<PathBuf> = vec![workdir.path().to_path_buf()];
    let environment: BTreeMap<String, String> = BTreeMap::new();
    let policy = ToolPolicy::minimum();
    let err = sandbox::build_request(
        &sb,
        &build(&argv, workdir.path(), &read_roots, environment, &policy),
    )
    .expect_err("a read root equal to the write root must be rejected");
    assert_sandbox_build_reason(&err, "regular");
}

#[test]
fn build_request_allows_read_root_outside_write_root() {
    // A read root that is a sibling of the working directory is allowed and
    // produces one authoring grant plus one context grant.
    let scope = tempdir().expect("temp scope");
    let sb = fake_sandbox(&scope);
    let workdir = tempdir().expect("temp workdir");
    let external = tempdir().expect("external read root");
    let external_file = external.path().join("notes.txt");
    std::fs::write(&external_file, b"context").expect("external file");
    let argv: Vec<String> = shell_argv();
    let read_roots: Vec<PathBuf> = vec![external_file];
    let environment: BTreeMap<String, String> = BTreeMap::new();
    let policy = ToolPolicy::minimum();
    let req = sandbox::build_request(
        &sb,
        &build(&argv, workdir.path(), &read_roots, environment, &policy),
    )
    .expect("request builds with an external read root");
    assert_eq!(req.grants.len(), 2);
}

#[test]
fn execute_fails_closed_when_runner_is_missing() {
    // A request that builds cleanly against a real runner still fails closed
    // when the runner cannot be spawned: execution must never fall back to the
    // host. This exercises the spawn-failure path without bwrap.
    let scope = tempdir().expect("temp scope");
    let sb = fake_sandbox(&scope);
    let workdir = tempdir().expect("temp workdir");
    let argv: Vec<String> = vec![
        "/usr/bin/bash".to_owned(),
        "-c".to_owned(),
        "echo hi".to_owned(),
        "skott".to_owned(),
    ];
    let req = sandbox::build_request(
        &sb,
        &build(
            &argv,
            workdir.path(),
            &[],
            BTreeMap::new(),
            &ToolPolicy::minimum(),
        ),
    )
    .expect("request builds against a valid runner");
    let missing = SandboxPaths {
        runner: scope.path().join("does-not-exist-runner"),
        backend: sb.backend.clone(),
        limits: SandboxLimits::default(),
    };
    let outcome = sandbox::execute(&missing, &req, &CancellationToken::new());
    assert!(
        matches!(outcome, Err(Error::SandboxUnavailable { .. })),
        "expected fail-closed, got {outcome:?}"
    );
}

#[test]
fn sandbox_executor_fails_closed_without_a_valid_runner() {
    // The real executor renders the intent, then must fail closed when the
    // sandbox runner is not a usable binary rather than executing on the host.
    let dir = tempdir().expect("temp dir");
    let runner = dir.path().join("runner");
    std::fs::create_dir_all(&runner).expect("runner as a directory");
    let sb = SandboxPaths {
        runner,
        backend: dir.path().join("backend"),
        limits: SandboxLimits::default(),
    };
    let exec = SandboxExecutor::new(
        ToolRegistry::new(ToolPolicy::minimum()),
        sb,
        dir.path().to_path_buf(),
    );
    let outcome = exec
        .execute(
            &tool_intent("shell", json!({ "command": "echo hi" })),
            &CancellationToken::new(),
        )
        .expect_err("executor must fail closed");
    assert!(
        matches!(outcome, Error::SandboxUnavailable { .. }),
        "expected direct-executor SandboxUnavailable, got {outcome:?}"
    );
}

#[test]
fn resolve_config_path_honours_explicit_first() {
    let path = PathBuf::from("/tmp/explicit.toml");
    assert_eq!(resolve_config_path(Some(path.clone())), Ok(path));
}
