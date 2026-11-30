//! Explicit, one-prompt Copilot execution through the Galla session runner.

use std::{
    ffi::CString,
    fs::{self, File},
    io::{self, BufReader, Read, Write},
    os::{
        fd::{AsFd, AsRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, PermissionsExt},
            net::UnixStream,
        },
    },
    path::Path,
    time::{Duration, Instant},
};

use galla::session::{
    Cancellation, IpcCapability, IpcKind, IpcSocket, SESSION_PROTOCOL, Session, StdioRole,
};
use nix::{
    fcntl::{FcntlArg, OFlag, fcntl},
    poll::{PollFd, PollFlags, PollTimeout, poll},
    spawn::{PosixSpawnAttr, PosixSpawnFileActions, posix_spawn},
    sys::{
        signal::{Signal, kill},
        wait::{WaitPidFlag, WaitStatus, waitpid},
    },
    unistd::{Pid, pipe2},
};
use sav::{
    CancellationToken,
    acp::{AcpEvent, AcpStopReason, SessionRequest},
};
use serde_json::json;

use crate::{Error, Result, config::Config, confined_inference, sandbox};

/// Explicit opt-in inputs. The workspace must be an operator-staged private copy.
pub struct Request<'a> {
    pub config: &'a Config,
    pub workspace: &'a Path,
    pub runtime: &'a Path,
    pub digest: &'a str,
    pub model: &'a str,
    pub logs: &'a Path,
    pub prompt: &'a str,
    pub timeout_seconds: u64,
    pub json: bool,
}

