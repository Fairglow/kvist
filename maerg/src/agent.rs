//! External agent execution and response capture.
//!
//! The supervised task path performs the model turn on the host against a
//! numeric loopback model gateway (never inside the effect sandbox, which has
//! its own empty loopback). The turn advertises the closed authoring tool set;
//! any intent the model proposes is reduced by the broker in [`crate::authoring`]
//! to capability-bound effects that are applied exclusively inside the effect
//! sandbox. Any other command is refused, so no agent command ever runs
//! outside the effect sandbox.

mod live;
use live::{LiveRun, ObservedTransport};
mod controls;
use controls::RunControls;
pub(crate) mod redaction;
use redaction::StreamRedactor;
mod accounting;
mod cancellation;
mod context;
pub(crate) use context::guidance_path;
mod failure;
mod generation;
mod history;
mod progress;
mod retry;
pub(crate) mod review;
mod sequence;
mod startup;
mod tool_budget;
use accounting::TokenBudget;
use history::RunHistory;
use retry::ModelRetry;
pub(crate) use sequence::AuthoringSequence;
pub(crate) use sequence::error_stop;
#[cfg(test)]
mod regression_tests;

#[cfg(test)]
use std::thread;
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use crate::{
    KvistError, Result,
    authoring::{
        self, AuthoringPlan, BrokerPolicy, CheckedIntent, DependencyRequest, DroppedIntent,
        ProposedDecision, ReadOutcome, ReadRecord,
    },
    config::{AgentProfile, SandboxConfig, VcsSelection},
    sandbox,
    task_queue::Timestamp,
};

use sav::{
    CancellationToken, DirectModelTransport, Error as ModelError, LocalModelProvider, ModelRequest,
    ModelStreamEvent, ModelTransport, ModelTurn,
};
#[cfg(test)]
use sav::{ModelMessage, ToolChoice};

/// Structured execution result of an external agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentRunResult {
    /// True when the turn produced a usable result, no proposed intent was
    /// dropped, and every authorized effect applied.
    pub success: bool,
    /// Cumulative known prompt/input tokens; `None` if no turn reported usage.
    /// These are lower bounds; complete cumulative provenance is recorded separately.
    pub tokens_input: Option<usize>,
    /// Cumulative known output tokens; unavailable turns remain explicit in the log.
    pub tokens_output: Option<usize>,
    /// Path to the redacted execution log file.
    pub log_path: PathBuf,
    /// Bounded redacted model output retained as execution evidence.
    pub stdout: String,
    /// Bounded redacted failure diagnostics, empty on a clean turn.
    pub stderr: String,
    pub timed_out: bool,
    pub output_limit_exceeded: bool,
    /// True when the run paused for an impactful, uncovered decision the human
    /// must resolve; it is neither a success nor a failure.
    pub surfaced_decision: bool,
    /// The run stopped for a requested or missing read prerequisite.
    pub(crate) information_blocked: bool,
    /// Advisory request to verify the inspected snapshot without authoring edits.
    pub(crate) verify_existing: bool,
    /// An explicit safety fence prevents the scheduler from continuing.
    pub(crate) halt_scheduling: bool,
    /// The decisions surfaced for the human this run, when a decision paused it.
    /// Persisted as raw proposal evidence; the closed auto-close policy reads
    /// them to close an "already implemented" pause without human intervention.
    pub(crate) surfaced_decisions: Vec<super::authoring::ProposedDecision>,
}

/// Inputs for one sandboxed agent task.
pub struct AgentExecutionRequest<'a> {
    pub project_root: &'a Path,
    pub vcs_selection: VcsSelection,
    pub prompt: &'a str,
    pub context_paths: &'a [PathBuf],
    pub read_only_mounts: &'a [sandbox::ReadOnlyMount],
    pub target_dir: &'a Path,
    pub task_id: &'a str,
    pub stream_output: bool,
    /// The agent role (architect or developer) for which the model was selected.
    pub role: super::config::Role,
    /// The authenticated execution-approval digest bound as the request policy
    /// identity.
    pub policy_identity: &'a str,
}

/// Splits and interpolates command arguments safely without spawning a shell.
pub fn split_command(
    template: &str,
    prompt: &str,
    context_paths: &[PathBuf],
    target_dir: &Path,
) -> Result<(String, Vec<String>)> {
    sav::render_command(template, prompt, context_paths, target_dir).map_err(Into::into)
}

/// The brokered and applied outcomes of one model turn within a run.
///
/// The authoring loop retains the active turn until its outcomes settle.
struct RunTurn {
    /// The untrusted model turn.
    turn: ModelTurn,
    /// Bounded read-only inspections performed on this turn.
    reads: Vec<ReadRecord>,
    /// Authorized effects applied for this turn.
    effects: Vec<EffectRecord>,
    /// Brokered intents the model proposed that were not authorized.
    drops: Vec<DroppedIntent>,
    /// Decisions surfaced for the human this turn; non-empty means the run must
    /// pause in awaiting-decision and apply no effects from this turn.
    surfaced_decisions: Vec<ProposedDecision>,
    /// In-policy dependency requests recorded for acquisition this turn.
    accepted_requests: Vec<DependencyRequest>,
    /// Advisory report accepted for host verification.
    result_report: Option<(String, String)>,
}

/// A resolved model identity plus the command template and system prompt for one selection.
struct ModelChoice {
    /// Pinned shared backend; absent only for explicit local command overrides.
    native: Option<sav::registry::NativeModel>,
    context_hint: Option<usize>,
    /// Resolved provider model identifier.
    model: String,
    /// Command template for the selected model.
    command: String,
    /// System prompt injected at the start of the message, when configured.
    system_prompt: Option<String>,
    /// True when the model performs no work (a no-op placeholder).
    is_none: bool,
}

impl ModelChoice {
    fn capacity_model(&self) -> Result<sav::registry::NativeModel> {
        if let Some(native) = &self.native {
            return Ok(native.clone());
        }
        let endpoint = extract_loopback_endpoint(&self.command).map_err(|source| {
            KvistError::AgentCommandNotModelGateway {
                model_name: self.model.clone(),
                reason: source.to_string(),
            }
        })?;
        let mut native = sav::registry::NativeModel::new(
            provider_from_command(&self.command),
            endpoint,
            extract_provider_model(&self.command).unwrap_or_else(|| self.model.clone()),
        );
        native.context_limit = self.context_hint;
        Ok(native)
    }
}

/// Selects the model identity, command template, and system prompt for one invocation.
///
/// Shared by the curl command path and the host-side transport path so both honor
/// the same profile, role, and per-invocation override selection.
fn select_model_choice(
    profile: &AgentProfile,
    role: crate::config::Role,
    model_override: Option<&str>,
) -> Result<ModelChoice> {
    if let Some(resolved) = &profile.resolved_profile {
        let native = resolved.native().map_err(|_|KvistError::AgentCommandNotModelGateway {
            model_name:resolved.name.clone(),
            reason:"protected task authoring requires a native model profile; external agents do not implement its broker contract".into(),
        })?;
        if !resolved.profile.enabled
            || model_override
                .or(profile.model.as_deref())
                .is_some_and(|selected| selected != resolved.name && selected != native.model)
        {
            return Err(KvistError::InvalidModelSelection {
                model_name: model_override
                    .or(profile.model.as_deref())
                    .unwrap_or(&resolved.name)
                    .into(),
                role,
                available: resolved.name.clone(),
            });
        }
        return Ok(ModelChoice {
            native: Some(native.clone()),
            context_hint: native.context_limit,
            model: native.model.clone(),
            command: String::new(),
            system_prompt: profile
                .models
                .first()
                .and_then(|model| model.system_prompt.clone()),
            is_none: false,
        });
    }
    let model_name = model_override
        .or(profile.model.as_deref())
        .unwrap_or(&profile.default_model);
    let choice = if matches!(model_name, "default" | "default-model") {
        if let Some(first) = profile.models.first() {
            ModelChoice {
                native: None,
                context_hint: first.context_window,
                model: first.name.clone(),
                command: first.command.clone(),
                system_prompt: first.system_prompt.clone(),
                is_none: first.name == "none",
            }
        } else if !profile.command_template.is_empty() {
            ModelChoice {
                native: None,
                context_hint: None,
                model: model_name.to_owned(),
                command: profile.command_template.clone(),
                system_prompt: None,
                is_none: false,
            }
        } else {
            return Err(KvistError::InvalidModelSelection {
                model_name: model_name.to_owned(),
                role,
                available: profile
                    .models
                    .iter()
                    .map(|m| m.name.clone())
                    .collect::<Vec<_>>()
                    .join(", "),
            });
        }
    } else if let Some(found) = profile.models.iter().find(|model| model.name == model_name) {
        ModelChoice {
            native: None,
            context_hint: found.context_window,
            model: found.name.clone(),
            command: found.command.clone(),
            system_prompt: found.system_prompt.clone(),
            is_none: found.name == "none",
        }
    } else if !profile.command_template.is_empty()
        && (model_name == profile.profile || model_name == role.as_str())
    {
        ModelChoice {
            native: None,
            context_hint: None,
            model: model_name.to_owned(),
            command: profile.command_template.clone(),
            system_prompt: None,
            is_none: false,
        }
    } else {
        return Err(KvistError::InvalidModelSelection {
            model_name: model_name.to_owned(),
            role,
            available: profile
                .models
                .iter()
                .map(|m| m.name.clone())
                .collect::<Vec<_>>()
                .join(", "),
        });
    };
    Ok(choice)
}

/// Extracts a numeric loopback endpoint (scheme + host + port) from a command template.
///
/// The template embeds the provider URL literally; only the first `http(s)://`
/// authority is considered. The transport validates that the result is numeric
/// loopback and rejects anything else, so an unparseable or remote URL fails
/// closed rather than falling back to a broad connection.
fn extract_loopback_endpoint(command: &str) -> Result<String> {
    let (i, proto, scheme_len) = if let Some(i) = command.find("https://") {
        (i, "https://", 8usize)
    } else if let Some(i) = command.find("http://") {
        (i, "http://", 7usize)
    } else {
        return Err(KvistError::InvalidModelSelection {
            model_name: "endpoint".to_owned(),
            role: crate::config::Role::Developer,
            available: "a command template containing an http(s):// loopback endpoint".to_owned(),
        });
    };
    let after_scheme = &command[i + scheme_len..];
    let end = after_scheme
        .find(|c: char| c.is_whitespace() || c == '"' || c == '\'')
        .unwrap_or(after_scheme.len());
    let authority = after_scheme[..end].split('/').next().unwrap_or("");
    if authority.is_empty() {
        return Err(KvistError::InvalidModelSelection {
            model_name: "endpoint".to_owned(),
            role: crate::config::Role::Developer,
            available: "a non-empty loopback host:port in the command template".to_owned(),
        });
    }
    Ok(format!("{proto}{authority}"))
}

/// Gets the effective command for a given agent profile and model selection.
pub fn get_effective_command(
    profile: &AgentProfile,
    role: crate::config::Role,
    prompt: &str,
    context_paths: &[PathBuf],
    target_dir: &Path,
) -> Result<(String, Vec<String>)> {
    get_effective_command_with_options(profile, role, None, None, prompt, context_paths, target_dir)
}

/// Gets the effective command with explicit per-invocation model and effort selection.
pub fn get_effective_command_with_options(
    profile: &AgentProfile,
    role: crate::config::Role,
    model_override: Option<&str>,
    reasoning_effort: Option<sav::ReasoningEffort>,
    prompt: &str,
    context_paths: &[PathBuf],
    target_dir: &Path,
) -> Result<(String, Vec<String>)> {
    let ModelChoice {
        command: selected_command,
        is_none,
        ..
    } = select_model_choice(profile, role, model_override)?;

    if is_none {
        return split_raw_command(&selected_command);
    }

    let effort = match reasoning_effort {
        Some(explicit) => Some(explicit),
        None => {
            if selected_command.contains("{reasoning_effort}") {
                Some(
                    profile
                        .thinking_effort
                        .unwrap_or(crate::config::DEFAULT_ROLE_EFFORT),
                )
            } else {
                None
            }
        }
    };

    sav::render_command_with_reasoning_effort(
        &selected_command,
        prompt,
        context_paths,
        target_dir,
        effort,
    )
    .map_err(Into::into)
}

fn split_raw_command(template: &str) -> Result<(String, Vec<String>)> {
    sav::split_raw_command(template).map_err(Into::into)
}

/// Maps a command template to the provider wire protocol it targets.
fn provider_from_command(command: &str) -> LocalModelProvider {
    if command.contains("/api/chat") || command.contains("/generate") {
        LocalModelProvider::Ollama
    } else {
        LocalModelProvider::LlamaServer
    }
}

/// Recovers the provider-facing model identifier embedded in a command template.
///
/// The structured transport path builds its own request, so unlike the rendered
/// command it starts with no model identifier. For a llama-server/ollama command
/// the identifier is embedded in the request body the command would send (for
/// example the `model` of a curl `--json` payload), so this reads it out. The
/// command may be shell-quoted (with `\"`), so quote and backslash runs around
/// the key and value are tolerated and the value is unescaped. Returns `None`
/// when no identifier is present, letting the caller fall back to the selector.
fn extract_provider_model(command: &str) -> Option<String> {
    let bytes = command.as_bytes();
    let mut i = 0;
    while i + 5 <= bytes.len() {
        if &bytes[i..i + 5] != b"model" {
            i += 1;
            continue;
        }
        // Reject a `model` that is the tail of a longer token (for example the
        // `model` inside `my_model`) so it is not mistaken for a key. Any other
        // preceding byte (a `{`, quote, whitespace, comma, …) is accepted.
        let before_ok = i == 0
            || !matches!(
                bytes[i - 1],
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-'
            );
        // Skip any optional escaped quote / whitespace after the key to the colon.
        let mut j = i + 5;
        while j < bytes.len() && matches!(bytes[j], b'"' | b'\\' | b' ' | b'\t') {
            j += 1;
        }
        let colon = bytes.get(j) == Some(&b':');
        if !before_ok || !colon {
            i += 1;
            continue;
        }
        // Skip the colon and any leading escaped quote / whitespace, then read
        // the value up to the next quote.
        j += 1;
        while j < bytes.len() && matches!(bytes[j], b'"' | b'\\' | b' ' | b'\t') {
            j += 1;
        }
        let start = j;
        while j < bytes.len() && bytes[j] != b'"' {
            j += 1;
        }
        if j < bytes.len() {
            // Drop the value's quote/backslash escaping (model identifiers carry
            // no quotes or backslashes of their own).
            return Some(command[start..j].replace(['\\', '"'], ""));
        }
        i += 1;
    }
    None
}

#[cfg(test)]
const MODEL_TURN_MAX_ATTEMPTS: u32 = 3;

/// In-sandbox mount destination of one staged authoring intent.
const STAGED_INTENT_MOUNT_PATH: &str = "/workspace/authoring/intent.json";

/// Optional shared wall budget; each operation retains its independent limit.
struct TurnBudget {
    started: Instant,
    total: Option<Duration>,
}

impl TurnBudget {
    fn new(total: Duration) -> Self {
        Self::with_limit(Some(total))
    }

    fn with_limit(total: Option<Duration>) -> Self {
        Self {
            started: Instant::now(),
            total,
        }
    }

    fn remaining_limit(&self) -> Option<Duration> {
        self.total
            .map(|total| total.saturating_sub(self.started.elapsed()))
    }

    /// Clip bounded operation durations against this value, never arm a timer with it.
    fn remaining(&self) -> Duration {
        self.remaining_limit().unwrap_or(Duration::MAX)
    }

    fn label(&self) -> String {
        self.total.map_or_else(
            || "not configured".into(),
            |total| format!("{}s", total.as_secs()),
        )
    }

    fn remaining_label(&self) -> String {
        self.remaining_limit().map_or_else(
            || "not configured".into(),
            |left| format!("{:.1}s", left.as_secs_f64()),
        )
    }

    fn model_deadline(&self, cancellation: &CancellationToken) -> Result<Duration> {
        self.operation_deadline(cancellation, Duration::from_secs(86_400))
    }

    fn operation_deadline(
        &self,
        cancellation: &CancellationToken,
        ceiling: Duration,
    ) -> Result<Duration> {
        if cancellation.is_cancelled() {
            return Err(KvistError::Sav(ModelError::ModelTransportCancelled));
        }
        let remaining = self.remaining();
        if remaining.is_zero() {
            return Err(KvistError::Sav(ModelError::ModelTransportTimedOut));
        }
        Ok(remaining.min(ceiling))
    }
}

/// Proves a loopback model gateway is accepting connections before a turn runs,
/// within the shared wall-clock budget.
///
/// `endpoint` is a numeric loopback URL such as `http://127.0.0.1:9931`. This
/// performs only a TCP connect; it never issues an HTTP request, so it cannot
/// load, select, or shift a model slot. It is a pure liveness check that lets a
/// down gateway fail fast with an actionable message instead of a cryptic
/// transport error buried deep inside a turn.
fn probe_gateway_reachable(
    endpoint: &str,
    budget: &TurnBudget,
    cancellation: &CancellationToken,
) -> Result<()> {
    let authority = endpoint
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_end_matches('/');
    let addr: std::net::SocketAddr =
        authority
            .parse()
            .map_err(|source| KvistError::LocalModelGatewayUnreachable {
                endpoint: endpoint.to_owned(),
                reason: format!("endpoint `{endpoint}` is not a host:port address: {source}"),
            })?;
    if !addr.ip().is_loopback() {
        return Err(KvistError::Sav(ModelError::InvalidModelTransport {
            reason: "liveness probing requires a numeric loopback endpoint".into(),
        }));
    }

    let remaining = budget.model_deadline(cancellation)?;
    std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(100).min(remaining))
        .map(|_| ())
        .map_err(|source| {
            KvistError::Sav(ModelError::ModelTransportIo {
                operation: "probing local model gateway",
                source,
            })
        })
}

/// Reuse shared transient classification, retaining interrupted socket handling.
fn is_retryable_transport_error(error: &ModelError) -> bool {
    error.is_retryable()
        || matches!(error, ModelError::ModelTransportIo { source, .. } if source.kind() == io::ErrorKind::Interrupted)
}

pub(crate) fn transient_model_failure(error: &KvistError) -> bool {
    matches!(
        error,
        KvistError::AgentModelRequestFailed { source, .. }
            if is_retryable_transport_error(source)
    )
}

pub(crate) fn isolated_model_failure(error: &KvistError) -> bool {
    let source = match error {
        KvistError::Sav(source) | KvistError::AgentModelRequestFailed { source, .. } => source,
        KvistError::Runtime(
            sav::runtime::Error::RunBudget { .. } | sav::runtime::Error::ContextBudget { .. },
        ) => return true,
        _ => return false,
    };
    is_retryable_transport_error(source)
        || matches!(
            source,
            ModelError::InvalidModelRequest { .. }
                | ModelError::InvalidModelTransport { .. }
                | ModelError::UnsupportedCapability { .. }
                | ModelError::ModelProviderStatus { .. }
                | ModelError::ModelProviderStreamError
                | ModelError::ModelProviderGrammarError
                | ModelError::ModelContextExceeded
                | ModelError::ModelResponseLimitExceeded { .. }
                | ModelError::MalformedModelResponse { .. }
                | ModelError::DuplicateToolCall
                | ModelError::RepetitiveGeneration { .. }
                | ModelError::ModelCatalogInvalid { .. }
                | ModelError::ModelTransportFramework { .. }
        )
}

