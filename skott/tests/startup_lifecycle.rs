//! Exercise the real terminal entry point with deliberately blocked discovery.

use std::fs::File;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::process::{Child, Command, Stdio};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};

use nix::fcntl::{FcntlArg, OFlag, fcntl};
use nix::pty::{Winsize, openpty};
use serde_json::{Value, json};
use unicode_width::UnicodeWidthChar;
use vte::{Params, Parser, Perform};

const TERMINAL_ROWS: u16 = 30;
const TERMINAL_COLUMNS: u16 = 120;

struct Provider {
    endpoint: String,
    tool_failure: bool,
    release: mpsc::Sender<()>,
    requests: mpsc::Receiver<(String, Value)>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Provider {
    fn blocked(block_path: &'static str) -> Self {
        Self::start(block_path, "")
    }

    fn start(block_path: &'static str, extra_sse: &'static str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let (release, gate) = mpsc::channel();
        let (requests, received) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let thread = std::thread::spawn(move || {
            while !stopping.load(Ordering::SeqCst) {
                let (mut socket, _) = match listener.accept() {
                    Ok(pair) => pair,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(2));
                        continue;
                    }
                    Err(error) => panic!("{error}"),
                };
                socket
                    .set_read_timeout(Some(Duration::from_secs(1)))
                    .unwrap();
                let mut headers = Vec::new();
                let mut byte = [0];
                while !headers.ends_with(b"\r\n\r\n") {
                    socket.read_exact(&mut byte).unwrap();
                    headers.push(byte[0]);
                    assert!(headers.len() < 65536);
                }
                let headers = String::from_utf8(headers).unwrap();
                let path = headers.split_whitespace().nth(1).unwrap().to_owned();
                let length = headers
                    .lines()
                    .find_map(|line| {
                        let (key, value) = line.split_once(':')?;
                        key.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                assert!(length < 1024 * 1024);
                let mut body = vec![0; length];
                socket.read_exact(&mut body).unwrap();
                let body = if body.is_empty() {
                    Value::Null
                } else {
                    serde_json::from_slice(&body).unwrap()
                };
                requests.send((path.clone(), body.clone())).unwrap();
                if path == block_path {
                    loop {
                        if stopping.load(Ordering::SeqCst) {
                            return;
                        }
                        match gate.recv_timeout(Duration::from_millis(5)) {
                            Ok(()) => break,
                            Err(mpsc::RecvTimeoutError::Timeout) => {}
                            Err(mpsc::RecvTimeoutError::Disconnected) => return,
                        }
                    }
                }
                let response = match path.as_str() {
                    "/props" => json!({"role":"router","model_alias":"llama-server"}).to_string(),
                    "/models" => json!({"data":[
                        {"id":"Model-A","status":{"value":"unloaded"}},
                        {"id":"Model-B","status":{"value":"loaded"}}
                    ]})
                    .to_string(),
                    "/v1/chat/completions" => {
                        let failure = block_path == "phase4-tool-failure"
                            && !body["messages"]
                                .as_array()
                                .unwrap()
                                .iter()
                                .any(|message| message["role"] == "tool");
                        let content = if block_path == "phase4-repetition" {
                            json!({"content":"intentional repeated output ".repeat(150)})
                        } else if failure {
                            json!({"tool_calls":[{"index":0,"id":"failed-call","type":"function",
                                "function":{"name":"shell","arguments":"{\"command\":\"true\"}"}}]})
                        } else {
                            json!({"content":"answer-ready"})
                        };
                        let delta = json!({"model":body["model"],"choices":[{"index":0,"delta":content,"finish_reason":null}]});
                        let finish = if failure { "tool_calls" } else { "stop" };
                        format!(
                            "{extra_sse}data: {delta}\n\ndata: {{\"choices\":[{{\"index\":0,\"delta\":{{}},\"finish_reason\":\"{finish}\"}}]}}\n\ndata: [DONE]\n\n"
                        )
                    }
                    path if path.starts_with("/props?model=") => {
                        json!({"default_generation_settings":{"n_ctx":32768}}).to_string()
                    }
                    other => panic!("unexpected startup request: {other}"),
                };
                let content_type = if path == "/v1/chat/completions" {
                    "text/event-stream"
                } else {
                    "application/json"
                };
                // Cancellation may close the peer before the fixture responds.
                let _ = write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
                    response.len()
                );
            }
        });
        Self {
            endpoint,
            tool_failure: block_path == "phase4-tool-failure",
            release,
            requests: received,
            stop,
            thread: Some(thread),
        }
    }

    fn next(&self) -> (String, Value) {
        self.requests
            .recv_timeout(Duration::from_secs(3))
            .expect("provider request")
    }

    fn next_inference(&self) -> Value {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let (path, body) = self
                .requests
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("provider inference request");
            match path.as_str() {
                "/v1/chat/completions" => return body,
                "/props" | "/models" => {}
                path if path.starts_with("/props?model=") => {}
                path => panic!("unexpected provider request: {path}"),
            }
        }
    }
}

impl Drop for Provider {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.thread.take().unwrap().join().unwrap();
    }
}

struct Tui {
    child: Child,
    master: File,
    output: Vec<u8>,
    _root: tempfile::TempDir,
    control_logs: Option<tempfile::TempDir>,
}

