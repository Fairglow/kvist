//! Linux-first prompt acquisition, shell-free command rendering, and bounded
//! host-process supervision.
//!
//! This crate does not provide a sandbox. Callers must explicitly distinguish
//! host execution from future isolated execution backends.
//!
//! Unsafe is currently limited to two signal-handler installation calls in
//! [`interrupt::install_handler`]. Their necessity and safety invariants are
//! documented there; native tests exercise installation and forwarding but
//! are not a general proof of signal safety.

#[cfg(not(target_os = "linux"))]
compile_error!("sav currently supports Linux only");

pub mod acp;
mod acp_wire;
mod catalog;
mod command;
mod direct_transport;
mod error;
pub mod gbnf;
mod interrupt;
pub mod loop_detection;
mod model;
pub mod observation;
pub mod offline_rust;
mod profile;
mod prompt;
pub mod registry;
pub mod runtime;
pub mod security_audit;
mod setup;
mod supervisor;
pub mod trajectory;

pub use catalog::{
    CatalogProvider, ModelCatalog, ModelDiscoveryOptions, ProviderModel, discover_models,
};
pub use command::{render_command, render_command_with_reasoning_effort, split_raw_command};
pub use direct_transport::DirectModelTransport;
pub use error::{Error, Result};
pub use gbnf::{compile_json_schema, compile_tools_schema};
pub use interrupt::{
    clear_active_process_group, clear_active_process_group_if, install_handler,
    set_active_process_group, take_interrupted,
};
pub use model::{
    CancellationToken, FinishReason, LocalModelProvider, ModelMessage, ModelRequest,
    ModelStreamEvent, ModelTimings, ModelTransport, ModelTurn, ModelUsage, ReasoningEffort,
    ToolChoice, ToolDefinition, ToolIntent,
};
pub use profile::{
    MAX_PROFILE_CONFIG_BYTES, ModelProfile, default_profile_config_path, load_profile,
    load_profiles, upsert_profile,
};
pub use prompt::{MAX_PROMPT_BYTES, resolve_prompt};
pub use runtime::resolve_role_execution;
pub use setup::{
    SETUP_TEST_PROMPT, SetupOptions, collect_profile, collect_profile_with_options,
    qualify_registry_profile, run_registry_setup, run_setup_wizard, run_setup_wizard_with_options,
    verify_profile,
};
pub use supervisor::{
    ACTION_HASH_RING_CAPACITY, ActionHashRing, ActionRecord, AttemptContext,
    CONSECUTIVE_IDENTICAL_ACTION_LIMIT, CapturedExecutionReport, CommandSpec,
    DEFAULT_TEMPERATURE_JITTER, ExecutionReport, LoopDecision, MAX_STALLED_TURNS,
    OBSERVATION_INVARIANT_LIMIT, OutputStream, REASONING_NGRAM_SIZE,
    REASONING_SIMILARITY_THRESHOLD, RetryCause, SupervisionPolicy, WINDOW_IDENTICAL_ACTION_LIMIT,
    compute_action_hash, compute_ngram_jaccard_similarity, compute_observation_hash,
    normalize_json, run_supervised, run_supervised_capture, run_supervised_observed,
};
pub use trajectory::{
    TrajectoryEvent, TrajectoryRecorder, TrajectoryReplayReport, replay_trajectory,
};
