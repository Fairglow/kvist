use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::Command,
    thread,
};

use sav::observation::JournalFollower;

fn read_request(stream: &mut TcpStream) -> Vec<u8> {
    let mut request = Vec::new();
    let header_end = loop {
        let mut buffer = [0_u8; 1024];
        let count = stream.read(&mut buffer).expect("read request");
        assert!(count > 0, "request ended before headers");
        request.extend_from_slice(&buffer[..count]);
        if let Some(index) = request.windows(4).position(|value| value == b"\r\n\r\n") {
            break index + 4;
        }
    };
    let headers = String::from_utf8(request[..header_end].to_vec()).expect("request headers");
    let content_length = headers
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())
                .flatten()
        })
        .expect("content length");
    while request.len() < header_end + content_length {
        let mut buffer = [0_u8; 1024];
        let count = stream.read(&mut buffer).expect("read request body");
        assert!(count > 0, "request body ended early");
        request.extend_from_slice(&buffer[..count]);
    }
    request
}

#[test]
fn model_command_prompts_a_local_ollama_endpoint() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake Ollama");
    let endpoint = format!(
        "http://{}",
        listener.local_addr().expect("fake Ollama address")
    );
    thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept request");
        let request = read_request(&mut stream);
        let body = std::str::from_utf8(&request).expect("request");
        assert!(body.contains("\"content\":\"hello local model\""));
        assert!(body.contains("\"stream\":false"));
        assert!(body.contains("\"format\":{\"type\":\"object\"}"));

        let response = r#"{"model":"local-test","created_at":"2026-09-01T00:00:00Z","message":{"role":"assistant","content":"{\"status\":\"ok\",\"reason\":\"**local response**\"}"},"done":true,"done_reason":"stop","prompt_eval_count":2,"eval_count":2}"#;
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
            response.len()
        )
        .expect("write response");
    });

    let output = Command::new(env!("CARGO_BIN_EXE_sav"))
        .args([
            "model",
            "--provider",
            "ollama",
            "--endpoint",
            &endpoint,
            "--model",
            "local-test",
            "--output-schema",
            r#"{"type":"object"}"#,
            "hello local model",
        ])
        .output()
        .expect("run model command");

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8(output.stdout).expect("UTF-8 output");
    assert!(
        text.contains("status: ok") && text.contains("local response"),
        "{text}"
    );
    assert!(!text.contains("**local response**"), "{text}");
}

/// The standalone model CLI must route its diagnostic journal by execution
/// scope: a run outside any project writes exactly one readable journal under
/// the XDG state root and never pollutes its working directory, while a run
/// inside an identified project routes beside the project root. Neither
/// destination carries prompt or provider reply text.
#[test]
fn model_runs_route_lifecycle_journals_by_scope_without_local_pollution() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake Ollama");
    let endpoint = format!(
        "http://{}",
        listener.local_addr().expect("fake Ollama address")
    );
    thread::spawn(move || {
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().expect("accept model request");
            let _request = read_request(&mut stream);
            let response = r#"{"model":"local-test","created_at":"2026-09-01T00:00:00Z","message":{"role":"assistant","content":"SECRET-REPLY-TEXT"},"done":true,"done_reason":"stop","prompt_eval_count":2,"eval_count":2}"#;
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
                response.len()
            )
            .expect("write response");
        }
    });

    // Standalone scope: the working directory holds no project root, so the
    // journal must route under the isolated XDG state root.
    let standalone = tempfile::tempdir().expect("standalone directory");
    let state = tempfile::tempdir().expect("state root");
    let output = Command::new(env!("CARGO_BIN_EXE_sav"))
        .current_dir(standalone.path())
        .env("XDG_STATE_HOME", state.path())
        .env("XDG_DATA_HOME", state.path())
        .args([
            "model",
            "--provider",
            "ollama",
            "--endpoint",
            &endpoint,
            "--model",
            "local-test",
            "hello journal fixture",
        ])
        .output()
        .expect("run standalone model command");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let logs = state.path().join("kvist/logs");
    let journals: Vec<_> = std::fs::read_dir(&logs)
        .expect("standalone journal directory")
        .map(|entry| entry.expect("journal entry").path())
        .collect();
    assert_eq!(
        journals.len(),
        1,
        "standalone run must create exactly one journal"
    );
    let records = std::fs::read_to_string(&journals[0]).expect("read journal");
    let records: Vec<serde_json::Value> = records
        .lines()
        .map(|line| serde_json::from_str(line).expect("journal record"))
        .collect();
    assert_eq!(records.len(), 3, "start, turn, and terminal records");
    assert_eq!(records[0]["event"]["type"], "run_start");
    assert_eq!(records[1]["event"]["type"], "model_turn");
    assert_eq!(records[2]["event"]["type"], "run_end");
    assert_eq!(
        records[2]["event"]["data"]["disposition"], "completed",
        "successful run ends with a terminal disposition"
    );
    for record in &records {
        let text = record.to_string();
        assert!(
            !text.contains("hello journal fixture") && !text.contains("SECRET-REPLY-TEXT"),
            "journal leaked prompt or provider reply text"
        );
    }

    // The standalone working directory stays unchanged: no journal or state
    // directory was written beside it.
    assert_eq!(
        std::fs::read_dir(standalone.path())
            .expect("listing standalone directory")
            .count(),
        0,
        "standalone run polluted its working directory"
    );

    // Project scope: the journal routes inside the identified project root.
    let project = tempfile::tempdir().expect("project directory");
    std::fs::write(project.path().join("kvist.toml"), "").expect("mark project root");
    let workdir = project.path().join("nested");
    std::fs::create_dir(&workdir).expect("create nested project directory");
    let output = Command::new(env!("CARGO_BIN_EXE_sav"))
        .current_dir(&workdir)
        .env("XDG_STATE_HOME", state.path())
        .env("XDG_DATA_HOME", state.path())
        .args([
            "model",
            "--provider",
            "ollama",
            "--endpoint",
            &endpoint,
            "--model",
            "local-test",
            "hello project fixture",
        ])
        .output()
        .expect("run project model command");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let project_logs: Vec<_> = std::fs::read_dir(project.path().join(".kvist/logs"))
        .expect("project journal directory")
        .map(|entry| entry.expect("journal entry").path())
        .collect();
    assert_eq!(
        project_logs.len(),
        1,
        "project run must create exactly one journal beside the project root"
    );
    let records = std::fs::read_to_string(&project_logs[0]).expect("read project journal");
    assert!(records.contains("\"run_start\""));
    assert!(records.contains("\"run_end\""));
}

