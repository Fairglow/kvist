use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    thread,
    time::Duration,
};

/// Locate the galla executable for integration tests.
///
/// Priority order:
/// 1. KVIST_GALLA_TEST_BIN environment variable (explicit override)
/// 2. target/debug/galla (local debug build, preferred)
/// 3. target/release/galla (local release build)
/// 4. galla on PATH (system-installed)
#[allow(dead_code)]
pub fn find_galla_runner() -> Result<PathBuf, String> {
    // 1. Explicit override via environment variable
    if let Ok(path) = std::env::var("KVIST_GALLA_TEST_BIN") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Ok(path);
        }
        return Err(format!(
            "KVIST_GALLA_TEST_BIN set to '{}' but file not found",
            path.display()
        ));
    }

    // Determine the workspace root (parent of maerg/)
    let workspace_root = match std::env::current_dir() {
        Ok(p) => p
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from(".")),
        Err(_) => PathBuf::from("."),
    };

    // 2. Local debug build (preferred for testing - version-consistent)
    let debug_path = workspace_root.join("target/debug/galla");
    if debug_path.is_file() {
        return Ok(debug_path);
    }

    // 3. Local release build
    let release_path = workspace_root.join("target/release/galla");
    if release_path.is_file() {
        return Ok(release_path);
    }

    // 4. On PATH
    let path_dirs = std::env::var("PATH")
        .ok()
        .map(|p| p.split(':').map(PathBuf::from).collect::<Vec<PathBuf>>())
        .unwrap_or_default();

    for dir in &path_dirs {
        let candidate = dir.join("galla");
        if candidate.is_file() {
            return Ok(candidate);
        }
    }

    // Not found anywhere
    Err(format!(
        "galla not found in any of the following locations:\n\
         - KVIST_GALLA_TEST_BIN (not set)\n\
         - {} (local debug build)\n\
         - {} (local release build)\n\
         - PATH: {:?}\n\n\
         Please either:\n\
         1. Build it locally: cd /workspace && cargo build -p galla --bin galla\n\
         2. Install it: sudo install -D -m 755 target/release/galla /usr/local/bin/galla\n\
         3. Set KVIST_GALLA_TEST_BIN=/path/to/galla",
        debug_path.display(),
        release_path.display(),
        path_dirs
    ))
}

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tempfile::{Builder, TempDir};

pub const TASK_ID: &str = "implement-code";
pub const ATTEMPT_ID: &str = "attempt-0001";
pub const ACCEPTANCE_ID: &str = "acceptance-0001";

pub struct TargetProject {
    project: TempDir,
    external_tools: TempDir,
    /// Guard for the loopback mock model of this project. The field is never
    /// read again; it is retained so its `Drop` stops the mock serve thread
    /// deterministically when the test project is torn down.
    #[allow(dead_code)]
    local_model: Option<LocalModel>,
}

impl TargetProject {
    pub fn path(&self) -> &Path {
        self.project.path()
    }

    pub fn external_tools_path(&self) -> &Path {
        self.external_tools.path()
    }
}

/// A hermetic, loopback-only mock model server for the dogfood boundary suite.
///
/// It answers every unary `llama-server`/OpenAI-style chat-completion request
/// with a `write_file` tool call, so the suite never depends on a real, remote,
/// costly, or single-slot/VRAM-contending local model while still exercising
/// the full brokered effect loop (turn, intent, authorization, staging, and
/// in-sandbox dispatch). A serve thread owns the listening socket; dropping
/// the guard stops the thread deterministically.
/// A tool call the scripted mock gateway proposes on its first turn.
///
/// The default gateway always proposes a `write_file` effect; a scripted
/// gateway instead proposes one of these so a test can drive the run loop
/// through a specific broker outcome (a surfaced decision, an in-policy
/// dependency request, or an out-of-policy dependency request that the broker
/// surfaces as a decision). Every later turn returns a final answer with no
/// tool calls so the multi-turn loop completes.
#[derive(Clone)]
pub enum ScriptedProposal {
    /// Propose a fixture layout decision with the given `summary` and `why`.
    Decision {
        summary: &'static str,
        why: &'static str,
    },
    /// Propose `request_dependency` with the given `name` and `origin`.
    Dependency {
        name: &'static str,
        origin: &'static str,
    },
}

