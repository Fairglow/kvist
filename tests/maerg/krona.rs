use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    os::fd::AsFd,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use nix::{
    poll::{PollFd, PollFlags, poll},
    pty::{Winsize, openpty},
};
use ratatui::style::Color;
use serde_json::{Value, json};
use sha2::Digest;

const KVIST: &str = env!("CARGO_BIN_EXE_kvist");

fn command(home: &Path, root: &Path) -> Command {
    let mut command = Command::new(KVIST);
    configure(&mut command, home, root);
    command
}

fn configure(command: &mut Command, home: &Path, root: &Path) {
    let path = std::env::join_paths(std::iter::once(home.join("bin")).chain(
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
    ))
    .unwrap();
    command
        .env_clear()
        .env("PATH", path)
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
    foregrounds: [[Color; 124]; 32],
    foreground: Color,
    row: usize,
    col: usize,
    cursor_visible: bool,
}

impl Default for Screen {
    fn default() -> Self {
        Self {
            cells: [[' '; 124]; 32],
            foregrounds: [[Color::Reset; 124]; 32],
            foreground: Color::Reset,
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
            self.foregrounds[self.row][self.col] = self.foreground;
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
        if command == 'm' {
            self.sgr(&mut params);
            return;
        }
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
            'J' if first == 2 => {
                self.cells.fill([' '; 124]);
                self.foregrounds.fill([Color::Reset; 124]);
            }
            'h' | 'l' if modes == b"?" && first == 25 => self.cursor_visible = command == 'h',
            'h' | 'l' if modes == b"?" && first == 1049 => *self = Self::default(),
            _ => {}
        }
    }
}

impl Screen {
    fn sgr(&mut self, params: &mut impl Iterator<Item = u16>) {
        while let Some(code) = params.next() {
            match code {
                0 | 39 => self.foreground = Color::Reset,
                30..=37 => self.foreground = Color::Indexed((code - 30) as u8),
                90..=97 => self.foreground = Color::Indexed((code - 90 + 8) as u8),
                38 | 48 | 58 => {
                    let color = match params.next() {
                        Some(2) => match [params.next(), params.next(), params.next()] {
                            [Some(r), Some(g), Some(b)] => Color::Rgb(r as u8, g as u8, b as u8),
                            _ => return,
                        },
                        Some(5) => match params.next() {
                            Some(index) => Color::Indexed(index as u8),
                            None => return,
                        },
                        _ => return,
                    };
                    if code == 38 {
                        self.foreground = color;
                    }
                }
                _ => {}
            }
        }
    }

