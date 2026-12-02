use std::{
    fs,
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::mpsc,
    thread,
    time::Duration,
};

const MODEL: &str = "fixture-model";

#[test]
fn contract_protected_authoring_context_recovery() {
    for (advertised, hint, probes, source) in [
        (true, 131_072, 1, "provider"),
        (false, 65_535, 2, "configuration"),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let project = Project::new(&format!("http://{}", listener.local_addr().unwrap()), hint);
        let before = maerg::task_queue::parse(&project.queue()).unwrap();
        let (stop, stopped) = mpsc::channel();
        let provider = thread::spawn(move || {
            let mut requests = Vec::new();
            loop {
                match listener.accept() {
                    Ok((socket, _)) => {
                        if let Some(request) = answer(socket, advertised) {
                            requests.push(request);
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        if stopped.recv_timeout(Duration::from_millis(5))
                            != Err(mpsc::RecvTimeoutError::Timeout)
                        {
                            return requests;
                        }
                    }
                    Err(error) => panic!("loopback accept: {error}"),
                }
            }
        });

        assert!(project.checked(&["task", "next", "src"]).contains("first"));
        let output = project.run(&["task", "run"]);
        let _ = stop.send(());
        assert_eq!(
            provider.join().unwrap(),
            vec!["GET /models HTTP/1.1"; probes],
            "metadata only, with one retry before a configured fallback"
        );
        let diagnostic = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{diagnostic}");
        assert!(
            diagnostic.contains(&format!("65535 tokens ({source})"))
                && diagnostic.contains("requires at least 65536")
                && diagnostic.contains("scheduling stopped"),
            "{diagnostic}"
        );
        let after = maerg::task_queue::parse(&project.queue()).unwrap();
        assert_eq!(
            before.tasks[1], after.tasks[1],
            "the independent ready task must not be changed"
        );
        assert!(project.checked(&["task", "next", "src"]).contains("first"));
    }
}

fn answer(mut socket: TcpStream, advertised: bool) -> Option<String> {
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
    loop {
        line.clear();
        if reader.read_line(&mut line).unwrap() == 0 || line.trim().is_empty() {
            break;
        }
    }
    let (status, body) = if request.starts_with("GET /models ") && advertised {
        (
            "200 OK",
            format!(r#"{{"data":[{{"id":"{MODEL}","meta":{{"n_ctx":65535}}}}]}}"#),
        )
    } else {
        ("503 Unavailable", "{}".into())
    };
    write!(
        socket,
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    Some(request.trim_end().into())
}

struct Project {
    scratch: tempfile::TempDir,
    root: PathBuf,
}

impl Project {
    fn new(endpoint: &str, hint: usize) -> Self {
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
        let queue = project.queue();
        let (header, _) = queue.split_once("tasks: []").unwrap();
        let mut queue = format!("{header}tasks:\n");
        for id in ["first", "second"] {
            queue.push_str(&format!(
                r#"  - id: {id}
    title: Author a change
    description: Exercise the selected developer role capacity.
    context: This task is independent.
    purpose: Check that the selected capacity is enforced.
    expected_outcome: The role refuses an undersized model context.
    kind: implementation
    status: pending
    depends_on: []
    requirements: [REQUIREMENTS.md#Purpose-and-scope]
    timestamps:
      created_at: 2026-11-29T12:00:00Z
      updated_at: 2026-11-29T12:00:00Z
      completed_at: null
    blocked_reason: null
"#
            ));
        }
        fs::write(project.root.join("src/TODOS.yaml"), queue).unwrap();
        fs::create_dir_all(project.root.join("src/tests")).unwrap();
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
