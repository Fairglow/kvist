use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::Command;
use std::time::Duration;

use serde_json::{Value, json};

fn trial(finish: &str) -> std::process::Output {
    trial_text(finish, "OK", true).0
}

fn request(stream: &mut std::net::TcpStream) -> (String, Vec<u8>) {
    use std::io::{BufRead, BufReader};
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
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

fn respond(stream: &mut std::net::TcpStream, status: &str, body: &str) {
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
}

#[test]
fn host_native_run_can_use_a_tool_then_complete_with_one_result() {
    let root = tempfile::tempdir().unwrap();
    let work = root.path().join("work");
    std::fs::create_dir(&work).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let config = root.path().join("skott.toml");
    std::fs::write(&config, format!(
        "schema_version = 1\ndefault_provider = 'llama-server'\n\
         [[models]]\nid='native'\nprovider='llama-server'\nbase_url='http://{address}'\nmodel='native'\n\
         [sandbox]\nrunner='/no-galla-for-host-mode'\nbackend='/no-bwrap-for-host-mode'\n"
    )).unwrap();
    let model = std::thread::spawn(move || {
        let (mut capacity, _) = listener.accept().unwrap();
        assert_eq!(request(&mut capacity).0, "GET /models HTTP/1.1");
        respond(
            &mut capacity,
            "200 OK",
            r#"{"data":[{"id":"native","meta":{"n_ctx":32768}}]}"#,
        );
        let (mut first, _) = listener.accept().unwrap();
        assert_eq!(request(&mut first).0, "POST /v1/chat/completions HTTP/1.1");
        let call = json!({"choices":[{"delta":{"tool_calls":[{
            "index":0,"id":"tool-1","type":"function",
            "function":{"name":"shell","arguments":"{\"command\":\"printf host > effect\"}"}
        }]},"finish_reason":"tool_calls"}]});
        respond(
            &mut first,
            "200 OK",
            &format!("data: {call}\n\ndata: [DONE]\n\n"),
        );
        let (mut second, _) = listener.accept().unwrap();
        let (path, body) = request(&mut second);
        assert_eq!(path, "POST /v1/chat/completions HTTP/1.1");
        let body: Value = serde_json::from_slice(&body).unwrap();
        assert!(
            body["messages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|message| message["role"] == "tool")
        );
        let answer = json!({"choices":[{"delta":{"content":"finished after the tool"},"finish_reason":"stop"}]});
        respond(
            &mut second,
            "200 OK",
            &format!("data: {answer}\n\ndata: [DONE]\n\n"),
        );
    });
    let output = Command::new(env!("CARGO_BIN_EXE_skott"))
        .args(["--headless", "--json", "--config"])
        .arg(&config)
        .args([
            "--model",
            "native",
            "--profile",
            "generic",
            "--allow-host-execution",
            "--max-results",
            "1",
            "--max-run-secs",
            "10",
            "--cwd",
        ])
        .arg(&work)
        .arg("--log-dir")
        .arg(root.path().join("logs"))
        .arg("Write the effect, then answer.")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    model.join().unwrap();
    let output = String::from_utf8(output.stdout).unwrap();
    assert!(
        output.contains("host_unconfined") && output.contains("finished after the tool"),
        "{output}"
    );
    assert_eq!(
        std::fs::read_to_string(work.join("effect")).unwrap(),
        "host"
    );
}

#[test]
fn confirmed_http_overflow_rotates_the_exact_session_and_only_then_completes() {
    for overflow in [true, false] {
        let root = tempfile::tempdir().unwrap();
        let work = root.path().join("work");
        std::fs::create_dir(&work).unwrap();
        let logs = root.path().join("private");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = listener.local_addr().unwrap();
        let config = root.path().join("skott.toml");
        std::fs::write(&config, format!(
                    "schema_version=1\ndefault_provider='llama-server'\n[[models]]\nid='test'\n\
                     provider='llama-server'\nbase_url='http://{endpoint}'\nmodel='test'\ncontext_limit=4096\n"
                )).unwrap();
        let server = std::thread::spawn(move || {
            let capacity = |stream: &mut std::net::TcpStream, limit: usize| {
                assert_eq!(request(stream).0, "GET /models HTTP/1.1");
                respond(
                    stream,
                    "200 OK",
                    &json!({"data":[{"id":"test","meta":{"n_ctx":limit}}]}).to_string(),
                );
            };
            capacity(&mut listener.accept().unwrap().0, 16384);
            let (mut original, _) = listener.accept().unwrap();
            let (method, body) = request(&mut original);
            assert_eq!(method, "POST /v1/chat/completions HTTP/1.1");
            assert_eq!(
                serde_json::from_slice::<Value>(&body).unwrap()["max_tokens"],
                4096
            );
            respond(
                &mut original,
                "400 Bad Request",
                if overflow {
                    r#"{"error":{"type":"exceed_context_size","message":"private diagnostic","n_ctx":16384,"n_prompt_tokens":16400}}"#
                } else {
                    r#"{"error":{"type":"invalid_request_error","message":"private diagnostic"}}"#
                },
            );
            if !overflow {
                return None;
            }
            capacity(&mut listener.accept().unwrap().0, 32768);
            let (mut fresh, _) = listener.accept().unwrap();
            let (method, body) = request(&mut fresh);
            assert_eq!(method, "POST /v1/chat/completions HTTP/1.1");
            let body: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(body["max_tokens"], 8192);
            assert_eq!(body["messages"].as_array().unwrap().len(), 2);
            let prompt = body["messages"][1]["content"].as_str().unwrap().to_owned();
            respond(
                &mut fresh,
                "200 OK",
                &format!(
                    "data: {}\n\ndata: [DONE]\n\n",
                    json!({"choices":[{"delta":{"content":"done"},"finish_reason":"stop"}],
                            "usage":{"prompt_tokens":3000,"completion_tokens":20,"total_tokens":3020},
                            "timings":{"prompt_ms":250,"predicted_ms":500,"cache_n":100}})
                ),
            );
            Some(prompt)
        });
        let output = Command::new(env!("CARGO_BIN_EXE_skott"))
            .args(["--headless", "--json", "--config"])
            .arg(config)
            .arg("--log-dir")
            .arg(&logs)
            .arg("--cwd")
            .arg(&work)
            .arg("Reply with the original task outcome")
            .output()
            .unwrap();
        let records: Vec<Value> = String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert!(!format!("{records:?}").contains("private diagnostic"));
        assert_eq!(
            output.status.success(),
            overflow,
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let prompt = server.join().unwrap();
        if let Some(prompt) = prompt {
            assert!(prompt.contains("Reply with the original task outcome"));
            assert!(prompt.contains("entries") && prompt.contains("messages/"));
            let index = prompt
                .lines()
                .find_map(|line| line.strip_prefix("Previous session index: "))
                .unwrap();
            let previous: Value = serde_json::from_slice(&std::fs::read(index).unwrap()).unwrap();
            let original = previous["entries"]
                .as_array()
                .unwrap()
                .iter()
                .find(|entry| entry["kind"] == "user")
                .unwrap();
            let original_path = std::path::Path::new(index)
                .parent()
                .unwrap()
                .join(original["path"].as_str().unwrap());
            assert!(
                std::fs::read_to_string(original_path)
                    .unwrap()
                    .contains("Reply with the original task outcome")
            );
            assert_eq!(previous["status"], "completed");
            assert_eq!(
                std::fs::read_dir(&logs)
                    .unwrap()
                    .filter(|entry| entry.as_ref().unwrap().path().is_dir())
                    .count(),
                2
            );
            let progress = records
                .iter()
                .rev()
                .find(|record| record["event"]["type"] == "progress")
                .unwrap();
            let data = &progress["event"]["data"];
            assert_eq!(
                (
                    data["context_tokens"].as_u64(),
                    data["context_limit"].as_u64()
                ),
                (Some(3020), Some(32768))
            );
            assert_eq!(data["generation_tokens_per_sec"], 40.0);
            assert_eq!(data["telemetry"]["rollovers"], 1);
            assert_eq!(records.last().unwrap()["event"]["data"]["answer"], "done");
        } else {
            assert!(
                !records
                    .iter()
                    .any(|record| record["event"]["type"] == "finished")
            );
            assert_eq!(
                std::fs::read_dir(&logs)
                    .unwrap()
                    .filter(|entry| entry.as_ref().unwrap().path().is_dir())
                    .count(),
                1
            );
        }
    }
}

fn trial_text(finish: &str, content: &str, json_output: bool) -> (std::process::Output, String) {
    let root = tempfile::tempdir().unwrap();
    let work = root.path().join("work");
    std::fs::create_dir(&work).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = listener.local_addr().unwrap();
    let config = root.path().join("config.toml");
    std::fs::write(
        &config,
        format!(
            "schema_version=1\nworking_directory={:?}\ndefault_provider='llama-server'\n\
         default_thinking_effort='none'\n[[models]]\nid='test'\n\
         provider='llama-server'\nbase_url='http://{endpoint}'\nmodel='test'\n\
         context_limit=8192\nresponse_reserve=1024\nmax_attempts=1\n",
            work.to_str().unwrap(),
        ),
    )
    .unwrap();
    let finish = finish.to_owned();
    let content = content.to_owned();
    let server = std::thread::spawn(move || {
        let (mut metadata, _) = listener.accept().unwrap();
        assert_eq!(request(&mut metadata).0, "GET /models HTTP/1.1");
        respond(
            &mut metadata,
            "200 OK",
            r#"{"data":[{"id":"test","meta":{"n_ctx":8192}}]}"#,
        );
        let (mut stream, _) = listener.accept().unwrap();
        let (method, body) = request(&mut stream);
        assert_eq!(method, "POST /v1/chat/completions HTTP/1.1");
        let request: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(request["max_tokens"], 1024);
        let delta = serde_json::json!({"model":"test","choices":[{"index":0,"delta":{"content":content},"finish_reason":null}]});
        let body = format!(
            "data: {delta}\n\n\
             data: {{\"choices\":[{{\"index\":0,\"delta\":{{}},\"finish_reason\":\"{finish}\"}}]}}\n\n\
             data: [DONE]\n\n"
        );
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\
            Content-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        )
        .unwrap();
    });
    let mut command = Command::new(env!("CARGO_BIN_EXE_skott"));
    command.args([
        "--config",
        config.to_str().unwrap(),
        "--headless",
        "--log-dir",
        root.path().join("logs").to_str().unwrap(),
        "Reply OK",
    ]);
    if json_output {
        command.arg("--json");
    }
    let output = command.output().unwrap();
    server.join().unwrap();
    let transcript_path = std::fs::read_dir(root.path().join("logs"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.extension().is_some_and(|ext| ext == "log"))
        .unwrap();
    (output, std::fs::read_to_string(transcript_path).unwrap())
}

#[test]
fn plain_answer_escapes_terminal_commands_but_private_text_is_preserved() {
    let sentinel = "answer \u{1b}]52;c;c2VudGluZWw=\u{7}\u{9b}0m\r\nnext\tline";
    let (output, transcript) = trial_text("stop", sentinel, false);
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(
        !text
            .chars()
            .any(|ch| ch.is_control() && ch != '\n' && ch != '\t')
    );
    assert!(
        text.split_whitespace()
            .collect::<Vec<_>>()
            .windows(2)
            .any(|words| words == ["next", "line"])
    );
    assert!(transcript.contains(sentinel));
    let (json_output, _) = trial_text("stop", sentinel, true);
    let last: Value = serde_json::from_str(
        String::from_utf8(json_output.stdout)
            .unwrap()
            .lines()
            .last()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(last["event"]["data"]["answer"], sentinel);
}

#[test]
fn headless_projects_outcomes_to_yaml_without_changing_the_protocol_or_transcript() {
    let answer = r#"{"outcome":"blocked","reason":"**Review needed**\n\n```mermaid\nflowchart LR\nA[Start] --> B[Done]\n```","path":"**literal**"}"#;
    let (human, transcript) = trial_text("stop", answer, false);
    assert!(human.status.success(), "{human:?}");
    let human = String::from_utf8(human.stdout).unwrap();
    for part in [
        "outcome: blocked",
        "reason: |-",
        "Review needed",
        "Start",
        "Done",
        "path: '**literal**'",
    ] {
        assert!(human.contains(part), "{human}");
    }
    for source in ["**Review needed**", "flowchart LR", "\x1b"] {
        assert!(!human.contains(source), "{human}");
    }
    assert!(transcript.contains(answer));

    let (machine, _) = trial_text("stop", answer, true);
    assert!(machine.status.success(), "{machine:?}");
    let machine = String::from_utf8(machine.stdout).unwrap();
    let last: Value = serde_json::from_str(machine.lines().last().unwrap()).unwrap();
    assert_eq!(last["event"]["type"], "run_summary");
    assert_eq!(last["event"]["data"]["answer"], answer);
}

#[test]
fn headless_returns_ordered_versioned_events_without_a_terminal() {
    let output = trial("stop");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        !String::from_utf8_lossy(&output.stderr).contains("private control socket:"),
        "controls must remain disabled by default"
    );
    let lines: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert!(!lines.is_empty());
    for (index, line) in lines.iter().enumerate() {
        assert_eq!(line["schema_version"], 1);
        assert_eq!(line["sequence"], index + 1);
    }
    let last = lines.last().unwrap();
    assert_eq!(last["event"]["type"], "run_summary");
    assert_eq!(last["event"]["data"]["disposition"], "completed");
    assert_eq!(last["event"]["data"]["answer"], "OK");
}

#[test]
fn headless_truncation_has_an_unsuccessful_final_disposition_and_exit() {
    let output = trial("length");
    assert!(!output.status.success());
    let last: Value = serde_json::from_str(
        String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .last()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(last["event"]["type"], "run_summary");
    assert_eq!(last["event"]["data"]["disposition"], "failed");
    assert!(last["event"]["data"]["answer"].is_null());
}

#[test]
fn headless_rejects_agent_writable_logs_before_model_io() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("config.toml");
    std::fs::write(
        &config,
        format!(
            "schema_version=1\nworking_directory={:?}\ndefault_provider='llama-server'\n\
         default_thinking_effort='none'\n[[models]]\nid='test'\nprovider='llama-server'\n\
         base_url='http://127.0.0.1:1'\nmodel='test'\n",
            root.path().to_str().unwrap()
        ),
    )
    .unwrap();
    let logs = root.path().join("logs");
    let output = Command::new(env!("CARGO_BIN_EXE_skott"))
        .args([
            "--config",
            config.to_str().unwrap(),
            "--headless",
            "--log-dir",
            logs.to_str().unwrap(),
            "Reply OK",
        ])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("outside"));
    assert!(!logs.exists());
}

#[test]
fn startup_uses_selected_serving_capacity_without_a_cli_override() {
    let work = tempfile::tempdir().unwrap();
    let logs = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        let mut posted = Vec::new();
        for expected in ["GET /models ", "POST /v1/chat/completions "] {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut request = Vec::new();
            let mut buffer = [0; 8192];
            let end = loop {
                let count = socket.read(&mut buffer).unwrap();
                assert!(count > 0);
                request.extend_from_slice(&buffer[..count]);
                if let Some(at) = request.windows(4).position(|bytes| bytes == b"\r\n\r\n") {
                    break at + 4;
                }
            };
            let head = String::from_utf8(request[..end].to_vec()).unwrap();
            assert!(head.starts_with(expected), "{head}");
            let length = head
                .lines()
                .find_map(|line| line.strip_prefix("Content-Length: "))
                .map(|value| value.trim().parse::<usize>().unwrap())
                .unwrap_or(0);
            while request.len() < end + length {
                let count = socket.read(&mut buffer).unwrap();
                assert!(count > 0);
                request.extend_from_slice(&buffer[..count]);
            }
            let body = if expected.starts_with("GET") {
                json!({"data":[{"id":"test","context_length":1048576,"meta":{"n_ctx":196608,"n_ctx_train":1048576}}]}).to_string()
            } else {
                posted = request[end..].to_vec();
                format!(
                    "data: {}\n\ndata: [DONE]\n\n",
                    json!({"choices":[{"index":0,"delta":{"content":"done"},"finish_reason":"stop"}]})
                )
            };
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
        posted
    });
    let config = work.path().join("config.toml");
    std::fs::write(
        &config,
        format!(
            "schema_version=1\ndefault_provider='llama-server'\n[[models]]\nid='test'\n\
         provider='llama-server'\nbase_url='http://{endpoint}'\nmodel='test'\n"
        ),
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_skott"))
        .args(["--headless", "--json", "--config"])
        .arg(config)
        .arg("--log-dir")
        .arg(logs.path().join("private"))
        .arg("--cwd")
        .arg(work.path())
        .arg("capacity test")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let request: Value = serde_json::from_slice(&server.join().unwrap()).unwrap();
    // Response reserve is a quarter of the serving window,
    // clamped to 32768.
    assert_eq!(request["max_tokens"], 32768);
    let events: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(events[0]["event"]["data"]["context_limit"], 196608);
    assert_eq!(events[0]["event"]["data"]["context_source"], "provider");
}