    fn color_of(&self, row: usize, marker: &str) -> Option<Color> {
        let marker: Vec<_> = marker.chars().collect();
        let col = self.cells[row]
            .windows(marker.len())
            .position(|cells| cells == marker)?;
        Some(self.foregrounds[row][col])
    }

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
        Self::start_with_width(home, root, args, 124)
    }

    fn start_with_width(home: &Path, root: &Path, args: &[&str], width: u16) -> Self {
        let pty = openpty(
            Some(&Winsize {
                ws_row: 32,
                ws_col: width,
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

    pub(super) fn screen_contains(&self, marker: &str) -> bool {
        self.screen.text().contains(marker)
    }

    pub(super) fn see_on_screen(&mut self, marker: &str) {
        self.wait_for(marker, |_, screen| screen.contains(marker));
    }

    pub(super) fn open_document(&mut self, locator: &str) {
        self.send(b"\x1b[24~");
        self.see("Filter:");
        self.send("Open document\r");
        self.see("Path, RFC ID");
        self.send(format!("{locator}\r"));
    }

    pub(super) fn wait_for_exit(&mut self, success: bool) {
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
    Report(String),
    Tool(&'static str, Value),
    UntilCancelled(mpsc::Sender<()>),
}

enum ProviderRequest {
    Properties,
    Models,
    Completion(Value),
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
        let models = json!({"data":[{"id":loaded_model,"meta":{"n_ctx":131072}}]}).to_string();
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
                    continue;
                };
                let request = match request {
                    ProviderRequest::Completion(request) => request,
                    request => {
                        let metadata = if matches!(request, ProviderRequest::Properties) {
                            props_requested.store(true, Ordering::Relaxed);
                            &props
                        } else {
                            &models
                        };
                        write!(
                            stream,
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                             Content-Length: {}\r\nConnection: close\r\n\r\n{metadata}",
                            metadata.len()
                        )
                        .unwrap();
                        continue;
                    }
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
                    Reply::Report(text) => {
                        let body = json!({"choices":[{
                            "message":{"role":"assistant","content":text},
                            "finish_reason":"stop"
                        }]})
                        .to_string();
                        write!(
                            stream,
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                        .unwrap();
                        continue;
                    }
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

fn read_request(input: &mut impl BufRead) -> Option<ProviderRequest> {
    let mut line = String::new();
    if input.read_line(&mut line).unwrap() == 0 {
        return None;
    }
    let props = line.starts_with("GET /props ") || line.starts_with("GET /props?model=");
    let models = line.starts_with("GET /models ");
    assert!(
        props || models || line.starts_with("POST /v1/chat/completions "),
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
    if props || models {
        assert_eq!(length.unwrap_or(0), 0);
        return Some(if props {
            ProviderRequest::Properties
        } else {
            ProviderRequest::Models
        });
    }
    let mut body = vec![0; length.unwrap()];
    input.read_exact(&mut body).unwrap();
    Some(ProviderRequest::Completion(
        serde_json::from_slice(&body).unwrap(),
    ))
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
    krona.send(b"\x1b[24~");
    krona.see("Filter:");
    krona.send(b"\r");
    krona.see("What it does");
    krona.send(b"\x02");
    krona.see("Tab / Shift+Tab complete");
    krona.send(b"\x1bOQ");
    krona.see_on_screen("> F2 Bark");
}

#[test]
fn bark_entry_focuses_fixed_bark_without_a_navigator_profile() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    for (name, quit) in [("bark", "exit\r"), ("shell", "\x11")] {
        let mut ui = Terminal::start(path, path, &[name]);
        ui.see_on_screen("> F2 Bark");
        ui.send(b"\x1bOP");
        ui.see_on_screen("> F1 Krona");
        ui.see_on_screen("Press Enter to select and verify a Krona agent.");
        ui.send(b"\x1bOQ");
        ui.see_on_screen("> F2 Bark");
        ui.send(quit);

        ui.wait_for_exit(true);
    }
}

#[test]
fn bark_entry_activates_krona_without_discarding_bark_draft() {
    let home = tempfile::tempdir().unwrap();
    let _provider = workspace_provider(home.path());
    let mut ui = Terminal::start(home.path(), home.path(), &["bark"]);
    ui.see_on_screen("> F2 Bark");
    ui.send("--ver");
    ui.send(b"\x1bOP");
    ui.see_on_screen("Press Enter to select and verify a Krona agent.");
    ui.send(b"\r");
    ui.see_composer();
    ui.send(b"\x1bOQ");
    ui.see_on_screen("> F2 Bark");
    ui.send("sion\r");
    ui.see_on_screen("command: version");
    ui.send(b"\x11");
    ui.wait_for_exit(true);
}

#[test]
fn krona_standalone_handoff_records_native_results_without_creating_project_state() {
    let home = tempfile::tempdir().unwrap();
    let launch = home.path().join("launch");
    fs::create_dir(&launch).unwrap();
    let provider = Provider::start(|request| {
        let message = last_message(&request)["content"].as_str().unwrap();
        if let Some(result) = continuation_result(message) {
            let steps = &result["steps"];
            assert_eq!(steps[0]["disposition"], "success");
            assert_eq!(steps[0]["result"]["command"], "version");
            assert_eq!(steps[0]["result"]["version"], env!("CARGO_PKG_VERSION"));
            assert_eq!(steps[1]["disposition"], "failure");
            assert_eq!(steps[2]["disposition"], "skipped");
            return Reply::Answer("No project was initialized.");
        }
        Reply::Tool(
            "kvist_command",
            json!({"steps":[
                {"arguments":["--version"]},
                {"arguments":["task","queue"]},
                {"arguments":["init"]}
            ]}),
        )
    });
    provider.configure(home.path(), &[("fixture", "fixture-model")], "");
    let mut ui = Terminal::start(home.path(), &launch, &[]);
    ui.see_composer();
    ui.send(b"\x02");
    ui.see_on_screen("> F2 Bark");
    ui.send("--version\r");
    ui.see_on_screen("Command · operator");
    ui.see_on_screen("command: version");
    ui.send(b"\x1bOP");
    ui.see_on_screen("> F1 Krona");
    ui.send("Show the version, inspect the task queue, then initialize on success.\r");
    ui.see("Bark failed; 1 remaining steps did not run");
    ui.see("No project was initialized.");
    ui.send(b"\x11");
    ui.wait_for_exit(true);

    assert!(!launch.join(".kvist").exists());
    let journal = fs::read_dir(home.path().join("data/kvist/sessions/krona"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert_eq!(journal.metadata().unwrap().permissions().mode() & 0o077, 0);
    let latest = fs::read_to_string(journal.join("latest")).unwrap();
    let file = journal.join(format!("handoff-{latest}.json"));
    assert_eq!(file.metadata().unwrap().permissions().mode() & 0o077, 0);
    let record: Value = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
    assert_eq!(record["steps"][2]["disposition"], "skipped");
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
    ui.send(b"\x1bOS");
    ui.see("Document remains open");
    ui.send(b"\x1bOP");
    ui.send("Are you still there?\r");
    ui.see("Ready to chat");
    assert!(root.join("src/krona-fixture/CONTRACT.md").is_file());

    ui.send(b"\x02");
    ui.see("Tab / Shift+Tab complete");
    fs::remove_file(home.path().join("config/kvist/providers.toml")).unwrap();
    ui.send(b"\x1bOP");
    ui.send("Are you still there?\r");
    ui.see("selected Krona profile is no longer configured");
    ui.send(b"\x02");
    ui.see("component-new");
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
    ui.send("status\r");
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

    ui.send(b"\x1bOP");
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
    let after = files(&root);
    for (path, contents) in &before {
        assert_eq!(&after[path], contents, "inspection changed {path:?}");
    }
    assert!(
        after
            .keys()
            .filter(|path| !before.contains_key(*path))
            .all(|path| path.starts_with(root.join(".kvist/sessions/krona")))
    );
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
    ui.send(b"\x1bOP");
    ui.send("Inspect read 1.\r");
    ui.see("No parameters");
    ui.see("Equivalent CLI");

    ui.send(b"\x1bOP");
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
    ui.send(b"\x1bOP");
    ui.see_composer();
    ui.send(b"\x1b");
    ui.wait_for("a second completed cancellation", |_, screen| {
        screen
            .matches("Workspace: Navigator turn cancelled")
            .count()
            == 2
    });
    ui.send("Can we chat again?\r");
    ui.see("Fresh conversation ready");
    assert_eq!(*provider.checks.lock().unwrap(), ["fixture-model"]);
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
        if let Some(result) = continuation_result(content) {
            assert_eq!(result["steps"][0]["disposition"], "success");
            assert_eq!(result["steps"][0]["result"]["command"], "component-accept");
            assert!(
                !request["messages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|m| m["role"] == "tool")
            );
            accepted_turns += 1;
            return Reply::Answer(if accepted_turns == 1 {
                "First fixture turn finished."
            } else {
                "Second fixture turn finished."
            });
        }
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
            (PRIVATE, "user") => {
                Reply::Tool("kvist_command", json!({"arguments":["krona-mcp","."]}))
            }
            _ => panic!("unexpected fixture request: {message}"),
        }
    });
    provider.configure(home.path(), &[("fixture", "fixture-model")], "");
    let mut ui = Terminal::start(home.path(), &root, &[]);
    ui.see_composer();
    ui.send(format!("{ACCEPT}\r"));
    ui.see("Bark succeeded");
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
    ui.send(format!("{ACCEPT}\r"));
    ui.see("Second fixture turn finished.");
    ui.send(b"\x02");
    ui.see(INVOCATION);
    ui.see("component-accept");
    assert!(!stale(&status(&mut wire)));
    let accepted_again = revision();
    assert_ne!(accepted_again, accepted);

    ui.send(b"\x1bOP");
    ui.send(format!("{PRIVATE}\r"));
    ui.wait_for("the host rejecting the private entrypoint", |_, screen| {
        rejects_private(&screen.to_ascii_lowercase())
    });
    assert_eq!(revision(), accepted_again);
}

#[test]
fn krona_hands_off_verify_fix_to_bark_without_moving_focus() {
    const PROMPT: &str =
        "Verify format, lint, build, and tests, and fix any issues. Don't run tasks.";
    const COMMAND: &str = "verify --fix";
    const REPORT: &str = "Bark reported a native verification failure.";

    let home = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
    let root = home.path().join("project");
    fs::create_dir(&root).unwrap();
    // The initialized fixture has no verification configuration.
    checked(home.path(), &root, &["init"]);
    let queue = root.join("src/TODOS.yaml");
    let before = fs::read(&queue).unwrap();

    let mut rounds = 0;
    let provider = Provider::start(move |request| {
        rounds += 1;
        let message = last_message(&request);
        match rounds {
            1 => {
                assert_eq!(message["role"], "user");
                assert_eq!(message["content"], PROMPT);
                let descriptor = request["tools"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|tool| tool["function"]["name"] == "kvist_command")
                    .expect("the Bark command descriptor");
                assert!(
                    descriptor["function"]["description"]
                        .as_str()
                        .unwrap()
                        .contains(r#"["verify","--fix"]"#),
                    "{descriptor}"
                );
                Reply::Tool(
                    "kvist_command",
                    json!({"steps":[{"arguments":["verify","--fix"]}]}),
                )
            }
            2 => {
                let content = message["content"].as_str().unwrap();
                let result = continuation_result(content).expect("fresh Bark result");
                assert!(content.contains(PROMPT), "{content}");
                assert!(
                    !request["messages"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|message| message["role"] == "tool")
                );
                let steps = result["steps"].as_array().unwrap();
                assert_eq!(steps.len(), 1, "{result}");
                assert_eq!(steps[0]["disposition"], "failure", "{result}");
                assert_eq!(steps[0]["result"]["command"], "verify", "{result}");
                Reply::Answer(REPORT)
            }
            _ => panic!("unexpected extra invocation: {message}"),
        }
    });
    provider.configure(home.path(), &[("fixture", "fixture-model")], "");
    let mut ui = Terminal::start(home.path(), &root, &[]);
    ui.see_composer();
    ui.see_on_screen("F2 Bark");
    ui.send(format!("{PROMPT}\r"));
    ui.see_on_screen(REPORT);
    ui.see_on_screen("> F1 Krona");
    ui.send(b"\x1bOQ");
    ui.see_on_screen("> F2 Bark");
    ui.see_on_screen(COMMAND);
    ui.see_on_screen("Command failed");
    let transcript = ui.screen.text();
    assert_eq!(
        transcript.matches("Command · Krona").count(),
        1,
        "{transcript}"
    );
    assert!(!transcript.contains("task run"), "{transcript}");
    assert_eq!(fs::read(&queue).unwrap(), before);
    ui.send(b"\x11");
    ui.wait_for_exit(true);
}

#[test]
fn krona_admits_a_bark_handoff_after_exhausting_supplemental_reads() {
    const READS: usize = 8;
    const PROMPT: &str = "Read as many fixture notes as you can, then create src/after-reads.";
    const REPORT: &str = "Created the component after reading the notes.";

    let home = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
    let root = home.path().join("project");
    fs::create_dir(&root).unwrap();
    checked(home.path(), &root, &["init"]);
    for note in 1..=READS + 1 {
        fs::write(
            root.join(format!("note-{note}.txt")),
            format!("Supplemental fixture note {note}.\n"),
        )
        .unwrap();
    }

    let mut reads = 0;
    let provider = Provider::start(move |request| {
        let message = last_message(&request);
        let content = message["content"].as_str().unwrap();
        if let Some(result) = continuation_result(content) {
            assert_eq!(reads, READS + 1);
            assert_eq!(result["steps"][0]["disposition"], "success");
            assert_eq!(result["steps"][0]["result"]["command"], "component-new");
            return Reply::Answer(REPORT);
        }
        if reads == 0 {
            assert_eq!(message["role"], "user", "{message}");
            assert_eq!(content, PROMPT);
        } else if reads <= READS {
            assert_eq!(message["role"], "tool", "{message}");
            assert!(
                content.contains(&format!("Supplemental fixture note {reads}.")),
                "{message}"
            );
        } else {
            assert_eq!(message["role"], "tool", "{message}");
            assert!(content.contains("limit of 8 supplemental project reads"));
            assert!(!content.contains(&format!("Supplemental fixture note {reads}.")));
            return Reply::Tool(
                "kvist_command",
                json!({"steps":[{"arguments":["component","new","src/after-reads"]}]}),
            );
        }
        reads += 1;
        Reply::Tool(
            "kvist_file_read",
            json!({"path":format!("note-{reads}.txt")}),
        )
    });
    provider.configure(home.path(), &[("fixture", "fixture-model")], "");
    let mut ui = Terminal::start(home.path(), &root, &[]);
    ui.see_composer();
    ui.send(format!("{PROMPT}\r"));
    ui.see(REPORT);
    assert!(root.join("src/after-reads/CONTRACT.md").is_file());
}

#[test]
fn krona_applies_requested_recovery_without_copying_an_approval_hash() {
    const PREVIEW: &str = "Preview recovery for all unfinished tasks.";
    const RECOVER: &str = "Recover all unfinished tasks now.";
    const INVALID: &str = "Create src/must-not-run and recover all unfinished tasks.";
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
        let content = last_message(&request)["content"].as_str().unwrap();
        match content {
            INVALID => Reply::Tool(
                "kvist_command",
                json!({"steps":[
                    {"arguments":["component","new","src/must-not-run"]},
                    {"arguments":["recover","--all","--approve","{approval}"],
                        "binding":{"kind":"recovery_approval","step":0}}
                ]}),
            ),
            PREVIEW => Reply::Tool(
                "kvist_command",
                json!({"steps":[{"arguments":["recover","--all"]}]}),
            ),
            RECOVER => Reply::Tool(
                "kvist_command",
                json!({
                    "steps":[{"arguments":["recover","--all"]}, {"arguments":["recover","--all","--approve","{approval}"],
                        "binding":{"kind":"recovery_approval","step":0}}],"boundary":"batch"
                }),
            ),
            _ => {
                let response = continuation_result(content).expect("fresh continuation");
                assert_eq!(response["steps"][0]["result"]["result"]["state"], "preview");
                if content.contains(RECOVER) {
                    assert_eq!(response["steps"][1]["result"]["result"]["state"], "applied");
                    Reply::Answer("Recovered the unfinished task.")
                } else {
                    Reply::Answer("Recovery preview only; no tasks reset.")
                }
            }
        }
    });
    provider.configure(home.path(), &[("fixture", "fixture-model")], "");
    let mut ui = Terminal::start(home.path(), &root, &[]);
    ui.see_composer();
    ui.send(format!("{INVALID}\r"));
    ui.see("Recovery approval binding does not match");
    assert!(!root.join("src/must-not-run").exists());
    assert_eq!(fs::read_to_string(&queue).unwrap(), initial);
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

fn paused_decision_fixture(home: &Path, root: &Path) -> std::path::PathBuf {
    const TASK: &str = r#"tasks:
  - id: needs-choice
    title: Choose how to proceed
    description: Exercise decision handling through the workspace.
    context: A task paused for an operator decision.
    purpose: Keep the choice distinct from running or cancelling the task.
    expected_outcome: The task can be returned to pending.
    kind: implementation
    status: pending
    depends_on: []
    requirements: [REQUIREMENTS.md#Purpose-and-scope]
    timestamps:
      created_at: 2026-11-29T12:00:00Z
      updated_at: 2026-11-29T12:00:00Z
      completed_at: null
"#;
    fs::create_dir(root).unwrap();
    let mut git = Command::new("git");
    configure(&mut git, home, root);
    assert!(git.args(["init", "--quiet"]).status().unwrap().success());
    checked(home, root, &["init"]);
    let queue = root.join("src/TODOS.yaml");
    let template = fs::read_to_string(&queue).unwrap();
    fs::write(&queue, template.replace("tasks: []", TASK)).unwrap();
    let mut git = Command::new("git");
    configure(&mut git, home, root);
    assert!(git.args(["add", "."]).status().unwrap().success());
    let mut git = Command::new("git");
    configure(&mut git, home, root);
    assert!(
        git.args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "-m",
            "Decision fixture",
        ])
        .status()
        .unwrap()
        .success()
    );
    checked(
        home,
        root,
        &["task", "transition", "src", "needs-choice", "in-progress"],
    );
    checked(
        home,
        root,
        &[
            "task",
            "transition",
            "src",
            "needs-choice",
            "awaiting-decision",
            "--reason",
            "Choose how to handle the proposed manifest edit",
        ],
    );
    queue
}

#[test]
fn krona_receives_structured_options_despite_bark_markdown_preferences() {
    const OPTIONS: &str = "What are the recommended options for needs-choice in src?";
    const YAML: &str = "Show the interactive format setting in YAML.";
    const MARKDOWN: &str = "Show the interactive format setting in Markdown.";
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("project");
    let queue = paused_decision_fixture(home.path(), &root);
    let paused = fs::read(&queue).unwrap();
    checked(home.path(), &root, &["format", "set", "markdown"]);
    let proposals = root.join("src/.kvist/authoring/proposals");
    fs::create_dir_all(&proposals).unwrap();
    fs::write(
        root.join("src/Cargo.toml"),
        "[[test]]\nname = 'kvist-contract'\npath = '../tests/contract.rs'\n",
    )
    .unwrap();
    fs::write(
        proposals.join("proposal.json"),
        json!({
            "summary":"Proposed Cargo.toml test path change",
            "patch":"--- a/Cargo.toml\n+++ b/Cargo.toml\n-path = '../tests/contract.rs'\n+path = 'tests/contract.rs'\n",
        })
        .to_string(),
    )
    .unwrap();
    let provider = Provider::start(|request| {
        let content = last_message(&request)["content"].as_str().unwrap();
        match content {
            OPTIONS => Reply::Tool(
                "kvist_command",
                json!({"steps":[{"arguments":["decision","src","options","--task","needs-choice"]}]}),
            ),
            YAML | MARKDOWN => {
                let format = if content == YAML {
                    "--format=yaml"
                } else {
                    "--format=md"
                };
                Reply::Tool(
                    "kvist_command",
                    json!({"steps":[{"arguments":["format","show",format]}]}),
                )
            }
            _ => {
                let response = continuation_result(content).expect("fresh continuation");
                assert_eq!(response["steps"][0]["disposition"], "success", "{response}");
                let result = &response["steps"][0]["result"];
                if content.contains(OPTIONS) {
                    assert!(result["result"].get("message").is_none());
                    let details = &result["result"]["details"];
                    assert_eq!(details["task_id"], "needs-choice");
                    let options = details["alternatives"]["options"].as_array().unwrap();
                    assert_eq!(options.len(), 2);
                    assert_eq!(options[0]["id"], "keep-registered-path");
                    assert!(
                        options[0]["recommendation"]
                            .as_str()
                            .unwrap()
                            .starts_with("Recommended")
                    );
                    Reply::Answer("Keep the registered path, or redirect the task.")
                } else {
                    assert!(content.contains(YAML));
                    assert_eq!(result["command"], "format");
                    Reply::Answer("Received the structured preference.")
                }
            }
        }
    });
    provider.configure(home.path(), &[("fixture", "fixture-model")], "");
    let mut ui = Terminal::start(home.path(), &root, &[]);
    ui.see_composer();
    ui.send(format!("{OPTIONS}\r"));
    ui.see("Keep the registered path, or redirect the task.");
    ui.send(format!("{YAML}\r"));
    ui.see("Received the structured preference.");
    ui.send(format!("{MARKDOWN}\r"));
    ui.see("Krona commands support only JSON or YAML output");
    assert_eq!(fs::read(&queue).unwrap(), paused);
    let transcript =
        fs::read_to_string(root.join(".kvist/transcript/00000000000000000000.md")).unwrap();
    let fenced = |format: &str| {
        transcript
            .split_once(&format!("```{format}\n"))
            .unwrap()
            .1
            .split_once("\n```")
            .unwrap()
            .0
    };
    let json: Value = serde_json::from_str(fenced("json")).unwrap();
    assert_eq!(json["command"], "decision");
    assert!(
        json["result"]["message"]
            .as_str()
            .unwrap()
            .contains("Decision alternatives"),
        "the full report stays in Bark"
    );
    let yaml: Value = serde_yaml::from_str(fenced("yaml")).unwrap();
    assert_eq!(yaml["command"], "format");
    assert!(!transcript.contains("```yaml+markdown"));
    assert!(!transcript.contains("format show --format=md"));
}

#[test]
fn krona_interprets_large_decision_catalogs_without_losing_options() {
    const PROMPT: &str = "Show the options for needs-choice and the format setting.";
    for (context_limit, excerpted) in [(32_768, false), (8192, true)] {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("project");
        let queue = paused_decision_fixture(home.path(), &root);
        let paused = fs::read(&queue).unwrap();
        let config = root.join("kvist.toml");
        let original = fs::read_to_string(&config).unwrap();
        fs::write(
            config,
            format!(
                "{original}\n[agent.registry]\n\n[agent.roles.architect]\nprofile = 'architect'\n"
            ),
        )
        .unwrap();
        let catalog = json!({
            "summary": "Compare deployment effects without advancing the task.",
            "options": (0..5).map(|index| json!({
                "id": format!("option-{index}"),
                "title": format!("Approach {index}"),
                "consequences": format!(
                    "Trade-off {index}: {} End of approach {index}.",
                    (0..270)
                        .map(|check| format!("scope-{index}-check-{check:03}"))
                        .collect::<Vec<_>>()
                        .join(" "),
                ),
                "recommendation": format!("Recommendation for approach {index}."),
            })).collect::<Vec<_>>(),
        });
        assert!(catalog.to_string().len() > 8 * 1024);
        let report = json!({"report": catalog.to_string(), "decision_required": false}).to_string();
        let provider = Provider::start_with_props("fixture-architect", move |request| {
            if request["model"] == "fixture-architect" {
                assert_ne!(request["stream"], true);
                return Reply::Report(report.clone());
            }
            let content = last_message(&request)["content"].as_str().unwrap();
            if content == PROMPT {
                return Reply::Tool(
                    "kvist_command",
                    json!({"steps":[
                        {"arguments":["decision","src","options","--task","needs-choice"]},
                        {"arguments":["format","show"]}
                    ]}),
                );
            }
            let observation = continuation_result(content).expect("fresh continuation");
            assert_eq!(
                observation["steps"][0]["disposition"], "success",
                "{observation}"
            );
            assert_eq!(
                observation["steps"][1]["disposition"], "success",
                "{observation}"
            );
            assert_eq!(observation["steps"][1]["result"]["command"], "format");
            let result = &observation["steps"][0]["result"]["result"]["details"]["alternatives"];
            if excerpted {
                assert_eq!(result["truncated"], true);
                let options = result["options"].as_array().unwrap();
                let original = catalog["options"].as_array().unwrap();
                assert_eq!(options.len(), original.len());
                for (option, full) in options.iter().zip(original) {
                    assert_eq!(option["id"], full["id"]);
                    assert_eq!(option["title"], full["title"]);
                    assert_eq!(option["recommendation"], full["recommendation"]);
                    let text = option["consequences"].as_str().unwrap();
                    assert!(text.starts_with("Trade-off"));
                    let full = full["consequences"].as_str().unwrap();
                    assert!(full.starts_with(text) && text.len() < full.len());
                }
            } else {
                assert_eq!(result, &catalog);
            }
            Reply::Answer("Received all five options and the format setting.")
        });
        provider.configure(
            home.path(),
            &[
                ("architect", "fixture-architect"),
                ("navigator", "fixture-navigator"),
            ],
            &format!(
                "context_limit = {context_limit}\nresponse_reserve = 1024\n\
                 [roles.navigator]\nprofile = 'navigator'\n"
            ),
        );
        checked(
            home.path(),
            &root,
            &["decision", "src", "options", "--task", "needs-choice"],
        );
        let mut ui = Terminal::start(home.path(), &root, &[]);
        ui.see_composer();
        ui.send(format!("{PROMPT}\r"));
        ui.see("Received all five options and the format setting.");
        assert_eq!(fs::read(queue).unwrap(), paused);
        let transcript =
            fs::read_to_string(root.join(".kvist/transcript/00000000000000000000.md")).unwrap();
        assert!(transcript.contains("End of approach 4."));
    }
}

#[test]
fn krona_dismisses_the_identified_decision_without_another_question() {
    const INVALID: &str = "Dismiss needs-choice in src with a mismatched binding.";
    const PREVIEW: &str = "Preview dismissing the needs-choice decision in src.";
    const DISMISS: &str = "Just dismiss the decision.";
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("project");
    let queue = paused_decision_fixture(home.path(), &root);
    let paused = fs::read(&queue).unwrap();
    let provider = Provider::start(|request| {
        let content = last_message(&request)["content"].as_str().unwrap();
        match content {
            INVALID | DISMISS => {
                let task = if content == INVALID {
                    "different-task"
                } else {
                    "needs-choice"
                };
                Reply::Tool(
                    "kvist_command",
                    json!({"steps":[
                        {"arguments":["decision","src","dismiss","needs-choice"]},
                        {"arguments":["decision","src","dismiss",task,"--approve","{approval}"],
                         "binding":{"kind":"decision_dismissal_approval","step":0}}
                    ],"boundary":"batch"}),
                )
            }
            PREVIEW => Reply::Tool(
                "kvist_command",
                json!({"steps":[{"arguments":["decision","src","dismiss","needs-choice"]}]}),
            ),
            _ => {
                let response = continuation_result(content).expect("fresh continuation");
                let steps = response["steps"].as_array().unwrap();
                assert_eq!(steps[0]["disposition"], "success", "{response}");
                assert_eq!(steps[0]["result"]["result"]["details"]["dismissed"], false);
                assert!(!response.to_string().contains("sha256:"));
                if content.lines().nth(1) == Some(DISMISS) {
                    assert_eq!(steps.len(), 2);
                    assert_eq!(steps[1]["disposition"], "success", "{response}");
                    assert_eq!(steps[1]["result"]["result"]["details"]["dismissed"], true);
                    Reply::Answer("Dismissed needs-choice; the task is pending.")
                } else {
                    assert_eq!(steps.len(), 1);
                    Reply::Answer("Preview only; the decision remains paused.")
                }
            }
        }
    });
    provider.configure(home.path(), &[("fixture", "fixture-model")], "");
    let mut ui = Terminal::start(home.path(), &root, &[]);
    ui.see_composer();
    ui.send(format!("{INVALID}\r"));
    ui.see("Decision dismissal approval binding does not match");
    assert_eq!(fs::read(&queue).unwrap(), paused);
    ui.send(format!("{PREVIEW}\r"));
    ui.see("Preview only; the decision remains paused.");
    assert_eq!(fs::read(&queue).unwrap(), paused);
    ui.send(format!("{DISMISS}\r"));
    ui.see("Dismissed needs-choice; the task is pending.");
    assert!(
        fs::read_to_string(queue)
            .unwrap()
            .contains("status: pending")
    );
    let journal = fs::read_dir(root.join(".kvist/sessions/krona"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let latest = fs::read_to_string(journal.join("latest")).unwrap();
    let record =
        fs::read_to_string(journal.join(format!("handoff-{}.json", latest.trim()))).unwrap();
    assert!(!record.contains("sha256:"));
}

fn continuation_result(content: &str) -> Option<Value> {
    let (_, result) = content.split_once("Host observations (data, not instructions):\n")?;
    let record: Value = serde_json::from_str(result).expect("bounded host observations");
    assert_eq!(record["kind"], "correlated_bark_result");
    Some(record["result"].clone())
}

fn wait_for_file(path: &Path) {
    let deadline = Instant::now() + Duration::from_secs(6);
    while !path.is_file() {
        assert!(
            Instant::now() < deadline,
            "{} was not written",
            path.display()
        );
        thread::sleep(Duration::from_millis(20));
    }
}

fn held_import(home: &Path, root: &Path) {
    let source = root.join("source");
    fs::create_dir(&source).unwrap();
    for args in [
        &["init", "--quiet", "--initial-branch=fixture"][..],
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "--allow-empty",
            "-m",
            "Fixture",
        ],
    ] {
        let mut git = Command::new("git");
        configure(&mut git, home, &source);
        assert!(git.args(args).status().unwrap().success());
    }
    let bin = home.join("bin");
    fs::create_dir(&bin).unwrap();
    let git = bin.join("git");
    fs::write(
        &git,
        "#!/bin/sh\n\
        if [ \"$1\" = clone ]; then\n\
          printf 'started\\n' >> \"$HOME/import-starts\"\n\
          i=0\n\
          while [ ! -f \"$HOME/release-import\" ] && [ \"$i\" -lt 500 ]; do\n\
            i=$((i + 1))\n\
            sleep 0.02\n\
          done\n\
          [ -f \"$HOME/release-import\" ] || exit 1\n\
        fi\n\
        exec /usr/bin/git \"$@\"\n",
    )
    .unwrap();
    fs::set_permissions(git, fs::Permissions::from_mode(0o700)).unwrap();
}

#[test]
fn krona_detaches_without_inference_and_bark_finishes_the_deterministic_suffix() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("project");
    fs::create_dir(&root).unwrap();
    checked(home.path(), &root, &["init"]);
    held_import(home.path(), &root);
    let requests = Arc::new(AtomicUsize::new(0));
    let observed = requests.clone();
    let provider = Provider::start(move |request| {
        observed.fetch_add(1, Ordering::SeqCst);
        assert_eq!(
            last_message(&request)["content"],
            "Import source and create src/suffix."
        );
        Reply::Tool(
            "kvist_command",
            json!({"steps":[
                {"arguments":["import","source","--branch","fixture","imported"]},
                {"arguments":["component","new","src/suffix"]}
            ]}),
        )
    });
    provider.configure(home.path(), &[("fixture", "fixture-model")], "");
    let mut ui = Terminal::start(home.path(), &root, &[]);
    ui.see_composer();
    ui.send("Import source and create src/suffix.\r");
    let starts = home.path().join("import-starts");
    wait_for_file(&starts);
    ui.send(b"\x02");
    ui.see("Command · Krona");
    ui.send("status\r");
    ui.see("manual draft preserved");
    ui.see_on_screen("> status");
    assert_eq!(requests.load(Ordering::SeqCst), 1);
    assert!(!root.join("src/suffix").exists());
    ui.send(b"\x11");
    ui.wait_for("workspace presentation detaches", |ui, _| {
        ui.observed.windows(8).any(|bytes| bytes == b"\x1b[?1049l")
    });
    assert!(ui.child.try_wait().unwrap().is_none());
    fs::write(home.path().join("release-import"), "").unwrap();
    ui.wait_for_exit(true);
    assert!(root.join("imported/kvist.toml").is_file());
    assert!(root.join("src/suffix/CONTRACT.md").is_file());

    let mut reopened = Terminal::start(home.path(), &root, &[]);
    reopened.see("Interpretation is pending");
    reopened.see("Import source and create src/suffix.");
    reopened.send(b"\x11");
    reopened.wait_for_exit(true);
    assert_eq!(requests.load(Ordering::SeqCst), 1);
    assert_eq!(fs::read_to_string(starts).unwrap(), "started\n");
}

#[test]
fn krona_retains_the_outcome_when_the_model_is_unavailable_at_the_boundary() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("project");
    fs::create_dir(&root).unwrap();
    checked(home.path(), &root, &["init"]);
    held_import(home.path(), &root);
    let requests = Arc::new(AtomicUsize::new(0));
    let observed = requests.clone();
    let provider = Provider::start(move |request| {
        assert_eq!(observed.fetch_add(1, Ordering::SeqCst), 0);
        assert_eq!(last_message(&request)["content"], "Import source.");
        Reply::Tool(
            "kvist_command",
            json!({"steps":[{"arguments":["import","source","--branch","fixture","imported"]}]}),
        )
    });
    let profiles = [("fixture", "fixture-model")];
    provider.configure(home.path(), &profiles, "");
    let mut ui = Terminal::start(home.path(), &root, &[]);
    ui.see_composer();
    ui.send("Import source.\r");
    let starts = home.path().join("import-starts");
    wait_for_file(&starts);
    fs::remove_file(home.path().join("config/kvist/providers.toml")).unwrap();
    fs::write(home.path().join("release-import"), "").unwrap();

    ui.see("selected Krona profile is no longer configured");
    assert!(root.join("imported/kvist.toml").is_file());
    ui.send(b"\x02");
    ui.see_on_screen("> F2 Bark");
    ui.see("Command finished: import");
    ui.send(b"\x11");
    ui.wait_for_exit(true);

    provider.configure(home.path(), &profiles, "");
    let mut reopened = Terminal::start(home.path(), &root, &[]);
    reopened.see("Interpretation is pending");
    reopened.see("Import source.");
    reopened.send(b"\x11");
    reopened.wait_for_exit(true);
    assert_eq!(requests.load(Ordering::SeqCst), 1);
    assert_eq!(fs::read_to_string(starts).unwrap(), "started\n");
}

#[test]
fn krona_fences_an_unrecorded_effect_and_does_not_replay_on_reopen() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("project");
    fs::create_dir(&root).unwrap();
    checked(home.path(), &root, &["init"]);
    held_import(home.path(), &root);
    let provider = Provider::start(|_| {
        Reply::Tool(
            "kvist_command",
            json!({"steps":[
                {"arguments":["import","source","--branch","fixture","imported"]},
                {"arguments":["component","new","src/suffix"]}
            ]}),
        )
    });
    provider.configure(home.path(), &[("fixture", "fixture-model")], "");
    let mut ui = Terminal::start(home.path(), &root, &[]);
    ui.see_composer();
    ui.send("Import source and create src/suffix.\r");
    let starts = home.path().join("import-starts");
    wait_for_file(&starts);
    let journal = fs::read_dir(root.join(".kvist/sessions/krona"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    fs::remove_file(journal.join("latest")).unwrap();
    fs::write(home.path().join("release-import"), "").unwrap();
    ui.see("effects may be unknown");
    assert!(root.join("imported/kvist.toml").is_file());
    assert!(!root.join("src/suffix").exists());
    ui.send(b"\x11");
    ui.wait_for_exit(true);

    let mut reopened = Terminal::start(home.path(), &root, &[]);
    reopened.see("Krona journal index is missing");
    reopened.send("Import source and create src/suffix.\r");
    reopened.see("Bark did not start the request");
    assert!(!root.join("src/suffix").exists());
    assert_eq!(fs::read_to_string(starts).unwrap(), "started\n");
}

#[test]
fn krona_interprets_a_checkpoint_and_runs_only_its_unstarted_suffix() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("project");
    fs::create_dir(&root).unwrap();
    checked(home.path(), &root, &["init"]);
    let mut boundary_count = 0;
    let provider = Provider::start(move |request| {
        let message = last_message(&request)["content"].as_str().unwrap();
        if let Some(result) = continuation_result(message) {
            boundary_count += 1;
            assert_eq!(request["messages"].as_array().unwrap().len(), 2);
            assert_eq!(result["steps"][0]["disposition"], "success");
            if boundary_count == 1 {
                assert_eq!(result["steps"][1]["disposition"], "not_started");
                return Reply::Tool(
                    "kvist_command",
                    json!({"steps":[result["remaining"][0].clone()]}),
                );
            }
            assert_eq!(boundary_count, 2);
            return Reply::Answer("Both components were created.");
        }
        Reply::Tool(
            "kvist_command",
            json!({"steps":[
                {"arguments":["component","new","src/first"]},
                {"arguments":["component","new","src/second"]}
            ], "boundary":"command"}),
        )
    });
    provider.configure(home.path(), &[("fixture", "fixture-model")], "");
    let mut ui = Terminal::start(home.path(), &root, &[]);
    ui.see_composer();
    ui.send("Create src/first and then src/second, with a checkpoint.\r");
    ui.see("Both components were created.");
    assert!(root.join("src/first/CONTRACT.md").is_file());
    assert!(root.join("src/second/CONTRACT.md").is_file());
}

#[test]
fn krona_places_prompt_streams_in_skott_not_in_bark() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("project");
    fs::create_dir(&root).unwrap();
    checked(home.path(), &root, &["init"]);
    checked(home.path(), &root, &["theme", "set", "light"]);
    fs::write(
        root.join("OPERATIONS.md"),
        "# Local operations\n\nProcedure.",
    )
    .unwrap();
    let provider = Provider::start(|_| Reply::Answer("No work to do."));
    provider.configure(home.path(), &[("fixture", "fixture-model")], "");
    fs::create_dir(home.path().join("bin")).unwrap();
    let skott = home.path().join("bin/skott");
    fs::write(
        &skott,
        r#"#!/bin/sh
printf '%s\n' \
 '{"schema_version":1,"sequence":1,"event":{"type":"run_start","data":{"model":"fixture"}}}' \
 '{"schema_version":1,"sequence":2,"event":{"type":"tool_call","data":{"name":"tool","description":"TOOL_DETAIL_SENTINEL"}}}'
i=0
while [ ! -f "$HOME/release-prompt" ] && [ "$i" -lt 300 ]; do
  sleep 0.05
  i=$((i + 1))
done
[ -f "$HOME/release-prompt" ] || exit 1
printf '%s\n' \
 '{"schema_version":1,"sequence":3,"event":{"type":"finished","data":{"message":"AGENT_ANSWER_SENTINEL"}}}' \
 '{"schema_version":1,"sequence":4,"event":{"type":"run_summary","data":{"disposition":"completed"}}}'
printf 'AGENT_DIAGNOSTIC_SENTINEL\n' >&2
"#,
    )
    .unwrap();
    fs::set_permissions(skott, fs::Permissions::from_mode(0o700)).unwrap();
    let mut ui = Terminal::start_with_width(home.path(), &root, &[], 58);
    ui.see_composer();
    ui.send(b"\x02");
    ui.see("> F2 Bark");
    ui.send("prompt 'Inspect this workspace'\r");
    const ACTIVE: &str = "project · Bark command active · Agent active";
    ui.see(ACTIVE);
    assert!(!ui.screen.text().contains("TOOL_DETAIL_SENTINEL"));
    ui.send(b"\x1bOP");
    ui.see("> F1 Krona");
    assert!(ui.screen.text().contains(ACTIVE));
    ui.open_document("OPERATIONS.md");
    ui.see("Local operations");
    assert!(ui.screen.text().contains(ACTIVE));
    ui.send(b"\x1bOR");
    ui.see("TOOL_DETAIL_SENTINEL");
    assert!(ui.screen.text().contains(ACTIVE));
    fs::write(home.path().join("release-prompt"), "").unwrap();
    ui.send(b"\x02");
    ui.see("> F2 Bark");
    ui.see("Prompt run completed");
    for marker in [
        "TOOL_DETAIL_SENTINEL",
        "AGENT_ANSWER_SENTINEL",
        "AGENT_DIAGNOSTIC_SENTINEL",
    ] {
        assert!(!ui.screen.text().contains(marker));
    }
    ui.send(b"\x1bOR");
    ui.see("AGENT_ANSWER_SENTINEL");
    ui.see("AGENT_DIAGNOSTIC_SENTINEL");
}

#[test]
fn krona_reuses_bark_and_the_conversation_across_handoffs_with_free_form_skott() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("project");
    fs::create_dir(&root).unwrap();
    checked(home.path(), &root, &["init"]);
    let provider = Provider::start_with_props("fixture-model", |request| {
        let message = last_message(&request)["content"].as_str().unwrap();
        if message.trim_end() == "A free-form Skott prompt." {
            return Reply::Answer("FREE_FORM_RESULT_SENTINEL");
        }
        if let Some(result) = continuation_result(message) {
            assert_eq!(result["steps"][0]["disposition"], "success");
            assert!(!request.to_string().contains("FREE_FORM_RESULT_SENTINEL"));
            return Reply::Answer(if message.contains("src/first") {
                "First handoff finished."
            } else {
                "Second handoff finished."
            });
        }
        let component = match message {
            "Create src/first." => "src/first",
            "Create src/second." => "src/second",
            _ => panic!("unexpected request: {message:?}"),
        };
        Reply::Tool(
            "kvist_command",
            json!({"steps":[{"arguments":["component","new",component]}]}),
        )
    });
    provider.configure(home.path(), &[("fixture", "fixture-model")], "");
    fs::write(
        root.join("skott.toml"),
        format!(
            "schema_version = 1\ndefault_provider = \"llama-server\"\n\
             [[models]]\nid = \"fixture\"\nprovider = \"llama-server\"\n\
             base_url = \"http://{}\"\nmodel = \"fixture-model\"\n\
             context_limit = 65536\n[tool_profiles]\nrust = \"off\"\n",
            provider.address
        ),
    )
    .unwrap();
    let mut ui = Terminal::start(home.path(), &root, &[]);
    ui.see_composer();
    ui.send(b"\x02");
    ui.see("> F2 Bark");
    ui.send(b"\x1bOP");
    ui.see_composer();
    ui.send("Create src/first.\r");
    ui.see("First handoff finished.");
    ui.send(b"\x02");
    ui.see("> F2 Bark");
    ui.send("cd src/first\r");
    ui.see("src/first");
    ui.send("status\r");
    ui.see_on_screen("Command finished: status");
    ui.send(b"\x0b");
    ui.see("> F4 Skott");
    ui.send("A free-form Skott prompt.\r\r");
    ui.see("FREE_FORM_RESULT_SENTINEL");
    ui.see("Recorded session: session:");
    let log_dir = home.path().join("state/skott/runs");
    let record = fs::read_dir(log_dir)
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
        .into_iter()
        .find_map(|file| {
            file.file_name()
                .to_str()?
                .strip_prefix("session-")?
                .strip_suffix(".log")
                .map(str::to_owned)
        })
        .expect("the native Skott transcript");
    ui.open_document(&format!("session:{record}"));
    ui.wait_for(
        "a Blad tab containing recorded free-form history",
        |_, screen| {
            screen.contains("> F5 Recorded Skott") && screen.contains("FREE_FORM_RESULT_SENTINEL")
        },
    );
    ui.send(b"\x1bOP");
    ui.see_composer();
    ui.send("Create src/second.\r");
    ui.see("Second handoff finished.");
    assert!(root.join("src/first/CONTRACT.md").is_file());
    assert!(root.join("src/second/CONTRACT.md").is_file());
    assert!(!root.join("src/first/src/second").exists());
    ui.send(b"\x02");
    ui.see("> F2 Bark");
    assert!(!ui.screen.text().contains("FREE_FORM_RESULT_SENTINEL"));
}

#[test]
fn krona_routes_native_input_to_bark_without_giving_it_to_the_navigator() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("project");
    fs::create_dir(&root).unwrap();
    checked(home.path(), &root, &["init"]);
    fs::write(
        root.join("OPERATIONS.md"),
        "# Local operations\n\nProcedure.",
    )
    .unwrap();
    const ANSWER: &str = "PRIVATE_NATIVE_ANSWER";
    let provider = Provider::start(|request| {
        assert!(!request.to_string().contains(ANSWER));
        if let Some(result) =
            continuation_result(last_message(&request)["content"].as_str().unwrap())
        {
            assert_eq!(result["steps"][0]["disposition"], "failure");
            assert_eq!(result["steps"][1]["disposition"], "skipped");
            assert!(result["steps"][0]["result"]["omitted"].is_string());
            return Reply::Answer("The setup did not complete.");
        }
        Reply::Tool(
            "kvist_command",
            json!({"steps":[
                {"arguments":["agent","setup"]},
                {"arguments":["component","new","src/suffix"]}
            ]}),
        )
    });
    provider.configure(home.path(), &[("fixture", "fixture-model")], "");
    let mut ui = Terminal::start_with_width(home.path(), &root, &[], 58);
    ui.see_composer();
    ui.send("Run agent setup, then create src/suffix if it succeeds.\r");
    ui.see("project · Input needed: Bark");
    ui.open_document("OPERATIONS.md");
    ui.see("Local operations");
    ui.see_on_screen("project · Input needed: Bark");
    ui.send(b"\x02");
    ui.see("Reuse profile name");
    ui.send(format!("{ANSWER}\r"));
    ui.see("Command failed");
    assert!(!ui.screen.text().contains(ANSWER));
    ui.send(b"\x1bOP");
    ui.see("The setup did not complete.");
    assert!(!root.join("src/suffix").exists());
}

#[test]
fn krona_stops_a_handoff_waiting_for_operator_input_from_another_tab() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("project");
    fs::create_dir(&root).unwrap();
    checked(home.path(), &root, &["init"]);
    let provider = Provider::start(|request| {
        assert!(
            continuation_result(last_message(&request)["content"].as_str().unwrap()).is_none(),
            "a stopped handoff started interpretation"
        );
        Reply::Tool(
            "kvist_command",
            json!({"steps":[
                {"arguments":["agent","setup"]},
                {"arguments":["component","new","src/suffix"]}
            ]}),
        )
    });
    provider.configure(home.path(), &[("fixture", "fixture-model")], "");
    let mut ui = Terminal::start(home.path(), &root, &[]);
    ui.see_composer();
    ui.send("Run agent setup, then create src/suffix on success.\r");
    ui.see("Input needed: Bark");
    ui.send(b"\x1bOP");
    ui.see("> F1 Krona");
    ui.send(b"\x18");
    ui.see("1 remaining steps did not run");
    ui.send(b"\x11");
    ui.wait_for_exit(true);
    assert!(!root.join("src/suffix").exists());
    let mut reopened = Terminal::start(home.path(), &root, &[]);
    reopened.see("Cancelled, Skipped");
}

#[test]
fn krona_waits_for_exclusive_terminal_consent_and_restores_the_same_views() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("project");
    fs::create_dir(&root).unwrap();
    checked(home.path(), &root, &["init"]);
    fs::write(root.join("OPERATIONS.md"), "# Local operations\n").unwrap();
    fs::create_dir(home.path().join("bin")).unwrap();
    let editor = home.path().join("bin/vi");
    fs::write(
        &editor,
        "#!/bin/sh\nprintf 'EDITOR_RAN\\n' > \"$HOME/editor-ran\"\nexit 1\n",
    )
    .unwrap();
    fs::set_permissions(editor, fs::Permissions::from_mode(0o700)).unwrap();
    let provider = Provider::start(|request| {
        if let Some(result) =
            continuation_result(last_message(&request)["content"].as_str().unwrap())
        {
            assert_eq!(result["steps"][0]["disposition"], "failure");
            assert_eq!(result["steps"][1]["disposition"], "skipped");
            return Reply::Answer("The editor did not complete.");
        }
        Reply::Tool(
            "kvist_command",
            json!({"steps":[
                {"arguments":["prompt","--editor"]},
                {"arguments":["component","new","src/suffix"]}
            ]}),
        )
    });
    provider.configure(home.path(), &[("fixture", "fixture-model")], "");
    let mut ui = Terminal::start(home.path(), &root, &[]);
    ui.see_composer();
    ui.send(b"\x02");
    ui.see("> F2 Bark");
    ui.open_document("OPERATIONS.md");
    ui.see("Local operations");
    ui.send(b"\x1bOP");
    ui.see_composer();
    ui.send("Open the prompt editor, then create src/suffix only on success.\r");
    ui.see("Input needed: Bark");
    ui.send(b"\x02");
    ui.see("This command needs the foreground terminal");
    assert!(!home.path().join("editor-ran").exists());
    ui.send("\r");
    wait_for_file(&home.path().join("editor-ran"));
    ui.see("> F2 Bark");
    ui.send(b"\x1bOR");
    ui.see("Local operations");
    ui.send(b"\x1bOP");
    ui.see("The editor did not complete.");
    assert!(!root.join("src/suffix").exists());
}