/// Run one confined ACP prompt; refuses unsupported inputs without host fallback.
pub fn run(request: Request<'_>) -> Result<AcpStopReason> {
    let Request {
        config,
        workspace,
        runtime,
        digest,
        model,
        logs,
        prompt,
        timeout_seconds,
        json,
    } = request;
    let selected = config
        .model(model)
        .ok_or_else(|| refused("select an explicit local model configured in Skott"))?;
    let upstream = confined_inference::endpoint(&selected.base_url).ok_or_else(|| {
        refused("the model requires a literal loopback HTTP address and port without a path")
    })?;
    if !(1..=86400).contains(&timeout_seconds) {
        return Err(refused(
            "session wall time must be between 1 and 86400 seconds",
        ));
    }
    let workspace = fs::canonicalize(workspace)?;
    validate_workspace(&workspace)?;
    let logs = fs::canonicalize(logs)?;
    if logs.starts_with(&workspace) {
        return Err(refused(
            "the existing journal directory must be outside the workspace",
        ));
    }
    let runtime = fs::canonicalize(runtime)?;
    let mut magic = [0; 4];
    if !runtime.starts_with("/usr")
        || !fs::metadata(&runtime)?.is_file()
        || File::open(&runtime)?.read_exact(&mut magic).is_err()
        || magic != *b"\x7fELF"
    {
        return Err(refused(
            "use the installed Copilot ELF executable under /usr, not its package launcher",
        ));
    }
    for path in runtime.ancestors() {
        let metadata = fs::metadata(path)?;
        if metadata.uid() != 0 || metadata.mode() & 0o022 != 0 {
            return Err(refused(
                "Copilot must be installed in a root-owned, non-writable system tree",
            ));
        }
    }
    let actual_digest = galla::probe::file_sha256(&runtime)?;
    if actual_digest != digest {
        return Err(refused(
            "installed Copilot runtime does not match the pinned sha256 digest",
        ));
    }
    let runtime = runtime
        .to_str()
        .ok_or_else(|| refused("Copilot executable path must be UTF-8"))?;
    let argv = [
        runtime,
        "--acp",
        "--disable-builtin-mcps",
        "--disable-client-telemetry",
        "--allow-tool=read",
        "--allow-tool=write",
        "--allow-tool=shell",
    ]
    .map(str::to_owned);
    let mut resources = sandbox::default_resources();
    resources.wall_time_ms = timeout_seconds * 1000;
    resources.max_output_bytes = 4 * 1024 * 1024;
    resources.max_processes = 256;
    resources.max_files = 512;
    let policy = crate::config::ToolPolicy::default();
    let launch = sandbox::build_request(
        &config.sandbox,
        &sandbox::BuildRequest {
            argv: &argv,
            working_directory: &workspace,
            read_roots: &[],
            environment: [
                ("HOME", "/tmp".to_owned()),
                ("COPILOT_HOME", "/tmp".into()),
                ("COPILOT_OFFLINE", "true".into()),
                ("COPILOT_PLUGIN_DIR_ONLY", "true".into()),
                ("COPILOT_PROVIDER_TYPE", "openai".into()),
                ("COPILOT_PROVIDER_WIRE_API", "completions".into()),
                (
                    "COPILOT_PROVIDER_BASE_URL",
                    format!("http://127.0.0.1:{}/v1", galla::session_relay::PORT),
                ),
                ("COPILOT_MODEL", selected.model.clone()),
                ("COPILOT_PROVIDER_WIRE_MODEL", selected.model.clone()),
            ]
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
            policy: &policy,
            resources,
        },
    )?;
    let mut launch = serde_json::to_value(launch).map_err(io::Error::other)?;
    launch
        .as_object_mut()
        .ok_or_else(|| refused("cannot encode Galla launch plan"))?
        .remove("home");
    launch["protocol"] = json!(SESSION_PROTOCOL);
    launch["session"] = json!(Session {
        stdio: StdioRole::ReservedForAcp,
        cancellation: Cancellation::RunScoped,
        ipc: Some(IpcCapability {
            kind: IpcKind::InferenceRelay,
            socket: IpcSocket::SandboxLoopback,
            routes: vec!["POST /v1/chat/completions".into()],
        }),
    });
    let launch = serde_json::to_vec(&launch).map_err(io::Error::other)?;
    galla::session::parse_and_validate(&launch).map_err(|error| Error::SandboxBuild {
        reason: error.to_string(),
    })?;
    let (logs, _held) = crate::session_log::private_directory(&logs)?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_nanos();
    let id = format!("copilot-{}-{stamp}", std::process::id());
    let journal_path = logs.join(format!("{id}.events.jsonl"));
    let mut journal = sav::observation::RunJournal::create(
        &journal_path,
        &id,
        json!({
            "execution_scope": "galla_sandbox", "runtime": runtime,
            "runtime_digest": actual_digest, "model": selected.model, "argv": argv,
            "canonical_evidence": false,
        }),
    )?;
    eprintln!(
        "GALLA SANDBOX: journal {}",
        crate::error::terminal_text(&journal_path.to_string_lossy())
    );
    let cancel = CancellationToken::new();
    let stop_broker = CancellationToken::new();
    sav::install_handler();
    let deadline = Instant::now() + Duration::from_secs(timeout_seconds);
    let outcome = std::thread::scope(|scope| {
        let Spawned {
            mut process,
            input,
            output,
            mut stderr,
            inference,
        } = spawn(&config.sandbox.runner, &launch)?;
        let broker = scope.spawn(|| {
            confined_inference::serve(inference, upstream, &selected.model, deadline, &stop_broker)
        });
        let diagnostics = scope.spawn(move || io::copy(&mut stderr, &mut io::sink()));
        // The driver borrows the streams so the agent can receive cancellation
        // without seeing EOF or losing stdout before the sandbox is stopped.
        let mut output = BufReader::new(Pipe {
            file: output,
            direction: PollFlags::POLLIN,
            deadline,
            cancel: Some(&cancel),
        });
        let mut input = Pipe {
            file: input,
            direction: PollFlags::POLLOUT,
            deadline,
            cancel: None,
        };
        let outcome = sav::acp::run_session(
            &mut output,
            &mut input,
            SessionRequest {
                cwd: Path::new("/workspace"),
                prompts: &[prompt],
                deadline,
                cancellation: &cancel,
            },
            |event| record(&mut journal, event, json),
            || {
                if cancel.is_cancelled() {
                    std::thread::sleep(Duration::from_millis(200));
                }
                stop_broker.cancel();
                process.shutdown().map_err(|error| sav::Error::AcpSession {
                    reason: error.to_string(),
                })
            },
        );
        if let Err(error) = broker
            .join()
            .map_err(|_| io::Error::other("inference broker panicked"))?
            && error.kind() != io::ErrorKind::TimedOut
        {
            tracing::warn!(kind = ?error.kind(), "confined inference broker stopped with an error");
            if outcome.is_ok() {
                return Err(error.into());
            }
        }
        let bytes = diagnostics
            .join()
            .map_err(|_| io::Error::other("diagnostic reader panicked"))??;
        if outcome.is_err() && bytes > 0 {
            tracing::debug!(
                bytes,
                "confined agent and Galla diagnostics were not retained"
            );
        }
        outcome.map_err(|source| match source {
            sav::Error::Cancelled => Error::Cancelled,
            source => Error::ExternalAgent { source },
        })
    });
    journal.finish(match &outcome {
        Ok(AcpStopReason::EndTurn) => "end_turn",
        Err(Error::Cancelled) | Ok(AcpStopReason::Cancelled) => "cancelled",
        Ok(_) => "agent_stopped",
        Err(_) => "failed",
    })?;
    outcome
}

