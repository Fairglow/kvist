//! ACP process ownership for sandboxed and explicitly unconfined profiles.

use std::{
    ffi::CString,
    fs::{self, File},
    io::{self, BufReader, Read, Write},
    os::{
        fd::{AsFd, AsRawFd, OwnedFd},
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, PermissionsExt},
            net::UnixStream,
            process::CommandExt,
        },
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use nix::{
    fcntl::{FcntlArg, OFlag, fcntl},
    poll::{PollFd, PollFlags, poll},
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

use crate::{
    Error, Result,
    config::{AcpProfile, Config},
    sandbox,
    session::{Event, EventSink, RunSummary},
    tui::Overrides,
};

pub(crate) struct Agent {
    id: String,
    profile: AcpProfile,
    config: Config,
    workspace: PathBuf,
    logs: Option<PathBuf>,
    timeout: Duration,
    host: bool,
    inference: Option<(std::net::SocketAddr, String)>,
}

impl Agent {
    pub(crate) fn new(
        id: &str,
        profile: &AcpProfile,
        config: &Config,
        overrides: &Overrides,
    ) -> Result<Self> {
        if overrides.profile.is_some()
            || overrides.context_limit.is_some()
            || overrides.response_reserve.is_some()
            || overrides.limits.max_tokens.is_some()
            || overrides.max_turns.is_some()
            || overrides.disable_generation_loop_detection
        {
            return Err(refused(
                "ACP does not expose native tool, context, token or internal turn controls; configure the ACP launcher instead",
            ));
        }
        let workspace = crate::config::resolve_working_directory(
            overrides
                .cwd
                .as_deref()
                .unwrap_or(&config.working_directory),
        )?;
        let host = overrides.allow_host_execution;
        if !host {
            validate_workspace(&workspace)?;
        }
        let logs = if overrides.no_logs {
            None
        } else {
            Some(crate::headless::workspace_state_directory(
                overrides.log_dir.as_deref(),
                &workspace,
            )?)
        };
        let max = Duration::from_millis(galla::protocol::MAX_WALL_TIME_MS);
        let timeout = overrides.limits.wall_time.unwrap_or(max);
        if timeout.is_zero() || (!host && timeout > max) {
            return Err(refused(
                "ACP sandbox wall time must be positive and no longer than 24 hours",
            ));
        }
        let mut profile = profile.clone();
        let inference = profile.inference_model.as_deref().map(|id| {
            let model = config.model(id).ok_or_else(|| refused("ACP inference model does not exist"))?;
            let endpoint = crate::confined_inference::endpoint(&model.base_url)
                .ok_or_else(|| refused("ACP relay requires a local HTTP Chat Completions endpoint with a literal loopback address and port"))?;
            Ok::<_, Error>((endpoint, model.model.clone()))
        }).transpose()?;
        if let Some((endpoint, model)) = &inference {
            let address = if host {
                endpoint.to_string()
            } else {
                format!("127.0.0.1:{}", galla::session_relay::PORT)
            };
            profile.environment.extend([
                ("COPILOT_OFFLINE".into(), "true".into()),
                ("COPILOT_PROVIDER_TYPE".into(), "openai".into()),
                ("COPILOT_PROVIDER_WIRE_API".into(), "completions".into()),
                (
                    "COPILOT_PROVIDER_BASE_URL".into(),
                    format!("http://{address}/v1"),
                ),
                ("COPILOT_MODEL".into(), model.clone()),
                ("COPILOT_PROVIDER_WIRE_MODEL".into(), model.clone()),
            ]);
        }
        profile.executable = profile.executable.canonicalize()?;
        if !host {
            let runtime = &profile.executable;
            if !runtime.starts_with("/usr") || !runtime.is_file() {
                return Err(refused(
                    "sandboxed ACP requires an installed executable under /usr",
                ));
            }
            for path in runtime.ancestors() {
                let metadata = fs::metadata(path)?;
                if metadata.uid() != 0 || metadata.mode() & 0o022 != 0 {
                    return Err(refused(
                        "sandboxed ACP requires a root-owned, non-writable system tree",
                    ));
                }
            }
        }
        Ok(Self {
            id: id.into(),
            profile,
            config: config.clone(),
            workspace,
            logs,
            timeout,
            host,
            inference,
        })
    }

    pub(crate) fn run(
        &self,
        prompt: &str,
        cancel: &CancellationToken,
        sink: &impl EventSink,
    ) -> Result<RunSummary> {
        crate::executor::check_cancelled(cancel)?;
        if galla::probe::file_sha256(&self.profile.executable)? != self.profile.sha256 {
            return Err(refused(
                "installed ACP executable does not match the configured sha256",
            ));
        }
        let deadline = Instant::now()
            .checked_add(self.timeout)
            .ok_or_else(|| refused("ACP wall-time limit cannot be represented"))?;
        let mut journal = match &self.logs {
            Some(logs) => {
                let (logs, _held) = crate::session_log::private_directory(logs)?;
                let nonce = tempfile::Builder::new().prefix("acp-").tempdir_in(&logs)?;
                let id = nonce
                    .path()
                    .file_name()
                    .and_then(|name| name.to_str())
                    .ok_or_else(|| refused("cannot construct ACP run identity"))?;
                let path = logs.join(format!("{id}.events.jsonl"));
                Some(sav::observation::RunJournal::create(
                    &path,
                    id,
                    json!({
                        "execution_scope": if self.host { "host_unconfined" } else { "sandboxed_workspace" },
                        "profile":self.id,"runtime_digest":self.profile.sha256,"canonical_evidence":false,
                    }),
                )?)
            }
            None => None,
        };
        let mut answer = String::new();
        let outcome = std::thread::scope(|scope| {
            let (mut spawned, cwd) = if self.host {
                (
                    spawn_host(&self.profile, &self.workspace)?,
                    self.workspace.as_path(),
                )
            } else {
                let start = self
                    .profile
                    .executable
                    .to_str()
                    .ok_or_else(|| refused("ACP executable must be UTF-8"))?;
                let mut argv = vec![start.to_owned()];
                argv.extend(self.profile.arguments.iter().cloned());
                let request = sandbox::build_request(
                    &self.config.sandbox,
                    &sandbox::BuildRequest {
                        argv: &argv,
                        working_directory: &self.workspace,
                        read_roots: &[],
                        environment: self.profile.environment.clone(),
                        policy: &self.config.tool_policy,
                        resources: galla::protocol::Resources {
                            wall_time_ms: self.timeout.as_millis() as u64,
                            max_output_bytes: 4 * 1024 * 1024,
                            max_processes: 256,
                            max_files: 512,
                            ..sandbox::default_resources()
                        },
                    },
                )?;
                let mut launch = serde_json::to_value(&request).map_err(io::Error::other)?;
                launch
                    .as_object_mut()
                    .ok_or_else(|| refused("cannot encode Galla launch plan"))?
                    .remove("home");
                launch["protocol"] = json!(galla::session::SESSION_PROTOCOL);
                launch["session"] = json!({"stdio":"reserved-for-acp","cancellation":"run-scoped"});
                if self.inference.is_some() {
                    launch["session"]["ipc"] = json!({
                        "kind":"inference-relay", "socket":"sandbox-loopback",
                        "routes":["POST /v1/chat/completions"],
                    });
                }
                let bytes = serde_json::to_vec(&launch).map_err(io::Error::other)?;
                galla::session::parse_and_validate(&bytes).map_err(|error| {
                    Error::SandboxBuild {
                        reason: error.to_string(),
                    }
                })?;
                (
                    spawn_sandbox(
                        &self.config.sandbox.runner,
                        &bytes,
                        self.inference.is_some(),
                    )?,
                    Path::new(&self.config.tool_policy.write_root),
                )
            };
            sink.send(Event::TurnStart {
                model: self.id.clone(),
            })?;
            let mut reader = BufReader::new(Pipe::new(spawned.output, deadline, Some(cancel))?);
            let mut writer = Pipe::new(spawned.input, deadline, None)?;
            let stop_broker = CancellationToken::new();
            let broker = if let (Some(channel), Some((endpoint, model))) =
                (spawned.relay, &self.inference)
            {
                let stop = stop_broker.clone();
                Some(scope.spawn(move || {
                    crate::confined_inference::serve(channel, *endpoint, model, deadline, &stop)
                }))
            } else {
                None
            };
            let outcome = sav::acp::run_session(
                &mut reader,
                &mut writer,
                SessionRequest {
                    cwd,
                    prompts: &[prompt],
                    deadline,
                    cancellation: cancel,
                },
                |event| observe(journal.as_mut(), sink, &mut answer, event),
                || {
                    if cancel.is_cancelled() {
                        std::thread::sleep(Duration::from_millis(200));
                    }
                    spawned
                        .process
                        .shutdown()
                        .map_err(|error| sav::Error::AcpSession {
                            reason: error.to_string(),
                        })
                },
            );
            stop_broker.cancel();
            if let Some(broker) = broker {
                match broker
                    .join()
                    .map_err(|_| io::Error::other("inference broker panicked"))?
                {
                    Err(error)
                        if !stop_broker.is_cancelled()
                            || error.kind() != io::ErrorKind::TimedOut =>
                    {
                        tracing::warn!(kind = ?error.kind(), "ACP inference broker stopped");
                        if outcome.is_ok()
                            && outcome.as_ref().ok() != Some(&AcpStopReason::Cancelled)
                        {
                            return Err(error.into());
                        }
                    }
                    _ => {}
                }
            }
            outcome.map_err(|source| match source {
                sav::Error::Cancelled => Error::Cancelled,
                source => Error::ExternalAgent { source },
            })
        });
        if let Some(mut journal) = journal {
            journal.finish(match &outcome {
                Ok(AcpStopReason::EndTurn) if !answer.trim().is_empty() => "completed",
                Err(Error::Cancelled) | Ok(AcpStopReason::Cancelled) => "cancelled",
                Ok(_) => "agent_stopped",
                Err(_) => "failed",
            })?;
        }
        let summary = match outcome {
            Ok(AcpStopReason::EndTurn) if !answer.trim().is_empty() => RunSummary {
                answer: Some(answer),
                stop_reason: Some(crate::session::StopReason::Completed),
                ..Default::default()
            },
            Ok(AcpStopReason::Cancelled) | Err(Error::Cancelled) => RunSummary {
                cancelled: true,
                stop_reason: Some(crate::session::StopReason::Cancelled),
                ..Default::default()
            },
            Ok(reason) => RunSummary {
                failure: Some(format!(
                    "ACP stopped without a completed answer ({reason:?})"
                )),
                ..Default::default()
            },
            Err(error) => return Err(error),
        };
        Ok(summary)
    }
}

fn observe(
    journal: Option<&mut sav::observation::RunJournal>,
    sink: &impl EventSink,
    answer: &mut String,
    event: AcpEvent,
) -> sav::Result<()> {
    let structure = match event {
        AcpEvent::Output { text } => {
            answer.push_str(&text);
            sink.send(Event::Text(text))
                .map_err(|error| sav::Error::Observation {
                    reason: error.describe(),
                })?;
            json!({"type":"acp_output","data":{"redacted_bytes":answer.len()}})
        }
        AcpEvent::Plan { entries } => json!({"type":"acp_plan","data":{"entries":entries.len()}}),
        AcpEvent::ToolCall { status, .. } => {
            json!({"type":"acp_tool_call","data":{"status":status}})
        }
        AcpEvent::ToolCallUpdate { status, .. } => {
            json!({"type":"acp_tool_call_update","data":{"status":status}})
        }
        AcpEvent::Stop { reason } => json!({"type":"acp_stop","data":{"reason":reason}}),
    };
    if let Some(journal) = journal {
        journal.record(&structure)?;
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
    input: OwnedFd,
    output: OwnedFd,
    relay: Option<UnixStream>,
}

fn spawn_host(profile: &AcpProfile, workspace: &Path) -> io::Result<Spawned> {
    let mut child = Command::new(&profile.executable)
        .args(&profile.arguments)
        .envs(&profile.environment)
        .current_dir(workspace)
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let process = Process {
        pid: Some(Pid::from_raw(child.id() as i32)),
        control: None,
        sandboxed: false,
    };
    let input = child
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("no ACP stdin pipe"))?
        .into();
    let output = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("no ACP stdout pipe"))?
        .into();
    Ok(Spawned {
        process,
        input,
        output,
        relay: None,
    })
}