#[test]
fn application_diagnostics_render_above_the_live_prompt() {
    let provider = Provider::start("/v1/chat/completions", "diagnostic-fixture: unexpected\n\n");
    let mut tui = Tui::start(&provider, Some("a"), false);
    tui.wait_for("Context:");
    tui.type_text(b"run a prompt\r\r");
    provider.next_inference();
    tui.type_text(b"my-draft");
    tui.wait_for("my-draft");

    provider.release.send(()).unwrap();
    for text in [
        "WARN sav::direct_transport:",
        "Warning: ignoring unsupported SSE field",
        "answer-ready",
    ] {
        tui.wait_for(text);
    }
    tui.type_text(b"-still-editable");
    tui.wait_for("my-draft-still-editable");
    let screen = visible_text(&tui.output);
    let prompt_row = screen
        .lines()
        .position(|line| line.contains("my-draft-still-editable"))
        .unwrap();
    for diagnostic in ["WARNsav::direct_transport:", "Warning:ignoringunsupported"] {
        let row = screen
            .lines()
            .position(|line| line.contains(diagnostic))
            .unwrap();
        assert!(row < prompt_row, "{screen}");
    }
    tui.quit();
}

#[test]
fn phase4_real_pty_failed_tool_displays_cause_certainty_and_safe_next_step() {
    let provider = Provider::blocked("phase4-tool-failure");
    let mut tui = Tui::start(&provider, Some("a"), false);
    tui.wait_for("Context:");
    tui.type_text(b"run one command\r\r");
    for text in [
        "permission",
        "fixture",
        "may_have_effects",
        "inspect",
        "replay.",
    ] {
        tui.wait_for(text);
    }
    let screen = visible_text(&tui.output);
    assert!(!screen.contains("✓toolshell"), "{screen}");
    tui.quit();
}

#[test]
fn phase4_real_pty_cli_generation_exception_reaches_native_worker_builder() {
    for flags in [&[][..], &["--disable-generation-loop-detection"][..]] {
        let provider = Provider::blocked("phase4-repetition");
        let mut tui =
            Tui::start_options_with_flags(&provider, Some("a"), false, false, false, flags);
        tui.wait_for("Context:");
        tui.type_text(b"intentional repetitive output\r\r");
        tui.wait_for(if flags.is_empty() { "stalled" } else { "done" });
        tui.quit();
    }
}