fn record(
    journal: &mut sav::observation::RunJournal,
    event: AcpEvent,
    json: bool,
) -> sav::Result<()> {
    let observation = match &event {
        AcpEvent::Output { text } => {
            json!({"type":"acp_output","data":{"redacted_bytes":text.len()}})
        }
        AcpEvent::Plan { entries } => json!({"type":"acp_plan","data":{"entries":entries.len()}}),
        AcpEvent::ToolCall { status, .. } => {
            json!({"type":"acp_tool_call","data":{"status":status}})
        }
        AcpEvent::ToolCallUpdate { status, .. } => {
            json!({"type":"acp_tool_call_update","data":{"status":status}})
        }
        AcpEvent::Stop { .. } => {
            serde_json::to_value(&event).map_err(|error| sav::Error::Observation {
                reason: error.to_string(),
            })?
        }
    };
    journal.record(&observation)?;
    if json {
        let mut output = io::stdout().lock();
        writeln!(output, "{observation}").map_err(|error| sav::Error::Observation {
            reason: error.kind().to_string(),
        })?;
    }
    Ok(())
}

fn refused(reason: &str) -> Error {
    Error::Config {
        path: None,
        reason: reason.into(),
    }
}

fn validate_workspace(root: &Path) -> Result<()> {
    let metadata = fs::metadata(root)?;
    if !metadata.is_dir()
        || metadata.uid() != nix::unistd::geteuid().as_raw()
        || metadata.permissions().mode() & 0o077 != 0
        || Path::new("/usr").starts_with(root)
        || root.starts_with("/usr")
    {
        return Err(refused(
            "use a private disposable workspace (mode 0700) outside the system tree",
        ));
    }
    let mut stack = vec![root.to_owned()];
    let mut remaining = 20_000usize;
    while let Some(directory) = stack.pop() {
        for item in fs::read_dir(directory)? {
            remaining = remaining
                .checked_sub(1)
                .ok_or_else(|| refused("workspace exceeds the 20000-entry preflight budget"))?;
            let item = item?;
            let name = item.file_name();
            let meta = fs::symlink_metadata(item.path())?;
            if name.as_bytes().starts_with(b".")
                || matches!(
                    name.to_str(),
                    Some(
                        "REQUIREMENTS.md"
                            | "CONTRACT.md"
                            | "DESIGN.md"
                            | "TODOS.yaml"
                            | "IMPL.md"
                            | "ROOT_CONTRACT.md"
                            | "VISION.md"
                            | "ARCHITECTURE.md"
                    )
                )
                || meta.dev() != metadata.dev()
                || !(meta.is_dir() || meta.is_file() && meta.nlink() == 1)
            {
                return Err(refused(
                    "disposable workspace contains a dotfile, controlled artifact, mount, link or special file",
                ));
            }
            if meta.is_dir() {
                stack.push(item.path());
            }
        }
    }
    Ok(())
}

struct Spawned {
    process: Process,
    input: File,
    output: File,
    stderr: File,
    inference: UnixStream,
}

