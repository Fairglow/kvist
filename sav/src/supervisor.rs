use std::{
    io::{self, Read, Write},
    os::{fd::AsFd, unix::process::CommandExt},
    path::PathBuf,
    process::{Child, Command, ExitStatus, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use nix::{
    errno::Errno,
    fcntl::{FcntlArg, OFlag, fcntl},
    poll::{PollFd, PollFlags, poll},
    sys::signal::{Signal, killpg},
    unistd::Pid,
};

use crate::{CancellationToken, Error, Result, interrupt};

const MAX_IDLE_TIMEOUT: Duration = Duration::from_secs(3_600);
const MAX_ATTEMPT_TIMEOUT: Duration = Duration::from_secs(86_400);
const MAX_RETRIES: u32 = 10;
const MAX_OUTPUT_BYTES: usize = 32 * 1024 * 1024;
const LOOP_BUFFER_BYTES: usize = 4_096;
const STREAM_CHANNEL_CAPACITY: usize = 16;
const STREAM_CHUNK_BYTES: usize = 4_096;
const STREAM_DRAIN_TIMEOUT: Duration = Duration::from_secs(1);
const STREAM_POLL_TIMEOUT_MILLISECONDS: u16 = 50;
const OUTPUT_READY_TIMEOUT_MILLISECONDS: u16 = 1_000;

/// Hard-bounded controls applied to each supervised host process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SupervisionPolicy {
    /// Maximum duration without bytes from either output stream.
    pub idle_timeout: Duration,
    /// Optional maximum wall-clock duration of one attempt.
    pub attempt_timeout: Option<Duration>,
    /// Whether stdout is inspected for deterministic repetition.
    pub detect_loops: bool,
    /// Number of retries after the initial attempt.
    pub max_retries: u32,
    /// Combined stdout and stderr bytes accepted across one attempt.
    pub max_output_bytes: usize,
}

impl SupervisionPolicy {
    /// Validates resource limits before any command construction or process spawn.
    pub fn validate(&self) -> Result<()> {
        if self.idle_timeout.is_zero() || self.idle_timeout > MAX_IDLE_TIMEOUT {
            return Err(Error::InvalidPolicy {
                reason: "idle timeout must be between 1 and 3600 seconds".to_owned(),
            });
        }
        if self
            .attempt_timeout
            .is_some_and(|timeout| timeout.is_zero() || timeout > MAX_ATTEMPT_TIMEOUT)
        {
            return Err(Error::InvalidPolicy {
                reason: "attempt timeout must be positive and at most 24 hours".to_owned(),
            });
        }
        if self.max_retries > MAX_RETRIES {
            return Err(Error::InvalidPolicy {
                reason: format!("automatic retries must be at most {MAX_RETRIES}"),
            });
        }
        if self.max_output_bytes == 0 || self.max_output_bytes > MAX_OUTPUT_BYTES {
            return Err(Error::InvalidPolicy {
                reason: format!("output limit must be between 1 and {MAX_OUTPUT_BYTES} bytes"),
            });
        }
        Ok(())
    }
}

pub use crate::loop_detection::{
    ACTION_HASH_RING_CAPACITY, ActionHashRing, ActionRecord, CONSECUTIVE_IDENTICAL_ACTION_LIMIT,
    DEFAULT_TEMPERATURE_JITTER, LoopDecision, MAX_STALLED_TURNS, OBSERVATION_INVARIANT_LIMIT,
    REASONING_NGRAM_SIZE, REASONING_SIMILARITY_THRESHOLD, WINDOW_IDENTICAL_ACTION_LIMIT,
    compute_action_hash, compute_ngram_jaccard_similarity, compute_observation_hash,
    normalize_json,
};

/// Failure classes for which the current supervisor permits a retry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryCause {
    /// Neither output stream produced bytes before the idle deadline.
    IdleTimeout,
    /// The stdout suffix contained a supported repetition pattern.
    RepetitionLoop,
    /// Model or agent repeated the exact action consecutively or within window.
    ActionRepetition,
    /// Output invariant detected across actions without environment mutation.
    OutputInvariantStall,
}