fn spawn_sandbox(runner: &Path, launch: &[u8], relay: bool) -> io::Result<Spawned> {
    let mut metadata = tempfile::tempfile()?;
    metadata.write_all(launch)?;
    let (child_in, input) = pipe2(OFlag::O_CLOEXEC)?;
    let (output, child_out) = pipe2(OFlag::O_CLOEXEC)?;
    let (control, shutdown) = pipe2(OFlag::O_CLOEXEC)?;
    let null = fs::OpenOptions::new().write(true).open("/dev/null")?;
    let mut actions = PosixSpawnFileActions::init()?;
    for (from, to) in [
        (child_in.as_raw_fd(), 0),
        (child_out.as_raw_fd(), 1),
        (null.as_raw_fd(), 2),
        (metadata.as_raw_fd(), metadata.as_raw_fd()),
        (control.as_raw_fd(), control.as_raw_fd()),
    ] {
        if from < 3 {
            return Err(io::Error::other("host standard streams must be open"));
        }
        actions.add_dup2(from, to)?;
    }
    let mut env = vec![
        CString::new(format!("KVIST_SESSION_FD={}", metadata.as_raw_fd()))?,
        CString::new(format!("KVIST_SESSION_SHUTDOWN_FD={}", control.as_raw_fd()))?,
        CString::new("PATH=/usr/bin:/bin")?,
    ];
    let pair = relay.then(UnixStream::pair).transpose()?;
    if let Some((_, child)) = &pair {
        let fd = child.as_raw_fd();
        actions.add_dup2(fd, fd)?;
        env.push(CString::new(format!("KVIST_SESSION_RELAY_FD={fd}"))?);
    }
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
            control: Some(shutdown),
            sandboxed: true,
        },
        input,
        output,
        relay: pair.map(|(host, _)| host),
    })
}

