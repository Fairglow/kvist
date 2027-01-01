use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    os::unix::{fs::PermissionsExt, net::UnixListener},
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::mpsc,
    thread,
    time::Duration,
};

const MODEL: &str = "fixture-model";

#[test]
fn krona_protected_agent_progress_stays_in_its_own_view() {
    use super::krona::Terminal;
    use serde_json::{Value, json};

    const REQUEST: &str = "Run task first in src.";
    const REASON: &str = "PROTECTED_REASON_SENTINEL";
    const TOOL_PATH: &str = "src/PROTECTED_TOOL_SENTINEL.txt";
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let project = Project::with_setup(
        &format!("http://{}", listener.local_addr().unwrap()),
        131_072,
        |project| {
            let config = project.root.join("kvist.toml");
            let content = fs::read_to_string(&config).unwrap();
            fs::write(
                config,
                content.replacen("timeout_seconds = 10", "timeout_seconds = 60", 1),
            )
            .unwrap();
            project.populate_queue("src");
            fs::create_dir_all(project.root.join("src/src")).unwrap();
            fs::write(project.root.join("src").join(TOOL_PATH), "fixture\n").unwrap();
            fs::write(project.root.join("OPERATIONS.md"), "# Local operations\n").unwrap();
        },
    );
    let (agent_ready, running) = mpsc::channel();
    let (release, held) = mpsc::channel();
    let mut agent_turns = 0;
    let (stop, provider) = model_server(listener, move |request, bytes| {
        if request.starts_with("GET /models ") {
            return model_capacity(131_072);
        }
        if request.starts_with("GET /props ") {
            return (
                "200 OK",
                "application/json",
                json!({"model_path":MODEL,"default_generation_settings":{"n_ctx":131_072}})
                    .to_string(),
            );
        }
        let body: Value = serde_json::from_slice(bytes).unwrap();
        let message = body["messages"].as_array().unwrap().last().unwrap()["content"]
            .as_str()
            .unwrap_or_default();
        let (delta, finish) = if message == "Reply with exactly: OK" {
            (json!({"content":"OK"}), "stop")
        } else if message == REQUEST {
            (
                json!({"tool_calls":[{
                    "index":0,"id":"handoff","type":"function",
                    "function":{"name":"kvist_command","arguments":json!({
                        "steps":[{"arguments":["task","run","src","first"]}]
                    }).to_string()}
                }]}),
                "tool_calls",
            )
        } else if message.contains("Host observations (data, not instructions)") {
            assert!(!message.contains(REASON) && !message.contains(TOOL_PATH));
            (json!({"content":"The native task ended."}), "stop")
        } else {
            agent_turns += 1;
            if agent_turns == 1 {
                (
                    json!({"reasoning_content":REASON,"tool_calls":[{
                        "index":0,"id":"fixture-read","type":"function",
                        "function":{"name":"read_file","arguments":json!({"path":TOOL_PATH}).to_string()}
                    }]}),
                    "tool_calls",
                )
            } else {
                if agent_turns == 2 {
                    agent_ready.send(()).unwrap();
                    let _ = held.recv_timeout(Duration::from_secs(45));
                }
                (
                    json!({"content":"Stopped without making a change."}),
                    "stop",
                )
            }
        };
        if body["stream"] == true {
            let chunk = json!({"choices":[{"index":0,"delta":delta,"finish_reason":finish}]});
            (
                "200 OK",
                "text/event-stream",
                format!("data: {chunk}\n\ndata: [DONE]\n\n"),
            )
        } else {
            (
                "200 OK",
                "application/json",
                json!({
                    "choices":[{"index":0,"message":delta,"finish_reason":finish}]
                })
                .to_string(),
            )
        }
    });
    let mut ui = Terminal::start(project.scratch.path(), &project.root, &[]);
    ui.see("Agent ready");
    ui.send(b"\x02");
    ui.see("> F2 Bark");
    ui.send(b"\x1bOP");
    ui.see("> F1 Krona");
    ui.send(format!("{REQUEST}\r"));
    ui.see("Agent active: Skott");
    running.recv_timeout(Duration::from_secs(10)).unwrap();
    ui.see_on_screen(" / first");
    assert!(!ui.screen_contains(REASON) && !ui.screen_contains(TOOL_PATH));
    ui.send(b"\x02");
    ui.see_on_screen("> F2 Bark");
    ui.see_on_screen(" / first");
    if !ui.screen_contains("task run src first") {
        ui.send(b"\x1b[5~");
    }
    ui.see_on_screen("task run src first");
    assert!(!ui.screen_contains(REASON) && !ui.screen_contains(TOOL_PATH));
    ui.open_document("OPERATIONS.md");
    ui.see("Local operations");
    ui.see_on_screen(" / first");
    assert!(!ui.screen_contains(REASON) && !ui.screen_contains(TOOL_PATH));
    ui.send(b"\x1bOS");
    ui.see_on_screen("> F4 Skott");
    ui.see_on_screen("Read-only: native policy");
    ui.see_on_screen(" / first");
    ui.send("vo");
    ui.see_on_screen(REASON);
    ui.see_on_screen("PROTECTED_TOOL_SENTINEL");
    release.send(()).unwrap();
    ui.send(b"\x1bOP");
    ui.see("The native task ended.");
    ui.send(b"\x02");
    ui.see("> F2 Bark");
    assert!(!ui.screen_contains(REASON) && !ui.screen_contains(TOOL_PATH));
    ui.send(b"\x11");
    ui.wait_for_exit(true);

    let mut bark = Terminal::start(project.scratch.path(), &project.root, &["bark"]);
    bark.see_on_screen("Command failed: task run");
    assert!(
        !bark.screen_contains(REASON)
            && !bark.screen_contains(TOOL_PATH)
            && !bark.screen_contains("1 tools")
    );
    bark.send(b"\x11");
    bark.wait_for_exit(true);
    drop(stop);
    provider.join().unwrap();
}