impl RetryCause {
    pub fn description(self) -> &'static str {
        match self {
            Self::IdleTimeout => "an idle timeout",
            Self::RepetitionLoop => "a repetition loop",
            Self::ActionRepetition => "action repetition",
            Self::OutputInvariantStall => "an invariant output stall",
        }
    }
}

/// Inputs supplied to a caller before it constructs one attempt command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttemptContext {
    /// One-based attempt number.
    pub attempt_number: u32,
    /// Retryable failure from the previous attempt, if this is a retry.
    pub prior_failure: Option<RetryCause>,
}

impl AttemptContext {
    /// Returns advisory prompt text describing prior side-effect uncertainty.
    pub fn retry_notice(&self) -> Option<String> {
        self.prior_failure.map(|failure| match failure {
            RetryCause::ActionRepetition | RetryCause::OutputInvariantStall => {
                "[SYSTEM REJECTION]: You have executed this exact action or reached an identical state. \
                 The environment did not change. You MUST choose a completely different approach, \
                 inspect alternative files, or terminate."
                    .to_owned()
            }
            _ => format!(
                "[Supervisor retry context]\n\
                 This is attempt {} after the prior attempt ended because of {}. \
                 The prior attempt may have changed files or external systems. \
                 Inspect and reconcile current state before repeating any non-idempotent action.",
                self.attempt_number,
                failure.description()
            ),
        })
    }
}

/// Program, arguments, and working directory for one host-process attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandSpec {
    /// Program passed directly to `exec`, without a shell.
    pub program: String,
    /// Exact arguments passed to the program.
    pub arguments: Vec<String>,
    /// Optional process working directory.
    pub working_directory: Option<PathBuf>,
    /// Named inherited environment variables to remove from the child.
    pub removed_environment: Vec<String>,
}

impl CommandSpec {
    /// Creates a command using the caller's current working directory.
    pub fn new<I, S>(program: impl Into<String>, arguments: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            program: program.into(),
            arguments: arguments.into_iter().map(Into::into).collect(),
            working_directory: None,
            removed_environment: Vec::new(),
        }
    }

    /// Selects the working directory for the attempt.
    pub fn in_directory(mut self, directory: impl Into<PathBuf>) -> Self {
        self.working_directory = Some(directory.into());
        self
    }

    /// Removes the named inherited variables in the supervised child only.
    pub fn without_env(mut self, names: &[&str]) -> Self {
        self.removed_environment
            .extend(names.iter().map(|name| (*name).to_owned()));
        self
    }
}

/// Summary returned after a command exits successfully.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExecutionReport {
    /// Total attempts including the successful attempt.
    pub attempts: u32,
}

/// Bounded output returned after a successful non-forwarding execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedExecutionReport {
    /// Total attempts including the successful attempt.
    pub attempts: u32,
    /// Standard output from the successful attempt.
    pub stdout: Vec<u8>,
    /// Standard error from the successful attempt.
    pub stderr: Vec<u8>,
}

/// An opaque process output stream; bytes are not native model/tool events.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputStream {
    Stdout,
    Stderr,
}

type Stream = OutputStream;
type OutputObserver<'a> = &'a mut dyn FnMut(OutputStream, &[u8]) -> Result<()>;

enum StreamEvent {
    Data(Stream, Vec<u8>),
    ReadFailed(Stream, io::Error),
    OutputLimitExceeded,
}

enum AttemptEvent {
    Exited(ExitStatus),
    Retry(RetryCause),
}

/// Tracks interruption for one supervision run.
///
/// The shared process-level handler records the interrupt flag; an optional
/// token additionally covers programmatic cancellation (e.g. model discovery
/// transports that poll a token directly).
pub(crate) struct SignalCancellation {
    token: Option<CancellationToken>,
}

struct OutputDestination<'a> {
    forward: bool,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    observer: Option<OutputObserver<'a>>,
}

