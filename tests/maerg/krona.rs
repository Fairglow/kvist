use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Read, Write},
    os::fd::AsFd,
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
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
}

impl Default for Screen {
    fn default() -> Self {
        Self {
            cells: [[' '; 124]; 32],
            row: 0,
            col: 0,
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
        let deadline = Instant::now() + Duration::from_secs(12);
        loop {
            let screen = self.screen.text();
            if self
                .observed
                .windows(marker.len())
                .any(|bytes| bytes == marker.as_bytes())
                || screen.contains(marker)
                || screen
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .contains(marker)
            {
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

#[test]
fn krona_is_default_but_explicit_output_and_bark_keep_their_own_paths() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    assert_eq!(checked(path, path, &[])["command"], "help");
    let mut redirected = Terminal::start(path, path, &["--json"]);
    redirected.see(r#""command":"help""#);
    let mut krona = Terminal::start(path, path, &[]);
    krona.see("No Kvist project was found");
    assert!(!path.join(".kvist").exists());
    krona.send(":help\r");
    krona.see("What it does");
    krona.send(b"\x1b[24~");
    krona.see("Filter:");
    krona.send(b"\r");
    krona.see("What it does");
    krona.send(":bark\r");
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

        let deadline = Instant::now() + Duration::from_secs(5);
        let status = loop {
            if let Some(status) = ui.child.try_wait().unwrap() {
                break status;
            }
            assert!(Instant::now() < deadline, "kvist {name} did not exit");
            std::thread::sleep(Duration::from_millis(10));
        };
        assert!(status.success(), "kvist {name} exited with {status}");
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
    let mut ui = Terminal::start(home.path(), &root, &[]);
    ui.see("Project status");
    ui.send(":open VISION.md\r");
    ui.see("Document remains open");
    ui.send(":bark\r");
    ui.see("Tab / Shift+Tab complete");
    ui.send("component new src/krona-fixture\r");
    ui.see("component-new");
    ui.send(b"\x11");
    ui.see("Returned from Bark");
    ui.see("Document remains open");
    ui.send(":status krona-fixture\r");
    ui.see("Project status");
    assert!(root.join("src/krona-fixture/CONTRACT.md").is_file());
}

#[test]
fn krona_reopens_offline_after_initializing_through_bark() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("project");
    fs::create_dir(&root).unwrap();
    let mut ui = Terminal::start(home.path(), &root, &[]);
    ui.see("No Kvist project was found");
    ui.send(":bark\r");
    ui.see("Tab / Shift+Tab complete");
    ui.send("init\r");
    ui.see("outcome: initialized");
    ui.send("exit\r");
    ui.see("Project status");
    ui.see("No model is running");
    assert!(root.join("kvist.toml").is_file());
    assert!(root.join("src/TODOS.yaml").is_file());
}

#[test]
fn krona_does_not_resume_into_a_replaced_checkout_after_bark() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("project");
    fs::create_dir(&root).unwrap();
    checked(home.path(), &root, &["init"]);
    let mut ui = Terminal::start(home.path(), &root, &[]);
    ui.see("Project status");
    ui.send(":bark\r");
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
    let mut ui = Terminal::start(home.path(), &root, &[]);
    ui.see("No Kvist project was found");
    ui.send(":init\r");
    ui.see("TRUSTED SETUP");
    ui.see("Scaffold paths");
    ui.see("src/TODOS.yaml");
    assert!(fs::read_dir(&root).unwrap().next().is_none());
    ui.send(b"\x1bOP\x19");
    ui.see("Approval deferred");
    assert!(fs::read_dir(&root).unwrap().next().is_none());

    ui.send(":init\r");
    ui.see("TRUSTED SETUP");
    let unrelated = root.join("operator-note");
    fs::write(&unrelated, "keep this").unwrap();
    ui.send(b"\x19");
    ui.see("only initializes empty directories");
    assert!(!root.join("kvist.toml").exists());
    assert_eq!(fs::read_to_string(&unrelated).unwrap(), "keep this");
    fs::remove_file(unrelated).unwrap();

    ui.send(":init\r");
    ui.see("TRUSTED SETUP");
    ui.send(b"\x19");
    ui.see("Project status");
    ui.see("No model is running");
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
    let mut ui = Terminal::start(home.path(), &root, &[]);
    ui.see("Project status");
    ui.send(":watch .\r");
    ui.see("not-confirmed");
    ui.see("Read-only observation");
    ui.send(":close\r");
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
    let mut ui = Terminal::start(home.path(), &root, &[]);
    ui.see("Project status");
    ui.send(":open VISION.md\r");
    ui.see("Original bookmark evidence");
    ui.send(":bookmark\r");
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
    ui.send(":reopen\r");
    ui.see("Updated bookmark evidence");
    drop(ui);

    fs::rename(&root, home.path().join("previous")).unwrap();
    fs::create_dir(&root).unwrap();
    checked(home.path(), &root, &["init"]);
    let mut ui = Terminal::start(home.path(), &root, &[]);
    ui.see("Project status");
    ui.send(":reopen\r");
    ui.see("No workspace bookmark for this checkout");
}

#[test]
fn krona_navigator_uses_only_read_tools_and_renders_the_answer_through_blad() {
    use std::{net::TcpListener, sync::mpsc, thread};

    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("project");
    fs::create_dir(&root).unwrap();
    checked(home.path(), &root, &["init"]);
    let config = home.path().join("config/kvist");
    fs::create_dir_all(&config).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    fs::write(
        config.join("providers.toml"),
        format!(
            "schema_version = 1\n[profiles.fixture.backend]\nkind = 'native'\n\
        provider = 'llama-server'\nbase_url = 'http://{}'\nmodel = 'fixture-model'\n\
        [roles.navigator]\nprofile = 'fixture'\n",
            listener.local_addr().unwrap(),
        ),
    )
    .unwrap();
    let mut ui = Terminal::start(home.path(), &root, &[]);
    ui.see("Project status");
    assert!(listener.accept().unwrap_err().kind() == std::io::ErrorKind::WouldBlock);
    ui.send(":setup\r");
    ui.see("Profile ready");
    assert!(listener.accept().unwrap_err().kind() == std::io::ErrorKind::WouldBlock);
    let project_path = root.to_string_lossy().into_owned();
    let (accepted, request_in_flight) = mpsc::channel();
    let provider = thread::spawn(move || {
        for turn in 0..6 {
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error)
                        if error.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
                    {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(error) => panic!("waiting for model turn {turn}: {error}"),
                }
            };
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut input = BufReader::new(&stream);
            let mut line = String::new();
            input.read_line(&mut line).unwrap();
            assert!(
                line.starts_with("POST /v1/chat/completions "),
                "unexpected model request: {line}"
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
            let mut body = vec![0; length.unwrap()];
            input.read_exact(&mut body).unwrap();
            let request: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(request["model"], "fixture-model");
            assert!(
                !String::from_utf8_lossy(&body).contains(&project_path),
                "absolute checkout path reached the model"
            );
            if turn < 2 {
                assert_eq!(
                    request["messages"],
                    json!([{"role":"user","content":"Reply with exactly: OK"}])
                );
                assert!(
                    request
                        .get("tools")
                        .is_none_or(|tools| tools.as_array().is_some_and(Vec::is_empty))
                );
                if turn == 0 {
                    let body =
                        json!({"choices":[{"message":{"content":"OK"},"finish_reason":"stop"}]})
                            .to_string();
                    write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
                } else {
                    write!(stream, "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
                }
                continue;
            }
            let tools = request["tools"].as_array().unwrap();
            assert_eq!(tools.len(), 8);
            assert!(
                tools
                    .iter()
                    .any(|tool| tool["function"]["name"] == "kvist_status")
            );
            assert!(
                tools
                    .iter()
                    .all(|tool| !tool["function"]["name"].as_str().unwrap().contains("apply"))
            );
            if turn >= 4 {
                accepted.send(()).unwrap();
                let mut byte = [0];
                assert_eq!(
                    input.read(&mut byte).unwrap(),
                    0,
                    "cancel should close the provider connection"
                );
                continue;
            }
            let choice = if turn == 2 {
                let instructions = request["messages"][0]["content"].as_str().unwrap();
                for expected in ["Blad", "pipe tables", "mermaid", "text equivalent"] {
                    assert!(instructions.contains(expected), "{instructions}");
                }
                json!({"delta":{"tool_calls":[{"index":0,"id":"fixture-call","type":"function",
                    "function":{"name":"kvist_status","arguments":"{}"}}]},"finish_reason":"tool_calls"})
            } else {
                assert!(
                    request["messages"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|message| message["role"] == "tool"
                            && message["content"]
                                .as_str()
                                .is_some_and(|result| result.contains("project_state")))
                );
                json!({"delta":{"content":"| Item | State |\n| --- | --- |\n| Fixture row | Ready to inspect |\n"},"finish_reason":"stop"})
            };
            let body = format!("data: {}\n\ndata: [DONE]\n\n", json!({"choices":[choice]}));
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        }
    });
    ui.send(":check\r");
    ui.see("Provider check passed");
    ui.send("Do not send this before enabling.\r");
    ui.see("Navigator is offline");
    ui.send(":check\r");
    ui.see("Provider check failed");
    ui.send(":enable\r");
    ui.see("Navigator enabled");
    ui.send("How is the project doing?\r");
    ui.see("Ready to inspect");
    ui.send(":tools\r");
    ui.see("Recent navigator reads");
    ui.send(":tool 1\r");
    ui.see("No parameters");
    ui.see("Equivalent CLI");

    ui.send("Keep the provider busy.\r");
    request_in_flight
        .recv_timeout(Duration::from_secs(3))
        .unwrap();
    ui.send(":watch .\r");
    ui.see("Read-only observation");
    ui.send(":cancel\r");
    ui.see("cancelled");
    ui.send("Cancel this turn when switching to Bark.\r");
    request_in_flight
        .recv_timeout(Duration::from_secs(3))
        .unwrap();
    ui.send(":bark\r");
    ui.see("Tab / Shift+Tab complete");
    provider.join().unwrap();
    ui.send(b"\x11");
    ui.see("Returned from Bark");
    ui.send(":enable\r");
    ui.see("Inspect the local profile with :setup before enabling");
}
