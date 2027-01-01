//! Embedded Skott agent session for Kvist.
//!
//! Kvist embeds Skott as a library and drives its agent loop through
//! [`skott::start_session`]. The session worker runs on its own thread and
//! streams [`Event`]s over a bounded channel that Kvist pumps on its UI
//! thread. Kvist renders two views of the same live session:
//!
//! - The **Skott view** ([`ActivePane::Skott`]): a detailed, live progress
//!   feed of every event — turns, attempts, tool calls, results, reasoning,
//!   and notices.
//! - The **Kvist view** ([`ActivePane::Kvist`]): a compact metrics summary
//!   plus the final result.
//!
//! The user switches views with Ctrl+PageUp (Kvist) / Ctrl+PageDown (Skott),
//! or Alt+Left / Alt+Right while a session is active. Skott remains a
//! standalone application; Kvist depends on it for all agent interactions.
//!
//! Kvist's completion policy ([`continuation_decision`]) refuses to treat a
//! run as complete until the agent is finished, blocked for a good reason, or
//! awaiting a human decision. Any other stop — the model returning control
//! without finishing, or a transient failure — is a continuation: Kvist
//! resubmits a focused prompt through Skott to ensure the task keeps making
//! progress.

use std::sync::mpsc;
use std::time::Instant;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use sav::ReasoningEffort;

use skott::{
    BlockBuffer, PromptSender, SessionHandle,
    config::{Config, Model},
    executor::SandboxExecutor,
    session::{AgentSession, Event, Recorder, RunLimits, StopReason, TokenAccounting},
    start_session, system_prompt,
    toolchain::HostProbe,
    tools::ToolRegistry,
    tui::app::App as SkottApp,
};

use crate::{KvistError, Result};

/// The active view in the split-pane layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ActivePane {
    /// The Kvist shell: compact metrics and the final result.
    #[default]
    Kvist,
    /// The Skott agent view: the detailed, live progress feed.
    Skott,
    /// Both views side by side (when the terminal is wide enough).
    Both,
}

impl ActivePane {
    pub(crate) fn for_key(self, key: KeyEvent) -> Option<Self> {
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            KeyCode::F(3) => Some(self.next()),
            KeyCode::Tab if control => Some(self.next()),
            KeyCode::F(4) => Some(Self::Kvist),
            KeyCode::PageUp if control => Some(Self::Kvist),
            KeyCode::Left if alt => Some(Self::Kvist),
            KeyCode::F(5) => Some(Self::Skott),
            KeyCode::PageDown if control => Some(Self::Skott),
            KeyCode::Right if alt => Some(Self::Skott),
            _ => None,
        }
    }

    fn next(self) -> Self {
        match self {
            Self::Kvist => Self::Skott,
            Self::Skott => Self::Both,
            Self::Both => Self::Kvist,
        }
    }
}
/// Kvist's completion policy for one agent run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContinuationDecision {
    /// The agent finished the task; Kvist may mark it completed.
    Finished,
    /// The agent is blocked for a good reason or needs a human decision; Kvist
    /// may mark it blocked or awaiting-decision.
    Blocked,
    /// The agent returned control without finishing and without a legitimate
    /// block; Kvist resubmits a continuation prompt through Skott.
    Continue,
}

/// Maps a Skott [`StopReason`] to Kvist's completion policy.
///
/// Only three terminal states are acceptable: the task is finished
/// ([`StopReason::Completed`]), the agent is blocked for a good reason or
/// awaiting a decision (cancellation, a budget limit, a stall, or exhausted
/// recovery guidance), or — for every other stop — Kvist ensures continued
/// progress by continuing the run.
pub fn continuation_decision(stop_reason: StopReason) -> ContinuationDecision {
    match stop_reason {
        StopReason::Completed => ContinuationDecision::Finished,
        StopReason::Cancelled
        | StopReason::Stalled
        | StopReason::ModelFailed
        | StopReason::GuidanceRequired
        | StopReason::Limit(_) => ContinuationDecision::Blocked,
        StopReason::NoWork | StopReason::Failed => ContinuationDecision::Continue,
    }
}

/// Live metrics from the Skott session, derived from its event stream.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SkottMetrics {
    /// Model turns begun.
    pub turns: u32,
    /// Tool calls proposed by the model.
    pub tools_executed: u32,
    /// Cumulative input tokens (provider-reported or estimated).
    pub input_tokens: u64,
    /// Cumulative output tokens.
    pub output_tokens: u64,
    /// Tokens the model currently holds in context.
    pub context_tokens: usize,
    /// The model context limit, in tokens.
    pub context_limit: usize,
    /// Successful context reductions (compactions).
    pub compactions: u64,
    /// Live output tokens per observed decode second.
    pub generation_tokens_per_sec: f64,
    /// Average output tokens per decode second.
    pub average_tokens_per_sec: f64,
    /// Cumulative provider tokens observed across the session.
    pub total_tokens: u64,
    /// Wall-clock seconds since the run started.
    pub elapsed_secs: f64,
}

impl SkottMetrics {
    /// A one-line summary for the compact Kvist view.
    pub fn summary_line(&self) -> String {
        format!(
            "turns {} · tools {} · tokens {}/{} (context {}/{}) · {} compactions · {elapsed:.1}s",
            self.turns,
            self.tools_executed,
            self.input_tokens,
            self.output_tokens,
            self.context_tokens,
            self.context_limit,
            self.compactions,
            elapsed = self.elapsed_secs,
        )
    }
}

/// A bounded, human-readable log of Skott events for the detailed view.
///
/// Reasoning and answer text are buffered through the same [`BlockBuffer`] the
/// stand-alone Skott TUI uses, so both variants accumulate streamed fragments
/// and flush only complete blocks (paragraphs or closed fences). The
/// incomplete remainder stays buffered until a non-streaming event — a real
/// state change — flushes it, so a pump that observes only reasoning never
/// fragments it into word-by-word lines.
#[derive(Debug, Clone, Default)]
pub struct SkottEventLog {
    lines: Vec<String>,
    /// Buffered reasoning text, accumulated until a non-reasoning event or
    /// session end triggers a flush of the incomplete remainder.
    pending_reasoning: BlockBuffer,
    /// Buffered answer text, accumulated the same way as reasoning.
    pending_text: BlockBuffer,
}