struct Process {
    pid: Option<Pid>,
    control: Option<OwnedFd>,
    sandboxed: bool,
}

impl Process {
    fn shutdown(&mut self) -> io::Result<()> {
        drop(self.control.take());
        let Some(pid) = self.pid else {
            return Ok(());
        };
        if !self.sandboxed {
            let _ = kill(Pid::from_raw(-pid.as_raw()), Signal::SIGKILL);
        }
        let end = Instant::now() + Duration::from_secs(2);
        while Instant::now() < end {
            match waitpid(pid, Some(WaitPidFlag::WNOHANG)) {
                Ok(WaitStatus::StillAlive) => std::thread::sleep(Duration::from_millis(10)),
                Ok(status) => {
                    self.pid = None;
                    return if matches!(status, WaitStatus::Exited(_, 0))
                        || (!self.sandboxed
                            && matches!(status, WaitStatus::Signaled(_, Signal::SIGKILL, _)))
                    {
                        Ok(())
                    } else {
                        Err(io::Error::other(format!(
                            "ACP process did not shut down cleanly: {status:?}"
                        )))
                    };
                }
                Err(nix::errno::Errno::EINTR) => {}
                Err(error) => return Err(error.into()),
            }
        }
        self.abort();
        Err(io::Error::other("ACP process did not confirm shutdown"))
    }