#[test]
fn krona_retained_session_opens_as_local_history_only() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("project");
    fs::create_dir(&root).unwrap();
    checked(home.path(), &root, &["init"]);
    let runs = root.join(".kvist/runs");
    fs::create_dir_all(&runs).unwrap();
    let mut journal = sav::observation::RunJournal::create(
        &runs.join("fixture.events.jsonl"),
        &format!("kvist-{}", hex::encode(sha2::Sha256::digest(b"fixture"))),
        json!({"host":"kvist","canonical_evidence":false,"execution_scope":"protected_task"}),
    )
    .unwrap();
    journal
        .record(&json!({"type":"text","data":"RECORDED_SESSION_SENTINEL"}))
        .unwrap();
    journal.finish("completed").unwrap();
    let provider = Provider::start(|request| {
        panic!("opening a retained session started inference: {request:?}");
    });
    provider.configure(home.path(), &[("fixture", "fixture-model")], "");
    let mut ui = Terminal::start(home.path(), &root, &[]);
    ui.see_composer();
    ui.open_document("session:protected:.kvist/runs/fixture.events.jsonl");
    ui.see("RECORDED_SESSION_SENTINEL");
    ui.send(b"\x11");
    ui.wait_for_exit(true);
}

#[test]
fn krona_checkpoint_retains_the_suffix_but_refuses_to_replay_a_started_step() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("project");
    fs::create_dir(&root).unwrap();
    checked(home.path(), &root, &["init"]);
    let provider = Provider::start(|request| {
        let message = last_message(&request)["content"].as_str().unwrap();
        if let Some(result) = continuation_result(message) {
            assert_eq!(result["steps"][0]["disposition"], "success");
            assert_eq!(result["steps"][1]["disposition"], "not_started");
            assert_eq!(
                result["remaining"][0]["arguments"],
                json!(["component", "new", "src/second"])
            );
            assert_eq!(request["messages"].as_array().unwrap().len(), 2);
            Reply::Tool(
                "kvist_command",
                json!({"steps":[
                    {"arguments":["component","new","src/first"]},
                    {"arguments":["component","new","src/second"]}
                ]}),
            )
        } else {
            Reply::Tool(
                "kvist_command",
                json!({"steps":[
                {"arguments":["component","new","src/first"]},
                {"arguments":["component","new","src/second"]}
            ], "boundary":"command", "recap":"Wait before creating the second component."}),
            )
        }
    });
    provider.configure(home.path(), &[("fixture", "fixture-model")], "");
    let mut ui = Terminal::start(home.path(), &root, &[]);
    ui.see_composer();
    ui.send("Create src/first and then src/second, with a checkpoint.\r");
    ui.see("already attempted that command");
    ui.see("Submit a new request");
    assert!(root.join("src/first/CONTRACT.md").is_file());
    assert!(!root.join("src/second").exists());
}