/// The maximum retained detailed-view lines; older lines are dropped.
const MAX_LOG_LINES: usize = 4000;

impl SkottEventLog {
    /// Appends one event line, keeping the log bounded.
    pub fn push(&mut self, line: String) {
        if line.is_empty() {
            return;
        }
        self.lines.push(line);
        if self.lines.len() > MAX_LOG_LINES {
            let excess = self.lines.len() - MAX_LOG_LINES;
            self.lines.drain(..excess);
        }
    }

    /// The retained event lines, oldest first.
    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    /// Whether any events have been observed.
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// Appends a streamed reasoning fragment, flushing any completed blocks
    /// (paragraphs or closed fences) immediately. The incomplete remainder
    /// stays buffered so a pump that observes only reasoning never fragments
    /// it into word-by-word lines.
    pub fn push_reasoning(&mut self, text: &str) {
        self.pending_reasoning.push(text);
        for block in self.pending_reasoning.flush_completed() {
            self.push(block);
        }
    }

    /// Appends a streamed answer-text fragment, flushing any completed blocks
    /// immediately. The incomplete remainder stays buffered until a
    /// non-streaming event flushes it.
    pub fn push_text(&mut self, text: &str) {
        self.pending_text.push(text);
        for block in self.pending_text.flush_completed() {
            self.push(block);
        }
    }

    /// Flushes any buffered reasoning text as a single paragraph.
    /// Call this before rendering or when a non-reasoning event arrives.
    pub fn flush_reasoning(&mut self) {
        if let Some(block) = self.pending_reasoning.flush_all() {
            let trimmed = block.trim();
            if !trimmed.is_empty() {
                self.push(trimmed.to_owned());
            }
        }
    }

    /// Flushes any buffered answer text as a single paragraph.
    pub fn flush_text(&mut self) {
        if let Some(block) = self.pending_text.flush_all() {
            let trimmed = block.trim();
            if !trimmed.is_empty() {
                self.push(trimmed.to_owned());
            }
        }
    }

    /// Flushes both buffered reasoning and answer text. Called on any
    /// non-streaming event (a real state change) so nothing is lost, matching
    /// the stand-alone Skott TUI's `flush_pending`.
    pub fn flush_pending(&mut self) {
        self.flush_reasoning();
        self.flush_text();
    }
}

/// The result of a Skott session, reconstructed from its event stream.
#[derive(Debug, Clone, Default)]
pub struct SkottResult {
    /// The final answer text, when the loop produced one.
    pub answer: Option<String>,
    /// The observed stopping cause, when the prompt loop exited.
    pub stop_reason: Option<StopReason>,
    /// A terminal failure diagnostic, if the prompt did not complete.
    pub failure: Option<String>,
    /// Whether the prompt loop has returned control to the caller.
    pub finished: bool,
}

impl SkottResult {
    /// Kvist's completion policy for this result, once the loop has exited.
    pub fn decision(&self) -> Option<ContinuationDecision> {
        self.stop_reason.map(continuation_decision)
    }
}

/// Renders one Skott event as a bounded, human-readable progress line.
fn describe_event(event: &Event) -> String {
    match event {
        Event::Control(notice) => {
            format!("control: guidance #{} {:?}", notice.id.0, notice.state)
        }
        Event::TurnStart { model } => format!("turn started ({model})"),
        Event::AttemptStart { attempt } => format!("attempt {attempt}"),
        Event::Reasoning(text) => format!("reasoning: {}", truncate(text, 200)),
        Event::Text(text) => truncate(text, 400),
        Event::ToolCall {
            description, name, ..
        } => format!("tool call: {name} — {description}"),
        Event::ToolResult {
            description,
            name,
            failed,
        } => format!(
            "tool result: {name} — {description} ({})",
            if *failed { "failed" } else { "ok" }
        ),
        Event::ToolFailure {
            description, name, ..
        } => format!("tool failure: {name} — {description}"),
        Event::Finished { message } => format!("finished: {}", truncate(message, 400)),
        Event::PromptEnd {
            exhausted,
            cancelled,
            reason,
        } => format!(
            "prompt ended (reason: {:?}, exhausted: {exhausted}, cancelled: {cancelled})",
            reason
        ),
        Event::Failed(message) => format!("failed: {}", truncate(message, 400)),
        Event::Note(text) => format!("note: {}", truncate(text, 200)),
        Event::MessageRecorded { sequence, kind } => {
            format!("session log #{sequence} ({kind}) recorded")
        }
        Event::Progress {
            input_tokens,
            output_tokens,
            context_tokens,
            context_limit,
            compactions,
            elapsed_secs,
            ..
        } => format!(
            "progress: {input_tokens} in / {output_tokens} out · context {context_tokens}/{context_limit} · {compactions} compactions · {elapsed_secs:.1}s"
        ),
    }
}

/// Bounds a progress fragment to `max` characters, marking truncation.
fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_owned()
    } else {
        let truncated: String = text.chars().take(max).collect();
        format!("{truncated}…")
    }
}

/// Converts a Skott error into Kvist's session-launch error.
fn skott_error(error: skott::Error) -> KvistError {
    KvistError::SkottLaunchFailed {
        reason: error.describe(),
    }
}

#[derive(Default)]
struct PromptTotals {
    input: u64,
    output: u64,
    total: u64,
    rollovers: u64,
    decode_seconds: f64,
    elapsed: f64,
    accounting: Option<TokenAccounting>,
}