pub struct LocalModel {
    address: String,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Drop for LocalModel {
    fn drop(&mut self) {
        // Signal the serve loop, unblock its accept with a sentinel connection,
        // then join the thread so the mock never outlives the test that spawned
        // it.
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        let _ = TcpStream::connect(self.address.as_str());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl LocalModel {
    fn spawn(script: Option<ScriptedProposal>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback mock provider");
        let address = listener.local_addr().expect("mock address").to_string();
        // The serve thread owns the socket; the guard's stop flag and sentinel
        // connection end it deterministically on drop.
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_loop = std::sync::Arc::clone(&stop);
        let worker = thread::spawn(move || {
            // A production gateway serves every connection for the lifetime of
            // the process and is unaffected by a liveness probe (a connection
            // that connects and closes without sending a request). The agent
            // liveness-probes the endpoint before each turn, so the mock must
            // tolerate empty and broken connections and keep serving rather than
            // exiting the thread on the first one; dying would drop the socket
            // under the subsequent turn and fail the whole run. After the stop
            // flag is set, the next connection is the drop sentinel and ends
            // the loop.
            //
            // The agent runs a multi-turn loop, so the mock must eventually
            // stop proposing effects or the run would spin to the turn bound.
            // It proposes the fixture effect on the first turn, then returns a
            // final answer with no tool calls so the broker completes the run.
            let mut serve_turn: u32 = 0;
            for stream in listener.incoming() {
                if stop_loop.load(std::sync::atomic::Ordering::Acquire) {
                    break;
                }
                let Ok(mut stream) = stream else {
                    continue;
                };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                // Drain the full request (headers + Content-Length body) so the
                // client cannot break its write before we answer.
                let mut request: Vec<u8> = Vec::new();
                let header_end = loop {
                    let mut buffer = [0u8; 1024];
                    match stream.read(&mut buffer) {
                        // A closed or errored connection that carries no request
                        // headers (a liveness probe or a reset) is skipped, not
                        // fatal: break with an empty length and continue serving.
                        Ok(0) | Err(_) => break 0,
                        Ok(n) => {
                            request.extend_from_slice(&buffer[..n]);
                            if let Some(index) =
                                request.windows(4).position(|chunk| chunk == b"\r\n\r\n")
                            {
                                break index + 4;
                            }
                        }
                    }
                };
                if header_end == 0 {
                    continue;
                }
                let content_length = parse_content_length(&request[..header_end]);
                while request.len() < header_end + content_length {
                    let mut buffer = [0u8; 1024];
                    match stream.read(&mut buffer) {
                        Ok(0) => break,
                        Ok(n) => request.extend_from_slice(&buffer[..n]),
                        Err(_) => break,
                    }
                }

                if request.starts_with(b"GET /models ") {
                    let body = r#"{"data":[{"id":"kvist-test-mock","meta":{"n_ctx":65536}}]}"#;
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    continue;
                }
                assert!(request.starts_with(b"POST /v1/chat/completions "));
                // The first turn proposes a single `write_file` tool call for the
                // fixture's test root: the broker authorizes it and the effect
                // loop dispatches the in-sandbox applier for it, so every
                // supervised run in this suite exercises the full effect path.
                // A scripted gateway instead proposes the configured tool call so
                // a test can drive the run loop through a specific broker outcome
                // (a surfaced decision, an in-policy dependency request, or an
                // out-of-policy dependency request that the broker surfaces as a
                // decision). Every later turn returns a final answer with no tool
                // calls so the multi-turn loop completes.
                serve_turn += 1;
                let body = if serve_turn == 1 {
                    match &script {
                        Some(ScriptedProposal::Decision { summary, why }) => {
                            let arguments = serde_json::json!({
                                "summary": summary,
                                "why": why,
                                "intent_reference": "CONTRACT.md#crate-layout",
                                "alternatives": [
                                    {"action":"Preserve the public layout","consequence":"The proposed feature needs an adapter."},
                                    {"action":"Change the crate layout","consequence":"Callers must change their imports."}
                                ],
                                "recommendation": "Preserve the layout to avoid breaking callers."
                            });
                            let body = serde_json::json!({
                                "model": "kvist-test-mock",
                                "choices": [{
                                    "finish_reason": "tool_calls",
                                    "index": 0,
                                    "message": {
                                        "role": "assistant",
                                        "content": "",
                                        "tool_calls": [{
                                            "id": "call_1",
                                            "type": "function",
                                            "function": {
                                                "name": "propose_decision",
                                                "arguments": arguments.to_string(),
                                            },
                                        }],
                                    },
                                }],
                            });
                            serde_json::to_string(&body).expect("encode scripted decision")
                        }
                        Some(ScriptedProposal::Dependency { name, origin }) => {
                            let arguments = serde_json::json!({
                                "name": name,
                                "origin": origin,
                            });
                            let body = serde_json::json!({
                                "model": "kvist-test-mock",
                                "choices": [{
                                    "finish_reason": "tool_calls",
                                    "index": 0,
                                    "message": {
                                        "role": "assistant",
                                        "content": "",
                                        "tool_calls": [{
                                            "id": "call_1",
                                            "type": "function",
                                            "function": {
                                                "name": "request_dependency",
                                                "arguments": arguments.to_string(),
                                            },
                                        }],
                                    },
                                }],
                            });
                            serde_json::to_string(&body).expect("encode scripted dependency")
                        }
                        None => {
                            // The default gateway proposes the `write_file` effect.
                            let body = serde_json::json!({
                                "model": "kvist-test-mock",
                                "choices": [{
                                    "finish_reason": "tool_calls",
                                    "index": 0,
                                    "message": {
                                        "role": "assistant",
                                        "content": "",
                                        "tool_calls": [{
                                            "id": "call_1",
                                            "type": "function",
                                            "function": {
                                                "name": "write_file",
                                                "arguments": serde_json::json!({
                                                    "destination": "tests/generated.rs",
                                                    "content": "#[test]\nfn generated() {}\n",
                                                }).to_string(),
                                            },
                                        }],
                                    },
                                }],
                            });
                            serde_json::to_string(&body).expect("encode default effect")
                        }
                    }
                } else {
                    let body = serde_json::json!({
                        "model": "kvist-test-mock",
                        "choices": [{
                            "finish_reason": "stop",
                            "index": 0,
                            "message": {
                                "role": "assistant",
                                "content": "Implementation complete.",
                            },
                        }],
                    });
                    serde_json::to_string(&body).expect("encode final answer")
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });
        LocalModel {
            address,
            stop,
            worker: Some(worker),
        }
    }
}

fn parse_content_length(head: &[u8]) -> usize {
    let text = match std::str::from_utf8(head) {
        Ok(text) => text,
        Err(_) => return 0,
    };
    text.lines()
        .find_map(|line| {
            let rest = line.trim().strip_prefix("Content-Length:")?;
            rest.trim().parse::<usize>().ok()
        })
        .unwrap_or(0)
}

/// Resolves a loopback model endpoint to inject into a fixture profile.
///
/// Precedence:
/// 1. `KVIST_TEST_MODEL_URL` when set to a loopback URL (explicit opt-in to any
///    specific real or mock endpoint).
/// 2. A hermetic loopback mock server (the default: deterministic, cost-free,
///    and independent of any live single-slot model).
///
/// Remote or non-loopback endpoints are never used, so the suite stays free of
/// cost and external fragility. The returned guard must be retained while the
/// injected endpoint stays reachable.
pub fn resolve_local_test_model() -> (String, Option<LocalModel>) {
    if let Ok(url) = std::env::var("KVIST_TEST_MODEL_URL")
        && (url.contains("127.0.0.1:") || url.contains("[::1]:"))
    {
        return (url, None);
    }
    let model = LocalModel::spawn(None);
    (
        format!("http://{}/v1/chat/completions", model.address),
        Some(model),
    )
}

/// Resolves a loopback model endpoint that proposes a specific scripted tool
/// call on its first turn, so a test can drive the run loop through a specific
/// broker outcome (a surfaced decision, an in-policy dependency request, or an
/// out-of-policy dependency request that the broker surfaces as a decision).
///
/// The `KVIST_TEST_MODEL_URL` override is honored only when it is set and
/// loopback; otherwise a hermetic scripted mock server is spawned. The returned
/// guard must be retained while the injected endpoint stays reachable.
pub fn resolve_scripted_test_model(script: ScriptedProposal) -> (String, Option<LocalModel>) {
    if let Ok(url) = std::env::var("KVIST_TEST_MODEL_URL")
        && (url.contains("127.0.0.1:") || url.contains("[::1]:"))
    {
        return (url, None);
    }
    let model = LocalModel::spawn(Some(script));
    (
        format!("http://{}/v1/chat/completions", model.address),
        Some(model),
    )
}

/// The manifest directory of the crate under test for the current
/// invocation.
///
/// Cargo sets `CARGO_MANIFEST_DIR` in the test process environment at run
/// time, so it stays correct even when a previously built test binary is
/// reused after the repository has moved (for example a build from a
/// temporary checkout served by a shared target directory). The
/// compile-time `env!` value is only a fallback for running the test binary
/// outside of cargo.
fn manifest_dir() -> PathBuf {
    std::env::var("CARGO_MANIFEST_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(env!("CARGO_MANIFEST_DIR")))
}

pub fn repository_root() -> PathBuf {
    let manifest = manifest_dir();
    if manifest.join("VISION.md").is_file() {
        manifest
    } else if manifest
        .parent()
        .is_some_and(|parent| parent.join("VISION.md").is_file())
    {
        manifest.parent().expect("manifest parent").to_path_buf()
    } else {
        panic!(
            "cannot locate the Kvist repository root from {}",
            manifest.display()
        );
    }
}

pub fn temporary_directory(prefix: &str) -> TempDir {
    Builder::new()
        .prefix(prefix)
        .tempdir()
        .expect("create operating-system temporary directory")
}

pub fn run_kvist(project: &Path, arguments: &[&str]) -> Output {
    // A null stdin keeps the child deterministically non-interactive, so a
    // blank-task `task run` can never reach a live confirmation prompt.
    Command::new(env!("CARGO_BIN_EXE_kvist"))
        .args(arguments)
        .current_dir(project)
        .stdin(Stdio::null())
        .output()
        .expect("run kvist")
}

pub fn run_kvist_with_path(project: &Path, arguments: &[&str], path: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_kvist"))
        .args(arguments)
        .current_dir(project)
        .env("PATH", path)
        .stdin(Stdio::null())
        .output()
        .expect("run kvist with controlled PATH")
}

pub fn run(program: &str, arguments: &[&str], directory: &Path) -> Output {
    Command::new(program)
        .args(arguments)
        .current_dir(directory)
        .env("LC_ALL", "C")
        .env("LANG", "C")
        .output()
        .unwrap_or_else(|error| panic!("run {program}: {error}"))
}

pub fn git(project: &Path, arguments: &[&str]) -> Output {
    run("git", arguments, project)
}

pub fn assert_success(output: &Output, operation: &str) {
    assert!(
        output.status.success(),
        "{operation} failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

pub fn output_text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

pub fn sha256_bytes(bytes: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

pub fn sha256_file(path: &Path) -> String {
    sha256_bytes(&fs::read(path).expect("read digest input"))
}

pub fn verification_scopes(project: &Path) -> Value {
    fn tree(path: &Path) -> String {
        let mut bytes = Vec::new();
        let kind = if path.is_file() {
            let content = fs::read(path).unwrap();
            bytes.extend_from_slice(&(content.len() as u64).to_be_bytes());
            bytes.extend_from_slice(&content);
            "file"
        } else if path.is_dir() {
            let mut entries: Vec<_> = fs::read_dir(path).unwrap().map(Result::unwrap).collect();
            entries.sort_by_key(|entry| entry.file_name());
            bytes.extend_from_slice(&(entries.len() as u64).to_be_bytes());
            for entry in entries {
                let name = entry.file_name();
                let name = name.to_str().unwrap();
                let digest = tree(&entry.path());
                for field in [name, &digest] {
                    bytes.extend_from_slice(&(field.len() as u64).to_be_bytes());
                    bytes.extend_from_slice(field.as_bytes());
                }
            }
            "directory"
        } else {
            assert!(!path.exists());
            "absent"
        };
        let mut material = b"kvist.scope-tree.v1\0".to_vec();
        material.extend_from_slice(&(kind.len() as u64).to_be_bytes());
        material.extend_from_slice(kind.as_bytes());
        material.extend_from_slice(&(bytes.len() as u64).to_be_bytes());
        material.extend_from_slice(&bytes);
        sha256_bytes(&material)
    }

    json!({
        "src": tree(&project.join("maerg/src")),
        "tests": tree(&project.join("maerg/tests")),
        "contract_tests": tree(&project.join("tests/maerg")),
        "manifest": tree(&project.join("maerg/Cargo.toml")),
        "lockfile": tree(&project.join("Cargo.lock")),
        "build_script": tree(&project.join("maerg/build.rs")),
    })
}

fn write_artifact_template(directory: &Path, template_path: &str) {
    let template = maerg::artifacts::root_artifacts()
        .iter()
        .find(|artifact| artifact.relative_path == template_path)
        .expect("native fixture artifact template");
    let filename = Path::new(template_path)
        .file_name()
        .expect("template filename");
    let mut contents = template.contents.to_owned();
    if template_path == "src/REQUIREMENTS.md" {
        contents.push_str(
            "\n### REQ-SUPERVISED-EXECUTION\n\nExercise controlled task execution, retained evidence and explicit human disposition.\n",
        );
    }
    fs::write(directory.join(filename), contents).expect("write fixture artifact template");
}

fn queue(maerg: &Path, status: &str, recovery_state: &str) -> String {
    let completed_at = if status == "completed" {
        "\"2026-09-01T20:30:00Z\""
    } else {
        "null"
    };
    format!(
        r#"schema_version: 1
component:
  requirements_revision: "{}"
  contract_revision: "{}"
  design_revision: "{}"
  parent_contract: null
  revalidation:
    state: current
    checked_at: "2026-09-01T20:30:00Z"
    stale_since: null
    causes: []
tasks:
  - id: "write-tests"
    title: "Write fixture tests"
    description: "Define the fixture coverage before implementation."
    context: "The recovery fixture needs a completed lifecycle predecessor."
    purpose: "Keep every fixture queue valid under lifecycle validation."
    expected_outcome: "The prerequisite test task is complete."
    kind: test
    status: completed
    depends_on: []
    requirements:
      - "REQUIREMENTS.md#REQ-SUPERVISED-EXECUTION"
    timestamps:
      created_at: "2026-09-01T20:30:00Z"
      updated_at: "2026-09-01T20:30:00Z"
      completed_at: "2026-09-01T20:30:00Z"
    blocked_reason: null
    recovery_state: null
  - id: "{TASK_ID}"
    title: "Implement fixture"
    description: "Implement only the accepted fixture scope."
    context: "The dogfooding boundary test owns this isolated repository."
    purpose: "Exercise supervised execution and exact acceptance."
    expected_outcome: "The attempt remains pending until explicit human finalization."
    kind: implementation
    status: {status}
    depends_on:
      - "write-tests"
    requirements:
      - "REQUIREMENTS.md#REQ-SUPERVISED-EXECUTION"
    timestamps:
      created_at: "2026-09-01T20:30:00Z"
      updated_at: "2026-09-01T20:30:00Z"
      completed_at: {completed_at}
    blocked_reason: null
    recovery_state: {recovery_state}
"#,
        sha256_file(&maerg.join("REQUIREMENTS.md")),
        sha256_file(&maerg.join("CONTRACT.md")),
        sha256_file(&maerg.join("DESIGN.md")),
    )
}

pub fn task_block<'a>(queue: &'a str, task_id: &str) -> &'a str {
    let marker = format!("  - id: \"{task_id}\"");
    let (_, task_and_following) = queue
        .split_once(&marker)
        .unwrap_or_else(|| panic!("queue must contain task `{task_id}`"));
    task_and_following
        .split("\n  - id: ")
        .next()
        .expect("task block must end at the next declaration or end of queue")
}

pub fn add_independent_ready_implementation_task(project: &Path) {
    let queue_path = project.join("maerg/TODOS.yaml");
    let mut queue = fs::read_to_string(&queue_path).expect("read fixture queue");
    queue.push_str(
        r#"  - id: "independent-implementation"
    title: "Implement independent fixture"
    description: "Exercise a legal unrelated queue mutation."
    context: "The completed test predecessor makes this task independently ready."
    purpose: "Prove a fenced sibling prevents component-wide queue rewrites."
    expected_outcome: "The task remains independently runnable once recovery completes."
    kind: implementation
    status: pending
    depends_on:
      - "write-tests"
    requirements:
      - "REQUIREMENTS.md#REQ-SUPERVISED-EXECUTION"
    timestamps:
      created_at: "2026-09-01T20:30:00Z"
      updated_at: "2026-09-01T20:30:00Z"
      completed_at: null
    blocked_reason: null
    recovery_state: null
"#,
    );
    fs::write(queue_path, queue).expect("add independent fixture task");
}

fn create_child(maerg: &Path, name: &str, package: &str) {
    let child = maerg.join(name);
    fs::create_dir_all(child.join("src")).expect("create child source directory");
    for artifact in ["REQUIREMENTS.md", "CONTRACT.md", "DESIGN.md", "IMPL.md"] {
        write_artifact_template(&child, &format!("src/{artifact}"));
    }
    let child_queue = format!(
        r#"schema_version: 1
component:
  requirements_revision: "{}"
  contract_revision: "{}"
  design_revision: "{}"
  parent_contract:
    path: "../CONTRACT.md"
    revision: "{}"
  revalidation:
    state: current
    checked_at: "2026-09-01T20:30:00Z"
    stale_since: null
    causes: []
tasks: []
"#,
        sha256_file(&child.join("REQUIREMENTS.md")),
        sha256_file(&child.join("CONTRACT.md")),
        sha256_file(&child.join("DESIGN.md")),
        sha256_file(&maerg.join("CONTRACT.md")),
    );
    fs::write(child.join("TODOS.yaml"), child_queue).expect("write child queue");
    fs::write(
        child.join("Cargo.toml"),
        format!("[package]\nname = \"{package}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n"),
    )
    .expect("write child manifest");
    fs::write(child.join("src/lib.rs"), "pub fn fixture() {}\n").expect("write child source");
    fs::create_dir(child.join("tests")).expect("create child tests");
}

/// Write the controlled test sandbox runner script.
///
/// This script simulates probe and effect results for workflow assertions.
/// Real sandbox enforcement is exercised separately by the protocol tests.
fn write_controlled_runner(project: &Path, external_tools: &Path, backend: &Path) -> PathBuf {
    let runner = external_tools.join("controlled-galla");
    let request_log = external_tools.join("runner-request.json");
    let script = format!(
        r#"#!/usr/bin/bash
set -eu
if [ "${{1-}}" = "--kvist-sandbox-probe-v1" ]; then
  runner_digest=$(sha256sum "$0" | cut -d' ' -f1)
  backend_digest=$(sha256sum "{backend}" | cut -d' ' -f1)
  printf '{{"protocol":"kvist-sandbox-probe-v1","protocol_version":1,"runner":{{"path":"%s","digest":"sha256:%s"}},"backend":{{"kind":"bubblewrap","path":"{backend}","digest":"sha256:%s"}},"capabilities":{{"namespaces":{{"mount":true,"network":true,"pid":true,"ipc":true,"uts":true,"user":true}},"new_session":true,"parent_death_signal":true}}}}\n' "$0" "$runner_digest" "$backend_digest"
  exit 0
fi
cat > "{request_log}"
if grep -q 'authoring-apply' "{request_log}"; then
  printf 'started\n' > "{project}/maerg/tests/supervised-run-started"
  printf '#[test]\nfn generated() {{}}\n' > "{project}/maerg/tests/generated.rs"
  printf '%s\n' '{{"result":"applied","call_id":"call_1","tool":"write_file","destination":"tests/generated.rs"}}'
fi
"#,
        backend = backend.display(),
        request_log = request_log.display(),
        project = project.display(),
    );
    fs::write(&runner, script).expect("write controlled sandbox runner");
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&runner, fs::Permissions::from_mode(0o755))
        .expect("make controlled sandbox runner executable");
    runner
}

pub fn create_target_project(status: &str) -> TargetProject {
    create_target_project_with_model(status, resolve_local_test_model)
}

/// Creates a fixture project whose mock model gateway proposes a specific
/// scripted tool call on its first turn, so a test can drive the run loop
/// through a specific broker outcome (a surfaced decision, an in-policy
/// dependency request, or an out-of-policy dependency request that the broker
/// surfaces as a decision).
pub fn create_scripted_target_project(status: &str, script: ScriptedProposal) -> TargetProject {
    create_target_project_with_model(status, || resolve_scripted_test_model(script.clone()))
}

fn create_target_project_with_model(
    status: &str,
    resolve_model: impl Fn() -> (String, Option<LocalModel>),
) -> TargetProject {
    let project = temporary_directory("project-");
    let external_tools = temporary_directory("dogfood-tools-");
    for artifact in ["VISION.md", "ARCHITECTURE.md", "ROOT_CONTRACT.md"] {
        write_artifact_template(project.path(), artifact);
    }
    fs::create_dir(project.path().join("docs")).expect("create docs");
    fs::create_dir_all(project.path().join("maerg/src")).expect("create maerg source");
    fs::create_dir(project.path().join("maerg/tests")).expect("create maerg tests");
    let maerg = project.path().join("maerg");
    for artifact in ["REQUIREMENTS.md", "CONTRACT.md", "DESIGN.md", "IMPL.md"] {
        write_artifact_template(&maerg, &format!("src/{artifact}"));
    }
    fs::write(maerg.join("TODOS.yaml"), queue(&maerg, status, "null")).expect("write maerg queue");
    fs::write(
        maerg.join("Cargo.toml"),
        r#"[package]
name = "dogfood-fixture"
version = "0.1.0"
edition = "2024"

[workspace]
members = [".", "sav", "galla"]
resolver = "3"
"#,
    )
    .expect("write maerg manifest");
    fs::write(maerg.join("Cargo.lock"), "version = 4\n").expect("write lockfile");
    fs::write(maerg.join("src/lib.rs"), "pub fn existing() {}\n").expect("write maerg source");
    create_child(&maerg, "sav", "fixture-sav");
    create_child(&maerg, "galla", "fixture-galla");
    let backend = fs::canonicalize("/usr/bin/true").expect("resolve the test backend");
    let runner = write_controlled_runner(project.path(), external_tools.path(), &backend);
    let (model_endpoint, local_model) = resolve_model();
    let base_url = model_endpoint
        .strip_suffix("/v1/chat/completions")
        .unwrap_or(&model_endpoint);
    fs::write(
        project.path().join("providers.toml"),
        format!(
            r#"schema_version = 1
[profiles.fixture.backend]
kind = "native"
provider = "llama-server"
base_url = "{base_url}"
model = "kvist-test-mock"
context_limit = 65536
response_reserve = 1024
"#
        ),
    )
    .expect("write shared fixture profile");
    fs::write(
        project.path().join("kvist.toml"),
        format!(
            r##"schema_version = 1
component_root = "maerg"

[review]
required = false

[vcs]
kind = "git"

[agent.registry]
path = "providers.toml"

[agent.roles.developer]
profile = "fixture"
timeout_seconds = 5
max_output_bytes = 65536

[sandbox]
schema_version = 1
runner = "{}"
backend = "{}"
network = "deny"
environment_allowlist = ["PATH"]
mount = "component"

[test_policy]
schema_version = 1
working_directory = "component"
environment_allowlist = ["PATH"]
timeout_seconds = 5
max_output_bytes = 65536

[[test_policy.commands]]
component = "."
command = "/usr/bin/bash -c : verify-generated"
"##,
            runner.display(),
            backend.display()
        ),
    )
    .expect("write project configuration");

    assert_success(&git(project.path(), &["init", "--quiet"]), "git init");
    assert_success(
        &git(
            project.path(),
            &["config", "user.name", "Kvist Boundary Tests"],
        ),
        "configure git name",
    );
    assert_success(
        &git(
            project.path(),
            &["config", "user.email", "tests@example.invalid"],
        ),
        "configure git email",
    );
    assert_success(&git(project.path(), &["add", "--all"]), "stage fixture");
    assert_success(
        &git(
            project.path(),
            &[
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--quiet",
                "-m",
                "fixture base",
            ],
        ),
        "commit fixture",
    );
    TargetProject {
        project,
        external_tools,
        local_model,
    }
}

pub fn write_ambiguous_attempt(project: &Path) {
    let maerg = project.join("maerg");
    fs::write(
        maerg.join("TODOS.yaml"),
        queue(
            &maerg,
            "in-progress",
            &format!(
                "{{ state: fenced, attempt_id: \"{ATTEMPT_ID}\", reason: \"ambiguous-effects\" }}"
            ),
        ),
    )
    .expect("write fenced queue");
    let attempts = maerg.join(".kvist-attempts");
    fs::create_dir_all(&attempts).expect("create attempt journal directory");
    let pre_queue = git(project, &["show", "HEAD:maerg/TODOS.yaml"]);
    assert_success(&pre_queue, "read pre-attempt queue");
    let event = json!({
        "schema_version": 1,
        "attempt_id": ATTEMPT_ID,
        "task_id": TASK_ID,
        "phase": "prepared",
        "pre_queue_digest": sha256_bytes(&pre_queue.stdout),
        "intended_post_queue_digest": sha256_file(&maerg.join("TODOS.yaml")),
        "policy_identity": sha256_bytes(b"policy"),
        "runner_identity": sha256_bytes(b"runner"),
        "approved_write_scope": [{
            "path": "maerg/tests",
            "pre_digest": sha256_bytes(b"empty")
        }]
    });
    fs::write(
        attempts.join(format!("{TASK_ID}.jsonl")),
        format!("{event}\n"),
    )
    .expect("write ambiguous attempt");
    fs::write(maerg.join("tests/uncertain.rs"), "// uncertain effect\n")
        .expect("write ambiguous source effect");
}

pub fn write_finalizable_attempt(project: &Path, verification_success: bool) {
    let maerg = project.join("maerg");
    fs::write(
        maerg.join("TODOS.yaml"),
        queue(&maerg, "in-progress", "null"),
    )
    .expect("write in-progress queue");
    fs::write(
        maerg.join("tests/generated.rs"),
        "#[test]\nfn generated() {}\n",
    )
    .expect("write scoped task result");
    let attempts = maerg.join(".kvist-attempts");
    fs::create_dir_all(&attempts).expect("create attempt journal directory");
    let changes = json!([{
        "path": "maerg/tests/generated.rs",
        "operation": "create",
        "pre_digest": Value::Null,
        "post_digest": sha256_file(&maerg.join("tests/generated.rs"))
    }]);
    let events = [
        json!({
            "schema_version": 1,
            "attempt_id": ATTEMPT_ID,
            "task_id": TASK_ID,
            "phase": "prepared",
            "pre_queue_digest": sha256_bytes(
                &git(project, &["show", "HEAD:maerg/TODOS.yaml"]).stdout
            ),
            "intended_post_queue_digest": sha256_file(&maerg.join("TODOS.yaml")),
            "policy_identity": sha256_bytes(b"maerg-approved-policy"),
            "runner_identity": sha256_bytes(b"maerg-approved-runner"),
            "approved_write_scope": [{
                "path": "maerg/tests",
                "pre_digest": sha256_bytes(b"empty")
            }]
        }),
        json!({
            "schema_version": 1,
            "attempt_id": ATTEMPT_ID,
            "task_id": TASK_ID,
            "phase": "execution-finished",
            "result": "success",
            "changes": changes
        }),
        json!({
            "schema_version": 1,
            "attempt_id": ATTEMPT_ID,
            "task_id": TASK_ID,
            "phase": "verification-finished",
            "result": if verification_success { "success" } else { "failure" },
            "exit_code": if verification_success { 0 } else { 1 },
            "source_scopes": verification_scopes(project)
        }),
        json!({
            "schema_version": 1,
            "attempt_id": ATTEMPT_ID,
            "task_id": TASK_ID,
            "phase": "pending-human-disposition"
        }),
    ];
    fs::write(
        attempts.join(format!("{TASK_ID}.jsonl")),
        events
            .iter()
            .map(|event| format!("{event}\n"))
            .collect::<String>(),
    )
    .expect("write finalizable attempt");
}

pub fn runner_path() -> PathBuf {
    static RUNNER: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    RUNNER.get_or_init(resolve_runner_path).clone()
}

fn resolve_runner_path() -> PathBuf {
    let mut candidates = Vec::new();
    if let Some(path) = std::env::var_os("KVIST_GALLA_TEST_BIN") {
        candidates.push(PathBuf::from(path));
    }
    if let Some(path) = option_env!("CARGO_BIN_EXE_galla") {
        candidates.push(PathBuf::from(path));
    }
    if let Some(path) = option_env!("CARGO_BIN_EXE_galla") {
        candidates.push(PathBuf::from(path));
    }
    let root = repository_root();
    if let Ok(executable) = std::env::current_exe()
        && let Some(debug_directory) = executable.parent().and_then(Path::parent)
    {
        candidates.push(debug_directory.join("galla"));
        candidates.push(debug_directory.join("galla"));
    }
    // The test binary may live in a build-script `out/` directory (for example
    // when sccache restores a cached artifact) rather than the normal `deps/`
    // directory, in which case `CARGO_BIN_EXE_galla` and `CARGO_TARGET_DIR`
    // are both absent. Walk up every ancestor of the test binary and consider
    // a `galla` executable sitting alongside it, so the freshly built runner
    // is found regardless of where the harness placed this test.
    if let Ok(executable) = std::env::current_exe() {
        let mut ancestor = executable.parent().map(PathBuf::from);
        while let Some(directory) = ancestor {
            candidates.push(directory.join("galla"));
            ancestor = directory.parent().map(PathBuf::from);
        }
    }
    if let Some(target) = std::env::var_os("CARGO_TARGET_DIR") {
        candidates.push(PathBuf::from(&target).join("debug/galla"));
        candidates.push(PathBuf::from(target).join("debug/galla"));
    }
    for relative in [
        "maerg/target/debug/galla",
        "maerg/target/debug/galla",
        "target/debug/galla",
        "target/debug/galla",
    ] {
        candidates.push(root.join(relative));
    }
    let canonical_worktree = repository_root()
        .canonicalize()
        .expect("canonical test worktree");

    if let Some(outside) = candidates.iter().find(|path| {
        fs::symlink_metadata(path)
            .ok()
            .and_then(|metadata| {
                path.canonicalize().ok().map(|canonical| {
                    metadata.file_type().is_file()
                        && !metadata.file_type().is_symlink()
                        && !canonical.starts_with(&canonical_worktree)
                })
            })
            .unwrap_or(false)
    }) {
        return outside.clone();
    }

    // If the sandbox runner binary has not been built yet (e.g. running only `-p kvist`),
    // build it automatically so the boundary test can stage and execute it.
    if !candidates.iter().any(|p| p.is_file()) {
        let _ = Command::new("cargo")
            .args(["build", "-p", "galla", "--bin", "galla"])
            .current_dir(repository_root())
            .status();
    }

    // When running tests without an explicit external installation (e.g. `cargo test` in a
    // fresh checkout or CI), automatically stage the compiled target binary into an isolated
    // temporary directory outside the worktree. This satisfies the regular-file, non-worktree
    // boundary constraint cleanly and automatically.
    for path in &candidates {
        if let Ok(metadata) = fs::symlink_metadata(path)
            && metadata.file_type().is_file()
            && !metadata.file_type().is_symlink()
        {
            use std::os::unix::fs::PermissionsExt;
            let staged_dir =
                std::env::temp_dir().join(format!("kvist-test-sandbox-bin-{}", std::process::id()));
            let _ = fs::create_dir_all(&staged_dir);
            let staged_runner = staged_dir.join("galla");
            let tmp_staged = staged_dir.join(format!("tmp-runner-{}", std::process::id()));
            if let Ok(bytes) = fs::read(path)
                && fs::write(&tmp_staged, &bytes).is_ok()
            {
                let _ = fs::set_permissions(&tmp_staged, fs::Permissions::from_mode(0o755));
                let _ = fs::rename(&tmp_staged, &staged_runner);
                if let Ok(canonical) = staged_runner.canonicalize()
                    && !canonical.starts_with(&canonical_worktree)
                {
                    return staged_runner;
                }
            }
        }
    }

    panic!(
        "the real Bubblewrap sandbox runner is not installed outside the selected \
         worktree; build galla and set KVIST_GALLA_TEST_BIN \
         to its installed regular-file executable"
    )
}

pub fn probe_runner() -> Value {
    let runner = runner_path();
    let mut attempts = 0;
    let output = loop {
        match Command::new(&runner)
            .arg("--kvist-sandbox-probe-v1")
            .env_clear()
            .output()
        {
            Ok(output) => break output,
            Err(ref error)
                if (error.kind() == std::io::ErrorKind::ExecutableFileBusy
                    || error.raw_os_error() == Some(26))
                    && attempts < 10 =>
            {
                attempts += 1;
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(source) => panic!("run real sandbox probe: {source:?}"),
        }
    };
    assert_success(&output, "real Bubblewrap sandbox probe");
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "sandbox probe must emit one canonical JSON object: {error}; stdout was {:?}",
            String::from_utf8_lossy(&output.stdout)
        )
    })
}

pub fn run_runner_request(request: &Value) -> Output {
    let runner = runner_path();
    let mut attempts = 0;
    let mut child = loop {
        match Command::new(&runner)
            .arg("--kvist-sandbox-request-v1")
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
        {
            Ok(child) => break child,
            Err(ref error)
                if (error.kind() == std::io::ErrorKind::ExecutableFileBusy
                    || error.raw_os_error() == Some(26))
                    && attempts < 10 =>
            {
                attempts += 1;
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(source) => panic!("start real sandbox runner: {source:?}"),
        }
    };
    // The runner verifies the command and mount-plan identities against the
    // actual argv and grants using the canonical encoding, so recompute them
    // from the final request shape before sending. Only finalize when the
    // request parses to the typed shape: the negative tests deliberately send
    // legacy or malformed requests that must reach the runner's own parser to
    // be rejected for the right reason, and the backend digest is checked
    // before these identities, so auto-finalizing cannot mask a negative case.
    let mut request = request.clone();
    if let Ok(parsed) = serde_json::from_value::<galla::protocol::SandboxRequest>(request.clone()) {
        request["identities"]["command"] = json!(galla::protocol::command_identity(&parsed.argv));
        request["identities"]["mount_plan"] =
            json!(galla::protocol::mount_plan_identity(&parsed.grants));
    }
    child
        .stdin
        .take()
        .expect("runner stdin")
        .write_all(&serde_json::to_vec(&request).expect("encode request"))
        .expect("write sandbox request");
    child.wait_with_output().expect("wait for sandbox runner")
}

pub fn toolchain_grant() -> Value {
    json!({
        "source": "/usr",
        "destination": "/usr",
        "access": "read-only",
        "purpose": "toolchain",
        "identity": sha256_bytes(b"approved-host-usr-toolchain")
    })
}

pub fn base_request(fixture: &Path, phase: &str, argv: &[&str]) -> Value {
    let probe = probe_runner();
    let runner_digest = probe
        .pointer("/runner/digest")
        .and_then(Value::as_str)
        .expect("probe runner.digest");
    let backend_path = probe
        .pointer("/backend/path")
        .and_then(Value::as_str)
        .expect("probe backend.path");
    let backend_digest = probe
        .pointer("/backend/digest")
        .and_then(Value::as_str)
        .expect("probe backend.digest");
    json!({
        "protocol": "kvist-sandbox-request-v1",
        "protocol_version": 1,
        "phase": phase,
        "argv": argv,
        "working_directory": "/workspace/component",
        "environment": {
            "HOME": "/workspace/home",
            "PATH": "/usr/bin"
        },
        "network": {
            "mode": "deny",
            "allowed_sources": []
        },
        "resources": {
            "wall_time_ms": 5000,
            "max_output_bytes": 65536,
            "max_processes": 16,
            "max_files": 256,
            "max_file_bytes": 1048576,
            "max_scratch_bytes": 1048576
        },
        "identities": {
            "runner": runner_digest,
            "backend": {
                "kind": "bubblewrap",
                "path": backend_path,
                "digest": backend_digest
            },
            "policy": sha256_bytes(b"policy"),
            "toolchain": sha256_bytes(b"toolchain"),
            "command": sha256_bytes(serde_json::to_string(argv).expect("argv").as_bytes()),
            "mount_plan": sha256_bytes(fixture.to_string_lossy().as_bytes())
        },
        "grants": [
            {
                "source": fixture.join("REQUIREMENTS.md").canonicalize().expect("requirements"),
                "destination": "/workspace/component/REQUIREMENTS.md",
                "access": "read-only",
                "purpose": "context",
                "identity": sha256_file(&fixture.join("REQUIREMENTS.md"))
            },
            {
                "source": fixture.join("tests").canonicalize().expect("tests"),
                "destination": "/workspace/component/tests",
                "access": "read-write",
                "purpose": "authoring",
                "identity": sha256_bytes(b"approved-tests-directory")
            },
            toolchain_grant(),
            {
                "source": fixture.join("scratch").canonicalize().expect("scratch"),
                "destination": "/workspace/scratch",
                "access": "read-write",
                "purpose": "scratch",
                "identity": sha256_bytes(b"attempt-scratch")
            }
        ],
        "toolchain": {
            "kind": "system",
            "identity": sha256_bytes(b"toolchain"),
            "root": "/usr"
        },
        "cache": null,
        "scratch": {
            "destination": "/workspace/scratch",
            "identity": sha256_bytes(b"attempt-scratch")
        }
    })
}

pub fn sandbox_fixture() -> TempDir {
    let fixture = temporary_directory("sandbox-");
    fs::create_dir(fixture.path().join("tests")).expect("create writable tests");
    fs::create_dir(fixture.path().join("scratch")).expect("create scratch");
    fs::create_dir_all(fixture.path().join("runtime-bin")).expect("create runtime bin");
    fs::create_dir_all(fixture.path().join("child/src")).expect("create child implementation");
    fs::create_dir(fixture.path().join(".git")).expect("create protected Git metadata");
    fs::create_dir(fixture.path().join(".kvist")).expect("create protected evidence");
    fs::write(fixture.path().join("REQUIREMENTS.md"), "protected intent\n").expect("write intent");
    fs::write(fixture.path().join("TODOS.yaml"), "protected queue\n").expect("write queue");
    fs::write(fixture.path().join("IMPL.md"), "protected record\n").expect("write record");
    fs::write(fixture.path().join(".git/index"), "protected git index\n").expect("write Git state");
    fs::write(
        fixture.path().join(".kvist/evidence.json"),
        "protected evidence\n",
    )
    .expect("write evidence");
    fs::write(fixture.path().join("child/src/lib.rs"), "protected child\n")
        .expect("write child implementation");
    fixture
}
