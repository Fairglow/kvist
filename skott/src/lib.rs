//! The skott library.
//!
//! Skott is a first-class, sandbox-integrated interactive agent shell.
//! It shares Kvist's bounded `sav` mechanisms and its independently
//! installed sandbox enforcement boundary. The library exposes configuration,
//! the tool model, the sandbox request/execution layer, the transport-agnostic
//! agent loop, rolling context management, and the durable session log; the
//! binary wires these to a terminal UI.

#![forbid(unsafe_code)]

mod blocks;
mod cli;
mod confined_external;
mod confined_inference;
mod continuation;
mod host;
mod logging;
mod markdown;
mod operational;
mod process;
mod run;

pub mod config;
pub mod config_init;
pub mod context;
pub mod dependencies;
pub mod error;
pub mod executor;
pub mod external;
pub mod file_tools;
pub mod headless;
pub mod history;
pub mod inspection;
pub mod krona;
pub mod project_review;
pub mod retry;
pub mod review_config;
pub mod review_evidence;
pub mod review_templates;
pub mod sandbox;
pub mod session;
pub mod session_log;
pub mod session_transcript;
pub mod settings;
pub mod toolchain;
pub mod tools;
pub mod transcript_writer;
pub mod tui;

pub use blocks::BlockBuffer;
pub use cli::{Cli, parse_effort, resolve_config_path};
pub use config::{
    Config, DEFAULT_WRITE_ROOT, Model, ModelProvider, SandboxLimits, SandboxPaths, ToolPolicy,
};
pub use context::{
    Compaction, ContextManager, DEFAULT_CONTEXT_TOKENS, estimate_messages, estimate_tokens,
};
pub use continuation::{
    ContinuationDecision, MAX_CONTINUATIONS, continuation_decision, continuation_prompt,
};
pub use error::{Error, Result};
pub use executor::SandboxExecutor;
pub use host::HostExecutor;
pub use markdown::{MarkdownRenderer, MarkdownStyles, RenderedLine, render_document};
pub use retry::{
    DEFAULT_MAX_ATTEMPTS, DEFAULT_RETRY_BASE_DELAY, DEFAULT_RETRY_MAX_DELAY, RetryPolicy,
};
pub use run::system_prompt;
pub use run::{
    PromptSender, SessionHandle, start as start_session,
    start_with_controls as start_session_with_controls,
};
pub use sandbox::ToolOutcome;
pub use session::{
    AgentSession, BudgetResource, ControlMailbox, EffectCertainty, Event, EventSink, GuidanceId,
    GuidanceNotice, GuidanceState, MAX_TURNS, Recorder, RecoveryAction, RunLimits, RunSummary,
    Skott, StopReason, Submission, SubmissionKind, ToolExecutor, ToolFailure, ToolFailureCategory,
};
pub use session_log::{DEFAULT_LOG_DIR, SessionLog};
pub use settings::Settings;
pub use toolchain::{ProfileSetting, ToolProfile, ToolchainProbe};
pub use tools::{ExecContext, RenderedTool, ToolRegistry, describe_tool_call};

/// Initializes logging for the binary.
pub fn init_logging() {
    logging::init_logging();
}