/// Embedded Skott session within Kvist.
///
/// Owns the Skott session lifecycle (worker thread, event channel, and prompt
/// sender) and the Kvist-side projections of its progress: live metrics, the
/// Skott App state (for rich rendering), a plain-text event log (for tests and
/// the compact view), and the reconstructed result. Kvist pumps the session on
/// its UI thread and renders either the detailed Skott view or the compact
/// Kvist view.
pub struct EmbeddedSkott {
    handle: Option<SessionHandle>,
    receiver: Option<mpsc::Receiver<Event>>,
    prompts: Option<PromptSender>,
    metrics: SkottMetrics,
    prior_prompts: PromptTotals,
    current_totals: PromptTotals,
    /// Skott's own App state, used for rich rendering of the detailed view.
    pub app: SkottApp,
    /// Plain-text event log, retained for tests and the compact view.
    log: SkottEventLog,
    result: SkottResult,
    active_pane: ActivePane,
    model_id: Option<String>,
    started: Option<Instant>,
    pending_tasks: usize,
    pub(crate) retained_session: Option<String>,
    effort: ReasoningEffort,
}

impl Default for EmbeddedSkott {
    fn default() -> Self {
        Self::new()
    }
}

impl EmbeddedSkott {
    /// Creates an idle embedded Skott with no active session.
    pub fn new() -> Self {
        let mut app = SkottApp::new(
            &[],
            None,
            sav::ReasoningEffort::Medium,
            None,
            80,
            24,
            skott::tui::Theme::dark(),
        );
        // The embedded Skott never touches the real per-user settings store
        // silently; the embedding host persists explicitly when it wants to.
        app.settings_path = None;
        Self {
            handle: None,
            receiver: None,
            prompts: None,
            metrics: SkottMetrics::default(),
            prior_prompts: PromptTotals::default(),
            current_totals: PromptTotals::default(),
            app,
            log: SkottEventLog::default(),
            result: SkottResult::default(),
            active_pane: ActivePane::Kvist,
            model_id: None,
            started: None,
            pending_tasks: 0,
            retained_session: None,
            effort: ReasoningEffort::Medium,
        }
    }

    /// Starts a Skott agent session for `model` using `config`.
    ///
    /// Builds the sandbox tool registry, executor, model transport, context
    /// window, and conversation, then launches the Skott worker through
    /// [`skott::start_session`]. The returned instance owns the live session
    /// and opens on the detailed Skott view. `recorder` optionally captures a
    /// durable session record; pass `None` for the default private recorder.
    pub fn start(
        config: Config,
        model: &Model,
        effort: ReasoningEffort,
        max_turns: Option<u32>,
        limits: RunLimits,
        recorder: Option<Box<dyn Recorder>>,
    ) -> Result<Self> {
        Self::start_inner(config, model, effort, max_turns, limits, recorder, None)
    }

    pub(crate) fn start_for_prompt(
        config: Config,
        model: &Model,
        effort: ReasoningEffort,
        prompt: &str,
    ) -> Result<Self> {
        Self::start_inner(
            config,
            model,
            effort,
            None,
            RunLimits::default(),
            None,
            Some(prompt),
        )
    }

    fn start_inner(
        config: Config,
        model: &Model,
        effort: ReasoningEffort,
        max_turns: Option<u32>,
        limits: RunLimits,
        recorder: Option<Box<dyn Recorder>>,
        first_prompt: Option<&str>,
    ) -> Result<Self> {
        let workdir = config.working_directory.clone();
        let registry = ToolRegistry::resolve_for_workspace(
            config.tool_policy.clone(),
            &config.tool_profiles,
            &HostProbe,
            None,
            &workdir,
        )
        .map_err(skott_error)?;
        let tool_defs = registry.tool_definitions();
        let executor = SandboxExecutor::new(registry, config.sandbox.clone(), workdir);
        let budgets = model
            .resolve_budgets(None, None, limits)
            .map_err(skott_error)?;
        let transport = model.transport().map_err(skott_error)?;
        let retry = model.retry_policy();
        let session = AgentSession::new(
            model.clone(),
            effort,
            tool_defs,
            system_prompt(&config.tool_policy.write_root),
        );
        let context = budgets.context();
        let mut session_id = None;
        let recorder = match recorder {
            Some(recorder) => Some(recorder),
            None => {
                let mut transcript =
                    skott::session_transcript::SessionTranscript::open_private_workspace(
                        &config.working_directory,
                        &model.id,
                    )
                    .map_err(skott_error)?
                    .with_metadata(skott::session_log::SessionMetadata {
                        execution_scope: skott::session_log::ExecutionScope::SandboxedWorkspace,
                        working_directory: config.working_directory.clone(),
                        write_root: config.tool_policy.write_root.clone(),
                        policy_identity: config.tool_policy.identity(),
                        context_limit: budgets.context_limit,
                        context_source: budgets.context_source.into(),
                        response_reserve: budgets.limits.response_reserve,
                        response_source: budgets.response_source.into(),
                        max_run_tokens: limits.max_tokens,
                        max_run_secs: limits.wall_time.map(|time| time.as_secs()),
                    });
                if let Some(prompt) = first_prompt {
                    transcript
                        .annotate_prompt(prompt)
                        .map_err(|source| KvistError::Io {
                            operation: "name the native Skott session record",
                            path: transcript.journal_path().to_owned(),
                            source,
                        })?;
                    session_id = Some(transcript.session_id().to_owned());
                }
                Some(Box::new(transcript) as Box<dyn Recorder>)
            }
        };
        let (handle, receiver, prompts) = start_session(
            session,
            transport,
            executor,
            context,
            recorder,
            retry,
            max_turns,
            budgets.limits,
            true,
        )
        .map_err(skott_error)?;
        let mut app = SkottApp::new(
            std::slice::from_ref(&model.id),
            Some(&model.id),
            effort,
            None,
            80,
            24,
            skott::tui::Theme::dark(),
        );
        // The embedded Skott never touches the real per-user settings store
        // silently; the embedding host persists explicitly when it wants to.
        app.settings_path = None;
        Ok(Self {
            handle: Some(handle),
            receiver: Some(receiver),
            prompts: Some(prompts),
            metrics: SkottMetrics::default(),
            prior_prompts: PromptTotals::default(),
            current_totals: PromptTotals::default(),
            app,
            log: SkottEventLog::default(),
            result: SkottResult::default(),
            active_pane: ActivePane::Skott,
            model_id: Some(model.id.clone()),
            started: Some(Instant::now()),
            pending_tasks: 0,
            retained_session: session_id,
            effort,
        })
    }