/// Runs one streaming attempt, relaying redacted text deltas as diagnostics,
/// and reports whether any model progress was published.
///
/// Published partials remain provisional; the retry owner must explicitly
/// discard them before another request. Incomplete proposals are never applied.
fn run_stream_attempt<T: ModelTransport>(
    transport: &T,
    request: &ModelRequest,
    cancellation: &CancellationToken,
    redactions: &[String],
    display_text: bool,
) -> (sav::Result<ModelTurn>, bool) {
    let mut emitted = false;
    let mut printed_text_newline = false;
    let is_tty = std::io::IsTerminal::is_terminal(&std::io::stderr());
    let mut redactor = StreamRedactor::new(redactions);
    let mut relay = |event: ModelStreamEvent| -> sav::Result<()> {
        emitted = true;
        if display_text && let ModelStreamEvent::TextDelta(delta) = event {
            let chunk = redactor.absorb(&delta);
            if !chunk.is_empty() {
                if is_tty && !printed_text_newline {
                    blad::diagnostic!();
                    printed_text_newline = true;
                }
                StreamRedactor::emit_progress(&chunk);
            }
        }
        Ok(())
    };
    let turn = transport.stream(request, cancellation, &mut relay);
    let tail = redactor.finish();
    if !tail.is_empty() {
        if is_tty && !printed_text_newline {
            blad::diagnostic!();
        }
        StreamRedactor::emit_progress(&tail);
    }
    (turn, emitted)
}

fn parse_read_line_range(content: &str) -> Option<(usize, usize)> {
    let first_line = content.lines().next()?;
    let (_, after) = first_line.rsplit_once(" (showing lines ")?;
    let (range_part, _) = after.split_once(" of ")?;
    let (from_str, to_str) = range_part.split_once("..=")?;
    Some((from_str.parse().ok()?, to_str.parse().ok()?))
}

/// Performs one model turn, retrying transient gateway-availability failures
/// under the shared wall-clock budget.
///
/// Retried partial progress is explicitly discarded. Malformed or oversized
/// responses and cancellation are returned without retry.
#[cfg(test)]
fn complete_turn<T: ModelTransport>(
    make_transport: impl Fn() -> Result<T>,
    request: &ModelRequest,
    cancellation: &CancellationToken,
    budget: &TurnBudget,
    stream_output: bool,
    redactions: &[String],
    _task_id: &str,
) -> Result<ModelTurn> {
    complete_turn_counted(
        make_transport,
        request,
        stream_output,
        redactions,
        &mut 0,
        &ModelRetry {
            policy: sav::runtime::RetryPolicy::new(
                MODEL_TURN_MAX_ATTEMPTS,
                Duration::from_millis(1),
                Duration::from_millis(2),
            ),
            budget,
            cancellation,
            controls: None,
            live: None,
            phase: "inference",
            model: &request.model,
            endpoint: "test-loopback",
            redactions,
        },
        &mut TokenBudget::new(None),
    )
}

fn complete_turn_counted<T: ModelTransport>(
    make_transport: impl Fn() -> Result<T>,
    request: &ModelRequest,
    stream_output: bool,
    redactions: &[String],
    attempts: &mut u32,
    retry: &ModelRetry<'_>,
    tokens: &mut TokenBudget,
) -> Result<ModelTurn> {
    let inspection = generation::Inspection {
        cancellation: retry.cancellation,
        controls: retry.controls,
        budget: retry.budget,
    };
    retry.run(attempts, || {
        if let Err(error) = inspection.check() {
            return (Err(error.into()), false);
        }
        let transport = match make_transport() {
            Ok(transport) => transport,
            Err(error) => return (Err(error), false),
        };
        let mut request = request.clone();
        let reservation = match tokens.reserve(&mut request) {
            Ok(reservation) => reservation,
            Err(error) => return (Err(error), false),
        };
        let returned = std::cell::Cell::new(None);
        let transport = ObservedTransport {
            transport, live: retry.live, redactions, returned: &returned,
        };
        let rejection = std::cell::Cell::new(None);
        let (outcome, emitted) = if stream_output {
            run_stream_attempt(
                &generation::DetectedTransport {
                    transport: &transport,
                    live: retry.live,
                    inspection,
                    rejection: &rejection,
                },
                &request,
                retry.cancellation,
                redactions,
                !retry.live.is_some_and(LiveRun::presenting),
            )
        } else {
            (transport.complete(&request, retry.cancellation), false)
        };
        let rejection = rejection.into_inner();
        let returned = returned.take();
        let actual = returned.as_ref().map_or(&outcome, |returned| &returned.result);
        match actual {
            Ok(turn) => tokens.finish(reservation, turn.usage),
            Err(_) => tokens.failed(),
        }
        let accounting_error = retry.live.and_then(|live| live.record(
                &serde_json::json!({"type":"model_accounting","data":tokens.accounting()}),
                false,
            ).err());
        if let Some(returned) = returned {
            let recording = outcome.as_ref().err().map_or_else(
                || "required returned-outcome recording failed".to_owned(),
                ToString::to_string,
            );
            let reason = redact_bounded(&format!(
                "{recording}; returned outcome was retained for conservative accounting; the proposal was not accepted{}",
                accounting_error.as_ref().map_or(String::new(), |error|
                    format!("; required accounting recording also failed: {error}")
                ),
            ), redactions, 4096);
            let error = match returned.result {
                Err(source) if returned.preserve_model_cause =>
                    KvistError::AgentModelRequestFailed { reason, source },
                _ => KvistError::AgentEvidenceFailed { reason },
            };
            return (Err(error), emitted);
        }
        if let Some(error) = accounting_error {
            let source = match &outcome {
                Err(source) => Some(source),
                Ok(_) => rejection.as_ref(),
            };
            let error = match source {
                Some(source) => retry.failure_context(source, error.into()),
                None => error.into(),
            };
            return (Err(error), emitted);
        }
        let result = match outcome {
            Ok(turn) => tokens
                .check()
                .and_then(|()| {
                    if let Some(error) = rejection {
                        Err(error.into())
                    } else {
                        generation::finish(&turn, retry.live, inspection).map_err(Into::into)
                    }
                })
                .map(|()| turn),
            Err(source) => Err(KvistError::Sav(source)),
        };
        (result, emitted)
    })
}

/// Performs one model turn on the host, outside the effect sandbox, within the
/// shared wall-clock budget.
///
/// The turn advertises the closed authoring tool set, so the model may propose
/// file effects alongside text. The gateway is liveness-probed first and
/// transient availability failures are retried, so a down or cold-starting
/// gateway yields a fast, actionable failure rather than a cryptic transport
/// error. A command that does not target a numeric loopback gateway is refused
/// before any transport work: no agent command ever runs on the host outside
/// the effect sandbox. The returned turn is untrusted; its tool intents are
/// brokered by [`crate::authoring`] before anything is applied.
///
/// The full conversation history is supplied by the caller so each turn feeds
/// its assistant message and tool results back to the model; the cancellation
/// token spans the whole run rather than a single turn.
#[allow(clippy::too_many_arguments)]
fn execute_host_turn(
    choice: &ModelChoice,
    profile: &AgentProfile,
    request: &AgentExecutionRequest<'_>,
    budget: &TurnBudget,
    redactions: &[String],
    model_request: &ModelRequest,
    context_limit: usize,
    cancellation: &CancellationToken,
    live: &LiveRun,
    attempts: &mut u32,
    tokens: &mut TokenBudget,
    controls: Option<generation::Controls<'_>>,
) -> Result<ModelTurn> {
    if choice.is_none {
        return Err(KvistError::InvalidModelSelection {
            model_name: choice.model.clone(),
            role: profile.role,
            available: "a model that performs work".to_owned(),
        });
    }
    let native = choice.native.as_ref();
    let (provider, endpoint, provider_model) = if let Some(native) = native {
        (
            native.provider,
            native.base_url.clone(),
            native.model.clone(),
        )
    } else {
        let endpoint = extract_loopback_endpoint(&choice.command).map_err(|source| {
            KvistError::AgentCommandNotModelGateway {
                model_name: choice.model.clone(),
                reason: source.to_string(),
            }
        })?;
        (
            provider_from_command(&choice.command),
            endpoint,
            extract_provider_model(&choice.command).unwrap_or_else(|| choice.model.clone()),
        )
    };

    let mut model_request = model_request.clone();
    model_request.model = provider_model;
    tokens.preflight(&model_request)?;

    // Liveness pre-check: fail fast with an actionable message when the local
    // model gateway is down, instead of surfacing a cryptic transport error
    // inside a turn. A TCP connect only confirms the port; it never loads or
    // shifts a model slot.
    // Construction validates native endpoint authority without network I/O.
    // This must precede even a TCP liveness probe.
    let deadline = budget.model_deadline(cancellation)?;
    if let Some(native) = native {
        native.transport_bounded(deadline, profile.max_output_bytes)?;
    } else {
        DirectModelTransport::new(provider, &endpoint, deadline, profile.max_output_bytes)?;
    }
    // llama-server/ollama gateways route on the provider-facing model identifier,
    // which the command embeds; the selector alone is not a model the gateway
    // recognizes (it returns 400). Fall back to the selector when the command
    // carries no such identifier.
    let retry_policy = model_retry_policy(native);
    let estimated_input = sav::runtime::context::estimate_request(&model_request);
    let max_context_reserve = context_limit.saturating_sub(estimated_input).min(1_048_576) as u32;
    let mut current_reserve = model_request.max_output_tokens.unwrap_or(1024);
    loop {
        model_request.max_output_tokens = Some(current_reserve);
        let turn = complete_turn_counted(
            || {
                let deadline = budget.model_deadline(cancellation)?;
                let transport = if let Some(native) = native {
                    native.transport_bounded(deadline, profile.max_output_bytes)?
                } else {
                    DirectModelTransport::new(
                        provider,
                        &endpoint,
                        deadline,
                        profile.max_output_bytes,
                    )?
                };
                probe_gateway_reachable(&endpoint, budget, cancellation)?;
                Ok(transport)
            },
            &model_request,
            request.stream_output,
            redactions,
            attempts,
            &ModelRetry {
                policy: retry_policy,
                budget,
                cancellation,
                controls,
                live: Some(live),
                phase: "inference",
                model: &choice.model,
                endpoint: &endpoint,
                redactions,
            },
            tokens,
        )?;
        if matches!(turn.finish_reason, sav::FinishReason::Length)
            && *attempts < retry_policy.max_attempts
            && !cancellation.is_cancelled()
            && !budget.remaining().is_zero()
        {
            let next_reserve = current_reserve.saturating_mul(2).min(max_context_reserve);
            let mut candidate = model_request.clone();
            candidate.max_output_tokens = Some(next_reserve);
            if next_reserve > current_reserve && tokens.preflight(&candidate).is_ok() {
                let reasoning_bytes = turn.reasoning.as_ref().map_or(0, String::len);
                live.record(
                    &serde_json::json!({
                        "type":"model_length_retry",
                        "data":{
                            "phase":"inference",
                            "model":choice.model,
                            "failed_attempt":*attempts,
                            "next_attempt":*attempts + 1,
                            "max_attempts":retry_policy.max_attempts,
                            "previous_reserve":current_reserve,
                            "next_reserve":next_reserve,
                            "answer_bytes":turn.text.len(),
                            "reasoning_bytes":reasoning_bytes,
                        }
                    }),
                    true,
                )?;
                blad::diagnostic!(
                    "{}",
                    redact_bounded(
                        &format!(
                            "Model generation during inference for `{}` reached output token limit ({current_reserve} tokens, finish_reason=length, answer={} bytes, reasoning={reasoning_bytes} bytes); regenerating (attempt {}/{}) with {next_reserve} output tokens reserved.",
                            choice.model,
                            turn.text.len(),
                            *attempts + 1,
                            retry_policy.max_attempts,
                        ),
                        redactions,
                        4096,
                    )
                );
                current_reserve = next_reserve;
                continue;
            }
        }
        return Ok(turn);
    }
}

fn model_retry_policy(native: Option<&sav::registry::NativeModel>) -> sav::runtime::RetryPolicy {
    native.map_or_else(sav::runtime::RetryPolicy::default, |model| {
        sav::runtime::RetryPolicy::new(
            model.max_attempts,
            Duration::from_secs(model.retry_base_delay_secs),
            Duration::from_secs(model.retry_max_delay_secs),
        )
    })
}

/// The approved, capability-confirmed sandbox context for effect application.
struct EffectSandbox<'a> {
    config: &'a SandboxConfig,
    expected_runner: &'a crate::sandbox::RunnerIdentity,
    probe: &'a crate::sandbox::SandboxProbe,
    steering: &'a RunControls<'a>,
    budget: &'a TurnBudget,
    workspace: sandbox::AuthoringWorkspace<'a>,
}

/// Bounded outcome of one authorized effect dispatch, for evidence.
#[derive(Clone)]
struct EffectRecord {
    /// Turn-local call identity echoed from the model intent.
    call_id: String,
    /// Tool name.
    tool: String,
    /// Component-relative destination.
    destination: String,
    /// True when the sandboxed applier confirmed the write.
    applied: bool,
    changed: bool,
    revisions: Option<(Option<String>, String)>,
    /// Dispatch may have mutated state, but completion was not confirmed.
    uncertain: bool,
    /// Bounded diagnostics when the effect did not apply.
    detail: String,
    /// True when the effect dispatch hit its wall-clock limit.
    timed_out: bool,
    /// True when the effect dispatch exceeded its output bound.
    output_limit_exceeded: bool,
    cancelled: bool,
}

fn record_projected_revisions(
    revisions: &mut BTreeMap<String, String>,
    project_relative_root: &Path,
    policy: &BrokerPolicy,
    effects: &[EffectRecord],
) -> Result<()> {
    for effect in effects.iter().filter(|effect| effect.applied) {
        let (_, post) = effect.revisions.as_ref().ok_or_else(|| KvistError::AgentEvidenceFailed {
            reason: "a projected write lacks a verified post-write revision; retain the shelf for recovery".into(),
        })?;
        let path =
            authoring::normalize_destination(project_relative_root, &effect.destination, policy)
                .map_err(|reason| KvistError::AuthoringEffectFailed {
                    call_id: effect.call_id.clone(),
                    reason,
                })?;
        let path = path
            .to_str()
            .ok_or_else(|| KvistError::AgentEvidenceFailed {
                reason: "a projected write path is not UTF-8".into(),
            })?;
        if !revisions.contains_key(path)
            && revisions.len() == crate::task_commands::MAX_SCOPE_ENTRIES
        {
            return Err(KvistError::AgentEvidenceFailed {
                reason: "applied projected writes exceed the shelf entry bound".into(),
            });
        }
        revisions.insert(path.to_owned(), post.clone());
    }
    Ok(())
}

const EFFECT_DEADLINE: Duration = Duration::from_secs(30 * 60);

fn effect_command(config: &SandboxConfig, flat_suite: bool) -> Result<(String, Vec<String>)> {
    let kvist_binary =
        std::env::current_exe().map_err(|source| KvistError::SandboxUnavailable {
            runner: config.runner.clone(),
            reason: format!(
                "cannot resolve the kvist binary for in-sandbox effect application: {source}"
            ),
        })?;
    let program = kvist_binary.into_os_string().into_string().map_err(|_| {
        KvistError::SandboxUnavailable {
            runner: config.runner.clone(),
            reason: "the in-sandbox effect applier path is not valid UTF-8".to_owned(),
        }
    })?;
    let mut arguments = vec![
        "authoring-apply".to_owned(),
        "--component".to_owned(),
        "/workspace/component".to_owned(),
        "--intent-file".to_owned(),
        STAGED_INTENT_MOUNT_PATH.to_owned(),
    ];
    if flat_suite {
        arguments.push("--flat-suite".to_owned());
    }
    Ok((program, arguments))
}

fn effect_mounts(
    read_only_mounts: &[sandbox::ReadOnlyMount],
    staged_path: &Path,
) -> Vec<sandbox::ReadOnlyMount> {
    let mut mounts = read_only_mounts.to_vec();
    mounts.push(sandbox::ReadOnlyMount::file(
        staged_path.to_path_buf(),
        STAGED_INTENT_MOUNT_PATH.to_owned(),
    ));
    mounts
}

fn effect_request<'a>(
    config: &SandboxConfig,
    request: &AgentExecutionRequest<'a>,
    backend: &'a sandbox::BackendIdentity,
    program: &'a str,
    arguments: &'a [String],
    mounts: &'a [sandbox::ReadOnlyMount],
    flat_suite: bool,
) -> sandbox::ExecutionRequest<'a> {
    let mut environment = sandbox::allowed_environment(config, None);
    if flat_suite {
        // The isolated test applier uses an absolute executable and no subprocesses.
        environment.remove("PATH");
    }
    sandbox::ExecutionRequest {
        project_root: request.project_root,
        vcs_selection: request.vcs_selection,
        component_dir: request.target_dir,
        phase: sandbox::ExecutionPhase::Authoring,
        scratch_host_dir: None,
        program,
        arguments,
        environment,
        read_only_mounts: mounts,
        backend,
        policy_identity: request.policy_identity,
    }
}

pub(crate) fn missing_required_authoring_input(
    request: &AgentExecutionRequest<'_>,
    workspace: crate::sandbox::AuthoringWorkspace<'_>,
    dependencies: &authoring::dependencies::DependencySources,
) -> Result<Option<String>> {
    let mut context = context::system_context(request, "")?;
    let (root, policy) = if let Some(suite) = workspace.suite {
        context.add_contract_harness(workspace.source, request.prompt)?;
        (suite, BrokerPolicy::contract_suite())
    } else {
        (workspace.source.component_dir, BrokerPolicy::default())
    };
    Ok(context.missing_required_read(root, &policy, dependencies))
}

pub(crate) fn preflight_authoring_effect(
    profile: &AgentProfile,
    config: &SandboxConfig,
    expected_runner: &sandbox::RunnerIdentity,
    probe: &sandbox::SandboxProbe,
    request: &AgentExecutionRequest<'_>,
    at: &Timestamp,
    workspace: sandbox::AuthoringWorkspace<'_>,
) -> Result<()> {
    if workspace.suite.is_none()
        && workspace.source.component_dir == request.target_dir
        && fs::symlink_metadata(workspace.source.component_dir.join("Cargo.toml"))
            .is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
    {
        return Ok(());
    }
    let (program, arguments) = effect_command(config, workspace.suite.is_some())?;
    // Include the longest session suffix used when a run log already exists.
    let session_id = format!("{}_0000", session_stem(request.task_id, at));
    let staged = authoring::apply::stage_preflight_intent(request.target_dir, &session_id)?;
    let mounts = effect_mounts(request.read_only_mounts, staged.path());
    sandbox::preflight_authoring_request(
        config,
        effect_request(
            config,
            request,
            &probe.backend,
            &program,
            &arguments,
            &mounts,
            workspace.suite.is_some(),
        ),
        &sandbox::ExecutionOptions {
            timeout: Some(EFFECT_DEADLINE),
            output_limit: Some(profile.max_output_bytes),
            live_stdout: None,
        },
        expected_runner,
        Some(workspace),
    )
}

/// Dispatches one effect: the kvist binary itself runs inside the effect
/// sandbox against a read-only staged-intent mount. The host never writes
/// component state for an effect; only the sandboxed applier touches the
/// filesystem. Sandbox infrastructure failures propagate to the caller.
fn dispatch_effect(
    profile: &AgentProfile,
    sandbox: &EffectSandbox<'_>,
    request: &AgentExecutionRequest<'_>,
    program: &str,
    arguments: &[String],
    staged_path: &Path,
) -> Result<crate::sandbox::ExecutionResult> {
    let mounts = effect_mounts(request.read_only_mounts, staged_path);
    let execution_request = effect_request(
        sandbox.config,
        request,
        &sandbox.probe.backend,
        program,
        arguments,
        &mounts,
        sandbox.workspace.suite.is_some(),
    );
    let options = crate::sandbox::ExecutionOptions {
        timeout: Some(
            sandbox
                .budget
                .operation_deadline(sandbox.steering.cancellation, EFFECT_DEADLINE)?,
        ),
        output_limit: Some(profile.max_output_bytes),
        live_stdout: None,
    };
    crate::sandbox::execute_task_effect(
        sandbox.config,
        execution_request,
        options,
        sandbox.expected_runner,
        sandbox.steering.cancellation,
        sandbox.workspace,
    )
}