    fn abort(&mut self) {
        if let Some(pid) = self.pid.take() {
            let target = if self.sandboxed {
                pid
            } else {
                Pid::from_raw(-pid.as_raw())
            };
            let _ = kill(target, Signal::SIGKILL);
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
    deadline: Instant,
    cancel: Option<&'a CancellationToken>,
}

impl<'a> Pipe<'a> {
    fn new(
        fd: OwnedFd,
        deadline: Instant,
        cancel: Option<&'a CancellationToken>,
    ) -> io::Result<Self> {
        fcntl(&fd, FcntlArg::F_SETFL(OFlag::O_NONBLOCK))?;
        Ok(Self {
            file: fd.into(),
            deadline,
            cancel,
        })
    }

    fn io(
        &mut self,
        direction: PollFlags,
        mut operation: impl FnMut(&mut File) -> io::Result<usize>,
    ) -> io::Result<usize> {
        let until = if self.cancel.is_some() {
            self.deadline
        } else {
            self.deadline.min(Instant::now() + Duration::from_secs(1))
        };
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
            match poll(&mut [PollFd::new(self.file.as_fd(), direction)], 25_u8) {
                Ok(_) | Err(nix::errno::Errno::EINTR) => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
}

impl Read for Pipe<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.io(PollFlags::POLLIN, |file| file.read(bytes))
    }
}

impl Write for Pipe<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.io(PollFlags::POLLOUT, |file| file.write(bytes))
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
