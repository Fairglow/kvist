//! ACP process ownership for sandboxed and explicitly unconfined profiles.

mod observations;

use std::{
    collections::BTreeMap,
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
    sync::atomic::{AtomicBool, Ordering},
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
    CancellationToken, ReasoningEffort,
    acp::{AcpStopReason, SessionRequest},
    registry::{ExternalAgent, ExternalProvider},
};
use serde_json::json;

use crate::{
    Error, Result,
    config::Config,
    confined_inference::RelayError,
    sandbox,
    session::{Event, EventSink, RunSummary},
    tui::Overrides,
};
use observations::Observations;

pub(crate) struct Agent {
    id: String,
    launcher: Launcher,
    config: Config,
    workspace: PathBuf,
    logs: Option<PathBuf>,
    timeout: Duration,
    host: bool,
    inference: Option<(std::net::SocketAddr, String)>,
}

struct Launcher {
    executable: PathBuf,
    arguments: Vec<String>,
    environment: BTreeMap<String, String>,
    // Shared launchers have no configured runtime pin and are host-only.
    expected_digest: Option<String>,
}

impl Launcher {
    fn shared(agent: &ExternalAgent, effort: ReasoningEffort) -> Result<Self> {
        let executable = sandbox::resolve_executable(&agent.executable)?;
        let mut arguments = vec!["--acp".into()];
        if let Some(model) = &agent.model {
            arguments.push(format!("--model={model}"));
        }
        match agent.provider {
            ExternalProvider::Copilot => {
                arguments.extend([
                    "--disable-builtin-mcps".into(),
                    "--disable-client-telemetry".into(),
                    "--no-ask-user".into(),
                    "--reasoning-effort".into(),
                    effort.as_str().into(),
                ]);
                if agent.arguments.iter().any(|arg| arg == "--allow-all-tools") {
                    arguments.push("--allow-all-tools".into());
                }
            }
            ExternalProvider::Gemini => {
                if agent
                    .arguments
                    .windows(2)
                    .any(|pair| pair == ["--approval-mode", "yolo"])
                {
                    arguments.extend(["--approval-mode".into(), "yolo".into()]);
                }
                if agent.arguments.iter().any(|arg| arg == "--skip-trust") {
                    arguments.push("--skip-trust".into());
                }
            }
            _ => {
                return Err(refused(
                    "selected profile does not support external sessions",
                ));
            }
        }
        Ok(Self {
            executable,
            arguments,
            environment: BTreeMap::new(),
            expected_digest: None,
        })
    }
}

