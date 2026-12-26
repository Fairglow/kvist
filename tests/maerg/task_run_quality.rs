//! Public contract: a nonzero approved verification result must not
//! complete the selected task.
//!
//! The fixture drives `kvist task run` end to end. A scripted model writes
//! one file; the approved test-policy check then inspects that file and
//! exits nonzero. The selected task must be held (blocked) with its
//! dependent still pending and attempt evidence recorded, and only after
//! the same check is made to pass may a recovered run complete it.
//! The fixture selects the `manual` checkpoint policy, so neither the
//! failed run nor the successful retry may create a checkpoint commit,
//! and the authored file must survive the held run for the retry.

use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::mpsc,
    thread,
    time::Duration,
};

const MODEL: &str = "quality-fixture-model";

#[test]
fn contract_task_run_quality() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let project = Project::with_setup(
        &format!("http://{}", listener.local_addr().unwrap()),
        131_072,
        install_quality_runner,
    );
    let queue = |status: &str| {
        let parsed = maerg::task_queue::parse(&project.queue()).unwrap();
        let task = parsed.tasks.iter().find(|task| task.id == "first").unwrap();
        let value = serde_json::to_value(task).unwrap();
        assert_eq!(value["status"], status, "first task: {value}");
        let dependent = parsed
            .tasks
            .iter()
            .find(|task| task.id == "second")
            .unwrap();
        assert_eq!(
            serde_json::to_value(dependent).unwrap()["status"],
            "pending",
            "dependent task must stay pending while the selected task is held"
        );
    };
    let log =
        || fs::read_to_string(project.scratch.path().join("verification.log")).unwrap_or_default();
    let head = || {
        let output = project
            .command("git")
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap();
        assert!(output.status.success(), "git rev-parse HEAD: {output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    let baseline_head = head();

    let (stop, provider) = quality_model(listener.try_clone().unwrap());
    let output = project.run(&["task", "run", "src"]);
    drop(stop);
    let _requests = provider.join().unwrap();
    let diagnostic = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    // The approved check ran after authoring and reported failure; the
    // selected task must not complete, and its dependent must not advance.
    // Bounded repair rounds may re-run the check, so require at least one
    // failure and no pass rather than an exact count.
    let reds = log().lines().filter(|line| *line == "src red").count();
    assert!(reds >= 1, "approved check never ran: {diagnostic}");
    assert!(!log().contains("green"), "check passed: {diagnostic}");
    queue("blocked");
    assert!(
        diagnostic.contains("Starting task `first`"),
        "run must report progress for the selected task:\n{diagnostic}"
    );
    assert!(
        diagnostic.to_ascii_lowercase().contains("blocked") && diagnostic.contains("first"),
        "diagnostics must record the held task:\n{diagnostic}"
    );
    // Under the fixture's `manual` checkpoint policy the held run creates
    // no checkpoint commit, but the authored file is retained so the
    // retry can verify the same change.
    assert_eq!(
        head(),
        baseline_head,
        "a held run under commit = \"manual\" must not create a checkpoint commit"
    );
    assert_eq!(
        fs::read_to_string(project.root.join("src/src/result.txt")).unwrap(),
        "authored by fixture\n",
        "the authored file must be retained after the held run"
    );
    let attempts = project.root.join("src/.kvist-attempts");
    let attempt_entry = fs::read_dir(&attempts)
        .unwrap_or_else(|error| panic!("attempt evidence directory missing: {error}"))
        .filter_map(Result::ok)
        .find(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .unwrap_or_else(|| panic!("no attempt evidence retained for the held run"));
    let attempt_evidence = fs::read_to_string(attempt_entry.path()).unwrap();
    assert!(
        !attempt_evidence.trim().is_empty(),
        "attempt evidence must record diagnostics for the held run"
    );

    // Flip the approved check to green without touching the authored file,
    // recover the task to pending, and rerun. Completion is now possible,
    // and the check must run again from scratch.
    fs::write(project.scratch.path().join("quality-green"), "").unwrap();
    project.checked(&["task", "transition", "src", "first", "pending"]);
    let (stop, provider) = quality_model(listener);
    let retry = project.run(&["task", "run", "src"]);
    drop(stop);
    let _requests = provider.join().unwrap();
    assert!(retry.status.success(), "{retry:?}");
    assert!(
        log().lines().any(|line| line == "src green"),
        "retry must run the approved check again: {retry:?}\nlog:\n{}",
        log()
    );
    let retry_diagnostic = format!(
        "{}\n{}",
        String::from_utf8_lossy(&retry.stdout),
        String::from_utf8_lossy(&retry.stderr)
    );
    assert!(
        retry_diagnostic.contains("Starting task `first`"),
        "retry must report progress for the selected task:\n{retry_diagnostic}"
    );
    let parsed = maerg::task_queue::parse(&project.queue()).unwrap();
    let first = parsed.tasks.iter().find(|task| task.id == "first").unwrap();
    assert_eq!(
        serde_json::to_value(first).unwrap()["status"],
        "completed",
        "the selected task must complete once the approved check passes"
    );
    // `manual` checkpoint policy: completion alone creates no commit.
    assert_eq!(
        head(),
        baseline_head,
        "a completed run under commit = \"manual\" must not create a checkpoint commit"
    );
    assert_eq!(
        fs::read_to_string(project.root.join("src/src/result.txt")).unwrap(),
        "authored by fixture\n",
        "the retry must verify the retained authored file"
    );
    assert!(
        attempts.is_dir(),
        "attempt evidence must survive recovery and completion"
    );
}

fn install_quality_runner(project: &Project) {
    let scratch = project.scratch.path();
    let verify = scratch.join("fixture-check");
    write_executable(
        &verify,
        &format!(
            r#"#!/bin/sh
set -eu
log='{log}'
sentinel='{sentinel}'
[ "$(cat '{root}/'"$1"/src/result.txt)" = 'authored by fixture' ]
if [ -f "$sentinel" ]; then
    printf '%s green\n' "$1" >> "$log"
    exit 0
fi
printf 'fixture-check FAILED: quality gate rejected the authored change\n' >&2
printf '%s red\n' "$1" >> "$log"
exit 1
"#,
            log = scratch.join("verification.log").display(),
            sentinel = scratch.join("quality-green").display(),
            root = project.root.display(),
        ),
    );
    let runner = scratch.join("probe-only-runner");
    let probe = fs::read_to_string(&runner).unwrap();
    write_executable(
        &runner,
        &probe.replace(
            "#!/bin/sh\n",
            &format!(
                r#"#!/bin/sh
if [ "$1" = "--kvist-sandbox-request-v1" ]; then
    request="$* $(cat)"
    case "$request" in
        *fixture-check*) exec '{verify}' src ;;
        *'"cargo","check"'*|*'"cargo","clippy"'*|*'"cargo","build"'*|*'"cargo","test"'*)
            # Rust quality stages run against the fixture's empty
            # crate; they are not the approved test-policy check.
            # Accept them as passing so the fixture's own check
            # (fixture-check) remains the deciding gate.
            exit 0 ;;
        *'"phase":"authoring"'*)
            dir='{root}/src'
            intent=$(printf '%s\n' "$request" | tr '{{}}' '\n' |
                sed -n '\|"/workspace/authoring/intent.json"|s|.*"source":"\([^"]*\)".*|\1|p')
            case "$intent" in
                "$dir"/*) exec '{kvist}' authoring-apply --component "$dir" --intent-file "$intent" ;;
                *) printf 'missing local authoring intent\n' >&2; exit 1 ;;
            esac ;;
        *) printf 'unexpected fixture command\n' >&2; exit 1 ;;
    esac
fi
"#,
                verify = verify.display(),
                root = project.root.display(),
                kvist = env!("CARGO_BIN_EXE_kvist"),
            ),
        ),
    );
    let config = project.root.join("kvist.toml");
    fs::write(
        &config,
        fs::read_to_string(&config)
            .unwrap()
            .replace("/usr/bin/false", verify.to_str().unwrap()),
    )
    .unwrap();
}

fn quality_model(listener: TcpListener) -> (mpsc::Sender<()>, thread::JoinHandle<Vec<String>>) {
    let mut turn = 0usize;
    // The file whose write most recently confirmed a change; the
    // report must cite a file changed in *this* run, so it tracks
    // the latest write rather than always naming `src/result.txt`
    // (which is a no-op on the retry, where the file already has
    // the fixture content).
    let mut last_changed: Option<String> = None;
    model_server(listener, move |request, body| {
        if request.starts_with("GET /models ") {
            return model_capacity(131_072);
        }
        if !request.starts_with("POST ") {
            return ("503 Unavailable", "application/json", "{}".into());
        }
        let body: serde_json::Value = serde_json::from_slice(body).unwrap();
        // Report only after a tool result confirms a file actually
        // changed; a no-op write (identical content) is an advisory
        // read, not a change, so keep making fresh distinct writes
        // until one lands and the phase can be held on the failing
        // check, not on a stall.
        let last_tool = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .rev()
            .find(|message| message["role"] == "tool");
        let after_edit = last_tool.is_some_and(|message| {
            message["content"]
                .as_str()
                .is_some_and(|content| content.contains("File changed"))
        });
        let (name, arguments) = if after_edit {
            // A "File changed" result follows the write this model
            // issued on the previous request; cite that file.
            let evidence_path = last_changed
                .clone()
                .unwrap_or_else(|| "src/result.txt".to_owned());
            (
                "report_result",
                serde_json::json!({
                    "summary": "The fixture edit is ready.",
                    "evidence": [{"path": evidence_path, "observation": "Contains the fixture output."}]
                }),
            )
        } else {
            turn += 1;
            let (destination, content) = if turn == 1 {
                (
                    "src/result.txt".to_string(),
                    "authored by fixture\n".to_string(),
                )
            } else {
                (
                    format!("src/attempt-{turn}.txt"),
                    format!("repair attempt {turn}\n"),
                )
            };
            last_changed = Some(destination.clone());
            (
                "write_file",
                serde_json::json!({ "destination": destination, "content": content }),
            )
        };
        let message = serde_json::json!({
            "role": "assistant",
            "tool_calls": [{
                "index": 0, "id": name, "type": "function",
                "function": {"name": name, "arguments": arguments.to_string()}
            }]
        });
        if body["stream"] == true {
            let chunk = serde_json::json!({
                "choices": [{"index": 0, "delta": message, "finish_reason": "tool_calls"}]
            });
            (
                "200 OK",
                "text/event-stream",
                format!("data: {chunk}\n\ndata: [DONE]\n\n"),
            )
        } else {
            let response = serde_json::json!({
                "choices": [{"index": 0, "message": message, "finish_reason": "tool_calls"}]
            });
            ("200 OK", "application/json", response.to_string())
        }
    })
}

fn model_capacity(capacity: usize) -> (&'static str, &'static str, String) {
    (
        "200 OK",
        "application/json",
        format!(r#"{{"data":[{{"id":"{MODEL}","meta":{{"n_ctx":{capacity}}}}}]}}"#),
    )
}

fn model_server(
    listener: TcpListener,
    mut reply: impl FnMut(&str, &[u8]) -> (&'static str, &'static str, String) + Send + 'static,
) -> (mpsc::Sender<()>, thread::JoinHandle<Vec<String>>) {
    listener.set_nonblocking(true).unwrap();
    let (stop, stopped) = mpsc::channel();
    let provider = thread::spawn(move || {
        let mut requests = Vec::new();
        let mut finished = false;
        loop {
            match listener.accept() {
                Ok((socket, _)) => requests.push(answer(socket, &mut reply).unwrap_or_default()),
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    if finished {
                        return requests;
                    }
                    finished = stopped.recv_timeout(Duration::from_millis(5))
                        != Err(mpsc::RecvTimeoutError::Timeout);
                }
                Err(error) => panic!("loopback accept: {error}"),
            }
        }
    });
    (stop, provider)
}

fn answer(
    mut socket: std::net::TcpStream,
    reply: &mut impl FnMut(&str, &[u8]) -> (&'static str, &'static str, String),
) -> Option<String> {
    socket
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    socket
        .set_write_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut reader = BufReader::new(&mut socket);
    let mut request = String::new();
    if reader.read_line(&mut request).unwrap() == 0 {
        return None;
    }
    let mut line = String::new();
    let mut length = 0;
    loop {
        line.clear();
        if reader.read_line(&mut line).unwrap() == 0 || line.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().unwrap();
        }
    }
    assert!(length <= 128 * 1024, "oversized fixture model request");
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let (status, content_type, body) = reply(&request, &body);
    write!(
        socket,
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    Some(request.trim_end().into())
}

fn write_executable(path: &Path, contents: &str) {
    fs::write(path, contents).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

struct Project {
    scratch: tempfile::TempDir,
    root: PathBuf,
}

impl Project {
    fn with_setup(endpoint: &str, hint: usize, setup: impl FnOnce(&Self)) -> Self {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().join("project");
        fs::create_dir(&root).unwrap();
        let project = Self { scratch, root };
        project.git(&["init", "--quiet"]);
        project.checked(&["init"]);

        let backend = Path::new("/usr/bin/true").canonicalize().unwrap();
        let runner = project.scratch.path().join("probe-only-runner");
        fs::write(
            &runner,
            format!(
                r#"#!/bin/sh
[ "$1" = "--kvist-sandbox-probe-v1" ] || exit 1
runner_digest=$(sha256sum "$0" | cut -d' ' -f1)
backend_digest=$(sha256sum '{backend}' | cut -d' ' -f1)
printf '{{"protocol":"kvist-sandbox-probe-v1","protocol_version":1,"runner":{{"path":"%s","digest":"sha256:%s"}},"backend":{{"kind":"bubblewrap","path":"%s","digest":"sha256:%s"}},"capabilities":{{"namespaces":{{"mount":true,"network":true,"pid":true,"ipc":true,"uts":true,"user":true}},"new_session":true,"parent_death_signal":true}}}}\n' "$0" "$runner_digest" '{backend}' "$backend_digest"
"#,
                backend = backend.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&runner, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(
            project.root.join("providers.toml"),
            format!(
                r#"schema_version = 1
[profiles.fixture.backend]
kind = "native"
provider = "llama-server"
base_url = "{endpoint}"
model = "{MODEL}"
context_limit = {hint}
"#
            ),
        )
        .unwrap();
        fs::write(
            project.root.join("kvist.toml"),
            format!(
                r#"schema_version = 1
component_root = "src"
[agent.registry]
path = "providers.toml"
[agent.roles.developer]
profile = "fixture"
timeout_seconds = 10
[task_run]
commit = "manual"
[test_policy]
schema_version = 1
working_directory = "component"
environment_allowlist = []
timeout_seconds = 10
max_output_bytes = 65536
[[test_policy.commands]]
component = "."
command = "/usr/bin/false"
[sandbox]
schema_version = 1
runner = '{}'
backend = '{}'
mount = "component"
environment_allowlist = []
network = "deny"
"#,
                runner.display(),
                backend.display()
            ),
        )
        .unwrap();
        project.populate_queue("src");
        setup(&project);
        project.git(&["add", "."]);
        project.git(&[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "-m",
            "baseline",
        ]);
        project.checked(&["task", "approve-policy"]);
        project
    }

    fn populate_queue(&self, component: &str) {
        let component = self.root.join(component);
        let queue = fs::read_to_string(component.join("TODOS.yaml")).unwrap();
        let (header, _) = queue.split_once("tasks: []").unwrap();
        let mut queue = format!("{header}tasks:\n");
        for (id, depends_on) in [("first", "[]"), ("second", "[first]")] {
            queue.push_str(&format!(
                r#"  - id: {id}
    title: Author a change
    description: Exercise the approved quality gate.
    context: This task is gated by the approved check.
    purpose: Check that a failing approved result blocks completion.
    expected_outcome: The task completes only after the check passes.
    kind: implementation
    status: pending
    depends_on: {depends_on}
    requirements: [REQUIREMENTS.md#Purpose-and-scope]
    timestamps:
      created_at: 2026-11-29T12:00:00Z
      updated_at: 2026-11-29T12:00:00Z
      completed_at: null
    blocked_reason: null
"#
            ));
        }
        fs::write(component.join("TODOS.yaml"), queue).unwrap();
        fs::create_dir_all(component.join("tests")).unwrap();
        // The scripted model authors `src/result.txt` (component-relative);
        // the broker requires a real parent directory for creates.
        fs::create_dir_all(component.join("src")).unwrap();
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(env!("CARGO_BIN_EXE_kvist"))
            .args(args)
            .output()
            .unwrap()
    }

    fn command(&self, executable: &str) -> Command {
        let mut command = Command::new(executable);
        command
            .current_dir(&self.root)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", self.scratch.path())
            .env("XDG_CONFIG_HOME", self.scratch.path().join("config"))
            .env("XDG_STATE_HOME", self.scratch.path().join("state"));
        command
    }

    fn git(&self, args: &[&str]) {
        let output = self.command("git").args(args).output().unwrap();
        assert!(output.status.success(), "git {args:?}: {output:?}");
    }

    fn checked(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(output.status.success(), "kvist {args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    fn queue(&self) -> String {
        fs::read_to_string(self.root.join("src/TODOS.yaml")).unwrap()
    }
}