    /// Drains pending Skott events, updating metrics, the detailed log, and the
    /// result. Returns `true` when at least one event was observed.
    ///
    /// The pump never flushes buffered reasoning or answer text on its own: a
    /// pump that observes only streaming fragments must not fragment them into
    /// word-by-word lines. Flushing happens per event, exactly
    /// as the stand-alone Skott TUI does — completed blocks flush as they form,
    /// and the incomplete remainder flushes only on a non-streaming event (a
    /// real state change).
    pub fn pump(&mut self) -> bool {
        let Some(receiver) = &self.receiver else {
            return false;
        };
        // Collect before observing: `observe` mutably borrows `self`, so the
        // immutable borrow of `self.receiver` must end first.
        let events: Vec<Event> = receiver.try_iter().take(256).collect();
        let drained = events.len() < 256;
        let mut changed = false;
        for event in events {
            self.observe(event);
            changed = true;
        }
        // Drain first, then check: the worker sends a terminal event
        // (Finished/PromptEnd/Failed) strictly before it exits, so once the
        // worker thread is gone the terminal event has already been delivered
        // and `result.finished` is set. A dead worker with no terminal result
        // therefore means it died mid-run without a clean end (a panic in the
        // agent loop is the known cause). Surface it once so Kvist reports the
        // failure and tears the task down instead of hanging with the task
        // stuck in-progress and no explanation.
        if drained && !self.is_running() && !self.result.finished {
            self.log.flush_pending();
            self.observe(Event::Failed(
                "Kvist's agent session died unexpectedly while running the model (the \
                 agent worker thread terminated without a clean end; this is a Kvist \
                 failure, not a model answer). A backtrace, if any, was written to \
                 .kvist/logs/ (kvist-panic-*.log). Report this crash with that log so \
                 it can be fixed; the task can be resumed once Kvist is fixed."
                    .to_owned(),
            ));
            changed = true;
        }
        changed
    }

    /// Applies one event to the metrics, Skott App state, plain-text log, and
    /// result. Uses Skott's own `push_event` for rich rendering (reasoning
    /// blocks, markdown, tool decorations) and maintains a plain-text log for
    /// tests and the compact view.
    fn observe(&mut self, mut event: Event) {
        if let Event::Progress {
            token_accounting,
            input_tokens,
            output_tokens,
            total_tokens,
            telemetry,
            average_tokens_per_sec,
            elapsed_secs,
            ..
        } = &mut event
        {
            let prior = &self.prior_prompts;
            let decode_seconds = if *average_tokens_per_sec > 0.0 {
                *output_tokens as f64 / *average_tokens_per_sec
            } else {
                0.0
            };
            *input_tokens = prior.input.saturating_add(*input_tokens);
            *output_tokens = prior.output.saturating_add(*output_tokens);
            *total_tokens = prior.total.saturating_add(*total_tokens);
            telemetry.rollovers = prior.rollovers.saturating_add(telemetry.rollovers);
            *elapsed_secs += prior.elapsed;
            *token_accounting = match (prior.accounting, *token_accounting) {
                (Some(TokenAccounting::Unavailable), _) | (_, TokenAccounting::Unavailable) => {
                    TokenAccounting::Unavailable
                }
                (Some(TokenAccounting::Estimated), _) | (_, TokenAccounting::Estimated) => {
                    TokenAccounting::Estimated
                }
                _ => TokenAccounting::Provider,
            };
            let decode_seconds = prior.decode_seconds + decode_seconds;
            if prior.accounting.is_some() && decode_seconds > 0.0 {
                *average_tokens_per_sec = *output_tokens as f64 / decode_seconds;
            }
            self.current_totals = PromptTotals {
                input: *input_tokens,
                output: *output_tokens,
                total: *total_tokens,
                rollovers: telemetry.rollovers,
                decode_seconds,
                elapsed: *elapsed_secs,
                accounting: Some(*token_accounting),
            };
        }
        match &event {
            Event::Reasoning(text) => {
                self.log.push_reasoning(text);
            }
            Event::Text(text) => {
                self.log.flush_reasoning();
                self.log.push_text(text);
            }
            Event::Progress { .. } => {}
            _ => {
                self.log.flush_pending();
            }
        }
        match &event {
            Event::TurnStart { .. } => {
                self.metrics.turns = self.metrics.turns.saturating_add(1);
            }
            Event::ToolCall { .. } => {
                self.metrics.tools_executed = self.metrics.tools_executed.saturating_add(1);
            }
            Event::Progress {
                input_tokens,
                output_tokens,
                context_tokens,
                context_limit,
                compactions,
                generation_tokens_per_sec,
                average_tokens_per_sec,
                total_tokens,
                elapsed_secs,
                ..
            } => {
                self.metrics.input_tokens = *input_tokens;
                self.metrics.output_tokens = *output_tokens;
                self.metrics.context_tokens = *context_tokens;
                self.metrics.context_limit = *context_limit;
                self.metrics.compactions = *compactions;
                self.metrics.generation_tokens_per_sec = *generation_tokens_per_sec;
                self.metrics.average_tokens_per_sec = *average_tokens_per_sec;
                self.metrics.total_tokens = *total_tokens;
                self.metrics.elapsed_secs = *elapsed_secs;
                self.app.push_event(event);
                return;
            }
            // `Finished` and `PromptEnd` are mutually exclusive: the runtime
            // emits `Finished` when a run ends with an answer and `PromptEnd`
            // on every other loop exit. Both are terminal, so each sets the
            // stop reason; `Finished` is an unambiguous completion.
            Event::Finished { message } => {
                self.pending_tasks = self.pending_tasks.saturating_sub(1);
                self.result.answer = Some(message.clone());
                self.result.stop_reason = Some(StopReason::Completed);
                self.result.finished = true;
                self.log.push(format!("✓ {}", message));
                self.app.push_event(event);
                return;
            }
            Event::PromptEnd { reason, .. } => {
                self.pending_tasks = self.pending_tasks.saturating_sub(1);
                self.result.stop_reason = Some(*reason);
                self.result.finished = true;
            }
            Event::Failed(message) => {
                self.pending_tasks = self.pending_tasks.saturating_sub(1);
                self.result.failure = Some(message.clone());
                self.result.stop_reason = Some(StopReason::Failed);
                self.result.finished = true;
            }
            _ => {}
        }
        // Render the event's own progress line in the plain-text log.
        self.log.push(describe_event(&event));
        // Let Skott's own event handling do the rich rendering.
        self.app.push_event(event);
    }

