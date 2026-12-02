use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Result;

/// Provider-neutral reasoning effort requested for one model turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReasoningEffort {
    None,
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}

impl ReasoningEffort {
    /// Returns the stable provider-facing spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Minimal => "minimal",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Xhigh => "xhigh",
            Self::Max => "max",
        }
    }

    /// Parses a reasoning effort string case-insensitively.
    pub fn parse_effort(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "none" => Some(Self::None),
            "minimal" => Some(Self::Minimal),
            "low" => Some(Self::Low),
            "medium" => Some(Self::Medium),
            "high" => Some(Self::High),
            "xhigh" => Some(Self::Xhigh),
            "max" => Some(Self::Max),
            _ => None,
        }
    }
}

impl std::str::FromStr for ReasoningEffort {
    type Err = String;

    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        Self::parse_effort(s)
            .ok_or_else(|| format!("invalid reasoning effort `{s}`: expected none, minimal, low, medium, high, xhigh, or max"))
    }
}

/// Local HTTP provider protocols supported by the direct transport.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LocalModelProvider {
    /// Ollama's native `/api/chat` protocol.
    Ollama,
    /// llama-server's OpenAI-compatible `/v1/chat/completions` protocol.
    LlamaServer,
}

impl LocalModelProvider {
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Ollama => "ollama",
            Self::LlamaServer => "llama-server",
        }
    }
}

/// Ordered canonical conversation messages.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ModelMessage {
    /// Instructions supplied by the embedding host.
    System(String),
    /// User or task input.
    User(String),
    /// A prior model turn, including any untrusted tool intents it proposed.
    Assistant {
        /// Text returned with the turn.
        text: String,
        /// Tool intents returned with the turn.
        tool_intents: Vec<ToolIntent>,
    },
    /// A host-mediated tool result returned to the model.
    ToolResult {
        /// Canonical call identity being answered.
        call_id: String,
        /// Stable tool name.
        name: String,
        /// Bounded redacted result content.
        content: String,
    },
}

/// A model-facing tool descriptor. It contains no executable implementation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolDefinition {
    /// Stable model-facing tool name.
    pub name: String,
    /// Bounded human-readable purpose.
    pub description: String,
    /// JSON object schema for arguments.
    pub parameters: Value,
}

/// Tool selection requested from a model transport.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ToolChoice {
    /// Do not expose tools for this turn.
    None,
    /// Let the model decide whether to propose a tool call.
    Auto,
    /// Require a tool call when the provider supports that constraint.
    Required,
}

/// Provider-neutral input for one model turn.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelRequest {
    /// Provider model selector.
    pub model: String,
    /// Ordered conversation history.
    pub messages: Vec<ModelMessage>,
    /// Model-facing tools available for proposal.
    pub tools: Vec<ToolDefinition>,
    /// Requested tool selection behavior.
    pub tool_choice: ToolChoice,
    /// Requested provider reasoning effort, when explicitly supported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<ReasoningEffort>,
    /// Optional host-owned JSON Schema used as a provider generation constraint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<Value>,
    /// Optional generation limit of 1–1,048,576 output tokens; absence preserves provider defaults.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u32>,
}

/// A complete untrusted tool proposal returned by a model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolIntent {
    /// Canonical turn-local call identity.
    pub id: String,
    /// Provider call identity when one was supplied.
    pub provider_id: Option<String>,
    /// Model-selected tool name.
    pub name: String,
    /// Parsed JSON object arguments.
    pub arguments: Value,
}

/// Normalized reason that a model turn ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FinishReason {
    /// Natural or explicit stop.
    Stop,
    /// Provider output limit.
    Length,
    /// Provider tool-call completion, including Ollama's native terminal convention.
    ToolCalls,
    /// Provider content policy stopped output.
    ContentFilter,
    /// Provider-specific reason, or `unknown` when llama-server supplied no terminal reason.
    Other(String),
}

/// Normalized token accounting when supplied by the provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelUsage {
    /// Tokens consumed by input.
    pub input_tokens: u64,
    /// Tokens generated as output.
    pub output_tokens: u64,
    /// Provider total, or the checked sum when only the parts are supplied.
    pub total_tokens: u64,
}