/// The selected scope's journal must be readable by the component's own
/// bounded follower, not merely present on disk: the CLI records a start
/// record, the bounded turn accounting, and a terminal disposition, and the
/// follower accepts the file without an incomplete tail. The two scopes also
/// stay isolated from one another, so a project run leaves no journal in the
/// standalone XDG store and the standalone run writes nothing beside itself.
#[test]
fn each_scope_writes_a_terminal_journal_the_follower_reads_in_isolation() {
    let standalone = tempfile::tempdir().expect("standalone directory");
    let state = tempfile::tempdir().expect("state root");

    // Standalone scope: the working directory holds no project root, so the
    // journal routes under the isolated XDG state root.
    let endpoint = fake_ollama(&["SECRET-REPLY-TEXT"]);
    let output = Command::new(env!("CARGO_BIN_EXE_sav"))
        .current_dir(standalone.path())
        .env("XDG_STATE_HOME", state.path())
        .env("XDG_DATA_HOME", state.path())
        .env("XDG_CONFIG_HOME", state.path())
        .env("HOME", state.path())
        .args([
            "model",
            "--provider",
            "ollama",
            "--endpoint",
            &endpoint,
            "--model",
            "local-test",
            "hello journal fixture",
        ])
        .output()
        .expect("run standalone model command");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let journals = journals_in(&state.path().join("kvist/logs"));
    assert_eq!(
        journals.len(),
        1,
        "standalone run must create exactly one journal in the XDG state root"
    );
    assert_terminal_journal(&journals[0]);
    assert!(
        !journal_text(&journals[0]).contains("hello journal fixture"),
        "journal leaked prompt text"
    );
    assert_eq!(
        fs::read_dir(standalone.path())
            .expect("listing standalone directory")
            .count(),
        0,
        "standalone run polluted its working directory"
    );

    // Project scope: a nested working directory routes beside the enclosing
    // project root and leaves the standalone store untouched.
    let project = tempfile::tempdir().expect("project directory");
    fs::write(project.path().join("kvist.toml"), "").expect("mark project root");
    let workdir = project.path().join("nested");
    fs::create_dir(&workdir).expect("create nested project directory");
    let endpoint = fake_ollama(&["SECRET-REPLY-TEXT"]);
    let output = Command::new(env!("CARGO_BIN_EXE_sav"))
        .current_dir(&workdir)
        .env("XDG_STATE_HOME", state.path())
        .env("XDG_DATA_HOME", state.path())
        .env("XDG_CONFIG_HOME", state.path())
        .env("HOME", state.path())
        .args([
            "model",
            "--provider",
            "ollama",
            "--endpoint",
            &endpoint,
            "--model",
            "local-test",
            "hello project fixture",
        ])
        .output()
        .expect("run project model command");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let project_logs = journals_in(&project.path().join(".kvist/logs"));
    assert_eq!(
        project_logs.len(),
        1,
        "project run must create exactly one journal beside the project root"
    );
    assert_terminal_journal(&project_logs[0]);
    assert_eq!(
        journals_in(&state.path().join("kvist/logs")).len(),
        1,
        "project run leaked a journal into the standalone XDG store"
    );
    assert_eq!(
        fs::read_dir(&workdir)
            .expect("listing nested project directory")
            .count(),
        0,
        "project run polluted its nested working directory"
    );
}

