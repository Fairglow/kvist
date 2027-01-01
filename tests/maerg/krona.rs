use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    os::fd::AsFd,
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use nix::{
    poll::{PollFd, PollFlags, poll},
    pty::{Winsize, openpty},
};
use serde_json::{Value, json};

const KVIST: &str = env!("CARGO_BIN_EXE_kvist");

fn command(home: &Path, root: &Path) -> Command {
    let mut command = Command::new(KVIST);
    configure(&mut command, home, root);
    command
}

fn configure(command: &mut Command, home: &Path, root: &Path) {
    command
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_STATE_HOME", home.join("state"))
        .env("XDG_DATA_HOME", home.join("data"))
        .env("XDG_CACHE_HOME", home.join("cache"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("TERM", "xterm-256color")
        .current_dir(root);
}

fn checked(home: &Path, root: &Path, args: &[&str]) -> Value {
    let output = command(home, root).args(args).output().unwrap();
    assert!(output.status.success(), "{args:?}: {output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

struct Wire {
    child: Child,
    send: ChildStdin,
    receive: BufReader<ChildStdout>,
    id: u64,
}

impl Wire {
    fn start(home: &Path, root: &Path) -> Self {
        let mut child = command(home, root)
            .arg("krona-mcp")
            .arg(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let send = child.stdin.take().unwrap();
        let receive = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            send,
            receive,
            id: 0,
        }
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        writeln!(
            self.send,
            "{}",
            json!({
                "jsonrpc":"2.0", "id":self.id, "method":method, "params":params
            })
        )
        .unwrap();
        let response = self.reply();
        assert_eq!(response["id"], self.id, "{response}");
        response
    }

    fn reply(&mut self) -> Value {
        let mut line = String::new();
        assert_ne!(self.receive.read_line(&mut line).unwrap(), 0);
        serde_json::from_str(&line).unwrap()
    }

    fn initialize(&mut self) {
        let response = self.request(
            "initialize",
            json!({
                "protocolVersion":"2025-11-25", "capabilities":{},
                "clientInfo":{"name":"contract test","version":"1"},
            }),
        );
        assert_eq!(response["result"]["protocolVersion"], "2025-11-25");
        writeln!(
            self.send,
            r#"{{"jsonrpc":"2.0","method":"notifications/initialized"}}"#
        )
        .unwrap();
    }

    fn call(&mut self, name: &str, args: Value) -> Value {
        self.request("tools/call", json!({"name":name,"arguments":args}))["result"]["structuredContent"].clone()
    }
}

impl Drop for Wire {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn krona_mcp_pins_scope_pages_and_only_exposes_reads() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("project");
    fs::create_dir(&root).unwrap();
    checked(home.path(), &root, &["init"]);
    checked(home.path(), &root, &["component", "new", "src/alpha"]);
    checked(home.path(), &root, &["component", "new", "src/beta"]);
    let mut wire = Wire::start(home.path(), &root);
    assert_eq!(
        wire.request("tools/list", json!({}))["error"]["code"],
        -32000
    );
    wire.initialize();
    let tools = wire.request("tools/list", json!({}));
    let names: Vec<_> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| {
            assert_eq!(tool["annotations"]["readOnlyHint"], true);
            assert!(tool["outputSchema"].is_object());
            tool["name"].as_str().unwrap()
        })
        .collect();
    assert_eq!(
        names,
        [
            "kvist.status",
            "kvist.task_get",
            "kvist.run_get",
            "kvist.document_resolve",
            "kvist.file_read",
            "sovra.list",
            "sovra.get",
            "forma.list",
            "forma.get",
        ]
    );
    let page = wire.call("kvist.status", json!({"limit":1}));
    let cursor = page["next_cursor"]
        .as_str()
        .unwrap_or_else(|| panic!("missing cursor: {page}"));
    let next = wire.call("kvist.status", json!({"limit":1,"cursor":cursor}));
    assert_ne!(
        page["data"]["items"][0]["path"],
        next["data"]["items"][0]["path"]
    );
    checked(home.path(), &root, &["component", "new", "src/gamma"]);
    assert_eq!(
        wire.call("kvist.status", json!({"cursor":cursor}))["code"],
        "StaleCursor"
    );
    assert_eq!(
        wire.call("kvist.status", json!({"project":".."}))["code"],
        "InvalidArguments"
    );
    assert_eq!(
        wire.call("kvist.status", json!({"component":null}))["code"],
        "InvalidArguments"
    );
    assert_eq!(
        wire.call("kvist.document_resolve", json!({"locator":"../VISION.md"}))["code"],
        "InvalidArguments"
    );
    assert_eq!(wire.call("sovra.apply", json!({}))["code"], "NotFound");
    assert_eq!(
        wire.call("krona/document", json!({"locator":"VISION.md"}))["code"],
        "NotFound"
    );
    let doc = root.join("VISION.md");
    let original = fs::read(&doc).unwrap();
    let resolved = wire.call("kvist.document_resolve", json!({"locator":"VISION.md"}));
    assert_eq!(resolved["data"]["canonical_path"], "VISION.md");
    assert!(resolved["data"].get("markdown").is_none());
    assert_eq!(fs::read(&doc).unwrap(), original);
    fs::write(
        &doc,
        "# Fixture\n\n## Inspect this section\n\nVisible text.\n\n## Other heading\n\nDo not include.\n",
    )
    .unwrap();
    let section = wire.request(
        "krona/document",
        json!({"locator":"VISION.md#inspect-this-section"}),
    );
    let data = &section["result"]["structuredContent"]["data"];
    assert_eq!(data["reference"]["section_anchor"], "inspect-this-section");
    let body = data["markdown"].as_str().unwrap();
    assert!(body.contains("Visible text."));
    assert!(!body.contains("Do not include."));

    fs::write(root.join("src/gamma/TODOS.yaml"), "tasks: [").unwrap();
    let status = wire.call("kvist.status", json!({"component":"gamma"}));
    let row = &status["data"]["items"][0];
    assert_eq!(row["queue_available"], false, "{status}");
    assert!(row["ready_count"].is_null(), "{status}");
    let decisions = wire.call("sovra.list", json!({}));
    assert_eq!(decisions["data"]["complete"], false, "{decisions}");
    assert!(
        decisions["data"]["unavailable"]
            .as_array()
            .unwrap()
            .contains(&json!("gamma"))
    );
    assert_eq!(
        wire.call("sovra.list", json!({"component":"gamma"}))["code"],
        "EvidenceUnavailable"
    );

    fs::rename(&doc, home.path().join("outside-vision")).unwrap();
    std::os::unix::fs::symlink(home.path().join("outside-vision"), &doc).unwrap();
    assert_eq!(
        wire.call("kvist.document_resolve", json!({"locator":"VISION.md"}))["code"],
        "EvidenceUnavailable"
    );
    fs::rename(&root, home.path().join("old")).unwrap();
    fs::create_dir(&root).unwrap();
    assert_eq!(
        wire.call("kvist.status", json!({}))["code"],
        "InvalidRevision"
    );
}

#[test]
fn krona_mcp_reads_non_workflow_files_but_rejects_traversal_and_symlinks() {
    let home = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
    let root = home.path().join("project");
    fs::create_dir(&root).unwrap();
    checked(home.path(), &root, &["init"]);
    fs::write(root.join("notes.txt"), "Operator’s notes.\n").unwrap();
    fs::create_dir(root.join("nested")).unwrap();
    let outside = home.path().join("outside.txt");
    fs::write(&outside, "outside fixture content").unwrap();
    std::os::unix::fs::symlink(&outside, root.join("linked.txt")).unwrap();
    std::os::unix::fs::symlink("notes.txt", root.join("local-link.txt")).unwrap();

    let mut wire = Wire::start(home.path(), &root);
    wire.initialize();
    let read = wire.call("kvist.file_read", json!({"path":"notes.txt"}));
    assert_eq!(read["schema_version"], 1);
    assert_eq!(read["data"]["encoding"], "utf-8");
    assert_eq!(read["data"]["content"], "Operator’s notes.\n");
    assert_eq!(read["data"].get("next_offset"), Some(&Value::Null));
    for path in [
        "../outside.txt",
        "nested/../notes.txt",
        "linked.txt",
        "local-link.txt",
    ] {
        let response = wire.request(
            "tools/call",
            json!({"name":"kvist.file_read","arguments":{"path":path}}),
        );
        assert_eq!(response["result"]["isError"], true, "{path}: {response}");
        assert!(!response.to_string().contains("outside fixture content"));
        assert!(!response.to_string().contains("Operator’s notes."));
    }
}

#[test]
fn krona_mcp_rejects_malformed_and_oversized_frames_without_stdout_noise() {
    let home = tempfile::tempdir().unwrap();
    checked(home.path(), home.path(), &["init"]);
    let mut wire = Wire::start(home.path(), home.path());
    writeln!(wire.send, "{{bad json").unwrap();
    assert_eq!(wire.reply()["error"]["code"], -32700);
    writeln!(wire.send, "{}", "x".repeat(4096)).unwrap();
    assert_eq!(wire.reply()["error"]["code"], -32600);
    let mut unexpected = String::new();
    assert_eq!(
        wire.receive.read_line(&mut unexpected).unwrap(),
        0,
        "{unexpected}"
    );
    assert!(!wire.child.wait().unwrap().success());
}

pub(super) struct Terminal {
    child: Child,
    master: File,
    observed: Vec<u8>,
    parser: vte::Parser,
    screen: Screen,
}

struct Screen {
    cells: [[char; 124]; 32],
    row: usize,
    col: usize,
    cursor_visible: bool,
}

impl Default for Screen {
    fn default() -> Self {
        Self {
            cells: [[' '; 124]; 32],
            row: 0,
            col: 0,
            cursor_visible: true,
        }
    }
}

impl vte::Perform for Screen {
    fn print(&mut self, ch: char) {
        if let Some(cell) = self
            .cells
            .get_mut(self.row)
            .and_then(|row| row.get_mut(self.col))
        {
            *cell = ch;
        }
        self.col += unicode_width::UnicodeWidthChar::width(ch).unwrap_or_default();
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            b'\r' => self.col = 0,
            b'\n' => self.row += 1,
            _ => {}
        }
    }

    fn csi_dispatch(&mut self, params: &vte::Params, modes: &[u8], _: bool, command: char) {
        let mut params = params.iter().filter_map(|values| values.first().copied());
        let first = usize::from(params.next().unwrap_or(1).max(1));
        match command {
            'H' | 'f' => {
                self.row = first - 1;
                self.col = usize::from(params.next().unwrap_or(1).max(1)) - 1;
            }
            'A' => self.row = self.row.saturating_sub(first),
            'B' => self.row += first,
            'C' => self.col += first,
            'D' => self.col = self.col.saturating_sub(first),
            'G' => self.col = first - 1,
            'J' if first == 2 => self.cells.fill([' '; 124]),
            'h' | 'l' if modes == b"?" && first == 25 => self.cursor_visible = command == 'h',
            'h' | 'l' if modes == b"?" && first == 1049 => *self = Self::default(),
            _ => {}
        }
    }
}

impl Screen {
    fn text(&self) -> String {
        self.cells
            .iter()
            .map(|row| row.iter().collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

impl Terminal {
    pub(super) fn start(home: &Path, root: &Path, args: &[&str]) -> Self {
        let pty = openpty(
            Some(&Winsize {
                ws_row: 32,
                ws_col: 124,
                ws_xpixel: 0,
                ws_ypixel: 0,
            }),
            None,
        )
        .unwrap();
        let mut command = Command::new("/usr/bin/setsid");
        configure(&mut command, home, root);
        let child = command
            .args(["--ctty", "--wait", KVIST])
            .args(args)
            .stdin(Stdio::from(pty.slave.try_clone().unwrap()))
            .stdout(Stdio::from(pty.slave.try_clone().unwrap()))
            .stderr(Stdio::from(pty.slave))
            .spawn()
            .unwrap();
        Self {
            child,
            master: File::from(pty.master),
            observed: Vec::new(),
            parser: vte::Parser::new(),
            screen: Screen::default(),
        }
    }

    pub(super) fn send(&mut self, bytes: impl AsRef<[u8]>) {
        self.observed.clear();
        self.master.write_all(bytes.as_ref()).unwrap();
    }

    pub(super) fn see(&mut self, marker: &str) {
        self.wait_for(marker, |ui, screen| {
            ui.observed
                .windows(marker.len())
                .any(|bytes| bytes == marker.as_bytes())
                || screen.contains(marker)
                || screen
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .contains(marker)
        });
    }

    fn see_composer(&mut self) {
        self.wait_for("the focused agent prompt", |ui, _| {
            let screen = &ui.screen;
            screen.cursor_visible
                && screen.col == 2
                && screen
                    .cells
                    .get(screen.row)
                    .is_some_and(|row| row.starts_with(&['>', ' ']))
        });
    }

    fn wait_for_exit(&mut self, success: bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                assert_eq!(status.success(), success, "kvist exited with {status}");
                return;
            }
            assert!(Instant::now() < deadline, "Kvist did not exit");
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn see_no_workspace(&self) {
        assert!(
            !self
                .observed
                .windows(8)
                .any(|bytes| bytes == b"\x1b[?1049h"),
            "Krona opened the alternate screen"
        );
    }

    fn wait_for(&mut self, marker: &str, ready: impl Fn(&Self, &str) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(12);
        loop {
            let screen = self.screen.text();
            if ready(self, &screen) {
                return;
            }
            assert!(Instant::now() < deadline, "missing {marker:?}: {screen}");
            let mut fds = [PollFd::new(self.master.as_fd(), PollFlags::POLLIN)];
            if poll(&mut fds, 100u16).unwrap() > 0 {
                let mut buf = [0; 16 * 1024];
                let count = self.master.read(&mut buf).unwrap_or_else(|error| {
                    panic!(
                        "{marker:?}: {error}: {}",
                        String::from_utf8_lossy(&self.observed)
                    )
                });
                assert_ne!(count, 0, "Kvist exited before displaying {marker}");
                self.observed.extend_from_slice(&buf[..count]);
                self.parser.advance(&mut self.screen, &buf[..count]);
            }
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Provider {
    address: SocketAddr,
    checks: Arc<Mutex<Vec<String>>>,
    props_seen: Arc<AtomicBool>,
    stop: mpsc::Sender<()>,
    worker: Option<JoinHandle<()>>,
}

enum Reply {
    Answer(&'static str),
    Tool(&'static str, Value),
    UntilCancelled(mpsc::Sender<()>),
}

impl Provider {
    fn start(reply: impl FnMut(Value) -> Reply + Send + 'static) -> Self {
        Self::start_with_props("unconfigured-model", reply)
    }

    fn start_with_props(
        loaded_model: &str,
        mut reply: impl FnMut(Value) -> Reply + Send + 'static,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let (stop, stopped) = mpsc::channel();
        let checks = Arc::new(Mutex::new(Vec::new()));
        let observed = checks.clone();
        let props_seen = Arc::new(AtomicBool::new(false));
        let props_requested = props_seen.clone();
        let props =
            json!({"model_path":loaded_model,"default_generation_settings":{"n_ctx":131072}})
                .to_string();
        let worker = thread::spawn(move || {
            let mut calls = 0;
            loop {
                let mut stream = match listener.accept() {
                    Ok((stream, _)) => stream,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        if stopped.recv_timeout(Duration::from_millis(10)).is_ok() {
                            break;
                        }
                        continue;
                    }
                    Err(error) => panic!("fixture provider accept: {error}"),
                };
                stream
                    .set_read_timeout(Some(Duration::from_secs(8)))
                    .unwrap();
                let mut input = BufReader::new(&stream);
                let Some(request) = read_request(&mut input) else {
                    props_requested.store(true, Ordering::Relaxed);
                    write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                         Content-Length: {}\r\nConnection: close\r\n\r\n{props}",
                        props.len()
                    )
                    .unwrap();
                    continue;
                };
                if request["messages"]
                    == json!([{"role":"user","content":"Reply with exactly: OK"}])
                {
                    assert_eq!(request["stream"], true);
                    assert!(
                        request
                            .get("tools")
                            .is_none_or(|tools| tools.as_array().is_some_and(Vec::is_empty))
                    );
                    let model = request["model"].as_str().unwrap();
                    observed.lock().unwrap().push(model.to_owned());
                    if model == "unavailable-model" {
                        write!(stream, "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
                    } else {
                        complete(
                            &mut stream,
                            json!({"delta":{"content":"OK"},"finish_reason":"stop"}),
                        );
                    }
                    continue;
                }
                let choice = match reply(request) {
                    Reply::Answer(text) => json!({"delta":{"content":text},"finish_reason":"stop"}),
                    Reply::Tool(name, arguments) => {
                        calls += 1;
                        json!({"delta":{"tool_calls":[{
                            "index":0,"id":format!("fixture-call-{calls}"),"type":"function",
                            "function":{"name":name,"arguments":arguments.to_string()}
                        }]},"finish_reason":"tool_calls"})
                    }
                    Reply::UntilCancelled(accepted) => {
                        accepted.send(()).unwrap();
                        assert_eq!(
                            input.read(&mut [0]).unwrap(),
                            0,
                            "cancel must close the connection"
                        );
                        continue;
                    }
                };
                complete(&mut stream, choice);
            }
        });
        Self {
            address,
            checks,
            props_seen,
            stop,
            worker: Some(worker),
        }
    }

    fn configure(&self, home: &Path, profiles: &[(&str, &str)], roles: &str) {
        let config = home.join("config/kvist");
        fs::create_dir_all(&config).unwrap();
        let mut registry = String::from("schema_version = 1\n");
        for (profile, model) in profiles {
            registry.push_str(&format!(
                "[profiles.{profile}.backend]\nkind = 'native'\nprovider = 'llama-server'\n\
                 base_url = 'http://{}'\nmodel = '{model}'\n",
                self.address,
            ));
        }
        registry.push_str(roles);
        fs::write(config.join("providers.toml"), registry).unwrap();
    }
}

impl Drop for Provider {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(worker) = self.worker.take()
            && let Err(error) = worker.join()
            && !thread::panicking()
        {
            std::panic::resume_unwind(error);
        }
    }
}

fn read_request(input: &mut impl BufRead) -> Option<Value> {
    let mut line = String::new();
    input.read_line(&mut line).unwrap();
    let props = line.starts_with("GET /props ");
    assert!(
        props || line.starts_with("POST /v1/chat/completions "),
        "{line:?}"
    );
    let mut length = None;
    loop {
        line.clear();
        assert_ne!(input.read_line(&mut line).unwrap(), 0);
        if line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = Some(value.trim().parse().unwrap());
        }
    }
    if props {
        assert_eq!(length.unwrap_or(0), 0);
        return None;
    }
    let mut body = vec![0; length.unwrap()];
    input.read_exact(&mut body).unwrap();
    Some(serde_json::from_slice(&body).unwrap())
}

fn complete(stream: &mut TcpStream, choice: Value) {
    let body = format!("data: {}\n\ndata: [DONE]\n\n", json!({"choices":[choice]}));
    write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
}

fn last_message(request: &Value) -> &Value {
    request["messages"].as_array().unwrap().last().unwrap()
}

pub(super) fn workspace_provider(home: &Path) -> impl Drop + use<> {
    let provider = Provider::start(|request| {
        let message = last_message(&request);
        if message["role"] == "tool" {
            return Reply::Answer("Request sent to Krona.");
        }
        let prompt = message["content"].as_str().unwrap();
        let args = match prompt {
            "Open the project vision." => json!({"action":"open_document","locator":"VISION.md"}),
            "Watch the root component." => json!({"action":"watch","component":"."}),
            "Preview a new project here." => json!({"action":"preview_initialization"}),
            "Please close this workspace." => json!({"action":"quit"}),
            _ => match prompt.strip_prefix("Preview the decision plan ") {
                Some(plan) => json!({"action":"preview_decision","component":"src","plan":plan}),
                None => return Reply::Answer("Ready to chat."),
            },
        };
        Reply::Tool("krona_workspace", args)
    });
    provider.configure(home, &[("fixture", "fixture-model")], "");
    provider
}

#[test]
fn krona_is_default_but_explicit_output_and_bark_keep_their_own_paths() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    assert_eq!(checked(path, path, &[])["command"], "help");
    let mut redirected = Terminal::start(path, path, &["--json"]);
    redirected.see(r#""command":"help""#);
    let mut missing = Terminal::start(path, path, &[]);
    missing.see("Krona needs a reachable, enabled native agent");
    missing.see("kvist agent setup");
    missing.see("kvist bark");
    missing.see_no_workspace();
    missing.wait_for_exit(false);
    let _provider = workspace_provider(path);
    let mut krona = Terminal::start(path, path, &[]);
    krona.see("No Kvist project was found");
    krona.see_composer();
    assert!(!path.join(".kvist").exists());
    krona.send("\x08");
    krona.see("What it does");
    krona.see_composer();
    krona.send(b"\x1b[24~");
    krona.see("Filter:");
    krona.send(b"\r");
    krona.see("What it does");
    krona.send(b"\x02");
    krona.see("Tab / Shift+Tab complete");
    krona.send(b"\x11");
    krona.see("Returned from Bark");
    krona.see("What it does");
}

#[test]
fn standalone_bark_launches_and_exits_without_opening_krona() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    for (name, quit) in [("bark", "exit\r"), ("shell", "\x11")] {
        let mut ui = Terminal::start(path, path, &[name]);
        ui.see("Tab / Shift+Tab complete");
        ui.send(quit);

        ui.wait_for_exit(true);
    }
}

#[test]
fn krona_runs_normal_bark_commands_and_keeps_the_workspace() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("project");
    fs::create_dir(&root).unwrap();
    checked(home.path(), &root, &["init"]);
    fs::write(
        root.join("VISION.md"),
        "# Fixture vision\n\nDocument remains open across the handoff.\n",
    )
    .unwrap();
    let _provider = workspace_provider(home.path());
    let mut ui = Terminal::start(home.path(), &root, &[]);
    ui.see("Project status");
    ui.send("Open the project vision.\r");
    ui.see("Document remains open");
    ui.send(b"\x02");
    ui.see("Tab / Shift+Tab complete");
    ui.send("component new src/krona-fixture\r");
    ui.see("component-new");
    ui.send(b"\x11");
    ui.see("Returned from Bark");
    ui.see("Document remains open");
    ui.send("Are you still there?\r");
    ui.see("Ready to chat");
    assert!(root.join("src/krona-fixture/CONTRACT.md").is_file());

    ui.send(b"\x02");
    ui.see("Tab / Shift+Tab complete");
    fs::remove_file(home.path().join("config/kvist/providers.toml")).unwrap();
    ui.send(b"\x11");
    ui.see("Krona needs a reachable, enabled native agent");
    ui.see_no_workspace();
    ui.wait_for_exit(false);
}

#[test]
fn krona_reopens_with_an_agent_after_initializing_through_bark() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("project");
    fs::create_dir(&root).unwrap();
    let _provider = workspace_provider(home.path());
    let mut ui = Terminal::start(home.path(), &root, &[]);
    ui.see("No Kvist project was found");
    ui.send(b"\x02");
    ui.see("Tab / Shift+Tab complete");
    ui.send("init\r");
    ui.see("outcome: initialized");
    ui.send("exit\r");
    ui.see("Project status");
    ui.see_composer();
    assert!(root.join("kvist.toml").is_file());
    assert!(root.join("src/TODOS.yaml").is_file());
}

#[test]
fn krona_does_not_resume_into_a_replaced_checkout_after_bark() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("project");
    fs::create_dir(&root).unwrap();
    checked(home.path(), &root, &["init"]);
    let _provider = workspace_provider(home.path());
    let mut ui = Terminal::start(home.path(), &root, &[]);
    ui.see("Project status");
    ui.send(b"\x02");
    ui.see("Tab / Shift+Tab complete");
    fs::rename(&root, home.path().join("previous")).unwrap();
    fs::create_dir(&root).unwrap();
    checked(home.path(), &root, &["init"]);
    ui.send(b"\x11");
    ui.see("The pinned checkout changed; reopen Krona");
}

#[test]
fn krona_initializes_only_the_confirmed_empty_directory() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("project");
    fs::create_dir(&root).unwrap();
    let _provider = workspace_provider(home.path());
    let mut ui = Terminal::start(home.path(), &root, &[]);
    ui.see("No Kvist project was found");
    ui.send("Preview a new project here.\r");
    ui.see("TRUSTED SETUP");
    ui.see("Scaffold paths");
    ui.see("src/TODOS.yaml");
    assert!(fs::read_dir(&root).unwrap().next().is_none());
    ui.send(b"\x1bOP\x19");
    ui.see("Approval deferred");
    assert!(fs::read_dir(&root).unwrap().next().is_none());

    ui.send("Preview a new project here.\r");
    ui.see("TRUSTED SETUP");
    let unrelated = root.join("operator-note");
    fs::write(&unrelated, "keep this").unwrap();
    ui.send(b"\x19");
    ui.see("only initializes empty directories");
    assert!(!root.join("kvist.toml").exists());
    assert_eq!(fs::read_to_string(&unrelated).unwrap(), "keep this");
    fs::remove_file(unrelated).unwrap();

    ui.send("Preview a new project here.\r");
    ui.see("TRUSTED SETUP");
    ui.send(b"\x19");
    ui.see("Project status");
    ui.see_composer();
    assert!(root.join("kvist.toml").is_file());
    assert!(root.join("src/TODOS.yaml").is_file());
}

#[test]
fn krona_observes_and_detaches_without_writing_project_state() {
    fn files(root: &Path) -> std::collections::BTreeMap<std::path::PathBuf, Vec<u8>> {
        fn collect(
            dir: &Path,
            files: &mut std::collections::BTreeMap<std::path::PathBuf, Vec<u8>>,
        ) {
            for entry in fs::read_dir(dir).unwrap() {
                let entry = entry.unwrap();
                let path = entry.path();
                if entry.file_type().unwrap().is_dir() {
                    collect(&path, files);
                } else {
                    files.insert(path.clone(), fs::read(path).unwrap());
                }
            }
        }
        let mut files = std::collections::BTreeMap::new();
        collect(root, &mut files);
        files
    }

    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("project");
    fs::create_dir(&root).unwrap();
    checked(home.path(), &root, &["init"]);
    let before = files(&root);
    let _provider = workspace_provider(home.path());
    let mut ui = Terminal::start(home.path(), &root, &[]);
    ui.see("Project status");
    ui.send("Watch the root component.\r");
    ui.see("not-confirmed");
    ui.see("Read-only observation");
    ui.send(b"\x17");
    ui.see("# Krona · Kvist workspace");
    assert_eq!(files(&root), before);
}

#[test]
fn krona_bookmark_reopens_the_current_document_only_in_the_same_checkout() {
    use std::os::unix::fs::PermissionsExt;

    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("project");
    fs::create_dir(&root).unwrap();
    checked(home.path(), &root, &["init"]);
    let document = root.join("VISION.md");
    let old_text = "# Fixture vision\n\nOriginal bookmark evidence.\n";
    fs::write(&document, old_text).unwrap();
    let _provider = workspace_provider(home.path());
    let mut ui = Terminal::start(home.path(), &root, &[]);
    ui.see("Project status");
    ui.send("Open the project vision.\r");
    ui.see("Original bookmark evidence");
    ui.send(b"\x13");
    ui.see("Workspace bookmark saved");
    drop(ui);

    let state = home.path().join("state/kvist/krona");
    let entries: Vec<_> = fs::read_dir(state).unwrap().collect();
    assert_eq!(entries.len(), 1);
    let path = entries.into_iter().next().unwrap().unwrap().path();
    assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o077, 0);
    let stored: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert_eq!(
        stored,
        json!({"version":1,"target":{"kind":"document","selector":"VISION.md"}})
    );

    fs::write(
        &document,
        "# Fixture vision\n\nUpdated bookmark evidence.\n",
    )
    .unwrap();
    let mut ui = Terminal::start(home.path(), &root, &[]);
    ui.see("Project status");
    ui.send(b"\x0f");
    ui.see("Updated bookmark evidence");
    drop(ui);

    fs::rename(&root, home.path().join("previous")).unwrap();
    fs::create_dir(&root).unwrap();
    checked(home.path(), &root, &["init"]);
    let mut ui = Terminal::start(home.path(), &root, &[]);
    ui.see("Project status");
    ui.send(b"\x0f");
    ui.see("No workspace bookmark for this checkout");
}

#[test]
fn krona_navigator_exposes_the_documented_tools_and_renders_the_answer_through_blad() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("project");
    fs::create_dir(&root).unwrap();
    checked(home.path(), &root, &["init"]);
    let project_path = root.to_string_lossy().into_owned();
    let (accepted, request_in_flight) = mpsc::channel();
    let provider = Provider::start(move |request| {
        assert_eq!(request["model"], "fixture-model");
        assert!(
            !request.to_string().contains(&project_path),
            "absolute checkout path reached the model"
        );
        let mut names: Vec<_> = request["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["function"]["name"].as_str().unwrap())
            .collect();
        names.sort_unstable();
        assert_eq!(
            names,
            [
                "forma_get",
                "forma_list",
                "krona_workspace",
                "kvist_command",
                "kvist_document_resolve",
                "kvist_file_read",
                "kvist_run_get",
                "kvist_status",
                "kvist_task_get",
                "sovra_get",
                "sovra_list",
            ]
        );
        let message = last_message(&request);
        if message["role"] == "tool" {
            return if message["content"]
                .as_str()
                .unwrap()
                .contains("project_state")
            {
                Reply::Answer(
                    "| Item | State |\n| --- | --- |\n| Fixture row | Ready to inspect |\n",
                )
            } else {
                Reply::Answer("Request sent.")
            };
        }
        match message["content"].as_str().unwrap() {
            ":status" => {
                let instructions = request["messages"][0]["content"].as_str().unwrap();
                for expected in ["Blad", "pipe tables", "mermaid", "text equivalent"] {
                    assert!(instructions.contains(expected), "{instructions}");
                }
                Reply::Tool("kvist_status", json!({}))
            }
            "List recent reads." => {
                Reply::Tool("krona_workspace", json!({"action":"tool_history"}))
            }
            "Inspect read 1." => {
                Reply::Tool("krona_workspace", json!({"action":"tool_detail","id":1}))
            }
            "Keep the provider busy." => Reply::UntilCancelled(accepted.clone()),
            "Can we chat again?" => Reply::Answer("Fresh conversation ready."),
            prompt => panic!("Unexpected user message: {prompt}"),
        }
    });
    provider.configure(home.path(), &[("fixture", "fixture-model")], "");
    let mut ui = Terminal::start(home.path(), &root, &[]);
    ui.see("Project status");
    ui.see_composer();
    assert_eq!(*provider.checks.lock().unwrap(), ["fixture-model"]);
    ui.send(":status\r"); // A former workspace command is now sent as plain text.
    ui.see("Ready to inspect");
    ui.send("List recent reads.\r");
    ui.see("Recent navigator reads");
    ui.send("Inspect read 1.\r");
    ui.see("No parameters");
    ui.see("Equivalent CLI");

    ui.send("Keep the provider busy.\r");
    request_in_flight
        .recv_timeout(Duration::from_secs(3))
        .unwrap();
    ui.send(b"\x1b[24~"); // F12 still works while the provider is stalled.
    ui.see("Filter:");
    ui.send(b"\r\x1b");
    ui.see("cancelled");
    ui.send("Keep the provider busy.\r");
    request_in_flight
        .recv_timeout(Duration::from_secs(3))
        .unwrap();
    ui.send(b"\x02");
    ui.see("Tab / Shift+Tab complete");
    ui.send(b"\x11");
    ui.see("Returned from Bark");
    ui.send("Can we chat again?\r");
    ui.see("Fresh conversation ready");
    assert_eq!(
        *provider.checks.lock().unwrap(),
        ["fixture-model", "fixture-model"]
    );
}

#[test]
fn krona_runs_requested_acceptance_and_reports_actual_command_outcomes() {
    const TARGET: &str = "src/alder";
    const ACCEPT: &str = "Accept the changes for the stale components";
    const PRIVATE: &str = "Run Kvist's private MCP entrypoint.";
    const INVOCATION: &str = "component accept src/alder";

    fn stale(status: &Value) -> bool {
        let row = status["data"]["items"]
            .as_array()
            .unwrap_or_else(|| panic!("missing status page: {status}"))
            .iter()
            .find(|row| row["path"] == "alder" || row["path"] == TARGET)
            .unwrap_or_else(|| panic!("missing alder: {status}"));
        row.to_string().contains(r#""stale""#)
    }

    fn reports_exit_zero(text: &str) -> bool {
        let words = text
            .split(|ch: char| !ch.is_ascii_alphanumeric())
            .filter(|word| !word.is_empty())
            .collect::<Vec<_>>();
        words.windows(2).any(|pair| pair == ["exit", "0"])
            || words
                .windows(3)
                .any(|triple| triple == ["exit", "code", "0"] || triple == ["exit", "status", "0"])
    }

    fn rejects_private(text: &str) -> bool {
        [
            "private entrypoint",
            "not a public",
            "only public",
            "not allowed",
            "not permitted",
            "denied",
            "reject",
            "refus",
        ]
        .iter()
        .any(|reason| text.contains(reason))
    }

    let home = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
    let root = home.path().join("project");
    fs::create_dir(&root).unwrap();
    let git = |args: &[&str]| {
        let mut git = Command::new("git");
        configure(&mut git, home.path(), &root);
        let output = git.args(args).output().unwrap();
        assert!(output.status.success(), "git {args:?}: {output:?}");
    };
    git(&["init", "--quiet"]);
    checked(home.path(), &root, &["init"]);
    checked(home.path(), &root, &["component", "new", TARGET]);
    for artifact in ["IMPL.md", "TODOS.yaml"] {
        fs::copy(
            root.join("src").join(artifact),
            root.join(TARGET).join(artifact),
        )
        .unwrap();
    }
    git(&["add", "."]);
    checked(home.path(), &root, &["component", "accept", TARGET]);
    let requirements = root.join(TARGET).join("REQUIREMENTS.md");
    let queue = root.join(TARGET).join("TODOS.yaml");
    let revision = || {
        fs::read_to_string(&queue)
            .unwrap()
            .lines()
            .find_map(|line| line.trim().strip_prefix("requirements_revision: "))
            .unwrap()
            .to_owned()
    };
    let edit = |note: &str| {
        let mut file = fs::OpenOptions::new()
            .append(true)
            .open(&requirements)
            .unwrap();
        writeln!(file, "\n{note}").unwrap();
    };
    let mut wire = Wire::start(home.path(), &root);
    wire.initialize();
    let status = |wire: &mut Wire| wire.call("kvist.status", json!({"component":"alder"}));
    let before = revision();
    assert!(!stale(&status(&mut wire)));
    edit("Preserve operator-provided input.");
    assert!(stale(&status(&mut wire)));

    let mut accepted_turns = 0;
    let provider = Provider::start(move |request| {
        let message = last_message(&request);
        let user = request["messages"]
            .as_array()
            .unwrap()
            .iter()
            .rev()
            .find(|message| message["role"] == "user")
            .unwrap()["content"]
            .as_str()
            .unwrap();
        let content = message["content"].as_str().unwrap();
        match (user, message["role"].as_str().unwrap()) {
            (ACCEPT, "user") => Reply::Tool("kvist_status", json!({})),
            (ACCEPT, "tool") if content.contains("project_state") => {
                let (_, projection) = content
                    .split_once('\n')
                    .unwrap_or_else(|| panic!("missing status projection: {content}"));
                let status = serde_json::from_str(projection).unwrap_or_else(|error| {
                    panic!("invalid status projection: {error}: {content}")
                });
                assert!(stale(&status), "{content}");
                Reply::Tool(
                    "kvist_command",
                    json!({"arguments":["component","accept",TARGET]}),
                )
            }
            (ACCEPT, "tool") => {
                let (_, response) = content.split_once('\n').unwrap();
                let response: Value = serde_json::from_str(response).unwrap();
                assert!(response["output"].is_object(), "{response}");
                accepted_turns += 1;
                Reply::Answer(if accepted_turns == 1 {
                    "First fixture turn finished."
                } else {
                    "Second fixture turn finished."
                })
            }
            (PRIVATE, "user") => {
                Reply::Tool("kvist_command", json!({"arguments":["krona-mcp","."]}))
            }
            (PRIVATE, "tool") => {
                let detail = content.to_ascii_lowercase();
                assert!(
                    rejects_private(&detail) && !reports_exit_zero(&detail),
                    "private entrypoint was not refused: {content}"
                );
                Reply::Answer("Third fixture turn finished.")
            }
            _ => panic!("unexpected fixture request: {message}"),
        }
    });
    provider.configure(home.path(), &[("fixture", "fixture-model")], "");
    let mut ui = Terminal::start(home.path(), &root, &[]);
    ui.see_composer();
    ui.send(format!("{ACCEPT}\r"));
    ui.wait_for("observed exit code 0", |_, screen| {
        reports_exit_zero(&screen.to_ascii_lowercase())
    });
    ui.see("First fixture turn finished.");
    let rendered = ui
        .screen
        .text()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert!(!rendered.contains(INVOCATION), "{rendered}");
    assert!(!rendered.contains("output:"), "{rendered}");
    assert!(!rendered.contains("component-accept"), "{rendered}");
    assert!(!String::from_utf8_lossy(&ui.observed).contains(INVOCATION));
    assert!(!stale(&status(&mut wire)));
    let accepted = revision();
    assert_ne!(accepted, before);

    edit("Retain the accepted revision for inspection.");
    assert!(stale(&status(&mut wire)));
    ui.send(format!("\x16{ACCEPT}\r"));
    ui.see(INVOCATION);
    ui.see("output:");
    ui.see("Second fixture turn finished.");
    assert!(!stale(&status(&mut wire)));
    let accepted_again = revision();
    assert_ne!(accepted_again, accepted);

    ui.send(format!("{PRIVATE}\r"));
    ui.wait_for("the host rejecting the private entrypoint", |_, screen| {
        rejects_private(&screen.to_ascii_lowercase())
    });
    ui.see("Third fixture turn finished.");
    assert_eq!(revision(), accepted_again);
}

#[test]
fn krona_reports_the_round_limit_and_that_a_staged_command_did_not_run() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("project");
    fs::create_dir(&root).unwrap();
    checked(home.path(), &root, &["init"]);
    let mut rounds = 0;
    let provider = Provider::start(move |_| {
        rounds += 1;
        match rounds {
            1..=5 => Reply::Tool(
                "kvist_file_read",
                json!({"path":"VISION.md","offset": rounds - 1}),
            ),
            6 => Reply::Tool("kvist_command", json!({"arguments":["task","run"]})),
            _ => panic!("navigator asked the provider after reaching its round limit"),
        }
    });
    provider.configure(home.path(), &[("fixture", "fixture-model")], "");
    let mut ui = Terminal::start(home.path(), &root, &[]);
    ui.see_composer();
    ui.send("Look at the project vision, then run kvist task run.\r");
    ui.see("Navigator reached the 6-round model limit");
    ui.see("Staged Kvist command was not run.");
    assert_eq!(
        *provider.checks.lock().unwrap(),
        ["fixture-model"],
        "Krona should not hand off the terminal and reopen"
    );
}

#[test]
fn krona_applies_requested_recovery_without_copying_an_approval_hash() {
    const PREVIEW: &str = "Preview recovery for all unfinished tasks.";
    const RECOVER: &str = "Recover all unfinished tasks now.";
    const TASK: &str = r#"tasks:
  - id: retry-me
    title: Retry the fixture task
    description: Exercise recovery through the workspace.
    context: A blocked task that can be returned to pending.
    purpose: Verify that the plan token stays inside Krona.
    expected_outcome: The task returns to pending.
    kind: implementation
    status: blocked
    depends_on: []
    requirements: [REQUIREMENTS.md#Purpose-and-scope]
    timestamps:
      created_at: 2026-11-29T12:00:00Z
      updated_at: 2026-11-29T12:00:00Z
      completed_at: null
    blocked_reason: Fixture blocker
"#;
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("project");
    fs::create_dir(&root).unwrap();
    let mut git = Command::new("git");
    configure(&mut git, home.path(), &root);
    assert!(git.args(["init", "--quiet"]).status().unwrap().success());
    checked(home.path(), &root, &["init"]);
    let queue = root.join("src/TODOS.yaml");
    let initial = fs::read_to_string(&queue)
        .unwrap()
        .replace("tasks: []", TASK);
    fs::write(&queue, &initial).unwrap();
    let mut git = Command::new("git");
    configure(&mut git, home.path(), &root);
    assert!(git.args(["add", "."]).status().unwrap().success());

    let provider = Provider::start(move |request| {
        let message = last_message(&request);
        let user = request["messages"]
            .as_array()
            .unwrap()
            .iter()
            .rev()
            .find(|message| message["role"] == "user")
            .unwrap()["content"]
            .as_str()
            .unwrap();
        if message["role"] == "user" {
            return Reply::Tool("kvist_command", json!({"arguments": ["recover", "--all"]}));
        }
        let (_, content) = message["content"]
            .as_str()
            .unwrap()
            .split_once('\n')
            .unwrap();
        let response: Value = serde_json::from_str(content).unwrap();
        let result = &response["output"]["result"];
        match (user, result["state"].as_str()) {
            (PREVIEW, Some("preview")) => Reply::Answer("Recovery preview only; no tasks reset."),
            (RECOVER, Some("preview")) => {
                let token = result["approval"].as_str().unwrap();
                assert!(token.starts_with("sha256:"));
                Reply::Tool(
                    "kvist_command",
                    json!({"arguments": ["recover", "--all", "--approve", token]}),
                )
            }
            (RECOVER, Some("applied")) => Reply::Answer("Recovered the unfinished task."),
            _ => panic!("unexpected recovery result: {response}"),
        }
    });
    provider.configure(home.path(), &[("fixture", "fixture-model")], "");
    let mut ui = Terminal::start(home.path(), &root, &[]);
    ui.see_composer();
    ui.send(format!("{PREVIEW}\r"));
    ui.see("Recovery preview only; no tasks reset.");
    assert_eq!(fs::read_to_string(&queue).unwrap(), initial);
    assert!(!String::from_utf8_lossy(&ui.observed).contains("sha256:"));
    ui.send(format!("{RECOVER}\r"));
    ui.see("Recovered the unfinished task.");
    assert!(
        fs::read_to_string(&queue)
            .unwrap()
            .contains("status: pending")
    );
    assert!(!String::from_utf8_lossy(&ui.observed).contains("--approve"));
}

#[test]
fn krona_falls_back_when_the_navigator_is_unreachable_and_refuses_a_dead_provider() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    let provider = Provider::start(|request| {
        assert_eq!(request["model"], "fallback-model");
        Reply::Answer("Fallback can chat.")
    });
    let navigator = "[roles.navigator]\nprofile = 'broken'\n";
    provider.configure(path, &[("broken", "unavailable-model")], navigator);
    let mut refused = Terminal::start(path, path, &[]);
    refused.see("Krona needs a reachable, enabled native agent");
    refused.see_no_workspace();
    refused.wait_for_exit(false);

    provider.configure(
        path,
        &[
            ("broken", "unavailable-model"),
            ("fallback", "fallback-model"),
            ("other", "other-model"),
        ],
        &format!("{navigator}[roles.krona-fallback]\nprofile = 'fallback'\n"),
    );
    let mut krona = Terminal::start(path, path, &[]);
    krona.see_composer();
    assert_eq!(
        *provider.checks.lock().unwrap(),
        ["unavailable-model", "unavailable-model", "fallback-model"]
    );
    krona.send("Can you help me?\r");
    krona.see("Fallback can chat.");
}

#[test]
fn krona_reuses_the_unique_loaded_profile_without_asking() {
    let home = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
    let path = home.path();
    checked(path, path, &["init"]);
    let provider = Provider::start_with_props("loaded-model", |request| {
        assert_eq!(request["model"], "loaded-model");
        assert_eq!(last_message(&request)["content"], "Hello.");
        Reply::Answer("Loaded agent replied.")
    });
    provider.configure(
        path,
        &[
            ("first", "other-model"),
            ("loaded-profile", "loaded-model"),
            ("third", "third-model"),
        ],
        "",
    );
    let registry = path.join("config/kvist/providers.toml");
    let before = fs::read(&registry).unwrap();
    let mut krona = Terminal::start(path, path, &[]);
    krona.see("loaded-profile");
    krona.see_composer();
    assert_eq!(*provider.checks.lock().unwrap(), ["loaded-model"]);
    assert!(provider.props_seen.load(Ordering::Relaxed));
    krona.send("Hello.\r");
    krona.see("Loaded agent replied.");
    assert_eq!(fs::read(registry).unwrap(), before);
}

#[test]
fn krona_asks_before_selecting_among_unbound_profiles() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    let provider = Provider::start(|request| {
        assert_eq!(request["model"], "second-model");
        Reply::Answer("Selected agent replied.")
    });
    provider.configure(
        path,
        &[("first", "first-model"), ("second", "second-model")],
        "",
    );
    let mut cancelled = Terminal::start(path, path, &[]);
    cancelled.see("Agent number (Enter to cancel)");
    cancelled.see_no_workspace();
    cancelled.send(b"\x03");
    cancelled.wait_for_exit(true);
    assert!(provider.checks.lock().unwrap().is_empty());

    let mut krona = Terminal::start(path, path, &[]);
    krona.see("Agent number (Enter to cancel)");
    krona.send("9\r");
    krona.see("Select a number between 1 and 2");
    krona.send("2\r");
    krona.see_composer();
    assert_eq!(*provider.checks.lock().unwrap(), ["second-model"]);
    krona.send("Hello.\r");
    krona.see("Selected agent replied.");
}

#[test]
fn krona_quits_by_keyboard_or_agent_request() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    let _provider = workspace_provider(path);
    for key in ["\x11", "\x03", "\x04", "Please close this workspace.\r"] {
        let mut ui = Terminal::start(path, path, &[]);
        ui.see_composer();
        if key == "\x04" {
            ui.send("draft\x04");
            ui.see("draft");
            assert!(ui.child.try_wait().unwrap().is_none());
            ui.send(b"\x7f\x7f\x7f\x7f\x7f");
            ui.see_composer();
        }
        ui.send(key);
        ui.wait_for_exit(true);
    }
}