#[test]
fn setup_external_profile_opens_the_normal_picker_and_streams_progress() {
    let root = tempfile::tempdir().unwrap();
    let work = root.path().join("work");
    let bin = root.path().join("bin");
    let logs = root.path().join("logs");
    let xdg = root.path().join("config");
    std::fs::create_dir(&work).unwrap();
    std::fs::create_dir(&bin).unwrap();
    let copilot = bin.join("copilot");
    std::fs::write(&copilot, include_bytes!("fixtures/acp_copilot.sh")).unwrap();
    std::fs::set_permissions(&copilot, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(
        work.join("skott.toml"),
        "schema_version = 1\ndefault_provider = 'ollama'\n\
         [[models]]\nid = 'local'\nprovider = 'ollama'\nmodel = 'local'\n\
         base_url = 'http://127.0.0.1:1'\ncontext_limit = 4096\n",
    )
    .unwrap();
    let path = std::env::join_paths([bin.as_path(), std::path::Path::new("/usr/bin")]).unwrap();
    let configure = |command: &mut Command| {
        command
            .current_dir(&work)
            .env("HOME", &work)
            .env("XDG_CONFIG_HOME", &xdg)
            .env("PATH", &path);
    };
    let mut setup = Command::new(env!("CARGO_BIN_EXE_skott"));
    configure(&mut setup);
    let mut child = setup
        .arg("--setup")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"4\n\ngpt-6.2-sol\n")
        .unwrap();
    let setup = child.wait_with_output().unwrap();
    assert!(setup.status.success(), "{setup:?}");

    let launches = work.join("launches");
    // An isolated settings store per launch: the settings file lives in its
    // own temp dir (--settings), while the registry store stays shared under
    // the fixture HOME. Each TUI scenario therefore starts from a clean
    // settings slate (the persistence feature is verified separately).
    let settings_store = tempfile::tempdir().unwrap();
    let mut tui = Tui::launch(tempfile::tempdir().unwrap(), None, |command| {
        configure(command);
        command.args(["--no-logs", "--effort", "high"]).args([
            "--settings",
            settings_store
                .path()
                .join("settings.toml")
                .to_str()
                .unwrap(),
        ]);
    });
    tui.wait_for("skott ready");
    tui.type_text(b"\x1b");
    tui.wait_for("Select model");
    tui.type_text(b"\r");
    tui.wait_for("gpt-6.2-sol");
    tui.type_text(b"j\r");
    tui.wait_for("model: gpt-6.2-sol");
    tui.type_text(b"rfixture prompt\r\r");
    tui.wait_for("needs [hosted_acp.copilot]");
    tui.quit();
    assert!(!launches.exists(), "selection did not authorize execution");

    let settings_store = tempfile::tempdir().unwrap();
    let store_path = settings_store.path().join("settings.toml");
    let mut tui = Tui::launch(tempfile::tempdir().unwrap(), None, |command| {
        configure(command);
        command
            .args([
                "--allow-host-execution",
                "--acp",
                "--effort",
                "high",
                "--max-results",
                "2",
            ])
            .args(["--settings", store_path.to_str().unwrap()])
            .arg("--log-dir")
            .arg(&logs);
    });
    tui.wait_for("model: local");
    tui.wait_for("Context:");
    tui.type_text(b"\x1b");
    tui.wait_for("Select model");
    tui.type_text(b"\r");
    tui.wait_for("gpt-6.2-sol");
    tui.type_text(b"j\r");
    tui.wait_for("model: gpt-6.2-sol");
    assert!(!launches.exists(), "opening the editor launched a prompt");
    tui.type_text(b"rfixture prompt blocked\r\r");
    tui.wait_for("Copilot stopped after Skott denied tool permission");
    assert!(!visible_text(&tui.output).contains("Operationcancelledbyuser"));
    tui.type_text(b"rfixture prompt\r\r");
    for text in [
        "ACP request denied: session/request_permission [edit]",
        "ACP request denied: session/request_permission [execute]",
        "Read fixture finished",
        "Fixture answer",
        "1.05k tok",
    ] {
        tui.wait_for(text);
    }
    // Auto-mode collapses the reasoning run behind its placeholder when
    // the result arrives, so the streamed reasoning is not presented raw
    // on the final screen. Wait for the collapsed placeholder (the
    // reasoning region was logged), then reveal it from the menu to
    // verify the reasoning content itself reached the transcript.
    // Display-only: the logged rows remain either way. The menu must be
    // open and rendered before the hotkey is pressed, so Esc and v are
    // not parsed as one Alt-chord.
    tui.wait_for("thinking hidden");
    tui.type_text(b"\x1b");
    tui.wait_for("skott menu");
    tui.type_text(b"v");
    tui.wait_for("Thinking fixture");
    assert!(!visible_text(&tui.output).contains("Fixturestartupwarning"));
    tui.quit();
    assert_eq!(
        std::fs::read_to_string(&launches).unwrap(),
        "dispatched\ndispatched\n"
    );
    let journals: Vec<_> = std::fs::read_dir(&logs)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("acp-") && name.ends_with(".events.jsonl"))
        })
        .map(|path| std::fs::read_to_string(path).unwrap())
        .collect();
    assert_eq!(journals.len(), 2);
    let blocked = journals
        .iter()
        .find(|log| log.contains("\"disposition\":\"permission_blocked\""))
        .expect("blocked run has a distinct disposition");
    assert!(blocked.contains("\"reason\":\"end_turn\""));
    assert!(!blocked.contains("Operation cancelled by user"));
    let log = journals
        .iter()
        .find(|log| log.contains("\"disposition\":\"completed\""))
        .expect("following prompt completed normally");
    assert!(log.contains("\"total_tokens\":1051"), "{log}");
    let denials: Vec<_> = log
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap()["event"].clone())
        .filter(|event| event["type"] == "acp_request_denied")
        .map(|event| event["data"].clone())
        .collect();
    assert_eq!(
        denials,
        ["edit", "edit", "execute"].map(|tool_kind| serde_json::json!({
            "method":"session/request_permission","tool_kind":tool_kind,"reason":"permission_policy"
        }))
    );
    for text in [
        "Thinking fixture",
        "Read fixture",
        "private tool arguments",
        "private permission args",
        "private permission title",
        "/private/permission-path",
        "Fixture answer",
    ] {
        assert!(!log.contains(text), "{log}");
    }

    let headless = |prompt| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_skott"));
        configure(&mut command);
        command
            .env("COPILOT_OFFLINE", "true")
            .env("COPILOT_MODEL", "wrong-model")
            .env("COPILOT_PROVIDER_BASE_URL", "http://127.0.0.1:1")
            .env(
                "COPILOT_PROVIDERS_CONFIG",
                work.join("unused-providers.json"),
            )
            .args([
                "--headless",
                "--json",
                "--allow-host-execution",
                "--acp",
                "--model",
                "gpt-6.2-sol",
                "--effort",
                "high",
                "--log-dir",
            ])
            .arg(&logs)
            .arg(prompt)
            .output()
            .unwrap()
    };
    let blocked = headless("fixture prompt blocked");
    assert_eq!(blocked.status.code(), Some(1), "{blocked:?}");
    let json = String::from_utf8(blocked.stdout).unwrap();
    assert!(json.contains("Copilot stopped after Skott denied tool permission"));
    assert!(!json.contains("Operation cancelled by user"));
    assert!(!json.contains("\"type\":\"finished\""));
    let summary: Value = serde_json::from_str(json.lines().last().unwrap()).unwrap();
    assert_eq!(summary["event"]["type"], "run_summary");
    assert_eq!(summary["event"]["data"]["disposition"], "failed");
    assert_eq!(summary["event"]["data"]["cancelled"], false);

    let output = headless("fixture prompt");
    assert!(output.status.success(), "{output:?}");
    let json = String::from_utf8(output.stdout).unwrap();
    let events: Vec<Value> = json
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap()["event"].clone())
        .collect();
    assert!(
        events
            .iter()
            .any(|e| e["type"] == "reasoning" && e["data"] == "Thinking fixture")
    );
    assert!(
        events
            .iter()
            .any(|e| e["type"] == "tool_result" && e["data"]["failed"] == false)
    );
    let progress = events
        .iter()
        .rev()
        .find(|e| e["type"] == "progress")
        .unwrap();
    assert_eq!(progress["data"]["token_accounting"], "provider");
    assert_eq!(progress["data"]["total_tokens"], 1051);
    assert_eq!(progress["data"]["context_tokens"], 1024);
    assert_eq!(progress["data"]["context_limit"], 8192);
    for kind in ["edit", "execute"] {
        assert_eq!(
            json.matches(&format!(
                "ACP request denied: session/request_permission [{kind}]"
            ))
            .count(),
            1
        );
    }
    assert!(!json.contains("Fixture startup warning"));
    assert!(!json.contains("private permission args"));
    assert!(!json.contains("private permission title"));
    assert!(!json.contains("/private/permission-path"));
    assert!(!json.contains("private tool arguments"));

    std::fs::write(&copilot, include_bytes!("fixtures/external_prompt.sh")).unwrap();
    let mut tui = Tui::launch(tempfile::tempdir().unwrap(), None, |command| {
        configure(command);
        command.args([
            "--allow-host-execution",
            "--model",
            "gpt-6.2-sol",
            "--effort",
            "high",
            "--max-results",
            "2",
            "--no-logs",
        ]);
    });
    tui.wait_for("External agent (prompt)");
    tui.type_text(b"fixture wait\r\r");
    tui.wait_for("tool: wait-fixture");
    tui.type_text(b"\x03");
    tui.wait_for("completed effects are not rolled back");
    tui.type_text(b"fixture permission denied\r\r");
    tui.wait_for("Copilot denied a tool permission");
    tui.type_text(b"--fixture literal $(touch should-not-exist)\r\r");
    tui.wait_for("Copilot fixture answer");
    tui.quit();
    assert!(!work.join("should-not-exist").exists());
    assert_eq!(
        std::fs::read_to_string(&launches).unwrap(),
        "dispatched\ndispatched\ndispatched\ndispatched\ncopilot\ncopilot\ncopilot\n"
    );
}