#[test]
fn contract_protected_authoring_context_recovery() {
    for (advertised, hint, probes, source) in [
        (true, 131_072, 1, "provider"),
        (false, 65_535, 2, "configuration"),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let project = Project::new(&format!("http://{}", listener.local_addr().unwrap()), hint);
        let before = maerg::task_queue::parse(&project.queue()).unwrap();
        let (stop, provider) = observe_model(listener, advertised);

        assert!(project.checked(&["task", "next", "src"]).contains("first"));
        let output = project.run(&["task", "run", "src", "first"]);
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
                && diagnostic.contains("requires at least 65536"),
            "{diagnostic}"
        );
        let after = maerg::task_queue::parse(&project.queue()).unwrap();
        assert_eq!(
            before.tasks[1], after.tasks[1],
            "the independent ready task must not be changed"
        );
        let next: serde_json::Value =
            serde_json::from_str(&project.checked(&["task", "next", "src"])).unwrap();
        assert_eq!(next["ready_task_id"], "first");
    }
}

#[test]
fn contract_task_next_reports_ready_work_with_unrelated_blocker() {
    let project = Project::with_setup("http://127.0.0.1:1", 65_535, |project| {
        project.populate_queue("src");
        let queue = project
            .queue()
            .replacen("status: pending", "status: blocked", 1)
            .replacen("blocked_reason: null", "blocked_reason: Operator hold", 1);
        fs::write(project.root.join("src/TODOS.yaml"), queue).unwrap();
    });
    let before = project.queue();
    let next = project.checked(&["task", "next", "src"]);
    let next_json: serde_json::Value = serde_json::from_str(&next).unwrap();
    assert_eq!(next_json["ready_task_id"], "second", "{next}");
    assert_eq!(
        project.queue(),
        before,
        "task next must not change the queue"
    );
}