impl Agent {
    pub(crate) fn new(
        id: &str,
        config: &Config,
        overrides: &Overrides,
        effort: ReasoningEffort,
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
        let confined = !host && config.external_acp.contains_key(id);
        if confined {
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
        let shared = config.shared_session_backend(id);
        let named = config.external_acp.get(id);
        let (mut launcher, inference_model) = if let Some(agent) = shared.filter(|_| host) {
            (Launcher::shared(agent, effort)?, None)
        } else if let Some(profile) = named {
            (
                Launcher {
                    executable: profile.executable.clone(),
                    arguments: profile.arguments.clone(),
                    environment: profile.environment.clone(),
                    expected_digest: Some(profile.sha256.clone()),
                },
                profile.inference_model.as_deref(),
            )
        } else if let Some(agent) = shared {
            (Launcher::shared(agent, effort)?, None)
        } else {
            return Err(refused(
                "selected profile does not support external sessions",
            ));
        };
        let inference = inference_model.map(|id| {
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
            launcher.environment.extend([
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
        launcher.executable = launcher.executable.canonicalize().map_err(|source| {
            crate::error::io_error(
                "resolve external agent executable",
                launcher.executable.to_str(),
                source,
            )
        })?;
        if confined {
            let runtime = &launcher.executable;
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
            launcher,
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
        if !self.host && self.launcher.expected_digest.is_none() {
            let provision = if self
                .config
                .shared_session_backend(&self.id)
                .is_some_and(|agent| agent.provider == ExternalProvider::Copilot)
            {
                format!(
                    "configure [external_acp.\"{}\"] in the active Skott configuration with a pinned Copilot executable and a local inference_model",
                    self.id
                )
            } else {
                "select a separate offline launcher for isolated execution".into()
            };
            return Err(refused(&format!(
                "external agent `{}` has no offline launcher; {provision}. Hosted inference is only available with --allow-host-execution",
                self.id
            )));
        }
        let started_at = Instant::now();
        let deadline = started_at
            .checked_add(self.timeout)
            .ok_or_else(|| refused("ACP wall-time limit cannot be represented"))?;
        let digest = galla::probe::file_sha256(&self.launcher.executable)?;
        if self
            .launcher
            .expected_digest
            .as_ref()
            .is_some_and(|expected| *expected != digest)
        {
            return Err(refused(
                "installed ACP executable does not match the configured sha256",
            ));
        }
        crate::executor::check_cancelled(cancel)?;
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
                let journal = sav::observation::RunJournal::create(
                    &path,
                    id,
                    json!({
                        "execution_scope": if self.host { "host_unconfined" } else { "sandboxed_workspace" },
                        "profile":self.id,"runtime_digest":digest,"canonical_evidence":false,
                        "local_inference_model":self.inference.as_ref().map(|(_, model)| model),
                    }),
                )?;
                sink.send(Event::Note(format!(
                    "Run journal: {}",
                    crate::error::terminal_text(&path.to_string_lossy())
                )))?;
                Some(journal)
            }
            None => None,
        };
        if let Some((_, model)) = &self.inference {
            sink.send(Event::Note(format!(
                "Local inference model: {}",
                crate::error::terminal_text(model)
            )))?;
        }
        let mut observations = Observations::new(started_at);
        let relay_connect_failed = AtomicBool::new(false);
        let outcome = std::thread::scope(|scope| {
            let (mut spawned, cwd) = if self.host {
                (
                    spawn_host(&self.launcher, &self.workspace).map_err(|source| {
                        crate::error::io_error(
                            "start external agent",
                            self.launcher.executable.to_str(),
                            source,
                        )
                    })?,
                    self.workspace.as_path(),
                )
            } else {
                let start = self
                    .launcher
                    .executable
                    .to_str()
                    .ok_or_else(|| refused("ACP executable must be UTF-8"))?;
                let mut argv = vec![start.to_owned()];
                argv.extend(self.launcher.arguments.iter().cloned());
                let request = sandbox::build_request(
                    &self.config.sandbox,
                    &sandbox::BuildRequest {
                        argv: &argv,
                        working_directory: &self.workspace,
                        read_roots: &[],
                        environment: self.launcher.environment.clone(),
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
            let mut reader = BufReader::new(Pipe::new(
                spawned.output,
                deadline,
                Some(cancel),
                Some(&relay_connect_failed),
            )?);
            let mut writer = Pipe::new(spawned.input, deadline, None, None)?;
            let stop_broker = CancellationToken::new();
            let broker = if let (Some(channel), Some((endpoint, model))) =
                (spawned.relay, &self.inference)
            {
                let stop = stop_broker.clone();
                let connect_failed = &relay_connect_failed;
                Some(scope.spawn(move || {
                    let result = crate::confined_inference::serve(
                        channel, *endpoint, model, deadline, &stop,
                    );
                    if matches!(&result, Err(RelayError::Connect { .. })) {
                        connect_failed.store(true, Ordering::Relaxed);
                    }
                    result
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
                |event| observations.observe(journal.as_mut(), sink, event),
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
                    Err(RelayError::Connect { endpoint, source })
                        if !cancel.is_cancelled()
                            && !matches!(
                                &outcome,
                                Ok(AcpStopReason::Cancelled)
                                    | Err(sav::Error::Cancelled
                                        | sav::Error::AcpCleanup { .. }
                                        | sav::Error::Observation { .. })
                            ) =>
                    {
                        return Err(crate::error::io_error(
                            "connect to local inference server",
                            Some(&endpoint.to_string()),
                            source,
                        ));
                    }
                    Err(RelayError::Io(error)) if error.kind() != io::ErrorKind::TimedOut => {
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
        let Observations {
            answer,
            tools_executed,
            ..
        } = observations;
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
                turns: 1,
                tools_executed,
                stop_reason: Some(crate::session::StopReason::Completed),
                ..Default::default()
            },
            Ok(AcpStopReason::Cancelled) | Err(Error::Cancelled) => RunSummary {
                cancelled: true,
                tools_executed,
                stop_reason: Some(crate::session::StopReason::Cancelled),
                ..Default::default()
            },
            Ok(reason) => RunSummary {
                failure: Some(format!(
                    "ACP stopped without a completed answer ({reason:?})"
                )),
                stop_reason: Some(crate::session::StopReason::Failed),
                turns: 1,
                tools_executed,
                ..Default::default()
            },
            Err(error) => return Err(error),
        };
        Ok(summary)
    }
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
            "use --cwd DIR to select an owner-private disposable workspace (mode 0700) outside the system tree",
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

fn spawn_host(profile: &Launcher, workspace: &Path) -> io::Result<Spawned> {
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
    relay_connect_failed: Option<&'a AtomicBool>,
}

impl<'a> Pipe<'a> {
    fn new(
        fd: OwnedFd,
        deadline: Instant,
        cancel: Option<&'a CancellationToken>,
        relay_connect_failed: Option<&'a AtomicBool>,
    ) -> io::Result<Self> {
        fcntl(&fd, FcntlArg::F_SETFL(OFlag::O_NONBLOCK))?;
        Ok(Self {
            file: fd.into(),
            deadline,
            cancel,
            relay_connect_failed,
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
            if self
                .relay_connect_failed
                .is_some_and(|failed| failed.load(Ordering::Relaxed))
            {
                return Err(io::ErrorKind::ConnectionAborted.into());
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