/// Stages and applies every authorized effect, one sandbox request per effect.
///
/// The host stages each effect under the component state directory, dispatches
/// the in-sandbox `authoring-apply` invocation, and removes the staged file
/// once it is consumed. A confirmed pre-write rejection is returned to the
/// model; infrastructure failures and uncertain effects fail closed.
#[allow(clippy::too_many_arguments)]
fn apply_authoring_effects(
    profile: &AgentProfile,
    sandbox: &EffectSandbox<'_>,
    request: &AgentExecutionRequest<'_>,
    plan: &AuthoringPlan,
    turn: &ModelTurn,
    session_id: &str,
    live: &LiveRun,
    records: &mut Vec<EffectRecord>,
    tracker: &mut sav::loop_detection::ToolLoopTracker,
    accepted_generation: &mut sav::loop_detection::StreamLoopDetector,
) -> Result<Option<sav::loop_detection::ToolLoopReport>> {
    let (program, arguments) = effect_command(sandbox.config, sandbox.workspace.suite.is_some())?;
    let broker_policy = if sandbox.workspace.suite.is_some() {
        BrokerPolicy::contract_suite()
    } else {
        BrokerPolicy::default()
    };

    apply_authoring_effects_with(
        request,
        sandbox.workspace.root(),
        &broker_policy,
        plan,
        turn,
        session_id,
        live,
        sandbox.steering,
        records,
        Some(tracker),
        Some(accepted_generation),
        |staged_path| dispatch_effect(profile, sandbox, request, &program, &arguments, staged_path),
    )
}

#[allow(clippy::too_many_arguments)]
fn apply_authoring_effects_with(
    request: &AgentExecutionRequest<'_>,
    authoring_root: &Path,
    broker_policy: &BrokerPolicy,
    plan: &AuthoringPlan,
    turn: &ModelTurn,
    session_id: &str,
    live: &LiveRun,
    steering: &RunControls<'_>,
    records: &mut Vec<EffectRecord>,
    mut tracker: Option<&mut sav::loop_detection::ToolLoopTracker>,
    mut accepted_generation: Option<&mut sav::loop_detection::StreamLoopDetector>,
    mut dispatch: impl FnMut(&Path) -> Result<sandbox::ExecutionResult>,
) -> Result<Option<sav::loop_detection::ToolLoopReport>> {
    for effect in &plan.effects {
        if steering.cancellation.is_cancelled() {
            return Err(KvistError::Sav(ModelError::Cancelled));
        }
        if !steering.mailbox.dispatch_ready()? {
            break;
        }
        let raw = turn
            .tool_intents
            .iter()
            .find(|intent| intent.id == effect.call_id)
            .ok_or_else(|| KvistError::AuthoringEffectFailed {
                call_id: effect.call_id.clone(),
                reason: "the authorized effect lost its originating model intent".to_owned(),
            })?;
        let starting_revision = effect.edit_revision();
        // A reauthorized batch against a new revision is not a replay.
        let edit_action = starting_revision.map(|revision| sav::ToolIntent {
            id: raw.id.clone(),
            provider_id: None,
            name: effect.tool.clone(),
            arguments: serde_json::json!({
                "destination":effect.destination,
                "starting_revision":revision,
                "content_identity":effect.content_identity,
            }),
        });
        let tracked_action = edit_action.as_ref().unwrap_or(raw);
        if let Some(tracker) = tracker.as_deref_mut()
            && let Some(report) = tracker.propose(tracked_action, false)
        {
            return Ok(Some(report));
        }
        let before = if let Some(revision) = starting_revision {
            revision.strip_prefix("sha256:").map(str::to_owned)
        } else {
            progress::effect_revision(authoring_root, effect, broker_policy)?
        };
        let staged_path =
            authoring::apply::stage_intent(request.target_dir, session_id, effect, raw)?;
        let _staged = StagedIntentCleanup(staged_path.clone());
        for id in effect.calls() {
            live.record(
                &serde_json::json!({"type":"tool_dispatch","data":{
                    "call_id":id,"name":effect.tool
                }}),
                true,
            )?;
        }
        if steering.cancellation.is_cancelled() {
            return Err(KvistError::Sav(ModelError::Cancelled));
        }
        if !steering.mailbox.dispatch_ready()? {
            break;
        }
        let from = records.len();
        records.extend(effect.calls().map(|id| EffectRecord {
            call_id: id.to_owned(),
            tool: effect.tool.clone(),
            destination: effect.destination.clone(),
            applied: false,
            changed: false,
            revisions: None,
            uncertain: true,
            detail: "dispatch completion unknown; state may have mutated; do not replay".into(),
            timed_out: false,
            output_limit_exceeded: false,
            cancelled: false,
        }));
        let result = match dispatch(&staged_path) {
            Err(error) if error.is_authoring_pre_dispatch_failure() => {
                let detail = redact_bounded(&error.to_string(), steering.redactions, 2048);
                for retained in &mut records[from..] {
                    retained.uncertain = false;
                    retained.detail.clone_from(&detail);
                    live.record(
                        &serde_json::json!({"type":"tool_result","data":{
                            "call_id":retained.call_id,"name":retained.tool,
                            "applied":false,"uncertain":false,"timed_out":false,
                            "output_limit_exceeded":false,"not_executed":true,
                            "reason":detail,
                        }}),
                        true,
                    )?;
                }
                return Err(error);
            }
            other => other?,
        };
        let cancelled = result.cancelled;
        let record = summarize_effect(effect, result);
        for retained in &mut records[from..] {
            *retained = EffectRecord {
                call_id: retained.call_id.clone(),
                ..record.clone()
            };
        }
        for retained in &records[from..] {
            live.record(
                &serde_json::json!({"type":"tool_result","data":{
                    "call_id":retained.call_id,"name":retained.tool,"applied":retained.applied,
                    "uncertain":retained.uncertain,
                    "timed_out":retained.timed_out,"output_limit_exceeded":retained.output_limit_exceeded
                }}),
                true,
            )?;
            if !retained.applied {
                failure::effect(live, retained, cancelled, steering.redactions)?;
            }
        }
        if cancelled {
            return Err(KvistError::Sav(sav::Error::Cancelled));
        }
        if record.uncertain {
            return Ok(None);
        }
        let revisions = if record.applied
            && let Some(expected) = effect.content_identity.strip_prefix("sha256:")
            && progress::effect_revision(authoring_root, effect, broker_policy)?.as_deref()
                == Some(expected)
        {
            Some((before, expected.to_owned()))
        } else {
            None
        };
        let changed = revisions
            .as_ref()
            .is_some_and(|(before, after)| before.as_deref() != Some(after.as_str()));
        for retained in &mut records[from..] {
            retained.changed = changed;
            retained.revisions.clone_from(&revisions);
        }
        if changed {
            live.record(
                &serde_json::json!({"type":"authoring_file_changed","data":{
                    "call_id":effect.call_id,
                    "path":redact_bounded(&effect.destination, steering.redactions, 1024),
                    "elapsed_seconds":live.elapsed_seconds(),
                }}),
                true,
            )?;
        }
        if changed && let Some(detector) = accepted_generation.as_deref_mut() {
            *detector = sav::loop_detection::StreamLoopDetector::default();
        }
        if let Some(tracker) = tracker.as_deref_mut()
            && let Some(report) = tracker.observe(
                tracked_action,
                &sav::runtime::ToolOutcome {
                    exited: true,
                    status: Some(if record.applied { 0 } else { 1 }),
                    stdout: vec![],
                    stderr: record.detail.as_bytes().to_vec(),
                    timed_out: record.timed_out,
                    output_limit_exceeded: record.output_limit_exceeded,
                    cancelled: false,
                },
                false,
                if changed {
                    sav::loop_detection::ProgressEvidence::StateChanged
                } else {
                    sav::loop_detection::ProgressEvidence::None
                },
            )
        {
            return Ok(Some(report));
        }
    }
    Ok(None)
}

struct StagedIntentCleanup(PathBuf);
impl Drop for StagedIntentCleanup {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_file(&self.0)
            && error.kind() != io::ErrorKind::NotFound
        {
            tracing::warn!(%error,path=%self.0.display(),"could not remove staged authoring intent");
        }
    }
}

/// Reduces one effect dispatch result to a bounded evidence record.
fn summarize_effect(
    effect: &CheckedIntent,
    result: crate::sandbox::ExecutionResult,
) -> EffectRecord {
    let output = &result.output;
    let completed = !result.timed_out
        && !result.output_limit_exceeded
        && !result.cancelled
        && output.status.success();
    use authoring::apply::ApplyOutcome;
    let outcome = completed
        .then(|| authoring::apply::acknowledged_outcome(effect, &output.stdout))
        .flatten();
    let applied = outcome == Some(ApplyOutcome::Applied);
    let rejection = match outcome {
        Some(ApplyOutcome::StaleRevision) => Some("changed after authorization"),
        Some(ApplyOutcome::MissingDestination) => Some("is no longer present"),
        Some(ApplyOutcome::UnreadableRevision) => Some("is no longer bounded UTF-8 text"),
        Some(ApplyOutcome::Applied) | None => None,
    };
    let detail = if applied {
        String::new()
    } else if let Some(reason) = rejection {
        format!(
            "The edit target `{}` {reason}. None of the edits in this batch were written. Reread the file with `read_file` and submit corrected edits against the current content, or choose a different authorized approach if the target cannot be edited.",
            effect.destination
        )
    } else {
        let mut text = format!(
            "effect for `{}` -> {} exited with {:?}",
            effect.tool, effect.destination, output.status
        );
        if result.cancelled {
            text.push_str(" after cancellation");
        } else if result.timed_out {
            text.push_str(" after its wall-clock limit");
        } else if result.output_limit_exceeded {
            text.push_str(" after exceeding its output bound");
        } else if completed {
            text.push_str(" without a valid matching acknowledgment");
        }
        text.push_str("\nstate may have mutated; completion unconfirmed; do not replay");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        if !stdout.trim().is_empty() {
            text.push_str("\nstdout:\n");
            text.push_str(&stdout);
        }
        if !stderr.trim().is_empty() {
            text.push_str("\nstderr:\n");
            text.push_str(&stderr);
        }
        truncate_utf8(&mut text, 4096);
        text
    };
    EffectRecord {
        call_id: effect.call_id.clone(),
        tool: effect.tool.clone(),
        destination: effect.destination.clone(),
        applied,
        changed: false,
        revisions: None,
        uncertain: outcome.is_none(),
        detail,
        timed_out: result.timed_out,
        output_limit_exceeded: result.output_limit_exceeded,
        cancelled: result.cancelled,
    }
}

const BLOCKED_REPORT_PREFIX: &str = "KVIST_TASK_BLOCKED:";
const MAX_READ_ARGUMENT_CORRECTIONS: u8 = 2;
const MAX_CONTEXT_CORRECTIONS: u8 = 2;
const MAX_PROPOSAL_CORRECTIONS: u8 = 2;
const MAX_INFORMATION_CORRECTIONS: u8 = 2;
const MAX_RESULT_CORRECTIONS: u8 = 4;

/// The bounded reason a model turn or its effects produced no usable result.
#[derive(Clone)]
struct TurnFailure {
    /// Bounded, redactable failure diagnostic.
    reason: String,
    /// True when the model phase or an effect hit a wall-clock deadline.
    timed_out: bool,
    /// True when a response or effect exceeded its output bound.
    output_limit_exceeded: bool,
    /// True when the run was cancelled (SIGINT/SIGTERM) mid-effect.
    cancelled: bool,
    stop_reason: sav::runtime::StopReason,
    halt_scheduling: bool,
}

impl TurnFailure {
    fn blocked_information(reason: String) -> Self {
        Self {
            reason,
            stop_reason: sav::runtime::StopReason::Failed,
            timed_out: false,
            output_limit_exceeded: false,
            cancelled: false,
            halt_scheduling: false,
        }
    }

    fn from_kvist_error(error: &KvistError) -> Self {
        let (timed_out, output_limit_exceeded, cancelled) = match error {
            KvistError::Runtime(sav::runtime::Error::Cancelled) => (false, false, true),
            KvistError::Runtime(sav::runtime::Error::RunBudget {
                resource: sav::runtime::BudgetResource::WallTime,
                ..
            }) => (true, false, false),
            KvistError::Sav(model_error)
            | KvistError::AgentModelRequestFailed {
                source: model_error,
                ..
            } => match model_error {
                sav::Error::ModelTransportTimedOut
                | sav::Error::SlotAllocationTimedOut { .. }
                | sav::Error::TtftTimedOut { .. }
                | sav::Error::InterTokenCadenceTimedOut { .. } => (true, false, false),
                sav::Error::ModelResponseLimitExceeded { .. } => (false, true, false),
                sav::Error::ModelTransportCancelled | sav::Error::Cancelled => (false, false, true),
                _ => (false, false, false),
            },
            _ => (false, false, false),
        };
        Self {
            reason: error.to_string(),
            timed_out,
            output_limit_exceeded,
            cancelled,
            stop_reason: sequence::error_stop(error),
            halt_scheduling: cancelled
                || matches!(
                    error,
                    KvistError::AgentEvidenceFailed { .. }
                        | KvistError::Sav(ModelError::Observation { .. } | ModelError::Io { .. })
                        | KvistError::Runtime(
                            sav::runtime::Error::Recording { .. }
                                | sav::runtime::Error::Io(_)
                                | sav::runtime::Error::Control { .. }
                        )
                ),
        }
    }
}

fn context_deferred(reason: String) -> TurnFailure {
    TurnFailure {
        reason: format!("Context recovery allowance exhausted: {reason}"),
        timed_out: false,
        output_limit_exceeded: false,
        cancelled: false,
        stop_reason: sav::runtime::StopReason::Limit(sav::runtime::BudgetResource::Context),
        halt_scheduling: false,
    }
}

fn context_correction(
    live: &LiveRun,
    used: &mut u8,
    reason: &str,
    fresh: bool,
) -> Result<Option<String>> {
    let exhausted = *used >= MAX_CONTEXT_CORRECTIONS;
    if !exhausted {
        *used += 1;
    }
    let next = if fresh {
        "Continue from current file contents. Use a focused read or a smaller proposal for the next needed change."
    } else {
        "Use a smaller batch, shorter edit, or focused read/search page."
    };
    let notice = format!("{reason}\n{next}");
    live.record(
        &serde_json::json!({"type":"tool_recovery","data":{
            "kind":"context_budget","notice":notice,"fresh_context":fresh && !exhausted,
            "corrections_used":used,"exhausted":exhausted,"proposals_replayed":false
        }}),
        true,
    )?;
    if !exhausted && !live.presenting() {
        blad::diagnostic!("{notice}");
    }
    Ok((!exhausted).then_some(notice))
}

/// Executes a supervised task's model turn on the host and applies every
/// broker-authorized authoring effect inside the effect sandbox.
///
/// This is the brokered execution loop (ADR-0009): the model turn runs on the
/// host against a numeric loopback gateway and advertises the closed authoring
/// tool set; untrusted intents are reduced by [`crate::authoring`] into
/// capability-bound effects, and each effect is applied by the kvist binary
/// itself inside the effect sandbox. Dropped intents and unapplied effects
/// fail the turn (fail-closed); only a turn with no dropped intents and every
/// effect applied succeeds. A model command that does not target a loopback
/// gateway is refused: it is never executed on the host.
/// Builds the failure reason for a turn whose proposed intents were not
/// authorized and were therefore not applied.
fn drop_reason(dropped: &[DroppedIntent]) -> String {
    let mut reason = format!(
        "{} proposed intent(s) were not authorized and were not applied:\n",
        dropped.len()
    );
    for intent in dropped {
        reason.push_str(&format!(
            "- call {} (tool `{}`): {}\n",
            intent.call_id, intent.tool, intent.reason
        ));
    }
    reason.trim_end().to_owned()
}

/// Builds the failure reason for a turn whose authorized effects did not all
/// apply; partial application would misrepresent what the model requested.
fn apply_reason(effects: &[EffectRecord]) -> String {
    let mut reason = String::new();
    for record in effects.iter().filter(|record| record.uncertain) {
        reason.push_str(&format!(
            "- effect call {} (tool `{}` -> {}): {}\n",
            record.call_id, record.tool, record.destination, record.detail
        ));
    }
    reason.trim_end().to_owned()
}

pub fn execute_agent(
    profile: &AgentProfile,
    sandbox_config: &SandboxConfig,
    expected_runner: Option<&crate::sandbox::RunnerIdentity>,
    probe: Option<&crate::sandbox::SandboxProbe>,
    request: AgentExecutionRequest<'_>,
) -> Result<AgentRunResult> {
    execute_agent_with_controls(
        profile,
        sandbox_config,
        expected_runner,
        probe,
        request,
        false,
    )
}

/// Runs protected authoring with an optional separately authorized private control socket.
pub fn execute_agent_with_controls(
    profile: &AgentProfile,
    sandbox_config: &SandboxConfig,
    expected_runner: Option<&crate::sandbox::RunnerIdentity>,
    probe: Option<&crate::sandbox::SandboxProbe>,
    request: AgentExecutionRequest<'_>,
    allow_control: bool,
) -> Result<AgentRunResult> {
    execute_agent_in_sequence(
        profile,
        sandbox_config,
        expected_runner,
        probe,
        request,
        None,
        None,
        allow_control,
        &mut AuthoringSequence::new(profile)?,
    )
}

/// Runs protected authoring with caller-owned shared controls, without opening IPC.
pub fn execute_agent_controlled(
    profile: &AgentProfile,
    sandbox_config: &SandboxConfig,
    expected_runner: Option<&crate::sandbox::RunnerIdentity>,
    probe: Option<&crate::sandbox::SandboxProbe>,
    request: AgentExecutionRequest<'_>,
    controls: &sav::runtime::ControlMailbox,
    cancellation: &CancellationToken,
) -> Result<AgentRunResult> {
    execute_agent_inner(
        profile,
        sandbox_config,
        expected_runner,
        probe,
        request,
        None,
        None,
        controls,
        cancellation,
        false,
        &mut AuthoringSequence::with_cancellation(profile, cancellation.clone())?,
    )
}

pub(crate) struct VerificationRepair<'a> {
    pub(crate) prompt: &'a str,
    pub(crate) diagnostics: &'a str,
    pub(crate) allow_clean_referral: bool,
}

/// Continues the original protected authoring allowance during verification repair.
#[allow(clippy::too_many_arguments)]
pub(crate) fn execute_agent_in_sequence(
    profile: &AgentProfile,
    sandbox_config: &SandboxConfig,
    expected_runner: Option<&crate::sandbox::RunnerIdentity>,
    probe: Option<&crate::sandbox::SandboxProbe>,
    request: AgentExecutionRequest<'_>,
    repair: Option<VerificationRepair<'_>>,
    workspace: Option<sandbox::AuthoringWorkspace<'_>>,
    allow_control: bool,
    sequence: &mut AuthoringSequence,
) -> Result<AgentRunResult> {
    sequence.check_model()?;
    let cancellation = sequence.cancellation.clone();
    execute_agent_inner(
        profile,
        sandbox_config,
        expected_runner,
        probe,
        request,
        repair,
        workspace,
        &sav::runtime::ControlMailbox::default(),
        &cancellation,
        allow_control,
        sequence,
    )
}