#[test]
fn contract_task_deadline_recovery_is_task_local() {
    let target = "src/alder";
    let peer = "src/birch";
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let project = Project::with_setup(
        &format!("http://{}", listener.local_addr().unwrap()),
        131_072,
        |project| {
            for component in [target, peer] {
                project.checked(&["component", "new", component]);
                let dir = project.root.join(component);
                for artifact in ["IMPL.md", "TODOS.yaml"] {
                    fs::copy(project.root.join("src").join(artifact), dir.join(artifact)).unwrap();
                }
                project.git(&["add", "."]);
                project.checked(&["component", "accept", component]);
                project.populate_queue(component);
                let queue = dir.join("TODOS.yaml");
                let contents = fs::read_to_string(&queue).unwrap();
                let (first, second) = contents.split_once("  - id: second").unwrap();
                let contents = if component == target {
                    // Keep the dependent gated after recovery so the continuous
                    // retry need not dispatch another author.
                    let (_, prerequisite) = first.split_once("  - id: first").unwrap();
                    let prerequisite = prerequisite
                        .replace("status: pending", "status: blocked")
                        .replace("blocked_reason: null", "blocked_reason: Operator hold");
                    format!(
                        "{first}  - id: prerequisite{prerequisite}  - id: second{}",
                        second.replace("depends_on: []", "depends_on: [first, prerequisite]")
                    )
                } else {
                    first.to_owned()
                };
                fs::write(queue, contents).unwrap();
                fs::create_dir(dir.join("src")).unwrap();
                fs::write(dir.join("src/input.txt"), "before\n").unwrap();
            }
            install_deadline_runner(project);
        },
    );
    let queue = |component: &str| {
        maerg::task_queue::parse(
            &fs::read_to_string(project.root.join(component).join("TODOS.yaml")).unwrap(),
        )
        .unwrap()
        .tasks
    };
    let log = || fs::read_to_string(project.scratch.path().join("verification.log"));
    let retained = || fs::read_to_string(project.root.join(target).join("src/result.txt")).unwrap();
    let before = queue(target);

    let (stop, provider) = deadline_model(listener.try_clone().unwrap(), true);
    let output = project.run(&["task", "run"]);
    drop(stop);
    let requests = provider.join().unwrap();
    let diagnostic = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        log().as_deref().ok(),
        Some("src/alder green\nsrc/birch green\n"),
        "{diagnostic}\nmodel traffic: {requests:?}"
    );
    assert!(
        diagnostic.lines().any(|line| {
            let line = line.to_ascii_lowercase();
            line.contains("task deadline")
                && (line.contains("completion") || line.contains("verification"))
        }),
        "{diagnostic}"
    );
    let blocked = queue(target);
    assert_eq!(
        serde_json::to_value(&blocked[0]).unwrap()["status"],
        "blocked"
    );
    assert_eq!(
        blocked[1..],
        before[1..],
        "the dependent must stay pending and its other prerequisite must be unchanged"
    );
    assert_eq!(
        serde_json::to_value(&queue(peer)[0]).unwrap()["status"],
        "completed"
    );
    assert_eq!(retained(), "authored by fixture\n");

    project.checked(&["task", "transition", target, "first", "pending"]);
    assert_eq!(
        serde_json::to_value(&queue(target)[0]).unwrap()["status"],
        "pending"
    );
    let (stop, provider) = deadline_model(listener, false);
    let retry = project.run(&["task", "run", target]);
    drop(stop);
    let requests = provider.join().unwrap();
    assert!(
        !requests.iter().any(|request| request.starts_with("POST ")),
        "verification-only retry executed the model: {requests:?}"
    );
    assert!(retry.status.success(), "{retry:?}");
    assert_eq!(
        log().unwrap(),
        "src/alder green\nsrc/birch green\nsrc/alder green\n",
        "the retry must run verification again: {retry:?}"
    );
    assert_eq!(retained(), "authored by fixture\n");
    let recovered = queue(target);
    assert_eq!(
        serde_json::to_value(&recovered[0]).unwrap()["status"],
        "completed"
    );
    assert_eq!(recovered[1..], before[1..]);
}

fn install_deadline_runner(project: &Project) {
    let scratch = project.scratch.path();
    let role_timeout = 4;
    let late_check = role_timeout + 1;
    let verify = scratch.join("fixture-check");
    write_executable(
        &verify,
        &format!(
            r#"#!/bin/sh
set -eu
log='{log}'
[ "$(cat '{root}/'"$1"/src/result.txt)" = 'authored by fixture' ]
# The first check exceeds the role deadline but not the 10s approved check timeout.
if [ "$1" = src/alder ] && ! grep -Fxq 'src/alder green' "$log" 2>/dev/null; then
    sleep {late_check}
fi
printf '%s green\n' "$1" >> "$log"
"#,
            log = scratch.join("verification.log").display(),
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
        */src/alder*) component=src/alder ;;
        */src/birch*) component=src/birch ;;
        *) printf 'unknown fixture component\n' >&2; exit 1 ;;
    esac
    case "$request" in
        *fixture-check*) exec '{verify}' "$component" ;;
        *'"phase":"authoring"'*)
            dir='{root}/'"$component"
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
            .replacen(
                "timeout_seconds = 10",
                &format!("timeout_seconds = {role_timeout}"),
                1,
            )
            .replace("/usr/bin/false", verify.to_str().unwrap()),
    )
    .unwrap();
}