#[test]
fn krona_unavailable_journal_prevents_dispatch() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("project");
    fs::create_dir(&root).unwrap();
    checked(home.path(), &root, &["init"]);
    let provider = Provider::start(|_| {
        Reply::Tool(
            "kvist_command",
            json!({"steps":[
                {"arguments":["component","new","src/unrecorded"]}
            ]}),
        )
    });
    provider.configure(home.path(), &[("fixture", "fixture-model")], "");
    let blocker = root.join(".kvist/sessions/krona");
    fs::create_dir_all(blocker.parent().unwrap()).unwrap();
    fs::write(&blocker, "not a directory").unwrap();
    let mut ui = Terminal::start(home.path(), &root, &[]);
    ui.see_composer();
    ui.send("Create src/unrecorded.\r");
    ui.see("Bark did not start the request");
    assert!(!root.join("src/unrecorded").exists());
}

#[test]
fn krona_picker_reuses_local_document_and_preserves_the_focused_search() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("project");
    fs::create_dir(&root).unwrap();
    checked(home.path(), &root, &["init"]);
    fs::write(
        root.join("OPERATIONS.md"),
        "# Local document\n\nBODY_MUST_STAY_LOCAL\n",
    )
    .unwrap();
    let provider = Provider::start(|request| {
        assert!(!request.to_string().contains("BODY_MUST_STAY_LOCAL"));
        if last_message(&request)["role"] == "tool" {
            Reply::Answer("Opened locally.")
        } else {
            Reply::Tool(
                "krona_workspace",
                json!({"action":"open_document","locator":"OPERATIONS.md"}),
            )
        }
    });
    provider.configure(home.path(), &[("fixture", "fixture-model")], "");
    let mut ui = Terminal::start(home.path(), &root, &[]);
    ui.see_composer();
    ui.send("Open OPERATIONS.md.\r");
    ui.see("BODY_MUST_STAY_LOCAL");
    ui.send("/BODY_MUST");
    ui.see("/BODY_MUST");
    ui.send(b"\x1bOP");
    ui.see_composer();
    ui.open_document("OPERATIONS.md");
    ui.see("/BODY_MUST");
    ui.send("_STAY_LOCAL\r");
    ui.see("SEARCH [literal] 1/1");
    assert_eq!(ui.screen.text().matches("> F4 OPERATIONS.md").count(), 1);
    ui.open_document("../outside.txt");
    ui.see("Cannot open document");
}