impl OutputDestination<'_> {
    fn forwarding() -> Self {
        Self {
            forward: true,
            stdout: Vec::new(),
            stderr: Vec::new(),
            observer: None,
        }
    }

    fn capturing() -> Self {
        Self {
            forward: false,
            stdout: Vec::new(),
            stderr: Vec::new(),
            observer: None,
        }
    }

    fn reset_capture(&mut self) {
        if !self.forward {
            self.stdout.clear();
            self.stderr.clear();
        }
    }

    fn write(&mut self, stream: Stream, bytes: &[u8]) -> Result<()> {
        if let Some(observer) = &mut self.observer {
            observer(stream, bytes)?;
        }
        if self.forward {
            return forward(stream, bytes);
        }
        match stream {
            Stream::Stdout => self.stdout.extend_from_slice(bytes),
            Stream::Stderr => self.stderr.extend_from_slice(bytes),
        }
        Ok(())
    }
}

impl SignalCancellation {
    fn new() -> Result<Self> {
        interrupt::install_handler();
        Ok(Self { token: None })
    }

    pub(crate) fn new_with_token(requested: CancellationToken) -> Result<Self> {
        interrupt::install_handler();
        Ok(Self {
            token: Some(requested),
        })
    }

    fn requested(&self) -> bool {
        interrupt::take_interrupted()
            || self
                .token
                .as_ref()
                .is_some_and(|token| token.is_cancelled())
    }

    /// Registers the supervised child's process group so a signal arrives at
    /// the whole group, not just this process.
    fn register_process_group(pgid: i32) {
        interrupt::set_active_process_group(pgid);
    }

    fn clear_process_group() {
        interrupt::clear_active_process_group();
    }
}

/// Runs commands produced by `command_for_attempt` under the supplied policy.
///
/// This is host-process supervision, not a filesystem, credential, or network
/// isolation boundary.
pub fn run_supervised<F>(
    policy: &SupervisionPolicy,
    command_for_attempt: F,
) -> Result<ExecutionReport>
where
    F: FnMut(&AttemptContext) -> Result<CommandSpec>,
{
    let (report, _) = run_supervised_inner(
        policy,
        command_for_attempt,
        OutputDestination::forwarding(),
        None,
    )?;
    Ok(report)
}

/// Runs a command while retaining bounded output instead of forwarding it.
pub fn run_supervised_capture<F>(
    policy: &SupervisionPolicy,
    command_for_attempt: F,
) -> Result<CapturedExecutionReport>
where
    F: FnMut(&AttemptContext) -> Result<CommandSpec>,
{
    let (report, output) = run_supervised_inner(
        policy,
        command_for_attempt,
        OutputDestination::capturing(),
        None,
    )?;
    Ok(CapturedExecutionReport {
        attempts: report.attempts,
        stdout: output.stdout,
        stderr: output.stderr,
    })
}

/// Supervises one opaque command with fallible live output and cooperative cancellation.
///
/// The caller owns execution authority. This mechanism is not a sandbox, and
/// refuses retries because opaque earlier effects cannot safely be replayed.
pub fn run_supervised_observed(
    policy: &SupervisionPolicy,
    command: &CommandSpec,
    cancellation: &CancellationToken,
    observer: OutputObserver<'_>,
) -> Result<CapturedExecutionReport> {
    if policy.max_retries != 0 {
        return Err(Error::InvalidPolicy {
            reason: "opaque external-agent effects cannot be automatically retried".into(),
        });
    }
    let mut output = OutputDestination::capturing();
    output.observer = Some(observer);
    let (report, output) =
        run_supervised_inner(policy, |_| Ok(command.clone()), output, Some(cancellation))?;
    Ok(CapturedExecutionReport {
        attempts: report.attempts,
        stdout: output.stdout,
        stderr: output.stderr,
    })
}