#[allow(clippy::too_many_arguments)]
fn execute_agent_inner(
    profile: &AgentProfile,
    sandbox_config: &SandboxConfig,
    expected_runner: Option<&crate::sandbox::RunnerIdentity>,
    probe: Option<&crate::sandbox::SandboxProbe>,
    request: AgentExecutionRequest<'_>,
    repair: Option<VerificationRepair<'_>>,
    workspace: Option<sandbox::AuthoringWorkspace<'_>>,
    controls: &sav::runtime::ControlMailbox,
    cancellation: &CancellationToken,
    allow_control: bool,
    sequence: &mut AuthoringSequence,
) -> Result<AgentRunResult> {
    let workspace = workspace.unwrap_or(sandbox::AuthoringWorkspace {
        source: sandbox::TaskSource {
            project_dir: request.project_root,
            component_dir: request.target_dir,
        },
        suite: None,
    });
    let suite = workspace.suite;
    let authoring_root = workspace.root();
    let projected_root = (workspace.source.project_dir != request.project_root)
        .then(|| authoring_root.strip_prefix(workspace.source.project_dir))
        .transpose()
        .map_err(|_| KvistError::AgentEvidenceFailed {
            reason: "authoring root is outside the selected source projection".into(),
        })?;
    let mut tools = authoring::authoring_tool_definitions();
    let broker_policy = if suite.is_some() {
        tools.retain(|tool| tool.name != "request_dependency");
        BrokerPolicy::contract_suite()
    } else {
        BrokerPolicy::default()
    };
    let can_inspect_dependencies =
        suite.is_none() && request.role == crate::config::Role::Developer;
    if can_inspect_dependencies && sequence.dependency_sources.is_none() {
        let admission = expected_runner.zip(probe).map(|(runner, probe)| {
            (
                sandbox_config,
                crate::vendor_command::ProtectedCargoAdmission {
                    vcs: request.vcs_selection,
                    runner,
                    backend: &probe.backend,
                    policy_identity: request.policy_identity,
                },
            )
        });
        let mut sources = authoring::dependencies::DependencySources::select(
            request.project_root,
            cancellation,
            admission,
        )?;
        sources.add_local(sandbox_config, workspace.source)?;
        sources.add_benchmarks(workspace.source);
        sequence.dependency_sources = Some(sources);
    }
    let execution_prompt = repair
        .as_ref()
        .map_or(request.prompt, |repair| repair.prompt);
    sequence.current_log_path = None;
    sequence.last_stop = sav::runtime::StopReason::NoWork;
    sequence.defer_malformed_reads = false;
    sequence.needs_refinement = false;
    let timestamp = Timestamp::now().map_err(|source| KvistError::TaskClock { source })?;
    if repair.is_some()
        && suite.is_none()
        && let (Some(expected_runner), Some(probe)) = (expected_runner, probe)
    {
        preflight_authoring_effect(
            profile,
            sandbox_config,
            expected_runner,
            probe,
            &request,
            &timestamp,
            workspace,
        )?;
    }
    let choice = select_model_choice(profile, request.role, None)?;
    let effort = profile
        .thinking_effort
        .unwrap_or(crate::config::DEFAULT_ROLE_EFFORT);
    crate::run_reporting::skott_handoff(request.task_id, request.role.as_str(), &choice.model);
    blad::diagnostic!(
        "{}",
        redact_bounded(
            &format!(
                "Protected task `{}`: role `{}`, selected model `{}`, reasoning effort `{}`.",
                request.task_id,
                request.role.as_str(),
                choice.model,
                effort.as_str()
            ),
            &profile.redaction_values,
            1024,
        )
    );

    tracing::info!(
        task_id = %request.task_id,
        role = ?request.role,
        model = %choice.model,
        "executing agent model turn on host (effect sandbox reserved)"
    );

    let logs_dir = ensure_logs_directory(request.target_dir)?;

    let session_stem = session_stem(request.task_id, &timestamp);
    let (session_id, log_path, mut log_file) = create_run_log(&logs_dir, &session_stem)?;
    sequence.current_log_path = Some(log_path.clone());

    tracing::debug!(
        task_id = %request.task_id,
        model = %choice.model,
        log_path = %log_path.display(),
        timeout_seconds = ?profile.timeout_seconds,
        "prepared host-side agent model turn"
    );
    let runs_dir = request.target_dir.join(".kvist").join("runs");
    ensure_real_directory(&runs_dir, "create live run directory")?;
    let live_path = runs_dir.join(format!("{session_id}.events.jsonl"));
    let live = LiveRun::create(
        &live_path,
        &session_id,
        request.task_id,
        &choice.model,
        &profile.redaction_values,
    )?;
    if let Some(resolved) = &profile.resolved_profile {
        live.record(
            &serde_json::json!({"type":"profile_selected","data":{
                "profile":resolved.name,"source":resolved.source,"digest":resolved.digest,
                "kind":"native","model":choice.model,"role":request.role.as_str(),
                "reasoning_effort":effort.as_str()
            }}),
            true,
        )?;
    }
    let redactions = redaction_values(profile, sandbox_config);
    let mut history =
        RunHistory::start(&request, &session_id, &redactions, profile.max_output_bytes)?;
    controls.begin_run()?;
    let steering = RunControls {
        mailbox: controls,
        cancellation,
        live: &live,
        redactions: &redactions,
    };
    let mut current_turn: Option<RunTurn> = None;
    let mut information_blocked = false;
    let mut stalled_authoring = false;
    let mut verify_existing = false;
    let allow_existing = repair.is_none() && sequence.allow_existing_verification;
    let AuthoringSequence {
        model_wall: budget,
        tokens,
        recovery,
        tools: tool_tracker,
        generation: accepted_generation,
        corrections_used,
        provider_grammar_corrected,
        read_argument_corrections,
        dependency_sources,
        defer_malformed_reads,
        context_corrections,
        proposal_corrections,
        tool_interventions,
        projected_revisions,
        refinement_guidance,
        ..
    } = sequence;
    let no_dependencies = authoring::dependencies::DependencySources::default();
    let dependency_sources = if can_inspect_dependencies || suite.is_some() {
        dependency_sources.as_ref().unwrap_or(&no_dependencies)
    } else {
        &no_dependencies
    };
    let outcome: Result<Option<TurnFailure>> = (|| {
        let _server = if allow_control {
            let server = sav::observation::bind_runtime_controls(controls, cancellation)?;
            live.control_path(server.path());
            Some(server)
        } else {
            None
        };
        let mut task_context = context::system_context(
            &request,
            choice.system_prompt.as_deref().unwrap_or_default(),
        )?;
        if suite.is_some() {
            task_context.add_contract_harness(workspace.source, request.prompt)?;
        } else if can_inspect_dependencies {
            task_context.add_dependency_sources(dependency_sources, execution_prompt)?;
        }
        task_context.add_public_api(dependency_sources, execution_prompt)?;
        if let Some(repair) = &repair {
            task_context.add_verification_diagnostics(repair)?;
        } else if let Some(guidance) = refinement_guidance.as_deref() {
            task_context.add_refinement(guidance, execution_prompt)?;
        }
        if allow_existing {
            task_context.allow_existing_verification(execution_prompt)?;
        }
        if let Some(reason) =
            task_context.missing_required_read(authoring_root, &broker_policy, dependency_sources)
        {
            let reason = redact_bounded(&reason, &redactions, 2048);
            live.record(
                &serde_json::json!({"type":"required_input_unavailable","data":{
                    "notice":reason,
                }}),
                true,
            )?;
            information_blocked = true;
            return Ok(Some(TurnFailure::blocked_information(reason)));
        }
        live.record(
            &serde_json::json!({"type":"task_context_prepared","data":{
                "message_bytes":task_context.message_bytes,
                "read_only_artifacts":task_context.documents.len()
            }}),
            true,
        )?;
        blad::diagnostic!(
            "Task brief and original instructions: {} bytes ({} KiB limit; tool schemas and framing separate).",
            task_context.message_bytes,
            context::MAX_INITIAL_MESSAGE_KIB
        );
        let capacity_model = choice.capacity_model()?;
        let mut conversation = sav::runtime::AgentSession::new(
            sav::runtime::ModelIdentity {
                id: choice.model.clone(),
                model: capacity_model.model.clone(),
            },
            effort,
            tools,
            task_context.system,
        );
        conversation.begin_task(execution_prompt);
        let initial_request = conversation.next_request().ok_or_else(|| {
            KvistError::Runtime(sav::runtime::Error::InvalidModelTurn {
                reason: "protected conversation lost its original task".into(),
            })
        })?;
        let (mut context, mut reserve) = startup::model_context(
            &capacity_model,
            &initial_request,
            budget,
            cancellation,
            &live,
            &redactions,
        )?;
        let mut post_load_probe_pending = context.capacity_source() != "provider";
        let remaining = budget.model_deadline(cancellation)?;
        let request_deadline = choice.native.as_ref().map_or(remaining, |native| {
            remaining.min(Duration::from_secs(native.deadline_secs))
        });
        live.present(&serde_json::json!({"type":"workspace_context","data":{
            "limit":context.limit_tokens(),"source":context.capacity_source()
        }}));
        live.record(
            &serde_json::json!({"type":"execution_limits","data":{
                "task_timeout_seconds":profile.timeout_seconds,
                "request_deadline_seconds":request_deadline.as_secs_f64(),
                "effect_deadline_seconds":EFFECT_DEADLINE.as_secs(),
                "max_response_bytes":profile.max_output_bytes
            }}),
            true,
        )?;
        blad::diagnostic!(
            "Execution limits: task timeout {}; per-request deadline at most {:.1}s; per-effect deadline at most {}s; response limit {} bytes (includes protocol overhead and reasoning, not just visible text).",
            budget.label(),
            request_deadline.as_secs_f64(),
            EFFECT_DEADLINE.as_secs(),
            profile.max_output_bytes,
        );

        let mut generations = 0u64;
        let mut model_attempts = 0;
        let mut observed_paths = std::collections::BTreeSet::new();
        let mut report_evidence = std::collections::BTreeSet::new();
        let mut report_baselines = std::collections::BTreeMap::new();
        let mut last_action_label = "init".to_owned();
        let mut progress_since_rollover = true;
        let mut focus = progress::Focus::new(Instant::now());
        let mut budget_feedback: Option<String> = None;
        let mut blocker_corrected = false;
        let mut no_edit_corrected = false;
        let mut result_corrections = 0;
        let mut information_corrections = 0;
        let mut inspected_file = false;
        let is_tty = std::io::IsTerminal::is_terminal(&std::io::stderr());
        let correct_generation = |report: sav::loop_detection::RepetitionReport,
                                  recovery: &mut sav::loop_detection::RecoveryBudget,
                                  corrections_used: &mut u8,
                                  conversation: &mut sav::runtime::AgentSession,
                                  context: &mut sav::runtime::ContextManager,
                                  reserve: u32,
                                  last_file_rejection: Option<&str>|
         -> Result<Option<TurnFailure>> {
            let Some(step) = recovery.take() else {
                live.record(
                    &serde_json::json!({"type":"generation_stalled","data":{
                        "report":report,"proposals_executed":false
                    }}),
                    true,
                )?;
                let mut reason = format!(
                    "Generation stalled after the shared correction allowance was exhausted ({report}). No discarded tool calls ran; earlier confirmed changes are retained. Before retrying, inspect the last failed tool or verification result and narrow the next step, or select a different authorized model."
                );
                if let Some(rejection) = last_file_rejection {
                    reason.push_str("\nLast file proposal rejected before writing: ");
                    reason.push_str(rejection);
                }
                return Ok(Some(TurnFailure {
                    stop_reason: sav::runtime::StopReason::Stalled,
                    reason,
                    timed_out: false,
                    output_limit_exceeded: false,
                    cancelled: false,
                    halt_scheduling: false,
                }));
            };
            let fresh_context = step.attempt == step.limit;
            let mut feedback = format!(
                "Detected repetitive generation ({report}). Recovery {}/{}: the incomplete \
                 response was discarded before dispatch. Take one focused step for the selected \
                 requirement: inspect a specific missing fact, make a justified edit, or report \
                 the concrete blocker.",
                step.attempt, step.limit,
            );
            if fresh_context {
                conversation.restart_context(execution_prompt, None);
                context.clear_history();
                feedback.push_str(" Use the current file contents as your baseline.");
                if last_file_rejection.is_some() {
                    feedback.push_str(
                        " For the next edit, read the relevant range and submit a small, exact replacement.",
                    );
                }
            }
            *corrections_used = corrections_used.saturating_add(1);
            live.record(
                &serde_json::json!({"type":"generation_recovery","data":{
                    "report":report,"attempt":step.attempt,"limit":step.limit,
                    "proposals_executed":false,"response_reserve":reserve,
                    "fresh_context":fresh_context,"feedback":feedback
                }}),
                true,
            )?;
            blad::diagnostic!("{}", redact_bounded(&feedback, &redactions, 4096));
            conversation.push_user(feedback);
            Ok(None)
        };

        loop {
            if let Some(turn) = current_turn.take() {
                history.record(&turn)?;
                if !turn.effects.iter().any(|effect| effect.changed) {
                    focus.note_turn();
                }
            }
            if cancellation.is_cancelled() || controls.is_shutdown() {
                return Err(KvistError::Sav(ModelError::Cancelled));
            }
            budget.model_deadline(cancellation)?;
            if steering.deliver(&mut conversation)? {
                model_attempts = 0;
                progress_since_rollover = true;
                focus.reset(Instant::now());
            }
            if let Some(action) = focus.at_boundary(Instant::now()) {
                action.apply(
                    &focus,
                    &live,
                    &mut conversation,
                    execution_prompt,
                    &task_context.refocus_brief,
                    &redactions,
                )?;
                if action == progress::Refocus::Exhausted {
                    stalled_authoring = true;
                    return Ok(Some(TurnFailure {
                        reason: format!(
                            "no confirmed file change after {} refocus restarts; observed this run: {} successful inspections, {} other read or revision results, {} applied effects; last action: {last_action_label}. Last write rejection: {}.",
                            focus.restarts(),
                            history.inspections,
                            history.reads - history.inspections,
                            history.edits,
                            focus.last_write_rejection().unwrap_or("none")
                        ),
                        stop_reason: sav::runtime::StopReason::Stalled,
                        timed_out: false,
                        output_limit_exceeded: false,
                        cancelled: false,
                        halt_scheduling: false,
                    }));
                }
                if action != progress::Refocus::Nudge {
                    if let Some(notice) = budget_feedback.as_ref() {
                        conversation.push_user(notice.clone());
                    }
                    context.clear_history();
                    model_attempts = 0;
                    progress_since_rollover = false;
                }
                if allow_existing && history.edits == 0 {
                    conversation.push_user(
                        "If focused inspection shows the named work already exists, call \
                         `report_result` alone with `evidence: []` for host verification. \
                         Do not edit just to trigger the checks.",
                    );
                }
                last_action_label = "task refocus".into();
            }

            // 1. The model turn runs on the host: numeric loopback gateway only,
            //    liveness-probed, transient availability failures retried in the
            //    shared budget. Streamed deltas are redacted with the same values
            //    as the durable log.
            generations = generations.saturating_add(1);
            let operation = sav::runtime::Operation::start(cancellation, controls)?;
            let preparation_started = Instant::now();
            let (model_request, compaction) = match conversation
                .prepare_request(&mut context, reserve)
            {
                Ok(Some(request)) => request,
                Ok(None) => {
                    return Err(sav::runtime::Error::InvalidModelTurn {
                        reason: "protected conversation lost its original task".into(),
                    }
                    .into());
                }
                Err(error @ sav::runtime::Error::ContextBudget { .. }) => {
                    let Some(notice) =
                        context_correction(&live, context_corrections, &error.to_string(), true)?
                    else {
                        return Ok(Some(context_deferred(error.to_string())));
                    };
                    conversation.restart_context(execution_prompt, None);
                    context.clear_history();
                    if let Some(feedback) = budget_feedback.as_ref() {
                        conversation.push_user(feedback.clone());
                    }
                    conversation.push_user(notice);
                    model_attempts = 0;
                    continue;
                }
                Err(error) => return Err(error.into()),
            };
            if let Some(compaction) = compaction {
                let preparation_seconds = preparation_started.elapsed().as_secs_f64();
                let notice = format!(
                    "Context compaction {}: condensed {} completed turn groups (local preparation {preparation_seconds:.3}s).",
                    context.compactions(),
                    compaction.compacted_turns
                );
                live.record(&serde_json::json!({"type":"context_compaction","data":{"completed_groups":compaction.compacted_turns,"compactions":context.compactions(),"lossy":true,"canonical_evidence":false,"preparation_seconds":preparation_seconds,"notice":notice}}),true)?;
                blad::diagnostic!("{notice}");
            }
            let est_input = sav::runtime::context::estimate_request(&model_request);
            // One rich status line, rewritten in place every turn so the
            // output shows the latest turn count, reads, edits, files, elapsed
            // and remaining time instead of a fresh "Starting inference" line
            // per turn. A terminal gets a line-clear so a shorter update cannot
            // leave stale characters; a piped stream gets a bare carriage
            // return that the capturing workspace collapses to the final update.
            {
                let total_reads = history.reads;
                let total_edits = history.edits;
                let unique_files = if observed_paths.len() == 4096 {
                    "4096+".to_owned()
                } else {
                    observed_paths.len().to_string()
                };
                let elapsed = budget.started.elapsed().as_secs_f64();
                let rem = budget.remaining_limit().map_or_else(String::new, |left| {
                    format!(" ({:.0}s task time left)", left.as_secs_f64())
                });
                let line = format!(
                    "⟳ Turn {} │ ~{:.1}k in ({:.1}k rsv) │ reads: {} ({} files) · edits: {} │ last: {} │ {:.1}s{}",
                    generations,
                    est_input as f64 / 1000.0,
                    reserve as f64 / 1000.0,
                    total_reads,
                    unique_files,
                    total_edits,
                    last_action_label,
                    elapsed,
                    rem,
                );
                if live.presenting() {
                    live.present(&serde_json::json!({"type":"workspace_turn","data":generations}));
                } else if is_tty {
                    eprint!("\r\x1b[2K  {line}");
                } else {
                    eprint!("\r{line}");
                }
                let _ = std::io::Write::flush(&mut std::io::stderr());
            }
            let inspected_guidance = std::sync::atomic::AtomicBool::new(false);
            let generated = execute_host_turn(
                &choice,
                profile,
                &request,
                budget,
                &redactions,
                &model_request,
                context.limit_tokens(),
                operation.token(),
                &live,
                &mut model_attempts,
                tokens,
                Some(generation::Controls {
                    mailbox: controls,
                    interrupted: &inspected_guidance,
                }),
            );
            // Retain a completed turn before validation, controls, or any
            // effect/error path can exit the owner.
            if let Ok(turn) = &generated {
                current_turn = Some(RunTurn {
                    turn: turn.clone(),
                    reads: vec![],
                    effects: vec![],
                    drops: vec![],
                    surfaced_decisions: vec![],
                    accepted_requests: vec![],
                    result_report: None,
                });
                tokens.check()?;
            }
            if cancellation.is_cancelled() || controls.is_shutdown() {
                return Err(KvistError::Sav(ModelError::Cancelled));
            }
            if (operation.was_steered()
                || controls.has_pending()
                || inspected_guidance.load(std::sync::atomic::Ordering::Relaxed))
                && (generated.is_ok()
                    || matches!(
                        &generated,
                        Err(KvistError::Sav(
                            ModelError::ModelTransportCancelled
                                | ModelError::RepetitiveGeneration { .. }
                        ))
                    ))
            {
                live.record(&serde_json::json!({"type":"generation_interrupted","data":{"reason":"guidance","generation":generations}}),true)?;
                if let Ok(turn) = generated
                    && turn.finish_reason != sav::FinishReason::Length
                {
                    if let Err(error) = sav::runtime::validate_turn(&turn) {
                        let exhausted = *proposal_corrections >= MAX_PROPOSAL_CORRECTIONS;
                        live.record(&serde_json::json!({"type":"tool_recovery","data":{
                            "kind":"invalid_model_turn","exhausted":exhausted,"proposals_executed":false,
                            "reason":error.to_string()
                        }}), true)?;
                        if exhausted {
                            return Ok(Some(TurnFailure {
                                reason: format!(
                                    "Invalid model turn after the proposal correction allowance was exhausted: {error}"
                                ),
                                timed_out: false,
                                output_limit_exceeded: false,
                                cancelled: false,
                                stop_reason: sav::runtime::StopReason::Stalled,
                                halt_scheduling: false,
                            }));
                        }
                        *proposal_corrections += 1;
                        conversation.push_user(format!(
                            "The previous model turn was rejected: {error}. No proposal ran. Return a valid focused tool turn or a concrete result."
                        ));
                        continue;
                    }
                    live.propose_tools(&turn.tool_intents, &redactions);
                    conversation.apply_assistant(turn.clone());
                    steering.skip_calls(turn.tool_intents.iter(), &[], &mut conversation)?;
                }
                drop(operation);
                continue;
            }
            drop(operation);
            let turn = match generated {
                Ok(turn) => {
                    budget_feedback = None;
                    turn
                }
                Err(
                    KvistError::Sav(ModelError::ModelContextExceeded)
                    | KvistError::AgentModelRequestFailed {
                        source: ModelError::ModelContextExceeded,
                        ..
                    },
                ) if progress_since_rollover => {
                    let reason = format!(
                        "Provider rejected generation {generations} at the current context size. No new call ran."
                    );
                    let Some(notice) =
                        context_correction(&live, context_corrections, &reason, true)?
                    else {
                        return Ok(Some(context_deferred(reason)));
                    };
                    progress_since_rollover = false;
                    reserve = startup::reprobe_capacity(
                        &capacity_model,
                        &mut context,
                        reserve,
                        budget,
                        cancellation,
                        &live,
                        "overflow",
                    )?;
                    post_load_probe_pending = false;
                    budget.model_deadline(cancellation)?;
                    live.record(&serde_json::json!({"type":"context_rollover","data":{
                        "previous_generation":generations, "completed_turns":history.turns,
                        "context_limit":context.limit_tokens(), "source":context.capacity_source(),
                        "proposals_replayed":false
                    }}), true)?;
                    blad::diagnostic!(
                        "Provider context exhausted after generation {generations}; opening a fresh conversation for the same task."
                    );
                    conversation.restart_context(execution_prompt, None);
                    if let Some(feedback) = budget_feedback.as_ref() {
                        conversation.push_user(feedback.clone());
                    }
                    conversation.push_user(notice);
                    conversation.push_user(
                        "Continue from current file contents. Read the relevant range in the \
                         next file named in the brief, then take one focused step.",
                    );
                    context.clear_history();
                    model_attempts = 0;
                    last_action_label = "context rollover".into();
                    continue;
                }
                Err(KvistError::Sav(ModelError::RepetitiveGeneration { report })) => {
                    if let Some(failure) = correct_generation(
                        report,
                        recovery,
                        corrections_used,
                        &mut conversation,
                        &mut context,
                        reserve,
                        focus.last_write_rejection(),
                    )? {
                        return Ok(Some(failure));
                    }
                    model_attempts = 0;
                    last_action_label = "generation correction".into();
                    continue;
                }
                Err(KvistError::Sav(ModelError::ModelProviderGrammarError)) => {
                    budget.model_deadline(cancellation)?;
                    tokens.check()?;
                    history.discard_answer();
                    let step = (!*provider_grammar_corrected)
                        .then(|| recovery.take())
                        .flatten();
                    let Some(step) = step else {
                        let detail = if *provider_grammar_corrected {
                            "after the focused fresh-context correction"
                        } else {
                            "with no shared correction allowance remaining"
                        };
                        return Ok(Some(TurnFailure {
                            reason: format!(
                                "The llama-server grammar engine failed during generation {detail}. \
                                 No calls from the failed turn ran; earlier confirmed changes are retained. \
                                 Inspect the llama-server log or select another authorized model before retrying."
                            ),
                            timed_out: false,
                            output_limit_exceeded: false,
                            cancelled: false,
                            stop_reason: sav::runtime::StopReason::Failed,
                            halt_scheduling: false,
                        }));
                    };
                    let notice = "llama-server grammar failure: discarding this turn and making one focused correction in fresh context.";
                    live.record(
                        &serde_json::json!({"type":"context_rollover","data":{
                            "reason":"provider_grammar_failure","notice":notice,
                            "previous_generation":generations,"completed_turns":history.turns,
                            "correction":step.attempt,"proposals_replayed":false
                        }}),
                        true,
                    )?;
                    blad::diagnostic!("{notice}");
                    *provider_grammar_corrected = true;
                    *corrections_used = corrections_used.saturating_add(1);
                    conversation.restart_context(execution_prompt, None);
                    conversation.push_user(
                        "The server could not finish the previous generation. None of that turn's \
                         tool calls ran. Use the retained observations and confirmed workspace state. \
                         Take one concrete authorized step with a small tool call, or give a brief final \
                         answer if the work is ready."
                            .to_owned(),
                    );
                    context.clear_history();
                    model_attempts = 0;
                    progress_since_rollover = false;
                    focus.reset(Instant::now());
                    last_action_label = "provider grammar correction".into();
                    continue;
                }
                Err(source) => {
                    tracing::warn!(
                        task_id = %request.task_id,
                        %source,
                        "agent model turn failed"
                    );
                    if transient_model_failure(&source) {
                        return Err(source);
                    }
                    let failure = TurnFailure::from_kvist_error(&source);
                    if failure.cancelled {
                        return Err(source);
                    }
                    return Ok(Some(failure));
                }
            };
            if turn.finish_reason == sav::FinishReason::Length {
                let step = recovery.take();
                live.record(
                    &serde_json::json!({"type":"model_length_correction","data":{
                        "attempt":step.map(|step| step.attempt),
                        "proposals_executed":false,"provisional_output_discarded":true
                    }}),
                    true,
                )?;
                let Some(step) = step else {
                    return Ok(Some(TurnFailure {
                        reason: "Model generation reached the provider's output-token limit (`length`) after the available corrections. No truncated tool calls ran; earlier confirmed changes are retained.".into(),
                        timed_out: false,
                        output_limit_exceeded: false,
                        cancelled: false,
                        stop_reason: sav::runtime::StopReason::Stalled,
                        halt_scheduling: false,
                    }));
                };
                *corrections_used = corrections_used.saturating_add(1);
                blad::diagnostic!(
                    "Model output was truncated. Discarding the incomplete turn and refocusing in fresh context (correction {}/{}).",
                    step.attempt,
                    step.limit,
                );
                conversation.restart_context(execution_prompt, None);
                context.clear_history();
                conversation.push_user(
                    "The previous generation hit the provider's output-token limit before its \
                     calls ran. Earlier confirmed edits remain in place. Check the relevant \
                     range and submit one small, complete change, or call `report_result` with \
                     a confirmed change if the work is ready."
                        .to_owned(),
                );
                model_attempts = 0;
                focus.reset(Instant::now());
                last_action_label = "output-token correction".into();
                continue;
            }
            sav::runtime::validate_turn(&turn)?;
            if post_load_probe_pending && !turn.tool_intents.is_empty() {
                post_load_probe_pending = false;
                reserve = startup::reprobe_capacity(
                    &capacity_model,
                    &mut context,
                    reserve,
                    budget,
                    cancellation,
                    &live,
                    "post_load",
                )?;
            }
            let turn_index = history.turns;
            let current = current_turn
                .as_mut()
                .ok_or_else(|| KvistError::AgentEvidenceFailed {
                    reason: "completed model turn was not retained".into(),
                })?;
            model_attempts = 0;

            live.propose_tools(&turn.tool_intents, &redactions);
            let read_page_bytes = match tool_budget::page_budget(
                &model_request,
                &initial_request,
                &turn,
                &context,
                reserve,
            ) {
                Ok(bytes) => bytes,
                Err(rejected) => {
                    let Some(notice) = context_correction(
                        &live,
                        context_corrections,
                        &rejected.reason,
                        rejected.fits_fresh,
                    )?
                    else {
                        return Ok(Some(context_deferred(rejected.reason)));
                    };
                    if rejected.fits_fresh {
                        conversation.restart_context(execution_prompt, None);
                        context.clear_history();
                    }
                    budget_feedback = Some(notice.clone());
                    conversation.push_user(notice);
                    last_action_label = "tool context budget correction".into();
                    continue;
                }
            };

            // Feed the assistant message back so the model observes its own output.
            conversation.apply_assistant(turn.clone());
            if controls.has_pending() {
                steering.skip_calls(turn.tool_intents.iter(), &[], &mut conversation)?;
                continue;
            }

            // 2. Broker: reduce untrusted intents to capability-bound effects.
            let plan = authoring::authorize_turn_with_context(
                authoring_root,
                &turn,
                &broker_policy,
                &task_context.documents,
                dependency_sources,
            );
            current.drops = plan.dropped.clone();
            live.record(&serde_json::json!({"type":"broker_decision","data":{
            "reads":plan.reads.len(),
            "authorized_effects":plan.effects.len(),"denied_intents":plan.dropped.len(),
            "decisions":plan.decisions.len(),"dependency_requests":plan.dependency_requests.len(),
            "information_request":plan.information_request.is_some()
        }}), true)?;

            if let Some(request) = plan.information_request {
                if !controls.finish_if_idle()? {
                    progress::interrupt_batch(current, &steering, &mut conversation)?;
                    continue;
                }
                let request = authoring::InformationRequest {
                    need: redact_bounded(&request.need, &redactions, 512),
                    checked: redact_bounded(&request.checked, &redactions, 1024),
                    unblocks: redact_bounded(&request.unblocks, &redactions, 512),
                };
                live.record(
                    &serde_json::json!({"type":"information_requested","data":{
                        "request":request,"proposals_executed":false,"advisory":true,
                    }}),
                    true,
                )?;
                information_blocked = true;
                stalled_authoring = true;
                return Ok(Some(TurnFailure::blocked_information(format!(
                    "Information requested by the agent (advisory):\n\nNeed: {}\n\nChecked: {}\n\nUnblocks: {}\n\nProvide the answer through approved authoring guidance or supply the artifact within broker scope before retrying.",
                    crate::presentation::literal(&request.need),
                    crate::presentation::literal(&request.checked),
                    crate::presentation::literal(&request.unblocks),
                ))));
            }

            if let Some(revision) = plan
                .reads
                .iter()
                .find(|read| read.outcome == ReadOutcome::InformationRevision)
            {
                let exhausted = information_corrections >= MAX_INFORMATION_CORRECTIONS;
                live.record(
                    &serde_json::json!({"type":"tool_recovery","data":{
                        "kind":"information_revision","exhausted":exhausted,"proposals_executed":false,
                    }}),
                    true,
                )?;
                if exhausted {
                    return Ok(Some(TurnFailure {
                        reason: format!(
                            "Information request format correction allowance exhausted: {}",
                            revision.content
                        ),
                        timed_out: false,
                        output_limit_exceeded: false,
                        cancelled: false,
                        stop_reason: sav::runtime::StopReason::Stalled,
                        halt_scheduling: false,
                    }));
                }
                information_corrections += 1;
                steering.skip_calls_with_reason(
                    turn.tool_intents.iter(),
                    &mut conversation,
                    &revision.content,
                )?;
                current.reads.push(revision.clone());
                last_action_label = "information request correction".into();
                continue;
            }

            let malformed_read = plan
                .reads
                .iter()
                .find(|read| read.outcome == ReadOutcome::ArgumentRevision);
            if let Some(read) = malformed_read
                && plan.dropped.is_empty()
            {
                progress::reject_malformed_read_batch(
                    current,
                    &plan.reads,
                    &steering,
                    &mut conversation,
                )?;
                let exhausted = *read_argument_corrections >= MAX_READ_ARGUMENT_CORRECTIONS;
                let refocus = !exhausted && *read_argument_corrections != 0;
                let notice = if exhausted {
                    format!(
                        "Protected read argument correction allowance exhausted: {}: {}",
                        read.tool, read.content
                    )
                } else {
                    *read_argument_corrections += 1;
                    format!(
                        "Correcting {} arguments ({}/{}): {}",
                        read.tool,
                        *read_argument_corrections,
                        MAX_READ_ARGUMENT_CORRECTIONS,
                        read.content
                    )
                };
                live.record(
                    &serde_json::json!({"type":"tool_recovery","data":{
                        "kind":"read_argument_revision","notice":notice,
                        "corrections_used":*read_argument_corrections,"exhausted":exhausted,
                        "fresh_context":refocus
                    }}),
                    true,
                )?;
                if exhausted {
                    *defer_malformed_reads = repair.is_none() && history.edits == 0;
                    stalled_authoring = true;
                    return Ok(Some(TurnFailure {
                        reason: notice,
                        stop_reason: sav::runtime::StopReason::Stalled,
                        timed_out: false,
                        output_limit_exceeded: false,
                        cancelled: false,
                        halt_scheduling: false,
                    }));
                }
                if !live.presenting() {
                    blad::diagnostic!("{notice}");
                }
                if refocus {
                    conversation.restart_context(execution_prompt, None);
                    context.clear_history();
                    conversation.push_user(format!(
                        "Kvist refocus: {}",
                        redact_bounded(&task_context.refocus_brief, &redactions, 4096)
                    ));
                }
                let example = if suite.is_some() {
                    "contract.rs"
                } else {
                    "src/lib.rs"
                };
                conversation.push_user(format!(
                    "The rejected batch did not run. Use an actual path from `list_files` or an exact artifact alias. \
                     Examples: `read_file` {{\"path\":\"{example}\",\"start_line\":1,\"end_line\":20}}, \
                     `search_files` {{\"path\":\"{example}\",\"query\":\"fn \"}}. Use one literal query, not regex. \
                     If a required artifact is inaccessible, call `request_information` alone."
                ));
                last_action_label = "read argument correction".into();
                continue;
            }

            if plan.result_call.is_some() {
                let intent = &turn.tool_intents[0];
                let report = if turn.tool_intents.len() == 1 {
                    authoring::report::ResultReport::parse(intent).and_then(|report| {
                        report.markdown(
                            &report_evidence,
                            allow_existing && inspected_file && history.edits == 0,
                        )
                    })
                } else {
                    Err("Call `report_result` alone after your changes have completed.".into())
                };
                match report {
                    Ok((answer, existing)) => {
                        if !controls.finish_if_idle()? {
                            progress::interrupt_batch(current, &steering, &mut conversation)?;
                            continue;
                        }
                        live.record(&serde_json::json!({"type":"result_report","data":{
                            "call_id":intent.id,"report":redact_bounded(&answer, &redactions, 32768),
                            "verification":"host_required", "verify_existing":existing,
                        }}), true)?;
                        verify_existing = existing;
                        current.result_report = Some((intent.id.clone(), answer));
                        break;
                    }
                    Err(reason) => {
                        if result_corrections >= MAX_RESULT_CORRECTIONS {
                            return Ok(Some(TurnFailure {
                                reason: format!(
                                    "Result report correction allowance exhausted: {reason}"
                                ),
                                timed_out: false,
                                output_limit_exceeded: false,
                                cancelled: false,
                                stop_reason: sav::runtime::StopReason::Stalled,
                                halt_scheduling: false,
                            }));
                        }
                        result_corrections += 1;
                        let feedback = redact_bounded(
                            &format!("Result not submitted: {reason}"),
                            &redactions,
                            320,
                        );
                        for intent in &turn.tool_intents {
                            let message = if intent.name == authoring::report::NAME {
                                current.reads.push(ReadRecord {
                                    call_id: intent.id.clone(),
                                    tool: intent.name.clone(),
                                    path: "result-revision".into(),
                                    content: feedback.clone(),
                                    outcome: ReadOutcome::ResultRevision,
                                });
                                &feedback
                            } else {
                                "not executed: `report_result` must be submitted alone"
                            };
                            steering.skip_calls_with_reason(
                                std::iter::once(intent),
                                &mut conversation,
                                message,
                            )?;
                        }
                        continue;
                    }
                }
            }

            // 2a. An impactful, uncovered decision pauses the run for the human
            //     before any effect applies: record each surfaced decision as durable
            //     evidence and stop the run without applying this turn's effects. A
            //     decision takes precedence over a dropped intent so a decision-worthy
            //     issue is never masked by a turn failure; the turn still records the
            //     dropped intents for the evidence trail.
            if malformed_read.is_none() && !plan.decisions.is_empty() {
                let mut recorded = Vec::with_capacity(plan.decisions.len());
                for (index, decision) in plan.decisions.iter().enumerate() {
                    let identity = format!("{session_id}:{turn_index}:{index}");
                    let path = record_decision_evidence(
                        request.target_dir,
                        decision,
                        &redactions,
                        &identity,
                    )?;
                    tracing::info!(
                        task_id = %request.task_id,
                        path = %path.display(),
                        decision = %decision.call_id,
                        "surfaced a decision worthy of intervention; pausing run for the human"
                    );
                    recorded.push(decision.clone());
                }
                current.surfaced_decisions = recorded;
                current.accepted_requests = plan.dependency_requests.clone();
                return Ok(None);
            }

            if !plan.dropped.is_empty() {
                for dropped in &plan.dropped {
                    focus.note_file_rejection(&dropped.tool, &dropped.reason, &redactions);
                    failure::record(
                        &live,
                        &dropped.tool,
                        &dropped.call_id,
                        sav::runtime::ToolFailureCategory::Denied,
                        sav::runtime::EffectCertainty::NotExecuted,
                        &dropped.reason,
                        &redactions,
                    )?;
                }
                let reason = drop_reason(&plan.dropped);
                let exhausted = *proposal_corrections >= MAX_PROPOSAL_CORRECTIONS;
                live.record(
                    &serde_json::json!({"type":"tool_recovery","data":{
                        "kind":"rejected_proposal","exhausted":exhausted,"proposals_executed":false
                    }}),
                    true,
                )?;
                if exhausted {
                    let read_only = turn.tool_intents.iter().all(|intent| {
                        matches!(
                            intent.name.as_str(),
                            "read_file" | "list_files" | "search_files"
                        )
                    });
                    if read_only {
                        // Refused reads only: nothing was authorized to apply, so the
                        // run is deferred for scoped architect guidance instead of
                        // hard-blocking, mirroring the information-request path.
                        information_blocked = true;
                        stalled_authoring = true;
                        let deferred = format!(
                            "Protected proposal correction allowance exhausted: {reason}\n\nThis batch contained only read-only lookups. Defer for scoped architect guidance on the approved path or missing input rather than retrying the refused read."
                        );
                        return Ok(Some(TurnFailure::blocked_information(deferred)));
                    }
                    return Ok(Some(TurnFailure {
                        stop_reason: sav::runtime::StopReason::Stalled,
                        reason: format!(
                            "Protected proposal correction allowance exhausted: {reason}"
                        ),
                        timed_out: false,
                        output_limit_exceeded: false,
                        cancelled: false,
                        halt_scheduling: false,
                    }));
                }
                *proposal_corrections += 1;
                for intent in &turn.tool_intents {
                    let reason = plan
                        .dropped
                        .iter()
                        .find(|dropped| dropped.call_id == intent.id)
                        .map_or("another proposal in this batch was refused", |dropped| {
                            match dropped.tool.as_str() {
                                "read_file" | "list_files" | "search_files" => {
                                    "use a readable path named in the task brief or a focused lookup in the working scope"
                                }
                                _ => dropped.reason.as_str(),
                            }
                        });
                    let feedback =
                        redact_bounded(&format!("Not executed: {reason}"), &redactions, 320);
                    steering.skip_calls_with_reason(
                        std::iter::once(intent),
                        &mut conversation,
                        &feedback,
                    )?;
                }
                conversation.push_user(
                    "Use the tool result to choose one focused step for the selected requirement. \
                     If a necessary fact or artifact is unavailable after focused inspection, \
                     call `request_information` alone.",
                );
                continue;
            }

            // 2b. Record in-policy requests before checking protected fulfillment.
            let decision_revision = plan
                .reads
                .iter()
                .any(|read| read.outcome == ReadOutcome::DecisionRevision);
            let mut accepted_requests = Vec::with_capacity(plan.dependency_requests.len());
            for dep_request in plan
                .dependency_requests
                .iter()
                .filter(|_| !decision_revision && malformed_read.is_none())
            {
                let path =
                    record_dependency_evidence(request.target_dir, dep_request, &redactions)?;
                tracing::info!(
                    task_id = %request.task_id,
                    path = %path.display(),
                    dependency = %dep_request.name,
                    "recorded an in-policy dependency request"
                );
                accepted_requests.push(dep_request.clone());
                current.accepted_requests.push(dep_request.clone());
            }

            if !accepted_requests.is_empty() {
                tracing::info!(
                    task_id = %request.task_id,
                    dependency_count = accepted_requests.len(),
                    "checking protected dependency request fulfillment"
                );
                let expected_runner = expected_runner.ok_or_else(|| {
                    KvistError::SandboxUnavailable {
                        runner: sandbox_config.runner.clone(),
                        reason: "protected dependency requests require the task-approved runner; host fallback is disabled".into(),
                    }
                })?;
                match crate::vendor_command::vendor_project_protected(
                    request.project_root,
                    crate::vendor_command::ProtectedVendorOptions {
                        sandbox: sandbox_config,
                        vcs_selection: request.vcs_selection,
                        expected_runner,
                        policy_identity: request.policy_identity,
                        cancellation: steering.cancellation,
                        remaining_budget: budget.remaining(),
                    },
                ) {
                    Ok(report) => {
                        tracing::info!(
                            task_id = %request.task_id,
                            ready = report.ready(),
                            "dependency acquisition phase completed"
                        );
                    }
                    Err(KvistError::ProtectedDependencyUnsupported { reason }) => {
                        let requested = accepted_requests
                            .iter()
                            .map(|request| {
                                format!(
                                    "{:?} ({:?})",
                                    redact(&request.name, &redactions),
                                    redact(&request.origin, &redactions)
                                )
                            })
                            .collect::<Vec<_>>()
                            .join(", ");
                        return Err(KvistError::ProtectedDependencyUnsupported {
                            reason: format!(
                                "requested {requested}. {reason}. Review the request and, if approved, update the manifest and lockfile, prepare the offline cache, then explicitly recover the task"
                            ),
                        });
                    }
                    Err(source) => return Err(source),
                }
            }

            let mut candidate = accepted_generation.clone();
            let report = candidate.observe_turn_while(&turn, &mut || {
                !cancellation.is_cancelled() && !controls.is_shutdown() && !controls.has_pending()
            });
            if cancellation.is_cancelled() || controls.is_shutdown() {
                return Err(KvistError::Sav(ModelError::Cancelled));
            }
            if controls.has_pending() {
                steering.skip_calls(turn.tool_intents.iter(), &[], &mut conversation)?;
                continue;
            }
            *accepted_generation = candidate;
            if let Some(report) = report {
                progress::interrupt_batch(current, &steering, &mut conversation)?;
                if cancellation.is_cancelled() || controls.is_shutdown() {
                    return Err(KvistError::Sav(ModelError::Cancelled));
                }
                if controls.has_pending() {
                    continue;
                }
                if let Some(failure) = correct_generation(
                    report,
                    recovery,
                    corrections_used,
                    &mut conversation,
                    &mut context,
                    reserve,
                    focus.last_write_rejection(),
                )? {
                    return Ok(Some(failure));
                }
                last_action_label = "generation correction".into();
                continue;
            }

            let mut tool_report = None;
            for read in &plan.reads {
                if cancellation.is_cancelled() || controls.is_shutdown() {
                    return Err(KvistError::Sav(ModelError::Cancelled));
                }
                if controls.has_pending() {
                    break;
                }
                live.record(
                    &serde_json::json!({"type":"tool_dispatch","data":{
                        "call_id":read.call_id,"name":read.tool
                    }}),
                    true,
                )?;
                let is_real_file_read = read.outcome == ReadOutcome::Inspection;
                let range_opt = if read.tool == "read_file" {
                    parse_read_line_range(&read.content)
                } else {
                    None
                };
                if is_real_file_read {
                    if observed_paths.len() < 4096 {
                        observed_paths.insert(read.path.clone());
                    }
                    last_action_label = if let Some((from, to)) = range_opt {
                        format!("read {}:{from}..{to}", read.path)
                    } else {
                        format!("{} {}", read.tool, read.path)
                    };
                } else {
                    last_action_label = read.path.clone();
                }
                let raw = turn
                    .tool_intents
                    .iter()
                    .find(|intent| intent.id == read.call_id)
                    .ok_or_else(|| KvistError::AuthoringEffectFailed {
                        call_id: read.call_id.clone(),
                        reason: "broker observation lost its originating model intent".into(),
                    })?;
                let timed_out = read.outcome == ReadOutcome::TimedOut;
                let outcome = sav::runtime::ToolOutcome {
                    exited: true,
                    status: Some(read.outcome.exit_code()),
                    stdout: read.content.as_bytes().to_vec(),
                    stderr: vec![],
                    timed_out,
                    output_limit_exceeded: false,
                    cancelled: false,
                };
                let malformed = raw.arguments.get("_malformed_arguments_error").is_some();
                if outcome.failed() {
                    let reason = if malformed {
                        "malformed or truncated JSON arguments; no call ran"
                    } else {
                        &read.content
                    };
                    focus.note_file_rejection(&read.tool, reason, &redactions);
                    failure::record(
                        &live,
                        &read.tool,
                        &read.call_id,
                        if timed_out {
                            sav::runtime::ToolFailureCategory::Timeout
                        } else {
                            sav::runtime::ToolFailureCategory::InvalidRequest
                        },
                        sav::runtime::EffectCertainty::NotExecuted,
                        &read.content,
                        &redactions,
                    )?;
                }
                let repeatable = matches!(
                    raw.name.as_str(),
                    "read_file" | "list_files" | "search_files"
                );
                if repeatable && !outcome.failed() {
                    let new = tool_tracker.is_new_observation(raw, &outcome);
                    focus.note_inspection(new);
                    if new {
                        progress_since_rollover = true;
                        *accepted_generation = sav::loop_detection::StreamLoopDetector::default();
                    }
                }
                let mut redacted_content = if malformed && outcome.failed() {
                    "Not executed: the arguments were incomplete or invalid. Submit a smaller, \
                     complete call using the tool schema if this step is needed."
                        .to_owned()
                } else {
                    redact_bounded(&read.content, &redactions, 65536)
                };
                if read.tool == "read_file" && is_real_file_read {
                    inspected_file |=
                        read.path.starts_with("src/") || read.path.starts_with("tests/");
                    if raw.arguments.get("search").is_none() {
                        redacted_content =
                            tool_budget::read_preview(redacted_content, read_page_bytes);
                    }
                    focus.note_read(
                        &read.path,
                        parse_read_line_range(&redacted_content),
                        &redacted_content,
                        &redactions,
                    );
                }
                conversation.record_tool_result_with_limit(
                    &read.call_id,
                    &read.tool,
                    &sav::runtime::ToolOutcome {
                        stdout: redacted_content.into_bytes(),
                        ..outcome.clone()
                    },
                    read_page_bytes,
                );
                if is_real_file_read {
                    *read_argument_corrections = 0;
                }
                current.reads.push(read.clone());
                live.record(
                    &serde_json::json!({"type":"tool_result","data":{
                        "call_id":read.call_id,"name":read.tool,
                        "applied":!outcome.failed(),
                        "uncertain":false,"timed_out":timed_out,"output_limit_exceeded":false
                    }}),
                    true,
                )?;
                tool_report = tool_tracker.observe(
                    raw,
                    &outcome,
                    repeatable,
                    sav::loop_detection::ProgressEvidence::None,
                );
                if tool_report.is_some() {
                    break;
                }
            }
            if controls.has_pending() {
                progress::interrupt_batch(current, &steering, &mut conversation)?;
                continue;
            }
            if let Some(report) = tool_report {
                progress::interrupt_batch(current, &steering, &mut conversation)?;
                if cancellation.is_cancelled() || controls.is_shutdown() {
                    return Err(KvistError::Sav(ModelError::Cancelled));
                }
                if controls.has_pending() {
                    continue;
                }
                focus.note_recurrence();
                progress::steer(
                    &report,
                    tool_interventions,
                    &live,
                    &mut conversation,
                    &redactions,
                )?;
                last_action_label = "tool steering".into();
                continue;
            }
            if decision_revision {
                live.record(
                    &serde_json::json!({"type":"tool_recovery","data":{
                        "kind":"decision_revision","proposals_executed":false
                    }}),
                    true,
                )?;
                progress::skip_remaining_batch(
                    current,
                    &steering,
                    &mut conversation,
                    "not executed: a decision proposal in this turn needs correction. Resubmit only actions that remain authorized and necessary.",
                )?;
                continue;
            }

            // No write effects: if reads or dependency requests occurred, continue
            // the conversation so the model can act on those results; otherwise
            // the model produced a final answer and the run completes.
            if plan.effects.is_empty() {
                if !plan.reads.is_empty() || !accepted_requests.is_empty() {
                    continue;
                }
                if let Some(reason) = current
                    .turn
                    .text
                    .trim_start()
                    .strip_prefix(BLOCKED_REPORT_PREFIX)
                {
                    let reason = reason.trim();
                    let reason = if reason.is_empty() {
                        "the model did not give a reason"
                    } else {
                        reason
                    };
                    if !blocker_corrected {
                        blocker_corrected = true;
                        live.record(
                            &serde_json::json!({"type":"tool_recovery","data":{
                                "kind":"blocker_confirmation",
                                "reason":redact_bounded(reason, &redactions, 1024),
                                "proposals_executed":false
                            }}),
                            true,
                        )?;
                        conversation.push_user(
                            "A blocker must identify a concrete prerequisite that cannot be met through approved tools. Take a focused authorized step if possible. Use `request_information` alone for a missing fact or artifact, `propose_decision` for a choice requiring human authority, or restate the blocker only if no structured tool fits.",
                        );
                        continue;
                    }
                    return Ok(Some(TurnFailure {
                        stop_reason: sav::runtime::StopReason::Failed,
                        reason: format!(
                            "agent repeated a blocker after focused guidance: {}",
                            redact_bounded(reason, &redactions, 4096),
                        ),
                        timed_out: false,
                        output_limit_exceeded: false,
                        cancelled: false,
                        halt_scheduling: false,
                    }));
                }
                if repair.is_none() && task_context.requires_net_edit && report_evidence.is_empty()
                {
                    if !no_edit_corrected {
                        no_edit_corrected = true;
                        live.record(
                            &serde_json::json!({"type":"tool_recovery","data":{
                                "kind":"completion_without_edits","proposals_executed":false
                            }}),
                            true,
                        )?;
                        conversation.push_user(if allow_existing && history.edits == 0 {
                            "After inspecting the relevant file, if the named work already exists, \
                             call `report_result` alone with `evidence: []` for host verification. \
                             Otherwise cite a confirmed change or use `request_information` for a \
                             concrete missing prerequisite."
                        } else {
                            "Verification needs a confirmed file change. Make the smallest edit \
                             for the next unmet requirement, then cite it in `report_result`. If \
                             a necessary fact or artifact is missing, call `request_information` alone."
                        });
                        continue;
                    }
                    stalled_authoring = true;
                    return Ok(Some(TurnFailure {
                        stop_reason: sav::runtime::StopReason::Stalled,
                        reason: "authoring ended after focused guidance with no confirmed net file change".into(),
                        timed_out: false,
                        output_limit_exceeded: false,
                        cancelled: false,
                        halt_scheduling: false,
                    }));
                }
                if !controls.finish_if_idle()? {
                    progress::interrupt_batch(current, &steering, &mut conversation)?;
                    continue;
                }
                // An explicit marker is handled above; otherwise a final answer that plainly
                // reports unfinished or blocked work (outside quotes/fences) is operational
                // evidence the task is not complete, so it must not certify success.
                let final_text = &current.turn.text;
                if crate::authoring::explicit_incomplete_report(final_text) {
                    return Ok(Some(TurnFailure {
                        stop_reason: sav::runtime::StopReason::Failed,
                        reason: format!(
                            "agent reported incomplete or blocked work instead of completion: {}",
                            redact_bounded(final_text, &redactions, 4096),
                        ),
                        timed_out: false,
                        output_limit_exceeded: false,
                        cancelled: false,
                        halt_scheduling: false,
                    }));
                }
                break;
            }

            // Authorized effects, but no approved sandbox runner or
            // capability-confirmed probe: they cannot be applied safely. Fail
            // closed rather than skip them.
            let (Some(expected_runner), Some(probe)) = (expected_runner, probe) else {
                let reason = format!(
                    "{} authorized effect(s) cannot be applied: no approved sandbox runner or capability-confirmed probe is available for the authoring phase",
                    plan.effects.len()
                );
                tracing::warn!(task_id = %request.task_id, %reason);
                return Ok(Some(TurnFailure {
                    stop_reason: sav::runtime::StopReason::Failed,
                    reason,
                    timed_out: false,
                    output_limit_exceeded: false,
                    cancelled: false,
                    halt_scheduling: true,
                }));
            };

            let sandbox_context = EffectSandbox {
                config: sandbox_config,
                expected_runner,
                probe,
                steering: &steering,
                budget,
                workspace,
            };
            let effect_report = match apply_authoring_effects(
                profile,
                &sandbox_context,
                &request,
                &plan,
                &turn,
                &session_id,
                &live,
                &mut current.effects,
                tool_tracker,
                accepted_generation,
            ) {
                Err(error)
                    if error.is_authoring_pre_dispatch_failure()
                        && (history.edits != 0
                            || current
                                .effects
                                .iter()
                                .any(|effect| effect.applied || effect.uncertain)) =>
                {
                    return Err(KvistError::SandboxUnavailable {
                        runner: sandbox_config.runner.clone(),
                        reason: format!("{error}; this attempt has earlier effects to reconcile"),
                    });
                }
                result => result?,
            };
            let effects = &current.effects;
            if let Some(root) = projected_root {
                record_projected_revisions(projected_revisions, root, &broker_policy, effects)?;
            }

            // Feed each effect's outcome back to the model as a tool result so it
            // can react to a failed or skipped write on a later turn.
            for record in effects {
                if record.applied {
                    progress_since_rollover = true;
                    observed_paths.remove(&record.destination);
                    last_action_label = format!("{} {}", record.tool, record.destination);
                }
                if let Some((before, after)) = &record.revisions
                    && (report_baselines.len() < 4096
                        || report_baselines.contains_key(&record.destination))
                {
                    let initial = report_baselines
                        .entry(record.destination.clone())
                        .or_insert_with(|| before.clone());
                    if initial.as_deref() != Some(after.as_str()) {
                        report_evidence.insert(record.destination.clone());
                    } else {
                        report_evidence.remove(&record.destination);
                    }
                } else if record.applied {
                    report_evidence.remove(&record.destination);
                }
                if record.changed {
                    focus.reset(Instant::now());
                }
                if !record.applied && !record.uncertain {
                    focus.note_file_rejection(&record.tool, &record.detail, &redactions);
                }
                let content = if record.changed {
                    "applied. File changed; cite this path in `report_result` when ready for host verification.".to_owned()
                } else if record.applied {
                    "applied. File contents unchanged; this does not count as `report_result` evidence.".to_owned()
                } else {
                    format!("did not apply: {}", record.detail)
                };
                conversation.record_tool_result_with_limit(
                    &record.call_id,
                    &record.tool,
                    &sav::runtime::ToolOutcome {
                        exited: true,
                        status: Some(if record.applied { 0 } else { 1 }),
                        stdout: content.into_bytes(),
                        stderr: vec![],
                        timed_out: record.timed_out,
                        output_limit_exceeded: record.output_limit_exceeded,
                        cancelled: false,
                    },
                    read_page_bytes,
                );
            }
            if effect_report.is_none() {
                steering.skip_calls(
                    turn.tool_intents.iter().filter(|intent| {
                        plan.effects
                            .iter()
                            .any(|effect| effect.calls().any(|id| id == intent.id))
                    }),
                    effects,
                    &mut conversation,
                )?;
            }

            // Confirmed pre-write rejections are feedback, not a stop condition.
            if effects.iter().any(|record| record.uncertain) {
                let reason = apply_reason(effects);
                tracing::warn!(task_id = %request.task_id, %reason);
                return Ok(Some(TurnFailure {
                    stop_reason: sav::runtime::StopReason::Failed,
                    reason,
                    timed_out: false,
                    output_limit_exceeded: false,
                    cancelled: false,
                    halt_scheduling: true,
                }));
            }
            if let Some(report) = effect_report {
                progress::interrupt_batch(current, &steering, &mut conversation)?;
                if cancellation.is_cancelled() || controls.is_shutdown() {
                    return Err(KvistError::Sav(ModelError::Cancelled));
                }
                if controls.has_pending() {
                    continue;
                }
                focus.note_recurrence();
                progress::steer(
                    &report,
                    tool_interventions,
                    &live,
                    &mut conversation,
                    &redactions,
                )?;
                last_action_label = "tool steering".into();
                continue;
            }
        }
        Ok(None)
    })();
    // Terminate the in-place progress line on every exit path (completion,
    // loop-break, cancellation, turn failure, surfaced decision) so that
    // subsequent stderr output starts on a fresh line whether stderr is a
    // terminal or a captured pipe.
    blad::diagnostic!();
    let failure = match &outcome {
        Ok(failure) => failure.clone(),
        Err(error) => Some(TurnFailure::from_kvist_error(error)),
    };
    // Finalize once, outside the execution closure: errors must not discard
    // already completed turns or partially applied/uncertain effects.
    let final_turn = current_turn
        .as_ref()
        .map_or(Ok(()), |turn| history.record(turn));
    let effect_cancelled = history.cancelled;
    let effect_timed_out = history.timed_out;
    let had_effects = history.edits != 0;
    let surfaced = current_turn
        .as_ref()
        .map_or_else(Vec::new, |turn| turn.surfaced_decisions.clone());
    let recorded = final_turn
        .and_then(|()| history.finish(&log_path, &mut log_file, failure.as_ref(), tokens))
        .map(|mut run| {
            run.information_blocked = information_blocked;
            run.verify_existing = verify_existing;
            run.surfaced_decisions = surfaced;
            run
        });
    let outcome = match outcome {
        Err(error) => match recorded {
            Err(recording) => Err(KvistError::AgentEvidenceFailed {
                reason: format!(
                    "execution failed: {error}; retaining interrupted run evidence also failed: {recording}"
                ),
            }),
            Ok(_) => Err(error),
        },
        Ok(_) => recorded,
    };
    let closed = steering.close();
    sequence.awaiting_decision = outcome.as_ref().is_ok_and(|run| run.surfaced_decision);
    sequence.information_blocked = outcome
        .as_ref()
        .is_ok_and(|run| run.information_blocked && !run.halt_scheduling);
    // A wall-clock overrun is a clear indication the task is too wide for the
    // allotted time, so it also defers to the architect for divide-and-conquer
    // refinement (the operator-approved policy): the architect divides the task
    // into smaller parts achievable within the budget before another attempt.
    let wall_time_overrun = outcome.as_ref().is_ok_and(|run| {
        !run.success
            && !run.halt_scheduling
            && run.timed_out
            && sequence.last_stop
                == sav::runtime::StopReason::Limit(sav::runtime::BudgetResource::WallTime)
    });
    sequence.needs_refinement = repair
        .as_ref()
        .is_none_or(|repair| repair.allow_clean_referral)
        && ((stalled_authoring
            && !had_effects
            && outcome.as_ref().is_ok_and(|run| {
                !run.success && !run.halt_scheduling && !run.timed_out && !run.output_limit_exceeded
            }))
            || wall_time_overrun);
    sequence.last_stop = if effect_cancelled {
        sav::runtime::StopReason::Cancelled
    } else if effect_timed_out {
        sav::runtime::StopReason::Limit(sav::runtime::BudgetResource::WallTime)
    } else if outcome
        .as_ref()
        .is_err_and(KvistError::is_authoring_pre_dispatch_failure)
    {
        sav::runtime::StopReason::Failed
    } else {
        failure
            .as_ref()
            .map_or(sav::runtime::StopReason::Completed, |failure| {
                failure.stop_reason
            })
    };
    let diagnostics = sequence.diagnostics(sequence.last_stop);
    crate::run_reporting::skott_end(
        request.task_id,
        outcome
            .as_ref()
            .is_ok_and(|run| run.success || run.surfaced_decision || run.information_blocked),
    );
    if !live.presenting() {
        blad::diagnostic!("{}", diagnostics.message());
    }
    let sequence_recorded = live.record(
        &serde_json::json!({"type":"sequence_accounting","data":diagnostics}),
        true,
    );
    let disposition = match &outcome {
        Ok(result) if result.surfaced_decision => "awaiting_decision",
        Ok(result) if result.information_blocked && !result.halt_scheduling => {
            "blocked_information"
        }
        Ok(result) if result.success => "completed",
        Ok(_) => "failed",
        Err(KvistError::Sav(ModelError::Cancelled | ModelError::ModelTransportCancelled)) => {
            "cancelled"
        }
        Err(_) => "failed",
    };
    let finished = live.finish(disposition);
    let evidence_failures = [closed, sequence_recorded.map_err(Into::into), finished]
        .into_iter()
        .filter_map(std::result::Result::err)
        .map(|error| error.to_string())
        .collect::<Vec<_>>();
    if !evidence_failures.is_empty() {
        let execution = outcome.as_ref().err().map_or_else(
            || "execution result was recorded".to_owned(),
            |error| format!("execution failed: {error}"),
        );
        return Err(KvistError::AgentEvidenceFailed {
            reason: format!(
                "{execution}; closing controls/journal failed: {}",
                evidence_failures.join("; ")
            ),
        });
    }
    outcome
}