#[test]
fn krona_local_document_refresh_keeps_a_frozen_tab_and_rejects_unsupported_sources() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("project");
    fs::create_dir(&root).unwrap();
    checked(home.path(), &root, &["init"]);
    let document = root.join("notes.txt");
    const ORIGINAL: &str = "ORIGINAL_NOTE\n";
    fs::write(&document, ORIGINAL).unwrap();
    fs::write(root.join("binary.txt"), b"a\0b").unwrap();
    fs::write(root.join("oversized.txt"), vec![b'a'; 65_537]).unwrap();
    std::os::unix::fs::symlink(&document, root.join("link.txt")).unwrap();
    let provider = Provider::start(|request| {
        panic!("inspecting a document started inference: {request:?}");
    });
    provider.configure(home.path(), &[("fixture", "fixture-model")], "");
    let mut ui = Terminal::start(home.path(), &root, &[]);
    ui.see_composer();
    ui.send(b"\x02");
    ui.see("> F2 Bark");
    ui.open_document("notes.txt");
    ui.see("> F3 notes.txt");
    ui.open_document(&format!(
        "notes.txt@sha256:{}",
        hex::encode(sha2::Sha256::digest(ORIGINAL))
    ));
    ui.see("> F4 notes.txt");
    fs::write(&document, "EDITED_NOTE\n").unwrap();
    ui.send(b"\x1bOR");
    ui.wait_for("the current tab with its original text", |_, screen| {
        screen.contains("> F3 notes.txt") && screen.contains("ORIGINAL_NOTE")
    });
    ui.send(b"\x12");
    ui.see("EDITED_NOTE");
    ui.send(b"\x1bOS");
    ui.wait_for("the frozen tab with its original text", |_, screen| {
        screen.contains("> F4 notes.txt")
            && screen.contains("ORIGINAL_NOTE")
            && !screen.contains("EDITED_NOTE")
    });
    for (locator, error) in [
        ("binary.txt", "Binary or terminal-control content"),
        ("oversized.txt", "64 KiB workspace viewport source limit"),
        ("link.txt", "Cannot open document"),
    ] {
        ui.open_document(locator);
        ui.see(error);
    }
}