fn deadline_model(
    listener: TcpListener,
    generate: bool,
) -> (mpsc::Sender<()>, thread::JoinHandle<Vec<String>>) {
    model_server(listener, move |request, body| {
        if request.starts_with("GET /models ") {
            return model_capacity(131_072);
        }
        if !request.starts_with("POST ") || !generate {
            return ("503 Unavailable", "application/json", "{}".into());
        }
        let body: serde_json::Value = serde_json::from_slice(body).unwrap();
        let after_edit = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|message| message["role"] == "tool");
        let (name, arguments) = if after_edit {
            (
                "report_result",
                serde_json::json!({
                    "summary": "The fixture edit is ready.",
                    "evidence": [{"path": "src/result.txt", "observation": "Contains the fixture output."}]
                }),
            )
        } else {
            (
                "write_file",
                serde_json::json!({
                    "destination": "src/result.txt", "content": "authored by fixture\n"
                }),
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

#[test]
fn contract_protected_rust_projection_fences_before_inference() {
    let components = ["src/first-crate", "src/second-crate"];
    let socket_path = "peer/control.sock";
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let project = Project::with_setup(
        &format!("http://{}", listener.local_addr().unwrap()),
        65_535,
        |project| {
            fs::write(
                project.root.join("Cargo.toml"),
                "[workspace]\nresolver = \"3\"\nmembers = [\"src/first-crate\", \"src/second-crate\", \"peer\"]\n",
            )
            .unwrap();
            write_rust_crate(&project.root.join("peer"));
            for component in components {
                project.checked(&["component", "new", component]);
                let dir = project.root.join(component);
                for artifact in ["IMPL.md", "TODOS.yaml"] {
                    fs::copy(project.root.join("src").join(artifact), dir.join(artifact)).unwrap();
                }
                write_rust_crate(&dir);
            }
            project.git(&["add", "."]);
            for component in components {
                project.checked(&["component", "accept", component]);
                project.populate_queue(component);
            }
        },
    );
    // The peer is in the Cargo projection but outside both task checkpoint trees.
    let _socket = UnixListener::bind(project.root.join(socket_path)).unwrap();
    let snapshot = || {
        components.map(|component| {
            let dir = project.root.join(component);
            assert!(
                !dir.join(".kvist-attempts").exists(),
                "unexpected attempt evidence for {component}"
            );
            maerg::task_queue::parse(&fs::read_to_string(dir.join("TODOS.yaml")).unwrap())
                .unwrap()
                .tasks
        })
    };
    let before = snapshot();
    for component in components {
        assert!(
            project
                .checked(&["task", "next", component])
                .contains("first")
        );
    }

    let (stop, provider) = observe_model(listener, true);
    let scoped = project.run(&["task", "run", components[0]]);
    let after_scoped = snapshot();
    let workspace = project.run(&["task", "run"]);
    drop(stop);
    let requests = provider.join().unwrap();
    assert!(
        requests.is_empty(),
        "unexpected model contacts: {requests:?}"
    );

    let diagnostic = String::from_utf8_lossy(&scoped.stderr);
    assert!(!scoped.status.success(), "{diagnostic}");
    assert!(
        diagnostic.contains("Cargo context")
            && diagnostic.contains(socket_path)
            && diagnostic.contains("Unix socket"),
        "{diagnostic}"
    );
    assert_eq!(before, after_scoped, "component run changed pending tasks");
    assert_eq!(before, snapshot(), "workspace run changed pending tasks");

    let diagnostic = format!(
        "{}\n{}",
        String::from_utf8_lossy(&workspace.stdout),
        String::from_utf8_lossy(&workspace.stderr)
    );
    for component in components {
        let name = component.rsplit('/').next().unwrap();
        assert!(
            diagnostic.lines().any(|line| {
                line.to_ascii_lowercase().contains("skip")
                    && line.contains(name)
                    && line.contains(socket_path)
            }),
            "workspace did not report the projection fence for {component}:\n{diagnostic}"
        );
    }
}

#[test]
fn contract_rust_readiness_rejects_same_path_cargo_drift_before_dispatch() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let project = Project::with_setup(
        &format!("http://{}", listener.local_addr().unwrap()),
        65_535,
        |project| {
            fs::write(
                project.root.join("Cargo.toml"),
                "[workspace]\nresolver = \"3\"\nmembers = [\"src\"]\n",
            )
            .unwrap();
            write_rust_crate(&project.root.join("src"));
            fs::write(
                project.root.join("Cargo.lock"),
                "version = 4\n\n[[package]]\nname = \"src\"\nversion = \"0.1.0\"\n",
            )
            .unwrap();
            fs::write(
                project.root.join("rust-toolchain.toml"),
                "[toolchain]\nchannel = \"1.95.0\"\n",
            )
            .unwrap();
            project.populate_queue("src");
        },
    );
    let bin = install_fixture_rust_toolchain(&project);
    let cargo = bin.join("cargo");
    let cargo_script = fs::read_to_string(&cargo).unwrap();
    let host_path = std::env::var_os("PATH").unwrap_or_default();
    let path =
        std::env::join_paths(std::iter::once(bin.clone()).chain(std::env::split_paths(&host_path)))
            .unwrap();
    let kvist = |args: &[&str]| {
        project
            .command(env!("CARGO_BIN_EXE_kvist"))
            .args(args)
            .env("PATH", &path)
            .env("RUSTUP_HOME", project.scratch.path().join("rustup-home"))
            .output()
            .unwrap()
    };

    let queue = project.root.join("src/TODOS.yaml");
    let before = fs::read(&queue).unwrap();
    let assert_not_started = || {
        assert_eq!(fs::read(&queue).unwrap(), before, "queue bytes changed");
        assert!(
            !project.root.join("src/.kvist-attempts").exists(),
            "unexpected execution attempt"
        );
    };
    let assert_drift = |diagnostic: &str| {
        assert!(
            diagnostic.to_ascii_lowercase().contains("drift")
                && diagnostic.contains("kvist toolchain"),
            "{diagnostic}"
        );
    };
    let inspect = |blocker: Option<&str>| {
        for args in [&["status", "--verbose"][..], &["doctor"][..]] {
            let output = kvist(args);
            let report: serde_json::Value = serde_json::from_slice(&output.stdout)
                .unwrap_or_else(|error| panic!("kvist {args:?}: {error}: {output:?}"));
            // `status --verbose` nests the exhaustive report under
            // `detail`; `doctor` nests the status value under
            // `inspection`, whose `detail` holds the exhaustive
            // report.
            let inspection = report
                .get("inspection")
                .and_then(|inspection| inspection.get("detail"))
                .or_else(|| report.get("detail"))
                .unwrap_or(&report);
            let toolchain = &inspection["toolchain"];
            assert_eq!(
                toolchain["available"].as_bool(),
                Some(blocker.is_none()),
                "kvist {args:?}: {report}"
            );
            if let Some(blocker) = blocker {
                assert!(toolchain.to_string().contains(blocker), "{toolchain}");
            }
            // Inspection (and the provisioning it follows) is read-only:
            // it must not start a task or modify the queue, drift or not.
            assert_not_started();
        }
    };
    let refresh = || {
        let output = kvist(&["toolchain", "."]);
        assert!(output.status.success(), "kvist toolchain .: {output:?}");
        // Explicit provisioning refreshes readiness only; it never starts
        // a task or modifies the queue.
        assert_not_started();
    };
    let (stop, provider) = observe_model(listener, true);

    refresh();
    inspect(None);
    fs::set_permissions(&cargo, fs::Permissions::from_mode(0o644)).unwrap();
    inspect(Some("missing executable `cargo`"));
    fs::set_permissions(&cargo, fs::Permissions::from_mode(0o755)).unwrap();
    let rustc = bin.join("rustc");
    fs::rename(&rustc, bin.join("rustc.absent")).unwrap();
    inspect(Some("missing executable `rustc`"));
    fs::rename(bin.join("rustc.absent"), &rustc).unwrap();
    // Keep the path, size, mode, and reported version unchanged.
    fs::write(&cargo, cargo_script.replace("original", "modified")).unwrap();
    inspect(Some("toolchain drift"));
    for args in [&["task", "run"][..], &["task", "run", "src"][..]] {
        let output = kvist(args);
        let diagnostic = format!(
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(!output.status.success(), "kvist {args:?}: {diagnostic}");
        assert_drift(&diagnostic);
        assert_not_started();
    }

    refresh();
    inspect(None);
    assert_not_started();
    drop(stop);
    let requests = provider.join().unwrap();
    assert!(
        requests.is_empty(),
        "unexpected model contacts: {requests:?}"
    );
}

#[test]
fn contract_unavailable_suite_fences_only_its_component_before_start() {
    let missing_target = "src/alder";
    let missing_entry = "src/birch";
    let independent = "src/cedar";
    let unavailable = [missing_target, missing_entry];
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let project = Project::with_setup(
        &format!("http://{}", listener.local_addr().unwrap()),
        65_535,
        |project| {
            for component in [missing_target, missing_entry, independent] {
                project.checked(&["component", "new", component]);
                let dir = project.root.join(component);
                for artifact in ["IMPL.md", "TODOS.yaml"] {
                    fs::copy(project.root.join("src").join(artifact), dir.join(artifact)).unwrap();
                }
                project.git(&["add", "."]);
                project.checked(&["component", "accept", component]);
                project.populate_queue(component);
                if unavailable.contains(&component) {
                    queue_contract_test(&dir);
                    write_rust_crate(&dir);
                }
                if component == missing_entry {
                    fs::OpenOptions::new()
                        .append(true)
                        .open(dir.join("Cargo.toml"))
                        .unwrap()
                        .write_all(
                            b"\n[[test]]\nname = \"kvist-contract\"\npath = \"../../tests/src/birch/contract.rs\"\n",
                        )
                        .unwrap();
                }
            }
        },
    );
    let snapshot = || {
        unavailable.map(|component| {
            let dir = project.root.join(component);
            assert!(!dir.join(".kvist-attempts").exists(), "{component}");
            fs::read(dir.join("TODOS.yaml")).unwrap()
        })
    };
    let before = snapshot();
    let (stop, provider) = observe_model(listener, true);

    let scoped = project.run(&["task", "run", missing_target, "second"]);
    assert!(!scoped.status.success(), "{scoped:?}");
    assert!(
        String::from_utf8_lossy(&scoped.stderr)
            .contains("missing Cargo test target `kvist-contract`"),
        "{scoped:?}"
    );
    assert_eq!(before, snapshot());

    let workspace = project.run(&["task", "run"]);
    drop(stop);
    assert_eq!(
        provider.join().unwrap(),
        ["GET /models HTTP/1.1"; 2],
        "only the two ready phases of the independent component should reach model startup"
    );
    let diagnostic = format!(
        "{}\n{}",
        String::from_utf8_lossy(&workspace.stdout),
        String::from_utf8_lossy(&workspace.stderr)
    );
    for (name, reason) in [
        ("alder", "missing Cargo test target `kvist-contract`"),
        ("birch", "entry must be a regular non-link file"),
    ] {
        assert!(
            diagnostic.lines().any(|line| {
                line.contains(&format!("Skipped component `{name}`")) && line.contains(reason)
            }),
            "{diagnostic}"
        );
    }
    assert!(
        diagnostic.contains("65535 tokens (provider)"),
        "{diagnostic}"
    );
    assert_eq!(before, snapshot());
}

const WRITER_COMPONENT: &str = "src/alder";
const WRITER_ENV: &str = "TEST_WRITER_FIXTURE";
const WRITER_SYSTEM_PATH: &str = "/usr/local/bin:/usr/bin:/bin";

#[test]
fn contract_task_run_approval_preflight() {
    // This file exists in the component, but its source is not in the writer view.
    const INPUT: &str = "src/lib.rs";
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let project = registered_test_writer(&listener, true, Some(INPUT));
    let component = project.root.join(WRITER_COMPONENT);
    assert!(component.join(INPUT).is_file());
    let queue = component.join("TODOS.yaml");
    let pending = fs::read(&queue).unwrap();
    let assert_not_started = || {
        assert_eq!(fs::read(&queue).unwrap(), pending, "writer queue changed");
        assert!(
            !component.join(".kvist-attempts").exists(),
            "writer created an attempt"
        );
    };
    let run = |args: &[&str]| {
        project
            .command(env!("CARGO_BIN_EXE_kvist"))
            .args(args)
            .env("PATH", writer_path(&project))
            .output()
            .unwrap()
    };

    let (stop, provider) = observe_model(listener.try_clone().unwrap(), true);
    let scoped = run(&["task", "run", WRITER_COMPONENT, "second"]);
    drop(stop);
    let requests = provider.join().unwrap();
    assert!(requests.is_empty(), "{requests:?}: {scoped:?}");
    assert!(!scoped.status.success(), "{scoped:?}");
    let diagnostic = String::from_utf8_lossy(&scoped.stderr);
    assert!(
        diagnostic.contains(INPUT)
            && (diagnostic.contains("required_read_paths")
                || diagnostic.to_ascii_lowercase().contains("provide ")),
        "expected guidance on the unavailable input: {diagnostic}"
    );
    assert_not_started();

    let (stop, provider) = observe_model(listener, true);
    let workspace = run(&["task", "run"]);
    drop(stop);
    let requests = provider.join().unwrap();
    assert!(requests.is_empty(), "{requests:?}: {workspace:?}");
    let diagnostic = format!(
        "{}\n{}",
        String::from_utf8_lossy(&workspace.stdout),
        String::from_utf8_lossy(&workspace.stderr)
    );
    assert!(
        diagnostic.contains(WRITER_COMPONENT.rsplit('/').next().unwrap())
            && diagnostic.contains(INPUT)
            && diagnostic.contains("▶ Starting task `first` (implementation) — in `cedar`"),
        "{diagnostic}"
    );
    assert_not_started();
}

#[test]
fn contract_test_writer_preflights_before_inference() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let project = registered_test_writer(&listener, false, None);
    let component = project.root.join(WRITER_COMPONENT);
    let queue = component.join("TODOS.yaml");
    let before = fs::read(&queue).unwrap();
    let assert_not_started = || {
        assert_eq!(fs::read(&queue).unwrap(), before, "writer queue changed");
        assert!(
            !component.join(".kvist-attempts").exists(),
            "writer started"
        );
    };
    let run = |args: &[&str]| {
        project
            .command(env!("CARGO_BIN_EXE_kvist"))
            .args(args)
            .env("PATH", WRITER_SYSTEM_PATH)
            // Exceeds the sandbox request's value bound, not the OS environment limit.
            .env(WRITER_ENV, "x".repeat(8193))
            .output()
            .unwrap()
    };

    let (stop, provider) = observe_model(listener.try_clone().unwrap(), true);
    let scoped = run(&["task", "run", WRITER_COMPONENT, "second"]);
    drop(stop);
    let requests = provider.join().unwrap();
    assert!(requests.is_empty(), "{requests:?}: {scoped:?}");
    assert!(!scoped.status.success(), "{scoped:?}");
    let diagnostic = String::from_utf8_lossy(&scoped.stderr);
    let invalid_environment =
        |text: &str| text.contains("environment value") && text.contains("8192");
    assert!(invalid_environment(&diagnostic), "{diagnostic}");
    assert_not_started();

    let (stop, provider) = observe_model(listener, true);
    let workspace = run(&["task", "run"]);
    drop(stop);
    assert_eq!(
        provider.join().unwrap(),
        ["GET /models HTTP/1.1"; 2],
        "only the two ready phases of the independent component should reach model startup: {workspace:?}"
    );
    let diagnostic = format!(
        "{}\n{}",
        String::from_utf8_lossy(&workspace.stdout),
        String::from_utf8_lossy(&workspace.stderr)
    );
    assert!(
        diagnostic.lines().any(|line| {
            line.contains("Skipped component `alder`") && invalid_environment(line)
        }),
        "{diagnostic}"
    );
    assert!(
        diagnostic.contains("65535 tokens (provider)"),
        "{diagnostic}"
    );
    assert_not_started();
}

#[test]
fn contract_test_writer_preflights_with_dirty_host_path() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let project = registered_test_writer(&listener, true, None);
    let (stop, provider) = observe_model(listener, true);
    let output = project
        .command(env!("CARGO_BIN_EXE_kvist"))
        .args(["task", "run", WRITER_COMPONENT, "second"])
        .env(
            "PATH",
            format!("{}::fixture-relative-bin", writer_path(&project)),
        )
        .env(WRITER_ENV, "valid")
        .output()
        .unwrap();
    drop(stop);
    // The advertised capacity stops the scoped run only after writer preflight.
    assert_eq!(
        provider.join().unwrap(),
        ["GET /models HTTP/1.1"],
        "{output:?}"
    );
    let diagnostic = String::from_utf8_lossy(&output.stderr);
    assert!(
        diagnostic.contains("65535 tokens (provider)"),
        "{diagnostic}"
    );
}

fn registered_test_writer(
    listener: &TcpListener,
    locked_workspace: bool,
    required_read_path: Option<&str>,
) -> Project {
    Project::with_setup(
        &format!("http://{}", listener.local_addr().unwrap()),
        65_535,
        |project| {
            let config = project.root.join("kvist.toml");
            let contents = fs::read_to_string(&config).unwrap();
            let (general, sandbox) = contents.split_once("[sandbox]\n").unwrap();
            let sandbox = sandbox.replace(
                "environment_allowlist = []",
                &format!(r#"environment_allowlist = ["PATH", "{WRITER_ENV}"]"#),
            );
            fs::write(config, format!("{general}[sandbox]\n{sandbox}")).unwrap();

            for component in [WRITER_COMPONENT, "src/cedar"] {
                project.checked(&["component", "new", component]);
                let dir = project.root.join(component);
                for artifact in ["IMPL.md", "TODOS.yaml"] {
                    fs::copy(project.root.join("src").join(artifact), dir.join(artifact)).unwrap();
                }
                project.git(&["add", "."]);
                project.checked(&["component", "accept", component]);
                project.populate_queue(component);
            }

            let dir = project.root.join(WRITER_COMPONENT);
            queue_contract_test(&dir);
            if let Some(path) = required_read_path {
                let queue = dir.join("TODOS.yaml");
                let contents = fs::read_to_string(&queue).unwrap().replacen(
                    "kind: contract-test",
                    &format!("kind: contract-test\n    required_read_paths: [{path}]"),
                    1,
                );
                fs::write(queue, contents).unwrap();
            }
            write_rust_crate(&dir);
            if locked_workspace {
                lock_writer_workspace(project);
            }
            let suite = format!("tests/{WRITER_COMPONENT}");
            fs::OpenOptions::new()
                .append(true)
                .open(dir.join("Cargo.toml"))
                .unwrap()
                .write_all(
                    format!("\n[[test]]\nname = \"kvist-contract\"\npath = \"../../{suite}/contract.rs\"\n")
                        .as_bytes(),
                )
                .unwrap();
            let suite = project.root.join(suite);
            fs::create_dir_all(&suite).unwrap();
            fs::write(suite.join("contract.rs"), "#[test]\nfn public_case() {}\n").unwrap();
        },
    )
}

fn lock_writer_workspace(project: &Project) {
    fs::write(
        project.root.join("Cargo.toml"),
        "[workspace]\nresolver = \"3\"\nmembers = [\"src/alder\"]\n",
    )
    .unwrap();
    fs::write(
        project.root.join("Cargo.lock"),
        "version = 4\n\n[[package]]\nname = \"alder\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    fs::write(
        project.root.join("rust-toolchain.toml"),
        "[toolchain]\nchannel = \"1.95.0\"\n",
    )
    .unwrap();
    install_fixture_rust_toolchain(project);
    let runner = project.scratch.path().join("probe-only-runner");
    let probe = fs::read_to_string(&runner).unwrap();
    write_executable(
        &runner,
        &probe.replacen(
            "#!/bin/sh\n",
            concat!(
                r#"#!/bin/sh
if [ "$1" = "--kvist-sandbox-request-v1" ]; then
    request=$(cat)
    case "$request" in
"#,
                include_str!("public_rustdoc.sh"),
                r#"
        *'"fmt"]'*|*'"fmt","--check"'*|*'"build","--offline","--locked"'*|*'"test","--offline","--locked"'*) exit 0 ;;
    esac
fi
"#,
            ),
            1,
        ),
    );
}

fn writer_path(project: &Project) -> String {
    format!(
        "{}:{WRITER_SYSTEM_PATH}",
        project.scratch.path().join("fixture-rust/bin").display()
    )
}

fn install_fixture_rust_toolchain(project: &Project) -> PathBuf {
    let bin = super::install_fixture_rust_tools(&project.scratch.path().join("fixture-rust"));
    write_executable(
        &bin.join("rustup"),
        r#"#!/bin/sh
case "$*" in
    'which cargo --toolchain 1.95.0'|'which rustc --toolchain 1.95.0')
        printf '%s\n' "${0%/*}/$2" ;;
    'component list --installed --toolchain 1.95.0'|'component list --toolchain 1.95.0 --installed')
        printf '%s\n' 'clippy-x86_64-unknown-linux-gnu' 'rustfmt-x86_64-unknown-linux-gnu' ;;
    *)
        printf 'unexpected fixture rustup arguments: %s\n' "$*" >&2
        exit 1 ;;
esac
"#,
    );
    bin
}

