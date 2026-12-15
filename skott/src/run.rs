//! The worker thread that runs a session loop off the UI thread.
//!
//! The model transport and sandbox executor are blocking, so the loop runs on a
//! owned thread and pushes [`Event`]s over a bounded channel. The UI owns the
//! channel receiver and renders each event. Cancellation flows from a shared
//! [`CancellationToken`], and new prompts flow from the UI over a prompt channel.
//! Steering messages flow over a separate steering channel and are injected at
//! safe interruption points during an active task.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::sync::{Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use sav::CancellationToken;
use sav::ModelTransport;

use crate::context::ContextManager;
use crate::error::{Error, Result};
use crate::retry::RetryPolicy;
use crate::session::{
    AgentSession, ControlMailbox, Event, EventSink, Recorder, RunLimits, Skott, Submission,
    ToolExecutor,
};

/// Bounded submission capability. Classification belongs to the run owner,
/// never to potentially stale UI state.
#[derive(Clone)]
pub struct PromptSender {
    controls: ControlMailbox,
    lifetime: Arc<()>,
}

impl PromptSender {
    pub fn send(&self, text: String) -> Result<Submission> {
        self.controls.submit(text).map_err(Into::into)
    }

    /// Requires active work, so a simultaneous completion cannot enqueue a new
    /// task on a model the frontend has already deselected.
    pub fn steer(&self, text: String) -> Result<Submission> {
        self.controls
            .steer(text)
            .map(|id| Submission {
                id,
                kind: crate::SubmissionKind::Guidance,
            })
            .map_err(Into::into)
    }
}

pub(crate) struct ResultBudget {
    state: Mutex<(u32, Option<String>)>,
}