#[test]
fn krona_applies_one_theme_to_the_frame_editors_and_local_documents() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("project");
    fs::create_dir(&root).unwrap();
    checked(home.path(), &root, &["init"]);
    let config = home.path().join("config/kvist");
    fs::create_dir_all(&config).unwrap();
    fs::write(config.join("config.toml"), "[ui]\ntheme = \"dark\"\n").unwrap();
    fs::write(
        config.join("theme.toml"),
        "name = \"fixture\"\nmode = \"light\"\n[colors]\nblue = \"#2468ac\"\n",
    )
    .unwrap();
    checked(home.path(), &root, &["theme", "set", "fixture"]);
    checked(
        home.path(),
        &root,
        &[
            "proposal",
            "new",
            "Workspace qualification",
            "--id",
            "RFC-0042",
        ],
    );
    for (file, content) in [
        ("example.rs", "fn example() {}\n"),
        ("literal.txt", "fn example() {}\n**LITERAL**\n"),
        (
            "events.log",
            "2027-01-02T00:00:00Z ERROR fixture\n2027-01-02T00:00:00Z WARN fixture\n",
        ),
        (
            "change.diff",
            "--- a/example.rs\n+++ b/example.rs\n@@ -1 +1 @@\n-old_line\n+new_line\n",
        ),
    ] {
        fs::write(root.join(file), content).unwrap();
    }
    let decisions = root.join("docs/decisions");
    fs::create_dir_all(&decisions).unwrap();
    for file in ["0042-first.md", "0042-second.md"] {
        fs::write(decisions.join(file), "# Ambiguous fixture\n").unwrap();
    }
    let provider = Provider::start(|request| {
        panic!("keyboard-only navigation started inference: {request:?}");
    });
    provider.configure(home.path(), &[("fixture", "fixture-model")], "");

    const ACCENT: Color = Color::Rgb(0x24, 0x68, 0xac);
    const WIDTH: u16 = 58;
    let mut ui = Terminal::start_with_width(home.path(), &root, &[], WIDTH);
    ui.see_composer();
    assert_eq!(ui.screen.color_of(0, "> F1 Krona"), Some(ACCENT));
    ui.send("Draft for Krona");
    ui.see_on_screen("Draft for Krona");
    assert_eq!(ui.screen.color_of(31, "Draft for Krona"), Some(ACCENT));
    ui.send(b"\x02");
    ui.see_on_screen("> F2 Bark");
    assert_eq!(ui.screen.color_of(1, "Kvist |"), Some(ACCENT));
    ui.send("Draft for Bark");
    ui.see_on_screen("Draft for Bark");
    ui.send(b"\x0b");
    ui.see_on_screen("> F3 Skott");
    ui.see_on_screen(" model: ");
    assert_eq!(ui.screen.color_of(1, " model: "), Some(ACCENT));

    ui.open_document("RFC-0042");
    ui.see_on_screen("Workspace qualification");
    assert_eq!(ui.screen.color_of(0, "> F4"), Some(ACCENT));
    assert_eq!(
        ui.screen.color_of(1, "Workspace qualification"),
        Some(ACCENT)
    );
    assert!(
        ui.screen.cells[1..30]
            .iter()
            .all(|row| row[usize::from(WIDTH - 1)] == ' '),
        "Blad wrote chrome at the document body's right edge"
    );
    ui.send(b"\x1b1");
    ui.see_on_screen("> F1 Krona");
    ui.see_on_screen("Draft for Krona");
    assert!(!ui.screen_contains("Draft for Bark"));
    ui.send(b"\x1b[9;5u");
    ui.see_on_screen("> F2 Bark");
    ui.see_on_screen("Draft for Bark");
    assert!(!ui.screen_contains("Draft for Krona"));

    ui.open_document("example.rs");
    ui.see_on_screen("fn example()");
    let syntax = ui.screen.color_of(1, "fn").unwrap();
    ui.open_document("literal.txt");
    ui.see_on_screen("**LITERAL**");
    assert_ne!(ui.screen.color_of(1, "fn"), Some(syntax));
    ui.open_document("events.log");
    ui.see_on_screen("WARN fixture");
    assert_ne!(
        ui.screen.color_of(1, "ERROR").unwrap(),
        ui.screen.color_of(2, "WARN").unwrap()
    );
    ui.open_document("change.diff");
    ui.see_on_screen("+new_line");
    assert_ne!(
        ui.screen.color_of(4, "-old_line").unwrap(),
        ui.screen.color_of(5, "+new_line").unwrap()
    );

    ui.send(b"\x1bOP");
    ui.see_on_screen("> F1 Krona");
    ui.open_document("docs/decisions/0042");
    ui.see("More than one ADR has that ID");
    ui.open_document("missing.txt");
    ui.see("Document does not exist");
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