// Model the screen operations used by the TUI, not just the printable byte history.
struct Screen {
    cells: Vec<Vec<char>>,
    x: usize,
    y: usize,
}

impl Screen {
    fn new() -> Self {
        Self {
            cells: vec![vec![' '; usize::from(TERMINAL_COLUMNS)]; usize::from(TERMINAL_ROWS)],
            x: 0,
            y: 0,
        }
    }

    fn down(&mut self) {
        if self.y + 1 == self.cells.len() {
            self.cells.rotate_left(1);
            self.cells[self.y].fill(' ');
        } else {
            self.y += 1;
        }
    }
}

impl Perform for Screen {
    fn print(&mut self, ch: char) {
        let width = ch.width().unwrap_or(0);
        if width == 0 {
            return;
        }
        if self.x + width > self.cells[0].len() {
            self.x = 0;
            self.down();
        }
        self.cells[self.y][self.x] = ch;
        for offset in 1..width {
            self.cells[self.y][self.x + offset] = ' ';
        }
        self.x += width;
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            b'\r' => self.x = 0,
            b'\n' => self.down(),
            b'\x08' => self.x = self.x.saturating_sub(1),
            b'\t' => self.x = ((self.x / 8 + 1) * 8).min(self.cells[0].len() - 1),
            _ => {}
        }
    }

    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], ignore: bool, action: char) {
        if ignore || !intermediates.is_empty() {
            return;
        }
        let param = |index, default| {
            params
                .iter()
                .nth(index)
                .map(|value| usize::from(value[0]))
                .unwrap_or(default)
        };
        let columns = self.cells[0].len();
        let rows = self.cells.len();
        match action {
            'H' | 'f' => {
                self.y = param(0, 1).saturating_sub(1).min(rows - 1);
                self.x = param(1, 1).saturating_sub(1).min(columns - 1);
            }
            'A' => self.y = self.y.saturating_sub(param(0, 1).max(1)),
            'B' => self.y = (self.y + param(0, 1).max(1)).min(rows - 1),
            'C' => self.x = (self.x + param(0, 1).max(1)).min(columns - 1),
            'D' => self.x = self.x.saturating_sub(param(0, 1).max(1)),
            'G' => self.x = param(0, 1).saturating_sub(1).min(columns - 1),
            'd' => self.y = param(0, 1).saturating_sub(1).min(rows - 1),
            'J' => match param(0, 0) {
                0 => {
                    self.cells[self.y][self.x..].fill(' ');
                    for row in &mut self.cells[self.y + 1..] {
                        row.fill(' ');
                    }
                }
                1 => {
                    self.cells[self.y][..=self.x.min(columns - 1)].fill(' ');
                    for row in &mut self.cells[..self.y] {
                        row.fill(' ');
                    }
                }
                2 | 3 => self.cells.iter_mut().for_each(|row| row.fill(' ')),
                _ => {}
            },
            'K' => match param(0, 0) {
                0 => self.cells[self.y][self.x..].fill(' '),
                1 => self.cells[self.y][..=self.x.min(columns - 1)].fill(' '),
                2 => self.cells[self.y].fill(' '),
                _ => {}
            },
            _ => {}
        }
    }
}