/// Optional provider measurements for a completed request.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct ModelTimings {
    /// Provider prompt evaluation time in seconds.
    pub prompt_seconds: Option<f64>,
    /// Provider output evaluation time in seconds.
    pub generation_seconds: Option<f64>,
    /// Prompt tokens reused from the provider cache.
    pub cached_input_tokens: Option<u64>,
    /// Tokens evaluated in the prompt phase, excluding the reused cache prefix.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_eval_tokens: Option<u64>,
    /// Tokens evaluated in the generation phase.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation_tokens: Option<u64>,
}

/// Complete provider-neutral result for one model turn.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelTurn {
    /// Ordered text content.
    pub text: String,
    /// Bounded provider-supplied reasoning text or summary, when returned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<String>,
    /// Complete untrusted tool proposals.
    pub tool_intents: Vec<ToolIntent>,
    /// Normalized terminal reason.
    pub finish_reason: FinishReason,
    /// Provider kind used for the turn.
    pub provider: LocalModelProvider,
    /// Model identity reported by the provider or requested by the host.
    pub model: String,
    /// Provider response identity when supplied in the response body.
    #[serde(default)]
    pub response_id: Option<String>,
    /// Provider request identity when supplied.
    pub provider_request_id: Option<String>,
    /// Token accounting when supplied.
    pub usage: Option<ModelUsage>,
    /// Provider evaluation and cache measurements, when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timings: Option<ModelTimings>,
}

/// Ordered events emitted while decoding a streaming model turn.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "kebab-case")]
pub enum ModelStreamEvent {
    /// A text fragment in provider order.
    TextDelta(String),
    /// A provider-supplied reasoning fragment, kept separate from answer text.
    ReasoningDelta(String),
    /// A complete tool intent after all argument fragments validate.
    ToolIntent(ToolIntent),
}

/// Cloneable cooperative cancellation source.
#[derive(Debug, Clone, Default)]
pub struct CancellationToken {
    cancelled: Arc<AtomicBool>,
}

impl CancellationToken {
    /// Creates a token in the active state.
    pub fn new() -> Self {
        Self::default()
    }

    /// Requests cancellation.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    /// Reports whether cancellation was requested.
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    /// Re-arms the token after a cancelled turn so the next turn starts fresh.
    pub fn reset(&self) {
        self.cancelled.store(false, Ordering::Release);
    }
}

/// Provider-neutral model transport boundary.
pub trait ModelTransport {
    /// Serving capacity lookup with a caller-owned time bound, when supported.
    fn serving_context(
        &self,
        _model: &str,
        _cancellation: &CancellationToken,
        _deadline: Duration,
    ) -> Result<Option<usize>> {
        Ok(None)
    }

    /// Performs one non-streaming model turn.
    fn complete(
        &self,
        request: &ModelRequest,
        cancellation: &CancellationToken,
    ) -> Result<ModelTurn>;

    /// Performs one streaming model turn and returns its assembled terminal value.
    fn stream(
        &self,
        request: &ModelRequest,
        cancellation: &CancellationToken,
        on_event: &mut dyn FnMut(ModelStreamEvent) -> Result<()>,
    ) -> Result<ModelTurn>;

    /// Performs one streaming model turn with an explicit per-call `deadline`,
    /// overriding the transport's configured [`ModelTransport::deadline`].
    ///
    /// The default implementation ignores the override and delegates to
    /// [`ModelTransport::stream`], which applies the transport's own deadline.
    /// A transport that bounds each request by a caller-controlled wall-clock
    /// limit — such as the direct HTTP transport, whose retrying loop needs to
    /// grant an individual attempt more time without changing its configured
    /// deadline — overrides this to apply the supplied deadline. This lets a
    /// loop extend a turn's budget across retries while transports that cannot
    /// vary the deadline keep their fixed behavior.
    fn stream_with_deadline(
        &self,
        request: &ModelRequest,
        cancellation: &CancellationToken,
        on_event: &mut dyn FnMut(ModelStreamEvent) -> Result<()>,
        deadline: Duration,
    ) -> Result<ModelTurn> {
        // The override is intentionally dropped for transports that do not
        // support a caller-controlled deadline; their `stream` keeps its own.
        let _ = deadline;
        self.stream(request, cancellation, on_event)
    }

    /// Overall deadline applied to each transport call.
    fn deadline(&self) -> Duration;
}