fn session_stem(task_id: &str, at: &Timestamp) -> String {
    format!("{task_id}_{}", at.to_string().replace(":", "-"))
}

fn create_run_log(logs_dir: &Path, stem: &str) -> Result<(String, PathBuf, fs::File)> {
    for suffix in 0..1024 {
        let session_id = if suffix == 0 {
            stem.to_owned()
        } else {
            format!("{stem}_{suffix:04}")
        };
        let path = logs_dir.join(format!("{session_id}.log"));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((session_id, path, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(source) => {
                return Err(KvistError::Io {
                    operation: "create agent log file",
                    path,
                    source,
                });
            }
        }
    }
    Err(KvistError::Io {
        operation: "allocate unique agent log identity",
        path: logs_dir.to_owned(),
        source: io::Error::new(
            io::ErrorKind::AlreadyExists,
            "1024 run identities already exist for this timestamp; retained evidence was not overwritten",
        ),
    })
}

fn ensure_logs_directory(target_dir: &Path) -> Result<PathBuf> {
    let kvist_dir = target_dir.join(".kvist");
    ensure_real_directory(&kvist_dir, "create agent state directory")?;
    let logs_dir = kvist_dir.join("logs");
    ensure_real_directory(&logs_dir, "create agent logs directory")?;
    Ok(logs_dir)
}

fn ensure_real_directory(path: &Path, operation: &'static str) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_dir() && !metadata.file_type().is_symlink() => {
            Ok(())
        }
        Ok(_) => Err(KvistError::Io {
            operation,
            path: path.to_path_buf(),
            source: io::Error::other("directory must be a real directory"),
        }),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            fs::create_dir(path).map_err(|source| KvistError::Io {
                operation,
                path: path.to_path_buf(),
                source,
            })
        }
        Err(source) => Err(KvistError::Io {
            operation,
            path: path.to_path_buf(),
            source,
        }),
    }
}