fn visible_text(bytes: &[u8]) -> String {
    let mut screen = Screen::new();
    Parser::new().advance(&mut screen, bytes);
    screen
        .cells
        .iter()
        .map(|row| {
            row.iter()
                .filter(|ch| !ch.is_whitespace())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn terminal_result_limit_prints_answer_after_restoring_the_terminal() {
    let provider = Provider::blocked("/v1/chat/completions");
    let mut tui = Tui::start_options_with_flags(
        &provider,
        Some("a"),
        false,
        false,
        false,
        &["--max-results", "1", "finish one task"],
    );
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut released = false;
    loop {
        let mut bytes = [0; 32768];
        match tui.master.read(&mut bytes) {
            Ok(count) => tui.output.extend_from_slice(&bytes[..count]),
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock
                    || error.raw_os_error() == Some(nix::libc::EIO) => {}
            Err(error) => panic!("terminal read: {error}"),
        }
        while let Ok((path, _)) = provider.requests.try_recv() {
            if path == "/v1/chat/completions" {
                assert!(!released, "unexpected extra model request");
                provider.release.send(()).unwrap();
                released = true;
            }
        }
        if let Some(status) = tui.child.try_wait().unwrap()
            && let Some((_, restored)) =
                String::from_utf8_lossy(&tui.output).rsplit_once("\x1b[?1049l")
            && restored.contains("answer-ready")
        {
            assert!(status.success());
            break;
        }
        assert!(
            Instant::now() < deadline,
            "terminal did not restore and print the final result: {}",
            String::from_utf8_lossy(&tui.output)
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn terminal_output_matches_input_across_interleaved_redraws() {
    let prompt = "typed-before-discovery";
    let mut output = Vec::new();
    let mut typed = String::new();
    for (index, ch) in prompt.chars().enumerate() {
        if index == 1 {
            output.extend_from_slice(b"\x1b[5;1HToolchains: generic");
        }
        write!(
            output,
            "\x1b[28;{}H\x1b[38;5;15m{ch}\x1b[7m \x1b[0m",
            index + 1
        )
        .unwrap();
        typed.push(ch);
        assert!(visible_text(&output).contains(&typed));
    }
}

#[test]
fn terminal_output_does_not_match_erased_input() {
    let output = b"\x1b[28;1Htyped-before-discovery\x1b[28;1H\x1b[2K";
    assert!(!visible_text(output).contains("typed-before-discovery"));
}

#[test]
fn terminal_output_does_not_match_overwritten_input() {
    let output = b"\x1b[28;1Htyped-before-discovery\x1b[28;1Hedited";
    let text = visible_text(output);
    assert!(text.contains("editedbefore-discovery"));
    assert!(!text.contains("typed-before-discovery"));
}

#[test]
fn terminal_output_does_not_match_cleared_screen() {
    let output = b"\x1b[28;1Htyped-before-discovery\x1b[2J";
    assert!(!visible_text(output).contains("typed-before-discovery"));
}

#[test]
fn terminal_output_does_not_join_separate_rows() {
    let output = b"\x1b[1;1Htyped-before-\x1b[2;1Hdiscovery";
    assert!(!visible_text(output).contains("typed-before-discovery"));
}

#[test]
fn interactive_control_socket_cancels_quiet_provider_without_becoming_context_or_evidence() {
    use sav::observation::{ControlRequest, send_control};
    let provider = Provider::blocked("/v1/chat/completions");
    let mut tui = Tui::start_options(&provider, Some("a"), false, false, true);
    tui.wait_for("private control socket:");
    let screen = visible_text(&tui.output);
    let path = screen
        .lines()
        .find_map(|line| {
            let (_, path) = line.split_once("privatecontrolsocket:")?;
            let end = path.find("/control.sock")? + "/control.sock".len();
            Some(std::path::PathBuf::from(&path[..end]))
        })
        .expect("operator control capability");
    assert!(
        path.exists(),
        "printed control path must be usable: {}",
        path.display()
    );
    tui.type_text(b"operator controlled task\r\r");
    let request = provider.next_inference();
    assert!(!request.to_string().contains(path.to_str().unwrap()));
    let reply = send_control(&path, &ControlRequest::cancel(71), Duration::from_secs(1)).unwrap();
    assert_eq!(reply.status, "cancellation_requested");
    tui.wait_for("cancelled");
    let late = send_control(
        &path,
        &ControlRequest::guide(72, "late guide"),
        Duration::from_secs(1),
    )
    .unwrap();
    assert_eq!(late.status, "rejected");
    let logs = tui.control_logs.as_ref().unwrap().path().join("private");
    tui.quit();
    assert!(!path.exists(), "quit removes the owner capability");
    let capability = path.to_str().unwrap().as_bytes();
    let mut directories = vec![logs];
    while let Some(directory) = directories.pop() {
        for file in std::fs::read_dir(directory).unwrap() {
            let file = file.unwrap();
            if file.file_type().unwrap().is_dir() {
                directories.push(file.path());
            } else {
                let bytes = std::fs::read(file.path()).unwrap();
                assert!(
                    !bytes
                        .windows(capability.len())
                        .any(|part| part == capability),
                    "operator capability leaked into durable evidence"
                );
            }
        }
    }
}

impl Tui {
    fn start(provider: &Provider, explicit: Option<&str>, discover_capacity: bool) -> Self {
        Self::start_with_ignore(provider, explicit, discover_capacity, false)
    }

    fn start_with_ignore(
        provider: &Provider,
        explicit: Option<&str>,
        discover_capacity: bool,
        fifo: bool,
    ) -> Self {
        Self::start_options(provider, explicit, discover_capacity, fifo, false)
    }

    fn start_options(
        provider: &Provider,
        explicit: Option<&str>,
        discover_capacity: bool,
        fifo: bool,
        allow_control: bool,
    ) -> Self {
        Self::start_options_with_flags(
            provider,
            explicit,
            discover_capacity,
            fifo,
            allow_control,
            &[],
        )
    }

    fn start_options_with_flags(
        provider: &Provider,
        explicit: Option<&str>,
        discover_capacity: bool,
        fifo: bool,
        allow_control: bool,
        flags: &[&str],
    ) -> Self {
        let fixture_parent = std::env::current_dir().unwrap();
        let root = tempfile::tempdir_in(&fixture_parent).unwrap();
        let control_logs = allow_control.then(|| tempfile::tempdir_in(&fixture_parent).unwrap());
        if fifo {
            nix::unistd::mkfifo(
                &root.path().join(".gitignore"),
                nix::sys::stat::Mode::S_IRUSR,
            )
            .unwrap();
        }
        let config = root.path().join("skott.toml");
        let workdir = if provider.tool_failure {
            let work = root.path().join("work");
            std::fs::create_dir(&work).unwrap();
            work
        } else {
            root.path().to_owned()
        };
        let sandbox = if provider.tool_failure {
            let runner = root.path().canonicalize().unwrap().join("runner");
            let launcher = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/subprocess_runner.sh");
            std::fs::copy(&launcher, &runner).unwrap();
            assert_eq!(
                std::fs::read(&runner).unwrap(),
                std::fs::read(&launcher).unwrap()
            );
            assert_ne!(
                std::fs::metadata(&runner).unwrap().permissions().mode() & 0o111,
                0,
                "copied fixture launcher must remain executable"
            );
            std::fs::write(
                root.path().join("script"),
                "cat >/dev/null; printf 'permission fixture' >&2; exit 7\n",
            )
            .unwrap();
            let backend = std::fs::canonicalize("/usr/bin/true").expect("resolve the test backend");
            format!("[sandbox]\nrunner={runner:?}\nbackend={backend:?}\n")
        } else {
            String::new()
        };
        let capacity = if discover_capacity {
            ""
        } else {
            "context_limit=32768\n"
        };
        std::fs::write(&config, format!(
            "schema_version=1\nworking_directory={:?}\ndefault_provider='llama-server'\n\
             default_thinking_effort='none'\n{sandbox}[tool_profiles]\n\
             rust='off'\npython='off'\njavascript='off'\ngo='off'\nc='off'\n\
             [[models]]\nid='a'\nprovider='llama-server'\nmodel='Model-A'\nbase_url={:?}\nis_default=true\n{capacity}\
             [[models]]\nid='b'\nprovider='llama-server'\nmodel='Model-B'\nbase_url={:?}\n{capacity}",
             workdir.to_str().unwrap(), provider.endpoint, provider.endpoint,
        )).unwrap();
        let config_home = root.path().join("test-user");
        Self::launch(root, control_logs, |command| {
            command
                .arg("--config")
                .arg(config)
                .env("TMPDIR", &fixture_parent)
                .env("HOME", &config_home)
                .env("XDG_CONFIG_HOME", &config_home);
            if let Some(id) = explicit {
                command.args(["--model", id]);
            }
            command.args(flags);
            if !allow_control {
                command.arg("--no-logs");
            }
        })
    }

    fn launch(
        root: tempfile::TempDir,
        control_logs: Option<tempfile::TempDir>,
        configure: impl FnOnce(&mut Command),
    ) -> Self {
        let pty = openpty(
            Some(&Winsize {
                ws_row: TERMINAL_ROWS,
                ws_col: TERMINAL_COLUMNS,
                ws_xpixel: 0,
                ws_ypixel: 0,
            }),
            None,
        )
        .unwrap();
        let master = File::from(pty.master);
        let slave = File::from(pty.slave);
        fcntl(&master, FcntlArg::F_SETFL(OFlag::O_NONBLOCK)).unwrap();
        // Crossterm prefers /dev/tty over stdin for terminal state and size,
        // so give the child its own controlling terminal (this pty) instead
        // of inheriting the host's. `--wait` makes setsid exit with the
        // child's status so try_wait/kill target the right process.
        let mut command = Command::new("setsid");
        command.args(["--ctty", "--wait", env!("CARGO_BIN_EXE_skott")]);
        command
            .env("TERM", "xterm-256color")
            .env("SKOTT_LOG", "warn")
            .stdin(Stdio::from(slave.try_clone().unwrap()))
            .stdout(Stdio::from(slave.try_clone().unwrap()))
            .stderr(Stdio::from(slave));
        if let Some(logs) = &control_logs {
            command
                .arg("--allow-control")
                .arg("--log-dir")
                .arg(logs.path().join("private"));
        }
        configure(&mut command);
        let child = command.spawn().unwrap();
        Self {
            child,
            master,
            output: Vec::new(),
            _root: root,
            control_logs,
        }
    }

    fn wait_for(&mut self, text: &str) {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let mut bytes = [0; 32768];
            match self.master.read(&mut bytes) {
                Ok(count) => self.output.extend_from_slice(&bytes[..count]),
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(error) => panic!("terminal read: {error}"),
            }
            if visible_text(&self.output).contains(
                &text
                    .chars()
                    .filter(|ch| !ch.is_whitespace())
                    .collect::<String>(),
            ) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "missing {text:?}: {}",
                String::from_utf8_lossy(&self.output)
            );
            assert!(
                self.child.try_wait().unwrap().is_none(),
                "TUI exited: {}",
                String::from_utf8_lossy(&self.output)
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn type_text(&mut self, bytes: &[u8]) {
        self.master.write_all(bytes).unwrap();
    }

    fn quit(&mut self) {
        let started = Instant::now();
        self.type_text(b"\x11");
        let deadline = started + Duration::from_secs(1);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                assert!(status.success());
                break;
            }
            assert!(
                Instant::now() < deadline,
                "quit did not cancel background work promptly"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        let mut bytes = [0; 32768];
        while let Ok(count) = self.master.read(&mut bytes) {
            if count == 0 {
                break;
            }
            self.output.extend_from_slice(&bytes[..count]);
        }
        assert!(
            self.output
                .windows(b"\x1b[?1049l".len())
                .any(|bytes| bytes == b"\x1b[?1049l"),
            "terminal not restored"
        );
    }
}

impl Drop for Tui {
    fn drop(&mut self) {
        if self.child.try_wait().unwrap().is_none() {
            self.child.kill().unwrap();
            self.child.wait().unwrap();
        }
    }
}

#[test]
fn prompt_is_editable_and_quit_is_fast_while_model_discovery_is_blocked() {
    let provider = Provider::blocked("/props");
    let started = Instant::now();
    let mut tui = Tui::start(&provider, None, false);
    tui.wait_for("skott ready");
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "prompt waited for discovery"
    );
    assert_eq!(provider.next().0, "/props");
    tui.type_text(b"typed-before-discovery");
    tui.wait_for("typed-before-discovery");
    assert!(
        provider.requests.try_recv().is_err(),
        "no inference during discovery"
    );
    tui.quit();
}

#[test]
fn gitignore_fifo_cannot_block_discovery_or_quit() {
    let provider = Provider::blocked("/props");
    let mut tui = Tui::start_with_ignore(&provider, None, false, true);
    tui.wait_for("skott ready");
    tui.wait_for("Toolchains:");
    tui.quit();
}

#[test]
fn submitted_prompts_wait_for_router_discovery_and_use_the_loaded_model() {
    let provider = Provider::blocked("/props");
    let mut tui = Tui::start(&provider, None, false);
    tui.wait_for("skott ready");
    assert_eq!(provider.next().0, "/props");
    tui.type_text(b"first-pending\r\r");
    tui.wait_for("first-pending");
    tui.type_text(b"second-pending\r\r");
    tui.wait_for("second-pending");
    assert!(provider.requests.try_recv().is_err());
    provider.release.send(()).unwrap();
    assert_eq!(provider.next().0, "/models");
    for prompt in ["first-pending", "second-pending"] {
        let request = provider.next_inference();
        assert_eq!(request["model"], "Model-B");
        assert!(
            request["messages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|message| message["content"]
                    .as_str()
                    .is_some_and(|text| text.contains(prompt)))
        );
    }
    tui.wait_for("answer-ready");
    tui.quit();
    let output = String::from_utf8_lossy(&tui.output);
    assert!(!output.contains("sha256:"));
    assert!(!output.contains("context/usage accounting"));
}

#[test]
fn manual_model_choice_survives_a_late_active_model_result() {
    let provider = Provider::blocked("/props");
    let mut tui = Tui::start(&provider, None, false);
    tui.wait_for("skott ready");
    assert_eq!(provider.next().0, "/props");
    // From an unselected model, Tab cycles to b, then a.
    tui.type_text(b"\t\tmanual-choice\r\r");
    tui.wait_for("manual-choice");
    provider.release.send(()).unwrap();
    assert_eq!(provider.next().0, "/models");
    let request = provider.next_inference();
    assert_eq!(request["model"], "Model-A");
    tui.wait_for("answer-ready");
    tui.type_text(b"after-discovery\r\r");
    let request = provider.next_inference();
    assert_eq!(request["model"], "Model-A");
    tui.quit();
}

#[test]
fn explicit_selection_skips_active_probe_and_capacity_wait_is_cancellable() {
    let provider = Provider::blocked("/models");
    let mut tui = Tui::start(&provider, Some("a"), true);
    tui.wait_for("skott ready");
    assert_eq!(provider.next().0, "/models");
    tui.type_text(b"editable-during-capacity");
    tui.wait_for("editable-during-capacity");
    tui.quit();
}

#[test]
fn settings_persist_per_user_across_projects_and_invocations() {
    // The per-user settings store: one store for the user, shared across
    // projects and working directories. The fixture gives both launches the
    // same XDG config home (the per-user store) while each has its own
    // project config and working directory.
    let root = tempfile::tempdir().unwrap();
    let user_home = root.path().join("user");
    std::fs::create_dir(&user_home).unwrap();
    // With XDG_CONFIG_HOME set to the fixture user home, the per-user store
    // lives at $XDG_CONFIG_HOME/skott/settings.toml.
    let settings_path = user_home.join("skott").join("settings.toml");
    let store = settings_path.parent().unwrap().to_owned();
    std::fs::create_dir_all(&store).unwrap();
    let path = std::env::join_paths([std::path::Path::new("/usr/bin")]).unwrap();

    let project_one = root.path().join("project-one");
    std::fs::create_dir_all(project_one.join("work")).unwrap();
    std::fs::write(
        project_one.join("skott.toml"),
        format!(
            "schema_version=1\nworking_directory={:?}\ndefault_provider='llama-server'\n\
             default_thinking_effort='none'\n[[models]]\nid='a'\nprovider='llama-server'\n\
             model='Model-A'\nbase_url='http://127.0.0.1:1'\ncontext_limit=4096\n\
             [[models]]\nid='b'\nprovider='llama-server'\nmodel='Model-B'\n\
             base_url='http://127.0.0.1:1'\ncontext_limit=4096\n",
            project_one.join("work"),
        ),
    )
    .unwrap();
    let project_two = root.path().join("project-two");
    std::fs::create_dir_all(project_two.join("work")).unwrap();
    std::fs::write(
        project_two.join("skott.toml"),
        format!(
            "schema_version=1\nworking_directory={:?}\ndefault_provider='llama-server'\n\
             default_thinking_effort='none'\n[[models]]\nid='a'\nprovider='llama-server'\n\
             model='Model-A'\nbase_url='http://127.0.0.1:1'\ncontext_limit=4096\n\
             [[models]]\nid='b'\nprovider='llama-server'\nmodel='Model-B'\n\
             base_url='http://127.0.0.1:1'\ncontext_limit=4096\n",
            project_two.join("work"),
        ),
    )
    .unwrap();

    // First invocation in project one: select model b, raise the thinking
    // effort to high, cycle the theme. Every change is retained per user.
    let mut first = Command::new("setsid");
    first.args(["--ctty", "--wait", env!("CARGO_BIN_EXE_skott")]);
    let first_pty = openpty(
        Some(&Winsize {
            ws_row: TERMINAL_ROWS,
            ws_col: TERMINAL_COLUMNS,
            ws_xpixel: 0,
            ws_ypixel: 0,
        }),
        None,
    )
    .unwrap();
    let mut first_master = File::from(first_pty.master);
    let first_slave = File::from(first_pty.slave);
    fcntl(&first_master, FcntlArg::F_SETFL(OFlag::O_NONBLOCK)).unwrap();
    let mut first = first
        .current_dir(&project_one)
        .env("TERM", "xterm-256color")
        .env("HOME", &user_home)
        .env("XDG_CONFIG_HOME", &user_home)
        .env("PATH", &path)
        .env("SKOTT_LOG", "warn")
        .arg("--config")
        .arg(project_one.join("skott.toml"))
        .arg("--no-logs")
        .stdin(Stdio::from(first_slave.try_clone().unwrap()))
        .stdout(Stdio::from(first_slave.try_clone().unwrap()))
        .stderr(Stdio::from(first_slave))
        .spawn()
        .unwrap();

    // Wait for the first TUI to become ready and drive its settings changes:
    // Tab selects model b, Shift+Tab raises the effort, Ctrl+S cycles the
    // theme. Each change persists immediately to the per-user store.
    let mut output = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        let mut bytes = [0; 32768];
        match first_master.read(&mut bytes) {
            Ok(count) => output.extend_from_slice(&bytes[..count]),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(error) => panic!("first TUI read: {error}"),
        }
        if visible_text(&output).contains("skottready") {
            break;
        }
        assert!(Instant::now() < deadline, "first TUI never became ready");
        assert!(
            first.try_wait().unwrap().is_none(),
            "first TUI exited early: {}",
            String::from_utf8_lossy(&output)
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    // Tab -> model b; Shift+Tab -> effort up from none to minimal; another
    // Shift+Tab -> low; Ctrl+S -> theme cycle.
    first_master.write_all(b"\t\x1b[Z\x1b[Z\x13").unwrap();
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        let mut bytes = [0; 32768];
        match first_master.read(&mut bytes) {
            Ok(count) => output.extend_from_slice(&bytes[..count]),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(error) => panic!("first TUI read: {error}"),
        }
        if visible_text(&output).contains("model:b")
            && visible_text(&output).contains("thinking:low")
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "first TUI changes never rendered: {}",
            String::from_utf8_lossy(&output)
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    first_master.write_all(b"\x11").unwrap();
    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        if let Some(status) = first.try_wait().unwrap() {
            assert!(status.success(), "first TUI exited with {status:?}");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "first TUI did not quit promptly: {}",
            String::from_utf8_lossy(&output)
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    let mut bytes = [0; 32768];
    while let Ok(count) = first_master.read(&mut bytes) {
        if count == 0 {
            break;
        }
        output.extend_from_slice(&bytes[..count]);
    }

    // The store now holds the retained settings: the selected model, the
    // effort preference for agent a (the selected model was b, so the
    // preference is keyed to b), and the cycled theme.
    let retained = std::fs::read_to_string(&settings_path)
        .expect("the per-user settings store must exist after the first run");
    assert!(retained.contains("model"), "{retained}");
    assert!(retained.contains("effort_by_model"), "{retained}");
    assert!(retained.contains("theme"), "{retained}");

    // Second invocation in project two — a different project and working
    // directory, same user: the retained settings are restored automatically.
    let mut second = Command::new("setsid");
    second.args(["--ctty", "--wait", env!("CARGO_BIN_EXE_skott")]);
    let second_pty = openpty(
        Some(&Winsize {
            ws_row: TERMINAL_ROWS,
            ws_col: TERMINAL_COLUMNS,
            ws_xpixel: 0,
            ws_ypixel: 0,
        }),
        None,
    )
    .unwrap();
    let mut second_master = File::from(second_pty.master);
    let second_slave = File::from(second_pty.slave);
    fcntl(&second_master, FcntlArg::F_SETFL(OFlag::O_NONBLOCK)).unwrap();
    let mut second = second
        .current_dir(&project_two)
        .env("TERM", "xterm-256color")
        .env("HOME", &user_home)
        .env("XDG_CONFIG_HOME", &user_home)
        .env("PATH", &path)
        .env("SKOTT_LOG", "warn")
        .arg("--config")
        .arg(project_two.join("skott.toml"))
        .arg("--no-logs")
        .stdin(Stdio::from(second_slave.try_clone().unwrap()))
        .stdout(Stdio::from(second_slave.try_clone().unwrap()))
        .stderr(Stdio::from(second_slave))
        .spawn()
        .unwrap();

    // The second TUI restores the retained model selection (b) automatically
    // — the header shows it selected without any explicit flag.
    let mut output = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        let mut bytes = [0; 32768];
        match second_master.read(&mut bytes) {
            Ok(count) => output.extend_from_slice(&bytes[..count]),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(error) => panic!("second TUI read: {error}"),
        }
        if visible_text(&output).contains("skottready") && visible_text(&output).contains("model:b")
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "second TUI never restored settings"
        );
        assert!(
            second.try_wait().unwrap().is_none(),
            "second TUI exited early: {}",
            String::from_utf8_lossy(&output)
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    second_master.write_all(b"\x11").unwrap();
    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        if let Some(status) = second.try_wait().unwrap() {
            assert!(status.success(), "second TUI exited with {status:?}");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "second TUI did not quit promptly: {}",
            String::from_utf8_lossy(&output)
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    let mut bytes = [0; 32768];
    while let Ok(count) = second_master.read(&mut bytes) {
        if count == 0 {
            break;
        }
        output.extend_from_slice(&bytes[..count]);
    }
}