/// Serves complete Ollama turns whose reply text is the given sentinel.
fn fake_ollama(reply_texts: &[&'static str]) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake Ollama");
    let endpoint = format!(
        "http://{}",
        listener.local_addr().expect("fake Ollama address")
    );
    let bodies: Vec<String> = reply_texts
        .iter()
        .map(|content| {
            format!(
                "{{\"model\":\"local-test\",\"created_at\":\"2026-09-01T00:00:00Z\",\"\
                 message\":{{\"role\":\"assistant\",\"content\":\"{content}\"}},\"\
                 done\":true,\"done_reason\":\"stop\",\"prompt_eval_count\":2,\"eval_count\":2}}"
            )
        })
        .collect();
    thread::spawn(move || {
        for body in &bodies {
            let (mut stream, _) = listener.accept().expect("accept model request");
            let _request = read_request(&mut stream);
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .expect("write response");
        }
    });
    endpoint
}

/// Lists the journal files in a routed diagnostic directory.
fn journals_in(directory: &Path) -> Vec<PathBuf> {
    match fs::read_dir(directory) {
        Ok(entries) => entries
            .map(|entry| entry.expect("journal entry").path())
            .collect(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => panic!("cannot list {}: {error}", directory.display()),
    }
}

/// Reads one journal through the component's bounded follower and requires a
/// complete, terminal, well-formed run journal.
fn assert_terminal_journal(path: &Path) {
    let mut follower = JournalFollower::open(path)
        .unwrap_or_else(|error| panic!("cannot follow {}: {error}", path.display()));
    let records = follower
        .poll()
        .unwrap_or_else(|error| panic!("cannot poll {}: {error}", path.display()));
    let types: Vec<&str> = records
        .iter()
        .map(|record| record.event["type"].as_str().expect("event type"))
        .collect();
    assert_eq!(
        types,
        vec!["run_start", "model_turn", "run_end"],
        "journal must record a start record, bounded turn accounting, and a terminal record"
    );
    assert!(
        follower.is_finished(),
        "journal must expose an explicit terminal state"
    );
    follower
        .end_of_input()
        .unwrap_or_else(|error| panic!("journal tail is incomplete: {error}"));
    let text = journal_text(path);
    assert!(
        !text.contains("SECRET-REPLY-TEXT"),
        "journal leaked provider reply text"
    );
}

/// Reads one journal file as text.
fn journal_text(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|error| panic!("cannot read journal: {error}"))
}

#[test]
fn streaming_model_command_preserves_provider_content_exactly() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake Ollama");
    let endpoint = format!(
        "http://{}",
        listener.local_addr().expect("fake Ollama address")
    );
    thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept request");
        let request = read_request(&mut stream);
        assert!(
            String::from_utf8_lossy(&request).contains("\"stream\":true"),
            "stream request was not enabled"
        );

        let response = concat!(
            "{\"model\":\"local-test\",\"created_at\":\"2026-09-01T00:00:00Z\",",
            "\"message\":{\"role\":\"assistant\",",
            "\"content\":\"streamed\"},\"done\":false}\n",
            "{\"model\":\"local-test\",\"created_at\":\"2026-09-01T00:00:01Z\",",
            "\"message\":{\"role\":\"assistant\",",
            "\"content\":\" response\"},\"done\":true,\"done_reason\":\"stop\"}\n"
        );
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{response}",
            response.len()
        )
        .expect("write response");
    });

    let output = Command::new(env!("CARGO_BIN_EXE_sav"))
        .args([
            "model",
            "--provider",
            "ollama",
            "--endpoint",
            &endpoint,
            "--model",
            "local-test",
            "--stream",
            "hello local model",
        ])
        .output()
        .expect("run streaming model command");

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).expect("UTF-8 output"),
        "streamed response"
    );
}