/// The component-state subdirectory that holds brokered, non-effect evidence:
/// surfaced decisions and accepted dependency requests. It lives under `.kvist`
/// so it is Kvist-managed state, never writable by the model through a tool.
const AUTHORING_EVIDENCE_DIR: &str = "authoring";

/// Ensures the named authoring-evidence subdirectory exists without following a
/// link, creating the `.kvist/authoring` parent chain first. Reuses the same
/// real-directory guard as the log directory so a link at any level is refused.
fn ensure_authoring_evidence_dir(target_dir: &Path, leaf: &str) -> Result<PathBuf> {
    let kvist_dir = target_dir.join(".kvist");
    ensure_real_directory(&kvist_dir, "create agent state directory")?;
    let authoring_dir = kvist_dir.join(AUTHORING_EVIDENCE_DIR);
    ensure_real_directory(&authoring_dir, "create authoring evidence directory")?;
    let leaf_dir = authoring_dir.join(leaf);
    ensure_real_directory(&leaf_dir, "create authoring evidence directory")?;
    Ok(leaf_dir)
}

/// Records a surfaced decision as durable, redacted evidence under the component
/// state directory. It never writes a protected intent document; it only persists
/// a bounded JSON proposal the human can review. Failures to persist are surfaced
/// as a run failure so an unreadable state directory cannot silently lose a
/// decision.
fn record_decision_evidence(
    target_dir: &Path,
    decision: &ProposedDecision,
    redactions: &[String],
    identity: &str,
) -> Result<PathBuf> {
    let proposals_dir = ensure_authoring_evidence_dir(target_dir, "proposals")?;
    let redacted = ProposedDecision {
        call_id: redact(&decision.call_id, redactions),
        summary: redact(&decision.summary, redactions),
        why: redact(&decision.why, redactions),
        patch: decision
            .patch
            .as_ref()
            .map(|patch| redact(patch, redactions)),
    };
    let payload = serde_json::to_string_pretty(&redacted).map_err(|source| {
        KvistError::AuthoringEffectFailed {
            call_id: decision.call_id.clone(),
            reason: format!("cannot serialize the surfaced proposal: {source}"),
        }
    })?;
    let path = proposals_dir.join(evidence_filename(&format!(
        "{identity}:{}",
        decision.call_id
    )));
    crate::file_io::write_new_file_atomically(&path, &payload)?;
    crate::file_io::write_new_file_atomically(
        &path.with_extension("md"),
        &decision_markdown(&redacted),
    )?;
    crate::file_io::sync_directory(&proposals_dir)?;
    Ok(path)
}