fn spawn(runner: &Path, launch: &[u8]) -> io::Result<Spawned> {
    let mut metadata = tempfile::tempfile()?;
    metadata.write_all(launch)?;
    let (child_in, input) = pipe2(OFlag::O_CLOEXEC)?;
    let (output, child_out) = pipe2(OFlag::O_CLOEXEC)?;
    let (stderr, child_err) = pipe2(OFlag::O_CLOEXEC)?;
    let (control, shutdown) = pipe2(OFlag::O_CLOEXEC)?;
    let (inference, child_inference) = UnixStream::pair()?;
    let mut actions = PosixSpawnFileActions::init()?;
    for (from, to) in [
        (child_in.as_raw_fd(), 0),
        (child_out.as_raw_fd(), 1),
        (child_err.as_raw_fd(), 2),
        (metadata.as_raw_fd(), metadata.as_raw_fd()),
        (control.as_raw_fd(), control.as_raw_fd()),
        (child_inference.as_raw_fd(), child_inference.as_raw_fd()),
    ] {
        if from < 3 {
            return Err(io::Error::other("host standard streams must be open"));
        }
        actions.add_dup2(from, to)?;
    }
    for fd in [input.as_fd(), output.as_fd()] {
        fcntl(fd, FcntlArg::F_SETFL(OFlag::O_NONBLOCK))?;
    }
    let env = [
        CString::new(format!("KVIST_SESSION_FD={}", metadata.as_raw_fd()))?,
        CString::new(format!("KVIST_SESSION_SHUTDOWN_FD={}", control.as_raw_fd()))?,
        CString::new(format!(
            "KVIST_SESSION_RELAY_FD={}",
            child_inference.as_raw_fd()
        ))?,
        CString::new("PATH=/usr/bin:/bin")?,
    ];
    let runner = CString::new(runner.as_os_str().as_bytes())?;
    let argv = [runner.clone(), CString::new("--kvist-sandbox-session-v1")?];
    let pid = posix_spawn(
        runner.as_c_str(),
        &actions,
        &PosixSpawnAttr::init()?,
        &argv,
        &env,
    )?;
    Ok(Spawned {
        process: Process {
            pid: Some(pid),
            control: Some(shutdown.into()),
        },
        input: input.into(),
        output: output.into(),
        stderr: stderr.into(),
        inference,
    })
}

struct Process {
    pid: Option<Pid>,
    control: Option<File>,
}

impl Process {
    fn shutdown(&mut self) -> io::Result<()> {
        drop(self.control.take());
        let Some(pid) = self.pid else {
            return Ok(());
        };
        let end = Instant::now() + Duration::from_secs(2);
        while Instant::now() < end {
            match waitpid(pid, Some(WaitPidFlag::WNOHANG)) {
                Ok(WaitStatus::StillAlive) => std::thread::sleep(Duration::from_millis(10)),
                Ok(WaitStatus::Exited(_, 0)) => {
                    self.pid = None;
                    return Ok(());
                }
                Ok(status) => {
                    self.pid = None;
                    return Err(io::Error::other(format!(
                        "Galla session exited unsuccessfully: {status:?}"
                    )));
                }
                Err(nix::errno::Errno::EINTR) => {}
                Err(error) => return Err(error.into()),
            }
        }
        self.abort();
        Err(io::Error::other("Galla session did not confirm shutdown"))
    }

    fn abort(&mut self) {
        if let Some(pid) = self.pid.take() {
            let _ = kill(pid, Signal::SIGKILL);
            while waitpid(pid, None) == Err(nix::errno::Errno::EINTR) {}
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.abort();
    }
}

struct Pipe<'a> {
    file: File,
    direction: PollFlags,
    deadline: Instant,
    cancel: Option<&'a CancellationToken>,
}

impl Pipe<'_> {
    fn io(
        &mut self,
        mut operation: impl FnMut(&mut File) -> io::Result<usize>,
    ) -> io::Result<usize> {
        let until = self.deadline.min(
            Instant::now()
                + if self.cancel.is_some() {
                    Duration::from_secs(86400)
                } else {
                    Duration::from_secs(1)
                },
        );
        loop {
            if let Some(cancel) = self.cancel {
                if sav::take_interrupted() {
                    cancel.cancel();
                }
                if cancel.is_cancelled() {
                    return Err(io::ErrorKind::Interrupted.into());
                }
            }
            if Instant::now() >= until {
                return Err(io::ErrorKind::TimedOut.into());
            }
            match operation(&mut self.file) {
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                result => return result,
            }
            match poll(
                &mut [PollFd::new(self.file.as_fd(), self.direction)],
                PollTimeout::from(25_u8),
            ) {
                Ok(_) | Err(nix::errno::Errno::EINTR) => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
}

impl Read for Pipe<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.io(|file| file.read(bytes))
    }
}
impl Write for Pipe<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.io(|file| file.write(bytes))
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