    /// Submits a prompt to the running session.
    ///
    /// A new prompt starts a fresh result: the previous terminal state (answer,
    /// stop reason, failure) no longer applies, so the continuation policy must
    /// not re-fire on it. Session metrics accumulate across prompts.
    pub fn submit(&mut self, prompt: String) -> Result<()> {
        self.send_prompt(prompt, true)
    }

    pub(crate) fn send_prompt(&mut self, prompt: String, echo: bool) -> Result<()> {
        let prompts =
            self.prompts
                .as_ref()
                .ok_or_else(|| KvistError::SkottCommunicationFailed {
                    reason: "no active Skott session".into(),
                })?;
        let submission =
            prompts
                .send(prompt.clone())
                .map_err(|error| KvistError::SkottCommunicationFailed {
                    reason: error.describe(),
                })?;
        if submission.kind == skott::SubmissionKind::Task
            && self.current_totals.accounting.is_some()
        {
            self.prior_prompts = std::mem::take(&mut self.current_totals);
        }
        if submission.kind == skott::SubmissionKind::Task {
            self.pending_tasks = self.pending_tasks.saturating_add(1);
        }
        if echo {
            self.app.push_event(Event::Note("You:".to_string()));
            self.app.push_event(Event::Text(prompt));
        }
        self.result = SkottResult::default();
        Ok(())
    }

    pub(crate) fn is_busy(&self) -> bool {
        self.is_running() && self.pending_tasks != 0
    }

    pub(crate) fn effort(&self) -> ReasoningEffort {
        self.effort
    }

    /// Requests cancellation of the active turn; observed effects are retained.
    pub fn cancel(&mut self) {
        if let Some(handle) = &self.handle {
            handle.cancel();
        }
    }

    /// Shuts the session down permanently, including queued prompts.
    pub fn shutdown(&mut self) {
        if let Some(handle) = &self.handle {
            handle.shutdown();
        }
    }

    /// Handles keyboard events for pane switching.
    ///
    /// Returns `true` when the event was consumed (a pane switch). F3 cycles
    /// views; F4 selects Kvist metrics; F5 selects Skott detail. The older
    /// modifier shortcuts (Ctrl+Tab, Ctrl+PageUp/PageDown, Alt+Left/Right) are
    /// kept for backward compatibility but are unreliable on terminals that
    /// send the same sequence for Tab and Ctrl+Tab. Plain PageUp/PageDown,
    /// Left/Right and Home/End are never consumed here, so the Kvist
    /// transcript keeps its normal scrolling.
    pub fn handle_key(&mut self, key: KeyEvent) -> bool {
        if let Some(pane) = self.active_pane.for_key(key) {
            self.active_pane = pane;
            return true;
        }
        false
    }

    /// Sets the active pane directly.
    pub fn set_active_pane(&mut self, pane: ActivePane) {
        self.active_pane = pane;
    }

    /// The active view.
    pub fn active_pane(&self) -> ActivePane {
        self.active_pane
    }

    /// Live session metrics.
    pub fn metrics(&self) -> &SkottMetrics {
        &self.metrics
    }

    /// The detailed event log.
    pub fn event_log(&self) -> &SkottEventLog {
        &self.log
    }

    /// The Skott App state, for rendering the detailed view with Skott's
    /// own rich formatting (reasoning blocks, tool decorations, markdown).
    pub fn app(&self) -> &SkottApp {
        &self.app
    }

    /// Mutable access to the Skott App state, for tests and direct event injection.
    pub fn app_mut(&mut self) -> &mut SkottApp {
        &mut self.app
    }

    /// The reconstructed session result.
    pub fn result(&self) -> &SkottResult {
        &self.result
    }

    /// Whether a session is active.
    pub fn is_active(&self) -> bool {
        self.receiver.is_some()
    }

    /// Whether the Skott worker is still alive (including idle prompt waits).
    pub fn is_running(&self) -> bool {
        self.handle
            .as_ref()
            .is_some_and(|handle| handle.is_running())
    }

    /// The selected model id, when a session is active.
    pub fn model_id(&self) -> Option<&str> {
        self.model_id.as_deref()
    }

    /// Wall-clock duration since the session started, when active.
    pub fn elapsed(&self) -> Option<std::time::Duration> {
        self.started.map(|started| started.elapsed())
    }
}