fn decision_markdown(decision: &ProposedDecision) -> String {
    let patch = decision.patch.as_ref().map_or_else(String::new, |patch| {
        format!(
            "\n\n## Proposed draft (not applied)\n\n{}\n",
            patch
                .lines()
                .map(|line| format!("    {line}\n"))
                .collect::<String>()
        )
    });
    format!(
        "# Decision proposal\n\n{}\n\n{}\n\nThis agent-written proposal is advisory, \
         not human acceptance. No proposed intent change was applied.{patch}",
        decision.summary, decision.why
    )
}

#[cfg(test)]
#[test]
fn decisions_reusing_call_ids_retain_separate_evidence() {
    let directory = tempfile::tempdir().unwrap();
    let mut decision = ProposedDecision {
        call_id: "call_1".into(),
        summary: "First choice".into(),
        why: "First rationale".into(),
        patch: None,
    };
    let first = record_decision_evidence(directory.path(), &decision, &[], "run-one:0:0").unwrap();
    let first_bytes = fs::read(&first).unwrap();
    decision.summary = "Second choice".into();
    let second = record_decision_evidence(directory.path(), &decision, &[], "run-two:0:0").unwrap();
    assert_ne!(first, second);
    assert_eq!(fs::read(&first).unwrap(), first_bytes);
    assert!(
        fs::read_to_string(first.with_extension("md"))
            .unwrap()
            .contains("First choice")
    );
    assert!(
        fs::read_to_string(second.with_extension("md"))
            .unwrap()
            .contains("Second choice")
    );
    let original = fs::read(&second).unwrap();
    decision.summary = "Must not replace".into();
    assert!(record_decision_evidence(directory.path(), &decision, &[], "run-two:0:0").is_err());
    assert_eq!(fs::read(second).unwrap(), original);
}

/// Records an accepted, in-policy dependency request as durable, redacted
/// evidence under the component state directory so the later acquisition step has
/// an exact, inspectable record of what the agent requested and why it was
/// allowed.
fn record_dependency_evidence(
    target_dir: &Path,
    request: &DependencyRequest,
    redactions: &[String],
) -> Result<PathBuf> {
    let authoring_dir = ensure_authoring_evidence_dir(target_dir, "dependencies")?;
    let redacted = DependencyRequest {
        call_id: redact(&request.call_id, redactions),
        name: redact(&request.name, redactions),
        origin: redact(&request.origin, redactions),
        reason: request
            .reason
            .as_ref()
            .map(|reason| redact(reason, redactions)),
    };
    let payload = serde_json::to_string_pretty(&redacted).map_err(|source| {
        KvistError::AuthoringEffectFailed {
            call_id: request.call_id.clone(),
            reason: format!("cannot serialize the accepted dependency request: {source}"),
        }
    })?;
    let path = authoring_dir.join(evidence_filename(&request.call_id));
    write_atomic(&path, payload)?;
    Ok(path)
}

fn evidence_filename(call_id: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{}.json", hex::encode(Sha256::digest(call_id.as_bytes())))
}

/// Uses synchronized same-directory replacement without a predictable staging path.
fn write_atomic(path: &Path, payload: String) -> Result<()> {
    crate::file_io::replace_file_atomically(path, &payload)
}

fn redaction_values(profile: &AgentProfile, sandbox_config: &SandboxConfig) -> Vec<String> {
    let mut values = profile.redaction_values.clone();
    for value in sandbox::allowed_environment(sandbox_config, None).into_values() {
        if !values.contains(&value) {
            values.push(value);
        }
    }
    values
}

/// Replaces every configured redaction value with the redaction marker.
fn redact(text: &str, redactions: &[String]) -> String {
    let mut output = text.to_owned();
    for value in redactions {
        if !value.is_empty() {
            output = output.replace(value, "[REDACTED]");
        }
    }
    output
}

/// Redacts and then bounds evidence text to the run's output budget.
fn redact_bounded(text: &str, redactions: &[String], limit: usize) -> String {
    let mut output = redact(text, redactions);
    truncate_utf8(&mut output, limit);
    output
}