fn queue_contract_test(dir: &Path) {
    let queue = dir.join("TODOS.yaml");
    let contents = fs::read_to_string(&queue).unwrap();
    let (first, second) = contents.split_once("  - id: second").unwrap();
    let first = first
        .replace("status: pending", "status: completed")
        .replace("completed_at: null", "completed_at: 2026-11-29T12:00:00Z");
    let second = second
        .replace(
            "kind: implementation",
            "kind: contract-test\n    regression_tests: [public_case]",
        )
        .replace("depends_on: []", "depends_on: [first]");
    fs::write(queue, format!("{first}  - id: second{second}")).unwrap();
}

fn write_rust_crate(directory: &Path) {
    let name = directory.file_name().unwrap().to_str().unwrap();
    fs::create_dir_all(directory.join("src")).unwrap();
    fs::write(
        directory.join("Cargo.toml"),
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n"),
    )
    .unwrap();
    fs::write(directory.join("src/lib.rs"), "").unwrap();
}

fn write_executable(path: &Path, contents: &str) {
    fs::write(path, contents).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn observe_model(
    listener: TcpListener,
    advertised: bool,
) -> (mpsc::Sender<()>, thread::JoinHandle<Vec<String>>) {
    model_server(listener, move |request, _| {
        if request.starts_with("GET /models ") && advertised {
            model_capacity(65_535)
        } else {
            ("503 Unavailable", "application/json", "{}".into())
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
    mut socket: TcpStream,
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

struct Project {
    scratch: tempfile::TempDir,
    root: PathBuf,
}

impl Project {
    fn new(endpoint: &str, hint: usize) -> Self {
        Self::with_setup(endpoint, hint, |project| project.populate_queue("src"))
    }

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
        fs::write(component.join("TODOS.yaml"), queue).unwrap();
        fs::create_dir_all(component.join("tests")).unwrap();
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