impl Drop for EmbeddedSkott {
    fn drop(&mut self) {
        // A dropped Kvist session must not leave the Skott worker executing.
        if let Some(handle) = &self.handle {
            handle.shutdown();
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::time::Duration;

    use sav::{
        CancellationToken, FinishReason, LocalModelProvider, ModelRequest, ModelStreamEvent,
        ModelTransport, ModelTurn, ModelUsage, ToolIntent,
    };
    use skott::ToolOutcome;
    use skott::session::ToolExecutor;

    /// A deterministic transport that answers every turn with a fixed text and
    /// no tool intents, so a session completes in a single turn.
    #[derive(Default)]
    struct StubTransport {
        calls: Mutex<u32>,
        guidance_fixture: Option<mpsc::Sender<ModelRequest>>,
    }

    impl ModelTransport for StubTransport {
        fn complete(
            &self,
            _request: &ModelRequest,
            _cancellation: &CancellationToken,
        ) -> sav::Result<ModelTurn> {
            *self.calls.lock().unwrap() += 1;
            Ok(turn())
        }
        fn stream(
            &self,
            request: &ModelRequest,
            cancellation: &CancellationToken,
            on_event: &mut dyn FnMut(ModelStreamEvent) -> sav::Result<()>,
        ) -> sav::Result<ModelTurn> {
            let call = {
                let mut calls = self.calls.lock().unwrap();
                *calls += 1;
                *calls
            };
            if let Some(requests) = &self.guidance_fixture {
                requests.send(request.clone()).unwrap();
                if call == 1 {
                    while !cancellation.is_cancelled() {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    return Err(sav::Error::ModelTransportCancelled);
                }
            }
            on_event(ModelStreamEvent::TextDelta("done".into()))?;
            Ok(turn())
        }
        fn deadline(&self) -> Duration {
            Duration::from_secs(30)
        }
    }

    fn turn() -> ModelTurn {
        ModelTurn {
            text: "done".into(),
            reasoning: None,
            tool_intents: vec![],
            finish_reason: FinishReason::Stop,
            provider: LocalModelProvider::LlamaServer,
            model: "fixture".into(),
            response_id: None,
            provider_request_id: None,
            timings: None,
            usage: Some(ModelUsage {
                input_tokens: 10,
                output_tokens: 5,
                total_tokens: 15,
            }),
        }
    }

    /// A no-op executor; the stub transport proposes no tools, so it is never
    /// dispatched.
    struct StubExecutor;

    impl ToolExecutor for StubExecutor {
        fn execute(
            &self,
            _intent: &ToolIntent,
            _cancellation: &CancellationToken,
        ) -> skott::Result<ToolOutcome> {
            Ok(ToolOutcome::rejected_with(
                "stub executor: no tools expected",
            ))
        }
    }

    fn test_config() -> Config {
        let model = Model {
            id: "fixture".into(),
            provider: skott::ModelProvider::LlamaServer,
            base_url: "http://127.0.0.1:1".into(),
            model: "fixture".into(),
            is_default: true,
            context_limit: Some(4096),
            response_reserve: Some(512),
            deadline_secs: 30,
            max_attempts: 1,
            retry_base_delay_secs: 0,
            retry_max_delay_secs: 0,
            cadence_timeout_secs: 0,
        };
        Config::from_parts(
            PathBuf::from("."),
            skott::ModelProvider::LlamaServer,
            vec![model],
            skott::ToolPolicy::default(),
        )
        .expect("test config")
    }

    fn test_model(config: &Config) -> &Model {
        &config.models[0]
    }

    /// Starts a session with a stub transport by driving the same construction
    /// path as [`EmbeddedSkott::start`], but injecting the stub transport and
    /// executor in place of the real model transport and sandbox executor.
    /// Shared with the workspace view tests so they can drive a live embedded
    /// session without a model.
    pub(crate) fn start_stubbed() -> (EmbeddedSkott, PromptSender) {
        start_with_stub(StubTransport::default())
    }

    pub(crate) fn start_steerable_stub() -> (EmbeddedSkott, mpsc::Receiver<ModelRequest>) {
        let (sender, receiver) = mpsc::channel();
        let (skott, _) = start_with_stub(StubTransport {
            guidance_fixture: Some(sender),
            ..StubTransport::default()
        });
        (skott, receiver)
    }

    fn start_with_stub(transport: StubTransport) -> (EmbeddedSkott, PromptSender) {
        let config = test_config();
        let model = test_model(&config).clone();
        let budgets = model
            .resolve_budgets(None, None, RunLimits::default())
            .unwrap();
        let session = AgentSession::new(
            model.clone(),
            ReasoningEffort::None,
            vec![],
            system_prompt(&config.tool_policy.write_root),
        );
        let context = budgets.context();
        let (handle, receiver, prompts) = start_session(
            session,
            transport,
            StubExecutor,
            context,
            None,
            model.retry_policy(),
            None,
            budgets.limits,
            false,
        )
        .unwrap();
        let mut embedded = EmbeddedSkott::new();
        embedded.handle = Some(handle);
        embedded.receiver = Some(receiver);
        embedded.prompts = Some(prompts.clone());
        embedded.app.model = Some(model.id.clone());
        embedded.model_id = Some(model.id);
        embedded.started = Some(Instant::now());
        embedded.active_pane = ActivePane::Skott;
        (embedded, prompts)
    }

    fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent {
            code,
            modifiers,
            kind: crossterm::event::KeyEventKind::Press,
            state: crossterm::event::KeyEventState::NONE,
        }
    }

    #[test]
    fn new_session_is_idle_on_the_kvist_pane() {
        let mut skott = EmbeddedSkott::new();
        assert!(!skott.is_active());
        assert!(!skott.is_running());
        assert_eq!(skott.active_pane(), ActivePane::Kvist);
        assert!(!skott.pump());
        assert!(skott.event_log().is_empty());
    }

    #[test]
    fn pane_switching_uses_ctrl_pagedown_and_pagup() {
        let mut skott = EmbeddedSkott::new();
        assert!(skott.handle_key(key(KeyCode::PageDown, KeyModifiers::CONTROL)));
        assert_eq!(skott.active_pane(), ActivePane::Skott);
        assert!(skott.handle_key(key(KeyCode::PageUp, KeyModifiers::CONTROL)));
        assert_eq!(skott.active_pane(), ActivePane::Kvist);
    }

    #[test]
    fn pane_switching_uses_alt_arrows() {
        let mut skott = EmbeddedSkott::new();
        assert!(skott.handle_key(key(KeyCode::Right, KeyModifiers::ALT)));
        assert_eq!(skott.active_pane(), ActivePane::Skott);
        assert!(skott.handle_key(key(KeyCode::Left, KeyModifiers::ALT)));
        assert_eq!(skott.active_pane(), ActivePane::Kvist);
    }

    #[test]
    fn unrelated_keys_are_not_consumed() {
        let mut skott = EmbeddedSkott::new();
        assert!(!skott.handle_key(key(KeyCode::Char('x'), KeyModifiers::NONE)));
        assert!(!skott.handle_key(key(KeyCode::PageUp, KeyModifiers::NONE)));
        assert!(!skott.handle_key(key(KeyCode::Left, KeyModifiers::NONE)));
    }

    #[test]
    fn continuation_decision_partitions_stop_reasons() {
        assert_eq!(
            continuation_decision(StopReason::Completed),
            ContinuationDecision::Finished
        );
        assert_eq!(
            continuation_decision(StopReason::Cancelled),
            ContinuationDecision::Blocked
        );
        assert_eq!(
            continuation_decision(StopReason::Stalled),
            ContinuationDecision::Blocked
        );
        assert_eq!(
            continuation_decision(StopReason::GuidanceRequired),
            ContinuationDecision::Blocked
        );
        for resource in [
            skott::BudgetResource::WallTime,
            skott::BudgetResource::ModelTokens,
            skott::BudgetResource::Turns,
            skott::BudgetResource::ModelAttempts,
            skott::BudgetResource::Context,
        ] {
            assert_eq!(
                continuation_decision(StopReason::Limit(resource)),
                ContinuationDecision::Blocked
            );
        }
        assert_eq!(
            continuation_decision(StopReason::NoWork),
            ContinuationDecision::Continue
        );
        assert_eq!(
            continuation_decision(StopReason::Failed),
            ContinuationDecision::Continue
        );
    }

    #[test]
    fn a_stubbed_session_streams_a_completed_turn_and_metrics() {
        let (mut skott, prompts) = start_stubbed();
        prompts.send("do the task".into()).unwrap();
        // Pump until the prompt loop returns control (bounded to avoid a hang).
        let deadline = Instant::now() + Duration::from_secs(5);
        while !skott.result().finished && Instant::now() < deadline {
            skott.pump();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(skott.result().finished, "session should finish");
        assert_eq!(
            skott.result().stop_reason,
            Some(StopReason::Completed),
            "a single answered turn completes"
        );
        assert_eq!(
            skott.result().decision(),
            Some(ContinuationDecision::Finished)
        );
        assert!(skott.result().answer.is_some());
        assert!(skott.metrics().turns >= 1);
        assert!(skott.metrics().input_tokens >= 10);
        assert!(!skott.event_log().is_empty());
        assert_eq!(skott.active_pane(), ActivePane::Skott);
    }

    #[test]
    fn submit_without_a_session_fails() {
        let mut skott = EmbeddedSkott::new();
        assert!(skott.submit("prompt".into()).is_err());
    }

    #[test]
    fn submit_resets_the_result_so_continuation_does_not_refire() {
        let (mut skott, prompts) = start_stubbed();
        prompts.send("first".into()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !skott.result().finished && Instant::now() < deadline {
            skott.pump();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(skott.result().finished, "the first prompt should finish");
        // A new prompt resets the result; the prior terminal state must not
        // re-trigger the continuation policy on the next pump.
        skott.submit("second".into()).unwrap();
        assert!(!skott.result().finished);
        assert_eq!(skott.result().stop_reason, None);
        assert_eq!(skott.result().decision(), None);
        let first_total = skott.metrics().total_tokens;
        let deadline = Instant::now() + Duration::from_secs(5);
        while !skott.result().finished && Instant::now() < deadline {
            skott.pump();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(skott.result().finished, "the continuation should finish");
        assert_eq!(skott.metrics().turns, 2);
        assert_eq!(skott.metrics().total_tokens, 2 * first_total);
    }

    #[test]
    fn embedded_metrics_render_provider_and_compaction_evidence() {
        let mut skott = EmbeddedSkott::new();
        skott.observe(Event::Note(
            "Checking context and compacting eligible history…".into(),
        ));
        assert_eq!(skott.app.status, "compacting context");
        skott.observe(Event::Progress {
            token_accounting: TokenAccounting::Provider,
            input_tokens: 1000,
            output_tokens: 80,
            context_tokens: 1080,
            context_limit: 8192,
            context_utilization: 1080.0 / 8192.0,
            compaction_progress: 0.0,
            telemetry: sav::runtime::ProgressTelemetry {
                context_observed: true,
                capacity_source: "provider",
                generation_provider: true,
                prompt_seconds: Some(0.5),
                cached_input_tokens: Some(900),
                rollovers: 1,
                ..sav::runtime::ProgressTelemetry::default()
            },
            compactions: 2,
            generation_tokens_per_sec: 40.0,
            average_tokens_per_sec: 35.0,
            total_tokens: 1080,
            elapsed_secs: 3.0,
        });
        let line = skott.app.stats_line();
        for value in [
            "40 t/s",
            "compactions 2",
            "fresh 1",
            "900 cached",
            "prefill 0.5s",
        ] {
            assert!(line.contains(value), "{line}");
        }
        // The one consolidated speed column: the single figure, no avg column.
        assert!(!line.contains("avg"), "{line}");
    }

    #[test]
    fn describe_event_renders_every_variant_bounded() {
        let long = "x".repeat(10_000);
        for event in [
            Event::TurnStart { model: "m".into() },
            Event::AttemptStart { attempt: 3 },
            Event::Reasoning(long.clone()),
            Event::Text(long.clone()),
            Event::ToolCall {
                description: "d".into(),
                name: "read_file".into(),
                detail: None,
            },
            Event::ToolResult {
                description: "d".into(),
                name: "read_file".into(),
                failed: true,
            },
            Event::Finished {
                message: long.clone(),
            },
            Event::PromptEnd {
                exhausted: false,
                cancelled: false,
                reason: StopReason::Completed,
            },
            Event::Failed(long.clone()),
            Event::Note(long.clone()),
            Event::MessageRecorded {
                sequence: 7,
                kind: "reasoning",
            },
            Event::Progress {
                token_accounting: Default::default(),
                input_tokens: 1,
                output_tokens: 2,
                context_tokens: 3,
                context_limit: 4,
                context_utilization: 0.5,
                compaction_progress: 0.1,
                telemetry: Default::default(),
                compactions: 0,
                generation_tokens_per_sec: 1.0,
                average_tokens_per_sec: 1.0,
                total_tokens: 3,
                elapsed_secs: 1.5,
            },
        ] {
            let line = describe_event(&event);
            assert!(!line.is_empty());
            assert!(
                line.chars().count() <= 4000,
                "event line must stay bounded: {line}"
            );
        }
    }

    #[test]
    fn reasoning_is_buffered_and_flushed_as_paragraph() {
        let mut log = SkottEventLog::default();
        // Simulate fragmented reasoning events; none carries a blank line, so
        // nothing completes a block and the fragments stay buffered.
        log.push_reasoning("This is ");
        log.push_reasoning("a test of ");
        log.push_reasoning("reasoning buffering.");
        // Flush when a non-reasoning event arrives
        log.flush_reasoning();
        // Should be one line, not three fragmented lines
        assert_eq!(log.lines().len(), 1);
        assert_eq!(log.lines()[0], "This is a test of reasoning buffering.");
    }

    #[test]
    fn reasoning_buffer_survives_multiple_fragments() {
        let mut log = SkottEventLog::default();
        log.push_reasoning("First part.");
        log.push_reasoning(" Second part.");
        log.push_reasoning(" Third part.");
        log.flush_reasoning();
        assert_eq!(log.lines().len(), 1);
        assert_eq!(log.lines()[0], "First part. Second part. Third part.");
    }

    #[test]
    fn reasoning_fragments_across_pumps_stay_buffered_until_a_state_change() {
        // Regression: the pump used to flush reasoning after every cycle, so a
        // model that streams a sentence as fragments produced one short line
        // per pump, separated by blank lines. A pump that observes only
        // reasoning must not end the buffering.
        let mut log = SkottEventLog::default();
        log.push_reasoning("The model ");
        // A pump that sees no non-reasoning event must not flush.
        assert!(log.lines().is_empty());
        log.push_reasoning("is ");
        assert!(log.lines().is_empty());
        log.push_reasoning("thinking ");
        assert!(log.lines().is_empty());
        log.push_reasoning("about the task.");
        assert!(log.lines().is_empty());
        // A state change (e.g. a tool call) flushes the whole sentence as one
        // line.
        log.flush_pending();
        assert_eq!(log.lines().len(), 1);
        assert_eq!(log.lines()[0], "The model is thinking about the task.");
    }

    #[test]
    fn reasoning_with_a_blank_line_flushes_the_complete_paragraph_immediately() {
        // A paragraph terminated by a blank line is complete and flushes as
        // soon as it forms, without waiting for a state change — matching the
        // stand-alone Skott TUI.
        let mut log = SkottEventLog::default();
        log.push_reasoning("First paragraph.\n\n");
        assert_eq!(log.lines().len(), 1);
        assert_eq!(log.lines()[0].trim(), "First paragraph.");
        // The second paragraph is still pending.
        log.push_reasoning("Second paragraph.");
        assert_eq!(log.lines().len(), 1);
        log.flush_pending();
        assert_eq!(log.lines().len(), 2);
        assert_eq!(log.lines()[1].trim(), "Second paragraph.");
    }

    #[test]
    fn answer_text_is_buffered_like_reasoning() {
        // Answer text must not fragment one line per token either.
        let mut log = SkottEventLog::default();
        log.push_text("The answer ");
        log.push_text("is ");
        log.push_text("forty-two.");
        assert!(log.lines().is_empty());
        log.flush_pending();
        assert_eq!(log.lines().len(), 1);
        assert_eq!(log.lines()[0], "The answer is forty-two.");
    }

    #[test]
    fn event_log_is_bounded() {
        let mut log = SkottEventLog::default();
        for i in 0..(MAX_LOG_LINES + 500) {
            log.push(format!("line {i}"));
        }
        assert_eq!(log.lines().len(), MAX_LOG_LINES);
        assert_eq!(log.lines().first(), Some(&"line 500".to_string()));
    }

    #[test]
    fn metrics_summary_line_reports_counts() {
        let metrics = SkottMetrics {
            turns: 2,
            tools_executed: 3,
            input_tokens: 100,
            output_tokens: 50,
            context_tokens: 150,
            context_limit: 4096,
            compactions: 1,
            generation_tokens_per_sec: 12.5,
            average_tokens_per_sec: 10.0,
            total_tokens: 150,
            elapsed_secs: 4.25,
        };
        let line = metrics.summary_line();
        assert!(line.contains("turns 2"));
        assert!(line.contains("tools 3"));
        assert!(line.contains("100/50"));
        assert!(line.contains("150/4096"));
        assert!(line.contains("1 compactions"));
    }

    #[test]
    fn a_dead_worker_without_a_terminal_event_is_reported_instead_of_hanging() {
        // Regression: when the agent worker thread dies mid-run (a panic in the
        // agent loop is the known cause), the event channel closes and pump()
        // used to deliver nothing forever, leaving the UI frozen with the task
        // stuck in-progress and no explanation. A dead worker with no terminal
        // result must surface a single terminal failure so Kvist reports it and
        // tears the task down.
        let (mut embedded, _prompts) = start_stubbed();
        assert!(embedded.is_active());

        // Kill the worker without delivering a terminal event — the same
        // observable state a mid-turn worker death produces (channel closed,
        // result not finished).
        embedded.shutdown();

        // Pump until the worker death is surfaced (the thread may take a moment
        // to exit). It must be reported exactly once and finish the session.
        let deadline = Instant::now() + Duration::from_secs(5);
        #[allow(unused)]
        let mut reported = false;
        loop {
            embedded.pump();
            if embedded.result().failure.is_some() {
                reported = true;
                break;
            }
            assert!(
                Instant::now() < deadline,
                "dead worker was not reported; transcript would hang"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            reported && embedded.result().finished,
            "a dead worker must be surfaced as a terminal failure: {:?}",
            embedded.result()
        );
        let failure = embedded.result().failure.as_deref().unwrap_or("");
        assert!(
            failure.contains("died unexpectedly"),
            "failure diagnostic must say the session died: {failure}"
        );

        // A second pump must not re-report the same death (the result is now
        // finished, so the guard holds).
        let failure_before = failure.to_owned();
        embedded.pump();
        assert_eq!(
            embedded.result().failure.as_deref(),
            Some(failure_before.as_str()),
            "the worker-death failure must be surfaced exactly once"
        );
    }
}