fn truncate_utf8(value: &mut String, limit: usize) {
    if value.len() <= limit {
        return;
    }
    let mut boundary = limit;
    while !value.is_char_boundary(boundary) {
        boundary -= 1;
    }
    value.truncate(boundary);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Model;

    #[test]
    fn projected_revision_uses_the_same_flat_suite_path_as_the_applier() {
        let effect = EffectRecord {
            call_id: "fixture".into(),
            tool: "write_file".into(),
            destination: "tests/case.rs".into(),
            applied: true,
            changed: true,
            revisions: Some((None, "postimage".into())),
            uncertain: false,
            detail: String::new(),
            timed_out: false,
            output_limit_exceeded: false,
            cancelled: false,
        };
        let mut revisions = BTreeMap::new();
        record_projected_revisions(
            &mut revisions,
            Path::new("tests/component"),
            &BrokerPolicy::contract_suite(),
            &[effect],
        )
        .unwrap();
        assert_eq!(
            revisions,
            BTreeMap::from([("tests/component/case.rs".into(), "postimage".into())])
        );
    }

    #[test]
    fn same_timestamp_attempts_allocate_distinct_evidence_identities_without_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let stem = "task_2026-10-28T11-23-31Z";
        let (first_id, first_path, mut first) = create_run_log(dir.path(), stem).unwrap();
        first.write_all(b"first attempt").unwrap();
        let (second_id, second_path, mut second) = create_run_log(dir.path(), stem).unwrap();
        second.write_all(b"second attempt").unwrap();
        assert_eq!(first_id, stem);
        assert_eq!(second_id, format!("{stem}_0001"));
        assert_ne!(first_path, second_path);
        assert_eq!(fs::read_to_string(first_path).unwrap(), "first attempt");
        assert_eq!(fs::read_to_string(second_path).unwrap(), "second attempt");
    }

    #[test]
    fn evidence_identity_allocation_is_bounded_and_reports_exhaustion() {
        let dir = tempfile::tempdir().unwrap();
        for _ in 0..1024 {
            let _ = create_run_log(dir.path(), "same-time").unwrap();
        }
        let error = create_run_log(dir.path(), "same-time")
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("1024 run identities already exist"),
            "{error}"
        );
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1024);
    }

    #[test]
    fn extract_loopback_endpoint_strips_path_and_keeps_loopback_authority() {
        let command = r#"curl --silent --request POST --json '{"model":"m"}' -- "http://127.0.0.1:43329/api/chat""#;
        assert_eq!(
            extract_loopback_endpoint(command).expect("endpoint"),
            "http://127.0.0.1:43329"
        );
    }

    #[test]
    fn extract_loopback_endpoint_preserves_https_scheme() {
        let command = "curl \"https://127.0.0.1:9931/v1/chat/completions\"";
        assert_eq!(
            extract_loopback_endpoint(command).expect("endpoint"),
            "https://127.0.0.1:9931"
        );
    }

    #[test]
    fn extract_loopback_endpoint_fails_without_a_scheme() {
        let command = "curl -- \"127.0.0.1:43329/api/chat\"";
        assert!(extract_loopback_endpoint(command).is_err());
    }

    #[test]
    fn provider_from_command_maps_paths_to_wire_protocol() {
        assert_eq!(
            provider_from_command("/api/chat"),
            LocalModelProvider::Ollama
        );
        assert_eq!(
            provider_from_command("/api/generate"),
            LocalModelProvider::Ollama
        );
        assert_eq!(
            provider_from_command("/v1/chat/completions"),
            LocalModelProvider::LlamaServer
        );
        // A command with no recognized path defaults to the OpenAI seam.
        assert_eq!(
            provider_from_command("http://127.0.0.1:9931"),
            LocalModelProvider::LlamaServer
        );
    }

    #[test]
    fn extract_provider_model_recovers_name_from_shell_quoted_command() {
        // The profile command is a TOML literal string, so the runtime command
        // carries backslash-escaped quotes around the embedded JSON body.
        let command = r##"curl --disable --silent --show-error --fail-with-body --request POST --json "{\"model\":\"Tiel-Coder-35B-A3B-MTP-UD-Q4_K_XL\",\"messages\":[]}" -- "http://127.0.0.1:9931/v1/chat/completions""##;
        assert_eq!(
            extract_provider_model(command),
            Some("Tiel-Coder-35B-A3B-MTP-UD-Q4_K_XL".to_owned())
        );
    }

    #[test]
    fn extract_provider_model_recovers_name_from_clean_json_command() {
        // A JSON body without surrounding shell quotes, plus one that injects
        // the identifier via a --data flag.
        let command = r##"curl --json "{\"model\":\"qwen-9b\",\"messages\":[]}" "http://127.0.0.1:8080/v1/chat/completions""##;
        assert_eq!(extract_provider_model(command), Some("qwen-9b".to_owned()));
        // A provider template that injects the identifier directly into the body.
        let command = "curl \"http://127.0.0.1:8080/v1/chat/completions\" --data {\"model\":\"gemini\",\"messages\":[]}";
        assert_eq!(extract_provider_model(command), Some("gemini".to_owned()));
    }

    #[test]
    fn extract_provider_model_returns_none_when_no_identifier() {
        // No model key at all.
        let command = "curl \"http://127.0.0.1:8080/v1/chat/completions\"";
        assert_eq!(extract_provider_model(command), None);
        // `model` inside another token is not a key.
        let command =
            r##"curl --json "{\"model_id\":\"x\",\"messages\":[]}" "http://127.0.0.1:8080""##;
        assert_eq!(extract_provider_model(command), None);
    }

    #[test]
    fn select_model_choice_prefers_explicit_then_default_then_role_template() {
        let profile = AgentProfile {
            role: crate::config::Role::Developer,
            profile: "twos".to_owned(),
            resolved_profile: None,
            command_template: "template-for-role".to_owned(),
            models: vec![
                Model {
                    name: "alpha".to_owned(),
                    command: "command-alpha".to_owned(),
                    context_window: None,
                    system_prompt: Some("sys-alpha".to_owned()),
                },
                Model {
                    name: "beta".to_owned(),
                    command: "command-beta".to_owned(),
                    context_window: None,
                    system_prompt: None,
                },
            ],
            default_model: "beta".to_owned(),
            model: None,
            thinking_effort: None,
            token_limit: None,
            timeout_seconds: Some(5),
            max_output_bytes: 1_024,
            redaction_values: vec![],
        };
        let alpha = select_model_choice(&profile, crate::config::Role::Developer, Some("alpha"))
            .expect("alpha selection");
        assert_eq!(alpha.model, "alpha");
        assert_eq!(alpha.command, "command-alpha");
        assert_eq!(alpha.system_prompt.as_deref(), Some("sys-alpha"));
        let beta =
            select_model_choice(&profile, crate::config::Role::Developer, None).expect("default");
        assert_eq!(beta.model, "beta");
        assert_eq!(beta.command, "command-beta");
        assert!(beta.system_prompt.is_none());
        let role = select_model_choice(&profile, crate::config::Role::Developer, Some("twos"))
            .expect("role template");
        assert_eq!(role.command, "template-for-role");
        assert!(
            select_model_choice(&profile, crate::config::Role::Developer, Some("ghost")).is_err()
        );
    }

    #[test]
    fn probe_gateway_reachable_reports_when_nothing_is_listening() {
        // Grab a free loopback port and release it so nothing listens there.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind free port");
        let dead_port = listener.local_addr().expect("local addr").to_string();
        drop(listener);

        let endpoint = format!("http://{dead_port}");
        let budget = TurnBudget::new(Duration::from_secs(300));
        let error = probe_gateway_reachable(&endpoint, &budget, &CancellationToken::new())
            .expect_err("gateway should be unreachable");
        assert!(matches!(
            error,
            KvistError::Sav(ModelError::ModelTransportIo { .. })
        ));
    }

    #[test]
    fn stream_redaction_is_unicode_safe_and_partition_invariant() {
        for (text, values, expected) in [
            ("é", vec!["secret".into()], "é"),
            ("ababab", vec!["ababa".into()], "[REDACTED]b"),
            (
                "ésecret🙂secret",
                vec!["secret".into()],
                "é[REDACTED]🙂[REDACTED]",
            ),
            ("ababa", vec!["aba".into(), "ababa".into()], "[REDACTED]"),
        ] {
            let boundaries: Vec<usize> = text
                .char_indices()
                .map(|(index, _)| index)
                .chain(std::iter::once(text.len()))
                .collect();
            for first in &boundaries {
                for second in boundaries.iter().filter(|second| *second >= first) {
                    let mut redactor = StreamRedactor::new(&values);
                    let mut output = redactor.absorb(&text[..*first]);
                    output.push_str(&redactor.absorb(&text[*first..*second]));
                    output.push_str(&redactor.absorb(&text[*second..]));
                    output.push_str(&redactor.finish());
                    assert_eq!(output, expected, "partition {first}, {second}: {text}");
                }
            }
        }
    }

    #[test]
    fn probe_gateway_reachable_passes_when_a_listener_accepts() {
        // Hold a listener open for the duration of the probe so the connect
        // succeeds; dropping it at function end releases the port.
        let _listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind free port");
        let endpoint = format!("http://{}", _listener.local_addr().expect("local addr"));
        let budget = TurnBudget::new(Duration::from_secs(300));
        probe_gateway_reachable(&endpoint, &budget, &CancellationToken::new())
            .expect("gateway should be reachable");
    }

    #[test]
    fn probe_gateway_reachable_stops_when_the_shared_budget_is_exhausted() {
        // Against a dead port a near-zero budget must fail fast with the
        // timeout classification rather than spending the full retry ladder.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind free port");
        let dead_port = listener.local_addr().expect("local addr").to_string();
        drop(listener);
        let endpoint = format!("http://{dead_port}");
        let budget = TurnBudget::new(Duration::from_millis(1));
        thread::sleep(Duration::from_millis(5));
        let error = probe_gateway_reachable(&endpoint, &budget, &CancellationToken::new())
            .expect_err("budget must be exhausted");
        assert!(
            matches!(
                error,
                KvistError::Sav(ModelError::ModelTransportTimedOut)
                    | KvistError::LocalModelGatewayUnreachable { .. }
            ),
            "expected a timeout or unreachable classification, got {error:?}"
        );
    }

    #[test]
    fn is_retryable_transport_error_only_flags_transient_availability() {
        assert!(is_retryable_transport_error(
            &ModelError::ModelTransportTimedOut
        ));

        assert!(is_retryable_transport_error(
            &ModelError::ModelTransportIo {
                operation: "connect",
                source: std::io::Error::new(std::io::ErrorKind::ConnectionRefused, "refused"),
            }
        ));
        assert!(is_retryable_transport_error(
            &ModelError::ModelTransportIo {
                operation: "connect",
                source: std::io::Error::new(std::io::ErrorKind::TimedOut, "timed out"),
            }
        ));
        assert!(is_retryable_transport_error(
            &ModelError::ModelTransportIo {
                operation: "connect",
                source: std::io::Error::new(std::io::ErrorKind::Interrupted, "interrupted"),
            }
        ));
        assert!(is_retryable_transport_error(
            &ModelError::ModelTransportIo {
                operation: "connect",
                source: std::io::Error::new(std::io::ErrorKind::ConnectionReset, "reset by peer"),
            }
        ));
        // The model slot has not been allocated yet: the gateway accepted the
        // connection but is still loading or spawning the model.
        assert!(is_retryable_transport_error(
            &ModelError::SlotAllocationTimedOut {
                timeout: Duration::from_secs(15)
            }
        ));

        // Response-level failures must never be retried.
        assert!(!is_retryable_transport_error(
            &ModelError::ModelTransportCancelled
        ));
        assert!(is_retryable_transport_error(&ModelError::TtftTimedOut {
            timeout: Duration::from_secs(45)
        }));
        assert!(!is_retryable_transport_error(
            &ModelError::ModelResponseLimitExceeded { max_bytes: 1024 }
        ));
        assert!(is_retryable_transport_error(
            &ModelError::ModelProviderStatus { status: 500 }
        ));
        assert!(!is_retryable_transport_error(
            &ModelError::MalformedModelResponse {
                reason: "bad json".to_owned(),
            }
        ));
    }

    #[test]
    fn multi_day_task_deadlines_fit_direct_transport() {
        let budget = TurnBudget::new(Duration::from_secs(604_800));
        let deadline = budget.model_deadline(&CancellationToken::new()).unwrap();
        assert!(deadline <= Duration::from_secs(86_400));
        assert!(budget.remaining() > Duration::from_secs(6 * 86_400));
        DirectModelTransport::new(
            sav::LocalModelProvider::Ollama,
            "http://127.0.0.1:11434",
            deadline,
            65536,
        )
        .unwrap();
    }

    #[test]
    fn authoring_effect_deadline_is_independent_and_a_shorter_task_deadline_clips_it() {
        let token = CancellationToken::new();
        let unlimited = TurnBudget::with_limit(None);
        assert_eq!(
            unlimited
                .operation_deadline(&token, EFFECT_DEADLINE)
                .unwrap(),
            Duration::from_secs(1800),
        );
        let limit = Duration::from_secs(20);
        let shorter = TurnBudget::new(limit)
            .operation_deadline(&token, EFFECT_DEADLINE)
            .unwrap();
        assert!(!shorter.is_zero() && shorter <= limit);
        let expired = TurnBudget::new(Duration::ZERO);
        assert!(matches!(
            expired.operation_deadline(&token, EFFECT_DEADLINE),
            Err(KvistError::Sav(ModelError::ModelTransportTimedOut))
        ));
    }

    /// The failure class a scripted transport produces.
    #[derive(Clone, Copy)]
    enum FailureKind {
        /// A transient peer reset: retryable.
        Transient,
        /// A real provider status failure: never retryable.
        ProviderStatus(u16),
    }

    impl FailureKind {
        fn into_error(self) -> ModelError {
            match self {
                Self::Transient => ModelError::ModelTransportIo {
                    operation: "connect",
                    source: std::io::Error::new(
                        std::io::ErrorKind::ConnectionReset,
                        "reset by peer",
                    ),
                },
                Self::ProviderStatus(status) => ModelError::ModelProviderStatus { status },
            }
        }
    }

    /// A scripted model transport for retry-loop tests: it fails its first
    /// `failures` attempts with `failure`, then succeeds. Attempt counts let the
    /// tests assert exactly how many times the loop ran.
    #[derive(Clone)]
    struct FlakyTransport {
        failures: std::sync::Arc<std::sync::Mutex<u32>>,
        attempts: std::sync::Arc<std::sync::Mutex<u32>>,
        failure: FailureKind,
    }

    impl FlakyTransport {
        fn new(failures: u32, failure: FailureKind) -> Self {
            Self {
                failures: std::sync::Arc::new(std::sync::Mutex::new(failures)),
                attempts: std::sync::Arc::new(std::sync::Mutex::new(0)),
                failure,
            }
        }

        fn attempt_count(&self) -> u32 {
            *self
                .attempts
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
        }

        fn fail_once(&self) -> Option<ModelError> {
            let mut failures = self
                .failures
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if *failures > 0 {
                *failures -= 1;
                Some(self.failure.into_error())
            } else {
                None
            }
        }

        fn finish_turn(&self, model: &str) -> ModelTurn {
            ModelTurn {
                text: "recovered".to_owned(),
                reasoning: None,
                tool_intents: Vec::new(),
                finish_reason: sav::FinishReason::Stop,
                provider: LocalModelProvider::Ollama,
                model: model.to_owned(),
                response_id: None,
                provider_request_id: None,
                timings: None,
                usage: None,
            }
        }
    }

    impl ModelTransport for FlakyTransport {
        fn complete(
            &self,
            request: &ModelRequest,
            _cancellation: &CancellationToken,
        ) -> sav::Result<ModelTurn> {
            let mut attempts = self
                .attempts
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *attempts += 1;
            drop(attempts);
            if let Some(error) = self.fail_once() {
                return Err(error);
            }
            Ok(self.finish_turn(&request.model))
        }

        fn stream(
            &self,
            _request: &ModelRequest,
            _cancellation: &CancellationToken,
            on_event: &mut dyn FnMut(ModelStreamEvent) -> sav::Result<()>,
        ) -> sav::Result<ModelTurn> {
            let mut attempts = self
                .attempts
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *attempts += 1;
            drop(attempts);
            // Stream some text, then fail with a transient error: the emitted
            // text stays provisional when this attempt fails.
            on_event(ModelStreamEvent::TextDelta("partial ".to_owned()))?;
            Err(self.failure.into_error())
        }

        fn deadline(&self) -> Duration {
            Duration::from_secs(1)
        }
    }

    fn test_request(model: &str) -> ModelRequest {
        ModelRequest {
            model: model.to_owned(),
            messages: vec![ModelMessage::User("prompt".to_owned())],
            tools: Vec::new(),
            tool_choice: ToolChoice::None,
            reasoning_effort: None,
            output_schema: None,
            max_output_tokens: None,
        }
    }

    #[test]
    fn turn_retry_recovers_from_transient_resets_within_the_attempt_bound() {
        let transport = FlakyTransport::new(2, FailureKind::Transient);
        let budget = TurnBudget::new(Duration::from_secs(60));
        let turn = complete_turn(
            || Ok::<FlakyTransport, KvistError>(transport.clone()),
            &test_request("model-a"),
            &CancellationToken::new(),
            &budget,
            false,
            &[],
            "task-retry",
        )
        .expect("turn recovers after transient resets");
        assert_eq!(turn.text, "recovered");
        assert_eq!(
            transport.attempt_count(),
            MODEL_TURN_MAX_ATTEMPTS,
            "first attempt plus two retries"
        );
    }

    #[test]
    fn non_retryable_failure_is_surfaced_immediately() {
        let transport = FlakyTransport::new(3, FailureKind::ProviderStatus(400));
        let budget = TurnBudget::new(Duration::from_secs(60));
        let error = complete_turn(
            || Ok::<FlakyTransport, KvistError>(transport.clone()),
            &test_request("model-a"),
            &CancellationToken::new(),
            &budget,
            false,
            &[],
            "task-status",
        )
        .expect_err("a real provider failure must not be retried");
        assert!(
            matches!(
                error,
                KvistError::AgentModelRequestFailed {
                    source: ModelError::ModelProviderStatus { status: 400 },
                    ..
                }
            ),
            "unexpected error: {error:?}"
        );
        assert_eq!(transport.attempt_count(), 1);
    }

    #[test]
    fn turn_retry_recovers_from_transient_provider_status() {
        for status in [429, 500, 502, 503, 504, 507] {
            let transport = FlakyTransport::new(1, FailureKind::ProviderStatus(status));
            let turn = complete_turn(
                || Ok(transport.clone()),
                &test_request("model-a"),
                &CancellationToken::new(),
                &TurnBudget::new(Duration::from_secs(60)),
                false,
                &[],
                "status-retry",
            )
            .expect("transient HTTP status recovers");
            assert_eq!(turn.text, "recovered");
            assert_eq!(transport.attempt_count(), 2);
        }
    }

    #[test]
    fn retries_are_bounded_by_the_attempt_limit() {
        let transport = FlakyTransport::new(10, FailureKind::Transient);
        let budget = TurnBudget::new(Duration::from_secs(60));
        let error = complete_turn(
            || Ok::<FlakyTransport, KvistError>(transport.clone()),
            &test_request("model-a"),
            &CancellationToken::new(),
            &budget,
            false,
            &[],
            "task-exhausted",
        )
        .expect_err("retries must be bounded");
        assert!(
            matches!(
                error,
                KvistError::AgentModelRequestFailed {
                    source: ModelError::ModelTransportIo { .. },
                    ..
                }
            ),
            "the last transient error must be surfaced: {error:?}"
        );
        assert_eq!(transport.attempt_count(), MODEL_TURN_MAX_ATTEMPTS);
    }

    #[test]
    fn streamed_transient_failure_retries_without_executing_partial_proposals() {
        let transport = FlakyTransport::new(10, FailureKind::Transient);
        let budget = TurnBudget::new(Duration::from_secs(60));
        let error = complete_turn(
            || Ok::<FlakyTransport, KvistError>(transport.clone()),
            &test_request("model-a"),
            &CancellationToken::new(),
            &budget,
            true,
            &[],
            "task-streamed",
        )
        .expect_err("repeated stream failures exhaust the attempt policy");
        assert!(matches!(
            error,
            KvistError::AgentModelRequestFailed {
                source: ModelError::ModelTransportIo { .. },
                ..
            }
        ));
        assert_eq!(
            transport.attempt_count(),
            MODEL_TURN_MAX_ATTEMPTS,
            "provisional text does not authorize effects or prevent bounded retries"
        );
    }

    #[test]
    fn exhausted_budget_fails_before_any_attempt() {
        let transport = FlakyTransport::new(0, FailureKind::Transient);
        let budget = TurnBudget::new(Duration::from_millis(1));
        thread::sleep(Duration::from_millis(5));
        let error = complete_turn(
            || Ok::<FlakyTransport, KvistError>(transport.clone()),
            &test_request("model-a"),
            &CancellationToken::new(),
            &budget,
            false,
            &[],
            "task-budget",
        )
        .expect_err("an exhausted budget must fail closed");
        assert!(
            matches!(error, KvistError::Sav(ModelError::ModelTransportTimedOut)),
            "unexpected error: {error:?}"
        );
        assert_eq!(transport.attempt_count(), 0);
    }

    pub(super) fn test_execution_request<'a>(target: &'a Path) -> AgentExecutionRequest<'a> {
        AgentExecutionRequest {
            project_root: target,
            vcs_selection: crate::config::VcsSelection::Git,
            prompt: "unused",
            context_paths: &[],
            read_only_mounts: &[],
            target_dir: target,
            task_id: "task-refusal",
            stream_output: false,
            role: crate::config::Role::Developer,
            policy_identity: "sha256:0000000000000000000000000000000000000000000000000000000000000000",
        }
    }

    pub(super) fn test_profile(command: &str) -> AgentProfile {
        AgentProfile {
            role: crate::config::Role::Developer,
            profile: "default".to_owned(),
            resolved_profile: None,
            command_template: command.to_owned(),
            models: vec![Model {
                name: "default".to_owned(),
                command: command.to_owned(),
                context_window: None,
                system_prompt: None,
            }],
            default_model: "default".to_owned(),
            model: None,
            thinking_effort: None,
            token_limit: None,
            timeout_seconds: Some(5),
            max_output_bytes: 1_024,
            redaction_values: vec![],
        }
    }

    #[test]
    fn non_loopback_command_is_refused_before_any_transport_work() {
        let log_dir = tempfile::tempdir().expect("logs");
        let live = LiveRun::create(
            &log_dir.path().join("live"),
            "refusal",
            "fixture",
            "fixture",
            &[],
        )
        .expect("live");
        let target = std::env::temp_dir();
        let request = test_execution_request(&target);
        let profile = test_profile("claude --non-interactive --message '{prompt}'");
        let choice = ModelChoice {
            native: None,
            model: "claude-default".to_owned(),
            command: "claude --non-interactive --message '{prompt}'".to_owned(),
            context_hint: None,
            system_prompt: None,
            is_none: false,
        };
        let budget = TurnBudget::new(Duration::from_secs(60));
        let error = execute_host_turn(
            &choice,
            &profile,
            &request,
            &budget,
            &[],
            &test_request("fixture"),
            8192,
            &sav::CancellationToken::new(),
            &live,
            &mut 0,
            &mut TokenBudget::new(None),
            None,
        )
        .expect_err("a non-loopback command must be refused");
        assert!(
            matches!(error, KvistError::AgentCommandNotModelGateway { .. }),
            "unexpected error: {error:?}"
        );
    }

    #[test]
    fn none_model_is_refused_without_reaching_the_gateway() {
        let log_dir = tempfile::tempdir().expect("logs");
        let live = LiveRun::create(
            &log_dir.path().join("live"),
            "refusal",
            "fixture",
            "fixture",
            &[],
        )
        .expect("live");
        let target = std::env::temp_dir();
        let request = test_execution_request(&target);
        let profile = test_profile("curl -- 'http://127.0.0.1:1/api/chat'");
        let choice = ModelChoice {
            native: None,
            model: "none".to_owned(),
            command: "none".to_owned(),
            context_hint: None,
            system_prompt: None,
            is_none: true,
        };
        let budget = TurnBudget::new(Duration::from_secs(60));
        let error = execute_host_turn(
            &choice,
            &profile,
            &request,
            &budget,
            &[],
            &test_request("fixture"),
            8192,
            &sav::CancellationToken::new(),
            &live,
            &mut 0,
            &mut TokenBudget::new(None),
            None,
        )
        .expect_err("the no-op model must be refused");
        assert!(
            matches!(error, KvistError::InvalidModelSelection { .. }),
            "unexpected error: {error:?}"
        );
    }

    #[test]
    fn stream_redaction_replaces_values_within_a_single_delta() {
        let mut redactor = StreamRedactor::new(&["top-secret".to_owned()]);
        let emitted = redactor.absorb("hello top-secret world");
        let tail = redactor.finish();
        let output = format!("{emitted}{tail}");
        assert!(!output.contains("top-secret"), "secret leaked: {output}");
        assert!(output.contains("[REDACTED]"), "marker missing: {output}");
        assert_eq!(output, "hello [REDACTED] world");
    }

    #[test]
    fn stream_redaction_catches_values_split_across_deltas() {
        let mut redactor = StreamRedactor::new(&["top-secret".to_owned()]);
        let first = redactor.absorb("value is top-");
        let second = redactor.absorb("secret value");
        let tail = redactor.finish();
        let output = format!("{first}{second}{tail}");
        assert!(
            !output.contains("top-secret"),
            "split secret leaked: {output}"
        );
        assert!(output.contains("[REDACTED]"), "marker missing: {output}");
        assert_eq!(output, "value is [REDACTED] value");
    }

    #[test]
    fn stream_redaction_without_values_is_a_pass_through() {
        let mut redactor = StreamRedactor::new(&[]);
        let first = redactor.absorb("abc");
        let second = redactor.absorb("def");
        let tail = redactor.finish();
        assert_eq!(format!("{first}{second}{tail}"), "abcdef");
    }

    #[test]
    fn stream_redaction_emits_nothing_before_the_first_delta() {
        let mut redactor = StreamRedactor::new(&["secret".to_owned()]);
        assert!(redactor.finish().is_empty());
    }

    fn effect(call_id: &str) -> CheckedIntent {
        CheckedIntent {
            call_id: call_id.to_owned(),
            tool: "write_file".to_owned(),
            op: crate::authoring::EffectOp::Create,
            destination: "tests/generated.rs".to_owned(),
            content_identity:
                "sha256:0000000000000000000000000000000000000000000000000000000000000000".to_owned(),
            edit: None,
            content_bytes: 3,
            purpose: "test".to_owned(),
            execution_tier: crate::agn::ExecutionTier::Sandboxed,
        }
    }

    fn execution_result(
        status_code: i32,
        stdout: &str,
        stderr: &str,
    ) -> crate::sandbox::ExecutionResult {
        crate::sandbox::ExecutionResult {
            output: std::process::Output {
                status: std::os::unix::process::ExitStatusExt::from_raw(status_code),
                stdout: stdout.as_bytes().to_vec(),
                stderr: stderr.as_bytes().to_vec(),
            },
            timed_out: false,
            output_limit_exceeded: false,
            cancelled: false,
        }
    }

    #[test]
    fn summarize_effect_records_success_without_detail() {
        let record = summarize_effect(
            &effect("call-1"),
            execution_result(
                0,
                r#"{"result":"applied","call_id":"call-1","tool":"write_file","destination":"tests/generated.rs"}"#,
                "",
            ),
        );
        assert!(record.applied);
        assert!(record.detail.is_empty());
        assert_eq!(record.call_id, "call-1");
        assert_eq!(record.destination, "tests/generated.rs");
    }

    #[test]
    fn summarize_effect_treats_missing_or_mismatched_acknowledgment_as_uncertain() {
        let effect = effect("call-1");
        for stdout in [
            "",
            r#"{"result":"applied","call_id":"other","tool":"write_file","destination":"tests/generated.rs"}"#,
        ] {
            let record = summarize_effect(&effect, execution_result(0, stdout, ""));
            assert!(record.uncertain);
            assert!(
                record
                    .detail
                    .contains("without a valid matching acknowledgment")
            );
        }
    }

    #[test]
    fn summarize_effect_captures_bounded_diagnostics_for_failures() {
        let mut result = execution_result(1, "stdout-line", "stderr-line");
        result.timed_out = true;
        let record = summarize_effect(&effect("call-1"), result);
        assert!(!record.applied);
        assert!(record.timed_out);
        assert!(record.detail.contains("after its wall-clock limit"));
        assert!(record.detail.contains("stdout-line"));
        assert!(record.detail.contains("stderr-line"));
    }

    #[test]
    fn summarize_effect_bounds_the_detail_to_four_kilobytes() {
        let huge = "x".repeat(8192);
        let record = summarize_effect(&effect("call-1"), execution_result(1, &huge, ""));
        assert!(!record.applied);
        assert!(record.detail.len() <= 4096);
    }

    #[test]
    fn turn_failure_classifies_deadlines_limits_and_cancellation() {
        let timeout =
            TurnFailure::from_kvist_error(&KvistError::Sav(ModelError::ModelTransportTimedOut));
        assert!(timeout.timed_out);
        assert!(!timeout.cancelled);

        let cancelled =
            TurnFailure::from_kvist_error(&KvistError::Sav(ModelError::ModelTransportCancelled));
        assert!(cancelled.cancelled);
        assert!(!cancelled.timed_out);
        for error in [
            KvistError::Runtime(sav::runtime::Error::Cancelled),
            KvistError::AgentModelRequestFailed {
                reason: "protected phase cancelled".into(),
                source: ModelError::ModelTransportCancelled,
            },
        ] {
            let failure = TurnFailure::from_kvist_error(&error);
            assert!(failure.cancelled);
            assert_eq!(failure.stop_reason, sav::runtime::StopReason::Cancelled);
        }

        let oversized = TurnFailure::from_kvist_error(&KvistError::Sav(
            ModelError::ModelResponseLimitExceeded { max_bytes: 1 },
        ));
        assert!(oversized.output_limit_exceeded);

        let other =
            TurnFailure::from_kvist_error(&KvistError::Sav(ModelError::ModelProviderStatus {
                status: 500,
            }));
        assert!(!other.timed_out && !other.output_limit_exceeded && !other.cancelled);
        assert!(other.reason.contains("500"));
    }
}