fn run_supervised_inner<'a, F>(
    policy: &SupervisionPolicy,
    mut command_for_attempt: F,
    mut output: OutputDestination<'a>,
    requested: Option<&CancellationToken>,
) -> Result<(ExecutionReport, OutputDestination<'a>)>
where
    F: FnMut(&AttemptContext) -> Result<CommandSpec>,
{
    policy.validate()?;
    let cancellation = match requested {
        Some(token) => SignalCancellation::new_with_token(token.clone())?,
        None => SignalCancellation::new()?,
    };
    let mut prior_failure = None;

    for attempt_number in 1..=policy.max_retries + 1 {
        output.reset_capture();
        if cancellation.requested() {
            return Err(Error::Cancelled);
        }
        let context = AttemptContext {
            attempt_number,
            prior_failure,
        };
        let specification = command_for_attempt(&context)?;
        if specification.program.trim().is_empty() {
            return Err(Error::InvalidCommandTemplate {
                reason: "program must not be empty".to_owned(),
            });
        }

        tracing::debug!(
            program = %specification.program,
            attempt = attempt_number,
            max_retries = policy.max_retries,
            "running supervised attempt"
        );

        let event = run_attempt(&specification, policy, &cancellation, &mut output)?;
        match event {
            AttemptEvent::Exited(status) if status.success() => {
                tracing::info!(
                    program = %specification.program,
                    attempts = attempt_number,
                    "supervised execution succeeded"
                );
                return Ok((
                    ExecutionReport {
                        attempts: attempt_number,
                    },
                    output,
                ));
            }
            AttemptEvent::Exited(status) => {
                tracing::error!(
                    program = %specification.program,
                    status = ?status.code(),
                    "supervised process failed"
                );
                return Err(Error::ProcessFailed { status });
            }
            AttemptEvent::Retry(cause) if attempt_number <= policy.max_retries => {
                prior_failure = Some(cause);
                tracing::warn!(
                    cause = cause.description(),
                    attempt = attempt_number + 1,
                    max_attempts = policy.max_retries + 1,
                    "supervisor retrying after failure"
                );
                blad::diagnostic!(
                    "[supervisor] retrying after {} (attempt {}/{})",
                    cause.description(),
                    attempt_number + 1,
                    policy.max_retries + 1
                );
            }
            AttemptEvent::Retry(cause) => {
                return Err(Error::SupervisionExhausted {
                    attempts: attempt_number,
                    reason: format!(
                        "maximum automatic retries exhausted after {}",
                        cause.description()
                    ),
                });
            }
        }
    }

    // The loop bound is validated to be at least one attempt, and every
    // iteration either returns or breaks out; reaching this line means an
    // invariant was violated. Report it as an exhausted supervision instead
    // of aborting the process.
    Err(Error::SupervisionExhausted {
        attempts: 0,
        reason: "supervision loop terminated without an attempt result".to_owned(),
    })
}

fn run_attempt(
    specification: &CommandSpec,
    policy: &SupervisionPolicy,
    cancellation: &SignalCancellation,
    output: &mut OutputDestination,
) -> Result<AttemptEvent> {
    let mut command = Command::new(&specification.program);
    for name in &specification.removed_environment {
        command.env_remove(name);
    }
    command
        .args(&specification.arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    if let Some(directory) = &specification.working_directory {
        command.current_dir(directory);
    }

    let mut attempts = 0;
    let mut child = loop {
        match command.spawn() {
            Ok(child) => break child,
            Err(ref error)
                if (error.kind() == std::io::ErrorKind::ExecutableFileBusy
                    || error.raw_os_error() == Some(26))
                    && attempts < 10 =>
            {
                attempts += 1;
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(source) => {
                return Err(Error::Io {
                    operation: "spawn supervised command",
                    path: PathBuf::from(&specification.program),
                    source,
                });
            }
        }
    };
    // The child runs in its own process group (PGID == child PID). Register it
    // so a SIGINT/SIGTERM reaches the whole group, not just this process.
    let pgid = i32::try_from(child.id()).map_err(|_| Error::Io {
        operation: "register supervised process group",
        path: PathBuf::from(&specification.program),
        source: io::Error::other("child process identifier exceeds Linux pid range"),
    })?;
    SignalCancellation::register_process_group(pgid);
    let stdout = child.stdout.take().ok_or_else(|| Error::Io {
        operation: "capture supervised stdout",
        path: PathBuf::from("stdout"),
        source: io::Error::other("child stdout was not piped"),
    })?;
    let stderr = child.stderr.take().ok_or_else(|| Error::Io {
        operation: "capture supervised stderr",
        path: PathBuf::from("stderr"),
        source: io::Error::other("child stderr was not piped"),
    })?;

    let (sender, receiver) = mpsc::sync_channel(STREAM_CHANNEL_CAPACITY);
    let budget = Arc::new(OutputBudget::new(policy.max_output_bytes));
    let stop_readers = Arc::new(AtomicBool::new(false));
    let stdout_reader = spawn_reader(
        stdout,
        Stream::Stdout,
        sender.clone(),
        Arc::clone(&budget),
        Arc::clone(&stop_readers),
    );
    let stderr_reader = spawn_reader(
        stderr,
        Stream::Stderr,
        sender,
        budget,
        Arc::clone(&stop_readers),
    );
    let event = monitor(&mut child, &receiver, policy, cancellation, output);

    let termination = terminate_process_group(&mut child, &specification.program);
    let draining = drain_to_end(&receiver, policy.max_output_bytes, &stop_readers, output);
    let stdout_join = join_reader(stdout_reader, "read supervised stdout");
    let stderr_join = join_reader(stderr_reader, "read supervised stderr");

    SignalCancellation::clear_process_group();

    if matches!(
        &event,
        Err(Error::Cancelled | Error::AttemptTimedOut { .. })
    ) {
        return event;
    }
    termination?;
    draining?;
    stdout_join?;
    stderr_join?;
    event
}

fn spawn_reader(
    mut reader: impl Read + AsFd + Send + 'static,
    stream: Stream,
    sender: SyncSender<StreamEvent>,
    budget: Arc<OutputBudget>,
    stop: Arc<AtomicBool>,
) -> JoinHandle<()> {
    std::thread::spawn(move || {
        let flags = match fcntl(&reader, FcntlArg::F_GETFL) {
            Ok(flags) => OFlag::from_bits_truncate(flags),
            Err(error) => {
                let _ = send_stream_event(
                    &sender,
                    &stop,
                    StreamEvent::ReadFailed(stream, io::Error::from_raw_os_error(error as i32)),
                );
                return;
            }
        };
        if let Err(error) = fcntl(&reader, FcntlArg::F_SETFL(flags | OFlag::O_NONBLOCK)) {
            let _ = send_stream_event(
                &sender,
                &stop,
                StreamEvent::ReadFailed(stream, io::Error::from_raw_os_error(error as i32)),
            );
            return;
        }

        let mut buffer = [0_u8; STREAM_CHUNK_BYTES];
        while !stop.load(Ordering::Acquire) {
            let mut descriptors = [PollFd::new(
                reader.as_fd(),
                PollFlags::POLLIN | PollFlags::POLLHUP | PollFlags::POLLERR,
            )];
            match poll(&mut descriptors, STREAM_POLL_TIMEOUT_MILLISECONDS) {
                Ok(0) | Err(Errno::EINTR) => continue,
                Err(error) => {
                    let _ = send_stream_event(
                        &sender,
                        &stop,
                        StreamEvent::ReadFailed(stream, io::Error::from_raw_os_error(error as i32)),
                    );
                    return;
                }
                Ok(_) => {}
            }
            match reader.read(&mut buffer) {
                Ok(0) => return,
                Ok(count) => {
                    let accepted = budget.reserve(count);
                    if accepted > 0
                        && !send_stream_event(
                            &sender,
                            &stop,
                            StreamEvent::Data(stream, buffer[..accepted].to_vec()),
                        )
                    {
                        return;
                    }
                    if accepted < count {
                        if !budget.reported.swap(true, Ordering::AcqRel) {
                            let _ =
                                send_stream_event(&sender, &stop, StreamEvent::OutputLimitExceeded);
                        }
                        return;
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) => {
                    let _ =
                        send_stream_event(&sender, &stop, StreamEvent::ReadFailed(stream, error));
                    return;
                }
            }
        }
    })
}

fn send_stream_event(
    sender: &SyncSender<StreamEvent>,
    stop: &AtomicBool,
    mut event: StreamEvent,
) -> bool {
    loop {
        match sender.try_send(event) {
            Ok(()) => return true,
            Err(mpsc::TrySendError::Full(returned)) if !stop.load(Ordering::Acquire) => {
                event = returned;
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(mpsc::TrySendError::Full(_)) | Err(mpsc::TrySendError::Disconnected(_)) => {
                return false;
            }
        }
    }
}

fn monitor(
    child: &mut Child,
    receiver: &Receiver<StreamEvent>,
    policy: &SupervisionPolicy,
    cancellation: &SignalCancellation,
    output: &mut OutputDestination,
) -> Result<AttemptEvent> {
    let started = Instant::now();
    let mut last_output = Instant::now();
    let mut loop_buffer = String::new();

    loop {
        if cancellation.requested() {
            return Err(Error::Cancelled);
        }
        if let Some(timeout) = policy.attempt_timeout
            && started.elapsed() >= timeout
        {
            return Err(Error::AttemptTimedOut {
                max_milliseconds: timeout.as_millis(),
            });
        }
        if let Some(status) = child.try_wait().map_err(|source| Error::Io {
            operation: "inspect supervised command status",
            path: PathBuf::from("process"),
            source,
        })? {
            return Ok(AttemptEvent::Exited(status));
        }

        match receiver.recv_timeout(Duration::from_millis(50)) {
            Ok(StreamEvent::Data(stream, bytes)) => {
                last_output = Instant::now();
                output.write(stream, &bytes)?;
                if policy.detect_loops && matches!(stream, Stream::Stdout) {
                    append_loop_text(&mut loop_buffer, &bytes);
                    if contains_repetition(&loop_buffer) {
                        return Ok(AttemptEvent::Retry(RetryCause::RepetitionLoop));
                    }
                }
            }
            Ok(StreamEvent::ReadFailed(stream, source)) => {
                return Err(Error::Io {
                    operation: match stream {
                        Stream::Stdout => "read supervised stdout",
                        Stream::Stderr => "read supervised stderr",
                    },
                    path: match stream {
                        Stream::Stdout => PathBuf::from("stdout"),
                        Stream::Stderr => PathBuf::from("stderr"),
                    },
                    source,
                });
            }
            Ok(StreamEvent::OutputLimitExceeded) => {
                return Err(Error::OutputLimitExceeded {
                    max_bytes: policy.max_output_bytes,
                });
            }
            Err(RecvTimeoutError::Timeout) => {
                if last_output.elapsed() >= policy.idle_timeout {
                    return Ok(AttemptEvent::Retry(RetryCause::IdleTimeout));
                }
            }
            Err(RecvTimeoutError::Disconnected) => {
                if last_output.elapsed() >= policy.idle_timeout {
                    return Ok(AttemptEvent::Retry(RetryCause::IdleTimeout));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

fn drain_to_end(
    receiver: &Receiver<StreamEvent>,
    max_output_bytes: usize,
    stop_readers: &AtomicBool,
    output: &mut OutputDestination,
) -> Result<()> {
    let mut failure = None;
    let deadline = Instant::now() + STREAM_DRAIN_TIMEOUT;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            stop_readers.store(true, Ordering::Release);
            while let Ok(event) = receiver.recv_timeout(Duration::from_millis(100)) {
                record_stream_event(event, max_output_bytes, &mut failure, output);
            }
            return failure.map_or(Err(Error::OutputStreamsRetained), Err);
        }
        match receiver.recv_timeout(remaining) {
            Ok(event) => record_stream_event(event, max_output_bytes, &mut failure, output),
            Err(RecvTimeoutError::Disconnected) => return failure.map_or(Ok(()), Err),
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

fn record_stream_event(
    event: StreamEvent,
    max_output_bytes: usize,
    failure: &mut Option<Error>,
    output: &mut OutputDestination,
) {
    if failure.is_some() {
        return;
    }
    *failure = match event {
        StreamEvent::Data(stream, bytes) => output.write(stream, &bytes).err(),
        StreamEvent::ReadFailed(stream, source) => Some(Error::Io {
            operation: match stream {
                Stream::Stdout => "read supervised stdout",
                Stream::Stderr => "read supervised stderr",
            },
            path: match stream {
                Stream::Stdout => PathBuf::from("stdout"),
                Stream::Stderr => PathBuf::from("stderr"),
            },
            source,
        }),
        StreamEvent::OutputLimitExceeded => Some(Error::OutputLimitExceeded {
            max_bytes: max_output_bytes,
        }),
    };
}

fn forward(stream: Stream, bytes: &[u8]) -> Result<()> {
    match stream {
        Stream::Stdout => write_when_ready(io::stdout().lock(), bytes, "stdout"),
        Stream::Stderr => write_when_ready(io::stderr().lock(), bytes, "stderr"),
    }
}

fn write_when_ready(
    mut destination: impl Write + AsFd,
    bytes: &[u8],
    name: &'static str,
) -> Result<()> {
    let mut descriptors = [PollFd::new(destination.as_fd(), PollFlags::POLLOUT)];
    let ready =
        poll(&mut descriptors, OUTPUT_READY_TIMEOUT_MILLISECONDS).map_err(|error| Error::Io {
            operation: "poll supervised output",
            path: PathBuf::from(name),
            source: io::Error::from_raw_os_error(error as i32),
        })?;
    if ready == 0 {
        return Err(Error::Io {
            operation: "forward supervised output",
            path: PathBuf::from(name),
            source: io::Error::new(
                io::ErrorKind::TimedOut,
                "output destination did not become writable",
            ),
        });
    }
    destination.write_all(bytes).map_err(|source| Error::Io {
        operation: "forward supervised output",
        path: PathBuf::from(name),
        source,
    })?;
    destination.flush().map_err(|source| Error::Io {
        operation: "flush supervised output",
        path: PathBuf::from(name),
        source,
    })
}

struct OutputBudget {
    limit: usize,
    used: AtomicUsize,
    reported: AtomicBool,
}

impl OutputBudget {
    fn new(limit: usize) -> Self {
        Self {
            limit,
            used: AtomicUsize::new(0),
            reported: AtomicBool::new(false),
        }
    }

    fn reserve(&self, requested: usize) -> usize {
        loop {
            let used = self.used.load(Ordering::Acquire);
            let accepted = requested.min(self.limit.saturating_sub(used));
            if self
                .used
                .compare_exchange(used, used + accepted, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                return accepted;
            }
        }
    }
}

fn terminate_process_group(child: &mut Child, program: &str) -> Result<()> {
    let pid = i32::try_from(child.id()).map_err(|_| Error::Io {
        operation: "identify supervised process group",
        path: PathBuf::from(program),
        source: io::Error::other("child process identifier exceeds Linux pid range"),
    })?;
    match killpg(Pid::from_raw(pid), Signal::SIGKILL) {
        Ok(()) | Err(Errno::ESRCH) => {}
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Error::Io {
                operation: "terminate supervised process group",
                path: PathBuf::from(program),
                source: io::Error::from_raw_os_error(error as i32),
            });
        }
    }
    child.wait().map_err(|source| Error::Io {
        operation: "wait for terminated process group",
        path: PathBuf::from(program),
        source,
    })?;
    Ok(())
}

fn join_reader(handle: JoinHandle<()>, operation: &'static str) -> Result<()> {
    handle.join().map_err(|_| Error::Io {
        operation,
        path: PathBuf::from("process stream"),
        source: io::Error::other("output reader thread panicked"),
    })
}

fn append_loop_text(buffer: &mut String, bytes: &[u8]) {
    buffer.push_str(&String::from_utf8_lossy(bytes));
    if buffer.len() > LOOP_BUFFER_BYTES {
        let mut start = buffer.len() - LOOP_BUFFER_BYTES;
        while !buffer.is_char_boundary(start) {
            start += 1;
        }
        buffer.drain(..start);
    }
}

fn contains_repetition(buffer: &str) -> bool {
    let bytes = buffer.as_bytes();
    for length in 10..=512 {
        if bytes.len() >= length * 3 {
            let end = bytes.len();
            let first = &bytes[end - length * 3..end - length * 2];
            let second = &bytes[end - length * 2..end - length];
            let third = &bytes[end - length..];
            if first == second && second == third {
                return true;
            }
        }
    }

    let lines = buffer
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>();
    if lines.len() >= 4 {
        let end = lines.len();
        if lines[end - 4..].windows(2).all(|pair| pair[0] == pair[1]) {
            return true;
        }
    }
    if lines.len() >= 6 {
        let end = lines.len();
        let suffix = &lines[end - 6..];
        if suffix[0] == suffix[2]
            && suffix[2] == suffix[4]
            && suffix[1] == suffix[3]
            && suffix[3] == suffix[5]
        {
            return true;
        }
    }
    false
}