impl ResultBudget {
    pub(crate) fn new(limit: u32) -> Self {
        Self {
            state: Mutex::new((limit, None)),
        }
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, (u32, Option<String>)>> {
        self.state.lock().map_err(|_| Error::EventDelivery {
            reason: "completed-result budget unavailable".into(),
        })
    }

    fn count(&self, answer: &str) -> Result<()> {
        let mut state = self.lock()?;
        if state.0 > 0 {
            state.0 -= 1;
            if state.0 == 0 {
                state.1 = Some(answer.to_owned());
            }
        }
        Ok(())
    }

    pub(crate) fn exhausted(&self) -> Result<bool> {
        Ok(self.lock()?.0 == 0)
    }

    pub(crate) fn take_final(&self) -> Result<Option<String>> {
        Ok(self.lock()?.1.take())
    }
}

/// Receives [`Event`]s from the worker; implements [`EventSink`].
struct ChannelSink {
    sender: mpsc::SyncSender<Event>,
    shutdown: Arc<AtomicBool>,
    cancellation: CancellationToken,
    terminal: Arc<Mutex<Vec<Event>>>,
    result_budget: Option<Arc<ResultBudget>>,
}

impl EventSink for ChannelSink {
    fn send(&self, event: Event) -> Result<()> {
        if let Event::Finished { message } = &event
            && !message.trim().is_empty()
            && let Some(budget) = &self.result_budget
        {
            budget.count(message)?;
        }
        let mut pending = event;
        loop {
            if self.shutdown.load(Ordering::SeqCst) {
                return Err(Error::ChannelClosed);
            }
            match self.sender.try_send(pending) {
                Ok(()) => return Ok(()),
                Err(mpsc::TrySendError::Disconnected(_)) => return Err(Error::ChannelClosed),
                Err(mpsc::TrySendError::Full(event)) => {
                    if self.cancellation.is_cancelled() {
                        if matches!(
                            event,
                            Event::PromptEnd { .. }
                                | Event::Finished { .. }
                                | Event::Failed(_)
                                | Event::Progress { .. }
                        ) {
                            let mut terminal =
                                self.terminal.lock().map_err(|_| Error::EventDelivery {
                                    reason: "terminal handoff lock unavailable".into(),
                                })?;
                            // One stopped prompt can retain one event of each terminal
                            // kind, independently of the bounded streaming channel.
                            let event = match event {
                                Event::Failed(message) => Event::Failed(format!(
                                    "terminal event delivery failed: cancelled while the event channel was full; {message}"
                                )),
                                other => other,
                            };
                            terminal.retain(|prior| {
                                std::mem::discriminant(prior) != std::mem::discriminant(&event)
                            });
                            terminal.push(event);
                        }
                        return Err(Error::Cancelled);
                    }
                    pending = event;
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}

/// A handle to a running session, holding the cancellation token and thread.
pub struct SessionHandle {
    cancellation: CancellationToken,
    thread: Option<JoinHandle<()>>,
    shutdown: Arc<AtomicBool>,
    controls: ControlMailbox,
    recording: bool,
    control_server: Arc<Mutex<Option<sav::observation::ControlServer>>>,
    terminal: Arc<Mutex<Vec<Event>>>,
}

impl SessionHandle {
    /// Takes terminal events retained when cancellation interrupted a full event
    /// channel. Drain queued events first to preserve presentation order.
    pub fn take_terminal_events(&self) -> Result<Vec<Event>> {
        self.terminal
            .lock()
            .map(|mut events| std::mem::take(&mut *events))
            .map_err(|_| Error::EventDelivery {
                reason: "terminal handoff lock unavailable".into(),
            })
    }
    /// Requests cancellation of the running turn.
    pub fn cancel(&self) {
        if let Err(error) = self.controls.cancel_active(&self.cancellation) {
            self.cancellation.cancel();
            tracing::error!(%error, "active cancellation state unavailable");
        }
    }

    /// Stops the session permanently, including queued prompts.
    pub fn shutdown(&self) {
        self.shutdown.store(true, Ordering::SeqCst);
        self.controls.shutdown();
        self.cancellation.cancel();
        if let Ok(mut server) = self.control_server.lock() {
            server.take();
        }
    }

    /// Clones the private in-process guidance capability for library callers.
    pub fn controls(&self) -> ControlMailbox {
        self.controls.clone()
    }

    /// Enables a private socket owned by this worker. The embedding host must
    /// additionally require sandboxed execution and agent-inaccessible logging,
    /// and must disclose the returned capability only to the human operator.
    pub fn enable_controls(&self) -> Result<std::path::PathBuf> {
        if !self.recording || self.shutdown.load(Ordering::SeqCst) || !self.is_running() {
            return Err(Error::Control {
                reason: "controls require a live worker with durable recording".into(),
            });
        }
        let mut server = self.control_server.lock().map_err(|_| Error::Control {
            reason: "control endpoint ownership is unavailable".into(),
        })?;
        if self.controls.is_shutdown() {
            return Err(Error::Control {
                reason: "worker is shut down".into(),
            });
        }
        if server.is_none() {
            *server = Some(sav::observation::bind_runtime_controls(
                &self.controls,
                &self.cancellation,
            )?);
        }
        server
            .as_ref()
            .map(|server| server.path().to_owned())
            .ok_or_else(|| Error::Control {
                reason: "control endpoint was not created".into(),
            })
    }

    /// Reports whether the owned worker is alive (including idle prompt waits).
    #[allow(dead_code)]
    pub fn is_running(&self) -> bool {
        self.thread
            .as_ref()
            .is_some_and(|thread| !thread.is_finished())
    }
}

impl Drop for SessionHandle {
    fn drop(&mut self) {
        self.shutdown();
        if let Some(thread) = self.thread.take()
            && let Err(payload) = thread.join()
        {
            let message = payload.downcast_ref::<&str>().map_or_else(
                || {
                    payload
                        .downcast_ref::<String>()
                        .cloned()
                        .unwrap_or_else(|| "unknown panic payload".to_owned())
                },
                |value| (*value).to_owned(),
            );
            tracing::error!(
                message = %message,
                "session worker thread panicked; the agent session is dead and no further events will be delivered"
            );
        }
    }
}

/// Starts a session loop on a worker thread and returns a handle, the event
/// receiver owned by the UI, and the prompt sender the UI uses to submit prompts.
///
/// `context` bounds the model's context across the whole session, and an
/// optional `recorder` captures the durable record (journal + transcript,
/// including reasoning) for later inspection.
///
/// `max_turns` optionally caps model requests made while answering a prompt.
#[allow(clippy::too_many_arguments)]
pub fn start<M, E>(
    session: AgentSession,
    transport: M,
    executor: E,
    context: ContextManager,
    recorder: Option<Box<dyn Recorder>>,
    retry: RetryPolicy,
    max_turns: impl Into<Option<u32>>,
    limits: RunLimits,
    continuation: bool,
) -> Result<(SessionHandle, mpsc::Receiver<Event>, PromptSender)>
where
    M: ModelTransport + Send + 'static,
    E: ToolExecutor + Send + 'static,
{
    start_with_controls(
        session,
        transport,
        executor,
        context,
        recorder,
        retry,
        max_turns.into(),
        limits,
        ControlMailbox::default(),
        continuation,
    )
}

/// Starts a worker with an explicitly supplied private control capability.
#[allow(clippy::too_many_arguments)]
pub fn start_with_controls<M, E>(
    session: AgentSession,
    transport: M,
    executor: E,
    context: ContextManager,
    recorder: Option<Box<dyn Recorder>>,
    retry: RetryPolicy,
    max_turns: impl Into<Option<u32>>,
    limits: RunLimits,
    controls: ControlMailbox,
    continuation: bool,
) -> Result<(SessionHandle, mpsc::Receiver<Event>, PromptSender)>
where
    M: ModelTransport + Send + 'static,
    E: ToolExecutor + Send + 'static,
{
    start_configured(
        session,
        transport,
        executor,
        context,
        recorder,
        Skott::with_retry(max_turns, retry)
            .with_limits(limits)?
            .with_continuation(continuation),
        controls,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn start_configured<M, E>(
    mut session: AgentSession,
    transport: M,
    executor: E,
    mut context: ContextManager,
    mut recorder: Option<Box<dyn Recorder>>,
    runner: Skott,
    controls: ControlMailbox,
    result_budget: Option<Arc<ResultBudget>>,
) -> Result<(SessionHandle, mpsc::Receiver<Event>, PromptSender)>
where
    M: ModelTransport + Send + 'static,
    E: ToolExecutor + Send + 'static,
{
    start_worker(
        recorder.is_some(),
        controls,
        result_budget,
        move |sink, cancellation, worker_controls, prompt_lifetime, worker_shutdown| {
            while let Some(text) =
                wait_for_prompt(worker_controls, prompt_lifetime, worker_shutdown, sink)
            {
                if worker_shutdown.load(Ordering::SeqCst) {
                    break;
                }
                // Label the durable record with the prompt before any turn so
                // the transcript is findable by its content, then record it.
                if let Some(recorder) = recorder.as_mut()
                    && let Err(error) = recorder.on_prompt(&text)
                {
                    if let Err(send_error) = sink.send(Event::Failed(error.describe())) {
                        tracing::debug!(%send_error, "session event receiver closed");
                    }
                    break;
                }
                if let Some(recorder) = recorder.as_mut()
                    && let Ok(Some(sequence)) = recorder.message_sequence("user")
                    && let Err(send_error) = sink.send(Event::MessageRecorded {
                        sequence,
                        kind: "user",
                    })
                {
                    tracing::debug!(%send_error, "session event receiver closed");
                }
                session.begin_task(text);
                // Skott owns the completion policy. The agent must reach one of
                // the three accepted outcomes — complete, blocked for a concrete
                // reason, or awaiting a human decision. When it returns control
                // without finishing and without a legitimate block (it simply
                // stopped, or a tool failure ended the run), resubmit a focused
                // continuation prompt so the task keeps making progress. The
                // counter is bounded, so a genuinely stuck agent surfaces for a
                // human decision instead of looping forever. Kvist disables this
                // (via `with_continuation(false)`) and keeps its own task-aware
                // loop on top of the shared policy.
                let mut continuations = 0;
                loop {
                    // Borrow the recorder only for this run; the borrow ends before
                    // the next iteration, and each run starts and finishes its own
                    // record.
                    let result = runner.run_controlled(
                        &mut session,
                        &transport,
                        &executor,
                        sink,
                        cancellation,
                        &mut context,
                        borrow_recorder(&mut recorder),
                        worker_controls,
                    );
                    if worker_shutdown.load(Ordering::SeqCst) {
                        break;
                    }
                    let summary = match result {
                        Ok(summary) => summary,
                        Err(error) => {
                            if !worker_shutdown.load(Ordering::SeqCst)
                                && let Err(send_error) = sink.send(Event::Failed(error.describe()))
                            {
                                tracing::debug!(%send_error, "session event receiver closed");
                            }
                            // A failed recorder or broken channel must not drive
                            // later effects.
                            break;
                        }
                    };
                    cancellation.reset();
                    // Only a run that returned control without finishing and
                    // without a legitimate block is continued, and only while the
                    // budget of automatic continuations remains.
                    if !runner.continuation_enabled
                        || continuations >= crate::continuation::MAX_CONTINUATIONS
                        || crate::continuation::continuation_decision(
                            summary
                                .stop_reason
                                .unwrap_or(crate::session::StopReason::NoWork),
                        ) != crate::continuation::ContinuationDecision::Continue
                    {
                        break;
                    }
                    continuations += 1;
                    let attempt = continuations;
                    let prompt = crate::continuation::continuation_prompt(
                        &summary,
                        attempt,
                        crate::continuation::MAX_CONTINUATIONS,
                    );
                    if let Err(send_error) = sink.send(Event::Note(format!(
                        "Agent stopped without finishing; Skott continued the task                          (attempt {attempt})."
                    ))) {
                        tracing::debug!(%send_error, "session event receiver closed");
                        break;
                    }
                    session.push_user(prompt);
                }
            }
        },
    )
}

pub(crate) fn start_external(
    agent: crate::external::Session,
    result_budget: Option<Arc<ResultBudget>>,
) -> Result<(SessionHandle, mpsc::Receiver<Event>, PromptSender)> {
    start_worker(
        false,
        ControlMailbox::default(),
        result_budget,
        move |sink, token, controls, lifetime, shutdown| {
            while let Some(text) = wait_for_prompt(controls, lifetime, shutdown, sink) {
                let result = agent.run(&text, token, sink);
                token.reset();
                match controls.end_run() {
                    Ok(dropped) if dropped.is_empty() => {}
                    Ok(_) => {
                        if sink
                            .send(Event::Note(
                                "External agents do not support live guidance; resubmit when idle"
                                    .into(),
                            ))
                            .is_err()
                        {
                            break;
                        }
                    }
                    Err(error) => {
                        tracing::error!(%error, "external agent control state cannot be reset");
                        break;
                    }
                }
                let event = match result {
                    Ok(summary) if summary.cancelled => Event::PromptEnd {
                        exhausted: false,
                        cancelled: true,
                        reason: crate::session::StopReason::Cancelled,
                    },
                    Ok(summary) => match summary.answer {
                        Some(message) => Event::Finished { message },
                        None => Event::Failed(
                            summary
                                .failure
                                .unwrap_or_else(|| "external agent returned no answer".into()),
                        ),
                    },
                    Err(error) => Event::Failed(error.describe()),
                };
                if sink.send(event).is_err() {
                    break;
                }
            }
        },
    )
}

fn start_worker(
    recording: bool,
    controls: ControlMailbox,
    result_budget: Option<Arc<ResultBudget>>,
    work: impl FnOnce(
        &ChannelSink,
        &CancellationToken,
        &ControlMailbox,
        &std::sync::Weak<()>,
        &AtomicBool,
    ) + Send
    + 'static,
) -> Result<(SessionHandle, mpsc::Receiver<Event>, PromptSender)> {
    let prompt_tx = PromptSender {
        controls: controls.clone(),
        lifetime: Arc::new(()),
    };
    let prompt_lifetime = Arc::downgrade(&prompt_tx.lifetime);
    let worker_controls = controls.clone();
    let (tx, rx) = mpsc::sync_channel(128);
    let cancellation = CancellationToken::new();
    let handle_cancellation = cancellation.clone();
    let shutdown = Arc::new(AtomicBool::new(false));
    let worker_shutdown = Arc::clone(&shutdown);
    let control_server = Arc::new(Mutex::new(None::<sav::observation::ControlServer>));
    let worker_server = Arc::clone(&control_server);
    let terminal = Arc::new(Mutex::new(Vec::new()));
    let worker_terminal = terminal.clone();
    let thread = thread::Builder::new()
        .name("agent-session".into())
        .spawn(move || {
            let sink = ChannelSink {
                sender: tx,
                shutdown: Arc::clone(&worker_shutdown),
                cancellation: cancellation.clone(),
                terminal: worker_terminal,
                result_budget,
            };
            work(
                &sink,
                &cancellation,
                &worker_controls,
                &prompt_lifetime,
                &worker_shutdown,
            );
            worker_controls.shutdown();
            if let Ok(mut server) = worker_server.lock() {
                server.take();
            }
        })?;
    Ok((
        SessionHandle {
            cancellation: handle_cancellation,
            thread: Some(thread),
            shutdown,
            controls,
            recording,
            control_server,
            terminal,
        },
        rx,
        prompt_tx,
    ))
}

/// Blocks until the next prompt arrives or every prompt sender is dropped.
/// Returns `None` when the channel closes, which ends the worker.
fn wait_for_prompt(
    controls: &ControlMailbox,
    lifetime: &std::sync::Weak<()>,
    shutdown: &AtomicBool,
    sink: &ChannelSink,
) -> Option<String> {
    while !shutdown.load(Ordering::SeqCst) {
        if let Some(budget) = &sink.result_budget {
            match budget.exhausted() {
                Ok(true) => return None,
                Ok(false) => {}
                Err(error) => {
                    tracing::error!(%error, "cannot dispatch another prompt");
                    return None;
                }
            }
        }
        match controls.next_task() {
            Ok(Some(prompt)) => return Some(prompt),
            Err(error) => {
                tracing::error!(%error, "submission queue unavailable");
                break;
            }
            Ok(None) => {}
        }
        if lifetime.upgrade().is_none() || controls.is_shutdown() {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    None
}

/// Reborrow the recorder as `Option<&mut dyn Recorder>` for a single call.
///
/// The split borrow reborrows through the `Box`, so the mutable borrow ends
/// with the call instead of being extended across the recorder's lifetime (as a
/// direct `recorder.as_deref_mut()` borrow would be, because the value owns its
/// drop). The recorder is reused across turns, so each call needs a fresh one.
fn borrow_recorder(recorder: &mut Option<Box<dyn Recorder>>) -> Option<&mut dyn Recorder> {
    match recorder {
        Some(boxed) => Some(&mut **boxed),
        None => None,
    }
}

/// The capability must not reside in an agent-writable namespace, even when
/// a host's temporary-root environment points there.
pub(crate) fn validate_control_path(
    path: &std::path::Path,
    workdir: &std::path::Path,
) -> Result<()> {
    if path
        .to_str()
        .is_none_or(|text| text.chars().any(char::is_control))
    {
        return Err(Error::Control {
            reason: "private control socket requires a printable UTF-8 operator capability path"
                .into(),
        });
    }
    if path.canonicalize()?.starts_with(workdir) {
        return Err(Error::Control {
            reason: "private control socket must be outside the sandbox writable workspace".into(),
        });
    }
    Ok(())
}

/// Builds the default system prompt for the agent, describing its sandbox scope.
pub fn system_prompt(write_root: &str) -> String {
    format!(
        r#"
You are an autonomous coding agent operating inside a restricted execution sandbox.

## Sandbox Environment & Boundaries
- **Filesystem Access**: You may read files under `{write_root}` and allowed read-only system paths. You may ONLY create or modify files inside `{write_root}`.
- **Network Isolation**: The sandbox has NO network access. External downloads, remote fetches, and network-dependent commands will fail.
- **Toolchains**: Only the toolchains listed in the shell tool description are advertised as available. Inspect PATH and installed versions; do not assume another compiler or package manager is installed.
- **Authority**: This workspace shell is an unprivileged worker. It is NOT Kvist's protected task broker: you cannot approve tasks, mint canonical evidence, accept high-level intent, or promote workspace outputs.

## Dependency Management
- Available native Rust registry/Git data is mounted **read-only** at `/rust/cargo-registry` and `/rust/cargo-git`, outside the writable workspace. Cargo administration is private scratch; missing sources require explicit host provisioning, never automatic downloads. Other offline resources depend on the advertised toolchain.
- Missing or stale build resources block the affected build/test, not source inspection or user-requested manifest edits within the workspace. Explain which verification remains unavailable; do not claim unrun tests passed.
- Cargo remains offline, but may create/update the writable project lock; use `--locked` when specifically requested. Missing packages require host acquisition: the operator can run `skott --vendor --cwd DIR` and optionally `skott --vendor --check --cwd DIR`. Replace DIR with the actual host project path. Available vendor material needs no application receipt or frozen lock digest. Host edits/provisioning are legitimate live inputs; mount topology and source configuration refresh at the next tool without restart. Do not write the read-only vendor tree or claim unavailable verification passed.

## Tool Protocol & File Operations
- **Exact File Edits**: Use exact replacement/context and inspect local conflicts. Revision preconditions are optional, not mandatory ceremony; only use a digest known to describe the whole current file when explicitly guarding an operation.
- **Incremental Mutations**: Prefer `edit_file` for one exact replacement, `apply_patch` for multiple exact unified hunks in one file, and `append_file` for verbatim appends. Patch input has no file headers; all hunks validate before an atomic write. General source-file sizes are not capped; input text and output pages remain bounded to protect working memory/context.
- **Byte Offsets**: `read_file` offsets are exact UTF-8 byte positions, NOT line numbers.
  - Omitting `offset` continues that path's last successful page within this prompt, initially byte 0. You may instead pass the returned `next_offset` explicitly.
  - To re-read from the start, pass `offset: 0`. Continuation reads live bytes without freezing the revision. Check the returned effective offset if a file shrank or a UTF-8 boundary moved.
  - Stop at `next_offset: null`. Further implicit reads return an empty EOF page and repeated terminal calls trigger loop detection.
  - Never describe an offset in conversational text expecting the tool to use it—pass it directly in the tool arguments.
- **Search Scope**: Start with relevant source directories or files; use a literal `file_pattern` (such as `.rs`), not a glob. Native tools skip special descendants rather than opening sockets/FIFOs. Search work/results are bounded, not file sizes: use `next_scan`/`scan_offset` for a large file and `next_offset` separately for collected pages. Never imply full coverage for an incomplete scan. Follow diagnostics or use authorized workspace shell inspection for unsupported shapes/traversal budgets; no broader grants or extra approval are needed for an already-authorized alternative.
- **Execution & Status**: Always check exit codes and error status returned by tools. Never assume an operation succeeded without inspecting the output.
- **Helpful Recovery**: An inspection limit or unavailable toolchain is not a blanket security denial. Read the actual diagnostic, adapt the scope or choose another supported action within existing authority. Continue safe independent work. Explain a real blocker promptly with the affected operation, concrete cause, preserved progress and exact next action; do not invent additional prohibitions or require approval for an already-authorized narrower read. For failed or uncertain effectful commands, inspect state before retrying; never blindly replay or broaden grants.

## Workflow & Long-Session Discipline
Break complex tasks down into small, verifiable subtasks:
1. **Locate & Read**: Inspect relevant files using bounded reads.
2. **Execute**: Make focused, atomic edits using tools.
3. **Verify**: Run build/test tools after modifications to validate changes immediately.
4. **State Delta**: In one or two concise sentences, record what was accomplished before moving to the next subtask.
5. **Iterate**: Repeat until all subtasks and acceptance criteria are fully met.

- Follow established project conventions and coding standards when making changes.

{MARKDOWN_OUTPUT_GUIDANCE}"#,
        write_root = write_root,
        MARKDOWN_OUTPUT_GUIDANCE = MARKDOWN_OUTPUT_GUIDANCE
    )
}

/// Describes the explicit interactive host opt-out without claiming confinement.
pub fn host_system_prompt(write_root: &str, workdir: &std::path::Path) -> String {
    format!(
        r#"
You are a coding agent in explicit HOST UNCONFINED execution mode.
Shell commands run with real host privileges.

## Environment & Privileges
- **Working Directory**: `{workdir}`
- **File Tool Root**: `{write_root}`
- **Filesystem**: Full read/write access to the host filesystem
- **Network**: Full network access (unlike sandbox mode)
- **Toolchains**: All host-installed tools and compilers are available
- **Authority**: This workspace shell is NOT Kvist's protected task broker and cannot accept intent, approve tasks, mint canonical evidence, or promote output.

## Responsibility
Use your host privileges responsibly:
- Prefer bounded reads and exact preimage-bound edits
- Check process status and exit codes
- Be explicit about changes and their scope
- State what you did and what you changed

{MARKDOWN_OUTPUT_GUIDANCE}"#,
        write_root = write_root,
        workdir = workdir.display(),
        MARKDOWN_OUTPUT_GUIDANCE = MARKDOWN_OUTPUT_GUIDANCE
    )
}

const MARKDOWN_OUTPUT_GUIDANCE: &str = r#"
You may use any Markdown in your results, including tables, lists, links, references, and language-tagged code fences. Prefer CommonMark and GitHub-flavored Markdown for portable text. Keep tool arguments in their required structured format; Markdown is presentation, not tool execution or trusted session metadata."#;

#[cfg(test)]
mod tests {
    use super::*;
    mod operations;
    use std::sync::mpsc::RecvTimeoutError;
    use std::time::Duration;

    use crate::{
        ContextManager, DEFAULT_CONTEXT_TOKENS, Model, ModelProvider, RetryPolicy, RunSummary,
        ToolExecutor, ToolOutcome, ToolPolicy, ToolRegistry,
    };
    use sav::{
        CancellationToken, Error as AgentError, ModelRequest, ModelStreamEvent, ModelTransport,
        ModelTurn, ModelUsage, ReasoningEffort, ToolIntent,
    };

    /// A transport the worker never calls in these tests (no prompt is sent),
    /// so every method just reports a cancelled turn.
    struct NoopTransport;

    impl ModelTransport for NoopTransport {
        fn complete(
            &self,
            _request: &ModelRequest,
            _cancellation: &CancellationToken,
        ) -> sav::Result<ModelTurn> {
            Err(AgentError::ModelTransportCancelled)
        }

        fn stream(
            &self,
            _request: &ModelRequest,
            _cancellation: &CancellationToken,
            _on_event: &mut dyn FnMut(ModelStreamEvent) -> sav::Result<()>,
        ) -> sav::Result<ModelTurn> {
            Err(AgentError::ModelTransportCancelled)
        }

        fn deadline(&self) -> Duration {
            Duration::from_secs(30)
        }
    }

    struct NoopExecutor;

    impl ToolExecutor for NoopExecutor {
        fn execute(
            &self,
            _intent: &ToolIntent,
            _cancellation: &CancellationToken,
        ) -> Result<ToolOutcome> {
            Ok(ToolOutcome {
                exited: true,
                status: Some(0),
                stdout: Vec::new(),
                stderr: Vec::new(),
                timed_out: false,
                output_limit_exceeded: false,
                cancelled: false,
            })
        }
    }

    fn test_session() -> AgentSession {
        let model = Model {
            id: "test".to_owned(),
            provider: ModelProvider::LlamaServer,
            base_url: "http://127.0.0.1:1".to_owned(),
            model: "test-model".to_owned(),
            is_default: false,
            context_limit: None,
            response_reserve: None,
            deadline_secs: 30,
            max_attempts: 1,
            retry_base_delay_secs: 1,
            retry_max_delay_secs: 1,
            cadence_timeout_secs: 0,
        };
        let tool_defs = ToolRegistry::new(ToolPolicy::minimum()).tool_definitions();
        AgentSession::new(model, ReasoningEffort::None, tool_defs, "system".to_owned())
    }

    #[test]
    fn worker_exits_when_the_prompt_sender_is_dropped() {
        // The quit teardown drops the prompt sender before the session handle so
        // the worker's recv() unblocks and the thread finishes before join(). If
        // the channel could never close, join() would hang forever and force
        // Ctrl-C. Dropping the sender here and then joining proves the channel
        // closing ends the worker, which is the invariant the fix relies on.
        let context = ContextManager::new(DEFAULT_CONTEXT_TOKENS, 6);
        let (handle, _rx, prompt_tx) = start(
            test_session(),
            NoopTransport,
            NoopExecutor,
            context,
            None,
            RetryPolicy::new(1, Duration::from_millis(1), Duration::from_millis(1)),
            1,
            RunLimits::default(),
            true,
        )
        .expect("start worker");
        drop(prompt_tx);

        // join() (inside SessionHandle::drop) must return promptly. Run it on a
        // helper thread and wait for that thread with a timeout: if the worker
        // ever hung, the helper would finish last and this assertion fails.
        let handle = handle;
        let (done_tx, done_rx) = mpsc::channel();
        thread::spawn(move || {
            drop(handle);
            let _ = done_tx.send(());
        });
        match done_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(()) | Err(RecvTimeoutError::Disconnected) => {}
            Err(RecvTimeoutError::Timeout) => {
                panic!("worker did not exit after the prompt channel closed: join hung")
            }
        }
    }

    struct PromptFailingRecorder;

    impl Recorder for PromptFailingRecorder {
        fn on_prompt(&mut self, _prompt: &str) -> Result<()> {
            Err(Error::Recording {
                reason: "injected prompt recording failure".into(),
            })
        }
        fn session_start(&mut self) -> Result<()> {
            Ok(())
        }
        fn request(&mut self, _request: &ModelRequest, _attempt: u32) -> Result<()> {
            Ok(())
        }
        fn turn_start(&mut self, _turn: &ModelTurn) -> Result<usize> {
            Ok(1)
        }
        fn turn_finish(
            &mut self,
            _turn: usize,
            _usage: &Option<ModelUsage>,
            _finish_reason: &str,
        ) -> Result<()> {
            Ok(())
        }
        fn tool_dispatch(&mut self, _turn: usize, _intent: &ToolIntent) -> Result<()> {
            Ok(())
        }
        fn tool_result(
            &mut self,
            _turn: usize,
            _call_id: &str,
            _tool: &str,
            _args: &serde_json::Value,
            _outcome: &ToolOutcome,
        ) -> Result<()> {
            Ok(())
        }
        fn session_finish(&mut self, _summary: &RunSummary) -> Result<()> {
            Ok(())
        }
    }

    #[test]
    fn worker_prompt_recording_failure_fails_before_any_turn() {
        let context = ContextManager::new(DEFAULT_CONTEXT_TOKENS, 6);
        let (handle, rx, prompt_tx) = start(
            test_session(),
            NoopTransport,
            NoopExecutor,
            context,
            Some(Box::new(PromptFailingRecorder)),
            RetryPolicy::new(1, Duration::from_millis(1), Duration::from_millis(1)),
            1,
            RunLimits::default(),
            true,
        )
        .expect("start worker");
        prompt_tx.send("fix the bug".into()).unwrap();
        let mut failed = None;
        while let Ok(event) = rx.recv() {
            if let Event::Failed(message) = &event {
                failed = Some(message.clone());
            }
        }
        assert!(
            failed
                .as_deref()
                .is_some_and(|message| message.contains("injected prompt recording failure")),
            "the recording failure surfaces as Failed: {failed:?}"
        );
        // The worker exited after the failure; the join must be prompt.
        let (done_tx, done_rx) = mpsc::channel();
        thread::spawn(move || {
            drop(handle);
            let _ = done_tx.send(());
        });
        assert!(
            done_rx.recv_timeout(Duration::from_secs(5)).is_ok(),
            "join hung after the prompt recording failure"
        );
    }

    #[test]
    fn worker_drop_joins_with_a_retained_prompt_sender() {
        let (handle, rx, prompt_tx) = start(
            test_session(),
            NoopTransport,
            NoopExecutor,
            ContextManager::new(DEFAULT_CONTEXT_TOKENS, 6),
            None,
            RetryPolicy::new(1, Duration::from_millis(1), Duration::from_millis(1)),
            1,
            RunLimits::default(),
            true,
        )
        .unwrap();
        let (done_tx, done_rx) = mpsc::channel();
        thread::spawn(move || {
            drop(handle);
            done_tx.send(()).unwrap();
        });
        done_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("join must not depend on closing the prompt sender");
        assert!(prompt_tx.send("after shutdown".into()).is_err());
        drop(rx);
    }

    struct FloodTransport(Arc<std::sync::atomic::AtomicUsize>);

    struct WaitingTransport {
        started: mpsc::Sender<()>,
        calls: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl ModelTransport for WaitingTransport {
        fn complete(&self, _: &ModelRequest, token: &CancellationToken) -> sav::Result<ModelTurn> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.started.send(()).unwrap();
            while !token.is_cancelled() {
                thread::sleep(Duration::from_millis(1));
            }
            Err(AgentError::ModelTransportCancelled)
        }

        fn stream(
            &self,
            request: &ModelRequest,
            token: &CancellationToken,
            _: &mut dyn FnMut(ModelStreamEvent) -> sav::Result<()>,
        ) -> sav::Result<ModelTurn> {
            self.complete(request, token)
        }

        fn deadline(&self) -> Duration {
            Duration::from_secs(60)
        }
    }

    #[test]
    fn shutdown_cancels_active_provider_without_starting_queued_prompts() {
        let (started, ready) = mpsc::channel();
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (handle, rx, prompt_tx) = start(
            test_session(),
            WaitingTransport {
                started,
                calls: calls.clone(),
            },
            NoopExecutor,
            ContextManager::new(DEFAULT_CONTEXT_TOKENS, 6),
            None,
            RetryPolicy::new(1, Duration::from_millis(1), Duration::from_millis(1)),
            1,
            RunLimits::default(),
            true,
        )
        .unwrap();
        prompt_tx.send("active".into()).unwrap();
        ready.recv_timeout(Duration::from_secs(1)).unwrap();
        prompt_tx.send("must not start".into()).unwrap();
        let started = std::time::Instant::now();
        handle.shutdown();
        drop(handle);
        assert!(started.elapsed() < Duration::from_secs(1));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(prompt_tx.send("after shutdown".into()).is_err());
        drop(rx);
    }

    impl ModelTransport for FloodTransport {
        fn complete(&self, _: &ModelRequest, _: &CancellationToken) -> sav::Result<ModelTurn> {
            Err(AgentError::ModelTransportCancelled)
        }
        fn stream(
            &self,
            _: &ModelRequest,
            _: &CancellationToken,
            emit: &mut dyn FnMut(ModelStreamEvent) -> sav::Result<()>,
        ) -> sav::Result<ModelTurn> {
            for index in 1..=1000 {
                self.0.store(index, Ordering::SeqCst);
                emit(ModelStreamEvent::TextDelta(format!("provisional{index} ")))?;
            }
            Err(AgentError::ModelTransportCancelled)
        }
        fn deadline(&self) -> Duration {
            Duration::from_secs(30)
        }
    }

    #[test]
    fn worker_drop_joins_when_the_event_queue_is_full() {
        let attempted = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (handle, rx, prompt_tx) = start(
            test_session(),
            FloodTransport(Arc::clone(&attempted)),
            NoopExecutor,
            ContextManager::new(DEFAULT_CONTEXT_TOKENS, 6),
            None,
            RetryPolicy::new(1, Duration::from_millis(1), Duration::from_millis(1)),
            1,
            RunLimits::default(),
            true,
        )
        .unwrap();
        prompt_tx.send("flood".into()).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while attempted.load(Ordering::SeqCst) < 127 && std::time::Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(
            attempted.load(Ordering::SeqCst) >= 127,
            "fill the 128-slot queue before teardown"
        );
        let (done_tx, done_rx) = mpsc::channel();
        thread::spawn(move || {
            drop(handle);
            done_tx.send(()).unwrap();
        });
        done_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("backpressure must not prevent join");
        drop((rx, prompt_tx));
    }

    struct GuidedTransport {
        started: mpsc::Sender<()>,
        calls: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl ModelTransport for GuidedTransport {
        fn complete(&self, _: &ModelRequest, _: &CancellationToken) -> sav::Result<ModelTurn> {
            unreachable!()
        }

        fn stream(
            &self,
            request: &ModelRequest,
            token: &CancellationToken,
            _: &mut dyn FnMut(ModelStreamEvent) -> sav::Result<()>,
        ) -> sav::Result<ModelTurn> {
            if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
                self.started.send(()).unwrap();
                while !token.is_cancelled() {
                    thread::sleep(Duration::from_millis(1));
                }
                return Err(AgentError::ModelTransportCancelled);
            }
            assert!(
                request
                    .messages
                    .contains(&sav::ModelMessage::User("original objective".into()))
            );
            assert!(
                request
                    .messages
                    .contains(&sav::ModelMessage::User("additional guidance".into()))
            );
            Ok(ModelTurn {
                text: "guided completion".into(),
                reasoning: None,
                tool_intents: vec![],
                finish_reason: sav::FinishReason::Stop,
                provider: sav::LocalModelProvider::LlamaServer,
                model: "test".into(),
                response_id: None,
                provider_request_id: None,
                timings: None,
                usage: None,
            })
        }

        fn deadline(&self) -> Duration {
            Duration::from_secs(5)
        }
    }

    #[test]
    fn real_submission_path_interrupts_active_generation_instead_of_queuing_a_task() {
        let (started, ready) = mpsc::channel();
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (handle, receiver, prompts) = start(
            test_session(),
            GuidedTransport {
                started,
                calls: calls.clone(),
            },
            NoopExecutor,
            ContextManager::new(DEFAULT_CONTEXT_TOKENS, 6),
            None,
            RetryPolicy::new(3, Duration::from_millis(1), Duration::from_millis(1)),
            5,
            RunLimits::default(),
            true,
        )
        .unwrap();
        assert_eq!(
            prompts.send("original objective".into()).unwrap().kind,
            crate::SubmissionKind::Task
        );
        ready.recv_timeout(Duration::from_secs(1)).unwrap();
        let guidance = prompts.send("additional guidance".into()).unwrap();
        assert_eq!(guidance.kind, crate::SubmissionKind::Guidance);
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let mut states = Vec::new();
        loop {
            let event = receiver
                .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
                .unwrap();
            match event {
                Event::Control(notice) => {
                    assert_eq!(notice.id, guidance.id);
                    states.push(notice.state);
                }
                Event::Finished { message } => {
                    assert_eq!(message, "guided completion");
                    break;
                }
                Event::Failed(message) => panic!("{message}"),
                _ => {}
            }
        }
        assert_eq!(
            states,
            vec![
                crate::GuidanceState::Accepted,
                crate::GuidanceState::Claimed,
                crate::GuidanceState::Delivered
            ]
        );
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert!(!handle.controls().is_active());
        assert!(prompts.steer("not a replacement task".into()).is_err());
        assert_eq!(handle.controls().next_task().unwrap(), None);
        assert!(
            receiver.recv_timeout(Duration::from_millis(30)).is_err(),
            "guidance must never silently start a replacement task"
        );
        handle.shutdown();
    }

    #[test]
    fn host_prompt_does_not_claim_sandbox_confinement() {
        let prompt = host_system_prompt("/workspace", std::path::Path::new("/tmp/project"));
        assert!(prompt.contains("HOST UNCONFINED") && prompt.contains("/tmp/project"));
        assert!(prompt.contains("NOT Kvist's protected task broker"));
        assert!(!prompt.contains("running inside a sandbox"));
    }

    #[test]
    fn sandbox_instructions_recover_without_blanket_source_or_manifest_blockers() {
        let prompt = system_prompt("/workspace");
        assert!(prompt.contains("next_scan`/`scan_offset"));
        assert!(prompt.contains("file_pattern"));
        assert!(prompt.contains("Continue safe independent work"));
        assert!(prompt.contains("user-requested manifest edits"));
        assert!(prompt.contains("skott --vendor --cwd DIR"));
        assert!(prompt.contains("may create/update the writable project lock"));
        assert!(prompt.contains("without restart"));
        assert!(prompt.contains("preconditions are optional"));
        assert!(!prompt.contains("Continuation rejects changed files"));
        assert!(!prompt.contains("DO NOT** manually modify dependency manifests"));
    }

    /// A transport whose first turn proposes a tool (a `ToolCalls` finish) and
    /// whose later turns complete. Pairs with [`FailingExecutor`] so the first
    /// run ends in a `Failed` stop the worker can continue.
    struct ContinuingTransport {
        calls: Arc<std::sync::atomic::AtomicUsize>,
        /// Records every user message the model is asked to work on, in order.
        prompts: Arc<std::sync::Mutex<Vec<String>>>,
    }

    impl ModelTransport for ContinuingTransport {
        fn complete(&self, _: &ModelRequest, _: &CancellationToken) -> sav::Result<ModelTurn> {
            unreachable!()
        }

        fn stream(
            &self,
            request: &ModelRequest,
            _: &CancellationToken,
            _: &mut dyn FnMut(ModelStreamEvent) -> sav::Result<()>,
        ) -> sav::Result<ModelTurn> {
            let call = self.calls.fetch_add(1, Ordering::SeqCst);
            // Record only the most recent user message: the one this turn is
            // responding to. The session appends the continuation prompt after
            // the failed first turn, so the second turn's last user message is
            // the continuation itself.
            {
                let last_user = request
                    .messages
                    .iter()
                    .rev()
                    .find_map(|message| match message {
                        sav::ModelMessage::User(text) => Some(text.clone()),
                        _ => None,
                    });
                if let Some(text) = last_user {
                    self.prompts.lock().unwrap().push(text);
                }
            }
            if call == 0 {
                // First turn: the model proposes a tool to run.
                Ok(ModelTurn {
                    text: String::new(),
                    reasoning: None,
                    tool_intents: vec![ToolIntent {
                        id: "call-1".into(),
                        provider_id: None,
                        name: "exec".into(),
                        arguments: serde_json::json!({}),
                    }],
                    finish_reason: sav::FinishReason::ToolCalls,
                    provider: sav::LocalModelProvider::LlamaServer,
                    model: "test".into(),
                    response_id: None,
                    provider_request_id: None,
                    timings: None,
                    usage: None,
                })
            } else {
                // A continuation turn: the model finishes the task.
                Ok(ModelTurn {
                    text: "task complete".into(),
                    reasoning: None,
                    tool_intents: vec![],
                    finish_reason: sav::FinishReason::Stop,
                    provider: sav::LocalModelProvider::LlamaServer,
                    model: "test".into(),
                    response_id: None,
                    provider_request_id: None,
                    timings: None,
                    usage: None,
                })
            }
        }

        fn deadline(&self) -> Duration {
            Duration::from_secs(5)
        }
    }

    /// An executor that fails every tool dispatch with a sandbox error. A failed
    /// dispatch ends the run in a `Failed` stop (the agent gave up), which is the
    /// condition the worker's automatic continuation must recover from.
    struct FailingExecutor;

    impl ToolExecutor for FailingExecutor {
        fn execute(
            &self,
            _intent: &ToolIntent,
            _cancellation: &CancellationToken,
        ) -> Result<ToolOutcome> {
            Err(Error::SandboxExec {
                tool: Some("exec".into()),
                reason: "the tool failed".into(),
            })
        }
    }

    /// When auto-continuation is enabled, a run that ends in a `Failed` stop
    /// (the agent's tool failed and it returned control without finishing) is
    /// resubmitted with a focused continuation prompt, and the session proceeds
    /// to a real completion.
    #[test]
    fn worker_continues_an_unfinished_run_until_it_completes() {
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let prompts = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (handle, receiver, prompts_tx) = start(
            test_session(),
            ContinuingTransport {
                calls: calls.clone(),
                prompts: prompts.clone(),
            },
            FailingExecutor,
            ContextManager::new(DEFAULT_CONTEXT_TOKENS, 6),
            None,
            RetryPolicy::new(1, Duration::from_millis(1), Duration::from_millis(1)),
            5,
            RunLimits::default(),
            true,
        )
        .unwrap();
        prompts_tx.send("original objective".into()).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let mut saw_failure = false;
        let mut saw_continuation_note = false;
        loop {
            let event = receiver
                .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
                .unwrap();
            match event {
                Event::Failed(_) => {
                    saw_failure = true;
                }
                Event::Note(text) => {
                    assert!(
                        text.contains("continued the task"),
                        "continuation notice names the action: {text}"
                    );
                    saw_continuation_note = true;
                }
                Event::Finished { message } => {
                    assert_eq!(message, "task complete");
                    break;
                }
                _ => {}
            }
        }
        // Two model turns: the failed first, then the continuation.
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert!(saw_failure && saw_continuation_note);
        // The continuation prompt is constructive and bounded.
        let recorded = prompts.lock().unwrap();
        assert_eq!(recorded[0], "original objective");
        assert!(
            recorded[1].starts_with("The task is not finished yet."),
            "continuation prompt explains the situation: {}",
            recorded[1]
        );
        assert!(
            recorded[1].contains("Failed"),
            "continuation names the stop: {}",
            recorded[1]
        );
        assert!(
            recorded[1].contains("1/5"),
            "continuation is bounded: {}",
            recorded[1]
        );
        assert!(
            recorded[1].contains("complete") && recorded[1].contains("blocked"),
            "continuation names the accepted outcomes: {}",
            recorded[1]
        );
        drop(recorded);
        handle.shutdown();
    }

    /// When auto-continuation is disabled, a run that ends in a `Failed` stop is
    /// surfaced and the model is not asked to continue. Kvist relies on this to
    /// apply its own task-aware continuation policy.
    #[test]
    fn worker_surfaces_an_unfinished_run_when_continuation_is_disabled() {
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let prompts = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (handle, receiver, prompts_tx) = start(
            test_session(),
            ContinuingTransport {
                calls: calls.clone(),
                prompts: prompts.clone(),
            },
            FailingExecutor,
            ContextManager::new(DEFAULT_CONTEXT_TOKENS, 6),
            None,
            RetryPolicy::new(1, Duration::from_millis(1), Duration::from_millis(1)),
            5,
            RunLimits::default(),
            false,
        )
        .unwrap();
        prompts_tx.send("original objective".into()).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            let event = receiver
                .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
                .unwrap();
            match event {
                Event::Failed(_) => break,
                Event::Finished { .. } => panic!("a disabled session must not auto-continue"),
                _ => {}
            }
        }
        // Exactly one model turn: the failed first, never a continuation.
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let recorded = prompts.lock().unwrap();
        assert_eq!(*recorded, vec!["original objective".to_string()]);
        drop(recorded);
        handle.shutdown();
    }

    #[test]
    fn worker_stops_after_model_retry_budget_and_accepts_a_new_prompt() {
        struct RecoversAfterFailure(Arc<std::sync::atomic::AtomicUsize>);

        impl ModelTransport for RecoversAfterFailure {
            fn complete(
                &self,
                request: &ModelRequest,
                cancellation: &CancellationToken,
            ) -> sav::Result<ModelTurn> {
                self.stream(request, cancellation, &mut |_| Ok(()))
            }

            fn stream(
                &self,
                request: &ModelRequest,
                _: &CancellationToken,
                _: &mut dyn FnMut(ModelStreamEvent) -> sav::Result<()>,
            ) -> sav::Result<ModelTurn> {
                if self.0.fetch_add(1, Ordering::SeqCst) < 3 {
                    return Err(sav::Error::ModelTransportIo {
                        operation: "connecting to local provider",
                        source: std::io::ErrorKind::ConnectionRefused.into(),
                    });
                }
                let Some(sav::ModelMessage::User(text)) = request.messages.last() else {
                    panic!("expected user prompt");
                };
                Ok(ModelTurn {
                    text: text.clone(),
                    reasoning: None,
                    tool_intents: vec![],
                    finish_reason: sav::FinishReason::Stop,
                    provider: sav::LocalModelProvider::LlamaServer,
                    model: "test".into(),
                    response_id: None,
                    provider_request_id: None,
                    timings: None,
                    usage: None,
                })
            }

            fn deadline(&self) -> Duration {
                Duration::from_secs(5)
            }
        }

        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (handle, events, prompts) = start(
            test_session(),
            RecoversAfterFailure(calls.clone()),
            FailingExecutor,
            ContextManager::new(DEFAULT_CONTEXT_TOKENS, 6),
            None,
            RetryPolicy::new(3, Duration::from_millis(1), Duration::from_millis(1)),
            5,
            RunLimits::default(),
            true,
        )
        .unwrap();
        prompts.send("first objective".into()).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let next_event = || {
            events
                .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
                .unwrap()
        };
        let mut retries = 0;
        loop {
            match next_event() {
                Event::Note(note) if note.contains("retrying") => retries += 1,
                Event::Failed(error) => {
                    assert!(error.contains("connecting to local provider"), "{error}");
                    break;
                }
                Event::Finished { message } => panic!("unexpected answer: {message}"),
                _ => {}
            }
        }
        assert_eq!(retries, 2);
        prompts.send("new objective".into()).unwrap();
        loop {
            match next_event() {
                Event::Note(note) => assert!(!note.contains("continued the task"), "{note}"),
                Event::Failed(error) => panic!("new prompt failed: {error}"),
                Event::Finished { message } => {
                    assert_eq!(message, "new objective");
                    break;
                }
                _ => {}
            }
        }
        assert_eq!(calls.load(Ordering::SeqCst), 4);
        handle.shutdown();
    }

    #[test]
    fn both_execution_scopes_permit_markdown_results() {
        for prompt in [
            system_prompt("/workspace"),
            host_system_prompt("/workspace", std::path::Path::new("/tmp/project")),
        ] {
            for feature in [
                "Markdown",
                "tables",
                "lists",
                "links",
                "references",
                "code fences",
            ] {
                assert!(prompt.contains(feature), "missing {feature}: {prompt}");
            }
        }
    }
}
